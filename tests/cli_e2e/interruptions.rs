use super::{Workspace, chat_with, handoff, session_requests, success};
use orochi::activity::Activity;
use serde_json::{Value, json};
use std::io::Write;

fn new_thread(w: &Workspace) -> String {
    let result = w.run(&["threads", "new", "--json"]);
    success(&result);
    serde_json::from_slice::<Value>(&result.stdout).unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn prompts(w: &Workspace) -> Vec<String> {
    session_requests(w)
        .into_iter()
        .filter(|(method, ..)| method == "session/prompt")
        .map(|(_, _, text)| text)
        .collect()
}

fn persistent() -> Workspace {
    let mut w = Workspace::new();
    let ready = w.dir.path().join("ready");
    w.config.scheduler.prompt_timeout_secs = 20;
    w.config.scheduler.discovery_timeout_secs = 15;
    w.config.agents[0].env.extend([
        ("MOCK_STEERING_READY".into(), ready.display().to_string()),
        ("MOCK_REPLY".into(), "次の工程で検証します".into()),
        ("MOCK_READ_ONLY".into(), "1".into()),
    ]);
    w
}

#[test]
fn a_new_request_does_not_inherit_a_completed_or_open_plan_on_restart() {
    for state in ["done", "doing"] {
        let w = persistent();
        let thread = new_thread(&w);
        let activity = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
        let previous = json!({"plan":["OLD_ONLY"], "status":[state]});
        activity
            .set_management(&thread, &previous.to_string())
            .unwrap();
        let request = format!(
            "別件です。単独でNEWを実装。{}末尾の制約を守ること。\n",
            "あ".repeat(4300)
        );
        let output = chat_with(
            &w,
            &["--level", "persistent", "--thread", &thread],
            &request,
        );
        success(&output);
        let calls = prompts(&w);
        assert_eq!(
            calls.len(),
            2,
            "{state}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let wake = &calls[1];
        assert!(wake.contains("Orochi (persistent level)") && wake.contains("NEWを実装"));
        assert!(
            !wake.contains("OLD_ONLY"),
            "an old {state} step leaked into a new request"
        );
        assert!(wake.contains("末尾の制約を守ること。"));
        assert!(
            !activity
                .management(&thread)
                .unwrap()
                .unwrap_or_default()
                .contains("OLD_ONLY")
        );
    }
}

#[test]
fn an_explicit_continuation_recovers_the_plan_of_the_original_request() {
    let w = persistent();
    let thread = new_thread(&w);
    let activity = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    success(&chat_with(
        &w,
        &["--thread", &thread],
        "単独でALPHAを実装\n",
    ));
    activity
        .set_management(
            &thread,
            &json!({"plan":["ORIGINAL_STEP"], "status":["doing"]}).to_string(),
        )
        .unwrap();
    success(&chat_with(
        &w,
        &["--level", "persistent", "--thread", &thread],
        "続けて\n",
    ));
    let calls = prompts(&w);
    let wake = calls.last().unwrap();
    assert!(
        wake.contains("Orochi (persistent level)") && wake.contains("ORIGINAL_STEP"),
        "{wake}"
    );
    assert!(wake.contains("ALPHAを実装"));
}

#[test]
fn a_direct_user_correction_to_the_active_lead_survives_a_persistent_wake_once() {
    let mut w = persistent();
    w.config.mailbox.enabled = true;
    w.config.agents[0]
        .env
        .insert("MOCK_STEERING".into(), "8".into());
    let ready = w.dir.path().join("ready");
    let output = handoff::run_steering_regression(
        &w,
        &["--peer-name", "working-lead", "--level", "persistent"],
        |child, input| {
            writeln!(input, "単独でALPHAを実装してください。").unwrap();
            handoff::wait_for_steering_file(&ready, child);
            success(&w.run(&["peers", "--say", "ROOM_ONLY"]));
            success(&w.run(&[
                "peers",
                "--to",
                "working-lead",
                "--say",
                "BETAを採用してください。",
            ]));
        },
    );
    success(&output);
    let calls = prompts(&w);
    assert_eq!(
        calls.len(),
        2,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        w.log().matches(r#""method": "_session/steering""#).count(),
        1
    );
    let wake = &calls[1];
    assert!(wake.contains("Orochi (persistent level)"));
    assert!(!wake.contains("ROOM_ONLY"));
    assert_eq!(wake.matches("BETAを採用").count(), 1, "{wake}");
    let activity = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let accepted: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM items WHERE key='user_correction' AND text LIKE '%BETA%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(accepted, 1);
}

#[test]
fn a_cli_stop_during_persistent_setup_fences_dispatch_even_before_host_polling() {
    for team in [false, true] {
        let mut w = Workspace::new();
        // What is tested happens as an agent starts for the second message.
        w.config.scheduler.keep_warm_secs = 0;
        let gate = w.dir.path().join("round");
        w.config.scheduler.discovery_timeout_secs = 12;
        w.config.agents[0]
            .env
            .insert("MOCK_PERSIST_SETUP_GATE".into(), gate.display().to_string());
        let thread = new_thread(&w);
        let db = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
        let output = handoff::run_steering_regression(
            &w,
            &["--level", "persistent", "--thread", &thread],
            |child, input| {
                writeln!(input, "Implement the greeting").unwrap();
                handoff::wait_for_steering_file(&w.dir.path().join("round-setup"), child);
                let turn = db.thread(&thread).unwrap().unwrap().running_turn.unwrap();
                let mut args = vec!["--json", "threads", "interrupt", &thread];
                if team {
                    args.extend(["--team", &turn]);
                }
                let reply = w.run(&args);
                success(&reply);
                if team {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&reply.stdout).unwrap()["stopped"],
                        true
                    );
                } else {
                    // Simulate the host consuming the control but not yet delivering the key.
                    assert_eq!(db.take_control(&thread).unwrap().unwrap().0, "interrupt");
                }
                std::fs::write(w.dir.path().join("round-release"), "").unwrap();
            },
        );
        success(&output);
        assert_eq!(
            prompts(&w).len(),
            1,
            "team={team}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let state: String = db
            .connection()
            .query_row("SELECT state FROM turns WHERE origin='persist'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "interrupted");
    }
}

#[test]
fn a_consumed_stop_in_the_gap_after_round_five_prevents_the_sixth_prompt() {
    let mut w = Workspace::new();
    w.config.agents[0].env.extend([
        ("MOCK_PROGRESS_DIGITS".into(), "1".into()),
        ("MOCK_READ_ONLY".into(), "1".into()),
    ]);
    let thread = new_thread(&w);
    let db = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    // Reproduce a consumed key deterministically at the reservation boundary.
    // The Activity test exercises the public interrupt path in this exact gap.
    db.connection()
        .execute_batch(
            "CREATE TRIGGER stop_between_rounds AFTER UPDATE OF wake_reserved ON turns
         WHEN NEW.wake_reserved=1 AND (SELECT count(*) FROM turns WHERE state='completed')=5
         BEGIN
             INSERT INTO controls(thread_id,kind,interrupt_turn,created_at,consumed_at)
             VALUES(NEW.thread_id,'interrupt',NEW.id,NEW.ended_at,NEW.ended_at);
         END;",
        )
        .unwrap();
    let output = chat_with(
        &w,
        &["--level", "persistent", "--thread", &thread],
        "単独で進捗を書いてください。\n",
    );
    success(&output);
    assert_eq!(
        prompts(&w).len(),
        5,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(w.dir.path().join("repo/progress.txt")).unwrap(),
        "00005"
    );
    assert_eq!(
        db.connection()
            .query_row(
                "SELECT count(*) FROM controls WHERE applied_at IS NOT NULL AND kind='interrupt'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let next = chat_with(&w, &["--thread", &thread], "別件です。単独でNEWを実装。\n");
    success(&next);
    assert_eq!(prompts(&w).len(), 6);
}

#[test]
fn the_read_only_partner_only_auto_approves_correlated_builtin_mailbox_reads_and_status() {
    let mut w = Workspace::new();
    w.config.mailbox.enabled = true;
    w.config.org.max_members = 2;
    w.config.scheduler.prompt_timeout_secs = 15;
    let proof = w.dir.path().join("approval-decisions.json");
    w.config.agents[0].harness = Some("codex".into());
    w.config.agents[0].env.extend([
        ("MOCK_CODEX_APPROVAL".into(), proof.display().to_string()),
        ("MOCK_READ_ONLY".into(), "1".into()),
    ]);
    let output = chat_with(
        &w,
        &["--permission", "deny"],
        "2人の開発チームで画面とサーバーを実装してください。\n",
    );
    success(&output);
    let bytes = std::fs::read(&proof).unwrap_or_else(|error| {
        panic!(
            "{error}, {} / {}",
            String::from_utf8_lossy(&output.stderr),
            std::fs::read_to_string(w.dir.path().join("agent.jsonl.err")).unwrap_or_default(),
        )
    });
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!(["once", "once", "once", "deny", "deny", "deny"])
    );
    let db = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let saved: i64 = db.connection().query_row(
        "SELECT count(*) FROM items WHERE text LIKE '%PRIVATE_MAILBOX_BODY%' OR data LIKE '%PRIVATE_MAILBOX_BODY%'",
        [], |row| row.get(0)
    ).unwrap();
    assert_eq!(saved, 0);
}
