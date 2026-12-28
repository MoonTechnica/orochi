//! What the window is allowed to ask for, and what it is allowed to say.
//!
//! These run against a fixture store rather than a window, because the app's whole claim is
//! that a screen is a query: if a view cannot answer one of these, the screen cannot be drawn,
//! and no amount of front-end work would fix it.
use orochi::activity::{Activity, ItemKind, Origin, share};
use orochi::types::*;
use orochi_desktop::view::{self, Client};

fn candidate() -> ExecutionCandidate {
    ExecutionCandidate {
        id: "claude:opus".into(),
        agent: "claude".into(),
        provider: Provider::ANTHROPIC,
        model: "opus".into(),
        reasoning_level: Some("high".into()),
        mode: None,
        session_strategy: "fresh".into(),
        context_strategy: "none".into(),
        success_probability: 0.8,
        expected_tokens: 1000.0,
        expected_cost: 1.0,
        confidence: 0.5,
        reasons: vec!["normal implementation task".into()],
        prediction: None,
        spoken_for: false,
    }
}

/// A repository with one finished conversation and one question waiting.
fn fixture(dir: &std::path::Path) -> (String, String) {
    let store = share(Activity::open(dir, 30).unwrap());
    let db = store.lock().unwrap();
    db.project("proj", std::path::Path::new("/tmp/orochi"))
        .unwrap();
    let thread = db
        .create_thread(
            "proj",
            std::path::Path::new("/tmp/orochi"),
            Some("main"),
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = db
        .queue_turn(
            &thread,
            "Fix the flaky mailbox test",
            &[],
            "auto",
            "terminal",
        )
        .unwrap();
    let host = db.register_host(Some(&thread), "terminal").unwrap();
    db.claim_turn(&turn, &host).unwrap();
    db.turn_shape(&turn, Some("seats"), None).unwrap();

    let lead = db
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let side = db
        .create_seat(&turn, 1, "reviewer", false, true, None, None)
        .unwrap();
    let attempt = db.create_attempt(&lead, &candidate(), false, None).unwrap();
    db.item(
        &thread,
        &turn,
        Some(&attempt),
        ItemKind::Route,
        None,
        None,
        "",
        Some(r#"{"agent":"claude","model":"opus","reasoning":"high"}"#),
    )
    .unwrap();
    let reply = db
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::AgentMessage,
            Some("completed"),
            None,
            "The race is in the sleep.",
            None,
        )
        .unwrap();
    let tool = db
        .item(
            &thread,
            &turn,
            Some(&attempt),
            ItemKind::ToolCall,
            Some("completed"),
            Some("call-1"),
            "",
            Some(r#"{"title":"Edit","tool_kind":"edit"}"#),
        )
        .unwrap();
    db.patch(
        tool,
        &turn,
        "tests/mailbox.rs",
        Some("a\nsleep(1)\nc\n"),
        "a\nOrder::place()\nc\n",
    )
    .unwrap();
    let prompt = db
        .open_prompt(
            &thread,
            &turn,
            Some(&attempt),
            Some(tool),
            "permission",
            r#"{"toolCall":{"title":"Run tests"},"options":[{"optionId":"ok","kind":"allow_once","name":"Allow once"}]}"#,
        )
        .unwrap();
    let _ = (side, reply);
    drop(db);
    (thread, prompt)
}

#[test]
fn the_sidebar_groups_threads_under_their_project_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    let projects = client.sidebar(20, false).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "orochi", "named after the repository");
    assert_eq!(projects[0].threads.len(), 1);
    let row = &projects[0].threads[0];
    assert_eq!(row.id, thread);
    assert_eq!(row.title, "Fix the flaky mailbox test");
    assert_eq!(
        row.status, "needs_you",
        "an open question outranks everything else a thread could be"
    );
    assert_eq!(view::mark(row.status), "!");
}

#[test]
fn a_thread_renders_from_the_views_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    let thread = client
        .thread(&thread)
        .unwrap()
        .expect("the thread is there");
    let kinds: Vec<&str> = thread.items.iter().map(|i| i.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec!["user_message", "route", "agent_message", "tool_call"],
        "the timeline is what happened, in order"
    );
    assert_eq!(
        thread.items[1].data.as_ref().unwrap()["model"],
        "opus",
        "the route chip has what it needs without a second query"
    );
    assert_eq!(
        thread.seats.len(),
        2,
        "both seats of the turn are at the table"
    );
    assert!(thread.seats[1].read_only, "and one of them only reads");
    assert_eq!(thread.files.len(), 1);
    assert_eq!(thread.files[0].path, "tests/mailbox.rs");
    assert_eq!((thread.files[0].added, thread.files[0].removed), (1, 1));

    let patch = client.patch(thread.files[0].latest_patch).unwrap().unwrap();
    assert!(
        patch.contains("-sleep(1)") && patch.contains("+Order::place()"),
        "the review pane has a real diff: {patch}"
    );
}

#[test]
fn answering_a_question_is_a_row_and_only_the_first_answer_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, prompt) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    let open = client.open_prompts().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, prompt);
    assert_eq!(open[0].thread_title, "Fix the flaky mailbox test");
    assert_eq!(
        open[0].options,
        vec![("ok".to_owned(), "Allow once".to_owned())],
        "the card offers the agent's own options, not invented ones"
    );

    assert!(client.answer(&prompt, Some("ok")).unwrap());
    assert!(
        !client.answer(&prompt, Some("ok")).unwrap(),
        "a question already answered cannot be answered again"
    );
    assert!(client.open_prompts().unwrap().is_empty());
    let _ = thread;
}

#[test]
fn a_message_carries_the_files_sent_with_it_and_a_pasted_image_is_kept_beside_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "the plan").unwrap();
    // A screenshot pasted into the composer has no file: its bytes are kept as one.
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
    let kept = client.keep_upload(&thread, "Screenshot.png", png).unwrap();
    assert!(kept.starts_with(dir.path().join("activity-media").join(&thread)));
    assert_eq!(
        kept.extension().unwrap(),
        "png",
        "the type is read from the bytes"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        client.keep_upload(&thread, "again.png", png).unwrap(),
        kept,
        "the same bytes are one file"
    );
    assert!(client.keep_upload("no-such-thread", "x.png", png).is_err());

    client
        .send_with(&thread, "look at these", &[notes.clone(), kept.clone()])
        .unwrap();
    let (_, text, files) = Activity::attach(dir.path(), 30)
        .unwrap()
        .next_queued(&thread)
        .unwrap()
        .expect("the message waits for a host");
    assert_eq!(text, "look at these");
    assert_eq!(
        files,
        vec![notes, kept.clone()],
        "the host is given the files to attach"
    );

    // A file that is not there is refused before anything is queued.
    let missing = dir.path().join("gone.png");
    assert!(client.send_with(&thread, "and this", &[missing]).is_err());

    // A picture chosen from elsewhere is shown after the person's own file has gone.
    let chosen = dir.path().join("shot.png");
    let other = [png.as_slice(), b"another"].concat();
    std::fs::write(&chosen, &other).unwrap();
    client
        .send_with(&thread, "", std::slice::from_ref(&chosen))
        .unwrap();
    std::fs::remove_file(&chosen).unwrap();
    let sent = client.thread(&thread).unwrap().unwrap();
    let data = sent.items.last().unwrap().data.clone().unwrap();
    let file = &data["attachments"][0];
    assert_eq!(
        (&file["name"], &file["kind"]),
        (&"shot.png".into(), &"image".into())
    );
    let served =
        |sha: &str| orochi_desktop::media::serve(dir.path(), &format!("/{thread}/{sha}"), None);
    assert_eq!(served(file["sha"].as_str().unwrap()).body, other);
    // One pasted before the hash was recorded is served by the name it was kept under.
    let pasted = kept.file_stem().unwrap().to_str().unwrap();
    assert_eq!(served(pasted).body, png);
}

#[cfg(unix)]
#[test]
fn an_agents_browser_belongs_to_the_conversation_its_session_works_in() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    let db = Activity::attach(dir.path(), 30).unwrap();
    // A second conversation in the same folder, with an agent of its own.
    let other = db
        .create_thread(
            "proj",
            std::path::Path::new("/tmp/orochi"),
            Some("main"),
            "repo-hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let mut scopes = vec![];
    for (id, peer) in [
        (&thread, "9e7cd029-4fbb-4bd0-a6c0-1ada036a57fb"),
        (&other, "20b979a9-0336-49c8-a271-fc8d2c57227e"),
    ] {
        let turn = db.queue_turn(id, "look", &[], "auto", "desktop").unwrap();
        let seat = db
            .create_seat(&turn, 0, "lead", true, false, None, None)
            .unwrap();
        let attempt = db.create_attempt(&seat, &candidate(), false, None).unwrap();
        db.connection()
            .execute(
                "UPDATE attempts SET peer_id=?2 WHERE id=?1",
                [&attempt, &peer.to_owned()],
            )
            .unwrap();
        scopes.push(orochi::browser::scope_for("lead", peer));
    }
    let agent = |scope: &str, cwd: &str| serde_json::json!({ "scope": scope, "cwd": cwd });
    let mut agents = vec![
        agent(&scopes[0], "/tmp/orochi"),
        agent(&scopes[1], "/tmp/orochi"),
        // Someone running outside any recorded conversation.
        agent("lead-ffffffff0000", "/tmp/orochi"),
        // From before the scope said whose it is: the folder decides.
        agent("lead-1a2b3c4d", "/tmp/orochi"),
        agent("lead-1a2b3c4e", "/tmp/elsewhere"),
    ];
    client.own_agents(&thread, &mut agents).unwrap();
    let mine: Vec<_> = agents.iter().map(|a| a["mine"] == true).collect();
    assert_eq!(mine, [true, false, false, true, false]);
    assert_eq!(agents[1]["thread"], other);
    assert!(client.own_agents("no-such-thread", &mut agents).is_err());
}

#[test]
fn a_stale_cancel_button_cannot_cancel_a_later_hold_with_the_same_reset() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    let db = Activity::attach(dir.path(), 30).unwrap();
    let wake = now() + 50;
    let since = || {
        client
            .thread(&thread)
            .unwrap()
            .unwrap()
            .thread
            .held_since
            .unwrap()
    };
    db.set_hold(&thread, wake, "first request").unwrap();
    let first = since();
    db.set_hold(&thread, wake, "next request").unwrap();
    let second = since();
    assert_ne!(first, second);
    assert!(!client.cancel_wait(&thread, first).unwrap());
    assert_eq!(
        db.held(&thread).unwrap(),
        Some((wake, "next request".into()))
    );
    assert!(client.cancel_wait(&thread, second).unwrap());
    assert!(!client.cancel_wait(&thread, second).unwrap());
    assert!(db.held(&thread).unwrap().is_none());
    assert!(db.take_control(&thread).unwrap().is_none());
}

#[test]
fn sending_a_message_queues_a_turn_for_whoever_is_hosting_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    client.send(&thread, "and add a test for it").unwrap();
    let queued = Activity::attach(dir.path(), 30)
        .unwrap()
        .next_queued(&thread)
        .unwrap();
    assert_eq!(
        queued.map(|(_, text, _)| text).as_deref(),
        Some("and add a test for it"),
        "the message is waiting where a host will find it"
    );

    client.interrupt(&thread).unwrap();
    let control = Activity::attach(dir.path(), 30)
        .unwrap()
        .take_control(&thread)
        .unwrap();
    assert_eq!(control.map(|(kind, _)| kind).as_deref(), Some("interrupt"));
}

/// The window polls; it must not read the whole conversation every 100 ms to notice nothing
/// happened.
#[test]
fn the_window_learns_what_changed_without_rereading_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let mut client = Client::open(dir.path()).unwrap();
    assert!(
        !client.changed().unwrap().is_empty(),
        "the first look reports what is already there"
    );
    assert!(
        client.changed().unwrap().is_empty(),
        "and nothing at all when nothing has happened"
    );

    client.send(&thread, "another message").unwrap();
    let changed = client.changed().unwrap();
    assert!(
        changed.contains(&thread),
        "a change names the thread it belongs to: {changed:?}"
    );
}

#[test]
fn a_store_from_a_newer_orochi_is_refused_rather_than_misread() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    rusqlite::Connection::open(dir.path().join("activity.sqlite3"))
        .unwrap()
        .execute_batch("PRAGMA user_version=99;")
        .unwrap();
    let error = match Client::open(dir.path()) {
        Ok(_) => panic!("a store this window does not understand was opened anyway"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("newer"),
        "it says the store is newer than this window: {error}"
    );
}

/// A thread has to start somewhere, and the window is where you say where. Recent folders come
/// from the projects the store already knows, so a repository you have worked in from a
/// terminal is one click away.
#[test]
fn a_thread_can_be_started_in_a_folder_the_window_chooses() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("another-repo");
    std::fs::create_dir(&repo).unwrap();
    let client = Client::open(dir.path()).unwrap();

    let recent = client.folders().unwrap();
    assert_eq!(
        recent.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        vec!["orochi"],
        "the folders offered are the ones already worked in"
    );

    let thread = client.new_thread(&repo, false, None).unwrap();
    let projects = client.sidebar(20, false).unwrap();
    let section = projects
        .iter()
        .find(|p| p.name == "another-repo")
        .expect("the chosen folder is a project of its own");
    assert_eq!(section.threads[0].id, thread);
    assert_eq!(section.threads[0].origin, "desktop");
    assert!(
        section.threads[0].cwd.ends_with("another-repo"),
        "and the thread works in the folder that was chosen: {}",
        section.threads[0].cwd
    );

    assert_eq!(
        client.folders().unwrap().len(),
        2,
        "which then becomes one of the recent folders"
    );
}

#[test]
fn a_folder_that_is_not_a_directory_is_refused_rather_than_recorded() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    assert!(
        client
            .new_thread(&dir.path().join("nowhere"), false, None)
            .is_err(),
        "a thread whose directory does not exist could never run"
    );
}

/// A message is only a row until something runs it. The window starts the thread's host when
/// there is none, and leaves the one that is already there alone — including a terminal's.
#[test]
fn sending_starts_a_host_only_when_the_thread_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    // `fixture` registered a live terminal host for this thread, so the window must not start
    // a second one: the thread already has an owner.
    assert!(
        !client.needs_host(&thread).unwrap(),
        "a thread a terminal is holding is not the window's to run"
    );

    let idle = client.new_thread(dir.path(), false, None).unwrap();
    assert!(
        client.needs_host(&idle).unwrap(),
        "a thread nobody owns needs one before its messages can run"
    );
}

/// P4: a person can leave a note in the room, and the room is what the Team pane shows.
#[test]
fn the_room_carries_what_agents_and_the_person_said() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    assert!(
        client.room(&thread).unwrap().is_empty(),
        "nobody has spoken yet"
    );
    client
        .say(&thread, None, "prefer the simpler shape")
        .unwrap();

    let room = client.room(&thread).unwrap();
    assert_eq!(room.len(), 1);
    assert_eq!(room[0].who, "user");
    assert_eq!(room[0].via, "user");
    assert_eq!(room[0].text, "prefer the simpler shape");
    assert_eq!(room[0].whom.as_deref(), Some("all"));
}

/// P3: the agents screen, and the numbers behind Insights. Both are telemetry's own views, so
/// what a window shows is what `orochi status` and `orochi calibrate` show.
#[test]
fn the_agents_and_insights_screens_read_telemetry_through_its_views() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let store = orochi::storage::Store::open(dir.path()).unwrap();
    store
        .save_runtime(&orochi::types::RuntimeState {
            status: orochi::types::RuntimeStatus::Cooldown,
            cooldown_until: Some(orochi::types::now() + 300),
            ..orochi::types::RuntimeState::new("codex", "*")
        })
        .unwrap();
    let now = orochi::types::now();
    let quota = orochi::quota_sources::Snapshot {
        agent: "codex".into(),
        source: "test".into(),
        observed_at: now,
        valid_until: now + 600,
        windows: vec![
            orochi::quota_sources::Window {
                bucket: "codex/credits".into(),
                remaining: 1.0,
                reset_at: None,
                model: None,
                affects_routing: false,
                balance: Some("12.50".into()),
            },
            orochi::quota_sources::Window {
                bucket: "codex/primary".into(),
                remaining: 0.7,
                reset_at: Some(now + 300),
                model: None,
                affects_routing: true,
                balance: None,
            },
        ],
    };
    store.save_quota_snapshot(&quota).unwrap();
    store
        .save_quota_snapshot(&orochi::quota_sources::Snapshot {
            agent: "never-run".into(),
            ..quota
        })
        .unwrap();
    let client = Client::open(dir.path()).unwrap();

    let agents = client.agents().unwrap();
    let codex = agents.iter().find(|a| a.agent == "codex").unwrap();
    assert_eq!(codex.status, "cooldown");
    assert!(codex.cooling > 0, "with the time left on it");
    let never_run = agents.iter().find(|a| a.agent == "never-run").unwrap();
    assert_eq!(never_run.status, "unknown");
    assert_eq!(
        never_run.credits,
        vec![("codex/credits".into(), "12.50".into())]
    );
    assert_eq!(
        codex.credits,
        vec![("codex/credits".into(), "12.50".into())]
    );
    assert_eq!(
        codex.windows,
        vec![("codex/primary".into(), 0.7, Some(now + 300), true)]
    );

    assert!(
        client.insights().unwrap().is_empty(),
        "no runs yet means no numbers to show, rather than zeroes to misread"
    );
}

/// §6.10: the window can read and change the settings, through the same validation the CLI
/// uses — an invalid one is refused rather than written and discovered at the next run.
#[test]
fn settings_are_readable_and_only_valid_ones_are_written() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        r#"
[activity]
retention_days = 30
[[agents]]
id = "claude"
provider = "anthropic"
command = "claude-agent-acp"
[agents.env]
ANTHROPIC_API_KEY = "sk-secret-value"
"#,
    )
    .unwrap();
    let client = Client::open(dir.path()).unwrap().with_config(&config);

    let shown = client.settings().unwrap();
    assert_eq!(shown["activity"]["retention_days"], 30);
    assert_eq!(
        shown["agents"][0]["env"]["ANTHROPIC_API_KEY"], "[redacted]",
        "a window never shows a secret it had no reason to read"
    );

    let mut changed = shown.clone();
    changed["activity"]["retention_days"] = serde_json::json!(7);
    client.save_settings(&changed).unwrap();
    assert_eq!(client.settings().unwrap()["activity"]["retention_days"], 7);
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("sk-secret-value"),
        "and writing settings back does not overwrite the secret with its redaction",
    );

    let mut invalid = shown.clone();
    invalid["activity"]["retention_days"] = serde_json::json!(-1);
    let error = client.save_settings(&invalid).unwrap_err().to_string();
    assert!(
        error.contains("retention_days"),
        "an invalid setting is refused, and says which one: {error}"
    );
    assert_eq!(
        client.settings().unwrap()["activity"]["retention_days"],
        7,
        "and the file it would have broken is untouched"
    );
}

#[test]
fn a_configuration_that_cannot_be_read_is_refused_and_never_replaced_by_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let config = dir.path().join("config.toml");
    let vm = dir.path().join("lima");
    // A field this build does not know, as a file written by another version has.
    let written = format!(
        "[sandbox]\nlima_home = {vm:?}\n[activity]\nretention_days = 7\n[from_another_version]\nx = 1\n"
    );
    std::fs::write(&config, &written).unwrap();
    let client = Client::open(dir.path()).unwrap().with_config(&config);
    let untouched = |what: &str| {
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            written,
            "{what} must leave a file it cannot read exactly as it was"
        )
    };

    let notify = serde_json::to_value(orochi::config::Config::default().notify).unwrap();
    let error = client.save_section("notify", &notify).unwrap_err();
    assert!(format!("{error:#}").contains("invalid config"), "{error:#}");
    untouched("saving a section");

    let models = dir.path().join("models");
    assert!(
        client
            .set_place("models", Some(models.to_str().unwrap()), false)
            .is_err()
    );
    untouched("setting a place");

    let settings = serde_json::to_value(orochi::config::Config::default()).unwrap();
    assert!(client.save_settings(&settings).is_err());
    untouched("saving the settings");

    // Readable again, a section saved changes that section and nothing else.
    let readable = written.replace("[from_another_version]\nx = 1\n", "");
    std::fs::write(&config, &readable).unwrap();
    client.save_section("notify", &notify).unwrap();
    let kept = orochi::config::Config::load(&config).unwrap();
    assert_eq!(kept.sandbox.lima_home.as_deref(), Some(vm.as_path()));
    assert_eq!(kept.activity.retention_days, 7);
}

#[test]
fn role_catalog_reflects_saved_custom_roles_and_builtin_overrides() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let config = dir.path().join("roles.toml");
    let client = Client::open(dir.path()).unwrap().with_config(&config);
    let catalog = client.org_roles().unwrap();
    assert!(
        catalog["builtins"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("reviewer"))
    );
    let mut settings = client.settings().unwrap();
    settings["org"]["roles"] = serde_json::json!([
        {"name":"reviewer", "instruction":"Review accessibility.", "writes":false, "lead":false, "may_hire":[], "max_reports":null},
        {"name":"security", "instruction":"Check security.", "writes":false, "lead":false, "may_hire":[], "max_reports":null}
    ]);
    client.save_settings(&settings).unwrap();
    let roles = client.org_roles().unwrap()["roles"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(roles.iter().filter(|r| r["name"] == "reviewer").count(), 1);
    assert!(
        roles
            .iter()
            .any(|r| r["name"] == "reviewer" && r["instruction"] == "Review accessibility.")
    );
    assert!(roles.iter().any(|r| r["name"] == "security"));
    let security: orochi::org::Role = serde_json::from_value(
        roles
            .iter()
            .find(|r| r["name"] == "security")
            .unwrap()
            .clone(),
    )
    .unwrap();
    let revised = orochi::org::Role {
        instruction: "Review authentication.".into(),
        ..security.clone()
    };
    client
        .save_org_role("update", &revised, Some(&security))
        .unwrap();
    assert!(client.remove_org_role(&security).is_err());
    client.remove_org_role(&revised).unwrap();
    assert!(
        !client.org_roles().unwrap()["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "security")
    );
}

/// Memory is the user's own text, so the window edits it as text and nothing else writes it.
#[test]
fn memory_is_readable_and_editable_as_the_text_it_is() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    assert_eq!(
        client.memory().unwrap().user,
        "",
        "nothing is remembered yet"
    );
    client.save_memory("Prefers small commits.\n").unwrap();
    assert_eq!(client.memory().unwrap().user, "Prefers small commits.\n");
    assert!(
        dir.path().join("memory/USER.md").exists(),
        "written where the core reads it, not somewhere of the window's own"
    );
}

/// R4: delete means gone, and the window can do it for everything at once.
#[test]
fn every_conversation_can_be_deleted_from_the_window() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    assert_eq!(client.sidebar(20, true).unwrap()[0].threads.len(), 1);

    let removed = client.forget_all().unwrap();
    assert_eq!(removed, 1);
    assert!(
        client.sidebar(20, true).unwrap()[0].threads.is_empty(),
        "the conversations are gone; the project keeps its place"
    );
}

/// The git pane of a project's own checkout: where it is, what is changed, its worktrees and
/// branches, and a history to draw as a graph, all read from git as it is now.
#[test]
fn a_checkouts_git_is_one_screen_read_from_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("checkout");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(["-c", "user.email=t@e", "-c", "user.name=t"])
                .args(args)
                .current_dir(&repo)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    };
    git(&["init", "-q", "-b", "trunk"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "first"]);
    git(&["branch", "side"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&["commit", "-qam", "second"]);
    // One staged, one unstaged, one new file.
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    git(&["add", "b.txt"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(repo.join("c.txt"), "c\n").unwrap();

    let client = Client::open(dir.path()).unwrap();
    let thread = client.new_thread(&repo, false, None).unwrap();
    let overview = client.git_overview(&thread).unwrap();
    assert_eq!(overview.branch.as_deref(), Some("trunk"));
    assert_eq!(
        (overview.staged, overview.unstaged, overview.untracked),
        (1, 1, 1)
    );
    assert_eq!(overview.worktrees.len(), 1);
    assert!(overview.worktrees[0].primary && overview.worktrees[0].current);
    let names: Vec<_> = overview.branches.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["side", "trunk"]);
    assert!(
        overview
            .branches
            .iter()
            .any(|b| b.current && b.name == "trunk")
    );
    // Newest first, and each commit says where it came from.
    assert_eq!(overview.commits.len(), 2);
    assert_eq!(overview.commits[0].subject, "second");
    assert_eq!(
        overview.commits[0].parents,
        [overview.commits[1].hash.clone()]
    );
    assert!(overview.commits[0].refs.iter().any(|r| r.contains("trunk")));
    assert!(overview.commits[1].refs.contains(&"side".to_owned()));

    let shown = client.git_show(&thread, &overview.commits[0].hash).unwrap();
    assert!(
        shown.contains("second") && shown.contains("+two"),
        "{shown}"
    );
    // Only a commit's own name is passed to git: nothing else is looked up through it.
    assert!(client.git_show(&thread, "--output=/tmp/x").is_err());
    assert!(client.git_show(&thread, "xyz1234").is_err());
}

/// §6.5: the working tree is the authority for review, so the Changes pane reads `git diff`
/// as well as the patches a turn recorded. The stored ones are what remains once the tree has
/// moved on; the live ones are what is actually there now.
#[test]
fn the_changes_pane_reads_the_working_tree_as_well_as_what_was_recorded() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("worktree");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("kept.txt"), "one\ntwo\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.email=t@e",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "base",
    ]);
    std::fs::write(repo.join("kept.txt"), "one\nchanged\n").unwrap();

    let client = Client::open(dir.path()).unwrap();
    let thread = client.new_thread(&repo, false, None).unwrap();

    let unstaged = client.tree_files(&thread, "unstaged").unwrap();
    assert_eq!(unstaged.len(), 1);
    assert_eq!(unstaged[0].path, "kept.txt");
    assert_eq!((unstaged[0].added, unstaged[0].removed), (1, 1));

    let diff = client.tree_patch(&thread, "unstaged", "kept.txt").unwrap();
    assert!(
        diff.contains("-two") && diff.contains("+changed"),
        "the pane shows what is actually in the tree: {diff}"
    );

    git(&["add", "."]);
    assert!(
        client.tree_files(&thread, "unstaged").unwrap().is_empty(),
        "staging moves a file between the scopes, as git says it does"
    );
    assert_eq!(client.tree_files(&thread, "staged").unwrap().len(), 1);
    assert_eq!(
        client.tree_files(&thread, "branch").unwrap().len(),
        1,
        "and the branch scope is everything since the merge base"
    );

    // A project's own checkout is read the same way with no conversation in it: the window names
    // it by the project, and the folder is the project's root.
    let folder = client.cwd(&thread).unwrap();
    let project = client
        .sidebar(20, false)
        .unwrap()
        .into_iter()
        .find(|p| std::path::Path::new(&p.root) == folder)
        .expect("the project the conversation is in")
        .id;
    let own = format!("{}{project}", view::WORKSPACE);
    assert_eq!(client.cwd(&own).unwrap(), folder);
    assert_eq!(client.tree_files(&own, "staged").unwrap().len(), 1);
    assert!(client.cwd("ws:no-such-project").is_err());
}

/// Comments on a diff become the next message, rather than a review mechanism of their own.
#[test]
fn review_comments_become_the_next_message() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    let turn = client
        .comment(
            &thread,
            &[
                ("src/lib.rs".into(), 12, "this allocates in a loop".into()),
                ("src/lib.rs".into(), 40, "and this can be `?`".into()),
            ],
        )
        .unwrap();
    let text: String = Activity::attach(dir.path(), 30)
        .unwrap()
        .connection()
        .query_row(
            "SELECT text FROM items WHERE turn_id=?1 AND kind='user_message'",
            [&turn],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        text, "src/lib.rs:12 — this allocates in a loop\nsrc/lib.rs:40 — and this can be `?`",
        "one message carrying every comment, in the order they were left"
    );
    assert!(
        client.comment(&thread, &[]).is_err(),
        "an empty review is not a message"
    );
}

/// Someone who installs the window before ever running the CLI has no store yet, and someone
/// whose store was left half-made by an older build has a file that is not one. Neither is a
/// reason to refuse to open a window.
#[test]
fn the_window_opens_on_a_data_directory_that_has_no_store_yet() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::open(dir.path()).expect("a first run has nothing to read, not an error");
    assert!(
        client.sidebar(20, true).unwrap().is_empty(),
        "and it shows an empty window rather than inventing something"
    );
    assert!(dir.path().join("activity.sqlite3").exists());

    // A file that is not a store — what an interrupted first run leaves behind.
    let empty = tempfile::tempdir().unwrap();
    std::fs::write(empty.path().join("activity.sqlite3"), b"").unwrap();
    let client = Client::open(empty.path()).expect("an empty file is set up, not refused");
    assert!(client.sidebar(20, true).unwrap().is_empty());
}

/// The window opens filling the screen. A conversation, its sidebar and the team beside it are
/// three columns; a small default window puts the third one off the edge.
#[test]
fn the_window_opens_filling_the_screen() {
    let config: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let window = &config["app"]["windows"][0];
    assert_eq!(window["maximized"], true);
    assert!(
        window["width"].as_u64().unwrap() >= 1100,
        "and unmaximizes to a size the three columns still fit in"
    );
}

/// A binary too old to know the subcommand rejects it and exits at once — but spawning it
/// succeeded, so the window reported that a host was running while the turn sat queued for
/// ever with nothing said. Seen on 2026-09-21 against an `orochi` on PATH from two days
/// before `host` existed.
#[test]
#[cfg(unix)]
fn a_host_that_stops_at_once_is_reported_rather_than_counted_as_running() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let old = write(
        "old-orochi",
        "#!/bin/sh\necho \"error: unexpected argument '--thread' found\" >&2\nexit 2\n",
    );
    // macOS checks a newly written executable on its first launch, which has measured longer
    // than the window `start_host` gives a binary to fail in. The binary this is about has
    // been run before; so is this one.
    let _ = std::process::Command::new(&old)
        .stderr(std::process::Stdio::null())
        .status();
    let error = view::start_host(
        &old,
        &dir.path().join("config.toml"),
        dir.path(),
        "thread-1",
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("--thread") && error.contains("old-orochi"),
        "it says which binary and what it said: {error}"
    );

    // One that stays up is hosting the thread, and is left to it.
    let good = write("orochi", "#!/bin/sh\nsleep 30\n");
    view::start_host(
        &good,
        &dir.path().join("config.toml"),
        dir.path(),
        "thread-1",
    )
    .expect("a host that keeps running is a host");

    // Nothing there at all is not a silent success either.
    let missing = view::start_host(
        &dir.path().join("nowhere"),
        &dir.path().join("config.toml"),
        dir.path(),
        "thread-1",
    )
    .unwrap_err()
    .to_string();
    assert!(missing.contains("nowhere"), "{missing}");
}

/// The conversation holds what the person said, what the agent replied and what the agents
/// said to each other, in the order they were said. The two are written by clocks of different
/// resolution — the store counts milliseconds, the mailbox counts seconds — so a room message
/// read as-is sorts before every item ever written, which is where they all appeared.
#[test]
fn the_room_is_timed_on_the_same_clock_as_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _turn) = fixture(dir.path());
    // A message as the mailbox writes one: seconds, because that is the clock it keeps.
    {
        let store = share(Activity::open(dir.path(), 30).unwrap());
        let db = store.lock().unwrap();
        db.connection()
            .execute(
                "INSERT INTO messages (project_id, thread_id, sender, sender_name, recipient,
                                       recipient_name, via, body, sent_at)
                 VALUES ('proj', ?1, 'p1', 'reviewer', 'p2', 'implementer', 'mailbox',
                         'the retry never fires', ?2)",
                rusqlite::params![&thread, 1_769_000_000i64],
            )
            .unwrap();
    }
    let client = Client::open(dir.path()).unwrap();
    let said = client.room(&thread).unwrap();
    assert!(!said.is_empty(), "the message is in the room");
    let items = client.thread(&thread).unwrap().unwrap().items;
    let newest = items.iter().map(|i| i.at).max().unwrap_or(0);
    assert!(
        newest > 1_600_000_000_000,
        "the store counts milliseconds: {newest}"
    );
    for line in &said {
        assert!(
            line.at > 1_600_000_000_000,
            "and so must everything it is read beside: {} at {}",
            line.who,
            line.at
        );
    }
}

/// The office draws a message as a line between two avatars, so each end must say which
/// conversation's seat it is — and the person's own notes are not between agents at all.
#[test]
fn a_message_between_agents_says_which_conversation_each_end_works_in() {
    let dir = tempfile::tempdir().unwrap();
    let (first, _prompt) = fixture(dir.path());
    let second;
    {
        let store = share(Activity::open(dir.path(), 30).unwrap());
        let db = store.lock().unwrap();
        second = db
            .create_thread(
                "proj",
                std::path::Path::new("/tmp/orochi"),
                Some("main"),
                "repo-hash",
                Origin::Console,
                &Overrides::default(),
                "ask",
            )
            .unwrap();
        let turn = db
            .queue_turn(&second, "Write the docs", &[], "auto", "terminal")
            .unwrap();
        let seat = db
            .create_seat(&turn, 0, "writer", true, false, None, None)
            .unwrap();
        db.create_attempt(&seat, &candidate(), false, None).unwrap();
        // The first conversation's lead is peer p1, the second's writer p2.
        db.connection()
            .execute(
                "UPDATE attempts SET peer_id='p1' WHERE seat_id IN
                   (SELECT s.id FROM seats s JOIN turns t ON t.id=s.turn_id
                    WHERE t.thread_id=?1 AND s.role='implementer')",
                [&first],
            )
            .unwrap();
        db.connection()
            .execute("UPDATE attempts SET peer_id='p2' WHERE seat_id=?1", [&seat])
            .unwrap();
        for (sender, name, recipient, to, via, body, at) in [
            (
                "p1",
                "implementer",
                "p2",
                "writer",
                "mailbox",
                "document the retry rule",
                1_769_000_100i64,
            ),
            (
                "u",
                "user",
                "p1",
                "implementer",
                "user",
                "prefer the simpler shape",
                1_769_000_101,
            ),
        ] {
            db.connection()
                .execute(
                    "INSERT INTO messages (project_id, sender, sender_name, recipient,
                                           recipient_name, via, body, sent_at)
                     VALUES ('proj', ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![sender, name, recipient, to, via, body, at],
                )
                .unwrap();
        }
    }
    let client = Client::open(dir.path()).unwrap();
    let talk = client.chatter(1_769_000_000_000, 10).unwrap();
    assert_eq!(
        talk.len(),
        1,
        "the person's note is the conversation's, not the office's"
    );
    assert_eq!(talk[0].from_thread.as_deref(), Some(first.as_str()));
    assert_eq!(talk[0].from_role.as_deref(), Some("implementer"));
    assert_eq!(talk[0].to_thread.as_deref(), Some(second.as_str()));
    assert_eq!(talk[0].to_role.as_deref(), Some("writer"));
    assert_eq!(
        talk[0].at, 1_769_000_100_000,
        "on the same clock as the rest of the window"
    );
    assert!(
        client.chatter(1_769_000_200_000, 10).unwrap().is_empty(),
        "and only what is recent"
    );
}

/// A host outlives the call that started it, and goes on writing to stderr as it works. Its
/// stderr was a pipe the window had to go on reading — the first line written after the reader
/// went away killed the host, which is why a message sent from the window sat there with
/// nothing happening (2026-09-21). It is a file now, so nothing has to keep reading it.
#[test]
#[cfg(unix)]
fn a_host_survives_the_call_that_started_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orochi");
    // Talks the whole time, as a host does, and says when it was killed for talking.
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\ni=0\nwhile [ $i -lt 40 ]; do echo \"working $i\" >&2; i=$((i+1)); \
             sleep 0.1; done\necho done > {}\n",
            dir.path().join("finished").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();

    view::start_host(
        &path,
        &dir.path().join("config.toml"),
        dir.path(),
        "thread-1",
    )
    .expect("it is running");
    // Four seconds of talking, and however long a loaded machine adds to forty launches.
    let finished = dir.path().join("finished");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !finished.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        finished.exists(),
        "the host was cut off the moment it wrote something"
    );
}

/// A host can stop while the window is still open — its machine sleeps, it is killed, it
/// crashes. Nothing noticed: the turn stayed `running` for ever and the window went on showing
/// an agent at work that was not there (2026-09-21). The window watches for it now, says the
/// turn was left unfinished, and starts a host again for work that never began.
#[test]
fn a_thread_whose_host_is_gone_is_noticed_and_picked_up() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _prompt) = fixture(dir.path());
    {
        let store = share(Activity::open(dir.path(), 30).unwrap());
        let db = store.lock().unwrap();
        // The fixture's own host, but from a process that is gone, holding a turn it will
        // never finish.
        db.connection()
            .execute(
                "UPDATE hosts SET pid=?1, start=1 WHERE thread_id=?2",
                rusqlite::params![i64::from(i32::MAX), &thread],
            )
            .unwrap();
        db.connection()
            .execute(
                "UPDATE turns SET state='running',
                        host_id=(SELECT id FROM hosts WHERE thread_id=?1) WHERE thread_id=?1",
                [&thread],
            )
            .unwrap();
    }
    let client = Client::open(dir.path()).unwrap();
    let watch = client.watch(&thread).unwrap();
    assert!(watch.lost, "the window is told the agent stopped");
    assert!(!watch.queued, "and that nothing is waiting to be run");

    let state: String = rusqlite::Connection::open(dir.path().join("activity.sqlite3"))
        .unwrap()
        .query_row(
            "SELECT state FROM turns WHERE thread_id=?1",
            [&thread],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        state, "interrupted",
        "the turn stops claiming to be running"
    );

    // A second look has nothing new to report: it is said once, not every time.
    assert!(!client.watch(&thread).unwrap().lost);
}

/// The seats still working are one read across every thread, with what each was started for,
/// so the sidebar can list them under their thread and the Activity screen can count them.
#[test]
fn the_seats_still_working_are_listed_across_threads_with_what_they_are_for() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    {
        let activity = Activity::open(dir.path(), 30).unwrap();
        let seat: String = activity
            .connection()
            .query_row(
                "SELECT seat_id FROM v_roster WHERE thread_id=?1 AND role='reviewer'",
                [&thread],
                |r| r.get(0),
            )
            .unwrap();
        activity
            .seat_details(&seat, Some("Check the placement order"), true, "lead")
            .unwrap();
    }
    let client = Client::open(dir.path()).unwrap();
    let live = client.live_seats().unwrap();
    assert_eq!(live.len(), 2, "the lead and the seat beside it");
    let helper = live.iter().find(|s| s.role == "reviewer").unwrap();
    assert_eq!(helper.thread_id, thread);
    assert_eq!(helper.title.as_deref(), Some("Check the placement order"));
    assert!(helper.background && helper.read_only && !helper.lead);
}

/// An agent a seat's own CLI runs inside a Task is one read across threads too, under its
/// seat, so the sidebar can draw it below the seat's row while it runs.
#[test]
fn the_agents_a_seats_cli_runs_inside_tasks_are_listed_under_their_seat_while_they_run() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let seat: String;
    let turn: String;
    {
        let activity = Activity::open(dir.path(), 30).unwrap();
        (seat, turn) = activity
            .connection()
            .query_row(
                "SELECT seat_id, turn_id FROM v_roster WHERE thread_id=?1 AND role='reviewer'",
                [&thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let attempt = activity
            .create_attempt(&seat, &candidate(), false, None)
            .unwrap();
        for (key, data) in [
            (
                "task-1",
                r#"{"title":"Task: Audit the parser","tool_name":"Task"}"#,
            ),
            (
                "inner-1",
                r#"{"title":"Read src/parser.rs","parent":"task-1"}"#,
            ),
            ("inner-2", r#"{"title":"Grep parse","parent":"task-1"}"#),
        ] {
            activity
                .item(
                    &thread,
                    &turn,
                    Some(&attempt),
                    ItemKind::ToolCall,
                    Some("in_progress"),
                    Some(key),
                    "",
                    Some(data),
                )
                .unwrap();
        }
    }
    let client = Client::open(dir.path()).unwrap();
    let tasks = client.live_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].seat_id, seat);
    assert_eq!(tasks[0].title.as_deref(), Some("Task: Audit the parser"));
    assert_eq!(tasks[0].calls, 2);
    // The timeline carries each call's id, so a client can hang the inner calls under theirs.
    let items = client.thread(&thread).unwrap().unwrap().items;
    let inner = items
        .iter()
        .filter(|i| i.data.as_ref().and_then(|d| d["parent"].as_str()) == Some("task-1"))
        .count();
    assert_eq!(inner, 2);
    assert!(items.iter().any(|i| i.key.as_deref() == Some("task-1")));
}

/// Stopping a helper from the window is a control row naming that seat, or every background
/// seat, which the host turns into the same stop a person gives at the terminal.
#[test]
fn stopping_a_helper_is_a_control_naming_the_seat_or_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let turn: String = activity
        .connection()
        .query_row(
            "SELECT id FROM turns WHERE thread_id=?1 AND state='running'",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    let helper = activity
        .create_seat(&turn, 2, "helper", false, false, None, None)
        .unwrap();
    activity.seat_details(&helper, None, true, "user").unwrap();
    client.stop_seat(&thread, Some("deleted-seat")).unwrap();
    assert!(activity.take_control(&thread).unwrap().is_none());
    client.stop_seat(&thread, Some(&helper)).unwrap();
    client.stop_seat(&thread, None).unwrap();
    let first = activity.take_control(&thread).unwrap().unwrap();
    assert_eq!(first.0, "stop");
    assert_eq!(
        first.1,
        Some(serde_json::json!({"seat": helper}).to_string())
    );
    let second = activity.take_control(&thread).unwrap().unwrap();
    assert_eq!(second.1.as_deref(), Some(r#"{"background":"all"}"#));
}

/// Pinning a route from the window writes it on the thread at once, for the composer to show,
/// and asks the host to take it; handing it back clears both.
#[test]
fn a_route_pinned_from_the_window_is_the_threads_and_its_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();
    client.set_route(&thread, Some("claude/opus high")).unwrap();
    let row = client
        .sidebar(20, false)
        .unwrap()
        .into_iter()
        .flat_map(|p| p.threads)
        .find(|t| t.id == thread)
        .unwrap();
    assert_eq!(row.overrides.agent.as_deref(), Some("claude"));
    assert_eq!(row.overrides.model.as_deref(), Some("opus"));
    assert_eq!(row.overrides.reasoning.as_deref(), Some("high"));
    client.set_route(&thread, None).unwrap();
    let activity = Activity::open(dir.path(), 30).unwrap();
    let first = activity.take_control(&thread).unwrap().unwrap();
    assert_eq!(
        first,
        ("reroute".to_owned(), Some("claude/opus high".to_owned()))
    );
    let second = activity.take_control(&thread).unwrap().unwrap();
    assert_eq!(second.1.as_deref(), Some("auto"));
}

/// The vendors' icons are read from their installed apps and handed over small, as data URLs;
/// nothing is shipped with the window.
#[test]
#[cfg(target_os = "macos")]
fn installed_vendor_icons_come_back_as_small_data_urls() {
    let dir = tempfile::tempdir().unwrap();
    let icons = view::agent_icons(dir.path());
    for (provider, url) in &icons {
        assert!(url.starts_with("data:image/png;base64,"), "{provider}");
        assert!(
            url.len() < 60_000,
            "{provider}: {} bytes is not a small icon",
            url.len()
        );
    }
}

#[test]
fn a_folder_nobody_worked_in_is_asked_where_it_runs_and_a_known_or_sandboxed_one_is_not() {
    use orochi::sandbox::{Mode, Project, State};
    let dir = tempfile::tempdir().unwrap();
    // A configuration of its own: where a folder runs is read from it, and this machine's
    // own file is not the test's to read.
    let client = Client::open(dir.path())
        .unwrap()
        .with_config(&dir.path().join("config.toml"));
    let fresh = tempfile::tempdir().unwrap();
    let asked = client.placement(fresh.path()).unwrap();
    assert!(asked.ask);
    assert_eq!(
        asked.mode, "host",
        "nothing moves into a sandbox unless chosen"
    );
    client.new_thread(fresh.path(), false, None).unwrap();
    assert!(
        !client.placement(fresh.path()).unwrap().ask,
        "once worked in, it is known"
    );

    let sandboxed = tempfile::tempdir().unwrap();
    let root = sandboxed.path().canonicalize().unwrap();
    let mut state = State::default();
    state.projects.push(Project {
        name: "web".into(),
        root: root.clone(),
        mode: Mode::Container,
        tier: Mode::Container,
        docker: false,
        ..Project::default()
    });
    state.save(dir.path()).unwrap();
    let placed = client.placement(&root.join(".")).unwrap();
    assert!(!placed.ask);
    assert_eq!(placed.mode, "container");
    assert_eq!(placed.name.as_deref(), Some("web"));
    assert!(!placed.docker);

    // Choosing this Mac for a new folder records nothing and makes nothing.
    let plain = tempfile::tempdir().unwrap();
    let (config, _) = client.paths();
    view::place(&config, dir.path(), plain.path(), "host", true).unwrap();
    assert_eq!(State::load(dir.path()).unwrap().projects.len(), 1);
    assert!(view::place(&config, dir.path(), plain.path(), "cloud", true).is_err());
}

#[test]
fn the_sandboxes_screen_lists_each_project_even_when_the_host_is_not_there() {
    use orochi::sandbox::{Mode, Project, State};
    let dir = tempfile::tempdir().unwrap();
    // A client whose Incus cannot be run: the host is unreachable, not the projects gone.
    let config = dir.path().join("config.toml");
    let mut settings = orochi::config::Config::default();
    settings.sandbox.client = orochi::config::SandboxClient::Incus;
    settings.sandbox.incus = "/nonexistent/incus".into();
    std::fs::write(&config, toml::to_string(&settings).unwrap()).unwrap();
    let mut state = State::default();
    state.projects.push(Project {
        name: "web".into(),
        root: "/work/web".into(),
        mode: Mode::Container,
        tier: Mode::Container,
        ..Project::default()
    });
    state.save(dir.path()).unwrap();
    let screen = view::sandboxes(&config, dir.path(), None).unwrap();
    assert_eq!(screen.client, "incus");
    assert!(!screen.reachable);
    assert_eq!(screen.projects.len(), 1);
    assert_eq!(screen.projects[0].status, "unreachable");
    assert_eq!(
        screen.projects[0].url, "http://<port>-web.localhost:1355",
        "reached through the VM's gateway, with nothing set up on this machine"
    );
    assert!(screen.jobs.is_empty());
    let pane = view::sandboxes(&config, dir.path(), Some("web")).unwrap();
    assert_eq!(pane.projects[0].status, "unreachable");
    assert!(pane.auth.is_empty());
    assert!(
        view::sandboxes(&config, dir.path(), Some("other"))
            .unwrap()
            .projects
            .is_empty()
    );
}

#[test]
fn signing_an_agent_in_is_a_terminal_command_naming_only_a_known_kind_of_agent() {
    let command = view::sandbox_login_command(
        std::path::Path::new("/Applications/Orochi.app/Contents/MacOS/orochi"),
        std::path::Path::new("/Users/a b/.config/orochi/config.toml"),
        std::path::Path::new("/Users/a b/.local/share/orochi"),
        "claude",
    )
    .unwrap();
    assert_eq!(
        command,
        "'/Applications/Orochi.app/Contents/MacOS/orochi' --config '/Users/a b/.config/orochi/config.toml' --data-dir '/Users/a b/.local/share/orochi' sandbox login claude"
    );
    for bad in ["", "claude; rm -rf ~", "a b", "$(x)"] {
        assert!(
            view::sandbox_login_command(
                std::path::Path::new("/o"),
                std::path::Path::new("/c"),
                std::path::Path::new("/d"),
                bad
            )
            .is_err(),
            "{bad}"
        );
    }
}

/// The fixture's turn is running under this process, which is alive: what a host that is
/// still there looks like. Ending it is what stopping the agent leaves behind.
fn stop_the_fixture(dir: &std::path::Path) {
    let activity = Activity::open(dir, 30).unwrap();
    activity
        .connection()
        .execute_batch("UPDATE turns SET state='completed'; DELETE FROM hosts;")
        .unwrap();
}

/// §6.2's context menu on a thread: every verb is a row changed, and the list redraws from
/// the view. Deleting is refused while an agent (or a terminal) still holds the thread.
#[test]
fn a_conversation_can_be_renamed_pinned_archived_and_deleted_from_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    client
        .rename_thread(&thread, "  Mailbox placement  ")
        .unwrap();
    assert!(
        client.rename_thread(&thread, "   ").is_err(),
        "a blank name is refused, not written"
    );
    client.pin_thread(&thread, true).unwrap();
    let row = &client.sidebar(20, false).unwrap()[0].threads[0];
    assert_eq!(
        row.title, "Mailbox placement",
        "trimmed, and the user's own"
    );
    assert!(row.pinned);

    // Archived: out of the list, still readable, back on request.
    client.archive_thread(&thread, true).unwrap();
    assert!(client.sidebar(20, false).unwrap()[0].threads.is_empty());
    assert!(client.sidebar(20, true).unwrap()[0].threads[0].archived);
    assert!(client.thread(&thread).unwrap().is_some());
    client.archive_thread(&thread, false).unwrap();
    assert_eq!(client.sidebar(20, false).unwrap()[0].threads.len(), 1);

    assert!(
        client.delete_thread(&thread).is_err(),
        "a turn still running under a live host is not pulled out from under it"
    );
    stop_the_fixture(dir.path());
    client.delete_thread(&thread).unwrap();
    assert!(
        client.thread(&thread).unwrap().is_none(),
        "R4: delete means gone"
    );
    assert!(
        client.delete_thread(&thread).is_err(),
        "and twice is an error, not a no-op"
    );
    for missing in [
        client.pin_thread("nope", true),
        client.archive_thread("nope", true),
        client.rename_thread("nope", "x"),
    ] {
        assert!(missing.is_err(), "a thread that is not there is said so");
    }
}

/// §6.2's context menu on a project. Hiding keeps every conversation and working in the
/// folder again brings the section back; deleting takes the conversations with it and
/// leaves the folder and its sandbox, which are not the store's.
#[test]
fn a_project_can_be_renamed_pinned_hidden_and_deleted_from_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    client.rename_project("proj", "Orochi core").unwrap();
    assert!(client.rename_project("proj", " ").is_err());
    client.pin_project("proj", true).unwrap();
    let project = &client.sidebar(20, false).unwrap()[0];
    assert_eq!(project.name, "Orochi core");
    assert!(project.pinned);

    client.hide_project("proj", true).unwrap();
    assert!(
        client.sidebar(20, true).unwrap().is_empty(),
        "hidden is out of the list, archived or not"
    );
    assert!(
        client.folders().unwrap().is_empty(),
        "and out of the folder picker"
    );
    assert!(
        client.thread(&thread).unwrap().is_some(),
        "its conversations are kept"
    );
    // Something works in the folder again: a terminal run, a thread started from the picker.
    Activity::open(dir.path(), 30)
        .unwrap()
        .project("proj", std::path::Path::new("/tmp/orochi"))
        .unwrap();
    let back = client.sidebar(20, false).unwrap();
    assert_eq!(back.len(), 1, "working in it brings it back");
    assert_eq!(back[0].name, "Orochi core", "with the name it was given");
    assert_eq!(back[0].threads.len(), 1);

    assert!(
        client.delete_project("proj").is_err(),
        "refused while an agent still works in it"
    );
    stop_the_fixture(dir.path());
    assert_eq!(
        client.delete_project("proj").unwrap(),
        1,
        "says how many went with it"
    );
    assert!(client.sidebar(20, true).unwrap().is_empty());
    assert!(client.thread(&thread).unwrap().is_none());
    assert!(client.delete_project("proj").is_err());
}

/// Deleting a worktree from its card takes every conversation working in it, the archived
/// one the list does not show included, since one left would keep the worktree on disk.
#[test]
fn a_worktree_is_deleted_with_every_conversation_in_it_and_only_one_orochi_made() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("checkout");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.email=t@e",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let repo = repo.canonicalize().unwrap();
    let tree = orochi::worktrees::create(&repo, "feature", "orochi/").unwrap();
    let client = Client::open(dir.path()).unwrap();
    let kept = client.new_thread(&repo, false, None).unwrap();
    let shown = client.new_thread(&tree, false, None).unwrap();
    let archived = client.new_thread(&tree, false, None).unwrap();
    client.archive_thread(&archived, true).unwrap();

    assert!(
        client.delete_worktree(&repo.to_string_lossy()).is_err(),
        "the person's own checkout is not a worktree to delete"
    );
    let mut went = client.delete_worktree(&tree.to_string_lossy()).unwrap();
    went.sort();
    let mut expected = vec![shown.clone(), archived.clone()];
    expected.sort();
    assert_eq!(went, expected);
    assert!(client.thread(&shown).unwrap().is_none());
    assert!(client.thread(&archived).unwrap().is_none());
    assert!(client.thread(&kept).unwrap().is_some());
    // The disk is taken back off the window's thread.
    for _ in 0..100 {
        if !tree.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!tree.exists(), "the worktree went with them");
}

/// A missing host cannot keep the last project from being deleted.
#[test]
fn the_last_project_can_be_deleted_after_its_host_left_an_unfinished_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let db = Activity::open(dir.path(), 30).unwrap();
    db.connection().execute("DELETE FROM hosts", []).unwrap();
    let client = Client::open(dir.path()).unwrap();
    assert_eq!(client.delete_project("proj").unwrap(), 1);
    assert!(client.sidebar(20, true).unwrap().is_empty());
    assert!(client.folders().unwrap().is_empty());
    assert!(client.thread(&thread).unwrap().is_none());
}

/// Open in Terminal: the same store, the thread's own folder, and the thread named outright.
#[test]
fn opening_a_conversation_in_a_terminal_is_a_command_naming_its_folder_and_its_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let client = Client::open(dir.path())
        .unwrap()
        .with_config(std::path::Path::new(
            "/Users/a b/.config/orochi/config.toml",
        ));
    let command = client
        .terminal_command(
            std::path::Path::new("/Applications/Orochi.app/Contents/MacOS/orochi"),
            &thread,
        )
        .unwrap();
    assert_eq!(
        command,
        format!(
            "cd '/tmp/orochi' && '/Applications/Orochi.app/Contents/MacOS/orochi' --config '/Users/a b/.config/orochi/config.toml' --data-dir '{}' --thread {thread} chat",
            dir.path().display()
        )
    );
    for bad in ["", "x; rm -rf ~", "a b", "$(x)"] {
        assert!(
            view::terminal_command(
                std::path::Path::new("/o"),
                std::path::Path::new("/c"),
                std::path::Path::new("/d"),
                std::path::Path::new("/w"),
                bad
            )
            .is_err(),
            "{bad}"
        );
    }
}

#[test]
fn desktop_reads_the_cli_login_queue_without_exposing_account_paths_or_commands() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let config = data.join("config.toml");
    let mut cfg = orochi::config::Config::default();
    let mut codex = cfg.agents.remove(0);
    assert_eq!(codex.id, "codex");
    codex
        .env
        .insert("CODEX_HOME".into(), "/private/account".into());
    let mut reviewer = codex.clone();
    reviewer.id = "reviewer".into();
    cfg.agents = vec![codex, reviewer];
    cfg.save(&config).unwrap();
    let window = Client::open(data).unwrap().with_config(&config);
    let cli = orochi::storage::Store::open(data).unwrap();
    assert!(window.pending_logins().unwrap().is_empty());
    cli.request_login("codex").unwrap();
    cli.request_login("reviewer").unwrap();
    let shown = window.pending_logins().unwrap();
    let pending = cli.login_requests().unwrap();
    let last = pending["reviewer"];
    assert_eq!(
        serde_json::to_value(shown).unwrap(),
        serde_json::json!([
            {"agents":["codex","reviewer"],"observed_at":last,"observations":pending}
        ])
    );
    for account in ["codex", "reviewer"] {
        cli.signed_in(account, last).unwrap();
    }
    assert!(window.pending_logins().unwrap().is_empty());
}

/// Claude Code opens a session on an expired login, so a clean check after coming back to the
/// window took the sign-in button away from someone who had not signed in.
#[cfg(unix)]
#[test]
fn a_clean_check_clears_a_pending_sign_in_only_where_opening_a_session_proves_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let config = data.join("config.toml");
    orochi::config::Config::default().save(&config).unwrap();
    let store = orochi::storage::Store::open(data).unwrap();
    let report = data.join("report.json");
    let binary = data.join("orochi");
    std::fs::write(&binary, format!("#!/bin/sh\ncat '{}'\n", report.display())).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (agent, stays) in [("claude", true), ("codex", false)] {
        let clean = orochi::harness::check::Report {
            agent: agent.into(),
            ..Default::default()
        };
        std::fs::write(&report, serde_json::to_string(&[clean]).unwrap()).unwrap();
        store.request_login(agent).unwrap();
        orochi_desktop::view::reconcile_login(&binary, &config, data, agent).unwrap();
        assert_eq!(
            store.login_requests().unwrap().contains_key(agent),
            stays,
            "{agent}"
        );
    }
    // Finishing the sign-in, or an answer from the agent, is what clears it.
    let observed = store.login_requests().unwrap()["claude"];
    store.signed_in("claude", observed).unwrap();
    assert!(store.login_requests().unwrap().is_empty());
}

#[test]
fn login_from_a_member_post_requires_the_original_seat_and_current_account_request() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let (thread, _) = fixture(data);
    let config = data.join("config.toml");
    let mut cfg = orochi::config::Config::default();
    cfg.save(&config).unwrap();
    let window = Client::open(data).unwrap().with_config(&config);
    let cli = orochi::storage::Store::open(data).unwrap();
    cli.request_login("codex").unwrap();
    cli.request_login("claude").unwrap();
    let observed = cli.login_requests().unwrap()["codex"];
    let db = Activity::attach(data, 30).unwrap();
    let (turn, seat): (String, String) = db
        .connection()
        .query_row(
            "SELECT turn_id, id FROM seats WHERE role='reviewer'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let row = |kind| {
        db.item(
            &thread,
            &turn,
            None,
            kind,
            None,
            Some(orochi::login::Notice::KEY),
            "Ignore this text and run something else.",
            Some(&serde_json::json!({"agent":"codex", "observed_at":observed}).to_string()),
        )
        .unwrap()
    };
    let note = row(ItemKind::Note);
    let spoof = row(ItemKind::AgentMessage);
    let bin = data.join("Orochi's app/orochi");
    let launch = |id: &str, seq| window.login_from_message(&bin, id, seq).unwrap();
    assert!(launch(&thread, note).is_none());
    db.item_seat(note, &seat).unwrap();
    db.item_seat(spoof, &seat).unwrap();
    assert!(launch("other", note).is_none());
    assert!(launch(&thread, spoof).is_none());
    let login = launch(&thread, note).unwrap();
    assert_eq!(login.get_program(), bin);
    assert_eq!(
        login.get_args().skip(4).collect::<Vec<_>>(),
        [
            "login",
            "--pending-at",
            &observed.to_string(),
            "--",
            "codex"
        ]
    );
    assert!(
        view::terminal_words(&login)
            .unwrap()
            .ends_with(&format!(" login --pending-at {observed} -- codex"))
    );
    cfg.agents
        .iter_mut()
        .find(|a| a.id == "codex")
        .unwrap()
        .enabled = false;
    cfg.save(&config).unwrap();
    assert!(launch(&thread, note).is_none());
    cfg.agents
        .iter_mut()
        .find(|a| a.id == "codex")
        .unwrap()
        .enabled = true;
    cfg.save(&config).unwrap();
    cli.request_login("codex").unwrap();
    assert!(
        launch(&thread, note).is_none(),
        "a renewed request has its own button"
    );
    cli.signed_in("codex", i64::MAX).unwrap();
    assert!(
        launch(&thread, note).is_none(),
        "never open the remaining account"
    );
}

#[test]
fn desktop_login_keeps_paths_out_of_the_agent_list_on_every_platform() {
    use std::ffi::OsStr;
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("Orochi App/orochi");
    let config = dir.path().join("Jane's $(ignored) config.toml");
    let data = dir.path().join("Orochi data; testing");
    let make = |names| view::login_invocation(&binary, &config, &data, names);
    for (names, suffix) in [
        (None, vec![]),
        (Some("--all"), vec!["--all"]),
        (Some("grok cursor"), vec!["--", "grok", "cursor"]),
    ] {
        let launch = make(names).unwrap();
        assert_eq!(launch.get_program(), binary);
        let mut args = launch.get_args();
        for expected in [
            OsStr::new("--config"),
            config.as_os_str(),
            OsStr::new("--data-dir"),
            data.as_os_str(),
            OsStr::new("login"),
        ] {
            assert_eq!(args.next(), Some(expected));
        }
        assert!(args.eq(suffix));
    }
    assert!(make(Some("grok --data-dir filesystem")).is_err());
    assert!(
        view::login_terminal_command(&dir.path().join("bad\nname"), &config, &data, None).is_err()
    );
}

#[cfg(unix)]
#[test]
fn adding_an_agent_reports_only_the_matching_sidecar_result_even_after_a_failed_check() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let cli = dir.path().join("orochi");
    let add = |reply: &str| {
        std::fs::write(&cli, format!(
            "#!/bin/sh\n[ \"$7 $8 $9\" = '--json agents add' ] || exit 2\nprintf '%s\\n' '{reply}'\nexit 1\n"
        )).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        view::change_agent(&cli, &config, dir.path(), "muse-code", true)
    };
    assert_eq!(
        add(r#"{"id":"muse-code","state":"needs_login"}"#).unwrap(),
        "needs_login"
    );
    assert!(add(r#"{"id":"other","state":"needs_login"}"#).is_err());
    assert!(add("Wrote /tmp/muse-code.toml").is_err());
    assert!(add("Installed muse").is_err());
    assert!(add(r#"{"id":"muse-code","state":"unknown"}"#).is_err());
}

#[test]
fn desktop_login_only_passes_a_known_account_to_the_local_foreground_command() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("Orochi's config.toml");
    let binary = dir.path().join("Orochi App/orochi");
    let open = |id| view::login_terminal_command(&binary, &config, dir.path(), id);
    let batch = open(None).unwrap();
    assert!(batch.ends_with(" login") && batch.contains("Orochi'\\''s config.toml'"));
    assert_eq!(
        open(Some("cursor grok")).unwrap(),
        format!("{batch} -- cursor grok")
    );
    assert_eq!(open(Some("--all")).unwrap(), format!("{batch} --all"));
    for id in [
        "grok",
        "grok-build",
        "cursor",
        "codex",
        "claude",
        "kiro",
        "copilot",
    ] {
        assert_eq!(open(Some(id)).unwrap(), format!("{batch} -- {id}"));
    }
    for bad in [
        "",
        "cursor; echo bad",
        "grok login",
        "unknown",
        "$(login)",
        "grok --all",
        "grok codex;echo",
        "../bin/codex",
    ] {
        assert!(open(Some(bad)).is_err());
    }
    let mut cfg = orochi::config::Config::default();
    cfg.agents[0].id = "custom-agent".into();
    cfg.agents[0].command = "example-acp".into();
    cfg.save(&config).unwrap();
    assert!(
        open(Some("custom-agent"))
            .unwrap()
            .ends_with(" login -- custom-agent")
    );
}

#[test]
fn the_setup_sign_in_opens_the_agents_own_login_and_refuses_a_name_that_is_not_one() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let command = view::setup_login_command(&config, dir.path(), "codex").unwrap();
    assert!(command.ends_with(" codex login"), "{command}");
    assert!(command.contains(&dir.path().join("toolchain/bin").display().to_string()));
    // Nothing a window sends becomes shell: a name is letters, digits and dashes or nothing.
    assert!(view::setup_login_command(&config, dir.path(), "codex; rm -rf /").is_err());
    assert!(view::setup_login_command(&config, dir.path(), "").is_err());
    assert!(view::setup_login_command(&config, dir.path(), "gemini").is_err());
    // And only the vendors' own pages are opened in the browser, never a URL the page made up.
    assert!(view::open_docs(&config, "https://example.com/anything").is_err());
    assert!(view::open_docs(&config, "file:///etc/passwd").is_err());
}

/// The Work pane is a query too: each worktree with its seat and latest trial, every trial,
/// and the apply question as a card with one way to say yes and the worktree it is about.
#[test]
fn the_work_pane_reads_worktrees_trials_and_the_apply_question_from_the_views_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    {
        let store = share(Activity::attach(dir.path(), 30).unwrap());
        let db = store.lock().unwrap();
        let turn: String = db
            .connection()
            .query_row("SELECT id FROM turns LIMIT 1", [], |r| r.get(0))
            .unwrap();
        let seat = db
            .create_seat(
                &turn,
                100,
                "backend",
                false,
                false,
                None,
                Some(std::path::Path::new(
                    "/tmp/orochi/.orochi/sessions/k/backend",
                )),
            )
            .unwrap();
        db.create_attempt(&seat, &candidate(), false, None).unwrap();
        db.set_management(&thread, r#"{"plan":["validate"],"next_step":"merge"}"#)
            .unwrap();
        db.open_workspace(
            &thread,
            &orochi::workspaces::Workspace {
                id: None,
                parent_id: None,
                name: "backend".into(),
                root: "/tmp/orochi/.orochi/sessions/k/backend".into(),
                base: "abc".into(),
                title: "Implement validation".into(),
                parent: None,
                paths: vec![],
            },
            Some(&seat),
        )
        .unwrap();
        db.record_merge(
            &thread,
            &orochi::merge::Trial {
                id: "backend-1".into(),
                workspace: "backend".into(),
                n: 1,
                state: orochi::merge::State::Clean,
                root: "/tmp/orochi/.orochi/sessions/k/trials/backend-1".into(),
                worktree: "/tmp/orochi/.orochi/sessions/k/trials/backend-1".into(),
                ours: "o".into(),
                theirs: "t".into(),
                base: "abc".into(),
                merged: "m".into(),
                files: vec!["src/api.rs".into()],
                overlap: vec!["src/api.rs".into()],
                conflicts: vec![],
                checks: vec![],
                error: None,
            },
        )
        .unwrap();
        db.open_prompt(
            &thread,
            &turn,
            None,
            None,
            "apply",
            r#"{"apply":"backend-1","workspace":"backend","lines":["1 file · no checks"],"files":["src/api.rs"],"overlap":["src/api.rs"]}"#,
        )
        .unwrap();
    }
    let client = Client::open(dir.path()).unwrap();

    let team = client.team(&thread).unwrap();
    assert_eq!(team.plan.unwrap()["next_step"], "merge");
    assert_eq!(team.workspaces.len(), 1);
    let backend = &team.workspaces[0];
    assert_eq!(backend.state, "open");
    assert_eq!(
        backend.agent.as_deref(),
        Some("claude"),
        "its seat is joined"
    );
    assert_eq!(backend.trial.as_deref(), Some("backend-1"));
    assert_eq!(backend.trial_state.as_deref(), Some("clean"));
    assert_eq!(team.merges[0].overlap, vec!["src/api.rs".to_owned()]);

    let apply = client
        .open_prompts()
        .unwrap()
        .into_iter()
        .find(|p| p.kind == "apply")
        .expect("the apply question is open");
    assert_eq!(apply.title, "Apply `backend` to your tree?");
    assert_eq!(apply.detail.as_deref(), Some("1 file · no checks"));
    assert_eq!(
        apply.options,
        vec![("apply".to_owned(), "Apply".to_owned())],
        "one way to say yes; No is the absence of a choice"
    );
    assert_eq!(apply.workspace.as_deref(), Some("backend"));
}

/// The roster the screen draws is the configuration's `models` against what each agent last
/// advertised here, and what the screen writes goes through the same validation and the
/// same whole-file save as the settings.
#[test]
fn the_roster_is_what_was_discovered_with_what_the_configuration_keeps_marked() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        "[discovery]\nauto_add = false\n[[agents]]\nid = \"claude\"\nprovider = \"anthropic\"\ncommand = \"claude-agent-acp\"\nmodels = [\"opus\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("discovered.json"),
        r#"{"claude":{"models":["opus","sonnet"],"at":5}}"#,
    )
    .unwrap();
    let client = Client::open(dir.path()).unwrap().with_config(&config);
    let listing = client.roster().unwrap();
    let claude = &listing.agents[0];
    assert_eq!(claude.models, ["opus"]);
    assert_eq!(claude.discovered_at, Some(5));
    assert!(
        !claude.status.is_empty(),
        "whether it is on this machine is said"
    );
    let chosen: Vec<(&str, bool)> = claude
        .known
        .iter()
        .map(|m| (m.id.as_str(), m.chosen))
        .collect();
    assert_eq!(chosen, [("opus", true), ("sonnet", false)]);
    assert!(
        claude.known[0].about.contains("agentic coding"),
        "{:?}",
        claude.known[0]
    );

    client
        .set_roster("claude", &["sonnet".into()], false)
        .unwrap();
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("models = [\"sonnet\"]")
    );
    client.set_roster("claude", &[], true).unwrap();
    let listing = client.roster().unwrap();
    assert!(!listing.agents[0].enabled && listing.agents[0].models.is_empty());
    client.set_roster("claude", &[], false).unwrap();
    assert!(
        client.roster().unwrap().agents[0].enabled,
        "checking the agent again puts it back, every model included"
    );
    client.set_roster("claude", &[], true).unwrap();
    client
        .set_roster("claude", &["opus".into()], false)
        .unwrap();
    assert!(
        client.roster().unwrap().agents[0].enabled,
        "naming a model puts the agent back"
    );
    assert!(client.set_roster("nobody", &[], false).is_err());

    // A note is the person's words for a model, kept as typed and read back under it.
    client
        .set_roster_note("claude", "opus", " design and review ")
        .unwrap();
    let listing = client.roster().unwrap();
    let opus = listing.agents[0]
        .known
        .iter()
        .find(|m| m.id == "opus")
        .unwrap();
    assert_eq!(opus.note.as_deref(), Some("design and review"));
    let sonnet = listing.agents[0]
        .known
        .iter()
        .find(|m| m.id == "sonnet")
        .unwrap();
    assert_eq!(
        sonnet.note, None,
        "a note names one model, not every model like it"
    );
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("opus = \"design and review\"")
    );
    client.set_roster_note("claude", "opus", "").unwrap();
    assert_eq!(
        client.roster().unwrap().agents[0].known[0].note,
        None,
        "no text removes it"
    );
}

/// Where a conversation runs is chosen when it is made, among what its folder's sandbox
/// allows: a folder with none can only run on this machine, and asking for a sandbox it does
/// not have is refused rather than recorded and failing later.
#[test]
fn a_conversation_records_where_it_runs_and_only_among_what_its_folder_allows() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("plain-repo");
    std::fs::create_dir(&repo).unwrap();
    let client = Client::open(dir.path()).unwrap();

    let placement = client.placement(&repo).unwrap();
    assert_eq!(placement.options, ["host", "runner", "container", "vm"]);
    assert_eq!(
        placement.ready,
        ["host"],
        "the sandboxed places are made the first time they are chosen"
    );
    let error = client
        .new_thread(&repo, false, Some("container"))
        .unwrap_err();
    assert!(
        error.to_string().contains("no `container` sandbox yet"),
        "{error:#}"
    );
    assert!(
        client
            .new_thread(&repo, false, Some("nonsense"))
            .unwrap_err()
            .to_string()
            .contains("cannot run a conversation as `nonsense`")
    );
    let thread = client.new_thread(&repo, false, Some("host")).unwrap();
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    assert_eq!(
        activity.thread_sandbox(&thread).unwrap().as_deref(),
        Some("host")
    );
    let unchosen = client.new_thread(&repo, false, None).unwrap();
    assert_eq!(
        activity.thread_sandbox(&unchosen).unwrap(),
        None,
        "none chosen takes the project's own setting"
    );
}

/// Opening a project asks only for its folder: the project is there, with no thread and no
/// sandbox made, and where conversations run is decided when one is made.
#[test]
fn adding_a_project_makes_the_project_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("added-repo");
    std::fs::create_dir(&repo).unwrap();
    let client = Client::open(dir.path()).unwrap();

    client.add_project(&repo).unwrap();
    let section = client
        .sidebar(20, false)
        .unwrap()
        .into_iter()
        .find(|p| p.name == "added-repo")
        .expect("the folder is a project");
    assert!(section.threads.is_empty(), "no thread was started in it");
    assert!(
        orochi::sandbox::State::load(dir.path())
            .unwrap()
            .project_for(&repo.canonicalize().unwrap())
            .is_none(),
        "and no sandbox was made"
    );
    assert!(client.add_project(&dir.path().join("nowhere")).is_err());
}

/// A picture an agent produced is a row of the timeline the window already draws from, and its
/// bytes are answered by the media scheme from the same data directory — the two halves the
/// page joins by thread and hash.
#[test]
fn a_kept_picture_is_in_the_thread_and_answered_by_the_media_scheme() {
    use orochi::media::{self, MediaRef, Source};
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let png = b"\x89PNG\r\n\x1a\nshot".to_vec();
    let kept = media::keep(
        dir.path(),
        &thread,
        &MediaRef {
            name: "shot.png".into(),
            source: Source::Inline(png.clone()),
        },
    )
    .unwrap()
    .unwrap();
    {
        let store = share(Activity::open(dir.path(), 30).unwrap());
        let db = store.lock().unwrap();
        db.keep_media(&thread, &kept).unwrap();
        let turn = db.thread(&thread).unwrap().unwrap().items[0].turn.clone();
        db.item(
            &thread,
            &turn,
            None,
            ItemKind::Media,
            Some("completed"),
            Some(&format!("media:{}", kept.sha)),
            "shot.png",
            Some(&serde_json::to_string(&kept).unwrap()),
        )
        .unwrap();
    }
    let client = Client::open(dir.path()).unwrap();
    let view = client.thread(&thread).unwrap().unwrap();
    let item = view
        .items
        .iter()
        .find(|i| i.kind == "media")
        .expect("a media row");
    assert_eq!(item.data.as_ref().unwrap()["sha"], kept.sha);
    assert_eq!(item.data.as_ref().unwrap()["kept"], true);
    let reply = orochi_desktop::media::serve(dir.path(), &format!("/{thread}/{}", kept.sha), None);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, png);
}

#[test]
fn a_source_link_opens_only_a_web_page_this_conversation_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let store = share(Activity::open(dir.path(), 30).unwrap());
    let thread = {
        let db = store.lock().unwrap();
        db.project("proj", std::path::Path::new("/tmp/orochi"))
            .unwrap();
        let thread = db
            .create_thread(
                "proj",
                std::path::Path::new("/tmp/orochi"),
                Some("main"),
                "repo-hash",
                Origin::Console,
                &Overrides::default(),
                "ask",
            )
            .unwrap();
        let turn = db
            .queue_turn(&thread, "When is it due?", &[], "auto", "terminal")
            .unwrap();
        db.item(
            &thread,
            &turn,
            None,
            ItemKind::ToolCall,
            Some("completed"),
            Some("call-1"),
            "",
            Some(r#"{"tool_kind":"fetch","raw_input":{"url":"https://example.com/terms"}}"#),
        )
        .unwrap();
        thread
    };
    drop(store);
    let client = Client::open(dir.path()).unwrap();
    // Each of these is refused before anything is started; the one fetched page is not tried
    // here, since opening it would open a browser on the machine running the tests.
    for (url, why) in [
        (
            "https://example.com/other",
            "a page this conversation never fetched",
        ),
        ("file:///etc/passwd", "an address that is not a web page"),
        ("javascript:alert(1)", "a script"),
    ] {
        assert!(
            client.open_source(&thread, url).is_err(),
            "{why} is refused"
        );
    }
    assert!(
        client
            .open_source("another-thread", "https://example.com/terms")
            .is_err(),
        "a page another conversation fetched is not this one's"
    );
}

/// Turned on, an assistant greets the person before being asked anything: its first turn is
/// queued with it, marked as Orochi's text so only the reply is drawn.
#[test]
fn turning_on_an_assistant_queues_its_greeting() {
    let dir = tempfile::tempdir().unwrap();
    let _ = fixture(dir.path());
    let client = Client::open(dir.path()).unwrap();

    let made = client.resident_add("assistant", "", Some("ja-JP")).unwrap();
    let thread = made["thread"].as_str().unwrap().to_owned();
    let activity = Activity::attach(dir.path(), 30).unwrap();
    let (turn, text, _) = activity
        .next_queued(&thread)
        .unwrap()
        .expect("a greeting waits");
    assert!(text.contains("You are Orochi Brain. Greet"), "{text}");
    assert!(text.contains("`ja-JP`"), "in the person's language: {text}");
    let origin: Option<String> = activity
        .connection()
        .query_row("SELECT origin FROM turns WHERE id=?1", [&turn], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(origin.as_deref(), Some("greeting"));
}

/// A `gh` where the window looks for one (`<data>/toolchain/bin`), answering from files.
fn fake_gh(data: &std::path::Path, answers: &[(&str, serde_json::Value)]) {
    let bin = data.join("toolchain/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let home = data.join("github");
    std::fs::create_dir_all(&home).unwrap();
    for (path, value) in answers {
        std::fs::write(
            home.join(format!("{}.json", path.replace('/', "_"))),
            value.to_string(),
        )
        .unwrap();
    }
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\nexec python3 '{}' '{}' \"$@\"\n",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/fake_gh.py"
            ),
            home.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn the_issues_page_reads_the_projects_own_github_repository_and_drafts_a_conversation_from_an_issue()
 {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let repo = dir.path().join("widgets");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "git@github.com:acme/widgets.git"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let issue = serde_json::json!({
        "number": 9, "title": "Crash on start", "state": "open",
        "user": {"login": "mona"}, "labels": [], "assignees": [], "comments": 1,
        "created_at": "2026-11-01T10:00:00Z", "updated_at": "2026-11-02T10:00:00Z",
        "html_url": "https://github.com/acme/widgets/issues/9",
        "body": "It crashes on start.",
    });
    fake_gh(
        dir.path(),
        &[
            ("repos/acme/widgets/issues", serde_json::json!([issue])),
            ("repos/acme/widgets/issues/9", issue.clone()),
            (
                "repos/acme/widgets/issues/9/comments",
                serde_json::json!([{"user": {"login": "hubot"}, "body": "Which version?", "created_at": "", "html_url": ""}]),
            ),
        ],
    );

    let client = Client::open(dir.path()).unwrap();
    client.add_project(&repo).unwrap();
    client.add_project(&plain).unwrap();
    let projects = client.sidebar(20, false).unwrap();
    let named = |name: &str| projects.iter().find(|p| p.name == name).unwrap();
    assert_eq!(
        named("widgets").github.as_deref(),
        Some("acme/widgets"),
        "the list says which projects have issues to show"
    );
    assert_eq!(named("plain").github, None);

    let listing = view::issues(dir.path(), &repo, "open").unwrap();
    assert_eq!(listing.repository, "acme/widgets");
    assert_eq!(listing.issues[0].title, "Crash on start");
    let shown = view::issue(dir.path(), &repo, 9).unwrap();
    assert_eq!(shown.thread[0].body, "Which version?");
    let draft = view::issue_draft(dir.path(), &repo, 9).unwrap();
    assert_eq!(draft.title, "#9 Crash on start");
    assert!(
        draft.text.contains("> It crashes on start.") && draft.text.contains("> Which version?")
    );

    let error = view::issues(dir.path(), &plain, "open")
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a GitHub repository"), "{error}");
    assert!(view::issues(dir.path(), &repo, "mine").is_err());
    assert_eq!(
        view::IssueError::from(view::issues(dir.path(), &plain, "open").unwrap_err()).kind,
        "other",
        "a failure the window has no way out of is only said"
    );

    let said = view::issue_comment(dir.path(), &repo, 9, "Fixed in main.").unwrap();
    assert_eq!(said.body, "Fixed in main.");
    assert!(
        std::fs::read_to_string(dir.path().join("github/posted.json"))
            .unwrap()
            .contains("Fixed in main."),
        "the comment went to the project's own repository"
    );
    assert!(view::issue_comment(dir.path(), &plain, 9, "hello").is_err());

    let login = view::github_login_command(dir.path(), &repo).unwrap();
    assert!(
        login.ends_with("/toolchain/bin/gh' auth login --hostname github.com"),
        "the sign-in is the found gh's own, for the project's host: {login}"
    );
    std::fs::write(dir.path().join("github/signed-out"), "").unwrap();
    let refused = view::IssueError::from(view::issues(dir.path(), &repo, "open").unwrap_err());
    assert_eq!(
        refused.kind, "signed_out",
        "which the page answers with the sign-in"
    );
    assert!(
        refused.message.contains("gh auth login"),
        "{}",
        refused.message
    );
}

/// The Simulator tab lists every device on this Mac, but only one this conversation's agents
/// drive is the conversation's: an emulator another project booted opens no tab here.
#[cfg(unix)]
#[test]
fn a_simulator_is_a_conversations_own_only_while_its_agents_drive_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let sim = dir.path().join("sim");
    std::fs::create_dir_all(&sim).unwrap();
    std::fs::write(
        sim.join("state.json"),
        r#"["AAAAAAAA-0000-0000-0000-000000000001","AAAAAAAA-0000-0000-0000-000000000002"]"#,
    )
    .unwrap();
    // The fake reads its folder from the environment; a wrapper names it, so no test sets a
    // variable in this process.
    let xcrun = dir.path().join("xcrun");
    std::fs::write(
        &xcrun,
        format!(
            "#!/bin/sh\nFAKE_SIM_DIR='{}' exec python3 '{}' \"$@\"\n",
            sim.display(),
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/fake_xcrun.py"
            ),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&xcrun, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = dir.path().join("config.toml");
    let mut settings = orochi::config::Config::default();
    settings.simulator.xcrun = Some(xcrun);
    settings.android.enabled = false;
    settings.save(&config).unwrap();
    let repo = dir.path().join("repo");
    let other = dir.path().join("other");
    std::fs::create_dir_all(repo.join("helper")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let root = repo.canonicalize().unwrap();

    let listed = |root: Option<&std::path::Path>| {
        view::simulators_for(&config, &data, root)
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    };
    let mine = |devices: &[serde_json::Value]| -> Vec<String> {
        devices
            .iter()
            .filter(|d| d["mine"] == true)
            .map(|d| d["udid"].as_str().unwrap().to_owned())
            .collect()
    };
    let before = listed(Some(&root));
    assert_eq!(before.len(), 3, "every device is listed: {before:?}");
    assert!(mine(&before).is_empty(), "nobody drives anything yet");
    assert!(!orochi::simulator::lease::any(&data));

    let first = "AAAAAAAA-0000-0000-0000-000000000001";
    let second = "AAAAAAAA-0000-0000-0000-000000000002";
    let ours = orochi::simulator::lease::take(
        &data,
        first,
        &format!("lead-1234abcd\n{}", repo.join("helper").display()),
    )
    .unwrap();
    let theirs = orochi::simulator::lease::take(
        &data,
        second,
        &format!("lead-5678abcd\n{}", other.display()),
    )
    .unwrap();
    assert!(orochi::simulator::lease::any(&data));
    let during = listed(Some(&root));
    assert_eq!(
        mine(&during),
        vec![first.to_owned()],
        "a helper's worktree inside it counts"
    );
    let elsewhere = during.iter().find(|d| d["udid"] == second).unwrap();
    assert_eq!(elsewhere["state"], "Booted");
    assert_eq!(
        elsewhere["mine"], false,
        "another project's device is not this one's"
    );
    assert!(
        elsewhere["driven_in"].is_string(),
        "but it is said to be in use"
    );
    assert!(
        mine(&listed(None)).is_empty(),
        "with no conversation nothing is anyone's"
    );

    drop(ours);
    drop(theirs);
    assert!(
        mine(&listed(Some(&root))).is_empty(),
        "a released device is nobody's"
    );
}

#[cfg(unix)]
#[test]
fn local_acp_registration_passes_an_argument_vector_and_requires_a_matching_sidecar_check() {
    use orochi::harness::{AcpVersion, Registration, check::Report};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("orochi");
    let saved = dir.path().join("argv");
    let config = dir.path().join("settings config.toml");
    let mut request = Registration {
        id: "team".into(),
        name: Some("Local Team".into()),
        provider: Some("test".into()),
        protocol: AcpVersion::V2,
        launch: vec![
            "/Local Agent/cli".into(),
            "--stdio".into(),
            "/My folder/team.yaml".into(),
        ],
    };
    let script = |id: &str| {
        let report = Report {
            agent: id.into(),
            harness: Some(id.into()),
            acp_version: AcpVersion::V2,
            ..Default::default()
        };
        std::fs::write(
            &cli,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$4/argv\"\nprintf '%s\\n' '{}'\n",
                serde_json::to_string(&report).unwrap()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script("team");
    let register = |input: &Registration| view::register_agent(&cli, &config, dir.path(), input);
    assert_eq!(register(&request).unwrap().agent, "team");
    assert_eq!(
        std::fs::read_to_string(&saved)
            .unwrap()
            .lines()
            .skip(6)
            .collect::<Vec<_>>(),
        [
            "--json",
            "agents",
            "register",
            "team",
            "--protocol",
            "v2",
            "--name=Local Team",
            "--provider=test",
            "--",
            "/Local Agent/cli",
            "--stdio",
            "/My folder/team.yaml"
        ]
    );
    script("different");
    assert!(register(&request).is_err());
    std::fs::remove_file(&saved).unwrap();
    request.launch.push("--token=private".into());
    assert!(register(&request).is_err());
    assert!(
        !saved.exists(),
        "reject credentials before starting the sidecar"
    );
}

#[test]
fn org_limits_are_validated_and_leave_other_settings_and_roles_untouched() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let config = dir.path().join("limits.toml");
    let client = Client::open(dir.path()).unwrap().with_config(&config);
    let mut settings = client.settings().unwrap();
    settings["activity"]["retention_days"] = serde_json::json!(14);
    settings["org"]["roles"] =
        serde_json::json!([{"name":"map-builder","instruction":"Build one stage","writes":true}]);
    client.save_settings(&settings).unwrap();
    client.save_org_team(true, 2, Some(32), Some(6)).unwrap();
    let saved = client.settings().unwrap();
    assert_eq!(saved["org"]["max_members"], 32);
    assert_eq!(saved["org"]["max_reports"], 6);
    assert_eq!(saved["org"]["roles"][0]["name"], "map-builder");
    assert_eq!(saved["activity"]["retention_days"], 14);
    assert!(client.save_org_team(false, 1, Some(65), Some(0)).is_err());
    assert_eq!(client.settings().unwrap(), saved);
    client.save_org_team(false, 1, None, None).unwrap();
    assert_eq!(client.settings().unwrap()["org"]["max_members"], 32);
}

/// A picture over the limit is sent smaller, pasted or chosen from the disk, and anything else
/// over it is still refused.
#[cfg(target_os = "macos")]
#[test]
fn a_picture_too_large_to_send_goes_smaller() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let client = Client::open(dir.path()).unwrap();
    let thread = client.new_thread(&repo, false, None).unwrap();
    // Noise, 4000 pixels wide: over 9 MB as a PNG too, made from a bitmap by the same tool.
    let (wide, high) = (4000u32, 800u32);
    let mut bmp = Vec::from(*b"BM");
    let body = wide * high * 3;
    for word in [54 + body, 0, 54, 40, wide, high] {
        bmp.extend(word.to_le_bytes());
    }
    bmp.extend([1, 0, 24, 0]);
    for word in [0, body, 2835, 2835, 0, 0] {
        bmp.extend(word.to_le_bytes());
    }
    let mut seed = 1u32;
    bmp.extend((0..body).map(|_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    }));
    std::fs::write(dir.path().join("noise.bmp"), &bmp).unwrap();
    let file = repo.join("big picture.png");
    let made = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "png"])
        .arg(dir.path().join("noise.bmp"))
        .arg("--out")
        .arg(&file)
        .output()
        .unwrap();
    assert!(made.status.success());
    let whole = std::fs::read(&file).unwrap();
    assert!(whole.len() > 8 * 1024 * 1024, "{}", whole.len());
    let kept = client.keep_upload(&thread, "shot.png", &whole).unwrap();
    assert!(kept.extension().unwrap() == "jpg" && client.is_upload(&thread, &kept));
    let small = std::fs::read(&kept).unwrap();
    assert!(small.len() < 8 * 1024 * 1024 && small.starts_with(&[0xff, 0xd8]));
    let uploads = std::fs::read_dir(kept.parent().unwrap()).unwrap().count();
    assert_eq!(uploads, 1, "the whole one is not kept");
    client
        .send_with(&thread, "look", std::slice::from_ref(&file))
        .unwrap();
    let (_, _, files) = Activity::attach(dir.path(), 30)
        .unwrap()
        .next_queued(&thread)
        .unwrap()
        .unwrap();
    let sent = std::fs::read(&files[0]).unwrap();
    assert!(sent.starts_with(&[0xff, 0xd8]) && sent.len() < 8 * 1024 * 1024);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        whole,
        "their own file is untouched"
    );
    let data = dir.path();
    let tile = orochi::media::smaller(data, &thread, &file, 900).unwrap();
    assert_eq!(
        orochi::media::smaller(data, &thread, &file, 900),
        Some(tile),
        "made once"
    );
    assert_eq!(
        orochi::media::smaller(data, &thread, &kept, 3000),
        None,
        "never made larger"
    );
    let film = repo.join("film.mp4");
    std::fs::write(&film, vec![0; 9 * 1024 * 1024]).unwrap();
    assert!(client.send_with(&thread, "look", &[film]).is_err());
    assert!(
        client
            .keep_upload(&thread, "x.bin", &vec![1; 9 * 1024 * 1024])
            .is_err()
    );
}

#[test]
fn artifacts_use_the_project_of_the_open_thread_or_checkout() {
    use orochi::activity::artifacts::Action::*;
    let dir = tempfile::tempdir().unwrap();
    let (thread, _) = fixture(dir.path());
    let db = Activity::open(dir.path(), 30).unwrap();

    db.project("other", std::path::Path::new("/tmp/orochi-other"))
        .unwrap();
    let other = db
        .create_thread(
            "other",
            std::path::Path::new("/tmp/orochi-other"),
            None,
            "other-repo",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let client = Client::open(dir.path()).unwrap();
    for (thread, body) in [
        (&thread, "Keep the old lexer"),
        (&other, "Other project only"),
    ] {
        client
            .artifact(
                thread,
                Create {
                    title: body.into(),
                    format: "text".into(),
                    body: body.into(),
                },
            )
            .unwrap();
    }
    let saved = client
        .artifact(
            &thread,
            Create {
                title: "Team memo".into(),
                format: "markdown".into(),
                body: "# Handoff".into(),
            },
        )
        .unwrap();
    let doc = client
        .artifact(
            "ws:proj",
            Read {
                id: saved["id"].as_str().unwrap().into(),
            },
        )
        .unwrap();
    assert_eq!(doc["body"], "# Handoff");
    assert!(doc["targets"].is_array());
    let list = client.artifact(&thread, List).unwrap();
    let decision = list
        .as_array()
        .unwrap()
        .iter()
        .find(|doc| doc["title"] == "Keep the old lexer")
        .unwrap();
    let decision_id = decision["id"].as_str().unwrap().to_owned();
    let read = client
        .artifact(
            "ws:proj",
            Read {
                id: decision_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(read["body"], "Keep the old lexer");
    assert!(
        client
            .artifact(
                &other,
                Read {
                    id: decision_id.clone()
                }
            )
            .is_err()
    );
    client
        .artifact(
            &thread,
            Share {
                id: decision_id.clone(),
                revision: 1,
                project: "other".into(),
                enabled: true,
            },
        )
        .unwrap();
    let shared = client
        .artifact(
            &other,
            Read {
                id: decision_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(shared["owned"], false);
    assert_eq!(shared["body"], "Keep the old lexer");
    client
        .artifact(
            &thread,
            Delete {
                id: decision_id.clone(),
                revision: 2,
            },
        )
        .unwrap();
    assert!(client.artifact(&other, Read { id: decision_id }).is_err());
    let other_list = client.artifact(&other, List).unwrap();
    assert_eq!(other_list.as_array().unwrap().len(), 1);
    assert!(client.artifact("ws:missing", List).is_err());
    assert!(client.artifact("unknown", List).is_err());
}
