//! The iOS Simulator tools (`docs/simulator-design.md`): who may use which tool, what each
//! asks of `simctl` and of serve-sim, and one driver per device — here with
//! `tests/fixtures/fake_xcrun.py` and `fake_serve_sim.py`, which log what they were asked, so
//! no Xcode, simulator or account is needed.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

const UDID: &str = "AAAAAAAA-0000-0000-0000-000000000001";
const IPAD: &str = "AAAAAAAA-0000-0000-0000-000000000002";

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
    fn start(dir: &Path, project: &Path, scope: &str, read_only: bool, serve: bool) -> Self {
        Self::with(dir, project, scope, read_only, serve, false)
    }

    fn with(
        dir: &Path,
        project: &Path,
        scope: &str,
        read_only: bool,
        serve: bool,
        clone_when_busy: bool,
    ) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--internal-simulator-mcp")
            .arg(dir.join("data"))
            .arg(scope)
            .arg(if read_only { "1" } else { "0" })
            .arg(project)
            .arg("1")
            .arg(if clone_when_busy { "1" } else { "0" })
            .arg(fixture("fake_xcrun.py"))
            .arg(if serve {
                fixture("fake_serve_sim.py").display().to_string()
            } else {
                "-".into()
            })
            .env("FAKE_SIM_DIR", dir)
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
fn lines(dir: &Path, file: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn touches(dir: &Path) -> Vec<Value> {
    lines(dir, "serve.log")
        .into_iter()
        .filter(|e| e["ws"] == 3)
        .map(|e| e["msg"].clone())
        .collect()
}
fn wait_for(dir: &Path, count: usize) -> Vec<Value> {
    for _ in 0..50 {
        let t = touches(dir);
        if t.len() >= count {
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    touches(dir)
}

fn setup() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    (dir, project)
}

#[test]
fn a_read_only_seat_is_offered_only_the_tools_that_look() {
    let (dir, project) = setup();
    let mut writer = Mcp::start(dir.path(), &project, "w", false, true);
    let all = writer.names();
    for name in [
        "simulator_tap",
        "simulator_swipe",
        "simulator_launch_app",
        "simulator_snapshot",
    ] {
        assert!(all.contains(&name.to_owned()), "{name}");
    }
    writer.end();
    let mut reader = Mcp::start(dir.path(), &project, "r", true, true);
    let names = reader.names();
    assert!(names.contains(&"simulator_snapshot".to_owned()));
    assert!(names.contains(&"simulator_logs".to_owned()));
    for name in [
        "simulator_tap",
        "simulator_type",
        "simulator_install_app",
        "simulator_attach",
    ] {
        assert!(!names.contains(&name.to_owned()), "{name}");
    }
    assert!(failed(
        &reader.call("simulator_tap", json!({"x": 1, "y": 1}))
    ));
    reader.end();
    // Without serve-sim nothing can be touched, and the tools that need it are not offered.
    let mut bare = Mcp::start(dir.path(), &project, "b", false, false);
    let names = bare.names();
    assert!(!names.contains(&"simulator_tap".to_owned()));
    assert!(names.contains(&"simulator_screenshot".to_owned()));
    bare.end();
}

#[test]
fn a_snapshot_names_the_elements_and_a_tap_lands_on_the_centre_of_the_one_asked_for() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    let devices = said(&mcp.call("simulator_devices", json!({})));
    assert!(
        devices.contains("iPhone 18 Pro") && devices.contains("iPad mini"),
        "{devices}"
    );
    let snapshot = said(&mcp.call("simulator_snapshot", json!({})));
    assert!(snapshot.contains("screen 400x800"), "{snapshot}");
    assert!(
        snapshot.contains("[Button] \"Sign in\" #signIn at (200,420) 200x40"),
        "{snapshot}"
    );
    assert!(snapshot.contains("= \"alice\""), "{snapshot}");
    let button = snapshot
        .lines()
        .find(|l| l.contains("Sign in"))
        .and_then(|l| l.split(' ').next())
        .unwrap()
        .to_owned();
    let tapped = mcp.call("simulator_tap", json!({"ref": button}));
    assert!(!failed(&tapped), "{}", said(&tapped));
    let events = wait_for(dir.path(), 2);
    assert_eq!(events[0]["type"], "begin");
    assert_eq!(events[1]["type"], "end");
    assert!((events[0]["x"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    assert!((events[0]["y"].as_f64().unwrap() - 420.0 / 800.0).abs() < 1e-9);
    // A ref nobody snapshotted, and a point off the screen, are refused rather than guessed.
    assert!(failed(&mcp.call("simulator_tap", json!({"ref": "e99"}))));
    assert!(failed(
        &mcp.call("simulator_tap", json!({"x": 900, "y": 10}))
    ));
    mcp.end();
}

#[test]
fn a_swipe_is_one_gesture_that_moves_the_way_the_finger_does() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    let result = mcp.call("simulator_swipe", json!({"direction": "up"}));
    assert!(!failed(&result), "{}", said(&result));
    let events = wait_for(dir.path(), 13);
    assert_eq!(events.len(), 13, "{events:?}");
    assert_eq!(events.first().unwrap()["type"], "begin");
    assert_eq!(events.last().unwrap()["type"], "end");
    let ys: Vec<f64> = events.iter().map(|e| e["y"].as_f64().unwrap()).collect();
    assert!(ys.windows(2).all(|w| w[1] < w[0]), "{ys:?}");
    assert!(failed(&mcp.call("simulator_swipe", json!({}))));
    mcp.end();
}

#[test]
fn one_agent_drives_a_simulator_and_another_may_still_look_at_it() {
    let (dir, project) = setup();
    let mut first = Mcp::start(dir.path(), &project, "first", false, true);
    assert!(!failed(
        &first.call("simulator_attach", json!({"device": "iPhone 18 Pro"}))
    ));
    assert!(!failed(&first.call("simulator_snapshot", json!({}))));
    let mut second = Mcp::start(dir.path(), &project, "second", false, true);
    let refused = second.call("simulator_attach", json!({"device": UDID}));
    assert!(failed(&refused));
    assert!(
        said(&refused).contains("being driven by another agent session (first)"),
        "{}",
        said(&refused)
    );
    // Looking does not need the lease; touching does.
    assert!(!failed(&second.call("simulator_snapshot", json!({}))));
    assert!(failed(
        &second.call("simulator_tap", json!({"x": 10, "y": 10}))
    ));
    // Another device is free.
    assert!(!failed(
        &second.call("simulator_attach", json!({"device": "iPad mini"}))
    ));
    assert!(dir.path().join("xcrun.log").exists());
    // Letting go frees it; the helper this session started goes with it.
    assert!(!failed(&first.call("simulator_release", json!({}))));
    assert!(!failed(
        &second.call("simulator_attach", json!({"device": UDID}))
    ));
    first.end();
    second.end();
    let cli = |flag: &str| {
        lines(dir.path(), "serve.log")
            .into_iter()
            .filter(|e| e["cli"].to_string().contains(flag))
            .count()
    };
    // One helper, started by the first session and stopped by it; the second only used it.
    assert_eq!((cli("--detach"), cli("--kill")), (1, 1));
}

#[test]
fn attaching_boots_a_shut_down_simulator_and_release_can_shut_it_down() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    assert!(!failed(
        &mcp.call("simulator_attach", json!({"device": "iPhone Air"}))
    ));
    let asked = lines(dir.path(), "xcrun.log");
    assert!(
        asked
            .iter()
            .any(|c| c[1] == "bootstatus" && c[2] == "AAAAAAAA-0000-0000-0000-000000000003")
    );
    assert!(!failed(
        &mcp.call("simulator_release", json!({"shutdown": true}))
    ));
    let asked = lines(dir.path(), "xcrun.log");
    assert!(asked.iter().any(|c| c[1] == "shutdown"));
    // Several booted simulators and no name is a question, not a guess.
    assert!(!failed(
        &mcp.call("simulator_attach", json!({"device": IPAD}))
    ));
    mcp.end();
}

#[test]
fn building_and_debugging_go_through_simctl_with_checked_arguments() {
    let (dir, project) = setup();
    let app = dir.path().join("Demo.app");
    std::fs::create_dir_all(&app).unwrap();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    assert!(failed(&mcp.call(
        "simulator_install_app",
        json!({"path": "relative/Demo.app"})
    )));
    assert!(failed(&mcp.call(
        "simulator_install_app",
        json!({"path": project.display().to_string()})
    )));
    assert!(!failed(&mcp.call(
        "simulator_install_app",
        json!({"path": app.display().to_string()})
    )));
    let launched = mcp.call(
        "simulator_launch_app",
        json!({"bundle_id": "com.acme.Demo", "args": ["-flag"]}),
    );
    assert!(
        said(&launched).contains("com.acme.Demo: 4242"),
        "{}",
        said(&launched)
    );
    assert!(failed(&mcp.call(
        "simulator_launch_app",
        json!({"bundle_id": "x; rm -rf /"})
    )));
    assert!(failed(
        &mcp.call("simulator_open_url", json!({"url": "no scheme"}))
    ));
    assert!(!failed(
        &mcp.call("simulator_open_url", json!({"url": "myapp://home"}))
    ));
    assert!(failed(&mcp.call(
        "simulator_privacy",
        json!({"action": "grant", "service": "everything", "bundle_id": "a.b"})
    )));
    assert!(!failed(&mcp.call(
        "simulator_privacy",
        json!({"action": "grant", "service": "photos", "bundle_id": "com.acme.Demo"})
    )));
    let logs = said(&mcp.call(
        "simulator_logs",
        json!({"process": "MyApp", "last": "5m", "lines": 3}),
    ));
    assert!(
        logs.contains("3 of 300 lines") && logs.contains("line 299"),
        "{logs}"
    );
    assert!(failed(
        &mcp.call("simulator_logs", json!({"process": "a\" OR 1==1"}))
    ));
    assert!(failed(&mcp.call("simulator_logs", json!({"last": "soon"}))));
    let asked = lines(dir.path(), "xcrun.log");
    let launch = asked.iter().find(|c| c[1] == "launch").unwrap();
    assert_eq!(
        launch,
        &json!([
            "simctl",
            "launch",
            "--terminate-running-process",
            UDID,
            "com.acme.Demo",
            "-flag"
        ])
    );
    let log = asked.iter().find(|c| c[1] == "spawn").unwrap();
    assert!(
        log.to_string().contains("process == \\\"MyApp\\\""),
        "{log}"
    );
    mcp.end();
}

#[test]
fn a_screenshot_comes_back_as_an_image_and_is_kept_only_inside_the_project() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    let shot = mcp.call("simulator_screenshot", json!({}));
    assert_eq!(shot["content"][0]["type"], "image");
    assert_eq!(shot["content"][0]["mimeType"], "image/jpeg");
    assert!(
        said(&shot).contains("simulator/shots/a-1.jpg"),
        "{}",
        said(&shot)
    );
    let kept = mcp.call("simulator_screenshot", json!({"path": "shot.png"}));
    assert!(!failed(&kept), "{}", said(&kept));
    assert!(project.join("shot.png").exists());
    for bad in ["../escape.png", "/tmp/elsewhere.png", "notes.txt"] {
        assert!(
            failed(&mcp.call("simulator_screenshot", json!({"path": bad}))),
            "{bad}"
        );
    }
    mcp.end();
}

#[test]
fn text_off_a_us_keyboard_goes_through_the_pasteboard() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    assert!(!failed(
        &mcp.call("simulator_type", json!({"text": "hello"}))
    ));
    let result = mcp.call("simulator_type", json!({"text": "こんにちは"}));
    assert!(said(&result).contains("pasteboard"), "{}", said(&result));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("pasteboard")).unwrap(),
        "こんにちは"
    );
    let cli: Vec<String> = lines(dir.path(), "serve.log")
        .iter()
        .filter_map(|e| e.get("cli").map(Value::to_string))
        .collect();
    assert!(
        cli.iter()
            .any(|c| c.contains("\"type\"") && c.contains("hello")),
        "{cli:?}"
    );
    assert!(!cli.iter().any(|c| c.contains("こんにちは")));
    assert!(failed(
        &mcp.call("simulator_button", json!({"name": "format-disk"}))
    ));
    assert!(!failed(
        &mcp.call("simulator_button", json!({"name": "home"}))
    ));
    mcp.end();
}

fn devices_named(dir: &Path, prefix: &str) -> Vec<String> {
    let extra: Vec<Value> = std::fs::read_to_string(dir.join("extra.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    extra
        .iter()
        .filter_map(|e| e[1].as_str())
        .filter(|n| n.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

#[test]
fn an_agent_that_finds_the_simulator_taken_gets_one_of_its_own_which_goes_with_its_session() {
    let (dir, project) = setup();
    let mut first = Mcp::start(dir.path(), &project, "first", false, true);
    assert!(!failed(
        &first.call("simulator_attach", json!({"device": UDID}))
    ));
    let mut second = Mcp::with(dir.path(), &project, "second", false, true, true);
    // Taken, and booted, so it cannot be copied: a new one of the same kind.
    let got = second.call("simulator_attach", json!({"device": UDID}));
    assert!(!failed(&got), "{}", said(&got));
    assert!(said(&got).contains("orochi-clone-second"), "{}", said(&got));
    assert_eq!(
        devices_named(dir.path(), "orochi-clone-"),
        ["orochi-clone-second"]
    );
    let asked = lines(dir.path(), "xcrun.log");
    let made = asked.iter().find(|c| c[1] == "create").unwrap();
    assert_eq!(
        made[3],
        "com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro"
    );
    assert!(made[4].as_str().unwrap().ends_with("iOS-27-0"));
    // It is the second session's to touch, and the first one's device is left alone.
    assert!(!failed(&second.call("simulator_snapshot", json!({}))));
    assert!(devices_named(dir.path(), "orochi-clone-second").len() == 1);
    second.end();
    assert!(devices_named(dir.path(), "orochi-clone-").is_empty());
    let asked = lines(dir.path(), "xcrun.log");
    assert!(asked.iter().any(|c| c[1] == "delete"));
    assert!(!asked.iter().any(|c| c[1] == "shutdown" && c[2] == UDID));
    first.end();
}

#[test]
fn a_copy_is_made_of_a_shut_down_simulator_and_a_dead_sessions_copy_is_swept() {
    let (dir, project) = setup();
    let mut a = Mcp::with(dir.path(), &project, "dead", false, true, true);
    assert!(!failed(&a.call(
        "simulator_attach",
        json!({"device": IPAD, "clone": true})
    )));
    let asked = lines(dir.path(), "xcrun.log");
    assert!(
        asked.iter().any(|c| c[1] == "clone" && c[2] == IPAD),
        "a shut-down simulator is copied"
    );
    assert_eq!(
        devices_named(dir.path(), "orochi-clone-"),
        ["orochi-clone-dead"]
    );
    // Killed outright: nothing cleans up, but its lock goes.
    a.child.kill().unwrap();
    let _ = a.child.wait();
    let mut b = Mcp::with(dir.path(), &project, "live", false, true, true);
    assert!(!failed(&b.call(
        "simulator_attach",
        json!({"device": IPAD, "clone": true})
    )));
    assert_eq!(
        devices_named(dir.path(), "orochi-clone-"),
        ["orochi-clone-live"]
    );
    // A copy is not what "the booted simulator" means for someone who did not name one.
    let mut c = Mcp::start(dir.path(), &project, "c", false, true);
    assert!(said(&c.call("simulator_attach", json!({}))).contains(UDID));
    c.end();
    b.end();
    assert!(devices_named(dir.path(), "orochi-clone-").is_empty());
}

#[test]
fn a_recording_is_finished_by_interrupting_it_and_kept_inside_the_project_on_request() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    assert!(failed(
        &mcp.call("simulator_record", json!({"action": "stop"}))
    ));
    let started = mcp.call("simulator_record", json!({"action": "start"}));
    assert!(!failed(&started), "{}", said(&started));
    assert!(failed(
        &mcp.call("simulator_record", json!({"action": "start"}))
    ));
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(failed(&mcp.call(
        "simulator_record",
        json!({"action": "stop", "path": "../out.mp4"})
    )));
    let stopped = mcp.call(
        "simulator_record",
        json!({"action": "stop", "path": "demo.mp4"}),
    );
    assert!(!failed(&stopped), "{}", said(&stopped));
    assert_eq!(
        std::fs::read(project.join("demo.mp4")).unwrap(),
        b"fake-mp4-start-end"
    );
    mcp.end();
    let mut reader = Mcp::start(dir.path(), &project, "r", true, true);
    assert!(failed(
        &reader.call("simulator_record", json!({"action": "start"}))
    ));
    reader.end();
}

#[test]
fn work_on_the_simulator_is_a_requirement_only_an_agent_with_its_tools_meets() {
    use orochi::{router::profiler, types::Abilities};
    let root = tempfile::tempdir().unwrap();
    for task in [
        "Run the app in the iOS Simulator and check the login screen",
        "iOSシミュレータで画面を確認して",
    ] {
        let descriptor = profiler::profile(task, root.path());
        assert!(descriptor.requires_simulator, "{task}");
        assert!(!Abilities::default().covers(&descriptor));
        assert!(
            Abilities {
                simulator: true,
                ..Abilities::default()
            }
            .covers(&descriptor)
        );
        assert_eq!(Abilities::needed(&descriptor).names(), ["simulator"]);
    }
    assert!(!profiler::profile("Add a retry to the uploader", root.path()).requires_simulator);
}

#[test]
fn a_swipe_in_any_direction_stays_on_the_screen() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    let mut seen = 0;
    for direction in ["left", "right", "up", "down"] {
        let result = mcp.call(
            "simulator_swipe",
            json!({"direction": direction, "duration_ms": 100}),
        );
        assert!(!failed(&result), "{direction}: {}", said(&result));
        seen += 13;
        let events = wait_for(dir.path(), seen);
        for e in &events[events.len() - 13..] {
            let (x, y) = (e["x"].as_f64().unwrap(), e["y"].as_f64().unwrap());
            assert!(
                (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
                "{direction}: {e}"
            );
        }
        let last = &events[events.len() - 13..];
        let moved = match direction {
            "left" => last[12]["x"].as_f64() < last[0]["x"].as_f64(),
            "right" => last[12]["x"].as_f64() > last[0]["x"].as_f64(),
            "up" => last[12]["y"].as_f64() < last[0]["y"].as_f64(),
            _ => last[12]["y"].as_f64() > last[0]["y"].as_f64(),
        };
        assert!(moved, "{direction}");
    }
    mcp.end();
}

#[test]
fn an_agent_waits_while_a_person_has_the_simulator_on_a_phone() {
    let (dir, project) = setup();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    let marker = dir.path().join("data/simulator");
    std::fs::create_dir_all(&marker).unwrap();
    std::fs::write(marker.join(format!("person-{UDID}")), "phone").unwrap();
    let busy = mcp.call("simulator_button", json!({"name": "home"}));
    assert!(failed(&busy), "{}", said(&busy));
    assert!(said(&busy).contains("controlling"), "{}", said(&busy));
    // Looking is not held off.
    let look = mcp.call("simulator_screenshot", json!({}));
    assert!(!failed(&look), "{}", said(&look));
    std::fs::remove_file(marker.join(format!("person-{UDID}"))).unwrap();
    let free = mcp.call("simulator_button", json!({"name": "home"}));
    assert!(!failed(&free), "{}", said(&free));
    mcp.end();
}

/// A simulator an agent's session booted is shut down once nobody has used it for as long as the
/// settings say, and one that was up already is not Orochi's to end.
#[test]
fn a_simulator_booted_for_an_agent_is_shut_down_when_nobody_uses_it() {
    let (dir, project) = setup();
    let left = dir.path().join("data/left");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("settings"), r#"{"left_secs":1,"tight_secs":1}"#).unwrap();
    let mut mcp = Mcp::start(dir.path(), &project, "a", false, true);
    // Already booted.
    assert!(!failed(
        &mcp.call("simulator_attach", json!({"device": "iPhone 18 Pro"}))
    ));
    assert!(!failed(
        &mcp.call("simulator_attach", json!({"device": "iPhone Air"}))
    ));
    let shut = || {
        lines(dir.path(), "xcrun.log")
            .iter()
            .filter(|c| c[1] == "shutdown")
            .map(|c| c[2].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(shut().is_empty(), "a session drives it");
    mcp.end();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while shut().is_empty() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(shut(), ["AAAAAAAA-0000-0000-0000-000000000003"]);
}
