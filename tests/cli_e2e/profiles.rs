//! Profiles, local catalogs and offline planning.
use super::{
    Config, Workspace, drain, fixture, json, profile_from, seen, session_requests, success, until,
};

#[test]
fn execution_profiles_scope_the_route_tools_instructions_and_hooks_without_leaking_into_telemetry()
{
    use orochi::config::McpServerConfig;
    let mut w = Workspace::new();
    let data = w.dir.path().join("data");
    let hooks = w.dir.path().join("hooks.jsonl");
    for name in ["billing", "editor", "docs"] {
        orochi::skills::create(
            &data,
            name,
            "Instructions for this skill",
            "Private skill body",
        )
        .unwrap();
        w.config.mcp.servers.push(McpServerConfig {
            name: name.into(),
            command: "python3".into(),
            args: vec!["PRIVATE_SERVER_ARG".into()],
            ..Default::default()
        });
    }
    w.config.profiles = vec![
        profile_from(
            r#"
            name = "base"
            skills = ["billing", "editor"]
            mcp = ["billing", "editor"]
            system_prompt = "PRIVATE_BASE"
        "#,
        ),
        profile_from(
            r#"
            name = "implement"
            agents = ["te*"]
            models = ["astra-*"]
            tasks = ["implementation"]
            prefer = true
            effort = "extreme"
            skills = ["edit*", "docs"]
            mcp = ["edit*", "docs"]
            require_mcp = ["editor"]
            system_prompt = "PRIVATE_ROLE"
        "#,
        ),
        profile_from(
            r#"
            name = "other"
            tasks = ["review"]
            system_prompt = "MUST_NOT_APPEAR"
            mcp = []
        "#,
        ),
    ];
    for event in [
        orochi::profiles::Event::BeforePrompt,
        orochi::profiles::Event::AfterPrompt,
    ] {
        w.config.profiles[1].hooks.push(orochi::profiles::Hook {
            event,
            command: "python3".into(),
            timeout_secs: 3,
            include_task: false,
            args: vec![
                "-c".into(),
                "import sys; open(sys.argv[1],'a').write(sys.stdin.read()); print('PRIVATE_HOOK')"
                    .into(),
                hooks.display().to_string(),
            ],
        });
    }
    let task = "Implement PRIVATE_TASK endpoint";
    let preview = w.run(&["--dry-run", "--json", task]);
    success(&preview);
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["candidates"][0]["model"], "astra-test");
    assert_eq!(plan["candidates"][0]["reasoning_level"], "xhigh");
    assert_eq!(plan["execution"]["profiles"], json!(["base", "implement"]));
    assert_eq!(plan["execution"]["skills"], json!(["editor"]));
    assert_eq!(plan["execution"]["mcp"], json!(["editor"]));
    assert_eq!(
        plan["execution"]["hooks"],
        json!(["before_prompt", "after_prompt"])
    );
    assert!(!plan.to_string().contains("PRIVATE_"));
    assert!(!hooks.exists());
    assert!(!w.log().contains("PRIVATE_"));
    success(&w.run(&[task]));
    let input = std::fs::read_to_string(&hooks).unwrap();
    assert!(!input.contains("PRIVATE_"));
    let events: Vec<serde_json::Value> = input
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event"], "before_prompt");
    assert_eq!(events[0]["reasoning"], "xhigh");
    assert_eq!(events[1]["result"], "completed");
    let prompt = &session_requests(&w)[0].2;
    assert!(
        prompt.starts_with(
            "Orochi instructions for this turn:\nPRIVATE_BASE\n\nPRIVATE_ROLE\n\nPRIVATE_HOOK"
        ),
        "{prompt}"
    );
    assert!(prompt.contains("editor/SKILL.md") && !prompt.contains("docs/SKILL.md"));
    assert!(prompt.ends_with(task));
    assert!(!prompt.contains("MUST_NOT_APPEAR"));
    let calls: Vec<serde_json::Value> = w
        .log()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let external: Vec<_> = calls
        .iter()
        .flat_map(|call| {
            call["params"]["mcpServers"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter(|server| server["args"][0] == "PRIVATE_SERVER_ARG")
        .collect();
    assert_eq!(external.len(), 1);
    assert_eq!(external[0]["name"], "editor");
    assert!(
        !serde_json::to_string(&w.store().recent_runs(10).unwrap())
            .unwrap()
            .contains("PRIVATE_")
    );

    let pin = w.run(&[
        "--dry-run",
        "--json",
        "--reasoning",
        "high",
        "--model",
        "astra-test",
        task,
    ]);
    success(&pin);
    let plan: serde_json::Value = serde_json::from_slice(&pin.stdout).unwrap();
    assert_eq!(plan["candidates"][0]["reasoning_level"], "high");
}

#[test]
fn a_failed_before_hook_stops_dispatch_and_an_after_hook_cannot_retry_finished_work() {
    for (event, command) in [
        ("before_prompt", "raise SystemExit(9)"),
        ("before_prompt", "import time;time.sleep(15)"),
        ("before_prompt", "print('x'*10000)"),
        ("after_prompt", "raise SystemExit(9)"),
    ] {
        let mut w = Workspace::new();
        w.config.profiles = vec![profile_from(&format!(
            r#"
            name = "guard"
            [[hooks]]
            event = "{event}"
            command = "python3"
            args = ["-c", "{command}"]
            timeout_secs = 1
        "#
        ))];
        let start = std::time::Instant::now();
        let out = w.run(&["Implement an endpoint"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(&format!("guard {event} hook")), "{stderr}");
        let after = event == "after_prompt";
        assert_eq!(out.status.success(), after, "{stderr}");
        assert_eq!(
            w.log().matches("session/prompt").count(),
            usize::from(after)
        );
        assert_eq!(w.store().recent_runs(10).unwrap().len(), usize::from(after));
        assert!(start.elapsed().as_secs() < 12);
    }
}

#[test]
fn required_mcp_is_a_route_gate_even_for_a_preferred_model_and_resumes_filter_tools_again() {
    use orochi::config::{McpServerConfig, McpTransport};
    let mut w = Workspace::new();
    w.config.mcp.servers = vec![McpServerConfig {
        name: "docs".into(),
        transport: McpTransport::Http,
        url: "https://example.org/mcp".into(),
        ..Default::default()
    }];
    w.config.profiles = vec![profile_from(
        r#"
        name = "preferred"
        models = ["astra-*"]
        prefer = true
        require_mcp = ["docs"]
    "#,
    )];
    let first = w.run(&["--dry-run", "--json", "Implement a new endpoint"]);
    success(&first);
    let plan: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(plan["candidates"][0]["model"], "sol-test");
    assert_eq!(plan["execution"]["skipped_mcp"], json!(["docs"]));
    let blocks = plan["profile_blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(
        blocks[0]
            .as_str()
            .unwrap()
            .contains("profile preferred requires MCP server docs")
    );
    let forced = w.run(&[
        "--dry-run",
        "--offline",
        "--model",
        "astra-test",
        "Implement a new endpoint",
    ]);
    assert!(!forced.status.success());
    assert!(String::from_utf8_lossy(&forced.stderr).contains("does not support HTTP"));
    w.config.agents[0]
        .env
        .insert("MOCK_MCP_HTTP".into(), "1".into());
    success(&w.run(&["Implement an endpoint"]));
    let session = w.store().sessions(None).unwrap().remove(0);
    assert_eq!(session.model, "astra-test");
    let before = w.log().len();
    w.config.agents[0].env.remove("MOCK_MCP_HTTP");
    let blocked = w.run(&["--resume", &session.session_id, "Continue"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("does not support HTTP"));
    let log = w.log();
    let refused = &log[before..];
    assert!(
        !refused.contains("session/load")
            && !refused.contains("session/prompt")
            && !refused.contains("example.org"),
        "{refused}"
    );
    let before = log.len();
    w.config.profiles = vec![profile_from(
        r#"
        name = "changed"
        models = ["astra-*"]
        system_prompt = "Changed instructions"
        mcp = []
    "#,
    )];
    success(&w.run(&["--resume", &session.session_id, "Continue"]));
    let log = w.log();
    let resumed = &log[before..];
    assert!(
        resumed.contains("session/load") && !resumed.contains("example.org"),
        "{resumed}"
    );
    assert!(resumed.contains("Changed instructions"));
}

#[test]
fn a_named_skill_wins_a_tight_unicode_budget_and_can_be_added_during_a_session() {
    let mut w = Workspace::new();
    let data = w.dir.path().join("data");
    w.config.extensions.note_chars = 520;
    for name in ["a", "b", "c", "deploy"] {
        orochi::skills::create(&data, name, "本番環境に反映する前に手順を確認する", "手順")
            .unwrap();
    }
    let task = "$deployを使ってリリースしてください";
    let output = w.run(&["--dry-run", "--json", task]);
    success(&output);
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["execution"]["skills"][0], "deploy");
    assert!(plan["execution"]["skill_chars"].as_u64().unwrap() <= 520);
    success(&w.run(&[task]));
    let session = w.store().sessions(None).unwrap().remove(0);
    orochi::skills::create(&data, "new-skill", "新しいスキル", "手順").unwrap();
    success(&w.run(&["--resume", &session.session_id, "$new-skill で再確認"]));
    let requests = session_requests(&w);
    let prompt = &requests.last().unwrap().2;
    assert!(
        prompt.contains("new-skill/SKILL.md") && !prompt.contains("deploy/SKILL.md"),
        "{prompt}"
    );
    let paths = w.run(&[
        "--dry-run",
        "--json",
        "--resume",
        &session.session_id,
        "Inspect src/deploy, /deploy/src and https://example.com/deploy or /deploy.md",
    ]);
    success(&paths);
    let plan: serde_json::Value = serde_json::from_slice(&paths.stdout).unwrap();
    assert_eq!(plan["execution"]["skills"], json!([]));
    let command = w.run(&[
        "--dry-run",
        "--json",
        "--resume",
        &session.session_id,
        "次は /deploy を使って",
    ]);
    success(&command);
    let plan: serde_json::Value = serde_json::from_slice(&command.stdout).unwrap();
    assert_eq!(plan["execution"]["skills"], json!(["deploy"]));
}

#[test]
fn native_append_metadata_is_only_on_the_execution_session_including_load() {
    let mut w = Workspace::new();
    w.config.agents[0].harness = Some("claude".into());
    w.config.profiles = vec![profile_from(
        r#"
        name = "native"
        system_prompt = "Follow the operator's style"
    "#,
    )];
    success(&w.run(&["Implement an endpoint"]));
    let session = w.store().sessions(None).unwrap().remove(0);
    success(&w.run(&["--resume", &session.session_id, "Continue"]));
    let entries: Vec<serde_json::Value> = w
        .log()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let opens: Vec<_> = entries
        .iter()
        .filter(|r| matches!(r["method"].as_str(), Some("session/new" | "session/load")))
        .collect();
    assert_eq!(opens.len(), 3);
    assert!(opens[0]["params"]["_meta"].is_null());
    assert_eq!(opens[2]["method"], "session/load");
    for entry in &opens[1..] {
        assert_eq!(
            entry["params"]["_meta"],
            json!({"systemPrompt":{"append":"Follow the operator's style"}})
        );
    }
    assert!(
        session_requests(&w)
            .iter()
            .all(|(_, _, text)| !text.contains("operator's style"))
    );
}

#[test]
fn resuming_keeps_the_model_but_applies_new_effort_unless_the_user_pins_it() {
    let mut w = Workspace::new();
    success(&w.run(&[
        "--model",
        "sol-test",
        "--reasoning",
        "medium",
        "Implement an endpoint",
    ]));
    let session = w.store().sessions(None).unwrap().remove(0);
    assert_eq!(session.reasoning.as_deref(), Some("medium"));
    w.config.profiles = vec![profile_from(
        r#"name = "light"
        models = ["sol-test"]
        effort = "simple""#,
    )];
    for (flags, expected) in [(&[][..], "low"), (&["--reasoning", "medium"][..], "medium")] {
        let mut args = vec!["--resume", &session.session_id];
        args.extend_from_slice(flags);
        args.push("Continue");
        success(&w.run(&args));
        let latest = w.store().recent_runs(1).unwrap().remove(0);
        assert_eq!(latest.candidate.model, session.model);
        assert_eq!(latest.candidate.reasoning_level.as_deref(), Some(expected));
    }
}

#[test]
fn offline_plans_are_local_even_on_a_cache_miss_and_match_live_capabilities() {
    let mut w = Workspace::new();
    w.config.profiles = vec![profile_from(
        r#"
        name = "docs"
        prefer = true
        models = ["astra-*"]
        effort = "complex"
        require_mcp = ["reference"]
        [[hooks]]
        event = "before_prompt"
        command = "missing-command"
    "#,
    )];
    w.config.mcp.servers.push(orochi::config::McpServerConfig {
        name: "reference".into(),
        command: "python3".into(),
        ..Default::default()
    });
    let task = "Implement the endpoint";
    let offline = ["--offline", "--dry-run", "--json", task];
    let miss = w.run(&offline);
    assert!(!miss.status.success());
    assert!(
        String::from_utf8_lossy(&miss.stderr).contains("no saved ACP capabilities"),
        "{miss:?}"
    );
    assert!(w.log().is_empty());
    assert!(!w.run(&["--offline", task]).status.success());
    let live = w.run(&["--dry-run", "--json", task]);
    success(&live);
    let plan: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(plan["candidates"][0]["model"], "astra-test");
    let log = w.log();
    assert!(log.contains("session/new"));
    w.config.classifier.enabled = true;
    w.config.quota.refresh_before_run = true;
    let preview = w.run(&offline);
    success(&preview);
    let cached: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(w.log(), log);
    assert!(cached["cached_at"].is_i64());
    assert_eq!(cached["execution"], plan["execution"]);
    assert_eq!(
        cached["candidates"][0]["model"],
        plan["candidates"][0]["model"]
    );
    assert_eq!(
        cached["candidates"][0]["reasoning_level"],
        plan["candidates"][0]["reasoning_level"]
    );
    assert!(w.store().recent_runs(10).unwrap().is_empty());
}

#[test]
fn cache_affinity_tracks_the_effective_profile_in_live_and_offline_routes() {
    let mut w = Workspace::new();
    let task = "Implement an endpoint";
    w.config.agents[0].models = vec!["sol-test".into()];
    w.config.mcp.servers.push(orochi::config::McpServerConfig {
        name: "docs".into(),
        command: "python3".into(),
        ..Default::default()
    });
    w.config.profiles = vec![profile_from(
        r#"
        name = "endpoint"
        system_prompt = "Use internal guidelines."
        "#,
    )];
    success(&w.run(&[task]));
    let check = |w: &Workspace, expected: bool| {
        for extra in [None, Some("--offline")] {
            let args = ["--dry-run", "--json"]
                .into_iter()
                .chain(extra)
                .chain([task])
                .collect::<Vec<_>>();
            let output = w.run(&args);
            success(&output);
            let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            let reasons = &plan["candidates"][0]["reasons"];
            assert_eq!(
                reasons.to_string().contains("cache affinity"),
                expected,
                "{extra:?}: {reasons}"
            );
        }
    };
    check(&w, true);
    w.config.profiles.push(profile_from(
        "name = 'other'\ntasks = ['documentation']\nsystem_prompt = 'Unrelated.'",
    ));
    check(&w, true);
    let p = &mut w.config.profiles[0];
    let original = std::mem::take(&mut p.system_prompt);
    check(&w, false);
    w.config.profiles[0].system_prompt = original;
    w.config.profiles[0].mcp = Some(vec![]);
    check(&w, false);
    w.config.profiles[0].mcp = None;
    w.config.profiles[0].skills = Some(vec![]);
    check(&w, false);
    w.config.profiles[0].skills = None;
    check(&w, true);
    std::fs::write(w.dir.path().join("repo/AGENTS.md"), "New project rules").unwrap();
    check(&w, false);
}

#[test]
fn preview_can_isolate_a_read_only_seat_and_explain_conflicting_server_lists() {
    let mut w = Workspace::new();
    let task = "Review the API";
    success(&w.run(&["--dry-run", "--json", task]));
    let before = w.log();
    w.config.profiles = vec![
        profile_from(
            r#"name = "team"
            mcp = []"#,
        ),
        profile_from(
            r#"name = "review"
            read_only = true
            require_mcp = ["docs"]"#,
        ),
    ];
    let ordinary = w.run(&["--dry-run", "--offline", "--json", task]);
    success(&ordinary);
    let plan: serde_json::Value = serde_json::from_slice(&ordinary.stdout).unwrap();
    assert_eq!(plan["execution"]["profiles"], json!(["team"]));
    assert_eq!(plan["execution"]["read_only"], false);
    let args = [
        "--dry-run",
        "--offline",
        "--preview-read-only",
        "--json",
        task,
    ];
    let blocked = w.run(&args);
    assert!(!blocked.status.success());
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("excluded by another matching profile")
    );
    w.config.profiles.remove(0);
    let missing = w.run(&args);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("requires MCP server docs"));
    w.config.profiles[0].require_mcp.clear();
    let ok = w.run(&args);
    success(&ok);
    let plan: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(plan["execution"]["read_only"], true);
    assert_eq!(plan["execution"]["profiles"], json!(["review"]));
    for candidate in plan["candidates"].as_array().unwrap() {
        assert_eq!(candidate["mode"], "plan");
        assert_eq!(candidate["prediction"]["mode"], "plan");
    }
    assert!(!w.run(&["--preview-read-only", task]).status.success());
    assert_eq!(before, w.log());
}

#[test]
fn local_catalog_changes_are_validated_and_keep_private_settings_off_the_listing() {
    let mut w = Workspace::new();
    let data = w.dir.path().join("data");
    let file = w.dir.path().join("config.toml");
    let skill = orochi::skills::create(&data, "doc", "documentation", "SECRET_BODY").unwrap();
    w.config.profiles = vec![profile_from(
        r#"
        name = "public"
        agents = ["test"]
        system_prompt = "SECRET_TEXT"
        [[hooks]]
        event = "before_prompt"
        command = "SECRET_PROGRAM"
        args = ["SECRET_ARGS"]
    "#,
    )];
    let shown = w.run(&["config", "show", "--json"]);
    success(&shown);
    assert!(!String::from_utf8_lossy(&shown.stdout).contains("SECRET_"));
    for command in [
        &["roster", "show"][..],
        &["roster", "set", "test", "sol-test"],
        &["roster", "note", "test", "sol-test", "small changes"],
    ] {
        success(&w.run(command));
        w.config = Config::load(&file).unwrap();
    }
    assert_eq!(w.config.agents[0].models, ["sol-test"]);
    assert_eq!(w.config.agents[0].notes["sol-test"], "small changes");
    for (what, id) in [("profiles", "public"), ("extensions", skill.id.as_str())] {
        let listing = w.run(&[what, "--json"]);
        success(&listing);
        let entries: serde_json::Value = serde_json::from_slice(&listing.stdout).unwrap();
        assert_eq!(entries[0]["id"], id);
        assert_eq!(entries[0]["enabled"], true);
        assert!(!entries.to_string().contains("SECRET_"));
        assert!(!w.run(&[what, "disable", "no-such-id"]).status.success());
        success(&w.run(&[what, "disable", id]));
        w.config = Config::load(&file).unwrap();
        if what == "profiles" {
            assert!(w.config.profiles[0].disabled);
            assert_eq!(w.config.profiles[0].hooks[0].args, ["SECRET_ARGS"]);
        } else {
            assert!(!w.config.extensions.enabled(id));
        }
        let result = w.run(&[what, "enable", id, "--json"]);
        success(&result);
        w.config = Config::load(&file).unwrap();
        assert!(!w.config.profiles[0].disabled);
        assert!(w.config.extensions.enabled(id));
    }
    assert!(w.log().is_empty());
    assert!(!data.join("telemetry.sqlite3").exists());
    assert!(skill.path.is_file());
}

#[test]
fn roster_and_offline_selection_use_each_models_own_effort_and_modes() {
    let mut w = Workspace::new();
    let task = "Implement an endpoint";
    success(&w.run(&["--dry-run", task]));
    let calls = w.log();
    let listing = w.run(&["roster", "show", "--json"]);
    success(&listing);
    let listing: serde_json::Value = serde_json::from_slice(&listing.stdout).unwrap();
    let known = listing["agents"][0]["known"].as_array().unwrap();
    let find = |name: &str| known.iter().find(|m| m["id"] == name).unwrap();
    assert_eq!(find("sol-test")["reasoning"], json!(["low", "medium"]));
    assert_eq!(find("astra-test")["reasoning"], json!(["high", "xhigh"]));
    assert_eq!(find("sol-test")["modes"], json!(["ask", "plan"]));

    w.config.profiles = vec![profile_from(
        r#"name = "precise"
        reasoning = "xhigh""#,
    )];
    let preview = |w: &Workspace, extra: &[&str]| {
        let mut args = vec!["--dry-run", "--offline", "--json"];
        args.extend_from_slice(extra);
        args.push(task);
        let output = w.run(&args);
        success(&output);
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let plan = preview(&w, &[]);
    assert_eq!(plan["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(plan["candidates"][0]["model"], "astra-test");
    assert_eq!(plan["candidates"][0]["reasoning_level"], "xhigh");
    assert!(
        plan["profile_blocks"][0]
            .as_str()
            .unwrap()
            .contains("sol-test / profile precise requires reasoning xhigh")
    );
    let manual = preview(&w, &["--model", "sol-test", "--reasoning", "medium"]);
    assert_eq!(manual["candidates"][0]["reasoning_level"], "medium");
    w.config.profiles.push(profile_from(
        r#"name = "portable"
        models = ["sol-test"]
        effort = "simple""#,
    ));
    let adjusted = preview(&w, &["--model", "sol-test"]);
    assert_eq!(adjusted["candidates"][0]["reasoning_level"], "low");
    assert_eq!(calls, w.log());
}

#[test]
fn a_preferred_model_uses_its_custom_reasoning_id_through_dispatch() {
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_EFFORT".into(), "quick,balanced,thorough".into());
    w.config.profiles = vec![profile_from(
        r#"name = "deep-review"
        tasks = ["review"]
        models = ["astra-test"]
        reasoning = "thorough"
        prefer = true"#,
    )];
    let task = "この変更をレビューしてください";
    success(&w.run(&["agents", "--discover"]));
    let preview = w.run(&["--dry-run", "--offline", "--json", task]);
    success(&preview);
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["candidates"][0]["reasoning_level"], "thorough");
    success(&w.run(&[task]));
    let attempts = w.store().recent_runs(10).unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].candidate.model, "astra-test");
    assert_eq!(
        attempts[0].candidate.reasoning_level.as_deref(),
        Some("thorough")
    );
    assert_eq!(session_requests(&w).len(), 1);
}

#[test]
fn invalid_profile_settings_fail_before_any_agent_starts() {
    for text in [
        r#"name = "" "#,
        r#"name = "x"
            agents = [""]"#,
        r#"name = "x"
            reasoning = "persistent""#,
        r#"name = "x"
            reasoning = "high"
            effort = "complex""#,
        r#"name = "x"
            mcp = []
            require_mcp = ["docs"]"#,
        r#"name = "x"
            [[hooks]]
            event = "before_prompt"
            command = "./repo-script""#,
        r#"name = "x"
            [[hooks]]
            event = "after_prompt"
            command = "notify"
            timeout_secs = 0"#,
    ] {
        let mut w = Workspace::new();
        w.config.profiles = vec![profile_from(text)];
        let result = w.run(&["--dry-run", "implement an endpoint"]);
        assert!(!result.status.success(), "accepted {text}");
        assert!(w.log().is_empty());
    }
}

#[test]
fn a_running_chat_reloads_profiles_and_rosters_and_does_not_undo_another_edit() {
    use std::io::Write;
    let w = Workspace::new();
    let mut child = w
        .command()
        .args(["--level", "light", "chat"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let config = w.dir.path().join("config.toml");
    writeln!(input, "Implement the first endpoint").unwrap();
    until("first reply", || seen(&out).contains("Fixture completed."));
    Config::edit(&config, &w.config, |c| {
        c.agents[0].models = vec!["astra-test".into()];
        c.agents[0]
            .notes
            .insert("astra-test".into(), "large tasks".into());
        c.profiles = vec![profile_from(
            r#"name = "mid-session"
            models = ["astra-test"]
            system_prompt = "Only after the first response""#,
        )];
        Ok(())
    })
    .unwrap();
    // The note was typed into a console whose in-memory snapshot predates the edit above.
    writeln!(input, "/roster note test sol-test small tasks").unwrap();
    writeln!(input, "Implement the second endpoint").unwrap();
    until("second reply", || {
        seen(&out).matches("Fixture completed.").count() == 2
    });
    let current = Config::load(&config).unwrap();
    assert_eq!(current.agents[0].models, ["astra-test"]);
    assert_eq!(current.agents[0].notes["sol-test"], "small tasks");
    assert_eq!(current.agents[0].notes["astra-test"], "large tasks");
    assert_eq!(current.profiles.len(), 1);
    Config::edit(&config, &w.config, |c| {
        c.agents[0].enabled = false;
        c.agents.push(fixture(
            "next",
            "success",
            "sol-test",
            &w.dir.path().join("agent.jsonl"),
        ));
        c.profiles[0].models.clear();
        c.profiles[0].agents = vec!["next".into()];
        c.profiles[0].system_prompt = "Only on the new agent".into();
        Ok(())
    })
    .unwrap();
    writeln!(input, "Implement the third endpoint").unwrap();
    drop(input);
    assert!(child.wait().unwrap().success(), "{}", seen(&err));
    let prompts: Vec<_> = session_requests(&w)
        .into_iter()
        .filter(|(method, ..)| method == "session/prompt")
        .map(|(_, _, text)| text)
        .collect();
    assert_eq!(prompts.len(), 3, "{}", seen(&err));
    assert!(!prompts[0].contains("Only after"));
    assert!(
        prompts[1].contains("Only after the first response"),
        "{}",
        seen(&err)
    );
    assert!(
        prompts[2].contains("Only on the new agent"),
        "{}",
        seen(&err)
    );
    assert_eq!(w.store().recent_runs(3).unwrap()[0].candidate.agent, "next");
}
