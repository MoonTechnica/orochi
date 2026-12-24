//! What an agent session can do to a simulator, as MCP tools. One `Session` per agent
//! session (it lives in that session's MCP server process): it remembers which device the
//! session is on, holds the lease on it, and keeps the refs of the last snapshot so a tap can
//! name an element instead of guessing coordinates.
use super::{
    ctl::{self, Ctl, Device},
    helper::{self, Info, ServeSim},
    lease::{self, Lease},
};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

/// The tools a session may call. A read-only seat looks and reads logs; it never touches.
const LOOK: &[&str] = &[
    "simulator_devices",
    "simulator_screenshot",
    "simulator_snapshot",
    "simulator_logs",
    "simulator_crash_logs",
];

pub fn definitions(read_only: bool, input: bool) -> Vec<Value> {
    let device = json!({"type": "string", "description": "A simulator's UDID or name. Optional once attached."});
    let point = json!({"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}}, "required": ["x", "y"]});
    let all = vec![
        tool(
            "simulator_devices",
            "List the iOS simulators on this Mac: UDID, name, runtime, state, and which one this session is on.",
            json!({}),
        ),
        tool(
            "simulator_attach",
            "Choose the simulator this session works on (booting it if it is shut down) and take it exclusively, so no other agent taps the same screen. Without `device`, the one booted simulator is used.",
            json!({"device": device.clone()}),
        ),
        tool(
            "simulator_release",
            "Let go of the simulator, so another agent can use it. `shutdown` also shuts it down.",
            json!({"shutdown": {"type": "boolean"}}),
        ),
        tool(
            "simulator_screenshot",
            "Take a screenshot of the simulator. It comes back as an image and is also saved to a file whose path is in the text; `path` (a .png inside the project folder) keeps a copy for share_file.",
            json!({"device": device.clone(), "path": {"type": "string"}}),
        ),
        tool(
            "simulator_snapshot",
            "Read the screen as text: every visible element with its type, label, value, identifier and position, each with a ref (e1, e2…). Prefer this to a screenshot for knowing what is there, and act on the refs. Positions are in points.",
            json!({"device": device.clone()}),
        ),
        tool(
            "simulator_tap",
            "Tap an element by its ref from the last snapshot, or a point (x, y in points, as snapshot shows them). Take a new snapshot after the screen changes. A tap is not confirmed: look at the screen afterwards. If taps repeatedly change nothing while simulator_button works, the simulator's touch input is disconnected (Xcode 27's Device Hub can do this): tell the person; `serve-sim repair-input` fixes it but restarts SpringBoard and closes running apps, so never run it yourself.",
            json!({"ref": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}}),
        ),
        tool(
            "simulator_swipe",
            "Drag a finger. Give `from` and `to` points, or a `direction` (the way the finger moves: swipe up to see content further down) from the middle of the screen or from `ref`. To go back, swipe right from the left edge: from x=1.",
            json!({"from": point.clone(), "to": point, "direction": {"type": "string", "enum": ["up", "down", "left", "right"]}, "ref": {"type": "string"}, "duration_ms": {"type": "integer"}}),
        ),
        tool(
            "simulator_type",
            "Type into the focused field. US-keyboard characters only; any other text is put on the simulator's pasteboard for you to paste.",
            json!({"text": {"type": "string"}}),
        ),
        tool(
            "simulator_button",
            "Press a hardware button: home, power, volume-up, volume-down, action, side-button.",
            json!({"name": {"type": "string"}}),
        ),
        tool(
            "simulator_rotate",
            "Set the orientation.",
            json!({"orientation": {"type": "string", "enum": ["portrait", "portrait_upside_down", "landscape_left", "landscape_right"]}}),
        ),
        tool(
            "simulator_open_url",
            "Open a URL or deep link in the simulator (a universal link, a custom scheme, a web address).",
            json!({"url": {"type": "string"}}),
        ),
        tool(
            "simulator_install_app",
            "Install a built .app bundle (for the simulator, e.g. from DerivedData: xcodebuild -sdk iphonesimulator -destination 'id=<udid>').",
            json!({"path": {"type": "string"}}),
        ),
        tool(
            "simulator_launch_app",
            "Launch an installed app by bundle identifier, restarting it if it is running. Returns its process id.",
            json!({"bundle_id": {"type": "string"}, "args": {"type": "array", "items": {"type": "string"}}, "keep_running": {"type": "boolean", "description": "Do not restart a running app."}}),
        ),
        tool(
            "simulator_terminate_app",
            "Stop an app.",
            json!({"bundle_id": {"type": "string"}}),
        ),
        tool(
            "simulator_privacy",
            "Grant, revoke or reset an app's permission (location, photos, microphone…) without waiting for its dialog.",
            json!({"action": {"type": "string", "enum": ["grant", "revoke", "reset"]}, "service": {"type": "string", "description": "all, calendar, contacts, contacts-limited, location, location-always, photos, photos-add, media-library, microphone, motion, reminders, siri"}, "bundle_id": {"type": "string"}}),
        ),
        tool(
            "simulator_logs",
            "Read the simulator's recent log (`log show`), the way to see what an app printed or why it failed. Filter by `process` (the app's executable name) and `level`.",
            json!({"device": device.clone(), "process": {"type": "string"}, "predicate": {"type": "string", "description": "A `log` predicate, e.g. subsystem == \"com.acme.app\"."}, "last": {"type": "string", "description": "How far back: 30s, 2m, 1h. Default 2m."}, "level": {"type": "string", "enum": ["error", "info", "debug"]}, "lines": {"type": "integer"}}),
        ),
        tool(
            "simulator_crash_logs",
            "Read the newest crash report on this Mac for an app (by process name), when it crashed or was killed.",
            json!({"process": {"type": "string"}}),
        ),
    ];
    all.into_iter()
        .filter(|t| !read_only || LOOK.contains(&t["name"].as_str().unwrap_or("")))
        .filter(|t| {
            input
                || !matches!(
                    t["name"].as_str().unwrap_or(""),
                    "simulator_tap"
                        | "simulator_swipe"
                        | "simulator_type"
                        | "simulator_button"
                        | "simulator_rotate"
                )
        })
        .collect()
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({"name": name, "description": description,
        "inputSchema": {"type": "object", "properties": properties}})
}

pub fn text(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}]})
}
pub fn error(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": true})
}

struct Attached {
    device: Device,
    lease: Option<Lease>,
    helper: Option<Info>,
    started_helper: bool,
    /// A simulator this session made for itself, which goes when the session does.
    owned: bool,
}

const COPY_PREFIX: &str = "orochi-clone-";

pub struct Settings {
    pub data: PathBuf,
    pub scope: String,
    pub read_only: bool,
    pub cwd: PathBuf,
    pub boot: bool,
    pub clone_when_busy: bool,
    pub xcrun: Option<PathBuf>,
    pub serve: Option<ServeSim>,
}

impl Settings {
    /// What a lease says of who holds it: this session, then the folder it works in.
    fn holder(&self) -> String {
        format!("{}\n{}", self.scope, self.cwd.display())
    }
}

pub struct Session {
    s: Settings,
    ctl: Ctl,
    attached: Option<Attached>,
    refs: HashMap<String, (f64, f64)>,
    screen: Option<(f64, f64)>,
    shots: u32,
    recording: Option<(std::process::Child, PathBuf)>,
}

impl Session {
    pub fn new(settings: Settings) -> Self {
        let ctl = Ctl::new(settings.xcrun.as_deref());
        let dir = settings.data.join("simulator/shots");
        let _ = std::fs::create_dir_all(&dir);
        // A screenshot is a file the agent may read later, not an archive.
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(6 * 3600));
                if old {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Self {
            s: settings,
            ctl,
            attached: None,
            refs: HashMap::new(),
            screen: None,
            shots: 0,
            recording: None,
        }
    }

    pub fn call(&mut self, name: &str, args: &Value) -> Value {
        if self.s.read_only && !LOOK.contains(&name) {
            return error(format!("{name} is not available to a read-only seat"));
        }
        match self.dispatch(name, args) {
            Ok(value) => value,
            Err(error_) => error(format!("{error_:#}")),
        }
    }

    pub fn end(&mut self) {
        let _ = self.stop_recording();
        if let Some(attached) = self.attached.take() {
            if attached.started_helper
                && let Some(serve) = &self.s.serve
            {
                serve.kill(&attached.device.udid);
            }
            if attached.owned {
                // Its own copy, made for this session and no one else's.
                let _ = self.ctl.shutdown(&attached.device.udid);
                let _ = self.ctl.delete(&attached.device.udid);
            }
        }
    }

    fn dispatch(&mut self, name: &str, a: &Value) -> Result<Value> {
        match name {
            "simulator_devices" => self.devices(),
            "simulator_attach" => {
                let device = self.attach_as(
                    a["device"].as_str(),
                    !self.s.read_only,
                    a["clone"].as_bool().unwrap_or(false),
                )?;
                Ok(text(format!("On {}", device.line())))
            }
            "simulator_release" => self.release(a["shutdown"].as_bool().unwrap_or(false)),
            "simulator_screenshot" => self.screenshot(a),
            "simulator_snapshot" => self.snapshot(a),
            "simulator_tap" => self.tap(a),
            "simulator_swipe" => self.swipe(a),
            "simulator_type" => self.type_text(a["text"].as_str().context("text is required")?),
            "simulator_button" => {
                const NAMES: &[&str] = &[
                    "home",
                    "power",
                    "volume-up",
                    "volume-down",
                    "action",
                    "side-button",
                ];
                let button = a["name"].as_str().unwrap_or("home");
                if !NAMES.contains(&button) {
                    bail!("button must be one of {}", NAMES.join(", "));
                }
                let udid = self.driving()?.udid;
                self.helper()?;
                self.serve()?.button(&udid, button)?;
                Ok(text(format!("Pressed {button}")))
            }
            "simulator_rotate" => {
                let orientation = a["orientation"]
                    .as_str()
                    .context("orientation is required")?;
                let udid = self.driving()?.udid;
                self.helper()?;
                self.serve()?.rotate(&udid, orientation)?;
                self.screen = None;
                self.refs.clear();
                Ok(text(format!(
                    "Rotated to {orientation}; take a new snapshot"
                )))
            }
            "simulator_open_url" => {
                let url = a["url"].as_str().context("url is required")?;
                if url.len() > 2048 || url.chars().any(char::is_control) || !url.contains(':') {
                    bail!("that is not a URL");
                }
                let udid = self.driving()?.udid;
                self.ctl
                    .simctl(&["openurl", &udid, url], Duration::from_secs(30))?;
                Ok(text(format!("Opened {url}")))
            }
            "simulator_install_app" => {
                let path = PathBuf::from(a["path"].as_str().context("path is required")?);
                if !path.is_absolute() {
                    bail!("path must be absolute");
                }
                if !path.is_dir() || path.extension().is_none_or(|e| e != "app") {
                    bail!("{} is not a .app bundle", path.display());
                }
                let udid = self.driving()?.udid;
                self.ctl.simctl(
                    &["install", &udid, &path.to_string_lossy()],
                    Duration::from_secs(120),
                )?;
                Ok(text(format!("Installed {}", path.display())))
            }
            "simulator_launch_app" => {
                let bundle = bundle_id(a)?;
                let udid = self.driving()?.udid;
                let mut args = vec!["launch".to_owned()];
                if !a["keep_running"].as_bool().unwrap_or(false) {
                    args.push("--terminate-running-process".into());
                }
                args.push(udid);
                args.push(bundle.clone());
                for extra in a["args"].as_array().into_iter().flatten() {
                    args.push(extra.as_str().context("args are strings")?.to_owned());
                }
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = self.ctl.simctl(&refs, Duration::from_secs(60))?;
                self.refs.clear();
                Ok(text(out.trim().to_owned()))
            }
            "simulator_terminate_app" => {
                let bundle = bundle_id(a)?;
                let udid = self.driving()?.udid;
                self.ctl
                    .simctl(&["terminate", &udid, &bundle], Duration::from_secs(30))?;
                Ok(text(format!("Stopped {bundle}")))
            }
            "simulator_privacy" => {
                const SERVICES: &[&str] = &[
                    "all",
                    "calendar",
                    "contacts",
                    "contacts-limited",
                    "location",
                    "location-always",
                    "photos",
                    "photos-add",
                    "media-library",
                    "microphone",
                    "motion",
                    "reminders",
                    "siri",
                ];
                let action = a["action"].as_str().unwrap_or("");
                let service = a["service"].as_str().unwrap_or("");
                if !["grant", "revoke", "reset"].contains(&action) || !SERVICES.contains(&service) {
                    bail!(
                        "action is grant, revoke or reset; service is one of {}",
                        SERVICES.join(", ")
                    );
                }
                let udid = self.driving()?.udid;
                let mut args = vec!["privacy", &udid, action, service];
                let bundle;
                if let Some(b) = a["bundle_id"].as_str() {
                    bundle = bundle_id(a).map_err(|e| anyhow::anyhow!("{e} ({b})"))?;
                    args.push(&bundle);
                } else if action != "reset" || service != "all" {
                    bail!("bundle_id is required");
                }
                self.ctl.simctl(&args, Duration::from_secs(30))?;
                Ok(text(format!("{action} {service}")))
            }
            "simulator_record" => self.record(a),
            "simulator_logs" => self.logs(a),
            "simulator_crash_logs" => crash_logs(a["process"].as_str()),
            other => bail!("no such tool: {other}"),
        }
    }

    // -- which device -------------------------------------------------------------------

    fn devices(&mut self) -> Result<Value> {
        let devices = self.ctl.devices()?;
        if devices.is_empty() {
            bail!(
                "no simulators: add one in Xcode > Settings > Platforms, or Window > Devices and Simulators"
            );
        }
        let on = self.attached.as_ref().map(|a| a.device.udid.clone());
        let mut out = String::new();
        for device in devices.iter().take(60) {
            let mark = if on.as_deref() == Some(&device.udid) {
                "  <- this session"
            } else {
                ""
            };
            out.push_str(&format!("{}{mark}\n", device.line()));
        }
        if devices.len() > 60 {
            out.push_str(&format!("… and {} more\n", devices.len() - 60));
        }
        Ok(text(out))
    }

    fn pick(&self, devices: &[Device], query: Option<&str>) -> Result<Device> {
        if let Some(query) = query.filter(|q| !q.trim().is_empty()) {
            return ctl::resolve(devices, query).cloned();
        }
        let booted: Vec<&Device> = devices
            .iter()
            .filter(|d| d.booted() && !d.name.starts_with(COPY_PREFIX))
            .collect();
        match booted.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!(
                "no simulator is booted; name one with simulator_attach (simulator_devices lists them)"
            ),
            many => bail!(
                "several simulators are booted; name one with simulator_attach:\n{}",
                many.iter().map(|d| d.line()).collect::<Vec<_>>().join("\n")
            ),
        }
    }

    fn attach(&mut self, query: Option<&str>, lease: bool) -> Result<Device> {
        self.attach_as(query, lease, false)
    }

    /// Takes a simulator. `copy` asks for one of this session's own; so does finding the one
    /// asked for taken by another agent, unless `simulator.clone_when_busy` is off.
    fn attach_as(&mut self, query: Option<&str>, lease: bool, copy: bool) -> Result<Device> {
        let devices = self.ctl.devices()?;
        let mut device = self.pick(&devices, query)?;
        if let Some(on) = &self.attached
            && on.device.udid == device.udid
        {
            if lease && on.lease.is_none() {
                let taken = lease::take(&self.s.data, &device.udid, &self.s.holder())?;
                self.attached.as_mut().expect("checked").lease = Some(taken);
            }
            return Ok(device);
        }
        if copy && lease {
            return self.attach_copy(&device);
        }
        let taken = if lease {
            match lease::take(&self.s.data, &device.udid, &self.s.holder()) {
                Ok(taken) => Some(taken),
                Err(error)
                    if self.s.clone_when_busy
                        && self.s.boot
                        && error.to_string().contains("being driven") =>
                {
                    return self.attach_copy(&device);
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if !device.booted() {
            if !self.s.boot {
                bail!(
                    "{} is shut down and simulator.boot is off; ask the person to boot it",
                    device.name
                );
            }
            self.ctl.boot(&device.udid)?;
            device.state = "Booted".into();
            crate::leftovers::booted(
                &self.s.data,
                &device.udid,
                &device.name,
                self.s.xcrun.as_deref(),
                std::env::var(crate::process::THREAD)
                    .ok()
                    .filter(|t| !t.is_empty()),
            );
        }
        self.drop_attached();
        self.attached = Some(Attached {
            device: device.clone(),
            lease: taken,
            helper: None,
            started_helper: false,
            owned: false,
        });
        self.refs.clear();
        self.screen = None;
        Ok(device)
    }

    /// A simulator of this session's own, of the kind `source` is: a copy where `source` is
    /// shut down (with what is installed on it), a new one where it is booted, which cannot be
    /// copied while it runs.
    fn attach_copy(&mut self, source: &Device) -> Result<Device> {
        if !self.s.boot {
            bail!("a simulator of your own needs simulator.boot, which is off");
        }
        self.sweep_copies();
        let name = format!("{COPY_PREFIX}{}", self.s.scope);
        let udid = if source.booted() {
            self.ctl
                .create(&name, &source.type_id, &source.runtime_id)?
        } else {
            self.ctl.clone_device(&source.udid, &name)?
        };
        let taken = lease::take(&self.s.data, &udid, &self.s.holder())?;
        if let Err(error) = self.ctl.boot(&udid) {
            let _ = self.ctl.delete(&udid);
            return Err(error);
        }
        self.drop_attached();
        let device = Device {
            udid,
            name,
            state: "Booted".into(),
            ..source.clone()
        };
        self.attached = Some(Attached {
            device: device.clone(),
            lease: Some(taken),
            helper: None,
            started_helper: false,
            owned: true,
        });
        self.refs.clear();
        self.screen = None;
        Ok(device)
    }

    /// A session killed outright leaves its own simulator behind; one whose lease nobody holds
    /// is no one's, and goes.
    fn sweep_copies(&self) {
        let Ok(devices) = self.ctl.devices() else {
            return;
        };
        for device in devices.iter().filter(|d| d.name.starts_with(COPY_PREFIX)) {
            if lease::take(&self.s.data, &device.udid, "sweep").is_ok() {
                if device.booted() {
                    let _ = self.ctl.shutdown(&device.udid);
                }
                let _ = self.ctl.delete(&device.udid);
            }
        }
    }

    fn drop_attached(&mut self) {
        self.end();
    }

    /// The device to look at: the one this session is on, else the only booted one.
    fn looking(&mut self, query: Option<&str>) -> Result<Device> {
        if query.is_none()
            && let Some(on) = &self.attached
        {
            return Ok(on.device.clone());
        }
        match self.attach(query, !self.s.read_only) {
            // Somebody else is driving it: looking is still fine.
            Err(error) if error.to_string().contains("being driven") => self.attach(query, false),
            other => other,
        }
    }

    /// The device to act on: attached, with the lease.
    fn driving(&mut self) -> Result<Device> {
        let query = self.attached.as_ref().map(|a| a.device.udid.clone());
        let device = self.attach(query.as_deref(), true)?;
        if lease::person_driving(&self.s.data, &device.udid).is_some() {
            bail!(
                "the person is controlling {} from their phone; wait a few seconds and try again (it is yours again {} seconds after their last touch)",
                device.name,
                lease::PERSON_SECS
            );
        }
        Ok(device)
    }

    fn serve(&self) -> Result<&ServeSim> {
        self.s.serve.as_ref().context(
            "serve-sim is not installed, so the simulator cannot be tapped or read as text; run `orochi setup`, or set simulator.serve_sim",
        )
    }

    fn helper(&mut self) -> Result<Info> {
        let attached = self.attached.as_ref().context("no simulator")?;
        if let Some(info) = &attached.helper {
            return Ok(info.clone());
        }
        let udid = attached.device.udid.clone();
        let (info, started) = self.serve()?.ensure(&udid)?;
        let attached = self.attached.as_mut().expect("checked");
        attached.helper = Some(info.clone());
        attached.started_helper |= started;
        Ok(info)
    }

    // -- looking ---------------------------------------------------------------------------

    fn release(&mut self, shutdown: bool) -> Result<Value> {
        let Some(on) = self.attached.as_ref().map(|a| a.device.clone()) else {
            return Ok(text("Not on a simulator"));
        };
        self.end();
        if shutdown {
            self.ctl.shutdown(&on.udid)?;
        }
        Ok(text(format!(
            "Released {}{}",
            on.name,
            if shutdown { " and shut it down" } else { "" }
        )))
    }

    fn screenshot(&mut self, a: &Value) -> Result<Value> {
        let device = self.looking(a["device"].as_str())?;
        self.shots += 1;
        let save = match a["path"].as_str() {
            Some(p) => Some(inside(&self.s.cwd, p, "png")?),
            None => None,
        };
        let extension = if save.is_some() { "png" } else { "jpg" };
        let file = self.s.data.join(format!(
            "simulator/shots/{}-{}.{extension}",
            self.s.scope, self.shots
        ));
        self.ctl.screenshot(&device.udid, &file, save.is_none())?;
        let bytes = std::fs::read(&file)?;
        let mut note = format!(
            "{} ({}) — saved to {}",
            device.name,
            device.runtime,
            file.display()
        );
        if let Some(target) = save {
            std::fs::copy(&file, &target)?;
            note.push_str(&format!("; copy at {}", target.display()));
        }
        Ok(json!({"content": [
            {"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(&bytes),
             "mimeType": if extension == "png" {"image/png"} else {"image/jpeg"}},
            {"type": "text", "text": note}]}))
    }

    fn tree(&mut self) -> Result<Value> {
        let info = self.helper()?;
        let udid = self
            .attached
            .as_ref()
            .context("no simulator")?
            .device
            .udid
            .clone();
        let mut last = None;
        for attempt in 0..4 {
            match helper::tree(&info, &udid) {
                Ok(tree) => return Ok(tree),
                Err(error) => {
                    last = Some(error);
                    if attempt < 3 {
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        }
        Err(last.expect("tried"))
    }

    fn snapshot(&mut self, a: &Value) -> Result<Value> {
        let device = self.looking(a["device"].as_str())?;
        let tree = self.tree()?;
        let root = if tree.is_array() { &tree[0] } else { &tree };
        let screen = (
            root["frame"]["width"].as_f64().unwrap_or(0.0),
            root["frame"]["height"].as_f64().unwrap_or(0.0),
        );
        if screen.0 <= 0.0 || screen.1 <= 0.0 {
            bail!("the simulator showed no accessibility tree; is an app in the foreground?");
        }
        self.screen = Some(screen);
        self.refs.clear();
        let mut lines = Vec::new();
        let mut count = 0usize;
        walk(root, &mut |e| {
            count += 1;
            if lines.len() >= 250 {
                return;
            }
            let n = lines.len() + 1;
            let f = &e["frame"];
            let (x, y, w, h) = (
                f["x"].as_f64().unwrap_or(0.0),
                f["y"].as_f64().unwrap_or(0.0),
                f["width"].as_f64().unwrap_or(0.0),
                f["height"].as_f64().unwrap_or(0.0),
            );
            let kind = e["type"].as_str().unwrap_or("");
            let label = e["AXLabel"].as_str().unwrap_or("");
            let value = e["AXValue"].as_str().unwrap_or("");
            let id = e["AXUniqueId"].as_str().unwrap_or("");
            let wanted = !label.is_empty()
                || !value.is_empty()
                || !id.is_empty()
                || matches!(
                    kind,
                    "Button"
                        | "TextField"
                        | "SecureTextField"
                        | "Switch"
                        | "Slider"
                        | "Link"
                        | "Cell"
                        | "SearchField"
                        | "Tab"
                        | "Toggle"
                        | "Stepper"
                        | "Picker"
                );
            if !wanted || w <= 0.0 || h <= 0.0 {
                return;
            }
            let reference = format!("e{n}");
            self.refs
                .insert(reference.clone(), (x + w / 2.0, y + h / 2.0));
            let mut line = format!("{reference} [{kind}]");
            if !label.is_empty() {
                line.push_str(&format!(" \"{}\"", clip(label)));
            }
            if !value.is_empty() {
                line.push_str(&format!(" = \"{}\"", clip(value)));
            }
            if !id.is_empty() {
                line.push_str(&format!(" #{}", clip(id)));
            }
            line.push_str(&format!(
                " at ({:.0},{:.0}) {:.0}x{:.0}",
                x + w / 2.0,
                y + h / 2.0,
                w,
                h
            ));
            if e["enabled"] == false {
                line.push_str(" disabled");
            }
            lines.push(line);
        });
        let mut out = format!(
            "{} — screen {:.0}x{:.0} points; positions are element centres\n",
            device.name, screen.0, screen.1
        );
        out.push_str(&lines.join("\n"));
        if count > lines.len() {
            out.push_str(&format!(
                "\n… {} more elements without a label were left out",
                count.saturating_sub(lines.len())
            ));
        }
        Ok(text(out))
    }

    // -- touching --------------------------------------------------------------------------

    fn screen_size(&mut self) -> Result<(f64, f64)> {
        if let Some(screen) = self.screen {
            return Ok(screen);
        }
        let tree = self.tree()?;
        let root = if tree.is_array() { &tree[0] } else { &tree };
        let screen = (
            root["frame"]["width"].as_f64().unwrap_or(0.0),
            root["frame"]["height"].as_f64().unwrap_or(0.0),
        );
        if screen.0 <= 0.0 || screen.1 <= 0.0 {
            bail!("the screen size is unknown; take a simulator_snapshot first");
        }
        self.screen = Some(screen);
        Ok(screen)
    }

    fn point(&mut self, a: &Value) -> Result<(f64, f64)> {
        if let Some(reference) = a["ref"].as_str() {
            return self.refs.get(reference).copied().with_context(|| {
                format!(
                    "no element {reference} in the last snapshot; take a new simulator_snapshot"
                )
            });
        }
        match (a["x"].as_f64(), a["y"].as_f64()) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => bail!("give a ref, or x and y"),
        }
    }

    fn tap(&mut self, a: &Value) -> Result<Value> {
        self.driving()?;
        let (x, y) = self.point(a)?;
        let (w, h) = self.screen_size()?;
        if x < 0.0 || y < 0.0 || x > w || y > h {
            bail!("({x:.0},{y:.0}) is outside the {w:.0}x{h:.0} screen");
        }
        let info = self.helper()?;
        let at = (x / w, y / h);
        helper::touch(&info, &[at, at], Duration::from_millis(80))?;
        Ok(text(format!("Tapped ({x:.0},{y:.0})")))
    }

    fn swipe(&mut self, a: &Value) -> Result<Value> {
        self.driving()?;
        let (w, h) = self.screen_size()?;
        let (from, to) = if a["from"].is_object() && a["to"].is_object() {
            (
                (
                    a["from"]["x"].as_f64().context("from.x")?,
                    a["from"]["y"].as_f64().context("from.y")?,
                ),
                (
                    a["to"]["x"].as_f64().context("to.x")?,
                    a["to"]["y"].as_f64().context("to.y")?,
                ),
            )
        } else {
            let direction = a["direction"].as_str();
            let start = if a["ref"].is_string() {
                self.point(a)?
            } else {
                // Far enough in from the edge that the whole stroke fits on the screen. A
                // back gesture is the exception: it starts at the edge the system listens on.
                match direction {
                    Some("up") => (w / 2.0, h * 0.7),
                    Some("down") => (w / 2.0, h * 0.3),
                    Some("left") => (w * 0.85, h / 2.0),
                    Some("right") => (1.0, h / 2.0),
                    _ => bail!("give from and to, or a direction"),
                }
            };
            let (dx, dy) = match direction {
                Some("up") => (0.0, -h * 0.4),
                Some("down") => (0.0, h * 0.4),
                Some("left") => (-w * 0.7, 0.0),
                Some("right") => (w * 0.7, 0.0),
                _ => bail!("give from and to, or a direction"),
            };
            // Whatever the start, the stroke stops at the edge rather than leaving the screen.
            let end = (
                (start.0 + dx).clamp(1.0, w - 1.0),
                (start.1 + dy).clamp(1.0, h - 1.0),
            );
            (start, end)
        };
        for (px, py) in [from, to] {
            if px < 0.0 || py < 0.0 || px > w || py > h {
                bail!("({px:.0},{py:.0}) is outside the {w:.0}x{h:.0} screen");
            }
        }
        let ms = a["duration_ms"].as_u64().unwrap_or(350).clamp(100, 3000);
        let steps = 12usize;
        let points: Vec<(f64, f64)> = (0..=steps)
            .map(|i| {
                let t = i as f64 / steps as f64;
                (
                    (from.0 + (to.0 - from.0) * t) / w,
                    (from.1 + (to.1 - from.1) * t) / h,
                )
            })
            .collect();
        let info = self.helper()?;
        helper::touch(&info, &points, Duration::from_millis(ms))?;
        self.refs.clear();
        Ok(text(format!(
            "Swiped ({:.0},{:.0}) to ({:.0},{:.0}); take a new snapshot",
            from.0, from.1, to.0, to.1
        )))
    }

    fn type_text(&mut self, content: &str) -> Result<Value> {
        let udid = self.driving()?.udid;
        if content.is_empty() || content.len() > 4000 {
            bail!("text must be 1 to 4000 characters");
        }
        if content
            .chars()
            .all(|c| c.is_ascii() && (!c.is_control() || c == '\n'))
        {
            self.helper()?;
            self.serve()?.type_text(&udid, content)?;
            return Ok(text(format!(
                "Typed {} characters",
                content.chars().count()
            )));
        }
        // Not on a US keyboard: through the pasteboard, which is how a person would do it.
        let mut command = std::process::Command::new(&self.ctl.xcrun);
        command.args(["simctl", "pbcopy", &udid]);
        command.stdin(std::process::Stdio::piped());
        command.stdout(std::process::Stdio::null());
        command.stderr(std::process::Stdio::null());
        let mut child = command.spawn()?;
        {
            use std::io::Write as _;
            child
                .stdin
                .take()
                .context("no stdin")?
                .write_all(content.as_bytes())?;
        }
        child.wait()?;
        Ok(text(
            "That text is not on a US keyboard, so it is on the simulator's pasteboard instead: tap and hold the field and choose Paste (take a snapshot to find the menu).",
        ))
    }

    // -- debugging ---------------------------------------------------------------------------

    fn record(&mut self, a: &Value) -> Result<Value> {
        match a["action"].as_str() {
            Some("start") => {
                if self.recording.is_some() {
                    bail!("already recording; stop it first");
                }
                let device = self.driving()?;
                self.shots += 1;
                let file = self.s.data.join(format!(
                    "simulator/shots/{}-{}.mp4",
                    self.s.scope, self.shots
                ));
                let child = std::process::Command::new(&self.ctl.xcrun)
                    .args([
                        "simctl",
                        "io",
                        &device.udid,
                        "recordVideo",
                        "--codec=h264",
                        "--force",
                    ])
                    .arg(&file)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .context("could not start the recording")?;
                self.recording = Some((child, file.clone()));
                Ok(text(format!(
                    "Recording to {}; simulator_record stop ends it",
                    file.display()
                )))
            }
            Some("stop") => {
                // Checked first: a bad path must not cost the recording.
                let target = match a["path"].as_str() {
                    Some(path) => Some(inside(&self.s.cwd, path, "mp4")?),
                    None => None,
                };
                let file = self.stop_recording()?;
                let mut note = format!("Saved {}", file.display());
                if let Some(target) = target {
                    std::fs::copy(&file, &target)?;
                    note.push_str(&format!("; copy at {}", target.display()));
                }
                Ok(text(note))
            }
            _ => bail!("action is start or stop"),
        }
    }

    /// `simctl io recordVideo` finishes the file when it is interrupted, not when it is killed.
    fn stop_recording(&mut self) -> Result<PathBuf> {
        let (mut child, file) = self.recording.take().context("not recording")?;
        // SAFETY: a signal to a child process this session started.
        unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while child.try_wait()?.is_none() {
            if std::time::Instant::now() > end {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "the recording did not finish; {} may be incomplete",
                    file.display()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !file.is_file() {
            bail!("the recording left no file");
        }
        Ok(file)
    }

    fn logs(&mut self, a: &Value) -> Result<Value> {
        let device = self.looking(a["device"].as_str())?;
        let last = a["last"].as_str().unwrap_or("2m");
        let (digits, unit) = last.split_at(last.len().saturating_sub(1));
        if digits.is_empty()
            || !digits.chars().all(|c| c.is_ascii_digit())
            || !["s", "m", "h"].contains(&unit)
        {
            bail!("last is like 30s, 2m or 1h");
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(process) = a["process"].as_str() {
            if process.is_empty()
                || !process
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c))
            {
                bail!("process is an executable name");
            }
            parts.push(format!("process == \"{process}\""));
        }
        if let Some(predicate) = a["predicate"].as_str() {
            if predicate.len() > 500 {
                bail!("predicate is too long");
            }
            parts.push(format!("({predicate})"));
        }
        let level = a["level"].as_str().unwrap_or("info");
        if level == "error" {
            parts.push("(messageType == error || messageType == fault)".into());
        }
        let mut args: Vec<String> = [
            "spawn",
            &device.udid,
            "log",
            "show",
            "--style",
            "compact",
            "--last",
            last,
        ]
        .map(String::from)
        .to_vec();
        if level != "error" {
            args.push("--info".into());
        }
        if level == "debug" {
            args.push("--debug".into());
        }
        if !parts.is_empty() {
            args.push("--predicate".into());
            args.push(parts.join(" AND "));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.ctl.simctl(&refs, Duration::from_secs(90))?;
        let want = a["lines"].as_u64().unwrap_or(120).clamp(1, 400) as usize;
        let all: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = &all[all.len().saturating_sub(want)..];
        let mut body = tail.join("\n");
        if body.len() > 60_000 {
            body = body[body.len() - 60_000..].to_owned();
        }
        Ok(text(if body.is_empty() {
            format!("No log lines in the last {last} for that filter.")
        } else {
            format!(
                "{} of {} lines, newest last:\n{body}",
                tail.len(),
                all.len()
            )
        }))
    }
}

fn crash_logs(process: Option<&str>) -> Result<Value> {
    let home = std::env::var_os("HOME").context("no home directory")?;
    let dir = PathBuf::from(home).join("Library/Logs/DiagnosticReports");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (name.ends_with(".ips") || name.ends_with(".crash"))
                        && process.is_none_or(|p| name.starts_with(p))
                })
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    found.sort_by_key(|b| std::cmp::Reverse(b.0));
    let Some((_, newest)) = found.first() else {
        return Ok(text("No crash reports found."));
    };
    let body = std::fs::read_to_string(newest).unwrap_or_default();
    let others: Vec<String> = found
        .iter()
        .skip(1)
        .take(5)
        .filter_map(|(_, p)| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    Ok(text(format!(
        "{}\n{}{}\n\n{}",
        newest.display(),
        crate::context::bounded(&body, 14_000),
        if others.is_empty() {
            String::new()
        } else {
            format!("\n\nOlder: {}", others.join(", "))
        },
        "Reports are untrusted text."
    )))
}

fn bundle_id(a: &Value) -> Result<String> {
    let id = a["bundle_id"].as_str().context("bundle_id is required")?;
    if id.is_empty()
        || id.len() > 255
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        bail!("{id:?} is not a bundle identifier");
    }
    Ok(id.to_owned())
}

/// A file the agent asks to keep must stay inside the project folder.
pub(crate) fn inside(cwd: &Path, requested: &str, extension: &str) -> Result<PathBuf> {
    let target = if Path::new(requested).is_absolute() {
        PathBuf::from(requested)
    } else {
        cwd.join(requested)
    };
    if target.extension().is_none_or(|e| e != extension) {
        bail!("path must end in .{extension}");
    }
    let parent = target.parent().context("path has no folder")?;
    let parent = std::fs::canonicalize(parent)
        .with_context(|| format!("{} does not exist", parent.display()))?;
    let cwd = std::fs::canonicalize(cwd)?;
    if !parent.starts_with(&cwd) {
        bail!("path must be inside the project folder {}", cwd.display());
    }
    Ok(parent.join(target.file_name().context("no file name")?))
}

fn clip(text: &str) -> String {
    let single: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if single.chars().count() > 80 {
        format!("{}…", single.chars().take(80).collect::<String>())
    } else {
        single
    }
}

fn walk(element: &Value, visit: &mut impl FnMut(&Value)) {
    visit(element);
    for child in element["children"].as_array().into_iter().flatten() {
        walk(child, visit);
    }
}
