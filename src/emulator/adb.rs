//! `adb` and the Android SDK's `emulator`: which emulators exist and run, start one, and ask a
//! running one to do things. Only what the SDK itself ships, found where Android Studio puts it.
use crate::{config::AndroidConfig, simulator::ctl::run};
use anyhow::{Context, Result, bail};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct Adb {
    pub adb: PathBuf,
    pub emulator: Option<PathBuf>,
}

/// An emulator, running or not, as the window and the tools list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emulator {
    /// `emulator-5554` while it runs.
    pub serial: Option<String>,
    /// The virtual device it is (`Medium_Phone_API_37.0`), when known.
    pub avd: Option<String>,
    pub name: String,
    /// `16`, from the running system.
    pub release: Option<String>,
    pub online: bool,
}

impl Emulator {
    /// The id the window and the phone pass back: a running one by serial, a stopped one by AVD.
    pub fn id(&self) -> String {
        match (&self.serial, &self.avd) {
            (Some(serial), _) => format!("android:{serial}"),
            (None, Some(avd)) => format!("android-avd:{avd}"),
            (None, None) => "android:".into(),
        }
    }
    pub fn runtime(&self) -> String {
        self.release
            .as_ref()
            .map_or_else(|| "Android".into(), |r| format!("Android {r}"))
    }
    pub fn line(&self) -> String {
        let state = match (&self.serial, self.online) {
            (Some(_), true) => "running",
            (Some(_), false) => "starting",
            (None, _) => "not running",
        };
        format!(
            "{} — {} ({}, {state})",
            self.serial
                .as_deref()
                .or(self.avd.as_deref())
                .unwrap_or("?"),
            self.name,
            self.runtime()
        )
    }
}

/// `Medium_Phone_API_37.0` as a person reads it.
pub fn readable(avd: &str) -> String {
    avd.replace('_', " ")
}

fn sdk_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(dir) = std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            dirs.push(dir);
        }
    }
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        dirs.push(home.join("Library/Android/sdk"));
        dirs.push(home.join("Android/Sdk"));
    }
    dirs
}

impl Adb {
    /// The configured tools, else the SDK's (`$ANDROID_HOME`, Android Studio's default place),
    /// else `adb` on the search path.
    pub fn locate(config: &AndroidConfig) -> Option<Self> {
        let sdk = sdk_dirs();
        let adb = config
            .adb
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| {
                sdk.iter()
                    .map(|d| d.join("platform-tools/adb"))
                    .find(|p| p.is_file())
            })
            .or_else(|| crate::discovery::locate("adb"))?;
        let emulator = config.emulator.clone().filter(|p| p.is_file()).or_else(|| {
            sdk.iter()
                .map(|d| d.join("emulator/emulator"))
                .find(|p| p.is_file())
        });
        Some(Self { adb, emulator })
    }

    fn command(&self, serial: Option<&str>, args: &[&str]) -> Command {
        let mut command = Command::new(&self.adb);
        if let Some(serial) = serial {
            command.args(["-s", serial]);
        }
        command.args(args);
        command
    }

    /// Runs `adb [-s serial] args…`; its output, or why it failed.
    pub fn run(&self, serial: Option<&str>, args: &[&str], timeout: Duration) -> Result<String> {
        let out = run(&mut self.command(serial, args), timeout)
            .with_context(|| format!("adb {}", args.first().unwrap_or(&"")))?;
        if out.code != Some(0) {
            let why = if out.stderr.trim().is_empty() {
                out.stdout
            } else {
                out.stderr
            };
            bail!("adb {}: {}", args.join(" "), why.trim());
        }
        Ok(out.stdout)
    }

    /// `adb exec-out …`, whose output is bytes (a screenshot).
    pub fn bytes(&self, serial: &str, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
        let mut command = self.command(Some(serial), &[&["exec-out"], args].concat());
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command.spawn().context("could not start adb")?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let out = rx
            .recv_timeout(timeout)
            .map_err(|_| anyhow::anyhow!("adb exec-out timed out"))??;
        if !out.status.success() {
            bail!(
                "adb exec-out: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }

    /// A command on the device, as `sh` there reads it.
    pub fn shell(&self, serial: &str, line: &str, timeout: Duration) -> Result<String> {
        self.run(Some(serial), &["shell", line], timeout)
    }

    pub fn avds(&self) -> Vec<String> {
        let Some(emulator) = &self.emulator else {
            return Vec::new();
        };
        run(
            Command::new(emulator).arg("-list-avds"),
            Duration::from_secs(20),
        )
        .map(|out| {
            out.stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("INFO") && !l.contains(' '))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
    }

    /// The emulators that run now, then the virtual devices that do not.
    pub fn emulators(&self) -> Result<Vec<Emulator>> {
        let listed = self.run(None, &["devices"], Duration::from_secs(20))?;
        let mut running = Vec::new();
        for line in listed.lines().skip(1) {
            let mut parts = line.split_whitespace();
            let (Some(serial), Some(state)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !serial.starts_with("emulator-") {
                continue;
            }
            let online = state == "device";
            let avd = self
                .run(
                    Some(serial),
                    &["emu", "avd", "name"],
                    Duration::from_secs(10),
                )
                .ok()
                .and_then(|o| o.lines().next().map(|l| l.trim().to_owned()))
                .filter(|l| !l.is_empty() && l != "OK");
            let release = online
                .then(|| {
                    self.shell(
                        serial,
                        "getprop ro.build.version.release",
                        Duration::from_secs(10),
                    )
                    .ok()
                })
                .flatten()
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty());
            running.push(Emulator {
                serial: Some(serial.to_owned()),
                name: avd.as_deref().map_or_else(|| serial.to_owned(), readable),
                avd,
                release,
                online,
            });
        }
        let mut all = running.clone();
        for avd in self.avds() {
            if !running.iter().any(|e| e.avd.as_deref() == Some(&avd)) {
                all.push(Emulator {
                    serial: None,
                    name: readable(&avd),
                    avd: Some(avd),
                    release: None,
                    online: false,
                });
            }
        }
        Ok(all)
    }

    /// Starts a virtual device without a window (the person watches it in Orochi) and waits
    /// until Android has finished starting. Its serial.
    pub fn boot(&self, avd: &str, timeout: Duration) -> Result<String> {
        let emulator = self
            .emulator
            .as_ref()
            .context("the Android emulator is not installed (Android Studio > SDK Manager > Android Emulator)")?;
        if !avd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            bail!("{avd} is not a virtual device name");
        }
        let mut command = Command::new(emulator);
        command
            .args(["-avd", avd, "-no-window", "-no-audio", "-no-boot-anim"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Its own process group, so it outlives the session that started it, as a booted iOS
        // simulator does; emulator_release with shutdown stops it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.spawn().context("could not start the emulator")?;
        let end = Instant::now() + timeout;
        loop {
            if Instant::now() > end {
                bail!("{avd} did not finish starting in {}s", timeout.as_secs());
            }
            std::thread::sleep(Duration::from_secs(2));
            let Ok(found) = self.emulators() else {
                continue;
            };
            let Some(running) = found
                .into_iter()
                .find(|e| e.serial.is_some() && e.avd.as_deref() == Some(avd))
            else {
                continue;
            };
            let serial = running.serial.expect("running");
            if running.online
                && self
                    .shell(
                        &serial,
                        "getprop sys.boot_completed",
                        Duration::from_secs(10),
                    )
                    .is_ok_and(|o| o.trim() == "1")
            {
                return Ok(serial);
            }
        }
    }

    pub fn kill(&self, serial: &str) -> Result<()> {
        self.run(Some(serial), &["emu", "kill"], Duration::from_secs(20))
            .map(|_| ())
    }

    pub fn screenshot(&self, serial: &str) -> Result<Vec<u8>> {
        let png = self.bytes(serial, &["screencap", "-p"], Duration::from_secs(30))?;
        if !png.starts_with(b"\x89PNG") {
            bail!("the emulator did not return a picture");
        }
        Ok(png)
    }
}

/// Puts `text` in single quotes for the device's `sh`.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn is_package(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.contains('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}
