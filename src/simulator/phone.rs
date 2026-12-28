//! One bounded gesture per authenticated phone request. A dropped connection cannot leave
//! a finger down. The same short-lived person marker pauses the agent on both platforms.
use super::{helper, lease, serve_sim_for};
use crate::{
    config::Config,
    emulator::{adb, tools::lease_key},
};
use anyhow::{Result, ensure};
use std::{path::Path, time::Duration};

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Gesture {
        from: [f64; 2],
        to: [f64; 2],
        ms: u64,
    },
    Text {
        text: String,
    },
    Copy {
        text: String,
    },
    Home,
    Release,
}

impl Input {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Gesture { from, to, ms } => ensure!(
                (40..=2000).contains(ms) && from.iter().chain(to).all(|v| (0.0..=1.0).contains(v)),
                "invalid gesture"
            ),
            Self::Text { text } | Self::Copy { text } => ensure!(
                !text.is_empty() && text.len() <= 4096 && !text.contains('\0'),
                "invalid input text"
            ),
            _ => (),
        }
        Ok(())
    }
}

// The caller has verified the device is booted and driven in the requested conversation.
pub fn apply(config: &Config, data: &Path, id: &str, phone: &str, input: Input) -> Result<()> {
    input.validate()?;
    let android = id.strip_prefix("android:");
    let key = if let Some(serial) = android {
        ensure!(
            config.android.enabled
                && serial.starts_with("emulator-")
                && serial.len() > 9
                && serial[9..].bytes().all(|c| c.is_ascii_digit()),
            "invalid emulator"
        );
        lease_key(serial)
    } else {
        ensure!(
            config.simulator.enabled && uuid::Uuid::parse_str(id).is_ok(),
            "invalid simulator"
        );
        id.to_owned()
    };
    if matches!(input, Input::Release) {
        lease::person_release(data, &key, phone);
        return Ok(());
    }
    lease::person_take(data, &key, phone)?;
    let result = match android {
        Some(serial) => android_input(config, serial, input),
        None => ios_input(config, data, id, input),
    };
    if result.is_err() {
        lease::person_release(data, &key, phone);
    }
    result
}

fn ios_input(config: &Config, data: &Path, id: &str, input: Input) -> Result<()> {
    let server = serve_sim_for(&config.simulator, data)?;
    let (info, _) = server.ensure(id)?;
    match input {
        Input::Gesture { from, to, ms } => {
            let steps = if from == to {
                1
            } else {
                (ms / 16).clamp(2, 60)
            };
            let points = (0..=steps)
                .map(|i| {
                    let pos = |axis: usize| {
                        from[axis] + (to[axis] - from[axis]) * i as f64 / steps as f64
                    };
                    (pos(0), pos(1))
                })
                .collect::<Vec<_>>();
            helper::touch(
                &info,
                &points,
                Duration::from_millis(ms * (steps + 1) / steps),
            )
        }
        Input::Copy { text } => {
            use std::{
                io::Write,
                process::{Command, Stdio},
            };
            let ctl = super::ctl::Ctl::new(config.simulator.xcrun.as_deref());
            let mut child = Command::new(ctl.xcrun)
                .args(["simctl", "pbcopy", id])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?;
            let written = child
                .stdin
                .take()
                .expect("piped")
                .write_all(text.as_bytes());
            let status = child.wait()?;
            written?;
            ensure!(status.success(), "could not copy to the simulator");
            Ok(())
        }
        Input::Home => server.button(id, "home"),
        Input::Text { text } => server.type_text(id, &text),
        Input::Release => Ok(()),
    }
}

fn android_input(config: &Config, serial: &str, input: Input) -> Result<()> {
    let adb =
        adb::Adb::locate(&config.android).ok_or_else(|| anyhow::anyhow!("adb unavailable"))?;
    let line = match input {
        Input::Gesture { from, to, ms } => {
            let screen = adb.screenshot(serial)?;
            ensure!(
                screen.len() >= 24 && screen.starts_with(b"\x89PNG\r\n\x1a\n"),
                "no screen"
            );
            let pixel = |offset: usize, v: f64| {
                let size = u32::from_be_bytes(screen[offset..offset + 4].try_into().unwrap());
                (v * f64::from(size.saturating_sub(1))).round() as u32
            };
            let x = pixel(16, from[0]);
            let y = pixel(20, from[1]);
            if from == to && ms < 400 {
                format!("input tap {x} {y}")
            } else {
                format!(
                    "input swipe {x} {y} {} {} {ms}",
                    pixel(16, to[0]),
                    pixel(20, to[1])
                )
            }
        }
        Input::Home => "input keyevent KEYCODE_HOME".into(),
        Input::Copy { .. } => anyhow::bail!("clipboard unavailable"),
        Input::Text { text } => {
            ensure!(
                text.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
                "use the emulator keyboard for non-ASCII characters"
            );
            format!("input text {}", adb::quote(&text.replace(' ', "%s")))
        }
        Input::Release => return Ok(()),
    };
    adb.shell(serial, &line, Duration::from_secs(8))?;
    Ok(())
}

#[test]
fn bounded_phone_input() {
    assert!(
        Input::Gesture {
            from: [0., 1.],
            to: [0.5, 0.1],
            ms: 250
        }
        .validate()
        .is_ok()
    );
    assert!(
        Input::Gesture {
            from: [0., 1.1],
            to: [0., 0.],
            ms: 250
        }
        .validate()
        .is_err()
    );
    assert!(
        Input::Gesture {
            from: [0., 1.],
            to: [0., 0.],
            ms: 90000
        }
        .validate()
        .is_err()
    );
    assert!(
        Input::Text {
            text: "x".repeat(4097)
        }
        .validate()
        .is_err()
    );
}
