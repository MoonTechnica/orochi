//! Profiles, local catalogs and offline planning.
use super::{
    Config, Workspace, chat_with, drain, fixture, json, profile_from, seen, session_requests,
    success, until,
};

#[test]
fn a_short_review_uses_its_own_profile_even_when_the_lead_uses_the_same_model() {
    for lead in ["sol-test", "astra-test"] {
        let mut w = Workspace::new();
        let repo = w.dir.path().join("repo");
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "base",
            ][..],
        ] {
            success(
                &std::process::Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .output()
                    .unwrap(),
            );
        }
        w.config.mailbox.enabled = true;
        w.config.manager.enabled = true;
        w.config.manager.drive = "lead".into();
        w.config.org.max_members = 3;
        w.config.scheduler.prompt_timeout_secs = 65;
        w.config.agents[0].env.extend([
            ("MOCK_BEHAVIOR".into(), "seats".into()),
            ("MOCK_SEATS".into(), "1".into()),
            ("MOCK_EFFORT".into(), "low,medium,high,xhigh".into()),
        ]);
        w.config.profiles = vec![profile_from(
            "name='quick-review'\nread_only=true\ntasks=['review']\nmodels=['sol-*']\nprefer=true\neffort='simple'",
        )];
        let text = format!(
            "Use a 3-person team to implement the frontend, backend and database in parallel. {}\n",
            "Review the context as needed. ".repeat(120),
        );
        success(&chat_with(&w, &["--model", lead], &text));
        let runs = w.store().recent_runs(20).unwrap();
        let review = runs
            .iter()
            .find(|run| run.task_type == "review")
            .unwrap_or_else(|| panic!("{runs:?}"));
        assert_eq!(review.complexity, Some(orochi::types::Complexity::Simple));
        assert_eq!(review.candidate.model, "sol-test");
        assert_eq!(review.candidate.reasoning_level.as_deref(), Some("low"));
    }
}

#[test]
fn a_model_withdrawn_during_discovery_does_not_disable_the_remaining_agent() {
    let mut w = Workspace::new();
    w.config.agents = vec![fixture(
        "test",
        "withdraw_default",
        "sol-one,sol-two",
        &w.dir.path().join("agent.jsonl"),
    )];
    let task = "Implement an endpoint";
    for args in [
        vec!["--dry-run", "--json", task],
        vec!["--dry-run", "--json", "--offline", task],
    ] {
        let output = w.run(&args);
        success(&output);
        let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(plan["candidates"][0]["model"], "sol-two");
    }
    assert!(!w.log().contains("session/prompt"));
}

#[test]
fn automatic_plan_uses_project_references_without_importing_instructions_or_commands() {
    let mut w = Workspace::new();
    let repo = w.dir.path().join("repo");
    let write = |name: &str, body: &str| {
        let file = repo.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, body).unwrap();
    };
    write("src/game.luau", "--!strict");
    write("tests/run.luau", "");
    write("default.project.json", "{}");
    write("scripts/check.sh", "touch RAN_UNTRUSTED_SCRIPT");
    write(".envrc", "touch RAN_UNTRUSTED_SCRIPT");
    for name in [
        "roblox-input",
        "roblox-testing",
        "roblox-studio-workflow",
        "roblox-architecture-patterns",
        "roblox-audio",
        "blender-workflow",
        "other",
        "disabled",
    ] {
        let header =
            format!("---\nname: {name}\ndescription: PRIVATE_DESCRIPTION\n---\nPRIVATE_BODY");
        write(&format!(".agents/skills/{name}/SKILL.md"), &header);
        write(&format!(".claude/skills/{name}/SKILL.md"), &header);
    }
    write(
        ".agents/skills/malformed/SKILL.md",
        "---\nname: malicious\ndescription: PRIVATE\n---",
    );
    #[cfg(unix)]
    {
        write("outsider/SKILL.md", "---\nname: outsider\n---");
        std::os::unix::fs::symlink(repo.join("outsider"), repo.join(".agents/skills/outsider"))
            .unwrap();
    }
    w.config
        .extensions
        .disabled
        .push("skill:project/disabled".into());
    write(
        ".mcp.json",
        r#"{"mcpServers":{
        "Roblox_Studio":{"command":"python3"},
        "other-service":{"command":"python3"},
        "more-tools":{"command":"python3"}}}"#,
    );
    let task =
        "捕まえるボタンを実装し、Studio でテストしてください。 $disabled $malicious $outsider";
    let preview = |workspace: &Workspace| {
        let output = workspace.run(&["--dry-run", "--json", task]);
        success(&output);
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["execution"].clone()
    };
    let plan = preview(&w);
    let names = plan["skills"].as_array().unwrap();
    for name in [
        "roblox-architecture-patterns",
        "roblox-input",
        "roblox-studio-workflow",
        "roblox-testing",
    ] {
        assert!(names.contains(&json!(name)), "{plan}");
    }
    assert_eq!(names.len(), 4, "{plan}");
    let negative = w.run(&[
        "--dry-run",
        "--offline",
        "--json",
        "単体テストを修正してください。Studio、課金、外部サービスは不要。",
    ]);
    success(&negative);
    let negative = serde_json::from_slice::<serde_json::Value>(&negative.stdout).unwrap();
    assert!(
        !negative["execution"]["skills"]
            .as_array()
            .unwrap()
            .contains(&json!("roblox-studio-workflow"))
    );
    assert!(
        !negative["execution"]["mcp"]
            .as_array()
            .unwrap()
            .contains(&json!("Roblox_Studio"))
    );
    assert_eq!(negative["execution"]["mcp"], json!([]));
    assert_eq!(plan["mcp"], json!(["Roblox_Studio"]));
    assert_eq!(plan["deferred_mcp"].as_array().unwrap().len(), 2);
    assert_eq!(
        plan["automatic_hooks"],
        json!(["direnv", "project_checks", "verification_evidence"])
    );
    assert_eq!(plan["automatic_instructions"], true);
    success(&w.run(&[task]));
    let prompts = w.log();
    assert!(prompts.contains(".agents/skills/roblox-input/SKILL.md"));
    assert!(prompts.contains("direnv exec ."));
    assert!(!prompts.contains("PRIVATE"));
    assert!(!prompts.contains("outsider/SKILL.md"));
    assert!(!repo.join("RAN_UNTRUSTED_SCRIPT").exists());
    w.config.profiles = vec![profile_from(
        r#"name="fixed"
        require_mcp=["other-service"]
        skills=["roblox-audio"]
        system_prompt="custom""#,
    )];
    let plan = preview(&w);
    assert_eq!(plan["skills"], json!(["roblox-audio"]));
    assert!(
        plan["mcp"]
            .as_array()
            .unwrap()
            .contains(&json!("other-service"))
    );
    assert_eq!(plan["automatic_instructions"], false);
    w.config.adaptive.mcp = false;
    w.config.adaptive.hooks = false;
    w.config.adaptive.project_skills = false;
    let plan = preview(&w);
    assert_eq!(plan["skills"], json!([]));
    assert_eq!(plan["deferred_mcp"], json!([]));
    assert_eq!(plan["automatic_hooks"], json!([]));
}

#[test]
fn recent_verified_work_can_change_effort_but_never_an_explicit_choice() {
    use orochi::types::{CheckResult, Outcome};
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_EFFORT".into(), "low,medium,high,xhigh".into());
    let task = "Implement a small command";
    success(&w.run(&["--dry-run", task]));
    success(&w.run(&["--model", "sol-test", task]));
    let preview = |workspace: &Workspace, extra: &[&str]| {
        let mut args = vec!["--dry-run", "--json", "--offline", "--model", "sol-test"];
        args.extend_from_slice(extra);
        args.push(task);
        let output = workspace.run(&args);
        success(&output);
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["candidates"][0]
            .clone()
    };
    let store = w.store();
    let record = store.recent_runs(1).unwrap().pop().unwrap();
    let sample = |n: usize, level: &str, ok: bool, cost: u64, code: i32| {
        let mut run = record.clone();
        run.id = format!("run-{n}");
        run.task_id = format!("task-{n}");
        // The replacement did not itself fail a check. Do not penalize it
        // for taking over from an unhealthy or unconfigured predecessor.
        if level == "low" {
            run.attempt = 1;
        }
        run.candidate.reasoning_level = Some(level.into());
        run.prediction = None;
        run.outcome = if ok {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        run.usage.total_tokens = Some(cost);
        run.usage.cached_tokens = None;
        run.duration_ms = 100;
        run.checks = vec![CheckResult {
            name: "unit".into(),
            passed: ok,
            exit_code: Some(code),
            duration_ms: 5,
            timed_out: false,
            unavailable: false,
        }];
        store.record(&run).unwrap();
    };
    assert_eq!(preview(&w, &[])["reasoning_level"], "medium");
    for n in 0..3 {
        sample(n, "medium", false, 1000, 127);
    }
    assert_eq!(preview(&w, &[])["reasoning_level"], "medium");
    for n in 3..6 {
        sample(n, "medium", true, 1000, 0);
    }
    assert_eq!(preview(&w, &[])["reasoning_level"], "medium");
    for n in 6..9 {
        sample(n, "low", true, 600, 0);
    }
    let cheap = preview(&w, &[]);
    assert_eq!(cheap["reasoning_level"], "low", "{cheap}");
    for n in 9..12 {
        sample(n, "medium", false, 1000, 1);
    }
    let deeper = preview(&w, &[]);
    assert_eq!(deeper["reasoning_level"], "high", "{deeper}");
    assert_eq!(
        preview(&w, &["--reasoning", "medium"])["reasoning_level"],
        "medium"
    );
    w.config.profiles = vec![profile_from("name='fixed'\neffort='normal'")];
    assert_eq!(preview(&w, &[])["reasoning_level"], "medium");
    w.config.profiles.clear();
    w.config.adaptive.outcomes = false;
    assert_eq!(preview(&w, &[])["reasoning_level"], "medium");
}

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
fn explicit_mcp_limits_match_the_execution_session_even_without_adaptation() {
    use orochi::config::McpServerConfig;

    for (task, adaptive, profile_mcp, expected) in [
        (
            "外部サービスにもMCPにも接続しないでコードだけレビュー",
            false,
            r#"["*"]"#,
            &[][..],
        ),
        (
            "コードをレビューしてください。Studioの接続や起動は不要。",
            true,
            r#"["*"]"#,
            &["cloudflare-docs"][..],
        ),
        (
            "Review the code without connecting to any MCP servers.",
            true,
            r#"["*"]"#,
            &[][..],
        ),
        (
            "Review the code. Do not start or connect to Roblox Studio.",
            false,
            r#"["*"]"#,
            &["cloudflare-docs"][..],
        ),
        (
            "Review the Roblox code. Use only cloudflare-docs MCP.",
            true,
            r#"["*"]"#,
            &["cloudflare-docs"][..],
        ),
        (
            "Use only cloudflare-docs MCP to find the official guide.",
            false,
            r#"["*"]"#,
            &["cloudflare-docs"][..],
        ),
        (
            "コードをレビューしてください。外部MCPは禁止。変更やツールの使用は不要。",
            false,
            r#"["*"]"#,
            &[][..],
        ),
        (
            "コードをレビューしてください。Studioにはつながない。",
            false,
            r#"["*"]"#,
            &["cloudflare-docs"][..],
        ),
        (
            "Review the code. Use only cloudflare-docs MCP.",
            true,
            r#"["Roblox_Studio"]"#,
            &[][..],
        ),
        (
            "Review the code. Don't change the MCP config.\n> Do not use MCP.\n「Studioの接続や起動は不要」はテストの入力例です。",
            true,
            r#"["*"]"#,
            &["Roblox_Studio", "cloudflare-docs"][..],
        ),
    ] {
        let mut w = Workspace::new();
        let repo = w.dir.path().join("repo");
        std::fs::write(repo.join("game.luau"), "--!strict").unwrap();
        std::fs::write(repo.join("default.project.json"), "{}").unwrap();
        w.config.adaptive.mcp = adaptive;
        w.config.mcp.servers = ["Roblox_Studio", "cloudflare-docs"]
            .into_iter()
            .map(|name| McpServerConfig {
                name: name.into(),
                command: "python3".into(),
                ..Default::default()
            })
            .collect();
        w.config.profiles = vec![profile_from(&format!(
            "name = 'tools'\nmcp = {profile_mcp}"
        ))];

        let preview = w.run(&["--dry-run", "--json", task]);
        success(&preview);
        let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
        assert_eq!(plan["execution"]["mcp"], json!(expected), "{task}");
        assert!(session_requests(&w).is_empty(), "{task}");
        let discovery_log_len = w.log().len();

        success(&w.run(&[task]));
        let log = w.log();
        let calls: Vec<serde_json::Value> = log[discovery_log_len..]
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let sessions: Vec<_> = calls
            .iter()
            .take_while(|call| call["method"] != "session/prompt")
            .filter(|call| call["method"] == "session/new")
            .map(|call| {
                call["params"]["mcpServers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|server| server["name"].as_str().unwrap())
                    .filter(|name| *name != orochi::mailbox::SERVER_NAME)
                    .collect::<Vec<_>>()
            })
            .collect();
        let (execution, discovery) = sessions.split_last().expect("fixture opened a session");
        assert_eq!(execution.as_slice(), expected, "{task}");
        assert!(discovery.iter().all(Vec::is_empty), "{task}: {discovery:?}");
        assert!(calls.iter().any(|call| call["method"] == "session/prompt"));
    }
}

#[test]
fn a_required_mcp_server_excluded_by_the_request_blocks_dispatch() {
    use orochi::config::McpServerConfig;

    let mut w = Workspace::new();
    w.config.mcp.servers = vec![McpServerConfig {
        name: "cloudflare-docs".into(),
        command: "python3".into(),
        ..Default::default()
    }];
    w.config.profiles = vec![profile_from(
        r#"
        name = "reference"
        require_mcp = ["cloudflare-docs"]
        "#,
    )];
    let task = "Review code. Use only cloudflare-docs MCP and do not use cloudflare-docs MCP.";
    for args in [vec!["--dry-run", "--json", task], vec![task]] {
        let output = w.run(&args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(
            stderr.contains("requires MCP server cloudflare-docs"),
            "{stderr}"
        );
    }
    let log = w.log();
    for line in log.lines() {
        let call: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_ne!(call["method"], "session/prompt", "{log}");
        for server in call["params"]["mcpServers"]
            .as_array()
            .into_iter()
            .flatten()
        {
            assert_ne!(server["name"], "cloudflare-docs", "{log}");
        }
    }
}

#[test]
fn an_explicit_mcp_selection_cannot_reenable_a_refused_repository_server() {
    use orochi::mcp::{self, Decision};

    let w = Workspace::new();
    let repo = w.dir.path().join("repo").canonicalize().unwrap();
    let data = w.dir.path().join("data");
    std::fs::write(
        repo.join(".mcp.json"),
        r#"{"mcpServers":{"cloudflare-docs":{"command":"python3"}}}"#,
    )
    .unwrap();
    let repository = w.store().repository_id(&repo).unwrap();
    let pending = mcp::pending(&w.config.mcp, &repo, &Default::default());
    let [(server, digest)] = pending.as_slice() else {
        panic!("expected one repository server");
    };
    mcp::decide(&data, &repository, &server.name, digest, Decision::Refuse).unwrap();

    let task = "Review the code. Use only `cloudflare-docs` MCP.";
    let preview = w.run(&["--dry-run", "--json", task]);
    success(&preview);
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["execution"]["mcp"], json!([]));
    success(&w.run(&[task]));
    let log = w.log();
    for line in log.lines() {
        let call: serde_json::Value = serde_json::from_str(line).unwrap();
        for server in call["params"]["mcpServers"]
            .as_array()
            .into_iter()
            .flatten()
        {
            assert_ne!(server["name"], "cloudflare-docs", "{log}");
        }
    }
    assert!(log.contains("session/prompt"), "{log}");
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

#[test]
fn a_project_pair_survives_a_host_restart_and_an_intervening_status_question() {
    let w = Workspace::new();
    let data = w.dir.path().join("data");
    let new = w.run(&["threads", "new", "--json"]);
    success(&new);
    let thread = serde_json::from_slice::<serde_json::Value>(&new.stdout).unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    for (index, (request, count)) in [
        ("3人の開発チームで入力を実装してください", 3),
        ("実装の進捗は？", 1),
        ("捕獲の判定を修正して検証してください", 3),
        ("今は一人で作業して、衝突を修正して", 1),
        ("単体テストを追加して", 3),
    ]
    .into_iter()
    .enumerate()
    {
        let before = w.log().len();
        success(&w.run(&["threads", "send", "--no-host", &thread, request]));
        let host = w
            .command()
            .args(["host", "--thread", &thread])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let db = orochi::activity::Activity::attach(&data, 30).unwrap();
        until("the restored team did not finish", || {
            db.connection()
                .query_row(
                    "SELECT count(*) FROM turns WHERE thread_id=?1 AND state='completed'",
                    [&thread],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
                == index as i64 + 1
        });
        success(&w.run(&["threads", "stop", &thread]));
        success(&host.wait_with_output().unwrap());
        let seats=db.connection().query_row(
            "SELECT count(*),count(s.ended_at) FROM seats s JOIN turns t ON t.id=s.turn_id WHERE t.thread_id=?1 AND t.ordinal=?2",
            rusqlite::params![&thread,index as i64+1],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap();
        assert_eq!(seats, (count, count), "{request}");
        if index == 2 {
            let log = w.log();
            let recovered = &log[before..];
            assert!(
                !recovered.contains("session/load"),
                "a stale mailbox was loaded"
            );
            assert!(
                recovered.contains("Previous conversation (context)")
                    && recovered.contains("orochi-mailbox"),
                "{recovered}"
            );
        }
    }
}
