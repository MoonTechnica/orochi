//! The conversation store and the telemetry changes that let an older Orochi keep sharing the
//! data directory with a newer one.
use orochi::{
    activity::{Activity, ItemKind, Origin, SeatState},
    storage::Store,
    types::*,
};
use rusqlite::params;

fn candidate(agent: &str, model: &str) -> ExecutionCandidate {
    ExecutionCandidate {
        id: format!("{agent}:{model}"),
        agent: agent.into(),
        provider: Provider::ANTHROPIC,
        model: model.into(),
        reasoning_level: Some("high".into()),
        mode: None,
        session_strategy: "fresh".into(),
        context_strategy: "none".into(),
        success_probability: 0.8,
        expected_tokens: 1000.0,
        expected_cost: 1.0,
        confidence: 0.5,
        reasons: vec![],
        prediction: None,
        spoken_for: false,
    }
}

/// Everything a P0 screen needs, built the way a host builds it.
fn thread_with_a_turn(activity: &Activity) -> (String, String, String) {
    activity
        .project("proj", std::path::Path::new("/tmp/repo"))
        .unwrap();
    let thread = activity
        .create_thread(
            "proj",
            std::path::Path::new("/tmp/repo"),
            Some("main"),
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = activity
        .queue_turn(&thread, "Fix the flaky test", &[], "auto", "terminal")
        .unwrap();
    (thread, turn, "proj".into())
}

#[test]
fn a_failed_turn_orochi_is_about_to_take_up_again_reads_as_going_on_and_not_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(Some(&thread), "terminal").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    activity
        .turn_state(&turn, orochi::activity::TurnState::Failed)
        .unwrap();
    let row = || activity.thread(&thread).unwrap().unwrap().thread;
    assert_eq!((row().status, row().carrying), ("failed", false));

    let now = orochi::activity::millis() / 1000;
    let follow = |due: i64| {
        activity
            .connection()
            .execute(
                "INSERT INTO follows (thread_id, due, data) VALUES (?1, ?2, '{}')
                 ON CONFLICT(thread_id) DO UPDATE SET due=excluded.due",
                rusqlite::params![thread, due],
            )
            .unwrap();
    };
    follow(now + 3);
    assert_eq!((row().status, row().carrying), ("queued", true));
    // A wait the agent asked for is not work about to go on.
    follow(now + 3 * 3600);
    assert_eq!((row().status, row().carrying), ("failed", false));
    activity
        .connection()
        .execute("DELETE FROM follows", [])
        .unwrap();
    assert_eq!((row().status, row().carrying), ("failed", false));
}

#[test]
fn a_turn_reads_back_through_the_views_the_app_is_promised() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);

    let host = activity.register_host(Some(&thread), "terminal").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    // A second host cannot take a turn that is already running.
    assert!(!activity.claim_turn(&turn, "other").unwrap());

    let lead = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let side = activity
        .create_seat(&turn, 1, "reviewer", false, true, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&lead, &candidate("claude", "opus"), false, None)
        .unwrap();
    activity.seat_state(&lead, SeatState::Working).unwrap();

    let message = activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::AgentMessage,
            Some("streaming"),
            None,
            "",
            None,
        )
        .unwrap();
    activity.append(message, "The race ").unwrap();
    activity.append(message, "is in the sleep.").unwrap();
    activity.item_status(message, "completed").unwrap();

    let tool = activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::ToolCall,
            Some("in_progress"),
            Some("call-1"),
            "",
            Some(r#"{"title":"Edit","tool_kind":"edit"}"#),
        )
        .unwrap();
    assert_eq!(activity.tool_item(&attempt, "call-1").unwrap(), Some(tool));
    activity
        .patch(
            tool,
            &turn,
            "tests/mailbox.rs",
            Some("a\nb\nc\n"),
            "a\nB\nc\n",
        )
        .unwrap();
    activity
        .update_tool(tool, Some("completed"), Some("done"), None)
        .unwrap();

    let connection = Activity::open_read_only(dir.path()).unwrap();

    let (project, title, seats, running): (String, String, i64, i64) = connection
        .query_row(
            "SELECT project, title, seats, running FROM v_sidebar WHERE id=?1",
            [&thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(project, "repo");
    assert_eq!(
        title, "Fix the flaky test",
        "the first line titles the thread"
    );
    assert_eq!(seats, 2, "both seats are open");
    assert_eq!(running, 1);

    let timeline: Vec<(String, String, Option<i64>)> = connection
        .prepare("SELECT kind, text, lane FROM v_timeline WHERE thread_id=?1 ORDER BY seq")
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        timeline,
        vec![
            ("user_message".into(), "Fix the flaky test".into(), None),
            (
                "agent_message".into(),
                "The race is in the sleep.".into(),
                Some(0)
            ),
            ("tool_call".into(), "done".into(), Some(0)),
        ],
        "the timeline replays what happened, in order, with the seat that did it"
    );

    let (path, added, removed, change): (String, i64, i64, String) = connection
        .query_row(
            "SELECT path, added, removed, change FROM v_turn_files WHERE turn_id=?1",
            [&turn],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (path.as_str(), added, removed, change.as_str()),
        ("tests/mailbox.rs", 1, 1, "modify")
    );

    let roles: Vec<(String, i64, Option<String>)> = connection
        .prepare("SELECT role, read_only, model FROM v_roster WHERE thread_id=?1 ORDER BY ordinal")
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        roles,
        vec![
            ("implementer".into(), 0, Some("opus".into())),
            ("reviewer".into(), 1, None),
        ],
        "a seat appears in the roster before it has chosen an agent"
    );
    let _ = side;
}

#[test]
fn the_change_feed_names_what_moved_for_a_reader_in_another_process() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let reader = Activity::open_read_only(dir.path()).unwrap();
    let version = |c: &rusqlite::Connection| -> i64 {
        c.query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    };
    let before = version(&reader);
    let cursor: i64 = reader
        .query_row("SELECT COALESCE(max(id),0) FROM changes", [], |r| r.get(0))
        .unwrap();

    let (thread, turn, _) = thread_with_a_turn(&activity);

    assert_ne!(
        version(&reader),
        before,
        "another connection's commit moves data_version"
    );
    let moved: Vec<(String, Option<String>)> = reader
        .prepare("SELECT tbl, thread_id FROM changes WHERE id > ?1 ORDER BY id")
        .unwrap()
        .query_map([cursor], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        moved.contains(&("threads".into(), Some(thread.clone())))
            && moved.contains(&("turns".into(), Some(thread.clone())))
            && moved.contains(&("items".into(), Some(thread.clone()))),
        "the feed names the thread every change belongs to: {moved:?}"
    );
    let _ = turn;
}

#[test]
fn a_read_only_connection_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    thread_with_a_turn(&activity);
    let reader = Activity::open_read_only(dir.path()).unwrap();
    assert!(
        reader.execute("DELETE FROM threads", []).is_err(),
        "query_only is what makes a viewer a viewer"
    );
}

#[test]
fn deleting_a_thread_leaves_none_of_its_text_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let secret = "the quick brown fox jumps over the lazy dog";
    {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (thread, ..) = thread_with_a_turn(&activity);
        activity
            .queue_turn(&thread, secret, &[], "auto", "terminal")
            .unwrap();
        let raw = std::fs::read(dir.path().join("activity.sqlite3")).unwrap();
        let wal = std::fs::read(dir.path().join("activity.sqlite3-wal")).unwrap_or_default();
        assert!(
            raw.windows(secret.len()).any(|w| w == secret.as_bytes())
                || wal.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "the text is there while the thread is"
        );
        assert!(activity.delete_thread(&thread).unwrap());
        activity
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    for file in ["activity.sqlite3", "activity.sqlite3-wal"] {
        let raw = std::fs::read(dir.path().join(file)).unwrap_or_default();
        assert!(
            !raw.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "secure_delete overwrites a deleted thread's text in {file}"
        );
    }
}

#[test]
fn retention_removes_unpinned_threads_only() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (old, ..) = thread_with_a_turn(&activity);
    let kept = activity
        .create_thread(
            "proj",
            std::path::Path::new("/tmp/repo"),
            None,
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let stale = orochi::activity::millis() - 40 * 86_400_000;
    activity
        .connection()
        .execute("UPDATE threads SET updated_at=?1", [stale])
        .unwrap();
    activity
        .connection()
        .execute("UPDATE threads SET pinned=1 WHERE id=?1", [&kept])
        .unwrap();
    activity.prune().unwrap();
    let left: Vec<String> = activity
        .connection()
        .prepare("SELECT id FROM threads")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(left, vec![kept], "a pinned thread outlives the window");
    let _ = old;
}

/// A message whose host cannot start says so where it was sent, not only to whoever tried.
#[cfg(unix)]
#[test]
fn a_host_that_cannot_start_says_why_under_the_waiting_message_until_one_does() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let binary = dir.path().join("old-orochi");
    std::fs::write(
        &binary,
        "#!/bin/sh\necho 'orochi: invalid config: unknown field `detect`' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let notes = || -> Vec<(String, String)> {
        activity
            .connection()
            .prepare("SELECT status, text FROM items WHERE turn_id=?1 AND kind='note'")
            .unwrap()
            .query_map([&turn], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    // `spawn` looks once, a moment after starting it; on a busy machine the script may not
    // have ended by then, which reads as a host that took.
    let mut refused = 0;
    for _ in 0..20 {
        if let Err(error) = orochi::chat::host::spawn(&binary, &[], dir.path(), &thread) {
            assert!(error.to_string().contains("unknown field `detect`"));
            refused += 1;
            if refused == 2 {
                break;
            }
        }
    }
    assert_eq!(refused, 2);
    let said = notes();
    assert_eq!(said.len(), 1, "said once however often it is tried");
    assert_eq!(said[0].0, "failed");
    assert!(
        said[0].1.contains("unknown field `detect`"),
        "{}",
        said[0].1
    );
    // The host that does start takes the note away with it.
    activity.register_host(Some(&thread), "headless").unwrap();
    assert!(notes().is_empty());
}

#[test]
fn a_thread_is_interrupted_when_the_host_running_it_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (_, turn, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(None, "headless").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    // A pid that cannot be running: the reaper judges by (pid, start), as the mailbox does.
    activity
        .connection()
        .execute(
            "UPDATE hosts SET pid=?2, start=1 WHERE id=?1",
            params![&host, i64::from(i32::MAX)],
        )
        .unwrap();
    activity.reap_hosts().unwrap();
    let state: String = activity
        .connection()
        .query_row("SELECT state FROM turns WHERE id=?1", [&turn], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "interrupted");
    let hosts: i64 = activity
        .connection()
        .query_row("SELECT count(*) FROM hosts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hosts, 0, "a dead host releases the thread it owned");
}

#[test]
fn a_seat_left_open_by_a_process_that_is_gone_is_not_working_under_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, old_turn, _) = thread_with_a_turn(&activity);
    let old_host = activity.register_host(Some(&thread), "headless").unwrap();
    assert!(activity.claim_turn(&old_turn, &old_host).unwrap());
    let stale = activity
        .create_seat(&old_turn, 0, "design", true, false, None, None)
        .unwrap();
    let finished = activity
        .create_seat(&old_turn, 1, "reviewer", false, true, None, None)
        .unwrap();
    activity
        .connection()
        .execute("UPDATE seats SET state='done' WHERE id=?1", [&finished])
        .unwrap();
    // The process died without closing anything, as a killed console does.
    activity
        .connection()
        .execute(
            "UPDATE hosts SET pid=?2, start=1 WHERE id=?1",
            params![&old_host, i64::from(i32::MAX)],
        )
        .unwrap();
    let host = activity.register_host(Some(&thread), "headless").unwrap();
    let turn = activity
        .queue_turn(&thread, "Again", &[], "auto", "terminal")
        .unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    let working = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    activity.reap_hosts().unwrap();
    let seat = |id: &str| -> (String, Option<i64>) {
        activity
            .connection()
            .query_row("SELECT state, ended_at FROM seats WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
    };
    assert_eq!(seat(&stale).0, "cancelled");
    assert!(seat(&stale).1.is_some(), "ended, so no view counts it live");
    assert_eq!(
        seat(&finished).0,
        "done",
        "a seat that finished keeps how it finished"
    );
    assert_eq!(
        seat(&working),
        ("choosing".into(), None),
        "the live process's seat is left alone"
    );

    activity.unregister_host(&host).unwrap();
    assert!(
        seat(&working).1.is_some(),
        "a host that leaves closes what it left open"
    );
}

#[test]
fn unregistering_a_host_interrupts_its_unfinished_turn() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (_, turn, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(None, "headless").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    activity.unregister_host(&host).unwrap();
    let (state, ended): (String, Option<i64>) = activity
        .connection()
        .query_row(
            "SELECT state, ended_at FROM turns WHERE id=?1",
            [&turn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, "interrupted");
    assert!(ended.is_some());
}

#[test]
fn reaping_repairs_turns_left_running_after_their_host_was_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, orphan, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(None, "headless").unwrap();
    assert!(activity.claim_turn(&orphan, &host).unwrap());
    let live_host = activity.register_host(None, "headless").unwrap();
    // Reproduce the state left by older versions, bypassing the repaired unregister.
    activity
        .connection()
        .execute("DELETE FROM hosts WHERE id=?1", [&host])
        .unwrap();
    let live = activity
        .queue_turn(&thread, "Next", &[], "auto", "terminal")
        .unwrap();
    assert!(activity.claim_turn(&live, &live_host).unwrap());
    activity.reap_hosts().unwrap();
    let state = |id: &str| {
        activity
            .connection()
            .query_row("SELECT state FROM turns WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    assert_eq!(state(&orphan), "interrupted");
    assert_eq!(state(&live), "running", "a live host keeps its turn");
}

/// R8: a thread read back out of the store renders the same timeline the live one did. This
/// is the test that keeps "the app is a view over SQLite" true — if an event cannot be
/// recovered from rows, the app needs a second, live-only data path and the premise is false.
#[test]
fn a_recorded_turn_reads_back_as_the_events_that_made_it() {
    use orochi::acp::{ExecutionEvent, FileDiff, Progress, ToolUpdate};
    use orochi::activity::recorder::{Recorder, Seat};

    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let seat = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate("claude", "opus"), false, None)
        .unwrap();

    let events = vec![
        ExecutionEvent::Progress(Progress::Route {
            agent: "claude".into(),
            provider: Provider::ANTHROPIC,
            model: "opus".into(),
            reasoning: Some("high".into()),
            resumed: false,
        }),
        ExecutionEvent::Progress(Progress::Thinking("Looking at the ".into())),
        ExecutionEvent::Progress(Progress::Thinking("placement test.".into())),
        ExecutionEvent::Progress(Progress::Tool(Box::new(ToolUpdate {
            id: "call-1".into(),
            title: Some("Edit".into()),
            status: Some("in_progress".into()),
            kind: Some("edit".into()),
            locations: vec![("tests/mailbox.rs".into(), Some(12))],
            raw_input: Some(serde_json::json!({"file_path": "tests/mailbox.rs"})),
            ..Default::default()
        }))),
        ExecutionEvent::Progress(Progress::Tool(Box::new(ToolUpdate {
            id: "call-1".into(),
            status: Some("completed".into()),
            diffs: vec![FileDiff {
                path: "tests/mailbox.rs".into(),
                old: Some("a\nsleep(1)\nc\n".into()),
                new: "a\nOrder::place()\nc\n".into(),
            }],
            ..Default::default()
        }))),
        ExecutionEvent::Text("The race ".into(), None),
        ExecutionEvent::Text("is in the sleep.".into(), None),
        ExecutionEvent::Progress(Progress::Context {
            used: 40_000,
            size: Some(200_000),
        }),
        // A kind this version does not know must survive, not be dropped.
        ExecutionEvent::Progress(Progress::Other(
            serde_json::json!({"sessionUpdate": "something_new", "payload": 1}),
        )),
        ExecutionEvent::Finished,
    ];

    {
        let mut recorder = Recorder::new(
            orochi::activity::share(Activity::open(dir.path(), 30).unwrap()),
            Seat {
                thread: thread.clone(),
                turn: turn.clone(),
                seat: seat.clone(),
                attempt: Some(attempt.clone()),
            },
            true,
        );
        for event in &events {
            recorder.record(event);
            // The flush window is 80 ms; a turn that streams faster than that must still end
            // up with every chunk, which is what closing the stream guarantees.
        }
    }

    let connection = Activity::open_read_only(dir.path()).unwrap();
    let rows: Vec<(String, String, Option<String>, Option<String>)> = connection
        .prepare(
            "SELECT kind, text, status, data FROM v_timeline
             WHERE thread_id=?1 AND kind<>'user_message' ORDER BY seq",
        )
        .unwrap()
        .query_map([&thread], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();

    let kinds: Vec<&str> = rows.iter().map(|(k, ..)| k.as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "route",
            "thought",
            "tool_call",
            "agent_message",
            "context",
            "acp"
        ],
        "one row per thing that happened, in the order it happened"
    );

    assert_eq!(rows[1].1, "Looking at the placement test.", "chunks join");
    assert_eq!(rows[3].1, "The race is in the sleep.");
    assert_eq!(
        rows[3].2.as_deref(),
        Some("completed"),
        "a stream is closed when the turn ends"
    );

    let tool: serde_json::Value = serde_json::from_str(rows[2].3.as_deref().unwrap()).unwrap();
    assert_eq!(
        rows[2].2.as_deref(),
        Some("completed"),
        "an update merges into its call"
    );
    assert_eq!(tool["tool_kind"], "edit", "ACP's own kind is kept");
    assert_eq!(tool["locations"][0]["path"], "tests/mailbox.rs");
    assert_eq!(tool["locations"][0]["line"], 12);
    assert_eq!(tool["raw_input"]["file_path"], "tests/mailbox.rs");

    let unknown: serde_json::Value = serde_json::from_str(rows[5].3.as_deref().unwrap()).unwrap();
    assert_eq!(
        unknown["sessionUpdate"], "something_new",
        "an unknown update kind is kept verbatim rather than dropped"
    );

    let (patch, added, removed): (String, i64, i64) = connection
        .query_row(
            "SELECT patch, added, removed FROM patches WHERE turn_id=?1",
            [&turn],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(
        patch.contains("-sleep(1)") && patch.contains("+Order::place()"),
        "the diff is stored, not the two file texts: {patch}"
    );
    assert_eq!((added, removed), (1, 1));

    let state: String = connection
        .query_row("SELECT state FROM seats WHERE id=?1", [&seat], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "done", "Finished closes the seat");
}

/// R5: the desktop app bundles an `orochi`, and the user may have an older one on `PATH`.
/// Neither may lock the other out of the data directory.
#[test]
fn an_older_binarys_writes_still_work_after_the_telemetry_migration() {
    let dir = tempfile::tempdir().unwrap();
    // What an older Orochi wrote: the v2 schema, and an INSERT with no column list.
    {
        let connection = rusqlite::Connection::open(dir.path().join("telemetry.sqlite3")).unwrap();
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE runs (
                    id TEXT PRIMARY KEY, task_id TEXT NOT NULL, repository_id TEXT NOT NULL,
                    task_type TEXT NOT NULL, agent TEXT NOT NULL, model TEXT NOT NULL,
                    started_at INTEGER NOT NULL, record TEXT NOT NULL);
                 CREATE TABLE runtime (agent TEXT NOT NULL, model TEXT NOT NULL, record TEXT NOT NULL, PRIMARY KEY(agent, model));
                 CREATE TABLE sessions (session_id TEXT NOT NULL, agent TEXT NOT NULL, repository_id TEXT NOT NULL,
                    updated_at INTEGER NOT NULL, record TEXT NOT NULL, PRIMARY KEY(agent, session_id));
                 CREATE TABLE quota_snapshots (agent TEXT PRIMARY KEY, record TEXT NOT NULL);
                 CREATE TABLE classifications (task_hash TEXT PRIMARY KEY, record TEXT NOT NULL, created_at INTEGER NOT NULL);
                 PRAGMA user_version=2;",
            )
            .unwrap();
    }
    let record = |id: &str| {
        serde_json::json!({
            "id": id, "task_id": "t", "repository_id": "r", "task_type": "implementation",
            "language": "rust", "framework": null, "scope": 1, "context_size": 1,
            "candidate": {"id": "c", "agent": "claude", "provider": "anthropic", "model": "opus",
                "reasoning_level": "high", "mode": null, "session_strategy": "fresh",
                "context_strategy": "none", "success_probability": 0.8, "expected_tokens": 1.0,
                "expected_cost": 1.0, "confidence": 0.5, "reasons": []},
            "usage": {"total_tokens": 10}, "duration_ms": 1, "attempt": 1, "outcome": "success",
            "checks": [], "error_kind": null, "started_at": 100, "purpose": "execution",
            "complexity": "normal"
        })
        .to_string()
    };

    let store = Store::open(dir.path()).unwrap();
    let version: i64 = rusqlite::Connection::open(dir.path().join("telemetry.sqlite3"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2, "an additive change must not move user_version");

    // The older binary, still on PATH, writing the way it always has.
    {
        let old = rusqlite::Connection::open(dir.path().join("telemetry.sqlite3")).unwrap();
        old.execute(
            "INSERT INTO runs VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                "old",
                "t",
                "r",
                "implementation",
                "claude",
                "opus",
                100,
                record("old")
            ],
        )
        .expect("a column-less INSERT still matches the table after the generated columns");
    }

    let task = TaskDescriptor {
        handover: None,
        task_type: "implementation".into(),
        language: "rust".into(),
        framework: None,
        repo_size: 1,
        candidate_files: vec![],
        estimated_scope: 1,
        estimated_context: 1,
        complexity: Complexity::Normal,
        requires_architecture_change: false,
        requires_browser: false,
        requires_web: false,
        requires_image: false,
        requires_simulator: false,
        collaborative: false,
        seats: None,
        tests_available: false,
        ambiguity: 0.0,
        long_horizon: false,
        preferred: None,
        suited: None,
        avoided: None,
        pace: None,
        effort: None,
        level: None,
        whole: false,
    };
    let runs = store
        .learning_runs(&candidate("claude", "opus"), &task)
        .unwrap();
    assert_eq!(
        runs.len(),
        1,
        "the generated columns read the JSON an older binary wrote"
    );
    assert_eq!(runs[0].id, "old");
}

/// A real agent names the file it changed with an absolute path (confirmed against Claude on
/// 2026-09-20). A review pane wants the path the repository uses, so it is made relative to
/// the thread's own directory — and left alone when it is somewhere else entirely.
#[test]
fn a_patch_is_filed_under_the_path_the_repository_uses() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    activity.project("proj", &repo).unwrap();
    let thread = activity
        .create_thread(
            "proj",
            &repo,
            None,
            "repo-hash",
            Origin::Run,
            &Overrides::default(),
            "allow",
        )
        .unwrap();
    let turn = activity
        .queue_turn(&thread, "write it", &[], "solo", "stdin")
        .unwrap();
    let seat = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate("claude", "haiku"), false, None)
        .unwrap();
    let item = activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::ToolCall,
            Some("completed"),
            Some("call-1"),
            "",
            None,
        )
        .unwrap();

    let inside = repo.join("src/hello.txt");
    activity
        .patch(item, &turn, &inside.display().to_string(), None, "orochi\n")
        .unwrap();
    let outside = dir.path().join("elsewhere.txt");
    activity
        .patch(item, &turn, &outside.display().to_string(), None, "x\n")
        .unwrap();

    let paths: Vec<String> = activity
        .connection()
        .prepare("SELECT path FROM patches ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        paths[0], "src/hello.txt",
        "a file in the thread's own directory is named the way the repository names it"
    );
    assert_eq!(
        paths[1],
        outside.display().to_string(),
        "and one outside it keeps the only name it has"
    );
}

/// §2 and §9 asked for these to be measured rather than estimated. They are bounds, not
/// benchmarks: they fail if the store becomes slow enough to be felt, and the numbers they
/// print are what `docs/desktop-app-design.md` records.
#[test]
fn recording_a_busy_turn_stays_faster_than_a_reader_can_notice() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    // Six seats, as a discussion has, each streaming at once.
    let mut items = Vec::new();
    for ordinal in 0..6 {
        let seat = activity
            .create_seat(&turn, ordinal, "seat", ordinal == 0, false, None, None)
            .unwrap();
        let attempt = activity
            .create_attempt(&seat, &candidate("claude", "opus"), false, None)
            .unwrap();
        items.push(
            activity
                .item(
                    &thread,
                    &turn,
                    Some(&attempt),
                    ItemKind::AgentMessage,
                    Some("streaming"),
                    None,
                    "",
                    None,
                )
                .unwrap(),
        );
    }

    // What one second of six agents streaming costs: each flushes at most every 80 ms.
    let flushes = 6 * (1000 / 80);
    let chunk = "the quick brown fox jumps over the lazy dog. ".repeat(4);
    let start = std::time::Instant::now();
    for n in 0..flushes {
        activity.append(items[n % items.len()], &chunk).unwrap();
    }
    let per_flush = start.elapsed() / flushes as u32;
    assert!(
        per_flush < std::time::Duration::from_millis(8),
        "a flush took {per_flush:?}; at this rate six streaming seats would be felt"
    );

    // What a reader pays for a quiet tick: the header read plus an empty feed query.
    let reader = Activity::open_read_only(dir.path()).unwrap();
    let cursor: i64 = reader
        .query_row("SELECT COALESCE(max(id),0) FROM changes", [], |r| r.get(0))
        .unwrap();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        let _: i64 = reader
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap();
        let mut statement = reader
            .prepare_cached("SELECT id, thread_id FROM changes WHERE id > ?1 ORDER BY id")
            .unwrap();
        let moved: Vec<i64> = statement
            .query_map([cursor + 1_000_000], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(moved.is_empty());
    }
    let per_poll = start.elapsed() / 100;
    assert!(
        per_poll < std::time::Duration::from_micros(500),
        "a quiet poll took {per_poll:?}; at 10 Hz that is not free"
    );

    println!("measured: flush {per_flush:?}, quiet poll {per_poll:?}");
}

/// §9 asked how fast the store grows. A turn's worth of streamed text is the bulk of it.
#[test]
fn a_recorded_turn_costs_about_what_its_text_costs() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let seat = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate("claude", "opus"), false, None)
        .unwrap();

    // A heavy turn: 40 tool calls with their output, and 20 KiB of reply.
    for n in 0..40 {
        let item = activity
            .item(
                &thread,
                &turn,
                Some(&attempt),
                ItemKind::ToolCall,
                Some("completed"),
                Some(&format!("call-{n}")),
                &"output line\n".repeat(40),
                Some(r#"{"title":"Read","tool_kind":"read"}"#),
            )
            .unwrap();
        activity
            .patch(
                item,
                &turn,
                &format!("src/file{n}.rs"),
                Some(&"a\n".repeat(200)),
                &format!("{}changed\n", "a\n".repeat(200)),
            )
            .unwrap();
    }
    let reply = activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::AgentMessage,
            Some("completed"),
            None,
            &"x".repeat(20 * 1024),
            None,
        )
        .unwrap();
    let _ = reply;
    activity
        .connection()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();

    let bytes = std::fs::metadata(dir.path().join("activity.sqlite3"))
        .unwrap()
        .len();
    println!("measured: a heavy turn costs {} KiB", bytes / 1024);
    assert!(
        bytes < 1024 * 1024,
        "a heavy turn took {bytes} bytes; a day of work would not fit in the budget §9 assumes"
    );
}

/// The first message names the conversation, and nothing else does: no agent is asked for a
/// title (R6), and later messages do not rename a thread after what it drifted into.
#[test]
fn the_first_message_names_the_conversation_and_later_ones_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    activity
        .project("proj", std::path::Path::new("/tmp/repo"))
        .unwrap();
    let new_thread = || {
        activity
            .create_thread(
                "proj",
                std::path::Path::new("/tmp/repo"),
                None,
                "repo",
                Origin::Desktop,
                &Overrides::default(),
                "ask",
            )
            .unwrap()
    };
    let title = |thread: &str| -> String {
        activity
            .connection()
            .query_row("SELECT title FROM threads WHERE id=?1", [thread], |r| {
                r.get(0)
            })
            .unwrap()
    };

    let thread = new_thread();
    assert_eq!(
        title(&thread),
        "",
        "a thread nobody has written in has no name"
    );
    activity
        .queue_turn(
            &thread,
            "Fix the flaky mailbox test",
            &[],
            "auto",
            "desktop",
        )
        .unwrap();
    assert_eq!(title(&thread), "Fix the flaky mailbox test");
    activity
        .queue_turn(&thread, "and add a regression test", &[], "auto", "desktop")
        .unwrap();
    assert_eq!(
        title(&thread),
        "Fix the flaky mailbox test",
        "a conversation keeps the name it was opened with"
    );

    // What a pasted message looks like: a heading, wrapped lines, trailing blank lines.
    let pasted = new_thread();
    activity
        .queue_turn(
            &pasted,
            "## Fix   the\n  flaky mailbox test, which fails about one run in five on CI and\nnobody has looked at it\n\n",
            &[],
            "auto",
            "desktop",
        )
        .unwrap();
    let derived = title(&pasted);
    assert!(
        !derived.starts_with('#') && !derived.contains('\n') && !derived.contains("   "),
        "the name is a line of prose, not the markup it was pasted from: {derived:?}"
    );
    assert!(
        derived.starts_with("Fix the flaky mailbox test") && derived.ends_with('…'),
        "long messages are cut where a reader can still tell them apart: {derived:?}"
    );
    assert!(derived.chars().count() <= 61, "and cut short: {derived:?}");

    // A thread the user named themselves is never renamed.
    let named = new_thread();
    activity.title(&named, "Release checklist", true).unwrap();
    activity
        .queue_turn(&named, "start with the changelog", &[], "auto", "desktop")
        .unwrap();
    assert_eq!(title(&named), "Release checklist");
}

/// The window, the host and every run open this store, and each open recreates the views. A
/// view is dropped before it is created, so two opens at once must not meet between the two.
#[test]
fn several_openers_at_once_leave_the_views_intact() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let gate = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                gate.wait();
                Activity::open(&data, 30).expect("a concurrent open is not a broken store");
            });
        }
    });
    let activity = Activity::open(&data, 30).unwrap();
    let views: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='view'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(views >= 9, "{views} views");
}

/// `orochi threads` prints a short id so a person can read it; every command that takes one
/// must therefore accept it. It did not — `host --thread 275ae39b` answered "no thread
/// 275ae39b" about a thread the listing had just shown (2026-09-21).
#[test]
fn a_thread_answers_to_the_short_id_its_listing_shows() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(&dir.path().join("data"), 30).unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let project = activity.project_for(&repo, "salt").unwrap();
    let start = || {
        activity
            .create_thread(
                &project,
                &repo,
                Some("main"),
                "repo-hash",
                Origin::Console,
                &Overrides::default(),
                "ask",
            )
            .unwrap()
    };
    let (one, two) = (start(), start());

    assert_eq!(
        activity.resolve_thread(&one).unwrap().as_deref(),
        Some(&one[..])
    );
    assert_eq!(
        activity.resolve_thread(&one[..8]).unwrap().as_deref(),
        Some(&one[..]),
        "the eight characters the listing prints"
    );
    assert_eq!(
        activity.resolve_thread("nothing-like-it").unwrap(),
        None,
        "and a prefix that names nothing still names nothing"
    );

    // A prefix that fits two threads is not a thread: answering with either would be a guess.
    let shared: String = one
        .chars()
        .zip(two.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a)
        .collect();
    if !shared.is_empty() {
        assert_eq!(activity.resolve_thread(&shared).unwrap(), None, "{shared}");
    }
}

/// A store written before background seats existed gains their columns and table on open —
/// once, even with several processes opening it at the same moment — and keeps every row it
/// had. `USER_VERSION` does not move, so the older binary sharing the directory keeps working.
#[test]
fn a_store_from_before_background_seats_gains_their_columns_once_and_keeps_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let seat = {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (_, turn, _) = thread_with_a_turn(&activity);
        let seat = activity
            .create_seat(&turn, 0, "implementer", true, false, None, None)
            .unwrap();
        // Back to the shape an older Orochi wrote: its views, then its columns and tables.
        let connection = activity.connection();
        let views: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type='view'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for view in views {
            connection
                .execute_batch(&format!("DROP VIEW {view};"))
                .unwrap();
        }
        connection
            .execute_batch(
                "DROP TABLE agent_requests; DROP TRIGGER search_user; DROP TRIGGER search_reply;
                 DROP TRIGGER search_gone; DROP TABLE search;
                 ALTER TABLE seats DROP COLUMN title; ALTER TABLE seats DROP COLUMN background;
                 ALTER TABLE seats DROP COLUMN origin; ALTER TABLE seats DROP COLUMN result;
                 DROP TRIGGER work_notice_prompt; DROP TRIGGER work_notice_turn_ended;
                 DROP TABLE work_pushes; DROP TABLE work_notices;
                 ALTER TABLE turns DROP COLUMN origin;",
            )
            .unwrap();
        seat
    };
    let opened: Vec<bool> = (0..4)
        .map(|_| {
            let path = dir.path().to_owned();
            std::thread::spawn(move || Activity::open(&path, 30).is_ok())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(opened, vec![true; 4]);
    let activity = Activity::open(dir.path(), 30).unwrap();
    let version: i64 = activity
        .connection()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2, "an additive change does not move the version");
    activity
        .seat_details(&seat, Some("Map the request flow"), true, "lead")
        .unwrap();
    let (title, background): (String, i64) = activity
        .connection()
        .query_row(
            "SELECT title, background FROM v_roster WHERE seat_id=?1",
            [&seat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((title.as_str(), background), ("Map the request flow", 1));
    let requests: i64 = activity
        .connection()
        .query_row("SELECT count(*) FROM agent_requests", [], |r| r.get(0))
        .unwrap();
    assert_eq!(requests, 0);
    // What was said before the search existed is found once it does.
    let found = activity.search("flaky", 10).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
}

/// A thread is found by its name and by what was said in it — the user's words, and an agent's
/// reply once it has finished rather than while it streams — and a deleted thread is gone
/// from the results with the rest of it.
#[test]
fn threads_are_found_by_name_and_by_what_was_said_until_they_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let lead = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&lead, &candidate("claude", "opus"), false, None)
        .unwrap();
    let reply = activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::AgentMessage,
            Some("streaming"),
            None,
            "",
            None,
        )
        .unwrap();
    activity.append(reply, "The placement race is in ").unwrap();
    assert!(
        activity.search("placement", 10).unwrap().is_empty(),
        "a reply is not searchable while it streams"
    );
    activity.append(reply, "Order::place.").unwrap();
    activity.item_status(reply, "completed").unwrap();

    let by_title = activity.search("flaky test", 10).unwrap();
    assert_eq!(by_title.len(), 1);
    assert_eq!(by_title[0].thread_id, thread);
    assert_eq!(by_title[0].snippet, None, "found by its name");
    let by_content = activity.search("placem", 10).unwrap();
    assert_eq!(by_content.len(), 1, "a word is matched as a prefix");
    assert!(
        by_content[0]
            .snippet
            .as_deref()
            .unwrap()
            .contains("[placement]")
    );
    assert!(
        activity.search("\"unbalanced", 10).is_ok(),
        "any text is a query"
    );
    assert!(activity.search("nothing-like-this", 10).unwrap().is_empty());

    activity.delete_thread(&thread).unwrap();
    assert!(activity.search("placement", 10).unwrap().is_empty());
    let left: i64 = activity
        .connection()
        .query_row("SELECT count(*) FROM search", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "nothing of it stays in the index");
}

/// A thread whose lead has answered while its helpers still work is neither idle nor working:
/// it reads as working in the background, lists each helper with its title, and says what the
/// lead is doing while a turn runs.
#[test]
fn a_thread_whose_helpers_outlive_its_turn_reads_as_working_in_the_background() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(Some(&thread), "terminal").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    let lead = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&lead, &candidate("claude", "opus"), false, None)
        .unwrap();
    activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::ToolCall,
            Some("in_progress"),
            Some("call-1"),
            "$ curl -sL https://example.com/llms.txt",
            None,
        )
        .unwrap();
    let helper = activity
        .create_seat(&turn, 1, "spec", false, true, None, None)
        .unwrap();
    activity
        .seat_details(
            &helper,
            Some("Research Agents API model support"),
            true,
            "lead",
        )
        .unwrap();
    let helper_attempt = activity
        .create_attempt(&helper, &candidate("codex", "gpt"), false, None)
        .unwrap();
    activity.seat_state(&helper, SeatState::Working).unwrap();
    // The helper's own CLI runs an agent inside a Task, which makes a call of its own: the
    // Task is a sub-agent row under the helper's for as long as it runs, counting its calls.
    let task = activity
        .item(
            &thread,
            &turn,
            Some(&helper_attempt),
            ItemKind::ToolCall,
            Some("in_progress"),
            Some("task-1"),
            "",
            Some(r#"{"title":"Task: Audit the parser","tool_kind":"other","tool_name":"Task"}"#),
        )
        .unwrap();
    activity
        .item(
            &thread,
            &turn,
            Some(&helper_attempt),
            ItemKind::ToolCall,
            Some("in_progress"),
            Some("inner-1"),
            "",
            Some(r#"{"title":"Read src/parser.rs","detail":"src/parser.rs","tool_kind":"read","tool_name":"Read","parent":"task-1"}"#),
        )
        .unwrap();
    let tasks = activity.live_tasks().unwrap();
    assert_eq!(tasks.len(), 1, "the Task, never the call made inside it");
    assert_eq!(tasks[0].seat_id, helper);
    assert_eq!(tasks[0].role, "spec");
    assert_eq!(tasks[0].title.as_deref(), Some("Task: Audit the parser"));
    assert_eq!(tasks[0].calls, 1);
    assert_eq!(tasks[0].doing.as_deref(), Some("src/parser.rs"));
    activity
        .update_tool(task, Some("completed"), None, None)
        .unwrap();
    assert!(
        activity.live_tasks().unwrap().is_empty(),
        "a finished Task is no longer a row"
    );

    let row = |activity: &Activity| {
        activity
            .sidebar(10, false)
            .unwrap()
            .into_iter()
            .flat_map(|p| p.threads)
            .find(|t| t.id == thread)
            .unwrap()
    };
    let working = row(&activity);
    assert_eq!(working.status, "working");
    assert_eq!(
        working.doing.as_deref(),
        Some("$ curl -sL https://example.com/llms.txt")
    );
    assert!(working.running_since.is_some());

    activity.seat_state(&lead, SeatState::Done).unwrap();
    activity
        .turn_state(&turn, orochi::activity::TurnState::Completed)
        .unwrap();
    let waiting = row(&activity);
    assert_eq!(waiting.status, "background");
    assert_eq!(waiting.background, 1);
    assert_eq!(
        waiting.doing, None,
        "nothing runs, so the lead is doing nothing"
    );
    // The conversation is its members: the lead that answered, and the helper still at it.
    let members: Vec<(String, String, i64, bool)> = waiting
        .agents
        .iter()
        .map(|m| (m.role.clone(), m.agent.clone(), m.live, m.lead))
        .collect();
    assert_eq!(
        members,
        vec![
            ("implementer".to_owned(), "claude".to_owned(), 0, true),
            ("spec".to_owned(), "codex".to_owned(), 1, false),
        ]
    );
    // What the Office needs to draw one lead: when each led, whether it leads now, and whether it
    // also sat beside a lead.
    let shape: Vec<(bool, i64, bool)> = waiting
        .agents
        .iter()
        .map(|m| (m.led_at.is_some(), m.led_live, m.beside))
        .collect();
    assert_eq!(shape, vec![(true, 0, false), (false, 0, true)]);

    let live = activity.live_seats().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(
        live[0].title.as_deref(),
        Some("Research Agents API model support")
    );
    assert!(live[0].background && live[0].read_only);
    assert_eq!(live[0].agent.as_deref(), Some("codex"));

    activity
        .seat_result(&helper, "Found three endpoints.")
        .unwrap();
    activity.seat_state(&helper, SeatState::Done).unwrap();
    let seats = activity.thread(&thread).unwrap().unwrap().seats;
    let reported = seats.iter().find(|s| s.seat_id == helper).unwrap();
    assert!(reported.reported && reported.background);
    assert_ne!(row(&activity).status, "background");
    assert!(activity.live_seats().unwrap().is_empty());
}

/// An agent names its session after the prompt it was sent, and Orochi opens that prompt with
/// its own instructions: that title names the preamble, so it never replaces the one taken from
/// the person's message — and a thread already named that way is named again on open.
#[test]
fn an_agent_title_that_is_orochis_own_preamble_never_names_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let thread = {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (thread, _, _) = thread_with_a_turn(&activity);
        activity
            .title(
                &thread,
                "Coordination: you are peer \"orochi-6de1\". Other agents…",
                false,
            )
            .unwrap();
        let title: String = activity
            .connection()
            .query_row("SELECT title FROM threads WHERE id=?1", [&thread], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(title, "Fix the flaky test");
        activity
            .title(&thread, "Flaky mailbox test", false)
            .unwrap();
        // As an older Orochi left it.
        activity
            .connection()
            .execute(
                "UPDATE threads SET title='Coordination: you are peer \"x\"' WHERE id=?1",
                [&thread],
            )
            .unwrap();
        thread
    };
    let activity = Activity::open(dir.path(), 30).unwrap();
    let title: String = activity
        .connection()
        .query_row("SELECT title FROM threads WHERE id=?1", [&thread], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        title, "Fix the flaky test",
        "named again from the message that opened it"
    );
}

/// The memory note and a lead's brief open a prompt too, and an agent that names its session
/// after the prompt gives back their first words: those never name the thread, and a thread
/// that already carries one is named again from the message that opened it.
#[test]
fn the_memory_note_and_a_leads_brief_never_name_a_thread_either() {
    let dir = tempfile::tempdir().unwrap();
    let thread = {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (thread, _, _) = thread_with_a_turn(&activity);
        for echoed in [
            "What Orochi remembers from earlier sessions with this user. These are standing preferences",
            "You lead this work and the user has given it to you whole: how it divides is your decision",
            "Your reports have finished. Their results:",
            "Skills: instructions for particular kinds of work, which Orochi gives every agent.",
        ] {
            activity.title(&thread, echoed, false).unwrap();
            let title: String = activity
                .connection()
                .query_row("SELECT title FROM threads WHERE id=?1", [&thread], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(title, "Fix the flaky test", "{echoed}");
        }
        // As a build that did not know the new wording left it.
        activity
            .connection()
            .execute(
                "UPDATE threads SET title='What Orochi remembers from earlier sessions with this user.…' WHERE id=?1",
                [&thread],
            )
            .unwrap();
        thread
    };
    let activity = Activity::open(dir.path(), 30).unwrap();
    let title: String = activity
        .connection()
        .query_row("SELECT title FROM threads WHERE id=?1", [&thread], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        title, "Fix the flaky test",
        "named again from the opening message"
    );
}

/// A project's primary checkout is drawn by its current branch whether or not any conversation
/// works there: none may be left to say it, or every one may be in a worktree of its own.
#[test]
fn a_project_reports_the_current_branch_of_its_own_checkout_with_or_without_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "trunk"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@localhost"]);
    std::fs::write(root.join("file"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial"]);
    let activity = Activity::open(dir.path(), 30).unwrap();
    activity.project_for(&root, "salt").unwrap();
    let projects = activity.sidebar(20, false).unwrap();
    assert_eq!(projects.len(), 1);
    assert!(projects[0].threads.is_empty());
    assert_eq!(projects[0].branch.as_deref(), Some("trunk"));

    // A conversation in a worktree of its own says that worktree's branch, never the primary
    // checkout's, so the project still reads its own checkout's current branch.
    let project = activity.project_for(&root, "salt").unwrap();
    let elsewhere = root.join(".orochi/worktrees/t-1");
    activity
        .create_thread(
            &project,
            &elsewhere,
            Some("orochi/t-1"),
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    git(&["checkout", "-b", "feature"]);
    let projects = activity.sidebar(20, false).unwrap();
    assert_eq!(projects[0].threads.len(), 1);
    assert_eq!(projects[0].branch.as_deref(), Some("feature"));
}

/// A folder that does not answer must not hold the store: on a Mac whose external disk waited
/// for a permission nobody was there to give, every `git` took twenty seconds, the listing held
/// the store for minutes and a phone saw the desktop offline. Here `git` hangs on a
/// configuration file that is a pipe nobody writes to.
#[cfg(unix)]
#[test]
fn a_project_whose_folder_does_not_answer_is_listed_with_what_was_known_and_holds_nothing_up() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "trunk"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@localhost"]);
    std::fs::write(root.join("file"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial"]);
    let activity = Activity::open(dir.path(), 30).unwrap();
    activity.project_for(&root, "salt").unwrap();
    assert_eq!(
        activity.sidebar(20, false).unwrap()[0].branch.as_deref(),
        Some("trunk")
    );

    let pipe = root.join("never-written");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    git(&["config", "include.path", pipe.to_str().unwrap()]);

    let began = std::time::Instant::now();
    let projects = activity.sidebar(20, false).unwrap();
    let first = began.elapsed();
    assert!(
        first < std::time::Duration::from_secs(4),
        "the listing waited {first:?} for a folder that does not answer"
    );
    assert_eq!(projects[0].branch.as_deref(), Some("trunk"));
    assert!(!projects[0].missing);

    let began = std::time::Instant::now();
    for _ in 0..5 {
        let projects = activity.sidebar(20, false).unwrap();
        assert_eq!(projects[0].branch.as_deref(), Some("trunk"));
    }
    let later = began.elapsed();
    assert!(
        later < std::time::Duration::from_millis(500),
        "five listings after the first waited {later:?}"
    );

    // Let the `git` processes go: a writer that opens and closes ends each reader's wait.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut quiet = 0;
    while quiet < 10 && std::time::Instant::now() < until {
        match std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
        {
            Ok(_) => quiet = 0,
            Err(_) => quiet += 1,
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The sidebar's context menus write rows, and the rows mean what they say: a hidden project
/// keeps its conversations and comes back when something works in it; a deleted project
/// takes every conversation with it, and `all_threads` is the one list that sees everything.
#[test]
fn a_hidden_project_keeps_its_threads_and_a_deleted_one_takes_them() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, ..) = thread_with_a_turn(&activity);
    activity
        .project("other", std::path::Path::new("/tmp/other"))
        .unwrap();

    assert!(activity.hide_project("proj", true).unwrap());
    let names: Vec<String> = activity
        .sidebar(20, true)
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(
        names,
        vec!["other"],
        "hidden means out of the list, archived included"
    );
    assert_eq!(
        activity.all_threads().unwrap(),
        vec![thread.clone()],
        "and still there for whoever deletes everything"
    );
    activity
        .project("proj", std::path::Path::new("/tmp/repo"))
        .unwrap();
    assert_eq!(
        activity.sidebar(20, false).unwrap().len(),
        2,
        "working in it brings it back"
    );

    assert!(activity.delete_project("proj").unwrap());
    assert!(
        activity.thread(&thread).unwrap().is_none(),
        "its threads go with it"
    );
    assert!(activity.all_threads().unwrap().is_empty());
    assert!(!activity.delete_project("proj").unwrap());
    assert!(!activity.hide_project("proj", false).unwrap());
}

/// A helper's worktree is a row from the moment it is opened to what became of it, and the
/// team view joins it to the seat that worked there and its latest merge trial — the rows
/// the desktop's Work pane and `orochi threads team` both read.
#[test]
fn a_worktree_is_a_row_from_open_to_closed_and_the_team_view_joins_its_seat_and_trial() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let host = activity.register_host(Some(&thread), "terminal").unwrap();
    assert!(activity.claim_turn(&turn, &host).unwrap());
    let seat = activity
        .create_seat(
            &turn,
            100,
            "backend",
            false,
            false,
            None,
            Some(std::path::Path::new("/tmp/repo/.orochi/sessions/k/backend")),
        )
        .unwrap();
    activity
        .seat_details(&seat, Some("Implement validation"), true, "lead")
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate("claude", "opus"), false, None)
        .unwrap();
    let _ = attempt;
    activity
        .set_management(
            &thread,
            r#"{"plan":["validate","document"],"next_step":"merge"}"#,
        )
        .unwrap();
    let workspace = orochi::workspaces::Workspace {
        id: None,
        parent_id: None,
        name: "backend".into(),
        root: "/tmp/repo/.orochi/sessions/k/backend".into(),
        base: "abc123".into(),
        title: "Implement validation".into(),
        parent: None,
        paths: vec![],
    };
    activity
        .open_workspace(&thread, &workspace, Some(&seat))
        .unwrap();
    let docs = orochi::workspaces::Workspace {
        id: None,
        parent_id: None,
        name: "docs".into(),
        root: "/tmp/repo/.orochi/sessions/k/docs".into(),
        base: "abc123".into(),
        title: "Document the rules".into(),
        parent: None,
        paths: vec![],
    };
    activity.open_workspace(&thread, &docs, None).unwrap();

    let team = activity.team(&thread).unwrap();
    assert_eq!(team.plan.unwrap()["plan"][1], "document");
    assert_eq!(team.workspaces.len(), 2);
    let backend = &team.workspaces[0];
    assert_eq!(
        (backend.name.as_str(), backend.state.as_str()),
        ("backend", "open")
    );
    assert_eq!(
        backend.agent.as_deref(),
        Some("claude"),
        "joined to its seat"
    );
    assert_eq!(backend.title, "Implement validation");
    assert!(backend.trial.is_none() && backend.trials == 0);

    let trial = orochi::merge::Trial {
        id: "backend-1".into(),
        workspace: "backend".into(),
        n: 1,
        state: orochi::merge::State::Clean,
        root: "/tmp/repo/.orochi/sessions/k/trials/backend-1".into(),
        worktree: "/tmp/repo/.orochi/sessions/k/trials/backend-1".into(),
        ours: "o".into(),
        theirs: "t".into(),
        base: "abc123".into(),
        merged: "m".into(),
        files: vec!["src/api.rs".into()],
        overlap: vec![],
        conflicts: vec![],
        checks: vec![CheckResult {
            name: "cargo test".into(),
            passed: true,
            exit_code: Some(0),
            duration_ms: 10,
            timed_out: false,
            unavailable: false,
        }],
        error: None,
    };
    activity.record_merge(&thread, &trial).unwrap();
    let team = activity.team(&thread).unwrap();
    assert_eq!(team.workspaces[0].trial.as_deref(), Some("backend-1"));
    assert_eq!(team.workspaces[0].trial_state.as_deref(), Some("clean"));
    assert_eq!(team.merges.len(), 1);
    assert_eq!(team.merges[0].files, vec!["src/api.rs".to_owned()]);
    assert_eq!(team.merges[0].checks[0]["passed"], true);

    // Closing: an apply, and a sweep that kept the other as a patch.
    let applied = orochi::workspaces::Closed {
        name: "backend".into(),
        how: "applied".into(),
        changed: vec!["src/api.rs".into()],
        merged: vec!["src/api.rs".into()],
        ..Default::default()
    };
    assert!(activity.close_workspace(&thread, &applied).unwrap());
    let swept = orochi::workspaces::Closed {
        name: "docs".into(),
        how: "closed".into(),
        changed: vec!["docs/api.md".into()],
        patch: Some("/tmp/repo/.orochi/sessions/k/docs.patch".into()),
        ..Default::default()
    };
    assert!(activity.close_workspace(&thread, &swept).unwrap());
    assert!(
        !activity.close_workspace(&thread, &swept).unwrap(),
        "nothing open by that name is left to close"
    );
    let team = activity.team(&thread).unwrap();
    let states: Vec<&str> = team.workspaces.iter().map(|w| w.state.as_str()).collect();
    assert_eq!(states, vec!["applied", "patch"]);
    assert_eq!(
        team.workspaces[1].closed.as_ref().unwrap()["patch"],
        "/tmp/repo/.orochi/sessions/k/docs.patch"
    );
    assert!(team.workspaces.iter().all(|w| w.closed_at.is_some()));

    // A prune in another process knows only the worktree's path.
    let later = orochi::workspaces::Workspace {
        id: None,
        parent_id: None,
        name: "cleanup".into(),
        root: "/tmp/repo/.orochi/sessions/k/cleanup/sub".into(),
        base: "abc123".into(),
        title: String::new(),
        parent: None,
        paths: vec![],
    };
    activity.open_workspace(&thread, &later, None).unwrap();
    let pruned = orochi::workspaces::Closed {
        name: "cleanup".into(),
        how: "closed".into(),
        ..Default::default()
    };
    assert!(
        activity
            .close_workspace_at(
                std::path::Path::new("/tmp/repo/.orochi/sessions/k/cleanup"),
                &pruned
            )
            .unwrap()
    );
    let team = activity.team(&thread).unwrap();
    assert_eq!(team.workspaces[2].state, "closed");

    // The feed names the thread each change belongs to, so a window redraws the pane.
    let named: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM changes WHERE tbl='workspaces' AND thread_id=?1",
            [&thread],
            |r| r.get(0),
        )
        .unwrap();
    assert!(named >= 6, "{named}");
    // Deleting the thread takes its worktree rows with it.
    assert!(activity.delete_thread(&thread).unwrap());
    let left: i64 = activity
        .connection()
        .query_row("SELECT count(*) FROM workspaces", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

/// A trial is dated from when it started, not from when its result was written: the row is
/// opened as `running` at the start, and the finished trial fills it in without moving it.
#[test]
fn a_merge_trial_is_dated_from_its_start_and_filled_in_when_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, _, _) = thread_with_a_turn(&activity);
    activity
        .merge_started(&thread, "backend-1", "backend", 1)
        .unwrap();
    let team = activity.team(&thread).unwrap();
    assert_eq!(team.merges.len(), 1);
    assert_eq!(team.merges[0].state, "running");
    assert!(team.merges[0].files.is_empty());
    let started = team.merges[0].created_at;
    std::thread::sleep(std::time::Duration::from_millis(5));
    let trial = orochi::merge::Trial {
        id: "backend-1".into(),
        workspace: "backend".into(),
        n: 1,
        state: orochi::merge::State::Clean,
        root: "/tmp/t".into(),
        worktree: "/tmp/t".into(),
        ours: "o".into(),
        theirs: "t".into(),
        base: "b".into(),
        merged: "m".into(),
        files: vec!["a.rs".into()],
        overlap: vec![],
        conflicts: vec![],
        checks: vec![],
        error: None,
    };
    activity.record_merge(&thread, &trial).unwrap();
    // Starting it again changes nothing: the row is the trial's.
    activity
        .merge_started(&thread, "backend-1", "backend", 1)
        .unwrap();
    let team = activity.team(&thread).unwrap();
    assert_eq!(team.merges.len(), 1);
    assert_eq!(team.merges[0].state, "clean");
    assert_eq!(team.merges[0].files, vec!["a.rs".to_owned()]);
    assert_eq!(team.merges[0].created_at, started, "dated from its start");
    assert!(team.merges[0].updated_at > started);
    // The placeholder is not a trial a restarted host would read back as one.
    assert_eq!(activity.merges(&thread).unwrap().len(), 1);
}

/// A trial's id is unique within its conversation and nowhere else: two conversations may
/// both have a `backend-1`, and a store from before the key said so is rebuilt on open with
/// its rows kept.
#[test]
fn two_conversations_may_both_have_a_trial_of_the_same_name() {
    let dir = tempfile::tempdir().unwrap();
    {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (first, _, _) = thread_with_a_turn(&activity);
        // The first shape of the table, keyed on the id alone, with one trial in it.
        activity
            .connection()
            .execute_batch(&format!(
                "DROP VIEW IF EXISTS v_merges; DROP VIEW IF EXISTS v_team; DROP TABLE merges;
                 CREATE TABLE merges (
                   id TEXT PRIMARY KEY,
                   thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                   workspace TEXT NOT NULL, n INTEGER NOT NULL, state TEXT NOT NULL,
                   trial TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 INSERT INTO merges VALUES ('backend-1','{first}','backend',1,'clean','{{}}',1,1);"
            ))
            .unwrap();
    }
    let activity = Activity::open(dir.path(), 30).unwrap();
    let first: String = activity
        .connection()
        .query_row("SELECT id FROM threads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        activity.team(&first).unwrap().merges.len(),
        1,
        "the old row survived the rebuild"
    );
    let second = activity
        .create_thread(
            "proj",
            std::path::Path::new("/tmp/repo"),
            Some("main"),
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    activity
        .merge_started(&second, "backend-1", "backend", 1)
        .unwrap();
    assert_eq!(activity.team(&second).unwrap().merges.len(), 1);
    assert_eq!(
        activity.team(&first).unwrap().merges[0].state,
        "clean",
        "the second conversation's trial did not overwrite the first's"
    );
    let keys: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM pragma_table_info('merges') WHERE pk > 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(keys, 2, "keyed on (thread, id)");
    // The feed trigger came back with the table.
    let fed: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM changes WHERE tbl='merges' AND thread_id=?1",
            [&second],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fed, 1);
}

/// A member is a name within one conversation: a second seat under it is the same thread, it
/// leaves what a later request needs to pick its session up, and what the person said to it
/// while it was away waits to be taken up once.
#[test]
fn a_member_that_asked_again_is_one_thread_that_remembers_where_its_session_was() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let first = activity
        .create_seat(&turn, 100, "implementer", false, false, None, None)
        .unwrap();
    activity.seat_member(&first, "implementer", None).unwrap();
    activity
        .seat_continuation(
            &first,
            &serde_json::json!({"agent": "claude", "model": "opus", "session_id": "s-1", "loadable": true}),
        )
        .unwrap();
    let second = activity
        .create_seat(&turn, 101, "implementer", false, false, None, None)
        .unwrap();
    activity
        .seat_member(&second, "implementer", Some(&first))
        .unwrap();

    let (latest, left) = activity
        .member_seat(&thread, "Implementer")
        .unwrap()
        .unwrap();
    assert_eq!(latest, second, "the newest seat is where the member is");
    assert!(left.is_none(), "and it has not left a session yet");
    activity
        .seat_continuation(
            &second,
            &serde_json::json!({"session_id": "s-2", "loadable": false}),
        )
        .unwrap();
    let (_, left) = activity
        .member_seat(&thread, "implementer")
        .unwrap()
        .unwrap();
    assert_eq!(left.unwrap()["session_id"], "s-2");
    assert_eq!(
        activity.members(&thread).unwrap().len(),
        1,
        "two seats, one member"
    );
    assert_eq!(activity.members(&thread).unwrap()[0].seats, 2);

    let mailbox =
        orochi::mailbox::Mailbox::open(dir.path(), &orochi::config::MailboxConfig::default())
            .unwrap();
    mailbox
        .speak_in(
            "proj",
            None,
            "also the float case",
            Some(&thread),
            Some("implementer"),
        )
        .unwrap();
    let notes = activity.unheard_notes(&thread).unwrap();
    assert_eq!(notes.len(), 1, "nobody was there to hear it");
    assert_eq!(notes[0].1, "implementer");
    activity.heard_note(notes[0].0).unwrap();
    assert!(
        activity.unheard_notes(&thread).unwrap().is_empty(),
        "taken up once"
    );
    let history = activity
        .member_history(&thread, "implementer", 1000)
        .unwrap();
    assert!(history.contains("also the float case"), "{history}");
    assert_eq!(
        activity
            .member_history(&thread, "implementer", 8)
            .unwrap()
            .chars()
            .count(),
        8,
        "bounded, keeping the newest"
    );
}

/// A post in the channel that mentions a member who has finished continues each member it
/// names, answering in the channel, and is not repeated in their threads: only what was written
/// in a thread is that thread's.
#[test]
fn a_channel_post_to_finished_members_continues_them_without_joining_their_threads() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    for (ordinal, name) in [(100, "reviewer"), (101, "implementer")] {
        let seat = activity
            .create_seat(&turn, ordinal, name, false, false, None, None)
            .unwrap();
        activity.seat_member(&seat, name, None).unwrap();
    }
    let mailbox =
        orochi::mailbox::Mailbox::open(dir.path(), &orochi::config::MailboxConfig::default())
            .unwrap();
    let said = mailbox
        .speak_in(
            "proj",
            None,
            "@reviewer @implementer reply please",
            Some(&thread),
            None,
        )
        .unwrap();
    assert_eq!(said.thread, None);
    mailbox
        .speak_in(
            "proj",
            None,
            "and the float case",
            Some(&thread),
            Some("reviewer"),
        )
        .unwrap();

    let mut notes: Vec<(String, bool)> = activity
        .unheard_notes(&thread)
        .unwrap()
        .into_iter()
        .map(|(_, member, _, in_channel)| (member, in_channel))
        .collect();
    notes.sort();
    assert_eq!(
        notes,
        [
            ("implementer".to_owned(), true),
            ("reviewer".to_owned(), false),
            ("reviewer".to_owned(), true)
        ],
        "each member named in the channel, then the reply in a thread"
    );
    let thread_lines: Vec<String> = activity
        .member_thread(&thread, "reviewer")
        .unwrap()
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert_eq!(thread_lines, ["and the float case"]);
    for (id, ..) in activity.unheard_notes(&thread).unwrap() {
        activity.heard_note(id).unwrap();
    }

    // A message the decision model handed to a member: for it, written in the channel.
    let handed = mailbox
        .speak_in(
            "proj",
            Some("reviewer"),
            "which URL loops?",
            Some(&thread),
            None,
        )
        .unwrap();
    assert_eq!(handed.thread, None);
    let notes: Vec<(String, bool)> = activity
        .unheard_notes(&thread)
        .unwrap()
        .into_iter()
        .map(|(_, member, _, in_channel)| (member, in_channel))
        .collect();
    assert_eq!(notes, [("reviewer".to_owned(), true)]);
    // What the window reads carries whose each item is, a note from before the seat's first
    // attempt included, so a member's words are drawn as its own and not as the turn's.
    let reviewer = activity
        .member_seat(&thread, "reviewer")
        .unwrap()
        .unwrap()
        .0;
    let note = activity
        .item(
            &thread,
            &turn,
            None,
            ItemKind::Note,
            None,
            None,
            "routing",
            None,
        )
        .unwrap();
    activity.item_seat(note, &reviewer).unwrap();
    let drawn = activity.thread(&thread).unwrap().unwrap();
    let row = drawn.items.iter().find(|i| i.seq == note).unwrap();
    assert_eq!(row.member.as_deref(), Some("reviewer"));
    assert_eq!(row.seat_id.as_deref(), Some(reviewer.as_str()));
    assert_eq!(row.lane, Some(100));
    let said = activity.recent_said(&thread, 10).unwrap();
    assert!(
        said.iter()
            .any(|l| l == "user: @reviewer @implementer reply please"),
        "{said:?}"
    );
    assert!(
        said.iter().any(|l| l == "user: which URL loops?"),
        "{said:?}"
    );
}

#[test]
fn a_held_routine_stays_busy_until_it_resumes_or_its_owner_cancels_it() {
    use orochi::activity::{TurnState, routines::NewRoutine};
    for action in ["pause", "remove", "resident", "finish"] {
        let dir = tempfile::tempdir().unwrap();
        let db = Activity::open(dir.path(), 30).unwrap();
        let (thread, turn, _) = thread_with_a_turn(&db);
        let add = |name| {
            db.add_routine(&NewRoutine {
                thread: &thread,
                name,
                instruction: "inspect",
                schedule: Some(("daily", "{}".into())),
                watch: None,
                access: "read",
                notify: "never",
                catch_up: "once",
                descriptor: None,
                made_by: "user",
                expires_at: None,
                next_at: None,
                now: now(),
                proposed: false,
            })
            .unwrap()
        };
        let owner = add("first");
        let other = add("other");
        let firing = db.begin_firing(&owner, now(), None, None, now()).unwrap();
        db.firing_turn(firing, &turn).unwrap();
        db.turn_origin(&turn, "routine").unwrap();
        let request = serde_json::json!({"text":"inspect","checkpoint":{"turn":turn}}).to_string();
        db.set_hold(&thread, now() + 120, &request).unwrap();
        db.turn_state(&turn, TurnState::Failed).unwrap();
        assert!(db.routine_busy(&owner).unwrap());
        assert!(
            db.routine_busy(&other).unwrap(),
            "a second schedule must not replace this wait"
        );
        assert!(db.unsettled(now()).unwrap().is_empty());
        assert!(db.reports(&owner, 5).unwrap().is_empty());
        let latest = || {
            db.firings(&owner, 1).unwrap()[0]
                .turn_state
                .clone()
                .unwrap()
        };
        assert_eq!(latest(), "held");
        let last: String = db
            .connection()
            .query_row(
                "SELECT last_state FROM v_routines WHERE routine_id=?1",
                [&owner],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(last, "held");
        db.set_routine_paused(&other, true).unwrap();
        db.delete_routine(&other).unwrap();
        assert!(db.held(&thread).unwrap().is_some());
        match action {
            "pause" => {
                db.set_routine_paused(&owner, true).unwrap();
                assert_eq!(latest(), "interrupted");
                db.set_routine_paused(&owner, false).unwrap();
            }
            "resident" => {
                db.add_resident(&thread, "reviewer", "/tmp", "", "read")
                    .unwrap();
                db.set_resident_paused(&thread, true).unwrap();
                assert_eq!(latest(), "interrupted");
            }
            "remove" => {
                db.delete_routine(&owner).unwrap();
            }
            _ => {
                db.turn_state(&turn, TurnState::Running).unwrap();
                db.clear_hold(&thread).unwrap();
                assert!(db.unsettled(now()).unwrap().is_empty());
                db.turn_state(&turn, TurnState::Completed).unwrap();
                let finished = db.unsettled(now()).unwrap();
                assert_eq!(finished.len(), 1);
                assert_eq!(finished[0].state, "completed");
                db.settle(firing).unwrap();
                assert!(db.unsettled(now()).unwrap().is_empty());
            }
        }
        assert!(db.held(&thread).unwrap().is_none());
        assert!(db.unsettled(now()).unwrap().is_empty());
        assert!(!db.routine_busy(&owner).unwrap());
        assert!(db.take_control(&thread).unwrap().is_none());
    }
}

#[test]
fn interrupting_a_quota_hold_without_a_host_does_not_target_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    db.turn_state(&turn, orochi::activity::TurnState::Failed)
        .unwrap();
    let request = serde_json::json!({"text":"pending","checkpoint":{"turn":turn}}).to_string();
    db.set_hold(&thread, now() + 120, &request).unwrap();
    db.control(&thread, "interrupt", None).unwrap();
    assert!(db.held(&thread).unwrap().is_none());
    assert!(db.take_control(&thread).unwrap().is_none());
    let state: String = db
        .connection()
        .query_row("SELECT state FROM turns WHERE id=?1", [&turn], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "interrupted");
    db.control(&thread, "interrupt", None).unwrap();
    assert_eq!(
        db.take_control(&thread).unwrap(),
        Some(("interrupt".into(), None))
    );
}

#[test]
fn stopping_a_request_requires_the_current_running_turn_in_its_own_thread() {
    use orochi::activity::TurnState;

    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let client = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    let (other, unrelated, _) = thread_with_a_turn(&db);
    assert!(!client.stop_request(&thread, &turn).unwrap());
    let host = db.register_host(Some(&thread), "headless").unwrap();
    assert!(db.claim_turn(&turn, &host).unwrap());
    let next = db
        .queue_turn(&thread, "Next request", &[], "auto", "terminal")
        .unwrap();
    assert!(db.claim_turn(&next, &host).unwrap());

    for invalid in [&unrelated, &next] {
        assert!(!client.stop_request(&thread, invalid).unwrap());
    }
    assert!(!client.stop_request(&other, &turn).unwrap());
    assert!(client.stop_request(&thread, &turn).unwrap());
    assert!(!client.stop_request(&thread, &turn).unwrap());
    assert!(db.request_stop_pending(&thread, &turn).unwrap());
    assert!(!db.request_stop_pending(&other, &turn).unwrap());
    assert!(!db.request_stop_pending(&thread, &next).unwrap());

    db.turn_state(&turn, TurnState::Interrupted).unwrap();
    assert!(!client.stop_request(&thread, &turn).unwrap());
    assert!(!db.request_stop_pending(&thread, &next).unwrap());
    db.delete_thread(&thread).unwrap();
    assert!(!client.stop_request(&thread, &turn).unwrap());
    assert!(!client.request_stop_pending(&thread, &turn).unwrap());
}

#[test]
fn a_turn_bound_interrupt_is_visible_after_control_delivery_until_applied() {
    use orochi::activity::TurnState;

    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    let host = db.register_host(Some(&thread), "headless").unwrap();
    assert!(db.claim_turn(&turn, &host).unwrap());
    db.control(&thread, "interrupt", None).unwrap();
    assert!(db.interrupt_pending(&thread, &turn).unwrap());
    assert_eq!(
        db.take_control(&thread).unwrap(),
        Some(("interrupt".into(), None))
    );
    assert!(db.interrupt_pending(&thread, &turn).unwrap());
    assert!(db.apply_interrupt(&thread, &turn).unwrap());
    assert!(!db.interrupt_pending(&thread, &turn).unwrap());
    assert!(!db.apply_interrupt(&thread, &turn).unwrap());

    db.turn_state(&turn, TurnState::Interrupted).unwrap();
    let next = db
        .queue_turn(&thread, "Later", &[], "auto", "terminal")
        .unwrap();
    assert!(db.claim_turn(&next, &host).unwrap());
    assert!(!db.interrupt_pending(&thread, &next).unwrap());
}

#[test]
fn a_seat_stop_is_queued_only_for_a_live_background_seat_in_the_thread() {
    use orochi::activity::TurnState;

    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    let (other, _, _) = thread_with_a_turn(&db);
    let host = db.register_host(Some(&thread), "headless").unwrap();
    assert!(db.claim_turn(&turn, &host).unwrap());
    let lead = db
        .create_seat(&turn, 0, "lead", true, false, None, None)
        .unwrap();
    let helper = db
        .create_seat(&turn, 1, "helper", false, false, None, None)
        .unwrap();
    db.seat_details(&helper, None, true, "user").unwrap();
    db.turn_state(&turn, TurnState::Completed).unwrap();
    let stop = |thread: &str, id: &str| {
        let payload = serde_json::json!({ "seat": id }).to_string();
        db.control(thread, "stop", Some(&payload)).unwrap();
        db.take_control(thread).unwrap()
    };
    assert_eq!(stop(&thread, &lead), None);
    assert_eq!(stop(&other, &helper), None);
    let control = stop(&thread, &helper).unwrap();
    assert_eq!(
        control,
        (
            "stop".into(),
            Some(serde_json::json!({"seat": helper}).to_string())
        )
    );

    db.seat_state(&helper, SeatState::Done).unwrap();
    assert_eq!(stop(&thread, &helper), None);
    db.connection()
        .execute("DELETE FROM seats WHERE id=?1", [&helper])
        .unwrap();
    assert_eq!(stop(&thread, &helper), None);
    db.control(&thread, "stop", Some("broken")).unwrap();
    assert_eq!(db.take_control(&thread).unwrap(), None);

    let all = r#"{"background":"all"}"#;
    db.control(&thread, "stop", Some(all)).unwrap();
    db.control(&thread, "stop", None).unwrap();
    assert_eq!(
        db.take_control(&thread).unwrap(),
        Some(("stop".into(), Some(all.into())))
    );
    assert_eq!(
        db.take_control(&thread).unwrap(),
        Some(("stop".into(), None))
    );
}

/// A request held for an agent's limit shows in the sidebar as held until it is given up.
#[test]
fn a_held_request_is_a_held_thread_in_the_sidebar_until_it_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, ..) = thread_with_a_turn(&activity);
    let status = |activity: &Activity| {
        activity
            .sidebar(20, false)
            .unwrap()
            .into_iter()
            .flat_map(|p| p.threads)
            .find(|t| t.id == thread)
            .map(|t| (t.status, t.held_until))
            .unwrap()
    };
    assert_eq!(status(&activity).1, None);
    activity
        .set_hold(
            &thread,
            4_000_000_000,
            "{\"text\":\"Summarize\",\"attachments\":[]}",
        )
        .unwrap();
    assert_eq!(status(&activity), ("held", Some(4_000_000_000)));
    assert_eq!(
        activity.held(&thread).unwrap().map(|(wake, _)| wake),
        Some(4_000_000_000)
    );
    activity.clear_hold(&thread).unwrap();
    assert_eq!(status(&activity).1, None);
    assert_ne!(status(&activity).0, "held");
}

/// A store an earlier version made has `tasks` and no table of the tickets Orochi cuts.
#[test]
fn a_store_made_before_orochi_cut_tickets_still_reads_its_board() {
    let dir = tempfile::tempdir().unwrap();
    let thread = {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let (thread, _, _) = thread_with_a_turn(&activity);
        activity
            .connection()
            .execute_batch("DROP TABLE cut_tickets;")
            .unwrap();
        thread
    };
    let activity = Activity::open(dir.path(), 30).unwrap();
    activity.team_board(&thread).unwrap();
}

/// A store made before the holds table existed still reads its sidebar, and the first writer that
/// opens it creates the table.
#[test]
fn a_store_without_the_holds_table_still_lists_its_threads_and_gets_it_on_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let activity = Activity::open(dir.path(), 30).unwrap();
        thread_with_a_turn(&activity);
        activity
            .connection()
            .execute_batch("DROP TABLE holds;")
            .unwrap();
    }
    let activity = Activity::open(dir.path(), 30).unwrap();
    let threads: usize = activity
        .sidebar(20, false)
        .unwrap()
        .iter()
        .map(|p| p.threads.len())
        .sum();
    assert_eq!(threads, 1);
    activity.set_hold("missing", 1, "x").ok();
    let present: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='holds'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(present, 1);
}

#[test]
fn a_question_nobody_has_answered_keeps_its_thread_marked_as_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    assert!(
        !activity.has_open_prompt(&thread).unwrap(),
        "a thread with no question is not waiting on anyone"
    );
    let prompt = activity
        .open_prompt(&thread, &turn, None, None, "permission", "{}")
        .unwrap();
    assert!(
        activity.has_open_prompt(&thread).unwrap(),
        "the host must stay up while the question is open"
    );
    assert!(
        activity
            .answer_prompt(&prompt, Some(""), "desktop")
            .unwrap()
    );
    assert!(
        !activity.has_open_prompt(&thread).unwrap(),
        "an answered question no longer holds the host"
    );
}

#[test]
fn work_notifications_follow_committed_prompts_and_terminal_turns_once() {
    use orochi::activity::TurnState;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 60).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    activity.turn_state(&turn, TurnState::Running).unwrap();
    let prompt = activity
        .open_prompt(&thread, &turn, None, None, "permission", "{}")
        .unwrap();
    let attention = activity.work_notices().unwrap().pop().unwrap();
    assert!(attention.action());
    assert_eq!(attention.target, prompt);
    assert!(attention.current(orochi::activity::millis()));
    assert!(activity.pending_notices().unwrap().is_empty());
    activity
        .answer_prompt(&prompt, Some("allow"), "test")
        .unwrap();
    assert!(
        activity
            .work_notice(attention.id)
            .unwrap()
            .unwrap()
            .resolved
    );
    activity.turn_state(&turn, TurnState::Completed).unwrap();
    activity.turn_state(&turn, TurnState::Completed).unwrap();
    let notices = activity.work_notices().unwrap();
    assert_eq!(notices.len(), 2);
    let completed = &notices[0];
    assert_eq!(completed.kind, "completed");
    assert_eq!(completed.target, turn);
    let unread_notifications = || {
        activity
            .thread(&thread)
            .unwrap()
            .unwrap()
            .thread
            .unread_notifications
    };
    assert_eq!(
        unread_notifications(),
        0,
        "queued notices do not show a bell"
    );
    assert!(
        activity
            .claim_work_desktop(completed.id, "attempted")
            .unwrap()
    );
    assert!(
        !activity
            .claim_work_desktop(completed.id, "attempted")
            .unwrap()
    );
    activity
        .notice_delivery(completed.id, Some("sent"), Some("accepted"))
        .unwrap();
    assert_eq!(
        unread_notifications(),
        1,
        "one notice even when both channels send it"
    );
    activity
        .see_work_target(&thread, &turn, orochi::activity::millis())
        .unwrap();
    assert_eq!(unread_notifications(), 0);
    assert!(
        !activity
            .work_notice(completed.id)
            .unwrap()
            .unwrap()
            .current(orochi::activity::millis())
    );

    let routine = activity
        .queue_turn(&thread, "scheduled", &[], "solo", "desktop")
        .unwrap();
    activity.turn_origin(&routine, "routine").unwrap();
    activity
        .open_prompt(&thread, &routine, None, None, "permission", "{}")
        .unwrap();
    activity.turn_state(&routine, TurnState::Completed).unwrap();
    let interrupted = activity
        .queue_turn(&thread, "cancel this", &[], "solo", "desktop")
        .unwrap();
    activity
        .turn_state(&interrupted, TurnState::Interrupted)
        .unwrap();
    assert_eq!(activity.work_notices().unwrap().len(), 2);

    // A turn ended by a writer that gave it no time is still ended, and noticed as of now:
    // the notice rides on that write and must never be what refuses it.
    let untimed = activity
        .queue_turn(&thread, "ended without a time", &[], "solo", "desktop")
        .unwrap();
    activity
        .connection()
        .execute(
            "UPDATE turns SET state='completed' WHERE id=?1",
            rusqlite::params![untimed],
        )
        .unwrap();
    let noticed = activity.work_notices().unwrap();
    assert_eq!(noticed.len(), 3);
    assert!(noticed.iter().all(|notice| notice.created_at > 0));
}

#[test]
fn project_team_recovery_distinguishes_a_pair_from_unrelated_or_background_work() {
    use orochi::activity::TurnState;
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    assert_eq!(db.project_team_size(&thread).unwrap(), None);
    let lead = db
        .create_seat(&turn, 0, "fixer", true, false, None, None)
        .unwrap();
    let side = db
        .create_seat(&turn, 1, "partner", false, true, None, None)
        .unwrap();
    let helper = db
        .create_seat(&turn, 2, "researcher", false, true, None, None)
        .unwrap();
    db.seat_details(&helper, None, true, "background").unwrap();
    for id in [&lead, &side, &helper] {
        db.seat_state(id, SeatState::Working).unwrap();
    }
    db.turn_shape(
        &turn,
        Some("seats"),
        Some(r#"{"collaborative":true,"task_type":"implementation"}"#),
    )
    .unwrap();
    assert_eq!(db.project_team_size(&thread).unwrap(), Some(2));
    let group = db.development_team(&thread).unwrap().unwrap();
    assert_eq!(group.routes.len(), 2);
    assert!(group.routes[0].lead && group.routes[1].read_only);
    assert_eq!(group.routes[1].role, "partner");
    assert_eq!(db.reconcile_side_seats(&thread).unwrap(), 0);
    db.seat_state(&lead, SeatState::Done).unwrap();
    db.turn_state(&turn, TurnState::Completed).unwrap();
    assert_eq!(db.reconcile_side_seats("another-thread").unwrap(), 0);
    assert_eq!(db.reconcile_side_seats(&thread).unwrap(), 1);
    assert_eq!(db.reconcile_side_seats(&thread).unwrap(), 0);
    let state = |id: &str| {
        db.connection()
            .query_row("select state from seats where id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    assert_eq!(state(&lead), "done");
    assert_eq!(state(&side), "cancelled");
    assert_eq!(state(&helper), "working");
    let (other, discussion, _) = thread_with_a_turn(&db);
    db.turn_shape(
        &discussion,
        Some("seats"),
        Some(r#"{"collaborative":true,"task_type":"discussion"}"#),
    )
    .unwrap();
    db.create_seat(&discussion, 0, "facilitator", true, true, None, None)
        .unwrap();
    assert_eq!(db.project_team_size(&other).unwrap(), None);
    db.turn_origin(&discussion, "project_launch").unwrap();
    assert_eq!(db.project_team_size(&other).unwrap(), Some(2));
}

fn named_thread(store: &Activity, root: &std::path::Path, text: &str) -> (String, String) {
    store.project("proj", root).unwrap();
    let thread = store
        .create_thread(
            "proj",
            root,
            None,
            "repo",
            Origin::Desktop,
            &Default::default(),
            "ask",
        )
        .unwrap();
    let turn = store
        .queue_turn(&thread, text, &[], "auto", "terminal")
        .unwrap();
    (thread, turn)
}

#[test]
fn every_agent_of_a_conversation_is_named_once_and_keeps_its_name() {
    use orochi::activity::names;
    let dir = tempfile::tempdir().unwrap();
    let store = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn) = named_thread(
        &store,
        dir.path(),
        "\u{8272}\u{9b3c}\u{3092}\u{4f5c}\u{3063}\u{3066}",
    );
    let seat = |role: &str, lead: bool| {
        store
            .create_seat(&turn, 0, role, lead, false, None, None)
            .unwrap()
    };
    seat("design", true);
    seat("implement", true);
    for member in ["server", "client", "camera"] {
        store
            .seat_member(&seat(member, false), member, None)
            .unwrap();
    }
    let first = store.given_names(&thread).unwrap();
    assert_eq!(
        first.keys().collect::<Vec<_>>(),
        ["camera", "client", "lead", "server"]
    );
    let distinct: std::collections::BTreeSet<_> = first.values().collect();
    assert_eq!(distinct.len(), 4, "{first:?}");
    assert!(
        first.values().all(|n| !n.is_ascii()),
        "a Japanese request gets names it can read: {first:?}"
    );
    // Taken up again, it is the same person.
    store
        .seat_member(&seat("server", false), "server", None)
        .unwrap();
    assert_eq!(store.given_names(&thread).unwrap(), first);
    // The person's own name for it stands, and so does taking the name away.
    store.rename_member(&thread, "server", "June").unwrap();
    assert!(
        store
            .rename_member(&thread, "client", &first["lead"])
            .is_err()
    );
    store.rename_member(&thread, "client", "client").unwrap();
    store
        .seat_member(&seat("client", false), "client", None)
        .unwrap();
    let now = store.given_names(&thread).unwrap();
    assert_eq!(now["server"], "June");
    assert!(!now.contains_key("client"), "{now:?}");
    assert_eq!(
        names::used("Juneau, then June.", &now),
        [("server", "June")]
    );
    assert_eq!(names::used("Juneau", &now), []);
    let row = store
        .sidebar(50, false)
        .unwrap()
        .remove(0)
        .threads
        .remove(0);
    assert_eq!(row.names, now);

    let (other, turn) = named_thread(&store, dir.path(), "Build a game");
    store
        .create_seat(&turn, 0, "lead", true, false, None, None)
        .unwrap();
    assert!(store.given_names(&other).unwrap()["lead"].is_ascii());
}

#[test]
fn a_japanese_mention_needs_no_space_after_the_name() {
    let known = ["\u{30df}\u{30ca}".to_owned(), "server".to_owned()];
    let found = |text: &str| orochi::mailbox::mentions_in(text, &known);
    assert_eq!(
        found("@\u{30df}\u{30ca}\u{3055}\u{3093}\u{3001}\u{304a}\u{9858}\u{3044}"),
        [known[0].clone()]
    );
    assert!(
        found("@\u{30df}\u{30ca}\u{30df}").is_empty(),
        "another name"
    );
    assert!(found("@serverless").is_empty());
}

/// A long conversation is read from its newest turns, in whole turns, and the ones before
/// only when asked for: all of one of forty thousand rows was read at every opening.
#[test]
fn a_conversation_is_read_from_its_newest_turns_and_the_earlier_ones_when_asked_for() {
    use orochi::activity::Span;
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 0).unwrap();
    db.project("proj", dir.path()).unwrap();
    let thread = db
        .create_thread(
            "proj",
            dir.path(),
            None,
            "repo",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let run = |sql: &str| {
        db.connection()
            .execute_batch(&sql.replace("$T", &thread))
            .unwrap()
    };
    // Five turns of three rows each.
    for turn in 1..=5 {
        run(&format!(
            "INSERT INTO turns(id,thread_id,ordinal,state,source,created_at) VALUES('t{turn}','$T',{turn},'completed','desktop',{turn});
             INSERT INTO items(thread_id,turn_id,kind,text,created_at,updated_at) VALUES
               ('$T','t{turn}','user_message','ask {turn}',{turn},{turn}),
               ('$T','t{turn}','tool_call','work {turn}',{turn},{turn}),
               ('$T','t{turn}','agent_message','reply {turn}',{turn},{turn});"
        ));
    }
    // A helper of the second turn says something after the fifth began: it is that turn's.
    run(
        "INSERT INTO items(thread_id,turn_id,kind,text,created_at,updated_at) VALUES('$T','t2','agent_message','late 2',9,9);",
    );
    let texts = |update: &orochi::activity::Update| -> Vec<String> {
        update.thread.items.iter().map(|i| i.text.clone()).collect()
    };
    let span = |from, before, tail| Span {
        from,
        before,
        tail,
        ..Span::default()
    };

    // Four rows are wanted: the two newest turns hold them, and are given whole.
    let tail = db
        .thread_span(&thread, None, span(None, None, Some(4)))
        .unwrap()
        .unwrap();
    assert_eq!((tail.from, tail.earlier, tail.count), (Some(4), true, 6));
    assert_eq!(texts(&tail)[0], "ask 4");
    assert!(!texts(&tail).contains(&"late 2".to_owned()));

    // Later readings name the part: only what changed in it, counted in it.
    run("UPDATE items SET text='reply 5, done' WHERE text='reply 5';
         UPDATE items SET text='reply 1, changed' WHERE text='reply 1';");
    let update = db
        .thread_span(&thread, Some(tail.cursor), span(tail.from, None, None))
        .unwrap()
        .unwrap();
    assert_eq!(texts(&update), ["reply 5, done"]);
    assert_eq!(
        (update.base, update.count, update.from),
        (Some(tail.cursor), 6, Some(4))
    );

    // The turns before, as many as hold four rows more; then all that is left.
    let more = db
        .thread_span(&thread, None, span(None, tail.from, Some(4)))
        .unwrap()
        .unwrap();
    assert_eq!((more.from, more.earlier), (Some(2), true));
    assert_eq!(
        texts(&more),
        [
            "ask 2", "work 2", "reply 2", "ask 3", "work 3", "reply 3", "late 2"
        ]
    );
    let rest = db
        .thread_span(&thread, None, span(None, more.from, None))
        .unwrap()
        .unwrap();
    assert_eq!((rest.from, rest.earlier), (None, false));
    assert_eq!(texts(&rest), ["ask 1", "work 1", "reply 1, changed"]);

    // A conversation shorter than what is asked for is given whole, as before.
    let whole = db
        .thread_span(&thread, None, span(None, None, Some(400)))
        .unwrap()
        .unwrap();
    assert_eq!((whole.from, whole.earlier, whole.count), (None, false, 16));
}

/// One turn of nineteen thousand rows was given whole to a reader that asked for four hundred.
#[test]
fn a_turn_far_larger_than_what_is_asked_for_is_given_from_its_newest_rows_and_the_rest_when_asked_for()
 {
    use orochi::activity::Span;
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 0).unwrap();
    db.project("proj", dir.path()).unwrap();
    let thread = db
        .create_thread(
            "proj",
            dir.path(),
            None,
            "repo",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let run = |sql: &str| {
        db.connection()
            .execute_batch(&sql.replace("$T", &thread))
            .unwrap()
    };
    // A short turn, then one of thirty rows, then a short one.
    for (turn, rows) in [(1, 2), (2, 30), (3, 2)] {
        run(&format!(
            "INSERT INTO turns(id,thread_id,ordinal,state,source,created_at) VALUES('t{turn}','$T',{turn},'completed','desktop',{turn});"
        ));
        for row in 0..rows {
            run(&format!(
                "INSERT INTO items(thread_id,turn_id,kind,text,created_at,updated_at) VALUES('$T','t{turn}','agent_message','{turn}.{row}',{turn},{turn});"
            ));
        }
    }
    let texts = |update: &orochi::activity::Update| -> Vec<String> {
        update.thread.items.iter().map(|i| i.text.clone()).collect()
    };

    // Six rows are wanted: the newest turn, and the four newest rows of the large one.
    let tail = db
        .thread_span(
            &thread,
            None,
            Span {
                tail: Some(6),
                ..Span::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&tail), ["2.26", "2.27", "2.28", "2.29", "3.0", "3.1"]);
    assert_eq!((tail.from, tail.earlier, tail.count), (Some(2), true, 6));
    let cut = tail.from_seq.expect("the row the large turn is given from");

    // What changes is read in that part, and counted in it: a row ahead of the cut is not.
    run("UPDATE items SET text='2.29, done' WHERE text='2.29';
         UPDATE items SET text='2.0, changed' WHERE text='2.0';");
    let part = Span {
        from: tail.from,
        from_seq: tail.from_seq,
        ..Span::default()
    };
    let update = db
        .thread_span(&thread, Some(tail.cursor), part)
        .unwrap()
        .unwrap();
    assert_eq!(texts(&update), ["2.29, done"]);
    assert_eq!((update.count, update.from_seq), (6, Some(cut)));

    // The rows before, six at a time, go on inside the same turn.
    let more = db
        .thread_span(
            &thread,
            None,
            Span {
                before: tail.from,
                before_seq: tail.from_seq,
                tail: Some(6),
                ..Span::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        texts(&more),
        ["2.20", "2.21", "2.22", "2.23", "2.24", "2.25"]
    );
    assert_eq!((more.from, more.earlier), (Some(2), true));

    // All that is left: the rest of the turn and the turn before it.
    let rest = db
        .thread_span(
            &thread,
            None,
            Span {
                before: more.from,
                before_seq: more.from_seq,
                ..Span::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&rest).len(), 22);
    assert_eq!(texts(&rest)[..3], ["1.0", "1.1", "2.0, changed"]);
    assert_eq!(
        (rest.from, rest.from_seq, rest.earlier),
        (None, None, false)
    );

    // A turn only a little larger than what is asked for is still given whole.
    let whole = db
        .thread_span(
            &thread,
            None,
            Span {
                tail: Some(20),
                ..Span::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        (whole.from, whole.from_seq, whole.count),
        (Some(2), None, 32)
    );
}

/// A reader that is handed only what changed holds what reading the whole would give it.
#[test]
fn a_conversation_read_by_its_changes_is_the_one_read_whole() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 0).unwrap();
    db.project("proj", dir.path()).unwrap();
    let thread = db
        .create_thread(
            "proj",
            dir.path(),
            None,
            "repo",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let run = |sql: &str| {
        db.connection()
            .execute_batch(&sql.replace("$T", &thread))
            .unwrap()
    };
    run(
        "INSERT INTO turns(id,thread_id,ordinal,state,source,created_at) VALUES('t1','$T',1,'running','desktop',1);
         INSERT INTO seats(id,turn_id,ordinal,role,lead,state,started_at) VALUES('s1','t1',0,'lead',1,'working',1);
         INSERT INTO attempts(id,seat_id,n,agent,provider,model,started_at) VALUES('a1','s1',0,'claude','anthropic','opus',1);
         INSERT INTO items(thread_id,turn_id,attempt_id,kind,text,created_at,updated_at) VALUES('$T','t1','a1','agent_message','one',1,1),('$T','t1','a1','tool_call','two',1,1);",
    );
    let first = db.thread_since(&thread, None).unwrap().unwrap();
    assert_eq!((first.base, first.count), (None, 2));
    // Nobody runs that turn. Reading notices, and what it notices is kept.
    let again = db
        .thread_since(&thread, Some(first.cursor))
        .unwrap()
        .unwrap();
    assert_eq!((again.cursor, again.thread.items.len()), (first.cursor, 0));
    let mut held: std::collections::BTreeMap<i64, serde_json::Value> = first
        .thread
        .items
        .iter()
        .map(|i| (i.seq, serde_json::to_value(i).unwrap()))
        .collect();
    let mut cursor = first.cursor;
    for (sql, changed) in [
        ("UPDATE items SET text='two, done' WHERE text='two';", 1),
        (
            "INSERT INTO items(thread_id,turn_id,attempt_id,kind,text,created_at,updated_at) VALUES('$T','t1','a1','agent_message','three',2,2);",
            1,
        ),
        (
            "INSERT INTO patches(item_id,turn_id,path,change,added,removed,patch) SELECT id,'t1','a.rs','add',1,0,'+x' FROM items WHERE text='three';",
            1,
        ),
        // What a row shows of its attempt changes with the attempt.
        ("UPDATE attempts SET outcome='failure' WHERE id='a1';", 3),
        ("UPDATE threads SET title='named' WHERE id='$T';", 0),
    ] {
        run(sql);
        let update = db.thread_since(&thread, Some(cursor)).unwrap().unwrap();
        assert_eq!(update.base, Some(cursor));
        assert_eq!(update.thread.items.len(), changed, "{sql}");
        for item in &update.thread.items {
            held.insert(item.seq, serde_json::to_value(item).unwrap());
        }
        cursor = update.cursor;
        let whole = db.thread(&thread).unwrap().unwrap();
        assert_eq!(update.count, held.len() as i64);
        assert_eq!(
            held.values().cloned().collect::<Vec<_>>(),
            whole
                .items
                .iter()
                .map(|i| serde_json::to_value(i).unwrap())
                .collect::<Vec<_>>(),
            "{sql}"
        );
    }
    // A row taken away shows in the count, and a cursor the feed does not know reads the whole.
    run("DELETE FROM items WHERE text='three';");
    let after = db.thread_since(&thread, Some(cursor)).unwrap().unwrap();
    assert_eq!(after.count, held.len() as i64 - 1);
    let unknown = db
        .thread_since(&thread, Some(cursor + 1_000))
        .unwrap()
        .unwrap();
    assert_eq!((unknown.base, unknown.thread.items.len()), (None, 2));
}

#[test]
fn timeline_counts_patches_by_item_after_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    db.connection()
        .execute_batch("DROP INDEX patches_item")
        .unwrap();
    drop(db);
    let db = Activity::open(dir.path(), 30).unwrap();
    let plan = db.connection()
        .prepare("EXPLAIN QUERY PLAN SELECT seq, patches FROM v_timeline WHERE thread_id=?1 ORDER BY seq")
        .unwrap()
        .query_map(["t"], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|s| s.contains("SEARCH pa ") && s.contains("patches_item")),
        "{plan:?}"
    );
}

/// Every list of agents asks what each is doing now, at every change of a conversation. It read
/// every item ever kept once per seat, so the window stood still longer the more it was used.
#[test]
fn what_an_agent_is_doing_is_found_without_reading_every_item() {
    let dir = tempfile::tempdir().unwrap();
    drop(Activity::open(dir.path(), 30).unwrap());
    // A store made before the index gets it at its next open.
    rusqlite::Connection::open(dir.path().join("activity.sqlite3"))
        .unwrap()
        .execute_batch("DROP INDEX items_attempt; DROP INDEX items_parent")
        .unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    for view in ["v_roster", "v_team", "v_members", "v_live_seats"] {
        let plan: Vec<String> = db
            .connection()
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT * FROM {view} WHERE thread_id='t'"
            ))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            !plan.iter().any(|step| step == "SCAN i"),
            "{view} reads every item: {plan:#?}"
        );
    }
    // And what is asked over all conversations starts from the seats at work.
    let plan: Vec<String> = db
        .connection()
        .prepare("EXPLAIN QUERY PLAN SELECT * FROM v_live_tasks")
        .unwrap()
        .query_map([], |r| r.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        !plan.iter().any(|step| step.starts_with("SCAN i")),
        "{plan:#?}"
    );
    // What runs under each call is looked up too, not read out of all its agent ever did.
    let under: Vec<_> = plan.iter().filter(|s| s.starts_with("SEARCH c ")).collect();
    assert!(
        under.len() == 3 && under.iter().all(|s| s.contains("items_parent")),
        "{plan:#?}"
    );
}

/// The members of a conversation are read for every change of it, and once meant every message
/// ever sent and every seat of the conversation, once per member.
#[test]
fn members_and_their_worktrees_are_found_without_reading_every_message_or_seat() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    for view in ["v_members", "v_team"] {
        let plan: Vec<String> = db
            .connection()
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT * FROM {view} WHERE thread_id='t'"
            ))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            !plan.iter().any(|step| step == "SCAN m"
                || step == "SCAN s"
                || step.starts_with("MATERIALIZE")),
            "{view}: {plan:#?}"
        );
    }
}

/// A helper with an assignment, as `start_agent` records one.
fn seat_a_member(
    activity: &Activity,
    turn: &str,
    ordinal: usize,
    name: &str,
    title: &str,
) -> String {
    let seat = activity
        .create_seat(turn, ordinal, "implementer", false, false, None, None)
        .unwrap();
    activity
        .seat_details(&seat, Some(title), true, "lead")
        .unwrap();
    activity.seat_member(&seat, name, None).unwrap();
    activity.seat_state(&seat, SeatState::Working).unwrap();
    seat
}

#[test]
fn the_board_is_the_plan_the_members_and_the_persons_tasks_and_whoever_moved_a_ticket_last_is_where_it_stands()
 {
    use orochi::chat::manager::Manager;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let lead = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&lead, &candidate("claude", "opus"), false, None)
        .unwrap();
    activity.seat_state(&lead, SeatState::Working).unwrap();
    let ticket = |id: &str| {
        activity
            .team(&thread)
            .unwrap()
            .board
            .tickets
            .into_iter()
            .find(|t| t.id == id)
            .unwrap_or_else(|| panic!("no ticket {id}"))
    };

    // A lead that keeps no plan still keeps a checklist, and that is the board.
    activity
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::Plan,
            None,
            None,
            "",
            Some(r#"[{"status":"completed","content":"Read the test"},{"status":"in_progress","content":"Find the race"},{"status":"pending","content":"Fix it"}]"#),
        )
        .unwrap();
    let board = activity.team(&thread).unwrap().board;
    let stands: Vec<_> = board
        .tickets
        .iter()
        .map(|t| (t.by.as_str(), t.title.as_str(), t.status.as_str(), t.live))
        .collect();
    assert_eq!(
        stands,
        [
            ("agent", "Read the test", "done", false),
            ("agent", "Find the race", "doing", true),
            ("agent", "Fix it", "todo", false),
        ]
    );

    // The person's tasks are numbered from one, and are theirs to reword, move and remove.
    assert_eq!(
        activity
            .add_task(&thread, "  Add a regression test ")
            .unwrap(),
        1
    );
    assert_eq!(
        activity.add_task(&thread, "Update the changelog").unwrap(),
        2
    );
    assert!(activity.add_task(&thread, "  ").is_err());
    assert!(
        activity
            .set_task(&thread, 2, None, Some("someday"))
            .is_err()
    );
    activity
        .set_task(&thread, 2, Some("Update CHANGELOG.md"), None)
        .unwrap();
    let mine = ticket("t2");
    assert_eq!(
        (
            mine.by.as_str(),
            mine.title.as_str(),
            mine.status.as_str(),
            mine.task,
            mine.asked
        ),
        ("you", "Update CHANGELOG.md", "todo", Some(2), false)
    );

    // Asked for, a task is under way and the agent of the next turn is told of it once.
    assert_eq!(activity.ask_task(&thread, 1).unwrap().status, "doing");
    let told = activity.tell_tasks(&thread).unwrap().unwrap();
    assert!(
        told.contains("#1 Add a regression test") && !told.contains("#2"),
        "{told}"
    );
    assert_eq!(activity.tell_tasks(&thread).unwrap(), None);

    // The lead's plan replaces its checklist, names the person's task by its number and a
    // member by name; the member's own assignment is then that step and no second ticket.
    let parser = seat_a_member(&activity, &turn, 1, "parser", "Rewrite the parser");
    let parser_attempt = activity
        .create_attempt(&parser, &candidate("claude", "opus"), false, None)
        .unwrap();
    activity.item(&thread, &turn, Some(&parser_attempt), ItemKind::Plan, None, None, "",
        Some(r#"[{"status":"completed","content":"Read"},{"status":"in_progress","content":"Parse"}]"#)).unwrap();
    let checker = seat_a_member(
        &activity,
        &turn,
        2,
        "check",
        orochi::activity::board::LOOKING,
    );
    let _ = checker;
    seat_a_member(&activity, &turn, 3, "docs", "Document the rules");
    let mut manager = Manager::default();
    let save = |manager: &mut Manager, plan: serde_json::Value| {
        let plan = manager
            .set_plan(&serde_json::json!({ "plan": plan, "next_step": "merge the parser" }))
            .unwrap();
        activity
            .set_management(&thread, &serde_json::to_string(&plan).unwrap())
            .unwrap();
        plan
    };
    let first = save(
        &mut manager,
        serde_json::json!([
            {"step": "Rewrite the parser", "status": "doing", "owner": "@parser"},
            {"step": "Cover the race with a test", "status": "doing", "task": 1},
            {"step": "Release", "status": "blocked", "note": "needs the signing key"},
            "#2 changelog",
        ]),
    );
    assert_eq!(first.task, [0, 1, 0, 2]);
    let board = activity.team(&thread).unwrap().board;
    let ids: Vec<_> = board.tickets.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        ["s:rewrite the parser", "t1", "s:release", "t2", "m:docs"]
    );
    assert_eq!(board.next_step, "merge the parser");
    let step = ticket("s:rewrite the parser");
    assert_eq!(step.progress, Some((1, 2)));
    assert_eq!(
        step.checklist,
        [("done", "Read".into()), ("doing", "Parse".into())]
    );
    assert_eq!(
        (step.owner.as_deref(), step.live, step.by.as_str()),
        (Some("parser"), true, "lead")
    );
    assert_eq!(
        ticket("s:release").note.as_deref(),
        Some("needs the signing key")
    );
    // The person's words stay on their ticket, in the lead's column.
    let mine = ticket("t1");
    assert_eq!(
        (mine.title.as_str(), mine.status.as_str(), mine.by.as_str()),
        ("Add a regression test", "doing", "you")
    );
    let docs = ticket("m:docs");
    assert_eq!(
        (docs.status.as_str(), docs.live, docs.owner.as_deref()),
        ("doing", true, Some("docs"))
    );

    // A step keeps the time it came to its status while the plan is written again, and the
    // lead moving one moves the ticket.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = save(
        &mut manager,
        serde_json::json!([
            {"step": "Rewrite the parser", "status": "doing", "owner": "parser"},
            {"step": "Cover the race with a test", "status": "done", "task": 1},
        ]),
    );
    assert_eq!(second.at[0], first.at[0]);
    assert!(second.at[1] > first.at[1]);
    assert_eq!(ticket("t1").status, "done");
    // A task the lead's plan no longer names is still the person's, as they left it.
    assert_eq!(ticket("t2").status, "todo");

    // The person reopening it afterwards is the last word, until the lead moves it again.
    std::thread::sleep(std::time::Duration::from_millis(5));
    activity.set_task(&thread, 1, None, Some("todo")).unwrap();
    assert_eq!(ticket("t1").status, "todo");

    // What the persistent level counts as open: the plan's steps, and a task asked for that
    // no step is.
    activity.ask_task(&thread, 2).unwrap();
    let open = second.clone().with_tasks(&activity.tasks(&thread).unwrap());
    assert_eq!(
        open.open(),
        [
            "Rewrite the parser",
            "Update CHANGELOG.md (the person's task #2 on the board)"
        ]
    );

    // A member that ended is done, or stopped where it failed; a deleted task is gone.
    let seat: String = activity
        .connection()
        .query_row("SELECT id FROM seats WHERE member='docs'", [], |r| r.get(0))
        .unwrap();
    activity.seat_state(&seat, SeatState::Failed).unwrap();
    let docs = ticket("m:docs");
    assert_eq!(
        (docs.status.as_str(), docs.live, docs.note.as_deref()),
        ("blocked", false, Some("failed"))
    );
    activity.delete_task(&thread, 2).unwrap();
    assert!(
        activity
            .team(&thread)
            .unwrap()
            .board
            .tickets
            .iter()
            .all(|t| t.id != "t2")
    );
}

#[test]
fn a_message_is_no_ticket_and_the_lead_is_told_where_its_board_fell_behind() {
    use orochi::chat::manager::Manager;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let stands = || -> Vec<(String, String, String, Option<String>)> {
        activity
            .team(&thread)
            .unwrap()
            .board
            .tickets
            .into_iter()
            .map(|t| (t.by, t.title, t.status, t.behind))
            .collect()
    };
    // What the person wrote is a message, not a piece of work: waiting, under way or failed,
    // it puts nothing on the board (the user's word 2026-12-27).
    assert_eq!(stands(), []);
    assert!(activity.claim_turn(&turn, "host").unwrap());
    assert_eq!(stands(), []);
    activity
        .turn_state(&turn, orochi::activity::TurnState::Failed)
        .unwrap();
    assert_eq!(stands(), []);
    assert_eq!(activity.behind(&thread, true).unwrap(), None);
    let next = activity
        .queue_turn(&thread, "Split the parser", &[], "auto", "terminal")
        .unwrap();
    activity.claim_turn(&next, "host").unwrap();
    activity
        .turn_state(&next, orochi::activity::TurnState::Failed)
        .unwrap();

    // A step left under way with nobody at work, a helper that ended on a step still open,
    // and a task asked for that the plan does not name: each is marked, and said to the lead.
    let member = seat_a_member(&activity, &next, 1, "parser", "Rewrite the parser");
    let plan = Manager::default()
        .set_plan(&serde_json::json!({ "plan": [
            {"step": "Rewrite the parser", "status": "doing"},
            {"step": "Wire it in", "status": "doing"},
        ]}))
        .unwrap();
    activity
        .set_management(&thread, &serde_json::to_string(&plan).unwrap())
        .unwrap();
    activity.add_task(&thread, "Update the changelog").unwrap();
    activity.ask_task(&thread, 1).unwrap();
    // The step is the member's by its words alone, so there is one ticket for it.
    assert_eq!(
        activity
            .behind(&thread, false)
            .unwrap()
            .map(|said| said.contains("#1")),
        Some(true)
    );
    activity.seat_state(&member, SeatState::Done).unwrap();
    let all = stands();
    let of = |title: &str| all.iter().find(|t| t.1 == title).unwrap().3.as_deref();
    assert_eq!(
        all.iter().filter(|t| t.1 == "Rewrite the parser").count(),
        1
    );
    assert_eq!(of("Rewrite the parser"), Some("ended"));
    assert_eq!(of("Wire it in"), Some("idle"));
    let saved = activity.behind(&thread, false).unwrap().unwrap();
    assert!(
        saved.contains("`parser` is no longer working")
            && saved.contains("task #1")
            && !saved.contains("Wire it in"),
        "{saved}"
    );
    let starting = activity.behind(&thread, true).unwrap().unwrap();
    assert!(
        starting.contains("\"Wire it in\" was left as doing"),
        "{starting}"
    );
}

/// A team is people who take one piece of work after another. Who is free is read from the
/// store: whoever did the piece before comes first, a member still at work is not free, and
/// each piece a member did stays a ticket of its own. What waits for a member is a ticket
/// nobody holds, and what a console that is gone left waiting is taken off and said.
#[test]
fn a_member_is_free_once_its_work_ends_and_every_piece_it_did_is_a_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let free = |area: &str| -> Vec<(String, bool)> {
        activity
            .idle_members(&thread, area)
            .unwrap()
            .into_iter()
            .map(|(name, .., did)| (name, did))
            .collect()
    };
    let mixer = seat_a_member(&activity, &turn, 100, "mixer", "Build the mixer");
    let export = seat_a_member(&activity, &turn, 101, "export", "Write the export");
    assert_eq!(free("mixer"), [], "both are at work");
    activity.seat_state(&mixer, SeatState::Done).unwrap();
    assert_eq!(free("piano"), [("mixer".to_owned(), false)]);
    assert_eq!(free("mixer"), [("mixer".to_owned(), true)]);

    // `mixer` takes the piano roll: its name stays, the seat says which piece it is.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let piano = seat_a_member(&activity, &turn, 102, "mixer", "Build the piano roll");
    activity.seat_area(&piano, "piano").unwrap();
    assert_eq!(free("piano"), [], "at work again");
    let member = activity
        .members(&thread)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "mixer")
        .unwrap();
    assert_eq!(
        (member.area.as_deref(), member.title.as_deref()),
        (Some("piano"), Some("Build the piano roll"))
    );
    activity.seat_state(&piano, SeatState::Done).unwrap();
    activity.seat_state(&export, SeatState::Done).unwrap();
    // Whoever did the piece is asked first, and is taken up in the seat it did it in.
    assert_eq!(free("piano")[0], ("mixer".to_owned(), true));
    assert_eq!(free("export")[0], ("export".to_owned(), true));
    assert_eq!(
        activity
            .area_seat(&thread, "mixer", "mixer")
            .unwrap()
            .unwrap()
            .0,
        mixer
    );
    assert_eq!(
        activity
            .area_seat(&thread, "mixer", "piano")
            .unwrap()
            .unwrap()
            .0,
        piano
    );
    assert!(
        activity
            .area_seat(&thread, "export", "piano")
            .unwrap()
            .is_none()
    );

    activity
        .wait_for_member(&thread, "r1", "this-console", "Wire the transport")
        .unwrap();
    let mut tickets: Vec<(String, String, Option<String>)> = activity
        .team(&thread)
        .unwrap()
        .board
        .tickets
        .into_iter()
        .map(|t| (t.title, t.status, t.owner))
        .collect();
    tickets.sort();
    assert_eq!(
        tickets,
        [
            (
                "Build the mixer".into(),
                "done".into(),
                Some("mixer".into())
            ),
            (
                "Build the piano roll".into(),
                "done".into(),
                Some("mixer".into())
            ),
            ("Wire the transport".into(), "todo".into(), None),
            (
                "Write the export".into(),
                "done".into(),
                Some("export".into())
            ),
        ]
    );
    assert_eq!(
        activity.left_waiting(&thread, "this-console").unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        activity.left_waiting(&thread, "another").unwrap(),
        ["Wire the transport"]
    );
    assert!(
        activity
            .team(&thread)
            .unwrap()
            .board
            .tickets
            .iter()
            .all(|t| t.title != "Wire the transport")
    );
}

/// A team grows and shrinks with the work: of the members with nothing to do, the two who
/// finished last stay and the rest have left, in the roster and in the conversation's agents
/// alike. One still at work, or with a worktree not yet taken in, never leaves, and whoever
/// left is back the moment work is given to it again.
#[test]
fn members_with_nothing_to_do_leave_the_team_but_the_last_two_and_come_back_with_work() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    // As `start_agent` seats a helper: under its own name.
    let seated = |ordinal: usize, name: &str| {
        let seat = activity
            .create_seat(&turn, ordinal, name, false, false, None, None)
            .unwrap();
        activity
            .seat_details(&seat, Some(name), true, "lead")
            .unwrap();
        activity.seat_member(&seat, name, None).unwrap();
        activity.seat_state(&seat, SeatState::Working).unwrap();
        seat
    };
    let mut seats = vec![];
    for (ordinal, name) in ["one", "two", "three", "four", "five"].iter().enumerate() {
        let seat = seated(100 + ordinal, name);
        activity
            .create_attempt(&seat, &candidate("claude", "opus"), false, None)
            .unwrap();
        seats.push(seat);
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let left = |activity: &Activity| -> Vec<String> {
        let mut names: Vec<String> = activity
            .members(&thread)
            .unwrap()
            .into_iter()
            .filter(|m| m.left)
            .map(|m| m.name)
            .collect();
        names.sort();
        names
    };
    assert_eq!(left(&activity), Vec::<String>::new(), "all at work");
    // `five` goes on working; the others finish in order.
    for seat in &seats[..4] {
        activity.seat_state(seat, SeatState::Done).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    assert_eq!(left(&activity), ["one", "two"]);
    let agents = activity.thread(&thread).unwrap().unwrap().thread.agents;
    let mut gone: Vec<&str> = agents
        .iter()
        .filter(|a| a.left)
        .map(|a| a.role.as_str())
        .collect();
    gone.sort();
    // The same people there, where the turn's own seats are of the team too.
    assert!(gone.contains(&"one") && gone.contains(&"two"), "{gone:?}");
    assert!(
        !gone.contains(&"four") && !gone.contains(&"five"),
        "{gone:?}"
    );
    // Given work again, `one` is of the team and the one who finished before the rest is not.
    seated(110, "one");
    assert_eq!(left(&activity), ["three", "two"]);
}

#[test]
fn the_board_is_read_without_scanning_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    for sql in [
        "SELECT data FROM items WHERE id=(SELECT max(i.id) FROM items i
           JOIN attempts a ON a.id=i.attempt_id WHERE a.seat_id='s' AND i.kind='plan')",
        "SELECT n FROM tasks WHERE thread_id='t' ORDER BY n",
        "SELECT s.id FROM turns t JOIN seats s ON s.turn_id=t.id
           WHERE t.thread_id='t' AND s.lead=1 ORDER BY t.ordinal DESC LIMIT 3",
    ] {
        let plan: Vec<String> = db
            .connection()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            !plan.iter().any(|step| step.starts_with("SCAN")),
            "{sql}: {plan:#?}"
        );
    }
}

#[test]
fn a_reaction_is_kept_on_the_persons_message_and_reaches_a_reader_as_a_change() {
    use orochi::activity::reactions::{self, OROCHI, SEEN};
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let cursor = activity
        .thread_since(&thread, None)
        .unwrap()
        .unwrap()
        .cursor;
    let on_message = |update: &orochi::activity::Update| -> Vec<(String, String)> {
        update
            .thread
            .items
            .iter()
            .filter(|i| i.kind == "user_message")
            .flat_map(|i| i.data.as_ref()?["reactions"].as_array().cloned())
            .flatten()
            .map(|r| {
                (
                    r["emoji"].as_str().unwrap().to_owned(),
                    r["by"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };

    // Orochi's own mark, once however often the host says it.
    activity.seen(&turn, OROCHI);
    activity.seen(&turn, OROCHI);
    let update = activity
        .thread_since(&thread, Some(cursor))
        .unwrap()
        .unwrap();
    assert_eq!(update.base, Some(cursor), "it travels as what changed");
    assert_eq!(on_message(&update), [(SEEN.to_owned(), OROCHI.to_owned())]);

    // It gives way to the same mark from whoever took the message, and is not put back.
    activity.seen(&turn, "parser");
    activity.seen(&turn, OROCHI);
    let item = reactions::said_in(activity.connection(), &turn)
        .unwrap()
        .unwrap();
    assert!(reactions::add(activity.connection(), item, "✅", "lead").unwrap());
    let whole = activity.thread_since(&thread, None).unwrap().unwrap();
    assert_eq!(
        on_message(&whole),
        [
            (SEEN.to_owned(), "parser".to_owned()),
            ("✅".to_owned(), "lead".to_owned())
        ]
    );

    // Words are not a reaction, whoever sends them.
    for words in ["ok", "done ✅", "", "✅ ✅", "👍👍👍👍👍👍👍👍👍"] {
        assert!(
            reactions::add(activity.connection(), item, words, "lead").is_err(),
            "{words}"
        );
    }
}

#[test]
fn an_agent_reacts_to_a_teammates_post_in_its_own_conversation_and_to_no_other() {
    use orochi::activity::reactions;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, project) = thread_with_a_turn(&activity);
    let c = activity.connection();
    c.execute_batch(&format!(
        "INSERT INTO seats (id, turn_id, ordinal, role, lead, state, started_at, member)
           VALUES ('s1', '{turn}', 1, 'reviewer', 0, 'working', 1, 'review');
         INSERT INTO attempts (id, seat_id, n, agent, provider, model, started_at, peer_id)
           VALUES ('a1', 's1', 1, 'claude', 'anthropic', 'opus', 1, 'peer-1');
         INSERT INTO messages (project_id, thread_id, sender, sender_name, recipient, recipient_name, body, sent_at)
           VALUES ('{project}', '{thread}', 'p0', 'lead', 'channel', 'channel', '@review the parser is ready', 5),
                  ('{project}', NULL, 'p9', 'elsewhere', 'channel', 'channel', 'not yours', 6);"
    ))
    .unwrap();
    let on = |post: i64| -> Option<String> {
        c.query_row(
            "SELECT reactions FROM v_room WHERE kind='message' AND seq=?1",
            [post],
            |r| r.get(0),
        )
        .unwrap()
    };
    let before: i64 = c
        .query_row("SELECT max(id) FROM changes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        reactions::by_peer(c, "peer-1", "👍", Some(1)).unwrap(),
        Some("review".to_owned())
    );
    reactions::by_peer(c, "peer-1", "👍", Some(1)).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&on(1).unwrap()).unwrap();
    assert_eq!(kept.as_array().unwrap().len(), 1, "{kept}");
    assert_eq!(kept[0]["emoji"], "👍");
    assert_eq!(kept[0]["by"], "review");
    let moved: i64 = c
        .query_row(
            "SELECT count(*) FROM changes WHERE id>?1 AND tbl='messages'",
            [before],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(moved, 1, "a reader is told once, of the one change");

    // A post that is not this conversation's, or none at all, takes nothing and is said so.
    assert_eq!(
        reactions::by_peer(c, "peer-1", "👍", Some(2)).unwrap(),
        None
    );
    assert_eq!(
        reactions::by_peer(c, "peer-1", "👍", Some(99)).unwrap(),
        None
    );
    assert_eq!(on(2), None);
    // Without a post it is the person's message, under the same name.
    assert_eq!(
        reactions::by_peer(c, "peer-1", "✅", None).unwrap(),
        Some("review".to_owned())
    );
}

#[test]
fn the_board_of_a_whole_computer_is_what_is_still_open_in_each_conversation_and_no_finished_one() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (open, _, _) = thread_with_a_turn(&activity);
    let (finished, _, _) = thread_with_a_turn(&activity);
    let (untouched, _, _) = thread_with_a_turn(&activity);
    let first = activity.add_task(&open, "Write the guide").unwrap();
    let second = activity.add_task(&open, "Record the demo").unwrap();
    activity
        .set_task(&open, second, None, Some("done"))
        .unwrap();
    let only = activity.add_task(&finished, "Ship it").unwrap();
    activity
        .set_task(&finished, only, None, Some("done"))
        .unwrap();

    let boards = activity.boards().unwrap();
    let of = |thread: &str| boards.iter().find(|b| b.thread == thread);
    let board = of(&open).expect("a conversation with an open task is on the board");
    assert_eq!((board.done, board.total), (1, board.total));
    assert!(board.total >= 2);
    assert!(
        board
            .tickets
            .iter()
            .any(|t| t.task == Some(first) && t.status == "todo")
    );
    assert!(board.tickets.iter().all(|t| t.status != "done"));
    for thread in [&finished, &untouched] {
        assert!(
            of(thread).is_none_or(|b| b.tickets.iter().all(|t| t.task.is_none())),
            "a conversation with nothing of the person's open shows none of their tasks"
        );
    }
}

#[test]
fn the_board_reuses_the_open_step_while_waiting_for_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, _, _) = thread_with_a_turn(&activity);
    activity
        .add_task(&thread, "My build [https://github.com/demo/app/issues/42]")
        .unwrap();
    activity
        .set_management(
            &thread,
            r#"{"plan":["Build"],"status":["doing"],"owner":["lead"],"task":[1]}"#,
        )
        .unwrap();
    activity
        .wait_for_member(&thread, "request", "console", "Build")
        .unwrap();
    let tickets = activity.team(&thread).unwrap().board.tickets;
    assert_eq!(tickets.len(), 1);
    assert!(tickets[0].step && tickets[0].queued && !tickets[0].live);
    assert_eq!(tickets[0].task, Some(1));
    assert_eq!(tickets[0].issue.as_ref().unwrap().number, 42);
    assert_eq!(tickets[0].owner, None);
    assert_eq!(
        tickets[0].note.as_deref(),
        Some("waiting for a free member")
    );
}

#[test]
fn artifacts_follow_project_grants_and_survive_thread_removal() {
    use orochi::activity::artifacts::Action::*;
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, _, _) = thread_with_a_turn(&activity);
    let owner = activity.thread_project(&thread).unwrap();
    activity
        .project("other", &dir.path().join("other"))
        .unwrap();
    let saved = activity
        .artifact(
            &owner,
            Create {
                title: "Design".into(),
                format: "html".into(),
                body: "<h1>Plan</h1>".into(),
            },
        )
        .unwrap();
    let id = saved["id"].as_str().unwrap().to_owned();
    let read = || Read { id: id.clone() };
    let share = |revision, enabled| Share {
        id: id.clone(),
        revision,
        project: "other".into(),
        enabled,
    };
    assert!(activity.artifact("other", read()).is_err());
    assert_eq!(
        activity.artifact("other", List).unwrap(),
        serde_json::json!([])
    );
    activity.artifact(&owner, share(1, true)).unwrap();
    let shared = activity.artifact("other", read()).unwrap();
    assert_eq!(shared["body"], "<h1>Plan</h1>");
    assert_eq!(shared["owned"], false);
    assert!(shared.get("targets").is_none());
    let update = |revision| Update {
        id: id.clone(),
        revision,
        title: "New".into(),
        format: "text".into(),
        body: "revised".into(),
    };
    assert!(activity.artifact("other", update(2)).is_err());
    assert!(activity.artifact(&owner, update(1)).is_err());
    activity.artifact(&owner, update(2)).unwrap();
    assert_eq!(
        activity.artifact("other", read()).unwrap()["body"],
        "revised"
    );
    activity.artifact(&owner, share(3, false)).unwrap();
    assert!(activity.artifact("other", read()).is_err());
    activity
        .connection()
        .execute("DELETE FROM threads WHERE id=?1", [thread])
        .unwrap();
    drop(activity);
    let activity = Activity::open(dir.path(), 30).unwrap();
    assert_eq!(activity.artifact(&owner, read()).unwrap()["revision"], 4);
    activity
        .artifact(&owner, Delete { id, revision: 4 })
        .unwrap();
    assert_eq!(
        activity.artifact(&owner, List).unwrap(),
        serde_json::json!([])
    );
}

#[test]
fn a_renamed_assignment_prefers_a_free_member_familiar_with_the_paths() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    for (i, name, path) in [
        (100, "exact", "src/ui/button.rs"),
        (101, "parent", "src/ui"),
        (102, "other", "src/ui2"),
    ] {
        let seat = seat_a_member(&activity, &turn, i, name, name);
        activity.seat_paths(&seat, &[path.into()]).unwrap();
        activity.seat_state(&seat, SeatState::Done).unwrap();
    }
    drop(activity);
    let store = Activity::open(dir.path(), 30).unwrap();
    let first = |area: &str| {
        let members = store
            .idle_members_for_paths(&thread, area, &["src/ui/button.rs".into()])
            .unwrap();
        (members[0].0.clone(), members[0].5)
    };
    assert_eq!(first("redesign"), ("exact".into(), false));
    assert_eq!(first("other"), ("other".into(), true));
    seat_a_member(&store, &turn, 103, "exact", "Still working");
    assert_eq!(first("redesign"), ("parent".into(), false));
}

#[test]
fn overview_tickets_carry_the_assignee_portrait_without_sending_the_roster() {
    let dir = tempfile::tempdir().unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&activity);
    let parser = activity
        .create_seat(&turn, 1, "parser", false, true, None, None)
        .unwrap();
    activity.seat_member(&parser, "parser", None).unwrap();
    activity
        .seat_details(&parser, Some("Inspect syntax"), true, "helper")
        .unwrap();
    activity
        .create_attempt(&parser, &candidate("claude", "opus"), false, None)
        .unwrap();
    let unassigned = activity.add_task(&thread, "Unclaimed").unwrap();
    let boards = activity.boards().unwrap();
    let tickets = &boards.iter().find(|b| b.thread == thread).unwrap().tickets;
    let face = tickets
        .iter()
        .find(|t| t.owner.as_deref() == Some("parser"))
        .unwrap()
        .assignee
        .as_ref()
        .unwrap();
    assert_eq!(face.role, "parser");
    assert_eq!(face.agent.as_deref(), Some("claude"));
    assert!(
        tickets
            .iter()
            .find(|t| t.task == Some(unassigned))
            .unwrap()
            .assignee
            .is_none()
    );
}

#[test]
fn mobile_work_pages_are_bounded_stable_and_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let db = Activity::open(dir.path(), 30).unwrap();
    let (thread, turn, _) = thread_with_a_turn(&db);
    for i in 0..21 {
        db.connection()
            .execute(
                "INSERT INTO workspaces(id,thread_id,name,title,root,base,state,created_at)
        VALUES (?1,?2,?1,'test','repo','base',?3,?4)",
                params![
                    format!("w{i:02}"),
                    thread,
                    if i == 0 { "open" } else { "closed" },
                    i
                ],
            )
            .unwrap();
    }
    for i in 0..11 {
        let seat = db
            .create_seat(&turn, i, "reviewer", false, true, None, None)
            .unwrap();
        db.create_attempt(&seat, &candidate("claude", "opus"), false, None)
            .unwrap();
    }
    db.connection()
        .execute(
            "INSERT INTO merges(id,thread_id,workspace,n,state,trial,created_at,updated_at)
        VALUES ('m',?1,'w00',1,'failed',?2,?3,?3)",
            params![thread, r#"{"files":["a","b"],"checks":[]}"#, i64::MAX - 1],
        )
        .unwrap();
    let page = |tab, n| db.work_page(&thread, tab, n).unwrap();
    let first = page("workspaces", 0);
    assert_eq!(first["page"], 1);
    assert_eq!(first["total"], 21);
    assert_eq!(first["rows"][0]["id"], "w00");
    assert_eq!(first["rows"][1]["id"], "w20");
    let last = page("workspaces", i64::MAX);
    assert_eq!(last["page"], 3);
    assert_eq!(last["rows"].as_array().unwrap().len(), 1);
    let history = page("history", 1);
    assert_eq!(history["total"], 12);
    assert_eq!(history["rows"][0]["files"], 2);
    assert_eq!(history["rows"][1]["agent"], "claude");
    let mut ids = std::collections::HashSet::new();
    for p in [history, page("history", 2)] {
        for row in p["rows"].as_array().unwrap() {
            assert!(ids.insert(row["id"].clone()));
        }
    }
    assert_eq!(ids.len(), 12);
    assert_eq!(db.work_page("other", "history", 2).unwrap()["total"], 0);
    assert!(db.team_board(&thread).unwrap().workspaces.is_empty());
    assert_eq!(db.team(&thread).unwrap().workspaces.len(), 21);
}
