//! The `emulator_*` tools one agent session is given: pick an emulator and hold it, look at it
//! (screenshot, the screen as text with refs), act on it (tap, swipe, type, keys), and run the
//! app being built (install, launch, logs). One driver per emulator, by the same lease the iOS
//! Simulator uses.
use super::adb::{Adb, Emulator, is_package, quote};
use crate::simulator::lease::{self, Lease};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, time::Duration};

/// What a read-only seat may use: looking, never touching.
const LOOK: &[&str] = &[
    "emulator_devices",
    "emulator_screenshot",
    "emulator_snapshot",
    "emulator_logs",
];

pub fn definitions(read_only: bool) -> Vec<Value> {
    let device = json!({"type": "string", "description": "An emulator's serial (emulator-5554) or virtual device name. Optional once attached."});
    let point = json!({"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}}, "required": ["x", "y"]});
    let all = vec![
        tool(
            "emulator_devices",
            "List the Android emulators on this machine: the ones running (by serial) and the virtual devices that are not, and which one this session is on.",
            json!({}),
        ),
        tool(
            "emulator_attach",
            "Choose the emulator this session works on (starting a virtual device that is not running, which takes a minute or two) and take it exclusively, so no other agent taps the same screen. Without `device`, the one running emulator is used.",
            json!({"device": device.clone()}),
        ),
        tool(
            "emulator_release",
            "Let go of the emulator, so another agent can use it. `shutdown` also stops it.",
            json!({"shutdown": {"type": "boolean"}}),
        ),
        tool(
            "emulator_screenshot",
            "Take a screenshot. It comes back as an image and is also saved to a file whose path is in the text; `path` (a .png inside the project folder) keeps a copy for share_file.",
            json!({"device": device.clone(), "path": {"type": "string"}}),
        ),
        tool(
            "emulator_snapshot",
            "Read the screen as text: the visible elements with their class, text, description, resource id, state and position, each with a ref (e1, e2…). Prefer this to a screenshot for knowing what is there, and act on the refs. Positions are in pixels.",
            json!({"device": device.clone()}),
        ),
        tool(
            "emulator_tap",
            "Tap an element by its ref from the last snapshot, or a point (x, y in pixels). `long` holds it. Take a new snapshot after the screen changes.",
            json!({"ref": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}, "long": {"type": "boolean"}}),
        ),
        tool(
            "emulator_swipe",
            "Drag a finger. Give `from` and `to` points, or a `direction` (the way the finger moves: up to see content further down) from the middle of the screen or from `ref`.",
            json!({"from": point.clone(), "to": point, "direction": {"type": "string", "enum": ["up", "down", "left", "right"]}, "ref": {"type": "string"}, "duration_ms": {"type": "integer"}}),
        ),
        tool(
            "emulator_type",
            "Type into the focused field (ASCII text; focus the field with emulator_tap first).",
            json!({"text": {"type": "string"}}),
        ),
        tool(
            "emulator_key",
            "Press a key: back, home, app_switch, enter, delete, tab, escape, menu, search, power, volume_up, volume_down.",
            json!({"name": {"type": "string"}}),
        ),
        tool(
            "emulator_rotate",
            "Set the orientation.",
            json!({"orientation": {"type": "string", "enum": ["portrait", "landscape", "portrait_upside_down", "landscape_right"]}}),
        ),
        tool(
            "emulator_open_url",
            "Open a URL or deep link (an app link, a custom scheme, a web address).",
            json!({"url": {"type": "string"}}),
        ),
        tool(
            "emulator_install_app",
            "Install a built .apk (e.g. ./gradlew assembleDebug, then app/build/outputs/apk/debug/app-debug.apk). Replaces an installed one.",
            json!({"path": {"type": "string"}}),
        ),
        tool(
            "emulator_launch_app",
            "Launch an installed app by package name, restarting it if it runs. `activity` names one (e.g. .MainActivity); without it the launcher activity starts.",
            json!({"package": {"type": "string"}, "activity": {"type": "string"}, "keep_running": {"type": "boolean", "description": "Do not restart a running app."}}),
        ),
        tool(
            "emulator_terminate_app",
            "Stop an app.",
            json!({"package": {"type": "string"}}),
        ),
        tool(
            "emulator_logs",
            "Read the recent log (logcat), the way to see what an app printed or why it crashed. `package` keeps the lines of that app's process; `level` is the lowest to keep.",
            json!({"device": device, "package": {"type": "string"}, "level": {"type": "string", "enum": ["verbose", "debug", "info", "warn", "error"]}, "lines": {"type": "integer"}}),
        ),
    ];
    all.into_iter()
        .filter(|t| !read_only || LOOK.contains(&t["name"].as_str().unwrap_or("")))
        .collect()
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({"name": name, "description": description,
        "inputSchema": {"type": "object", "properties": properties}})
}
fn text(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}]})
}
fn error(text: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": true})
}

pub struct Settings {
    pub data: PathBuf,
    pub scope: String,
    pub read_only: bool,
    pub cwd: PathBuf,
    pub boot: bool,
    pub adb: Adb,
}

struct Attached {
    serial: String,
    name: String,
    _lease: Option<Lease>,
}

pub struct Session {
    s: Settings,
    attached: Option<Attached>,
    refs: HashMap<String, (i64, i64)>,
    screen: Option<(i64, i64)>,
    shots: u32,
}

/// The lease key of an emulator, beside the iOS simulators' UDIDs.
pub fn lease_key(serial: &str) -> String {
    format!("android-{serial}")
}

impl Session {
    pub fn new(settings: Settings) -> Self {
        let _ = std::fs::create_dir_all(settings.data.join("emulator/shots"));
        Self {
            s: settings,
            attached: None,
            refs: HashMap::new(),
            screen: None,
            shots: 0,
        }
    }

    pub fn call(&mut self, name: &str, args: &Value) -> Value {
        if self.s.read_only && !LOOK.contains(&name) {
            return error(format!("{name} is not available to a read-only seat"));
        }
        match self.dispatch(name, args) {
            Ok(value) => value,
            Err(e) => error(format!("{e:#}")),
        }
    }

    pub fn end(&mut self) {
        self.attached = None;
    }

    fn quick(&self) -> Duration {
        Duration::from_secs(30)
    }

    fn dispatch(&mut self, name: &str, a: &Value) -> Result<Value> {
        match name {
            "emulator_devices" => self.devices(),
            "emulator_attach" => {
                let (serial, name) = self.attach(a["device"].as_str(), !self.s.read_only)?;
                Ok(text(format!("On {serial} — {name}")))
            }
            "emulator_release" => {
                let attached = self.attached.take().context("no emulator is attached")?;
                if a["shutdown"].as_bool().unwrap_or(false) {
                    self.s.adb.kill(&attached.serial)?;
                    return Ok(text(format!("Released and stopped {}", attached.serial)));
                }
                Ok(text(format!("Released {}", attached.serial)))
            }
            "emulator_screenshot" => self.screenshot(a),
            "emulator_snapshot" => self.snapshot(a),
            "emulator_tap" => {
                let serial = self.driving()?;
                let (x, y) = self.point(a)?;
                let line = if a["long"].as_bool().unwrap_or(false) {
                    format!("input swipe {x} {y} {x} {y} 800")
                } else {
                    format!("input tap {x} {y}")
                };
                self.s.adb.shell(&serial, &line, self.quick())?;
                Ok(text(format!("Tapped ({x}, {y})")))
            }
            "emulator_swipe" => self.swipe(a),
            "emulator_type" => {
                let typed = a["text"].as_str().context("text is required")?;
                if typed.is_empty() || typed.len() > 2000 {
                    bail!("text must be 1 to 2000 characters");
                }
                if !typed.chars().all(|c| c.is_ascii() && !c.is_ascii_control()) {
                    bail!("only ASCII text can be typed into an emulator");
                }
                let serial = self.driving()?;
                // `input text` reads %s as a space.
                let line = format!("input text {}", quote(&typed.replace(' ', "%s")));
                self.s.adb.shell(&serial, &line, self.quick())?;
                Ok(text(format!("Typed {} characters", typed.chars().count())))
            }
            "emulator_key" => {
                const KEYS: &[(&str, u32)] = &[
                    ("back", 4),
                    ("home", 3),
                    ("app_switch", 187),
                    ("enter", 66),
                    ("delete", 67),
                    ("tab", 61),
                    ("escape", 111),
                    ("menu", 82),
                    ("search", 84),
                    ("power", 26),
                    ("volume_up", 24),
                    ("volume_down", 25),
                ];
                let key = a["name"].as_str().unwrap_or("back");
                let code = KEYS.iter().find(|(n, _)| *n == key).map(|(_, c)| *c);
                let Some(code) = code else {
                    let names: Vec<&str> = KEYS.iter().map(|(n, _)| *n).collect();
                    bail!("key must be one of {}", names.join(", "));
                };
                let serial = self.driving()?;
                self.s
                    .adb
                    .shell(&serial, &format!("input keyevent {code}"), self.quick())?;
                self.refs.clear();
                Ok(text(format!("Pressed {key}")))
            }
            "emulator_rotate" => {
                let rotation = match a["orientation"].as_str().unwrap_or("") {
                    "portrait" => 0,
                    "landscape" => 1,
                    "portrait_upside_down" => 2,
                    "landscape_right" => 3,
                    _ => bail!(
                        "orientation is portrait, landscape, portrait_upside_down or landscape_right"
                    ),
                };
                let serial = self.driving()?;
                self.s.adb.shell(
                    &serial,
                    &format!("settings put system accelerometer_rotation 0 && settings put system user_rotation {rotation}"),
                    self.quick(),
                )?;
                self.refs.clear();
                self.screen = None;
                Ok(text("Rotated; take a new snapshot"))
            }
            "emulator_open_url" => {
                let url = a["url"].as_str().context("url is required")?;
                if url.len() > 2048 || url.chars().any(char::is_control) || !url.contains(':') {
                    bail!("that is not a URL");
                }
                let serial = self.driving()?;
                self.s.adb.shell(
                    &serial,
                    &format!(
                        "am start -W -a android.intent.action.VIEW -d {}",
                        quote(url)
                    ),
                    self.quick(),
                )?;
                self.refs.clear();
                Ok(text(format!("Opened {url}")))
            }
            "emulator_install_app" => {
                let path = PathBuf::from(a["path"].as_str().context("path is required")?);
                if !path.is_absolute() {
                    bail!("path must be absolute");
                }
                if !path.is_file() || path.extension().is_none_or(|e| e != "apk") {
                    bail!("{} is not an .apk", path.display());
                }
                let serial = self.driving()?;
                self.s.adb.run(
                    Some(&serial),
                    &["install", "-r", "-t", &path.to_string_lossy()],
                    Duration::from_secs(300),
                )?;
                Ok(text(format!("Installed {}", path.display())))
            }
            "emulator_launch_app" => {
                let package = package(a)?;
                let serial = self.driving()?;
                if !a["keep_running"].as_bool().unwrap_or(false) {
                    self.s
                        .adb
                        .shell(&serial, &format!("am force-stop {package}"), self.quick())?;
                }
                let out = match a["activity"].as_str().filter(|s| !s.is_empty()) {
                    Some(activity) => {
                        if !activity
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._$".contains(c))
                        {
                            bail!("{activity} is not an activity name");
                        }
                        self.s.adb.shell(
                            &serial,
                            &format!("am start -W -n {package}/{activity}"),
                            Duration::from_secs(60),
                        )?
                    }
                    None => self.s.adb.shell(
                        &serial,
                        &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1"),
                        Duration::from_secs(60),
                    )?,
                };
                if out.contains("No activities found") || out.contains("Error:") {
                    bail!("{package} could not be launched: {}", out.trim());
                }
                self.refs.clear();
                Ok(text(format!("Launched {package}")))
            }
            "emulator_terminate_app" => {
                let package = package(a)?;
                let serial = self.driving()?;
                self.s
                    .adb
                    .shell(&serial, &format!("am force-stop {package}"), self.quick())?;
                Ok(text(format!("Stopped {package}")))
            }
            "emulator_logs" => self.logs(a),
            other => bail!("no such tool: {other}"),
        }
    }

    fn devices(&self) -> Result<Value> {
        let all = self.s.adb.emulators()?;
        if all.is_empty() {
            bail!("no emulators: make a virtual device in Android Studio > Device Manager");
        }
        let on = self.attached.as_ref().map(|a| a.serial.clone());
        let mut out = String::new();
        for e in &all {
            let mark = if on.is_some() && e.serial == on {
                "  <- this session"
            } else {
                ""
            };
            out.push_str(&format!("{}{mark}\n", e.line()));
        }
        Ok(text(out))
    }

    fn pick(&self, all: &[Emulator], query: Option<&str>) -> Result<Emulator> {
        if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) {
            let query = query
                .strip_prefix("android-avd:")
                .or_else(|| query.strip_prefix("android:"))
                .unwrap_or(query);
            return all
                .iter()
                .find(|e| {
                    e.serial.as_deref() == Some(query)
                        || e.avd.as_deref() == Some(query)
                        || e.name.eq_ignore_ascii_case(query)
                })
                .cloned()
                .with_context(|| {
                    format!("no emulator is called {query}; emulator_devices lists them")
                });
        }
        let running: Vec<&Emulator> = all.iter().filter(|e| e.serial.is_some()).collect();
        match running.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!(
                "no emulator is running; name a virtual device with emulator_attach (emulator_devices lists them)"
            ),
            _ => bail!("several emulators are running; name one with emulator_attach"),
        }
    }

    /// Chooses the emulator, starting it when it is not running (and booting is allowed), and
    /// takes it when this session will drive it.
    fn attach(&mut self, query: Option<&str>, drive: bool) -> Result<(String, String)> {
        if let Some(a) = &self.attached
            && query.is_none()
        {
            return Ok((a.serial.clone(), a.name.clone()));
        }
        let all = self.s.adb.emulators()?;
        let chosen = self.pick(&all, query)?;
        let serial = match &chosen.serial {
            Some(serial) => serial.clone(),
            None => {
                if !self.s.boot {
                    bail!(
                        "{} is not running, and starting one is turned off (android.boot)",
                        chosen.name
                    );
                }
                let avd = chosen.avd.as_deref().context("no virtual device")?;
                self.s.adb.boot(avd, Duration::from_secs(300))?
            }
        };
        let lease = if drive {
            Some(
                lease::take(
                    &self.s.data,
                    &lease_key(&serial),
                    &format!("{}\n{}", self.s.scope, self.s.cwd.display()),
                )
                .map_err(|e| anyhow::anyhow!(e.to_string().replace("simulator_", "emulator_")))?,
            )
        } else {
            None
        };
        self.refs.clear();
        self.screen = None;
        self.attached = Some(Attached {
            serial: serial.clone(),
            name: chosen.name.clone(),
            _lease: lease,
        });
        Ok((serial, chosen.name))
    }

    /// The emulator this session drives, attaching the only running one when none is yet.
    fn driving(&mut self) -> Result<String> {
        if let Some(person) = lease::person_driving(&self.s.data, &self.current_key()) {
            let _ = person;
            bail!(
                "the person is using this emulator from their phone; wait a moment and try again"
            );
        }
        if let Some(a) = &self.attached
            && a._lease.is_some()
        {
            return Ok(a.serial.clone());
        }
        self.attached = None;
        Ok(self.attach(None, true)?.0)
    }

    fn current_key(&self) -> String {
        self.attached
            .as_ref()
            .map_or_else(String::new, |a| lease_key(&a.serial))
    }

    /// The emulator to look at: the attached one, a named one, or the only one running.
    fn looking(&mut self, query: Option<&str>) -> Result<String> {
        if query.is_none()
            && let Some(a) = &self.attached
        {
            return Ok(a.serial.clone());
        }
        let all = self.s.adb.emulators()?;
        let chosen = self.pick(&all, query)?;
        chosen
            .serial
            .with_context(|| format!("{} is not running", chosen.name))
    }

    fn screenshot(&mut self, a: &Value) -> Result<Value> {
        let serial = self.looking(a["device"].as_str())?;
        let save = match a["path"].as_str() {
            Some(p) => Some(crate::simulator::tools::inside(&self.s.cwd, p, "png")?),
            None => None,
        };
        let png = self.s.adb.screenshot(&serial)?;
        self.shots += 1;
        let file = self.s.data.join(format!(
            "emulator/shots/{}-{}.png",
            self.s.scope, self.shots
        ));
        std::fs::write(&file, &png)?;
        let mut note = format!("{serial} — saved to {}", file.display());
        if let Some(target) = save {
            std::fs::write(&target, &png)?;
            note.push_str(&format!("; copy at {}", target.display()));
        }
        Ok(json!({"content": [
            {"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(&png), "mimeType": "image/png"},
            {"type": "text", "text": note}]}))
    }

    fn snapshot(&mut self, a: &Value) -> Result<Value> {
        let serial = self.looking(a["device"].as_str())?;
        // Right after a start the dump can fail while the screen settles: asked a few times.
        let mut nodes = Vec::new();
        let mut last = None;
        for attempt in 0..4 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            match self.s.adb.shell(
                &serial,
                "uiautomator dump /sdcard/orochi-ui.xml >/dev/null && cat /sdcard/orochi-ui.xml",
                Duration::from_secs(30),
            ) {
                Ok(xml) => {
                    nodes = parse(&xml);
                    if !nodes.is_empty() {
                        break;
                    }
                }
                Err(error) => last = Some(error),
            }
        }
        if nodes.is_empty()
            && let Some(error) = last
        {
            return Err(error.context("the screen could not be read"));
        }
        if nodes.is_empty() {
            bail!("the screen could not be read (is it locked or still starting?)");
        }
        self.refs.clear();
        let mut out = String::new();
        let mut shown = 0;
        // Indented from the shallowest element shown, not from the window's root.
        let base = nodes
            .iter()
            .filter(|n| !n.text.is_empty() || !n.desc.is_empty() || n.clickable || n.scrollable)
            .map(|n| n.depth)
            .min()
            .unwrap_or(0);
        for node in &nodes {
            if node.bounds.0 == node.bounds.2 && node.bounds.1 == node.bounds.3 {
                continue;
            }
            let interesting = !node.text.is_empty()
                || !node.desc.is_empty()
                || node.clickable
                || node.scrollable
                || node.checkable
                || node.editable;
            if !interesting {
                continue;
            }
            shown += 1;
            if shown > 300 {
                out.push_str("… more elements left out\n");
                break;
            }
            let id = format!("e{shown}");
            let (x, y) = node.center();
            self.refs.insert(id.clone(), (x, y));
            let mut line = format!(
                "{}{id} {}",
                "  ".repeat(node.depth.saturating_sub(base).min(6)),
                node.class
            );
            if !node.text.is_empty() {
                line.push_str(&format!(" \"{}\"", clip(&node.text)));
            }
            if !node.desc.is_empty() {
                line.push_str(&format!(" desc=\"{}\"", clip(&node.desc)));
            }
            if !node.id.is_empty() {
                line.push_str(&format!(
                    " id={}",
                    node.id.rsplit('/').next().unwrap_or(&node.id)
                ));
            }
            let mut flags = Vec::new();
            for (on, name) in [
                (node.clickable, "clickable"),
                (node.editable, "editable"),
                (node.scrollable, "scrollable"),
                (node.checkable && node.checked, "checked"),
                (node.checkable && !node.checked, "unchecked"),
                (node.focused, "focused"),
                (!node.enabled, "disabled"),
            ] {
                if on {
                    flags.push(name);
                }
            }
            if !flags.is_empty() {
                line.push_str(&format!(" [{}]", flags.join(", ")));
            }
            line.push_str(&format!(
                " @ ({x}, {y}) {}x{}\n",
                node.bounds.2 - node.bounds.0,
                node.bounds.3 - node.bounds.1
            ));
            out.push_str(&line);
        }
        // The dump's root is the top window, which a dialog makes smaller than the screen.
        if self.screen.is_none() {
            self.screen = self.size(&serial).ok();
        }
        if let Some((w, h)) = self.screen {
            out.insert_str(0, &format!("{serial}, screen {w}x{h} pixels\n"));
        }
        Ok(text(out))
    }

    fn point(&self, a: &Value) -> Result<(i64, i64)> {
        if let Some(r) = a["ref"].as_str() {
            return self
                .refs
                .get(r)
                .copied()
                .with_context(|| format!("no element {r}; take a new emulator_snapshot"));
        }
        match (a["x"].as_f64(), a["y"].as_f64()) {
            (Some(x), Some(y)) if x >= 0.0 && y >= 0.0 => Ok((x.round() as i64, y.round() as i64)),
            _ => bail!("give a ref, or x and y"),
        }
    }

    fn swipe(&mut self, a: &Value) -> Result<Value> {
        let serial = self.driving()?;
        let duration = a["duration_ms"].as_u64().unwrap_or(300).clamp(50, 5000);
        let (from, to) = match (a["from"].is_object(), a["direction"].as_str()) {
            (true, _) => {
                let p = |v: &Value| -> Result<(i64, i64)> {
                    Ok((
                        v["x"].as_f64().context("x")?.round() as i64,
                        v["y"].as_f64().context("y")?.round() as i64,
                    ))
                };
                (p(&a["from"])?, p(&a["to"])?)
            }
            (false, Some(direction)) => {
                let (w, h) = match self.screen {
                    Some(size) => size,
                    None => self.size(&serial)?,
                };
                let start = if a["ref"].is_string() {
                    self.point(a)?
                } else {
                    (w / 2, h / 2)
                };
                let (dx, dy) = match direction {
                    "up" => (0, -h / 3),
                    "down" => (0, h / 3),
                    "left" => (-w / 3, 0),
                    "right" => (w / 3, 0),
                    _ => bail!("direction is up, down, left or right"),
                };
                let end = (
                    (start.0 + dx).clamp(1, w - 1),
                    (start.1 + dy).clamp(1, h - 1),
                );
                (start, end)
            }
            _ => bail!("give from and to, or a direction"),
        };
        self.s.adb.shell(
            &serial,
            &format!(
                "input swipe {} {} {} {} {duration}",
                from.0, from.1, to.0, to.1
            ),
            self.quick(),
        )?;
        self.refs.clear();
        Ok(text(format!(
            "Swiped from ({}, {}) to ({}, {})",
            from.0, from.1, to.0, to.1
        )))
    }

    fn size(&self, serial: &str) -> Result<(i64, i64)> {
        let out = self.s.adb.shell(serial, "wm size", self.quick())?;
        let size = out
            .lines()
            .rev()
            .find_map(|l| l.split(':').nth(1))
            .context("no screen size")?;
        let (w, h) = size.trim().split_once('x').context("no screen size")?;
        Ok((w.trim().parse()?, h.trim().parse()?))
    }

    fn logs(&mut self, a: &Value) -> Result<Value> {
        let serial = self.looking(a["device"].as_str())?;
        let lines = a["lines"].as_u64().unwrap_or(200).clamp(1, 2000);
        let level = match a["level"].as_str().unwrap_or("verbose") {
            "verbose" => "V",
            "debug" => "D",
            "info" => "I",
            "warn" => "W",
            "error" => "E",
            _ => bail!("level is verbose, debug, info, warn or error"),
        };
        // The level filters first and only then are the last lines kept, so a few errors are
        // not lost behind thousands of other lines.
        let mut line = format!("logcat -d '*:{level}' | tail -n {lines}");
        if a["package"].is_string() {
            let package = package(a)?;
            let pid = self
                .s
                .adb
                .shell(&serial, &format!("pidof {package}"), self.quick())
                .unwrap_or_default();
            let pid = pid.split_whitespace().next().unwrap_or("").to_owned();
            if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
                bail!("{package} is not running; launch it, or read the log without package");
            }
            line = format!("logcat -d --pid={pid} '*:{level}' | tail -n {lines}");
        }
        let out = self.s.adb.shell(&serial, &line, self.quick())?;
        Ok(text(if out.trim().is_empty() {
            "(nothing logged)".into()
        } else {
            out
        }))
    }
}

fn package(a: &Value) -> Result<String> {
    let name = a["package"].as_str().context("package is required")?;
    if !is_package(name) {
        bail!("{name} is not a package name");
    }
    Ok(name.to_owned())
}

fn clip(text: &str) -> String {
    let one: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if one.chars().count() > 80 {
        format!("{}…", one.chars().take(80).collect::<String>())
    } else {
        one
    }
}

#[derive(Debug, Default)]
pub struct Node {
    pub depth: usize,
    pub class: String,
    pub text: String,
    pub desc: String,
    pub id: String,
    pub bounds: (i64, i64, i64, i64),
    pub clickable: bool,
    pub scrollable: bool,
    pub checkable: bool,
    pub checked: bool,
    pub editable: bool,
    pub focused: bool,
    pub enabled: bool,
}

impl Node {
    fn center(&self) -> (i64, i64) {
        (
            (self.bounds.0 + self.bounds.2) / 2,
            (self.bounds.1 + self.bounds.3) / 2,
        )
    }
}

/// `uiautomator dump`'s XML, read as the flat list of its nodes with their depth. The format is
/// a fixed set of attributes on `<node>` elements, so a small reader does.
pub fn parse(xml: &str) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut depth: i64 = -1;
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix("/node") {
            depth -= 1;
            rest = after;
            continue;
        }
        let Some(after) = rest.strip_prefix("node") else {
            continue;
        };
        let Some(end) = after.find('>') else { break };
        let tag = &after[..end];
        let closed = tag.trim_end().ends_with('/');
        depth += 1;
        let attr = |name: &str| -> String {
            let key = format!(" {name}=\"");
            tag.find(&key)
                .and_then(|i| {
                    let v = &tag[i + key.len()..];
                    v.find('"').map(|j| unescape(&v[..j]))
                })
                .unwrap_or_default()
        };
        let flag = |name: &str| attr(name) == "true";
        let bounds = attr("bounds");
        let numbers: Vec<i64> = bounds
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        let class = attr("class");
        nodes.push(Node {
            depth: depth.max(0) as usize,
            class: class.rsplit('.').next().unwrap_or(&class).to_owned(),
            text: attr("text"),
            desc: attr("content-desc"),
            id: attr("resource-id"),
            bounds: match numbers.as_slice() {
                [a, b, c, d] => (*a, *b, *c, *d),
                _ => (0, 0, 0, 0),
            },
            clickable: flag("clickable") || flag("long-clickable"),
            scrollable: flag("scrollable"),
            checkable: flag("checkable"),
            checked: flag("checked"),
            editable: class.ends_with("EditText"),
            focused: flag("focused"),
            enabled: attr("enabled") != "false",
        });
        if closed {
            depth -= 1;
        }
        rest = &after[end..];
    }
    nodes
}

fn unescape(value: &str) -> String {
    value
        .replace("&#10;", "\n")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
