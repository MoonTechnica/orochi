//! A piece of work the decision model gives to a member instead of the lead (2026-12-24).
use super::{
    Decisions, Workspace, attempts, completed_turns, fixture, notes, success, thread_in, until,
};
use orochi::activity::Activity;
use serde_json::{Value, json};

/// Every main seat, oldest turn first: whose it was, whether it was the lead's, the member seat
/// it continues, and whether its session was resumed.
fn seats(w: &Workspace) -> Vec<(String, bool, bool, bool)> {
    Activity::attach(&w.dir.path().join("data"), 30)
        .unwrap()
        .connection()
        .prepare(
            "SELECT COALESCE(s.member,''), s.lead, s.continues IS NOT NULL, a.resumed
             FROM seats s JOIN turns t ON t.id=s.turn_id JOIN attempts a ON a.seat_id=s.id
             ORDER BY t.ordinal, s.ordinal, a.n",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// What each `session/prompt` said, in order.
fn prompts(w: &Workspace) -> Vec<String> {
    w.log()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["method"] == "session/prompt")
        .map(|v| v["params"]["prompt"].to_string())
        .collect()
}

fn workspace() -> Workspace {
    let mut w = Workspace::new();
    w.config.activity.host_idle_secs = 60;
    w.config.scheduler.discovery_timeout_secs = 20;
    w.config.agents = vec![fixture(
        "test",
        "success",
        "sol-test",
        &w.dir.path().join("agent.jsonl"),
    )];
    w
}

#[test]
fn a_piece_of_work_goes_to_a_member_and_comes_back_to_it_and_the_lead_hears_of_it() {
    let mut w = workspace();
    let fake = Decisions::start(&mut w);
    let thread = thread_in(&w);
    let mut done = 0;
    let mut send = |answers: Value, text: &str| {
        let mut all = json!({"task_type": "implementation", "complexity": 0.5});
        all.as_object_mut()
            .unwrap()
            .extend(answers.as_object().unwrap().clone());
        fake.answer(all);
        success(&w.run(&["threads", "send", &thread, text]));
        done += 1;
        until("the turn did not complete", || completed_turns(&w) == done);
    };
    // Nobody is there yet: a new member, on a session of its own.
    send(json!({"kind": "one"}), "Implement endpoint");
    // More of the same goes to it, in that session.
    send(
        json!({"kind": "one", "owner": "implementer"}),
        "Implement paging for the endpoint",
    );
    // Something to talk over is the lead's, which has had no session so far.
    send(
        json!({"kind": "talk", "addressee": "lead"}),
        "What is left to do?",
    );
    // Another piece that is nobody's: a second member beside the first.
    send(
        json!({"kind": "one", "owner": "nobody", "addressee": "lead"}),
        "Implement the export",
    );
    send(json!({"kind": "talk", "addressee": "lead"}), "And now?");
    // "Continue" goes back to whoever had the request it continues.
    send(
        json!({"kind": "one", "owner": "implementer-2"}),
        "Implement the import",
    );
    send(json!({}), "continue");

    let seat =
        |member: &str, lead, continues, resumed| (member.to_owned(), lead, continues, resumed);
    assert_eq!(
        seats(&w),
        [
            seat("implementer", false, false, false),
            seat("implementer", false, true, true),
            seat("", true, false, false),
            seat("implementer-2", false, false, false),
            seat("", true, false, true),
            seat("implementer-2", false, true, true),
            seat("implementer-2", false, true, true),
        ],
        "{:?}",
        notes(&w)
    );
    let prompts = prompts(&w);
    let said: Vec<&String> = prompts.iter().filter(|p| !p.contains("\"pace\"")).collect();
    assert_eq!(said.len(), 7, "{said:?}");
    assert!(said[0].contains("You are `implementer`, a member of this conversation"));
    assert!(!said[0].contains("You lead this work"), "{}", said[0]);
    assert!(
        said[2].contains("Implement paging for the endpoint")
            && !said[2].contains("a member of this"),
        "a lead with no session is told the conversation: {}",
        said[2]
    );
    assert!(
        said[4].contains("went straight to the member `implementer-2`"),
        "a lead with one is told what went past it: {}",
        said[4]
    );
    assert!(
        said[5].contains("The latest in this conversation"),
        "a member hears what was said since: {}",
        said[5]
    );
    // A member given the turn builds its role's way of working as any member does.
    assert!(said[0].contains("<skill name="), "{}", said[0]);
    let growth =
        std::fs::read_to_string(w.dir.path().join("data/memory/growth.jsonl")).unwrap_or_default();
    assert!(
        growth.contains(r#""helper":"implementer""#)
            && growth.contains(r#""role":"writer""#)
            && growth.contains(r#""ended":"finished""#),
        "{growth}"
    );
    // It is the turn itself, so the project's own checks ran on it.
    let db = Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let unlike: i64 = db
        .connection()
        .query_row(
            "SELECT count(*) FROM seats WHERE member IS NOT NULL
               AND (background=1 OR origin<>'user-channel' OR result IS NULL OR continuation IS NULL)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unlike, 0);
    assert!(attempts(&w).iter().all(|a| a["model"] == "sol-test"));
    // What the lead resumes from is still the lead's own.
    let lead = db.continuation(&thread).unwrap().unwrap()["session_id"].clone();
    let theirs: i64 = db
        .connection()
        .query_row(
            "SELECT count(*) FROM seats WHERE member IS NOT NULL AND json_extract(continuation,'$.session_id')=?1",
            [lead.as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(theirs, 0);
    success(&w.run(&["threads", "stop", &thread]));
}

/// What a lead is for stays the lead's, whatever the reading of who should take it.
#[test]
fn planning_teamwork_and_a_level_that_plans_are_never_given_past_the_lead() {
    let mut w = workspace();
    let fake = Decisions::start(&mut w);
    let thread = thread_in(&w);
    fake.answer(json!({"kind": "one", "task_type": "planning", "complexity": 0.5}));
    success(&w.run(&["threads", "send", &thread, "Implement endpoint"]));
    until("the first turn did not complete", || {
        completed_turns(&w) == 1
    });
    fake.answer(
        json!({"kind": "one", "owner": "nobody", "task_type": "implementation", "complexity": 0.5}),
    );
    success(&w.run(&["threads", "level", &thread, "thorough"]));
    success(&w.run(&["threads", "send", &thread, "Implement paging"]));
    until("the second turn did not complete", || {
        completed_turns(&w) == 2
    });
    let seats = seats(&w);
    assert!(
        seats[0].1 && seats.iter().filter(|s| s.1).count() >= 4,
        "{seats:?}"
    );
    assert!(
        !seats.iter().any(|s| s.0.starts_with("implementer")),
        "{seats:?}"
    );
    success(&w.run(&["threads", "stop", &thread]));
}
