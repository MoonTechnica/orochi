//! Only the ACP process that owns this turn can decide its fate.
use super::{Workspace, appending_check, chat_with, fixture, success};
use serde_json::{Value, json};
use std::process::Command;

fn pair() -> Workspace {
    let mut w = Workspace::new();
    w.config.scheduler.retry_wait_secs = 0;
    w.config.agents = vec![
        fixture(
            "codex",
            "success",
            "sol-test",
            &w.dir.path().join("agent.jsonl"),
        ),
        fixture(
            "zz-spare",
            "success",
            "astra-test",
            &w.dir.path().join("spare.jsonl"),
        ),
    ];
    w
}

fn calls(w: &Workspace, file: &str, method: &str) -> Vec<Value> {
    std::fs::read_to_string(w.dir.path().join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|req| req["method"] == method)
        .map(|req| req["params"].clone())
        .collect()
}

fn spare(w: &Workspace) -> Vec<Value> {
    calls(w, "spare.jsonl", "session/prompt")
}

#[test]
fn a_broken_chat_transfers_the_actual_work_once_despite_unrelated_newer_telemetry() {
    let mut w = pair();
    let root = w.dir.path().join("repo");
    success(
        &Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .output()
            .unwrap(),
    );
    std::fs::write(root.join("mine.txt"), "existing work").unwrap();
    // Simulate another seat finishing while the lead was working. Its success
    // sorts first even though the lead's failed attempt is written later.
    success(&w.run(&["--agent", "zz-spare", "Inspect the folder"]));
    let mut unrelated = w.store().recent_runs(1).unwrap().pop().unwrap();
    unrelated.id = "parallel".into();
    unrelated.started_at += 3600;
    w.store().record(&unrelated).unwrap();
    std::fs::remove_file(w.dir.path().join("spare.jsonl")).unwrap();

    w.config.agents[0].env.extend([
        ("MOCK_ERROR_ON".into(), "indigo".into()),
        ("MOCK_ERROR".into(), json!({"code":-32603,"message":"Internal error","data":{"details":"upstream-id-private"}}).to_string()),
        ("MOCK_PARTIAL".into(), "調査済みの結論は紫".into()),
        ("MOCK_REPLY".into(), "Earlier finding".into()),
    ]);
    w.config.agents[1]
        .env
        .insert("MOCK_READ_ONLY".into(), "1".into());
    let checks = w.dir.path().join("checks.log");
    w.config.evaluator.checks = vec![appending_check(&checks, false)];
    let out = chat_with(
        &w,
        &["--agent", "codex"],
        "Write a greeting\nnow make it indigo\npolish the wording\n",
    );
    success(&out);
    let log = String::from_utf8_lossy(&out.stderr);
    let prompts = spare(&w);
    assert_eq!(prompts.len(), 2, "{log}");
    let prompt = prompts[0]["prompt"][0]["text"].as_str().unwrap();
    for piece in ["Earlier finding", "indigo", "調査済みの結論は紫"] {
        assert_eq!(prompt.matches(piece).count(), 1, "{prompt}");
    }
    for private in ["upstream-id-private", "private reasoning"] {
        assert!(!prompt.contains(private), "{prompt}");
    }
    let envelope: Value = serde_json::from_str(
        prompt
            .lines()
            .find(|s| s.starts_with("{\"original_task\""))
            .unwrap(),
    )
    .unwrap();
    assert!(
        envelope["preexisting_changes"]
            .as_array()
            .unwrap()
            .contains(&json!("mine.txt"))
    );
    assert!(
        !envelope["preexisting_changes"]
            .as_array()
            .unwrap()
            .contains(&json!("partial.txt"))
    );
    assert!(
        envelope["changed_files"]
            .as_array()
            .unwrap()
            .contains(&json!("partial.txt"))
    );
    assert_eq!(prompts[0]["sessionId"], prompts[1]["sessionId"]);
    assert_eq!(calls(&w, "spare.jsonl", "session/load").len(), 1);
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 2, "{log}");
    assert_eq!(
        std::fs::read_to_string(checks).unwrap(),
        "xx",
        "a read-only replacement must still verify the previous writer's files"
    );
    let runs = w.store().recent_runs(20).unwrap();
    let failed = runs
        .iter()
        .find(|r| r.error_kind.as_deref() == Some("other"))
        .unwrap();
    assert!(
        runs.iter().any(|r| r.task_id == failed.task_id
            && r.candidate.agent == "zz-spare"
            && r.attempt == 1)
    );
}

#[test]
fn handoffs_keep_uncertain_tool_outcomes_without_forwarding_private_arguments() {
    let mut w = pair();
    w.config.scheduler.max_attempts = 1;
    w.config.agents.push(fixture(
        "third",
        "success",
        "sol-other",
        &w.dir.path().join("third.jsonl"),
    ));
    w.config.profiles = vec![super::profile_from(
        r#"name = "next"
        prefer = true
        agents = ["zz-spare"]"#,
    )];
    for (agent, draft) in w
        .config
        .agents
        .iter_mut()
        .zip(["first draft", "second draft"])
    {
        agent.env.insert(
            "MOCK_ERROR".into(),
            json!({"code":503,"message":"service unavailable"}).to_string(),
        );
        agent.env.insert("MOCK_PARTIAL".into(), draft.into());
    }
    w.config.agents[0].env.insert("MOCK_TOOL_UPDATES".into(),json!([
        {"sessionUpdate":"tool_call","toolCallId":"private-id","title":"private-title","kind":"execute","status":"pending","rawInput":{"token":"private-argument"}},
        {"sessionUpdate":"tool_call_update","toolCallId":"private-id","status":"in_progress"},
        {"sessionUpdate":"tool_call_update","toolCallId":"private-id","status":"completed","rawOutput":"private-output"},
        {"sessionUpdate":"tool_call_update","toolCallId":"private-id","status":"completed"},
        {"sessionUpdate":"tool_call","toolCallId":"open","title":"private-title","kind":"other","status":"in_progress"},
        {"sessionUpdate":"tool_call","toolCallId":"alien","foreign":true,"title":"other","kind":"edit","status":"completed"},
    ]).to_string());
    w.config.agents[1].env.insert(
        "MOCK_TOOL_UPDATES".into(),
        json!([
            {"sessionUpdate":"tool_call_update","toolCallId":"private-id","status":"failed"},
        ])
        .to_string(),
    );
    w.config.agents[1]
        .env
        .insert("MOCK_DISCONNECT".into(), "1".into());
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    success(&out);
    for (file, failed) in [("spare.jsonl", 0), ("third.jsonl", 1)] {
        let next = calls(&w, file, "session/prompt");
        assert_eq!(
            next.len(),
            1,
            "{file}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let prompt = next[0]["prompt"][0]["text"].as_str().unwrap();
        let envelope: Value = serde_json::from_str(
            prompt
                .lines()
                .find(|s| s.starts_with("{\"original_task\""))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            envelope["tool_activity"],
            json!({"completed":1,"failed":failed,"unknown":1}),
            "{prompt}"
        );
        assert!(
            prompt.contains("verify the external state") && prompt.contains("ask the user"),
            "{prompt}"
        );
        assert!(prompt.contains("first draft"), "{prompt}");
        if failed == 1 {
            assert!(prompt.contains("second draft"), "{prompt}");
        }
        assert!(
            !prompt.contains("private-") && !prompt.contains("private reasoning"),
            "{prompt}"
        );
    }
}

#[test]
fn a_model_exhausted_during_routing_does_not_spend_the_only_execution_attempt() {
    use orochi::{
        agents::ErrorKind,
        types::{RuntimeState, RuntimeStatus, now},
    };
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_MODELS".into(), "sol-test,sol-two".into());
    w.config.scheduler.max_attempts = 1;
    w.config.frontier = Some(super::adviser(&mut w, "judge", "LAST"));
    let gate = w.dir.path().join("decision.json");
    w.config
        .agents
        .last_mut()
        .unwrap()
        .env
        .insert("MOCK_ADVICE_GATE".into(), gate.display().to_string());
    let mut run = w
        .command()
        .args(["--no-eval", "Fix QZX9Q"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let chosen = || {
        std::fs::read(&gate)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    };
    super::until("adviser did not receive a choice", || {
        chosen().is_some() || run.try_wait().unwrap().is_some()
    });
    let Some(choice) = chosen() else {
        panic!("no decision: {:?}", run.wait_with_output().unwrap());
    };
    let model = choice["model"].as_str().unwrap();
    let mut blocked = RuntimeState::new("test", model);
    blocked.status = RuntimeStatus::Cooldown;
    blocked.cooldown_until = Some(now() + 300);
    blocked.cooldown_reason = Some(ErrorKind::RateLimit);
    w.store().save_runtime(&blocked).unwrap();
    std::fs::write(gate.with_extension("ready"), "").unwrap();
    success(&run.wait_with_output().unwrap());
    assert_eq!(calls(&w, "judge.jsonl", "session/prompt").len(), 1);
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
    let execution = w
        .store()
        .recent_runs(10)
        .unwrap()
        .into_iter()
        .find(|r| r.purpose == "execution")
        .unwrap();
    assert_ne!(execution.candidate.model, model);
}

#[test]
fn a_running_host_honors_desktop_cancellation_even_after_the_quota_resets() {
    let mut w = Workspace::new();
    w.config.agents[0].env.extend([
        ("MOCK_BEHAVIOR".into(), "rate_once".into()),
        ("MOCK_RESET_IN".into(), "4".into()),
    ]);
    w.config.activity.host_idle_secs = 60;
    let thread = super::thread_in(&w);
    let db = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let turn = db
        .queue_turn(&thread, "Review the old file", &[], "solo", "desktop")
        .unwrap();
    let mut host = w
        .command()
        .args(["host", "--thread", &thread])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let state = |id: &str| {
        db.connection()
            .query_row("SELECT state FROM turns WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    super::until("host did not save a quota hold", || {
        db.held(&thread).unwrap().is_some() && state(&turn) == "failed"
    });
    let row = db.thread(&thread).unwrap().unwrap().thread;
    assert_eq!(row.status, "held");
    let since = row.held_since.unwrap();
    assert!(db.cancel_hold(&thread, Some(since)).unwrap());
    super::until("quota reset was not reached", || {
        orochi::types::now() > row.held_until.unwrap() + 1
    });
    assert!(host.try_wait().unwrap().is_none());
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
    let next = db
        .queue_turn(&thread, "Inspect the new file", &[], "solo", "desktop")
        .unwrap();
    assert!(!db.cancel_hold(&thread, Some(since)).unwrap());
    super::until("new request should finish", || state(&next) == "completed");
    let _ = host.kill();
    host.wait().unwrap();
    assert_eq!(state(&turn), "interrupted");
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 2);
}

#[test]
fn a_read_only_routine_keeps_its_permissions_when_a_host_resumes_a_quota_hold() {
    check_held_routine(false);
    check_held_routine(true);
}

fn check_held_routine(restart: bool) {
    let mut w = Workspace::new();
    w.config.agents[0].env.extend([
        ("MOCK_BEHAVIOR".into(), "permission".into()),
        ("MOCK_RATE_ONCE".into(), "yes".into()),
        ("MOCK_RESET_IN".into(), "4".into()),
    ]);
    w.config.activity.host_idle_secs = 60;
    let thread = super::thread_in(&w);
    let store = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let turn = store
        .queue_turn(&thread, "Implement endpoint", &[], "solo", "desktop")
        .unwrap();
    store.turn_origin(&turn, "routine").unwrap();
    let start = |w: &Workspace| {
        w.command()
            .args(["host", "--thread", &thread])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut host = start(&w);
    if restart {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline && host.try_wait().unwrap().is_none() {
            if store.held(&thread).unwrap().is_some()
                && store
                    .connection()
                    .query_row(
                        "SELECT state='failed' FROM turns WHERE id=?1",
                        [&turn],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let _ = host.kill();
        host.wait().unwrap();
        assert!(store.held(&thread).unwrap().is_some());
        // A more permissive default on restart must not widen an existing request.
        w.config.residents.access = "full".into();
        host = start(&w);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline && host.try_wait().unwrap().is_none() {
        if calls(&w, "agent.jsonl", "session/prompt").len() >= 2
            && store
                .connection()
                .query_row(
                    "SELECT count(*) FROM turns WHERE state='running'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
                == 0
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let _ = host.kill();
    host.wait().unwrap();
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 2);
    assert!(
        !w.dir.path().join("repo/completed.txt").exists(),
        "resumption granted write access"
    );
    assert!(store.held(&thread).unwrap().is_none());
    let origins: Vec<(String, bool)> = store
        .connection()
        .prepare(
            "SELECT t.origin,s.read_only FROM seats s JOIN turns t ON t.id=s.turn_id
         WHERE s.lead=1 AND t.id=?1 ORDER BY s.started_at",
        )
        .unwrap()
        .query_map([&turn], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        origins,
        vec![("routine".into(), true), ("routine".into(), true)]
    );
}

#[test]
fn pinned_models_already_out_of_room_move_the_task_before_any_dispatch() {
    let w = pair();
    let time = orochi::types::now();
    w.store()
        .update_runtime("codex", "sol-test", |state| {
            let mut error =
                orochi::agents::AgentError::new(orochi::agents::ErrorKind::RateLimit, "limit");
            error.reset_at = Some(time + 90);
            orochi::scheduler::quota::fail(state, &error, time);
        })
        .unwrap();
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        calls(&w, "agent.jsonl", "session/prompt").is_empty(),
        "{log}"
    );
    assert_eq!(spare(&w).len(), 1, "{log}");
    assert!(!log.contains("every agent is out of quota"));
}

#[test]
fn a_superseded_model_does_not_keep_an_exhausted_request_from_waiting() {
    let mut w = Workspace::new();
    w.config.agents[0].env.extend([
        ("MOCK_MODELS".into(), "sol-1,sol-2".into()),
        (
            "MOCK_ERROR".into(),
            json!({"code":429,"message":"usage limit",
            "data":{"retryAfterMs":30000,"scope":"model"}})
            .to_string(),
        ),
    ]);
    let out = chat_with(&w, &[], "Write a greeting\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1, "{log}");
    assert!(log.contains("every agent is out of quota"), "{log}");
}

#[test]
fn a_missing_preset_cannot_mask_exhaustion_of_the_only_installed_model() {
    let mut w = pair();
    w.config.agents[1].command = w.dir.path().join("missing").display().to_string();
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":429,"message":"usage limit",
        "data":{"error":{"retryAfterMs":30000,"scope":"model"}}})
        .to_string(),
    );
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("every agent is out of quota"), "{log}");
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1, "{log}");
    let runtime = w.store().runtime().unwrap();
    assert!(orochi::scheduler::quota::available(
        &runtime,
        "codex",
        "other",
        orochi::types::now()
    ));
}

#[test]
fn a_real_alternative_wins_but_a_missing_or_ineligible_one_cannot_strand_a_healthy_model() {
    for other in ["ready", "missing", "blocked"] {
        let mut w = pair();
        w.config.scheduler.max_attempts = 3;
        w.config.agents[0].env.extend([
            ("MOCK_MODELS".into(), "sol-test,astra-fresh".into()),
            ("MOCK_BEHAVIOR".into(), "model_rate".into()),
        ]);
        w.config.profiles.push(super::profile_from(
            r#"name = "sol"
            agents = ["codex"]
            models = ["sol-test"]
            prefer = true"#,
        ));
        if other == "missing" {
            w.config.agents[1].command = w.dir.path().join("missing").display().to_string();
        } else if other == "blocked" {
            w.config.profiles.push(super::profile_from(
                r#"name = "needs-docs"
                agents = ["zz-spare"]
                require_mcp = ["docs"]"#,
            ));
        }
        let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
        let log = String::from_utf8_lossy(&out.stderr);
        let runs = w.store().recent_runs(4).unwrap();
        assert_eq!(runs.len(), 2, "{other}: {log}");
        assert_eq!(runs[1].candidate.model, "sol-test", "{other}: {log}");
        assert_eq!(
            runs[1].error_kind.as_deref(),
            Some("rate_limit"),
            "{other}: {log}"
        );
        assert_eq!(
            runs[0].candidate.model,
            if other == "ready" {
                "astra-test"
            } else {
                "astra-fresh"
            },
            "{other}: {log}"
        );
        assert_eq!(
            spare(&w).len(),
            usize::from(other == "ready"),
            "{other}: {log}"
        );
        assert!(!log.contains("every agent is out of quota"), "{log}");
    }
}

#[test]
fn both_gateway_paths_preserve_the_stop_and_never_replay_an_answered_rpc() {
    for ending in ["refusal", "max_turn_requests", "quota"] {
        for level in ["light", "standard"] {
            let mut w = Workspace::new();
            if ending == "quota" {
                w.config.agents[0].env.insert(
                    "MOCK_ERROR".into(),
                    json!({"code":429,"message":"usage limit","data":{"retryAfter":60}})
                        .to_string(),
                );
            } else {
                w.config.agents[0]
                    .env
                    .insert("MOCK_STOP".into(), ending.into());
            }
            drop(w.command());
            let home = w.dir.path();
            let output = Command::new("python3")
                .arg(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/fixtures/gateway_client.py"),
                )
                .args([
                    &format!("level-{level}-{ending}"),
                    env!("CARGO_BIN_EXE_orochi"),
                ])
                .arg(home.join("config.toml"))
                .arg(home.join("data"))
                .arg(home.join("repo"))
                .output()
                .unwrap();
            success(&output);
            let response = &serde_json::from_slice::<Value>(&output.stdout).unwrap()["response"];
            if ending == "quota" {
                assert_eq!(
                    response["error"]["data"]["status"], 429,
                    "{level}: {response}"
                );
                assert_eq!(
                    response["error"]["data"]["type"], "rate_limit",
                    "{level}: {response}"
                );
                assert!(
                    response["error"]["data"]["resetAt"]
                        .as_i64()
                        .is_some_and(|t| t > orochi::types::now()),
                    "{level}: {response}"
                );
            } else {
                assert_eq!(
                    response["result"]["stopReason"], ending,
                    "{level}: {response}"
                );
            }
            assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
            let db = orochi::activity::Activity::attach(&home.join("data"), 30).unwrap();
            let holds: i64 = db
                .connection()
                .query_row("SELECT count(*) FROM holds", [], |r| r.get(0))
                .unwrap();
            assert_eq!(holds, 0, "{level}: the caller already received the result");
        }
    }
}

#[test]
fn a_failed_session_load_hands_off_with_history_without_reopening_the_broken_agent() {
    for error in [
        json!({"code":429,"message":"rate limit exceeded"}),
        json!({"code":-32603,"message":"connection closed"}),
        json!({"code":503,"message":"service unavailable"}),
    ] {
        let mut w = pair();
        w.config.agents[0]
            .env
            .insert("MOCK_LOAD_ERROR".into(), error.to_string());
        let out = chat_with(
            &w,
            &["--agent", "codex"],
            "Write a greeting\nmake it blue\n",
        );
        success(&out);
        let log = String::from_utf8_lossy(&out.stderr);
        let prompts = spare(&w);
        assert_eq!(prompts.len(), 1, "{error}: {log}");
        let text = prompts[0]["prompt"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("Write a greeting") && text.contains("make it blue"),
            "{text}"
        );
        assert_eq!(calls(&w, "agent.jsonl", "session/load").len(), 1, "{log}");
        assert_eq!(calls(&w, "agent.jsonl", "session/new").len(), 1, "{log}");
        assert!(calls(&w, "spare.jsonl", "session/load").is_empty());
    }
}

#[test]
fn a_login_request_for_a_direct_reply_stays_with_the_member_who_received_it() {
    use orochi::activity::{Activity, SeatState};
    let mut w = Workspace::new();
    w.config.mailbox.enabled = true;
    success(&w.run(&["Review the tests"]));
    let db = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let (thread, turn): (String, String) = db
        .connection()
        .query_row("SELECT thread_id, id FROM turns LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    let original = db
        .create_seat(&turn, 1, "reviewer", false, true, None, None)
        .unwrap();
    db.seat_member(&original, "reviewer", None).unwrap();
    db.seat_state(&original, SeatState::Done).unwrap();
    success(&w.run(&[
        "threads",
        "send",
        &thread,
        "Check the edge cases",
        "--thread",
        "reviewer",
    ]));
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":401,"message":"expired access token"}).to_string(),
    );
    let mut host = w
        .command()
        .args(["host", "--thread", &thread])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline && host.try_wait().unwrap().is_none() {
        if db
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM items WHERE key='login_request')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let _ = host.kill();
    host.wait().unwrap();
    let view = db.thread(&thread).unwrap().unwrap();
    let notes: Vec<_> = view
        .items
        .iter()
        .filter(|i| i.key.as_deref() == Some("login_request"))
        .collect();
    assert_eq!(
        notes.len(),
        1,
        "{:?}",
        view.items
            .iter()
            .map(|i| (&i.kind, &i.member, &i.key))
            .collect::<Vec<_>>()
    );
    let notice = notes[0];
    assert_eq!(notice.member.as_deref(), Some("reviewer"));
    assert_ne!(notice.seat_id.as_deref(), Some(original.as_str()));
    assert!(
        view.seats
            .iter()
            .any(|s| Some(&s.seat_id) == notice.seat_id.as_ref() && !s.lead)
    );
    assert_eq!(
        notice.data,
        Some(json!({"agent":"test", "observed_at":w.store().login_requests().unwrap()["test"]}))
    );
}

#[test]
fn desktop_only_posts_a_sign_in_request_when_authentication_blocks_the_seat() {
    for stage in ["initialize", "session/prompt", "spare succeeds"] {
        let mut w = pair();
        if stage != "spare succeeds" {
            w.config.agents.truncate(1);
        }
        if stage == "session/prompt" {
            w.config.agents[0].env.insert(
                "MOCK_ERROR".into(),
                json!({"code":401,"message":"expired access token"}).to_string(),
            );
        } else {
            w.config.agents[0]
                .env
                .insert("MOCK_BEHAVIOR".into(), "auth".into());
        }
        let thread = super::thread_in(&w);
        let db = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30).unwrap();
        let turn = db
            .queue_turn(&thread, "Write a greeting", &[], "solo", "desktop")
            .unwrap();
        let mut host = w
            .command()
            .args(["host", "--thread", &thread])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        super::until("host did not finish the turn", || {
            db.connection()
                .query_row(
                    "SELECT state IN ('failed','completed') FROM turns WHERE id=?1",
                    [&turn],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        });
        let _ = host.kill();
        host.wait().unwrap();
        let view = db.thread(&thread).unwrap().unwrap();
        let notes: Vec<_> = view
            .items
            .iter()
            .filter(|i| i.key.as_deref() == Some("login_request"))
            .collect();
        let pending = w.store().login_requests().unwrap();
        if stage == "spare succeeds" {
            assert!(notes.is_empty());
            assert_eq!(spare(&w).len(), 1);
            continue;
        }
        assert_eq!(
            notes.len(),
            1,
            "{stage}: {:?}",
            view.items
                .iter()
                .map(|i| (&i.kind, &i.key))
                .collect::<Vec<_>>()
        );
        let note = notes[0];
        assert_eq!(note.kind, "note");
        assert_eq!(note.turn, turn);
        assert!(
            view.seats
                .iter()
                .any(|s| Some(&s.seat_id) == note.seat_id.as_ref() && s.lead)
        );
        assert_eq!(
            note.data,
            Some(json!({"agent":"codex","observed_at":pending["codex"]}))
        );
        assert_eq!(note.text, "Sign-in required.");
    }
}

#[test]
fn login_is_requested_in_place_without_another_agent_or_a_cooldown() {
    for stage in ["initialize", "session/load", "session/prompt"] {
        let mut w = pair();
        let auth = json!({"code":401,"message":"expired access token"}).to_string();
        let input = match stage {
            "initialize" => {
                w.config.agents[0]
                    .env
                    .insert("MOCK_BEHAVIOR".into(), "auth".into());
                "Write a greeting\n"
            }
            "session/load" => {
                w.config.agents[0]
                    .env
                    .insert("MOCK_LOAD_ERROR".into(), auth);
                "Write a greeting\nmake it blue\n"
            }
            _ => {
                w.config.agents[0].env.insert("MOCK_ERROR".into(), auth);
                "Write a greeting\n"
            }
        };
        let out = chat_with(&w, &["--agent", "codex"], input);
        let log = String::from_utf8_lossy(&out.stderr);
        let line = log.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            line.contains("codex login") && line.contains("/login"),
            "{stage}: {log}"
        );
        assert!(w.store().login_requests().unwrap().contains_key("codex"));
        assert!(
            !log.contains("out of quota")
                && !log.contains("carrying the request")
                && !log.contains("/reroute"),
            "{log}"
        );
        assert!(spare(&w).is_empty(), "{log}");
        assert!(calls(&w, "agent.jsonl", "session/load").len() <= 1, "{log}");
        w.config.agents[0].env.remove("MOCK_LOAD_ERROR");
        w.config.agents[0].env.remove("MOCK_ERROR");
        w.config.agents[0]
            .env
            .insert("MOCK_BEHAVIOR".into(), "success".into());
        success(&w.run(&["--agent", "codex", "Continue the greeting"]));
        assert!(w.store().login_requests().unwrap().is_empty());
    }
}

#[test]
fn a_blocked_replacement_asks_for_sign_in_instead_of_sleeping_until_the_first_limit() {
    let mut w = pair();
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":429,"message":"usage limit"}).to_string(),
    );
    w.config.agents[1]
        .env
        .insert("MOCK_BEHAVIOR".into(), "auth".into());
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("zz-spare") && log.contains("/login"), "{log}");
    assert!(!log.contains("every agent is out of quota"), "{log}");
    assert!(w.store().login_requests().unwrap().contains_key("zz-spare"));
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
    assert!(spare(&w).is_empty());
}

#[test]
fn an_ineligible_live_agent_does_not_hide_a_sign_in_needed_for_replacement() {
    let mut w = pair();
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":429,"message":"usage limit"}).to_string(),
    );
    w.config.agents[1]
        .env
        .insert("MOCK_BEHAVIOR".into(), "auth".into());
    w.config.agents.push(fixture(
        "blocked",
        "success",
        "sol-test",
        &w.dir.path().join("blocked.jsonl"),
    ));
    w.config.profiles = vec![super::profile_from(
        r#"name = "needs-docs"
        agents = ["blocked"]
        require_mcp = ["docs"]"#,
    )];
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        log.contains("zz-spare") && log.contains("sign in with /login"),
        "{log}"
    );
    assert!(!log.contains("every agent is out of quota"), "{log}");
    assert!(w.store().login_requests().unwrap().contains_key("zz-spare"));
    assert_eq!(calls(&w, "blocked.jsonl", "session/new").len(), 1);
    assert!(calls(&w, "blocked.jsonl", "session/prompt").is_empty());
}

#[test]
fn persistent_work_does_not_relaunch_after_an_unrecoverable_outage() {
    let mut w = Workspace::new();
    w.config.scheduler.max_attempts = 1;
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":503,"message":"service unavailable"}).to_string(),
    );
    let out = chat_with(&w, &["--level", "persistent"], "Inspect the README\n");
    let log = String::from_utf8_lossy(&out.stderr);
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1, "{log}");
    assert!(!log.contains("persistent level · round"), "{log}");
    assert!(!log.contains("every agent is out of quota"), "{log}");
}

#[test]
fn rpc_cancellation_or_policy_refusal_cannot_route_around_the_stop() {
    for (error, expected) in [
        (
            json!({"code":-32800,"message":"Request cancelled"}),
            "cancelled",
        ),
        (
            json!({"code":-32603,"message":"Bridge error","data":{"error":{"code":"user_denied"}}}),
            "cancelled",
        ),
        (
            json!({"code":-32603,"message":"Bridge error","data":{"error":{"finish_reason":"content_filter"}}}),
            "refusal",
        ),
        (
            json!({"code":-32603,"message":"Internal error","data":{"stopReason":"max_turn_requests"}}),
            "turn_limit",
        ),
        (
            json!({"code":403,"message":"Action forbidden by policy"}),
            "refusal",
        ),
    ] {
        let mut w = pair();
        w.config.agents[0]
            .env
            .insert("MOCK_ERROR".into(), error.to_string());
        let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(spare(&w).is_empty(), "{error}: {log}");
        assert_eq!(
            calls(&w, "agent.jsonl", "session/prompt").len(),
            1,
            "{error}: {log}"
        );
        let runs = w.store().recent_runs(5).unwrap();
        assert_eq!(
            runs[0].error_kind.as_deref(),
            Some(expected),
            "{error}: {log}"
        );
        assert_eq!(runs[0].outcome, orochi::types::Outcome::Cancelled);
        assert!(
            w.store().login_requests().unwrap().is_empty(),
            "{error}: {log}"
        );
    }
}

#[test]
fn a_bridge_can_report_sign_in_in_error_data_or_only_at_the_end_of_a_failed_stream() {
    for (data, notice) in [
        (json!({"statusCode":"401"}), ""),
        (json!({"error":{"http_status":401}}), ""),
        (json!({"cause":{"status":403,"code":"invalid_token"}}), ""),
        (json!({"error":{"code":"login_required"}}), ""),
        (json!({"error":"invalid_grant"}), ""),
        (json!({"message":"no cached token"}), ""),
        (json!({"code":"not_signed_in"}), ""),
        (json!({"details":"Please run grok login to continue"}), ""),
        (json!({}), "Run cursor-agent login to connect your account"),
        (json!({"error":{"message":"OAuth token expired"}}), ""),
        (json!({"message":"Your OAuth session has expired"}), ""),
        (json!({"message":"Please run /login"}), ""),
        (json!({}), "Not logged in · Please run /login"),
    ] {
        let mut w = pair();
        w.config.agents[0].env.insert(
            "MOCK_ERROR".into(),
            json!({"code":-32603,"message":"Internal error","data":data}).to_string(),
        );
        w.config.agents[0]
            .env
            .insert("MOCK_PARTIAL".into(), notice.into());
        let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(
            w.store().login_requests().unwrap().contains_key("codex"),
            "{data}: {notice}: {log}"
        );
        assert!(spare(&w).is_empty(), "{log}");
        assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1, "{log}");
    }
    let mut w = pair();
    w.config.agents[0].env.insert(
        "MOCK_REPLY".into(),
        "Not logged in · Please run /login".into(),
    );
    success(&w.run(&["--agent", "codex", "Show the exact login screen message"]));
    assert!(w.store().login_requests().unwrap().is_empty());
}

#[test]
fn a_selected_agent_needing_login_stops_automatic_cli_failover_too() {
    let mut w = pair();
    w.config.agents[0].env.insert(
        "MOCK_ERROR".into(),
        json!({"code":-32603,"message":"Internal error","data":{"code":"token_expired"}})
            .to_string(),
    );
    let out = w.run(&["Implement an endpoint"]);
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && log.contains("codex login"),
        "{log}"
    );
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
    assert!(spare(&w).is_empty(), "{log}");
}

#[test]
fn a_rejected_steering_rpc_cannot_replace_a_disconnected_prompts_error() {
    let mut w = pair();
    w.config.agents[0].env.extend([
        ("MOCK_STEERING".into(), "3".into()),
        ("MOCK_LOSE_PROMPT_DURING_STEER".into(), "1".into()),
    ]);
    let out = chat_with(
        &w,
        &["--agent", "codex"],
        "Write a greeting\nUse two lines\n",
    );
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(w.store().login_requests().unwrap().is_empty(), "{log}");
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1, "{log}");
    let prompts = spare(&w);
    assert_eq!(prompts.len(), 2, "{log}");
    assert!(
        !prompts[0]["prompt"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Use two lines")
    );
    assert_eq!(
        prompts[1]["prompt"][0]["text"]
            .as_str()
            .unwrap()
            .matches("Use two lines")
            .count(),
        1
    );
}

#[test]
fn accepted_mid_turn_instructions_reach_the_replacement_once() {
    let mut w = pair();
    w.config.agents[0].env.extend([
        ("MOCK_STEERING".into(), "3".into()),
        ("MOCK_FAIL_AFTER_STEER".into(), "1".into()),
    ]);
    let output = chat_with(
        &w,
        &["--agent", "codex"],
        "Write a greeting\nuse exactly two lines\n",
    );
    success(&output);
    let messages = spare(&w);
    assert_eq!(
        messages.len(),
        1,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(calls(&w, "agent.jsonl", "_session/steering").len(), 1);
    let text = messages[0]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.contains("user_updates"));
    assert_eq!(text.matches("use exactly two lines").count(), 1, "{text}");
}

#[test]
fn transient_failures_and_truncation_transfer_once_even_with_no_same_route_retries() {
    for (key, value) in [
        ("MOCK_STOP", "max_tokens".to_owned()),
        ("MOCK_ERROR", json!({"code":-32603,"message":"Failed to authenticate: connection refused"}).to_string()),
        ("MOCK_ERROR", json!({"code":-32603,"data":{"error":{"status":403,"code":"model_not_found"}}}).to_string()),
        (
            "MOCK_ERROR",
            json!({"code":-32603,"data":{"status":504}}).to_string(),
        ),
        (
            "MOCK_ERROR",
            json!({"code":-32603,"data":{"type":"overloaded_error"}}).to_string(),
        ),
        (
            "MOCK_ERROR",
            json!({"code":-32603,"data":{"error":{"status_code":503,"message":"Authentication service unavailable"}}}).to_string(),
        ),
        (
            "MOCK_ERROR",
            json!({"code":502,"message":"Failed to authenticate at the gateway"}).to_string(),
        ),
        (
            "MOCK_ERROR",
            json!({"code":-32602,"message":"configuration invalid"}).to_string(),
        ),
    ] {
        let mut w = pair();
        w.config.scheduler.max_attempts = 1;
        w.config.agents[0].env.insert(key.into(), value.clone());
        let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
        success(&out);
        let log = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            calls(&w, "agent.jsonl", "session/prompt").len(),
            1,
            "{value}: {log}"
        );
        assert_eq!(spare(&w).len(), 1, "{value}: {log}");
        assert!(w.store().login_requests().unwrap().is_empty(), "{log}");
        assert!(!log.contains("usage limit"), "{log}");
    }
}

#[test]
fn the_last_broken_agent_never_returns_the_work_to_a_previous_one() {
    let mut w = pair();
    w.config.scheduler.max_attempts = 5;
    for agent in &mut w.config.agents {
        agent.env.insert(
            "MOCK_ERROR".into(),
            json!({"code":-32603,"message":"Internal error"}).to_string(),
        );
    }
    let out = chat_with(&w, &["--agent", "codex"], "Write a greeting\n");
    success(&out);
    assert_eq!(calls(&w, "agent.jsonl", "session/prompt").len(), 1);
    assert_eq!(spare(&w).len(), 1);
}

#[test]
fn a_safety_stop_or_explicit_noninteractive_pin_stays_on_the_selected_agent() {
    for stop in ["refusal", "max_turn_requests", "cancelled", "max_tokens"] {
        let mut w = pair();
        w.config.agents[0]
            .env
            .insert("MOCK_STOP".into(), stop.into());
        if stop == "max_tokens" {
            w.config.scheduler.max_attempts = 1;
            assert!(
                !w.run(&["--agent", "codex", "Write a greeting"])
                    .status
                    .success()
            );
        } else {
            success(&chat_with(&w, &["--agent", "codex"], "Write a greeting\n"));
        }
        assert_eq!(
            calls(&w, "agent.jsonl", "session/prompt").len(),
            1,
            "{stop}"
        );
        assert!(spare(&w).is_empty(), "{stop}");
    }
}

#[test]
fn acp_v2_failures_pass_the_task_to_a_different_agent_once_and_auth_waits_for_the_person() {
    for outcome in ["drop", "quota", "expired"] {
        let mut w = pair();
        let mut first = super::v2_fixture("first", &w.dir.path().join("agent.jsonl"));
        first.env.insert("V2_OUTCOME".into(), outcome.into());
        w.config.agents[0] = first;
        let out = chat_with(&w, &["--agent", "first"], "Write an indigo greeting\n");
        let log = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            calls(&w, "agent.jsonl", "session/prompt").len(),
            1,
            "{outcome}: {log}"
        );
        assert!(calls(&w, "agent.jsonl", "auth/login").is_empty());
        let pending = w.store().login_requests().unwrap();
        if outcome == "expired" {
            assert!(pending.contains_key("first"), "{log}");
            assert!(spare(&w).is_empty(), "{log}");
        } else {
            success(&out);
            let prompts = spare(&w);
            assert_eq!(prompts.len(), 1, "{outcome}: {log}");
            assert!(
                prompts[0]["prompt"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("indigo greeting"),
                "{log}"
            );
            assert!(pending.is_empty());
        }
    }
}
