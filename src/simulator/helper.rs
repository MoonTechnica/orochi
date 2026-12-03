//! serve-sim (<https://github.com/EvanBacon/serve-sim>, Apache-2.0): the one helper per
//! simulator that reads its framebuffer, injects touches and reads its accessibility tree,
//! through the private frameworks Xcode ships. Orochi never links them: when Xcode changes
//! them, serve-sim is what follows, and Orochi's end is a loopback socket.
//!
//! Started detached and never with `--allow-exec` (that opens a host shell) nor on a
//! non-loopback address; the helper has no sign-in of its own, so loopback is the whole of
//! its boundary and nothing here exposes it further.
use super::{
    ctl::{self, Output},
    net,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(Debug, Clone)]
pub struct Info {
    pub url: String,
    pub ws: String,
}

#[derive(Debug, Clone)]
pub struct ServeSim {
    pub script: PathBuf,
    pub node: Option<PathBuf>,
    pub path: OsString,
}

impl ServeSim {
    fn command(&self) -> Command {
        let mut command = if self.script.extension().is_some_and(|e| e == "js") {
            let mut c = Command::new(self.node.as_deref().unwrap_or(Path::new("node")));
            c.arg(&self.script);
            c
        } else {
            Command::new(&self.script)
        };
        command.env("PATH", &self.path);
        command
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<Output> {
        let mut command = self.command();
        command.args(args);
        ctl::run(&mut command, timeout)
    }

    fn info(value: &Value) -> Option<Info> {
        Some(Info {
            url: value["url"].as_str()?.to_owned(),
            ws: value["wsUrl"].as_str()?.to_owned(),
        })
    }

    /// The helper for a device when one is running.
    pub fn running(&self, udid: &str) -> Option<Info> {
        let output = self
            .run(&["--list", "-q", udid], Duration::from_secs(20))
            .ok()?;
        let value: Value = serde_json::from_str(output.stdout.trim().lines().last()?).ok()?;
        (value["running"] == true)
            .then(|| Self::info(&value))
            .flatten()
    }

    /// The running helper, or a new one. The second value says whether this call started it.
    pub fn ensure(&self, udid: &str) -> Result<(Info, bool)> {
        if let Some(info) = self.running(udid) {
            return Ok((info, false));
        }
        let output = self.run(
            &["--detach", "-q", "--exit-on-simulator-shutdown", udid],
            Duration::from_secs(90),
        )?;
        if output.code != Some(0) {
            bail!(
                "serve-sim did not start: {}",
                crate::context::bounded(
                    if output.stderr.trim().is_empty() {
                        output.stdout.trim()
                    } else {
                        output.stderr.trim()
                    },
                    800
                )
            );
        }
        let line = output
            .stdout
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .context("serve-sim printed no address")?;
        let info = Self::info(&serde_json::from_str(line)?)
            .context("serve-sim printed no address for the simulator")?;
        Ok((info, true))
    }

    pub fn kill(&self, udid: &str) {
        let _ = self.run(&["--kill", udid], Duration::from_secs(20));
    }

    /// Hardware buttons and typing go through the CLI: it knows the key and HID tables.
    pub fn button(&self, udid: &str, name: &str) -> Result<()> {
        self.checked(&["button", name, "-d", udid])
    }
    pub fn type_text(&self, udid: &str, text: &str) -> Result<()> {
        self.checked(&["type", "-d", udid, "--", text])
    }
    /// Reconnects Device Hub's touch and keyboard services, which Xcode 27 can drop. serve-sim
    /// does it by restarting SpringBoard, which closes the apps that are running.
    pub fn repair_input(&self, udid: &str) -> Result<()> {
        self.checked(&["repair-input", "-d", udid])
    }
    pub fn rotate(&self, udid: &str, orientation: &str) -> Result<()> {
        self.checked(&["rotate", orientation, "-d", udid])
    }
    fn checked(&self, args: &[&str]) -> Result<()> {
        let output = self.run(args, Duration::from_secs(30))?;
        if output.code != Some(0) {
            bail!(
                "serve-sim {} failed: {}",
                args[0],
                crate::context::bounded(
                    if output.stderr.trim().is_empty() {
                        output.stdout.trim()
                    } else {
                        output.stderr.trim()
                    },
                    500
                )
            );
        }
        Ok(())
    }
}

impl Info {
    /// The screen as a stream of JPEGs (`multipart/x-mixed-replace`), which an `<img>` plays.
    /// Only ever on this machine.
    pub fn stream(&self, udid: &str) -> String {
        format!(
            "{}/helper/{udid}/stream.mjpeg",
            self.url.trim_end_matches('/')
        )
    }
}

/// The accessibility tree, as serve-sim serves it: nested elements with frames in points.
pub fn tree(info: &Info, udid: &str) -> Result<Value> {
    let body = net::get(
        &format!("{}/helper/{udid}/ax", info.url.trim_end_matches('/')),
        Duration::from_secs(15),
    )?;
    serde_json::from_str(&body).context("the accessibility tree was not JSON")
}

/// Touch events at normalized (0..1) coordinates, one connection for the whole gesture.
pub fn touch(info: &Info, points: &[(f64, f64)], total: Duration) -> Result<()> {
    if points.len() < 2 {
        bail!("a gesture needs a start and an end");
    }
    let mut socket = net::Socket::open(&info.ws, Duration::from_secs(10))?;
    let at = |kind: &str, (x, y): (f64, f64)| json!({"type": kind, "x": x.clamp(0.0, 1.0), "y": y.clamp(0.0, 1.0)});
    let gap = total / (points.len() as u32).max(1);
    socket.send(3, &at("begin", points[0]))?;
    for point in &points[1..points.len() - 1] {
        std::thread::sleep(gap);
        socket.send(3, &at("move", *point))?;
    }
    std::thread::sleep(gap);
    socket.send(3, &at("end", points[points.len() - 1]))?;
    // The helper handles messages in order; closing at once would drop the last one.
    std::thread::sleep(Duration::from_millis(80));
    Ok(())
}
