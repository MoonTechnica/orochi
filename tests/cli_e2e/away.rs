//! Work goes on while the person is not there: what an agent stops to ask is decided by Orochi
//! Brain where it can be undone, what only the person can do is said and holds up nothing else,
//! and what has to be waited for is waited for (the user's request 2026-12-26).
use super::{Workspace, committed_repository, fixture, success, thread_in, until};
use orochi::activity::Activity;
use serde_json::json;
use std::time::Duration;

fn workspace(replies: &[&str], brain: serde_json::Value) -> Workspace {
    let mut w = Workspace::new();
    committed_repository(&w);
    w.config.activity.host_idle_secs = 60;
    w.config.scheduler.discovery_timeout_secs = 20;
    w.config.scheduler.prompt_timeout_secs = 20;
    w.config.scheduler.answer_secs = 0;
    let mut agent = fixture(
        "test",
        "success",
        "sol-test",
        &w.dir.path().join("agent.jsonl"),
    );
    let count = w.dir.path().join("replies").display().to_string();
    for (key, value) in [
        ("MOCK_FOLLOW", brain.to_string()),
        ("MOCK_REPLIES", json!(replies).to_string()),
        ("MOCK_REPLIES_AT", count),
    ] {
        agent.env.insert(key.into(), value);
    }
    w.config.agents = vec![agent];
    w
}

fn rows(w: &Workspace, sql: &str) -> Vec<String> {
    Activity::attach(&w.dir.path().join("data"), 30)
        .unwrap()
        .connection()
        .prepare(sql)
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Every turn, oldest first, as `origin state`.
fn turns(w: &Workspace) -> Vec<String> {
    rows(
        w,
        "SELECT COALESCE(origin,'person') || ' ' || state FROM turns ORDER BY ordinal",
    )
}

fn asked_of_person(w: &Workspace) -> Vec<String> {
    rows(w, "SELECT text FROM v_mentions ORDER BY message_id")
}

/// What was asked, of Brain (`true`) or of the agent at work, oldest first.
fn prompts(w: &Workspace, brain: bool) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|r| r["method"] == "session/prompt")
        .filter_map(|r| r["params"]["prompt"][0]["text"].as_str().map(str::to_owned))
        .filter(|text| text.contains("You are Orochi Brain") == brain)
        .collect()
}

fn ended(w: &Workspace, want: &[&str]) {
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while turns(w) != want {
        let now = std::time::Instant::now();
        assert!(now < deadline, "{:?} is not {want:?}", turns(w));
        std::thread::sleep(Duration::from_millis(50));
    }
    // And nothing more comes of it.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(turns(w), want);
}

fn host(w: &Workspace, thread: &str) -> std::process::Child {
    w.command()
        .args(["host", "--thread", thread])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn what_a_turn_stops_to_ask_is_decided_and_the_work_goes_on() {
    let w = workspace(
        &[
            "2案あります。A案で実装を始めてよいですか？",
            "実装しました。",
        ],
        json!({"action": "continue", "say": "A案で実装してください。", "ask": "本番の鍵を登録してください。"}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    ended(&w, &["person completed", "brain_answer completed"]);
    let brain = prompts(&w, true);
    assert_eq!(brain.len(), 1);
    for part in ["Implement paging", "A案で実装を始めてよいですか？"] {
        assert!(brain[0].contains(part), "{part}: {}", brain[0]);
    }
    let lead = prompts(&w, false);
    assert!(lead[0].contains("STATUS: wait"), "{}", lead[0]);
    for part in [
        "A案で実装してください。",
        "in the person's place",
        "approves no payment",
    ] {
        assert!(lead[1].contains(part), "{part}: {}", lead[1]);
    }
    assert_eq!(asked_of_person(&w), ["@you 本番の鍵を登録してください。"]);
}

/// A turn that ends is where its work stops, so one that ended saying the work is not done
/// is carried on, and one that then says it is done is left alone (the user's word 2026-12-31).
#[test]
fn a_turn_that_ended_with_the_work_not_done_is_carried_on_until_it_is() {
    let mut w = workspace(
        &[
            "まだ実装できていません。調査までで、編集には進めませんでした。",
            "実装しました。",
        ],
        json!({"action": "done"}),
    );
    w.config.scheduler.unfinished = 3;
    let left = w.dir.path().join("left").display().to_string();
    let answers = json!([
        {"action": "continue", "say": "調査は済んでいるので、実装とテストまで終わらせてください。", "ask": null},
        {"action": "done", "say": "", "ask": null}
    ]);
    for (key, value) in [("MOCK_LEFT", answers.to_string()), ("MOCK_LEFT_AT", left)] {
        w.config.agents[0].env.insert(key.into(), value);
    }
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    ended(&w, &["person completed", "brain_answer completed"]);
    let brain = prompts(&w, true);
    assert_eq!(brain.len(), 2, "{brain:?}");
    for part in ["Implement paging", "まだ実装できていません"] {
        assert!(brain[0].contains(part), "{part}: {}", brain[0]);
    }
    assert!(brain[1].contains("実装しました。"), "{}", brain[1]);
    let lead = prompts(&w, false);
    assert!(
        lead[1].contains("実装とテストまで終わらせてください"),
        "{}",
        lead[1]
    );
    assert!(asked_of_person(&w).is_empty());
}

#[test]
fn a_person_who_answers_in_time_is_the_one_who_decides() {
    let mut w = workspace(
        &["Shall I take plan A?", "Built."],
        json!({"action": "continue", "say": "Take plan A."}),
    );
    w.config.scheduler.answer_secs = 6;
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the first turn did not end", || {
        turns(&w) == ["person completed"]
    });
    success(&w.run(&["threads", "send", &thread, "No, plan B"]));
    until("the answer did not run", || turns(&w).len() == 2);
    std::thread::sleep(Duration::from_secs(8));
    assert_eq!(turns(&w), ["person completed", "person completed"]);
    assert!(prompts(&w, true).is_empty());
}

#[test]
fn nothing_is_decided_for_a_person_who_turned_it_off_or_was_told_everything() {
    let mut off = workspace(&["Shall I take plan A?"], json!({"action": "done"}));
    off.config.scheduler.answers = 0;
    let told = workspace(&["It is all built."], json!({"action": "done"}));
    for w in [off, told] {
        let thread = thread_in(&w);
        success(&w.run(&["threads", "send", &thread, "Implement paging"]));
        ended(&w, &["person completed"]);
        assert!(prompts(&w, true).is_empty());
    }
}

#[test]
fn a_blocked_persistent_request_is_answered_and_carried_to_its_end() {
    let w = workspace(
        &[
            "案の承認をください。\nSTATUS: blocked",
            "All built.\nSTATUS: done",
        ],
        json!({"action": "continue", "say": "Approved: build it as proposed."}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "level", &thread, "persistent"]));
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    ended(&w, &["person completed", "brain_answer completed"]);
    assert_eq!(rows(&w, "SELECT level FROM threads"), ["persistent"]);
}

/// The person's answer to what only they could do used to be a request of its own, and the work
/// it was about was lost.
#[test]
fn what_only_the_person_can_do_waits_for_them_and_their_answer_goes_on_with_the_request() {
    let w = workspace(
        &[
            "The plan has to be bought.\nSTATUS: blocked",
            "Bought, then. More is left.",
            "All built.\nSTATUS: done",
        ],
        json!({"action": "ask", "say": "Buy the plan."}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "level", &thread, "persistent"]));
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the person was not told", || {
        asked_of_person(&w) == ["@you Buy the plan."]
    });
    ended(&w, &["person completed"]);
    success(&w.run(&["threads", "send", &thread, "I bought it"]));
    ended(
        &w,
        &["person completed", "person completed", "persist completed"],
    );
    let wake = prompts(&w, false).pop().unwrap();
    for part in ["Implement paging", "I bought it"] {
        assert!(wake.contains(part), "{part}: {wake}");
    }
}

#[test]
fn a_persistent_request_is_woken_at_the_time_it_named() {
    let w = workspace(
        &[
            "The recording runs.\nSTATUS: wait 3s",
            "It passed.\nSTATUS: done",
        ],
        json!({"action": "done"}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "level", &thread, "persistent"]));
    success(&w.run(&["threads", "send", &thread, "Record for eight hours"]));
    ended(&w, &["person completed", "persist completed"]);
    let wake = prompts(&w, false).pop().unwrap();
    for part in [
        "The time you were waiting for has come",
        "Record for eight hours",
    ] {
        assert!(wake.contains(part), "{part}: {wake}");
    }
    assert!(prompts(&w, true).is_empty(), "nobody has to be asked");
}

/// An update of the app, a restart of the machine: the wait is in the store and the keeper
/// starts a host for it.
#[cfg(unix)]
#[test]
fn a_wait_outlives_its_host_and_the_keeper_starts_another() {
    let w = workspace(
        &["The recording runs.\nSTATUS: wait 8s", "It passed."],
        json!({"action": "done"}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", "--no-host", &thread, "Record it"]));
    let mut host = host(&w, &thread);
    until("the wait was not kept", || {
        rows(&w, "SELECT thread_id FROM follows") == [thread.clone()]
    });
    host.kill().unwrap();
    host.wait().unwrap();
    let command = w.command();
    let arg = |flag: &str| {
        let args: Vec<_> = command.get_args().collect();
        let at = args.iter().position(|a| *a == flag).unwrap();
        args[at + 1].to_owned()
    };
    let mut keeper = std::process::Command::new(command.get_program())
        .arg("--internal-keeper")
        .arg(arg("--config"))
        .arg(arg("--data-dir"))
        .env("OROCHI_MEMORY_ROOM", "plenty")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    until("the work was not taken up again", || {
        turns(&w) == ["person completed", "brain_answer completed"]
    });
    assert!(rows(&w, "SELECT thread_id FROM follows").is_empty());
    until("the keeper stayed with nothing to wait for", || {
        keeper.try_wait().unwrap().is_some()
    });
}

#[test]
fn an_agents_question_nobody_answers_is_answered_and_one_that_is_theirs_stays_open() {
    for (pick, given) in [(json!(2), true), (json!(null), false)] {
        let mut w = workspace(&["Done."], json!({"answer": pick, "why": "It is enough."}));
        w.config.agents[0]
            .env
            .insert("MOCK_BEHAVIOR".into(), "question".into());
        let thread = thread_in(&w);
        success(&w.run(&["threads", "send", &thread, "Implement endpoint"]));
        until("Brain was not asked", || prompts(&w, true).len() == 1);
        let answered = w.dir.path().join("repo/answered.txt");
        if given {
            until("the agent got no answer", || answered.exists());
            let answer = std::fs::read_to_string(&answered).unwrap();
            assert!(answer.contains("SQLite"), "{answer}");
            assert_eq!(rows(&w, "SELECT answered_by FROM prompts"), ["brain"]);
        } else {
            std::thread::sleep(Duration::from_secs(3));
            assert!(!answered.exists());
            assert_eq!(rows(&w, "SELECT id FROM v_open_prompts").len(), 1);
            assert_eq!(prompts(&w, true).len(), 1, "asked once");
            success(&w.run(&["threads", "interrupt", &thread]));
        }
    }
}

/// A stop that came while the turn's checks ran was read as a failure, and Brain took up again
/// what the person had just stopped (found 2026-12-27; the host then never left either).
#[test]
fn what_the_person_stops_as_it_ends_is_not_taken_up_again() {
    let mut w = workspace(
        &["Shall I go on?"],
        json!({"action": "continue", "say": "Go on."}),
    );
    let running = w.dir.path().join("checking");
    w.config.evaluator.checks = vec![orochi::config::CheckCommand {
        name: "tests".into(),
        command: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("touch '{}'; sleep 4; exit 1", running.display()),
        ],
    }];
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", "--no-host", &thread, "Implement paging"]));
    let mut host = host(&w, &thread);
    until("no check ran", || running.exists());
    success(&w.run(&["threads", "stop", &thread]));
    until("the host stayed", || host.try_wait().unwrap().is_some());
    assert_eq!(turns(&w), ["person interrupted"]);
    assert!(prompts(&w, true).is_empty());
    assert!(rows(&w, "SELECT thread_id FROM follows").is_empty());
}

#[test]
fn stopping_a_conversation_that_waits_ends_the_wait() {
    let w = workspace(
        &["The recording runs.\nSTATUS: wait 3h"],
        json!({"action": "done"}),
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", "--no-host", &thread, "Record it"]));
    let mut host = host(&w, &thread);
    until("the wait was not kept", || {
        rows(&w, "SELECT thread_id FROM follows") == [thread.clone()]
    });
    success(&w.run(&["threads", "stop", &thread]));
    until("the host stayed", || host.try_wait().unwrap().is_some());
    assert!(rows(&w, "SELECT thread_id FROM follows").is_empty());
}
