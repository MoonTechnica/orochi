//! The Android emulator tools, driven through `tests/fixtures/fake_adb.py` (and the same
//! script as `fake_emulator.py`), which log what they were asked, so no Android SDK is needed.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(dir: &Path, project: &Path, scope: &str, read_only: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--internal-emulator-mcp")
            .arg(dir.join("data"))
            .arg(scope)
            .arg(if read_only { "1" } else { "0" })
            .arg(project)
            .arg("1")
            .arg(fixture("fake_adb.py"))
            .arg(fixture("fake_emulator.py"))
            .env("FAKE_ADB_DIR", dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            out,
            id: 0,
        }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }
    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({"name": tool, "arguments": args}))
    }
    fn names(&mut self) -> Vec<String> {
        self.rpc("tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }
    fn end(mut self) {
        drop(self.stdin);
        let _ = self.child.wait();
    }
}

fn said(result: &Value) -> String {
    result["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn failed(result: &Value) -> bool {
    result["isError"] == true
}
fn asked(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("adb.log"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn shell_lines(dir: &Path) -> Vec<String> {
    asked(dir)
        .into_iter()
        .filter(|a| a.get(2).is_some_and(|s| s == "shell"))
        .map(|a| a[3].clone())
        .collect()
}

#[test]
fn an_agent_starts_a_virtual_device_reads_its_screen_and_taps_what_it_read() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut mcp = Mcp::start(dir.path(), &project, "lead-1", false);

    let listed = said(&mcp.call("emulator_devices", json!({})));
    assert!(
        listed.contains("Pixel_9_API_36 — Pixel 9 API 36"),
        "{listed}"
    );
    assert!(listed.contains("not running"), "{listed}");

    let attached = mcp.call("emulator_attach", json!({"device": "Pixel_9_API_36"}));
    assert!(!failed(&attached), "{}", said(&attached));
    assert!(said(&attached).contains("emulator-5554"));
    let started = asked(dir.path());
    assert!(
        started.iter().any(
            |a| a.starts_with(&["-avd".to_owned(), "Pixel_9_API_36".to_owned()])
                && a.contains(&"-no-window".to_owned())
        ),
        "the emulator is started without a window of its own: {started:?}"
    );

    let snapshot = said(&mcp.call("emulator_snapshot", json!({})));
    assert!(snapshot.contains("screen 1080x2400"), "{snapshot}");
    assert!(snapshot.contains("TextView \"Sign in\""), "{snapshot}");
    assert!(
        snapshot.contains("EditText desc=\"Email\" id=email [clickable, editable]"),
        "{snapshot}"
    );
    assert!(snapshot.contains("Button \"Continue & go\""), "{snapshot}");
    let button = snapshot
        .lines()
        .find(|l| l.contains("Continue & go"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();

    assert!(!failed(&mcp.call("emulator_tap", json!({"ref": button}))));
    assert!(!failed(
        &mcp.call("emulator_type", json!({"text": "it's me"}))
    ));
    assert!(!failed(&mcp.call("emulator_key", json!({"name": "back"}))));
    assert!(!failed(
        &mcp.call("emulator_swipe", json!({"direction": "up"}))
    ));
    let shell = shell_lines(dir.path());
    assert!(shell.contains(&"input tap 540 660".to_owned()), "{shell:?}");
    assert!(
        shell.contains(&"input text 'it'\\''s%sme'".to_owned()),
        "typed text is quoted for the device's shell: {shell:?}"
    );
    assert!(shell.contains(&"input keyevent 4".to_owned()), "{shell:?}");
    assert!(
        shell.contains(&"input swipe 540 1200 540 400 300".to_owned()),
        "{shell:?}"
    );

    let shot = mcp.call("emulator_screenshot", json!({"path": "shot.png"}));
    assert_eq!(shot["content"][0]["mimeType"], "image/png");
    assert!(project.join("shot.png").is_file());
    let outside = mcp.call("emulator_screenshot", json!({"path": "/tmp/elsewhere.png"}));
    assert!(failed(&outside), "a copy is kept only inside the project");

    let logs = said(&mcp.call("emulator_logs", json!({"package": "dev.example"})));
    assert!(logs.contains("it broke"), "{logs}");
    assert!(
        shell_lines(dir.path())
            .iter()
            .any(|l| l.starts_with("logcat -d --pid=4242 '*:V'")),
        "the log is narrowed to the app's process"
    );

    let refused = mcp.call("emulator_type", json!({"text": "naïve"}));
    assert!(failed(&refused) && said(&refused).contains("ASCII"));
    let refused = mcp.call("emulator_launch_app", json!({"package": "x; rm -rf /"}));
    assert!(
        failed(&refused),
        "a package name never reaches the shell unchecked"
    );

    assert!(!failed(
        &mcp.call("emulator_release", json!({"shutdown": true}))
    ));
    assert!(!dir.path().join("running").exists());
    mcp.end();
}

#[test]
fn one_agent_drives_an_emulator_at_a_time_and_a_read_only_seat_only_looks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("running"), "1").unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    let mut first = Mcp::start(dir.path(), &project, "lead-1", false);
    let taken = first.call("emulator_attach", json!({}));
    assert!(!failed(&taken), "{}", said(&taken));

    let mut second = Mcp::start(dir.path(), &project, "helper-2", false);
    let refused = second.call("emulator_tap", json!({"x": 10, "y": 10}));
    assert!(failed(&refused));
    assert!(said(&refused).contains("lead-1"), "{}", said(&refused));
    assert!(
        !said(&refused).contains("simulator_"),
        "the message names the emulator's own tools: {}",
        said(&refused)
    );
    assert!(
        !failed(&second.call("emulator_snapshot", json!({}))),
        "anyone may look"
    );
    second.end();

    let mut looking = Mcp::start(dir.path(), &project, "reviewer-3", true);
    let names = looking.names();
    assert!(names.contains(&"emulator_screenshot".to_owned()));
    assert!(
        !names
            .iter()
            .any(|n| n == "emulator_tap" || n == "emulator_install_app")
    );
    assert!(failed(
        &looking.call("emulator_tap", json!({"x": 1, "y": 1}))
    ));
    looking.end();

    first.end();
    let mut after = Mcp::start(dir.path(), &project, "helper-4", false);
    let taken = after.call("emulator_tap", json!({"x": 10, "y": 10}));
    assert!(
        !failed(&taken),
        "a lease goes with its session: {}",
        said(&taken)
    );
    after.end();
}
