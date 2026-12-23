//! ACP discovery, process supervision and session recovery.
use super::{Outcome, Workspace, profile_from, session_requests, success};

#[test]
fn mcp_execution_reuses_discovery_and_a_changed_effort_axis_invalidates_the_cache() {
    let mut w = Workspace::new();
    w.config.mcp.servers.push(orochi::config::McpServerConfig {
        name: "docs".into(),
        command: "python3".into(),
        ..Default::default()
    });
    w.config.agents[0]
        .env
        .insert("MOCK_MODELS".into(), "sol-a,sol-b,sol-c,sol-d,sol-e".into());
    success(&w.run(&["Implement an endpoint"]));
    let mut execution = false;
    let mut switches = 0;
    for call in w
        .log()
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
    {
        if call["method"] == "session/new"
            && call["params"]["mcpServers"].to_string().contains("docs")
        {
            execution = true;
        }
        if execution && call["params"]["configId"] == "engine" {
            switches += 1;
        }
    }
    assert!(execution);
    assert_eq!(switches, 1);
    w.config.agents[0]
        .env
        .insert("MOCK_EFFORT".into(), "custom,medium".into());
    let output = w.run(&["--dry-run", "--json", "Rename the helper"]);
    success(&output);
    let known = orochi::discovery::known(&w.dir.path().join("data"));
    assert!(
        known["test"]
            .seen
            .iter()
            .all(|model| model.reasoning.as_ref().unwrap().values[0] == "custom")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_supervised_acp_worker_does_not_hold_an_unrelated_git_pipe_open() {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("python3")
        .args([
            "-c",
            r#"
import os, select, subprocess, sys
reader, writer = os.pipe()
with subprocess.Popen([sys.argv[1], "--internal-supervise", sys.argv[2], sys.executable,
                       "-c", "import sys; print('ready',flush=True); sys.stdin.readline()"],
                      pass_fds=[writer], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                      start_new_session=True) as worker:
    os.close(writer)
    try:
        assert select.select([worker.stdout], [], [], 5)[0]
        assert worker.stdout.readline() == b'ready\n'
        assert select.select([reader], [], [], 2)[0], 'worker still holds the pipe'
        assert os.read(reader, 1) == b''
        assert worker.poll() is None
    finally:
        os.close(reader)
        worker.communicate(b'finish\n', timeout=5)
"#,
            env!("CARGO_BIN_EXE_orochi"),
        ])
        .arg(dir.path().join("lease.json"))
        .output()
        .unwrap();
    success(&output);
}

#[test]
fn a_fresh_single_model_session_does_not_reselect_its_only_choice_or_reuse_stale_defaults() {
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_MODELS".into(), "sol-test".into());
    w.config.mcp.servers.push(orochi::config::McpServerConfig {
        name: "docs".into(),
        command: "python3".into(),
        ..Default::default()
    });
    let task = "Implement an endpoint";
    for _ in 0..2 {
        success(&w.run(&[task]));
    }
    let log = w.log();
    assert_eq!(log.matches("session/prompt").count(), 2);
    for line in log.lines() {
        let call: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_ne!(call["params"]["configId"], "engine", "{line}");
    }
    let data = w.dir.path().join("data");
    let mut saved = orochi::discovery::known(&data);
    let model = &mut saved.get_mut("test").unwrap().seen[0];
    model.modes.as_mut().unwrap().current = "plan".into();
    model.reasoning.as_mut().unwrap().values.reverse();
    std::fs::write(
        data.join("discovered.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    success(&w.run(&["--dry-run", task]));
    let refreshed = orochi::discovery::known(&data);
    let model = &refreshed["test"].seen[0];
    assert_eq!(model.modes.as_ref().unwrap().current, "ask");
    assert_eq!(model.reasoning.as_ref().unwrap().values, ["low", "medium"]);
}

#[test]
fn a_narrow_roster_does_not_probe_every_model_and_widening_it_discovers_the_new_choices() {
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_MODELS".into(), "sol-a,sol-b,sol-c,sol-d,sol-e".into());
    w.config.agents[0].models = vec!["sol-c".into()];
    let args = ["--dry-run", "--json", "Implement the endpoint"];
    let output = w.run(&args);
    success(&output);
    let first = w.log();
    let switches: Vec<serde_json::Value> = first
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|call| call["params"]["configId"] == "engine")
        .collect();
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0]["params"]["value"], "sol-c");
    let data = w.dir.path().join("data");
    let roster = orochi::discovery::known(&data);
    assert_eq!(roster["test"].models.len(), 5);
    assert_eq!(roster["test"].seen.len(), 1);

    w.config.agents[0].models.push("sol-e".into());
    let offline = w.run(&["--offline", "--dry-run", "Implement the endpoint"]);
    assert!(!offline.status.success());
    assert_eq!(w.log(), first);
    success(&w.run(&args));
    let roster = orochi::discovery::known(&data);
    assert_eq!(roster["test"].seen.len(), 2);
    assert!(roster["test"].seen.iter().any(|m| m.model == "sol-e"));
    success(&w.run(&["agents", "--discover"]));
    assert_eq!(orochi::discovery::known(&data)["test"].seen.len(), 5);
}

#[test]
fn a_stale_nondefault_selector_is_discarded_after_configuration_fails() {
    let mut w = Workspace::new();
    w.config.scheduler.max_attempts = 1;
    w.config.profiles = vec![profile_from(
        r#"name = "strong"
        models = ["astra-*"]
        prefer = true
    "#,
    )];
    let task = "Implement an endpoint";
    success(&w.run(&["--dry-run", task]));
    let data = w.dir.path().join("data");
    let mut saved = orochi::discovery::known(&data);
    let model = saved
        .get_mut("test")
        .unwrap()
        .seen
        .iter_mut()
        .find(|m| m.model == "astra-test")
        .unwrap();
    let effort = model.reasoning.as_mut().unwrap();
    effort.values = vec!["retired".into()];
    effort.current = "retired".into();
    std::fs::write(
        data.join("discovered.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    let failed = w.run(&[task]);
    assert!(!failed.status.success());
    assert!(!w.log().contains("session/prompt"));
    assert!(orochi::discovery::known(&data)["test"].seen.is_empty());
    assert!(w.store().sessions(None).unwrap().is_empty());
    // The next invocation enumerates again and can run the same route.
    success(&w.run(&[task]));
    assert_eq!(session_requests(&w).len(), 1);
    assert_eq!(
        w.store().recent_runs(1).unwrap()[0].candidate.model,
        "astra-test"
    );
}

#[test]
fn a_failed_retry_load_opens_one_clean_session_with_its_tools_and_context() {
    let mut w = Workspace::new();
    w.config.agents[0].env.extend([
        ("MOCK_BEHAVIOR".into(), "retry_once".into()),
        ("MOCK_MODELS".into(), "sol-test".into()),
        ("MOCK_LOAD_FAIL".into(), "1".into()),
    ]);
    w.config.scheduler.retry_wait_secs = 0;
    w.config.mcp.servers.push(orochi::config::McpServerConfig {
        name: "docs".into(),
        command: "python3".into(),
        ..Default::default()
    });
    orochi::skills::create(
        &w.dir.path().join("data"),
        "deploy",
        "deployment",
        "instructions",
    )
    .unwrap();
    success(&w.run(&["Implement an endpoint"]));
    let entries: Vec<serde_json::Value> = w
        .log()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let load = entries
        .iter()
        .position(|entry| entry["method"] == "session/load")
        .unwrap();
    let after: Vec<_> = entries[load + 1..]
        .iter()
        .filter(|entry| entry["method"] == "session/new")
        .collect();
    assert_eq!(after.len(), 1);
    assert_eq!(
        after[0]["params"]["mcpServers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["name"] == "docs")
            .count(),
        1
    );
    let prompts: Vec<_> = session_requests(&w)
        .into_iter()
        .filter(|(method, _, _)| method == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].2.contains("deploy/SKILL.md") && prompts[1].2.contains("previous attempt"));
}

#[test]
fn an_explicit_resume_reaches_beyond_the_recent_hundred_and_checks_ambiguity() {
    let w = Workspace::new();
    success(&w.run(&["Implement an endpoint"]));
    let store = w.store();
    let original = store.sessions(None).unwrap().remove(0);
    let mut newer = original.clone();
    newer.updated_at += 2;
    for i in 0..101 {
        newer.session_id = format!("new-{i}");
        store.session(&newer).unwrap();
    }
    assert!(
        store
            .sessions(None)
            .unwrap()
            .iter()
            .all(|s| s.session_id != original.session_id)
    );
    success(&w.run(&["--resume", &original.session_id, "Continue"]));
    let mut conflict = original.clone();
    conflict.agent = "other".into();
    store.session(&conflict).unwrap();
    assert!(
        !w.run(&["--resume", &original.session_id, "Continue"])
            .status
            .success()
    );
    success(&w.run(&[
        "--agent",
        "test",
        "--resume",
        &original.session_id,
        "Continue",
    ]));
    assert_eq!(
        session_requests(&w)
            .iter()
            .filter(|(method, _, _)| method == "session/prompt")
            .count(),
        3
    );
}

#[test]
fn a_weekly_limit_hands_off_once_and_skips_all_models_until_the_named_reset() {
    let at = (orochi::types::now() / 86_400 + 2) * 86_400 + 12 * 3600;
    let instant = jiff::Timestamp::from_second(at).unwrap();
    let day = instant.strftime("%b %d");
    let notice = format!("You've hit your weekly limit · resets {day} at 9pm (Asia/Tokyo)");
    for behavior in ["limit_details", "limit_text"] {
        let mut w = Workspace::new();
        w.config.scheduler.retry_wait_secs = 0;
        let limited = &mut w.config.agents[0];
        limited.provider = super::Provider::ANTHROPIC;
        limited.harness = Some("claude".into());
        limited.env.extend([
            ("MOCK_BEHAVIOR".into(), behavior.into()),
            ("MOCK_REPLY".into(), notice.clone()),
        ]);
        w.config.agents.push(super::fixture(
            "backup",
            "success",
            "sol-backup",
            &w.dir.path().join("backup.jsonl"),
        ));
        w.config.profiles = vec![profile_from(
            r#"
            name = "first"
            agents = ["test"]
            prefer = true
            [[hooks]]
            event = "after_prompt"
            command = "python3"
            args = ["-c", "import json,sys,pathlib; pathlib.Path('../after').write_text(json.load(sys.stdin)['result'])"]
            "#,
        )];
        let result = w.run(&["Implement an endpoint"]);
        success(&result);
        let local = instant.to_zoned(jiff::tz::TimeZone::system());
        assert!(String::from_utf8_lossy(&result.stderr).contains(&format!(
            "test reported a quota reset at {}",
            local.strftime("%Y-%m-%d %H:%M")
        )));
        let runs = w.store().recent_runs(10).unwrap();
        assert_eq!(runs.len(), 2, "{behavior}");
        assert_eq!(runs[0].candidate.agent, "backup");
        assert_eq!(runs[1].candidate.agent, "test");
        assert_eq!(runs[1].error_kind.as_deref(), Some("rate_limit"));
        assert_eq!(
            std::fs::read_to_string(w.dir.path().join("after")).unwrap(),
            "rate_limit"
        );
        let runtime = w.store().runtime().unwrap();
        let account = &runtime[&("test".into(), "*".into())];
        assert_eq!(account.rate_limit_count, 1);
        assert_eq!(account.cooldown_until, Some(at));
        assert!(!account.available(at - 1));
        assert!(account.available(at));
        let before = w.log();
        assert_eq!(before.matches("session/prompt").count(), 1);
        success(&w.run(&["--dry-run", "Implement another endpoint"]));
        assert_eq!(w.log(), before, "a cooling agent was contacted again");
    }
}

#[test]
fn a_successful_reply_quoting_a_provider_notice_does_not_disable_the_agent() {
    let mut w = Workspace::new();
    w.config.agents[0].provider = super::Provider::ANTHROPIC;
    w.config.agents[0].env.insert(
        "MOCK_REPLY".into(),
        "You've hit your weekly limit · resets 9pm (Asia/Tokyo)".into(),
    );
    success(&w.run(&["Implement a message about a usage limit"]));
    let runtime = w.store().runtime().unwrap();
    assert!(runtime.values().all(|s| s.rate_limit_count == 0));
    assert!(w.store().recent_runs(1).unwrap()[0].error_kind.is_none());
}

#[test]
fn a_refusal_or_request_limit_ends_the_turn_without_charging_another_attempt() {
    for (stop, kind) in [("refusal", "refusal"), ("max_turn_requests", "turn_limit")] {
        let mut w = Workspace::new();
        w.config.agents[0]
            .env
            .insert("MOCK_STOP".into(), stop.into());
        w.config.scheduler.retry_wait_secs = 0;
        let result = w.run(&["Implement an endpoint"]);
        assert_eq!(result.status.code(), Some(130));
        assert_eq!(session_requests(&w).len(), 1);
        let runs = w.store().recent_runs(10).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].error_kind.as_deref(), Some(kind));
        assert_eq!(runs[0].outcome, Outcome::Cancelled);
        assert!(!orochi::learning::labeled(&runs[0]));
    }
}

#[test]
fn retry_reuses_live_capabilities_and_never_probes_models_outside_the_roster() {
    let mut w = Workspace::new();
    w.config.scheduler.retry_wait_secs = 0;
    w.config.agents[0].models = vec!["sol-a".into(), "sol-b".into()];
    w.config.agents[0].env.extend([
        ("MOCK_BEHAVIOR".into(), "retry_once".into()),
        ("MOCK_MODELS".into(), "sol-a,sol-b,sol-c,sol-d".into()),
    ]);
    success(&w.run(&["Implement a small endpoint"]));
    let log = w.log();
    let calls: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let second = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call["method"] == "initialize")
        .nth(1)
        .unwrap()
        .0;
    let switches = calls[second..]
        .iter()
        .filter(|call| call["params"]["configId"] == "engine")
        .count();
    assert!(
        switches <= 1,
        "only selecting the new route may need a switch: {log}"
    );
    assert!(
        calls
            .iter()
            .filter(|call| call["params"]["configId"] == "engine")
            .all(|call| call["params"]["value"] == "sol-a" || call["params"]["value"] == "sol-b")
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call["method"] == "session/prompt")
            .count(),
        2
    );
}

/// Antigravity says its account is spent as an ordinary reply and ends the turn normally. Taken
/// for an answer, it left a helper's part undone and the account marked as working.
#[test]
fn a_reply_that_is_only_a_spent_account_goes_to_another_agent() {
    let notice = "\n\u{26a0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 154h17m53s.\n";
    for (reply, moved) in [
        (notice.to_owned(), true),
        // An answer that is about quotas is an answer.
        (
            format!("The page shows this when it runs out:{notice}"),
            false,
        ),
    ] {
        let mut w = Workspace::new();
        let log = w.dir.path().join("requests.jsonl");
        let mut spent = super::fixture("spent", "limit_said", "sol-test", &log);
        spent.provider = super::Provider::GOOGLE;
        spent.env.insert("MOCK_REPLY".into(), reply);
        w.config.agents = vec![spent, super::fixture("other", "success", "sol-test", &log)];
        w.config.profiles = vec![profile_from(
            r#"
            name = "first"
            agents = ["spent"]
            prefer = true
            "#,
        )];
        w.config.scheduler.max_attempts = 2;
        let output = super::chat(&w, "Implement endpoint\n");
        success(&output);
        let runs = w.store().recent_runs(10).unwrap();
        let state = w.store().runtime().unwrap();
        let account = &state[&("spent".to_owned(), "*".to_owned())];
        let asked = runs.iter().any(|r| r.candidate.agent == "spent");
        assert!(asked, "{runs:?}");
        assert_eq!(
            runs.iter().any(|r| r.candidate.agent == "other"),
            moved,
            "{runs:?}"
        );
        if moved {
            let left = account.cooldown_until.unwrap() - orochi::types::now();
            assert!((500_000..=556_000).contains(&left), "{left}");
        } else {
            assert!(account.cooldown_until.is_none());
        }
    }
}
