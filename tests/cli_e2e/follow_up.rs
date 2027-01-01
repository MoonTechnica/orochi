//! A turn that ended without finishing is gone on with, or handed to the person, on Orochi
//! Brain's word, and a request Brain gave is carried through like the person's own (2026-12-25).
use super::{Workspace, committed_repository, fixture, success, thread_in, until};
use orochi::{activity::Activity, config::CheckCommand};
use serde_json::json;
use std::time::Duration;

/// Every turn, oldest first: who began it and how it ended.
fn turns(w: &Workspace) -> Vec<(String, String)> {
    Activity::attach(&w.dir.path().join("data"), 30)
        .unwrap()
        .connection()
        .prepare("SELECT COALESCE(origin,'person'), state FROM turns ORDER BY ordinal")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// A project whose check passes from its `passes`th run on.
fn workspace(brain: serde_json::Value, passes: u32) -> Workspace {
    let mut w = Workspace::new();
    committed_repository(&w);
    w.config.activity.host_idle_secs = 60;
    w.config.scheduler.discovery_timeout_secs = 20;
    w.config.scheduler.prompt_timeout_secs = 20;
    w.config.scheduler.max_attempts = 1;
    w.config.scheduler.retry_wait_secs = 0;
    let mut agent = fixture(
        "test",
        "success",
        "sol-test",
        &w.dir.path().join("agent.jsonl"),
    );
    agent.env.insert("MOCK_FOLLOW".into(), brain.to_string());
    w.config.agents = vec![agent];
    let count = w.dir.path().join("runs");
    w.config.evaluator.checks = vec![CheckCommand {
        name: "tests".into(),
        command: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!(
                "echo x >> '{0}'; echo 'assertion left == right in paging'; [ $(wc -l < '{0}') -ge {passes} ]",
                count.display()
            ),
        ],
    }];
    w
}

/// What Brain was shown, one entry for each time it was asked.
fn asked(w: &Workspace) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|r| r["method"] == "session/prompt")
        .filter_map(|r| r["params"]["prompt"][0]["text"].as_str().map(str::to_owned))
        .filter(|text| text.contains("You are Orochi Brain"))
        .collect()
}

/// What the lead was told of a check that failed after its turn.
fn told(w: &Workspace) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|r| r["method"] == "session/prompt")
        .filter_map(|r| r["params"]["prompt"][0]["text"].as_str().map(str::to_owned))
        .filter(|text| text.contains("Orochi ran the project's checks after your last turn"))
        .collect()
}

#[test]
fn a_failed_check_is_told_to_the_lead_at_once_with_what_it_printed_and_nobody_is_asked_first() {
    let w = workspace(json!({"action": "ask", "say": "Never asked."}), 2);
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the work did not go on", || {
        turns(&w).last().is_some_and(|t| t.1 == "completed")
    });
    assert_eq!(
        turns(&w),
        [("person", "failed"), ("brain_follow_up", "completed")]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    assert!(asked(&w).is_empty(), "{:?}", asked(&w));
    let told = told(&w);
    assert_eq!(told.len(), 1);
    for part in ["`tests` failed", "left == right in paging"] {
        assert!(told[0].contains(part), "{part}: {}", told[0]);
    }
}

#[test]
fn a_check_that_fails_again_after_the_lead_was_told_is_brains_to_look_at() {
    let w = workspace(
        json!({"action": "continue", "say": "The paging test fails. Fix it and run the tests."}),
        3,
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the work did not go on", || {
        turns(&w).last().is_some_and(|t| t.1 == "completed")
    });
    assert_eq!(
        turns(&w),
        [
            ("person", "failed"),
            ("brain_follow_up", "failed"),
            ("brain_follow_up", "completed")
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    let asked = asked(&w);
    assert_eq!(asked.len(), 1);
    for part in [
        "Implement paging",
        "`tests` failed",
        "left == right in paging",
    ] {
        assert!(asked[0].contains(part), "{part}: {}", asked[0]);
    }
}

#[test]
fn what_only_the_person_can_settle_is_said_and_waits_for_them() {
    let w = workspace(
        json!({"action": "ask", "say": "Choose a payment provider."}),
        9,
    );
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("nobody was told", || {
        Activity::attach(&w.dir.path().join("data"), 30)
            .unwrap()
            .mentions(None)
            .unwrap()
            .iter()
            .any(|m| m.text.contains("Choose a payment provider."))
    });
    std::thread::sleep(Duration::from_secs(2));
    // The lead was told of the check once; that it failed again was Brain's to look at.
    assert_eq!(
        turns(&w),
        [("person", "failed"), ("brain_follow_up", "failed")]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
}

#[test]
fn brain_goes_on_only_so_often_before_it_waits_for_the_person() {
    let w = workspace(json!({"action": "continue", "say": "Try again."}), 99);
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("it did not go on twice", || {
        turns(&w).iter().filter(|t| t.1 == "failed").count() == 3
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(turns(&w).len(), 3, "{:?}", turns(&w));
    // The lead was told once itself; Brain was asked the time after.
    assert_eq!((told(&w).len(), asked(&w).len()), (1, 1));
    success(&w.run(&["threads", "interrupt", &thread]));
}

/// Hours of work Brain had handed to a conversation at the persistent level ended after one
/// turn, with steps of its plan still open, and waited all night for the person.
#[test]
fn a_request_brain_gave_is_carried_through_until_its_plan_is_done() {
    for origin in ["brain_team", "brain_dispatch"] {
        let mut w = Workspace::new();
        let root = committed_repository(&w);
        w.config.mailbox.enabled = true;
        w.config.scheduler.discovery_timeout_secs = 20;
        w.config.scheduler.prompt_timeout_secs = 40;
        w.config.agents[0]
            .env
            .insert("MOCK_BEHAVIOR".into(), "persist".into());
        let thread = thread_in(&w);
        success(&w.run(&["threads", "level", &thread, "persistent"]));
        success(&w.run(&[
            "threads",
            "send",
            "--no-host",
            &thread,
            "Write a short report",
        ]));
        Activity::attach(&w.dir.path().join("data"), 30)
            .unwrap()
            .connection()
            .execute("UPDATE turns SET origin=?1", [origin])
            .unwrap();
        let mut host = w
            .command()
            .args(["host", "--thread", &thread])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        until("the first turn did not end", || {
            turns(&w)
                .first()
                .is_some_and(|t| t.1 != "running" && t.1 != "queued")
        });
        let log = || std::fs::read_to_string(root.join(".orochi/persist-log.txt")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while log() != "FIRST\nWAKE\nWAKE\nWAKE\n" {
            assert!(std::time::Instant::now() < deadline, "{origin}: {}", log());
            std::thread::sleep(Duration::from_millis(50));
        }
        success(&w.run(&["threads", "stop", &thread]));
        host.wait().unwrap();
    }
}

/// A service that broke is given time before Brain looks, and an update of the app in that time
/// must not take the host away.
#[test]
fn a_replaced_host_stays_for_what_brain_is_still_to_look_at() {
    let mut w = workspace(json!({"action": "continue", "say": "Carry on."}), 1);
    w.config.activity.host_idle_secs = 600;
    w.config.scheduler.retry_wait_secs = 1;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BREAK_ON".into(), "Implement paging".into());
    env.insert("MOCK_BREAK_TIMES".into(), "1".into());
    let thread = thread_in(&w);
    success(&w.run(&["threads", "send", "--no-host", &thread, "Implement paging"]));
    let template = w.command();
    let installed = w.dir.path().join("orochi-installed");
    std::fs::copy(template.get_program(), &installed).unwrap();
    let mut host = std::process::Command::new(&installed)
        .args(template.get_args())
        .args(["host", "--thread", &thread])
        .env("OROCHI_MEMORY_ROOM", "plenty")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    until("the first turn did not break off", || {
        turns(&w).first().is_some_and(|t| t.1 == "failed")
    });
    let next = w.dir.path().join("orochi-next");
    std::fs::copy(template.get_program(), &next).unwrap();
    std::fs::File::options()
        .append(true)
        .open(&next)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    std::fs::rename(&next, &installed).unwrap();
    until("the replaced host did not leave", || {
        host.try_wait().unwrap().is_some()
    });
    assert_eq!(turns(&w).len(), 2, "{:?}", turns(&w));
    assert_eq!(turns(&w)[1].0, "brain_follow_up");
}

/// Where the store does not keep that a turn was Brain's, the count in it stays at nothing, and
/// one host went on by itself without end (2026-12-25).
#[test]
fn brain_stops_going_on_even_where_the_store_does_not_count_it() {
    let w = workspace(json!({"action": "continue", "say": "Try again."}), 99);
    let thread = thread_in(&w);
    Activity::attach(&w.dir.path().join("data"), 30)
        .unwrap()
        .connection()
        .execute_batch(
            "CREATE TRIGGER forgets AFTER UPDATE OF origin ON turns
             WHEN NEW.origin='brain_follow_up'
             BEGIN UPDATE turns SET origin='background' WHERE id=NEW.id; END;",
        )
        .unwrap();
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("it did not go on twice", || {
        turns(&w).iter().filter(|t| t.1 == "failed").count() == 3
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(turns(&w).len(), 3, "{:?}", turns(&w));
    assert_eq!(turns(&w)[1].0, "background", "the trigger took");
    success(&w.run(&["threads", "interrupt", &thread]));
}

#[test]
fn a_host_whose_store_was_deleted_leaves() {
    let mut w = workspace(json!({"action": "done"}), 1);
    w.config.activity.host_idle_secs = 600;
    let thread = thread_in(&w);
    let mut host = w
        .command()
        .args(["host", "--thread", &thread])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let registered = || {
        Activity::attach(&w.dir.path().join("data"), 30)
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM hosts", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 1
    };
    until("the host did not start", registered);
    // Moved away rather than deleted, which fails while the starting host still writes there,
    // and another store made in its place: what is there now is not this host's.
    let data = w.dir.path().join("data");
    std::fs::rename(&data, w.dir.path().join("gone")).unwrap();
    drop(Activity::open(&data, 30).unwrap());
    until("the host stayed", || host.try_wait().unwrap().is_some());
}

/// Nothing that runs is ended for memory, so what is new waits, says so, and goes on by itself.
#[cfg(unix)]
#[test]
fn a_message_waits_while_other_agents_hold_the_memory_and_then_runs() {
    use orochi::process::{Lease, identity};
    let w = workspace(json!({"action": "done"}), 0);
    let thread = thread_in(&w);
    let mut other = std::process::Command::new("python3")
        .args(["-c", "import time; time.sleep(120)"])
        .spawn()
        .unwrap();
    let me = identity(std::process::id() as i32).unwrap();
    let leases = w.dir.path().join("data/processes");
    std::fs::create_dir_all(&leases).unwrap();
    let lease = Lease {
        owner: me,
        supervisor: me,
        agent: identity(other.id() as i32),
        descendants: vec![],
        detached: vec![],
        thread: None,
    };
    std::fs::write(
        leases.join("another.json"),
        serde_json::to_vec(&lease).unwrap(),
    )
    .unwrap();
    let sent = w
        .command()
        .args(["threads", "send", &thread, "Implement paging"])
        .env("OROCHI_MEMORY_ROOM", "short")
        .output()
        .unwrap();
    success(&sent);
    let stages = || -> Vec<String> {
        let store = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
        let mut asked = store
            .connection()
            .prepare("SELECT text FROM items WHERE kind='stage' ORDER BY id")
            .unwrap();
        let rows = asked.query_map([], |r| r.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    until("it did not say that it waits", || {
        stages().iter().any(|s| s == "memory")
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(!stages().iter().any(|s| s == "agents"), "{:?}", stages());
    other.kill().unwrap();
    other.wait().unwrap();
    until("it did not go on", || {
        turns(&w)
            .first()
            .is_some_and(|t| t.1 != "running" && t.1 != "queued")
    });
    // The checks that follow the agent's turn are a stage too; the waits end with the agents.
    let waits: Vec<String> = stages().into_iter().filter(|s| s != "checking").collect();
    assert_eq!(
        waits.last().map(String::as_str),
        Some("agents"),
        "{waits:?}"
    );
    success(&w.run(&["threads", "interrupt", &thread]));
}

/// What the lead was woken with at the persistent level, oldest first.
fn wakes(w: &Workspace) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|r| r["method"] == "session/prompt")
        .filter_map(|r| r["params"]["prompt"][0]["text"].as_str().map(str::to_owned))
        .filter(|text| text.contains("Orochi (persistent level)"))
        .collect()
}

/// A lead never sees the checks run after its turn, so it called work done over a test that
/// failed five times running (read from the user's store, 2026-12-25).
#[test]
fn a_check_that_failed_at_the_persistent_level_is_given_to_the_lead_though_it_said_done() {
    let mut w = workspace(json!({"action": "done", "say": ""}), 2);
    w.config.agents[0]
        .env
        .insert("MOCK_REPLY".into(), "STATUS: done".into());
    let thread = thread_in(&w);
    success(&w.run(&["threads", "level", &thread, "persistent"]));
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the lead was not woken for the failed check", || {
        turns(&w).last().is_some_and(|t| t.1 == "completed")
    });
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        turns(&w),
        [("person", "failed"), ("persist", "completed")].map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    let wakes = wakes(&w);
    assert_eq!(wakes.len(), 1);
    for part in [
        "`tests` failed",
        "left == right in paging",
        "Implement paging",
    ] {
        assert!(wakes[0].contains(part), "{part}: {}", wakes[0]);
    }
    assert!(asked(&w).is_empty(), "the lead is told, Brain is not asked");
}

/// What the lead was given for each of the person's messages, oldest first.
fn given(w: &Workspace) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|r| r["method"] == "session/prompt")
        .filter_map(|r| r["params"]["prompt"][0]["text"].as_str().map(str::to_owned))
        .filter(|text| !text.contains("You are Orochi Brain"))
        .collect()
}

#[test]
fn a_failed_check_nobody_went_on_with_opens_the_leads_next_turn_and_is_dropped_once_it_passes() {
    let mut w = workspace(json!({"action": "ask", "say": "Choose a provider."}), 2);
    w.config.scheduler.follow_ups = 0;
    let thread = thread_in(&w);
    let ended = |n: usize| {
        until("a turn did not end", || {
            let turns = turns(&w);
            turns.len() == n && turns.iter().all(|t| t.1 != "running" && t.1 != "queued")
        })
    };
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    ended(1);
    success(&w.run(&["threads", "send", &thread, "Go on"]));
    ended(2);
    success(&w.run(&["threads", "send", &thread, "And the footer"]));
    ended(3);
    assert_eq!(
        turns(&w).iter().map(|t| t.1.as_str()).collect::<Vec<_>>(),
        ["failed", "completed", "completed"]
    );
    let given = given(&w);
    assert_eq!(given.len(), 3, "{given:?}");
    assert!(!given[0].contains("You were not shown"), "{}", given[0]);
    for part in [
        "You were not shown",
        "`tests` failed",
        "left == right in paging",
    ] {
        assert!(given[1].contains(part), "{part}: {}", given[1]);
    }
    assert!(!given[2].contains("You were not shown"), "{}", given[2]);
    // Each message was marked as taken, by the lead that took it.
    let marks: Vec<String> = Activity::attach(&w.dir.path().join("data"), 30)
        .unwrap()
        .connection()
        .prepare(
            "SELECT json_extract(data,'$.reactions[0].emoji') || json_extract(data,'$.reactions[0].by')
             FROM items WHERE kind='user_message' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, Option<String>>(0))
        .unwrap()
        .map(|r| r.unwrap().unwrap_or_default())
        .collect();
    assert_eq!(marks, ["👀lead", "👀lead", "👀lead"]);
}
