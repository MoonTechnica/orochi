//! Local quota probes only. The probe commands never start an agent.
use super::{Workspace, fixture, success};
use orochi::{
    config::{QuotaProbe, QuotaProbeKind},
    types::{RuntimeStatus, now},
};
use std::process::Stdio;

fn probe(w: &Workspace, id: &str, code: &str) -> QuotaProbe {
    QuotaProbe {
        agent: id.into(),
        kind: QuotaProbeKind::Command,
        command: "python3".into(),
        args: vec![
            "-c".into(),
            format!(
                r#"import json, pathlib, sys, time
root, agent = pathlib.Path(sys.argv[1]), sys.argv[2]
{code}
print(json.dumps({{"schema_version":1,"windows":[{{"bucket":"account","remaining":0.8,"model":None,"reset_at":None,"affects_routing":True}}]}}))
"#
            ),
            w.dir.path().to_string_lossy().into_owned(),
            id.into(),
        ],
    }
}

#[test]
fn independent_quota_checks_overlap_in_a_bounded_group_and_keep_report_order() {
    let mut w = Workspace::new();
    w.config.agents.clear();
    for n in 0..7 {
        let id = format!("agent-{n}");
        w.config.agents.push(fixture(
            &id,
            "success",
            "sol-test",
            &w.dir.path().join("agent.jsonl"),
        ));
        w.config.quota.probes.push(probe(
            &w,
            &id,
            r#"
start = time.monotonic_ns()
(root / ('started-' + agent)).touch()
deadline = time.monotonic() + 5
target = 7 if agent == 'agent-0' else 4
while len(list(root.glob('started-*'))) < target:
    assert time.monotonic() < deadline, 'independent probes did not run together'
    time.sleep(0.01)
time.sleep(0.08 if agent == 'agent-0' else 0.02)
(root / agent).write_text(json.dumps([start, time.monotonic_ns()]))
"#,
        ));
    }
    let output = w.run(&["quota", "--refresh"]);
    success(&output);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let probes = report["probes"].as_array().unwrap();
    assert_eq!(probes.len(), 7);
    let mut events = Vec::new();
    for (item, agent) in probes.iter().zip(&w.config.agents) {
        assert_eq!(item["agent"], agent.id);
        assert_eq!(item["status"], "fresh", "{item}");
        let interval = std::fs::read(w.dir.path().join(&agent.id)).unwrap();
        let [start, end]: [u64; 2] = serde_json::from_slice(&interval).unwrap();
        events.extend([(start, 1), (end, -1)]);
    }
    events.sort();
    let (mut running, mut peak) = (0, 0);
    for (_, delta) in events {
        running += delta;
        peak = peak.max(running);
    }
    assert_eq!(peak, 4);
    assert_eq!(running, 0);
    assert!(w.log().is_empty());
}

#[test]
fn concurrent_runs_share_a_fresh_quota_read_across_processes() {
    let mut w = Workspace::new();
    w.config.quota.refresh_before_run = true;
    w.config.scheduler.shared_workspace = true;
    w.config.quota.probes.push(probe(
        &w,
        "test",
        r#"
with (root / 'reads').open('a') as f:
    print(agent, file=f)
time.sleep(0.35)
"#,
    ));
    drop(w.store());
    let mut command = w.command();
    command
        .args(["--dry-run", "--json", "Implement an endpoint"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let runs: Vec<_> = (0..4).map(|_| command.spawn().unwrap()).collect();
    for run in runs {
        let output = run.wait_with_output().unwrap();
        success(&output);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Quota test:"));
    }
    let reads = || std::fs::read_to_string(w.dir.path().join("reads")).unwrap();
    assert_eq!(reads(), "test\n");
    success(&w.run(&["--dry-run", "Implement a second endpoint"]));
    assert_eq!(reads(), "test\n");
    assert_eq!(w.store().quota_snapshots().unwrap().len(), 1);
    assert!(!w.log().contains("session/prompt"));
}

#[test]
fn a_cooling_account_skips_automatic_probes_but_accepts_a_manual_refresh() {
    let mut w = Workspace::new();
    w.config.quota.refresh_before_run = true;
    w.config
        .quota
        .probes
        .push(probe(&w, "test", "(root / 'probed').touch()"));
    let until = now() + 3600;
    w.store()
        .update_runtime("test", "*", |state| {
            state.status = RuntimeStatus::Cooldown;
            state.cooldown_until = Some(until);
        })
        .unwrap();
    let output = w.run(&["--dry-run", "Implement an endpoint"]);
    assert!(!output.status.success());
    let marker = w.dir.path().join("probed");
    assert!(!marker.exists());
    assert!(w.log().is_empty());
    success(&w.run(&["quota", "--refresh"]));
    assert!(marker.exists());
    let store = w.store();
    let mut previous = store.quota_snapshots().unwrap().pop().unwrap();
    previous.observed_at -= 1;
    previous.windows[0].remaining = 0.3;
    store.save_quota_snapshot(&previous).unwrap();
    assert_eq!(
        store.quota_snapshots().unwrap()[0].windows[0].remaining,
        0.8
    );
    let runtime = store.runtime().unwrap();
    assert_eq!(
        runtime[&("test".into(), "*".into())].cooldown_until,
        Some(until)
    );
}

#[test]
fn a_broken_reader_does_not_delay_every_run_or_disable_a_usable_account() {
    let mut w = Workspace::new();
    w.config.quota.refresh_before_run = true;
    w.config.quota.probes.push(probe(
        &w,
        "test",
        r#"
with (root / 'calls').open('a') as f:
    print(agent, file=f)
if not (root / 'repaired').is_file():
    sys.exit(1)
"#,
    ));
    let first = w.run(&["--dry-run", "Implement an endpoint"]);
    success(&first);
    assert!(String::from_utf8_lossy(&first.stderr).contains("Quota test:"));
    success(&w.run(&["Implement an endpoint"]));
    let calls = || std::fs::read_to_string(w.dir.path().join("calls")).unwrap();
    assert_eq!(calls(), "test\n");
    assert!(w.store().quota_snapshots().unwrap().is_empty());
    assert_eq!(w.log().matches("session/prompt").count(), 1);
    std::fs::write(w.dir.path().join("repaired"), "").unwrap();
    success(&w.run(&["quota", "--refresh"]));
    assert_eq!(calls(), "test\ntest\n");
    assert_eq!(w.store().quota_snapshots().unwrap().len(), 1);
}

#[test]
fn pinned_routes_read_only_the_selected_account() {
    for flags in [vec!["--dry-run"], vec!["--model", "sol-test"]] {
        let mut w = Workspace::new();
        w.config.quota.refresh_before_run = true;
        w.config.agents.push(fixture(
            "other",
            "success",
            "sol-other",
            &w.dir.path().join("other.jsonl"),
        ));
        for id in ["test", "other"] {
            w.config
                .quota
                .probes
                .push(probe(&w, id, "(root / ('read-' + agent)).touch()"));
        }
        success(
            &w.command()
                .args(flags)
                .args(["--agent", "test", "Implement an endpoint"])
                .output()
                .unwrap(),
        );
        assert!(w.dir.path().join("read-test").exists());
        assert!(!w.dir.path().join("read-other").exists());
        assert!(!w.dir.path().join("other.jsonl").exists());
    }
}
