//! `xcrun simctl`: which simulators exist, boot one, install, launch, look, read its log.
//! Nothing here needs a private API; it is what Xcode itself ships.
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const DEFAULT_XCRUN: &str = "/usr/bin/xcrun";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    pub state: String,
    /// `iOS 27.0`.
    pub runtime: String,
    /// What a copy of it is made from: `…SimDeviceType.iPhone-17e`, `…SimRuntime.iOS-27-2`.
    pub type_id: String,
    pub runtime_id: String,
}
impl Device {
    pub fn booted(&self) -> bool {
        self.state == "Booted"
    }
    pub fn line(&self) -> String {
        format!(
            "{} — {} ({}, {})",
            self.udid, self.name, self.runtime, self.state
        )
    }
}

#[derive(Debug, Clone)]
pub struct Ctl {
    pub xcrun: PathBuf,
}

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a command with a deadline, killing it when the deadline passes. Output is read on
/// threads so a chatty command cannot fill a pipe and stall.
pub fn run(command: &mut Command, timeout: Duration) -> Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("could not start the command")?;
    let mut out = child.stdout.take().context("no stdout")?;
    let mut err = child.stderr.take().context("no stderr")?;
    let a = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        bytes
    });
    let b = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = err.read_to_end(&mut bytes);
        bytes
    });
    let end = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out after {}s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(&a.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&b.join().unwrap_or_default()).into_owned(),
    })
}

impl Ctl {
    pub fn new(xcrun: Option<&Path>) -> Self {
        Self {
            // `OROCHI_XCRUN` is for a test that must not see this machine's Xcode.
            xcrun: xcrun
                .map(Path::to_path_buf)
                .or_else(|| std::env::var_os("OROCHI_XCRUN").map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from(DEFAULT_XCRUN)),
        }
    }

    /// Whether `simctl` answers at all: full Xcode, opened once, and selected.
    pub fn available(&self) -> bool {
        let mut command = Command::new(&self.xcrun);
        command.args(["simctl", "help"]);
        run(&mut command, Duration::from_secs(15)).is_ok_and(|o| o.code == Some(0))
    }

    pub fn simctl(&self, args: &[&str], timeout: Duration) -> Result<String> {
        let mut command = Command::new(&self.xcrun);
        command.arg("simctl").args(args);
        let output = run(&mut command, timeout)?;
        if output.code != Some(0) {
            let why = if output.stderr.trim().is_empty() {
                output.stdout.trim()
            } else {
                output.stderr.trim()
            };
            bail!(
                "simctl {} failed: {}",
                args.first().copied().unwrap_or(""),
                crate::context::bounded(why, 800)
            );
        }
        Ok(output.stdout)
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let text = self.simctl(
            &["list", "devices", "available", "-j"],
            Duration::from_secs(20),
        )?;
        parse_devices(&text)
    }

    /// Boots a device and waits until it is usable.
    pub fn boot(&self, udid: &str) -> Result<()> {
        self.simctl(&["bootstatus", udid, "-b"], Duration::from_secs(180))
            .map(|_| ())
    }

    pub fn shutdown(&self, udid: &str) -> Result<()> {
        self.simctl(&["shutdown", udid], Duration::from_secs(60))
            .map(|_| ())
    }

    /// A copy of a shut-down simulator, with what is installed on it.
    pub fn clone_device(&self, udid: &str, name: &str) -> Result<String> {
        let out = self.simctl(&["clone", udid, name], Duration::from_secs(120))?;
        Ok(out.trim().to_owned())
    }

    /// A new simulator of the same kind: what is done when the one asked for is booted and so
    /// cannot be copied.
    pub fn create(&self, name: &str, type_id: &str, runtime_id: &str) -> Result<String> {
        if type_id.is_empty() || runtime_id.is_empty() {
            bail!("simctl did not say what kind of simulator that is");
        }
        let out = self.simctl(
            &["create", name, type_id, runtime_id],
            Duration::from_secs(60),
        )?;
        Ok(out.trim().to_owned())
    }

    pub fn delete(&self, udid: &str) -> Result<()> {
        self.simctl(&["delete", udid], Duration::from_secs(60))
            .map(|_| ())
    }

    pub fn screenshot(&self, udid: &str, path: &Path, jpeg: bool) -> Result<()> {
        let kind = if jpeg { "--type=jpeg" } else { "--type=png" };
        self.simctl(
            &["io", udid, "screenshot", kind, &path.to_string_lossy()],
            Duration::from_secs(30),
        )
        .map(|_| ())
    }
}

pub fn parse_devices(text: &str) -> Result<Vec<Device>> {
    let value: Value = serde_json::from_str(text).context("simctl printed no device list")?;
    let mut devices = Vec::new();
    for (runtime, list) in value["devices"].as_object().into_iter().flatten() {
        // `com.apple.CoreSimulator.SimRuntime.iOS-27-2-iPhone19-4` -> `iOS 27.2 iPhone19 4`.
        let tail = runtime.rsplit('.').next().unwrap_or(runtime);
        let mut parts = tail.split('-');
        let platform = parts.next().unwrap_or(tail);
        let rest: Vec<&str> = parts.collect();
        let digits = rest
            .iter()
            .take_while(|p| p.chars().all(|c| c.is_ascii_digit()))
            .count();
        let label = if digits == 0 {
            tail.to_owned()
        } else {
            let mut label = format!("{platform} {}", rest[..digits].join("."));
            if digits < rest.len() {
                label.push(' ');
                label.push_str(&rest[digits..].join(" "));
            }
            label
        };
        for device in list.as_array().into_iter().flatten() {
            let (Some(udid), Some(name)) = (device["udid"].as_str(), device["name"].as_str())
            else {
                continue;
            };
            devices.push(Device {
                udid: udid.to_owned(),
                name: name.to_owned(),
                state: device["state"].as_str().unwrap_or("").to_owned(),
                runtime: label.clone(),
                type_id: device["deviceTypeIdentifier"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
                runtime_id: runtime.clone(),
            });
        }
    }
    devices.sort_by(|a, b| {
        b.booted()
            .cmp(&a.booted())
            .then(b.runtime.cmp(&a.runtime))
            .then(a.name.cmp(&b.name))
    });
    Ok(devices)
}

/// A device named by UDID, by exact name, or (when only one matches) by part of its name.
pub fn resolve<'a>(devices: &'a [Device], query: &str) -> Result<&'a Device> {
    let query = query.trim();
    if let Some(found) = devices.iter().find(|d| d.udid.eq_ignore_ascii_case(query)) {
        return Ok(found);
    }
    let exact: Vec<_> = devices
        .iter()
        .filter(|d| d.name.eq_ignore_ascii_case(query))
        .collect();
    let lower = query.to_lowercase();
    let part: Vec<_> = devices
        .iter()
        .filter(|d| d.name.to_lowercase().contains(&lower))
        .collect();
    for matches in [exact, part] {
        match matches.len() {
            0 => {}
            1 => return Ok(matches[0]),
            _ => {
                // Several simulators of one name differ by runtime; the newest booted one wins
                // only when it is the sole booted one.
                let booted: Vec<_> = matches.iter().filter(|d| d.booted()).collect();
                if booted.len() == 1 {
                    return Ok(booted[0]);
                }
                bail!(
                    "\"{query}\" names several simulators; use a UDID:\n{}",
                    matches
                        .iter()
                        .map(|d| d.line())
                        .collect::<Vec<_>>()
                        .join("\n")
                );
            }
        }
    }
    bail!("no simulator matches \"{query}\"; simulator_devices lists them")
}
