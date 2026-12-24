//! What a person waits for between sending a message and the agent starting on it.
use super::{Workspace, chat, success};
use orochi::config::{QuotaProbe, QuotaProbeKind};

fn count(w: &Workspace, method: &str) -> usize {
    w.log()
        .matches(&format!("\"method\": \"{method}\""))
        .count()
}

#[test]
fn a_conversation_keeps_its_agent_running_between_messages() {
    for (keep, started) in [(600, 1), (0, 3)] {
        let mut w = Workspace::new();
        w.config.scheduler.keep_warm_secs = keep;
        let output = chat(&w, "/solo rename a\n/solo rename b\n/solo rename c\n");
        success(&output);
        assert_eq!(count(&w, "session/prompt"), 3);
        assert_eq!(count(&w, "initialize"), started, "kept {keep} s");
        assert_eq!(count(&w, "session/load"), started - 1, "kept {keep} s");
        // Each turn is still its own attempt, and the last agent ended with the console.
        let leases = std::fs::read_dir(w.dir.path().join("data/processes")).unwrap();
        assert_eq!(leases.count(), 0);
    }
}

#[test]
fn an_agent_is_not_kept_with_something_of_its_turn_still_running() {
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_LEFT_RUNNING".into(), "1".into());
    success(&chat(&w, "/solo rename a\n/solo rename b\n"));
    assert_eq!(count(&w, "session/prompt"), 2);
    assert_eq!(count(&w, "initialize"), 2);
    let pids = std::fs::read_to_string(w.dir.path().join("repo/left.pid")).unwrap();
    for pid in pids.lines() {
        assert!(
            orochi::process::identity(pid.parse().unwrap()).is_none(),
            "{pid}"
        );
    }
}

/// A kept agent answers on the terms it was started with, so other terms start another.
#[test]
fn a_changed_approval_starts_the_agent_again() {
    use std::io::Write;
    let w = Workspace::new();
    let mut child = w
        .command()
        .arg("chat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "/solo rename a").unwrap();
    // Said once the first turn has begun, so that turn ran under the approval before it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while count(&w, "session/prompt") == 0 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    writeln!(input, "/confirm never\n/solo rename b\n/solo rename c").unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(count(&w, "session/prompt"), 3);
    assert_eq!(count(&w, "initialize"), 2);
}

/// The accounts are read again while the agent works: this reader ends only once it has.
#[test]
fn a_message_does_not_wait_for_the_accounts_to_be_read_again() {
    let mut w = Workspace::new();
    w.config.quota.max_age_secs = 1;
    w.config.quota.probes.push(QuotaProbe {
        agent: "test".into(),
        kind: QuotaProbeKind::Command,
        command: "python3".into(),
        args: vec![
            "-c".into(),
            r#"import json, pathlib, sys, time
root = pathlib.Path(sys.argv[1])
if (root / 'read').exists():
    log = root / 'agent.jsonl'
    deadline = time.monotonic() + 10
    while not log.exists() or 'session/prompt' not in log.read_text():
        if time.monotonic() > deadline:
            (root / 'waited').touch()
            break
        time.sleep(0.02)
(root / 'read').touch()
print(json.dumps({"schema_version":1,"windows":[{"bucket":"account","remaining":0.8,"model":None,"reset_at":None,"affects_routing":True}]}))
"#
            .into(),
            w.dir.path().to_string_lossy().into_owned(),
        ],
    });
    success(&w.run(&["quota", "--refresh"]));
    std::thread::sleep(std::time::Duration::from_millis(2100));
    w.config.quota.refresh_before_run = true;
    success(&chat(&w, "/solo rename a\n"));
    assert_eq!(count(&w, "session/prompt"), 1);
    assert!(!w.dir.path().join("waited").exists());
}

/// A server the agent put behind itself does not hold the agent, outlives it under the
/// conversation's name, and is told of once.
#[test]
fn what_an_agent_leaves_running_goes_on_and_the_next_message_is_told_once() {
    let mut w = Workspace::new();
    w.config.scheduler.keep_warm_secs = 0;
    w.config.agents[0]
        .env
        .insert("MOCK_LEAVES_SERVER".into(), "1".into());
    success(&chat(
        &w,
        "/solo rename a\n/solo rename b\n/solo rename c\n",
    ));
    let pid: i32 = std::fs::read_to_string(w.dir.path().join("repo/server.pid"))
        .unwrap()
        .parse()
        .unwrap();
    let id = orochi::process::identity(pid);
    let log = w.log();
    let left: Vec<_> = std::fs::read_dir(w.dir.path().join("data/left"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect()
        })
        .unwrap_or_default();
    let listed = w.run(&["resources", "--json"]);
    // Ended before anything is asserted, so a failure leaves nothing on the machine.
    if let Some(id) = id {
        orochi::process::end(&std::collections::BTreeSet::from([id]));
    }
    assert!(id.is_some(), "it was ended with the agent");
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(!left[0].contains("server.pid"), "no command line is kept");
    let told = log.matches("Still running from earlier work").count();
    assert_eq!(told, 1, "told once, by the message after it");
    success(&listed);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("\"process\""));
}
