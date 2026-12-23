//! Foreground sign-in never uses the machine's accounts or sends a model prompt.
use super::{Workspace, chat_with, fixture, success};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn terminal(w: &Workspace, args: &[&str], actions: &[(&str, &str)]) -> Output {
    let cmd = w.command();
    let home = w.dir.path();
    Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/login_terminal.py"))
        .arg(serde_json::to_string(actions).unwrap())
        .arg(cmd.get_program())
        .args(cmd.get_args())
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("SHLVL", "1")
        .env("OROCHI_SEARCH_DIRS", "")
        .env("TERM", "xterm-256color")
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .env("MOCK_SIGNINS", home.join("native.jsonl"))
        .current_dir(home)
        .output()
        .unwrap()
}

fn install(w: &Workspace, command: &str) {
    let bin = w.dir.path().join("data/toolchain/bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join(command);
    fs::write(
        &path,
        r#"#!/usr/bin/env python3
import json, os, sys
assert all(os.isatty(i) for i in [0,1,2])
assert not os.getenv("SHOULD_BE_PRIVATE")
cli = os.path.basename(sys.argv[0])
with open(os.environ["MOCK_SIGNINS"], "a") as log:
    log.write(json.dumps([cli, sys.argv[1:], os.getenv("CODEX_HOME")]) + "\n")
print("NATIVE_READY", flush=True)
answer = input()
sys.exit({"temporary-code": 0, "cancel": 130}.get(answer, 1))
"#,
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn native(w: &Workspace) -> Vec<Value> {
    fs::read_to_string(w.dir.path().join("native.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn sign_in_plans_are_non_executing_and_support_cli_names_and_registry_ids() {
    let w = Workspace::new();
    for (id, command) in [
        ("grok", "grok login"),
        ("grok-build", "grok login"),
        ("grock", "grok login"),
        ("cursor", "cursor-agent login"),
        ("cursor-agent", "cursor-agent login"),
        ("claude", "claude auth login"),
        ("codex", "codex login"),
        ("gemini", "gemini"),
        ("opencode", "opencode auth login"),
        ("antigravity", "agy login"),
        ("github-copilot-cli", "copilot login"),
        ("fast-agent-acp", "fast-agent auth provider login"),
        ("goose", "goose configure"),
        ("poolside", "pool login"),
        ("minimax-code", "mcode login"),
        ("kilo", "kilo account login"),
        ("kimi", "kimi login"),
        ("qoder", "qodercli login"),
        ("kiro", "kiro-cli login"),
        ("amp-acp", "amp login"),
        ("auggie", "auggie auth login"),
        ("cline", "cline auth"),
        ("glab", "glab auth login"),
        ("devin", "devin auth login"),
        ("qwen-code", "qwen"),
        ("claude-acp", "claude auth login"),
        ("gitlab-duo", "glab auth login"),
        ("factory-droid", "droid"),
        ("mistral-vibe", "vibe --setup"),
        ("cortex-code", "cortex auth login"),
        ("muse-code", "muse login"),
        ("muse", "muse login"),
        ("kimi-code", "kimi login"),
        ("ante", "ante auth login"),
        ("command-code", "command-code login"),
        ("hermes", "hermes auth"),
        ("mercury", "mercury acp --login"),
        ("openclaw", "openclaw models auth add"),
        ("openhands", "openhands login"),
        ("wrongstack", "wstack auth"),
        ("codebuddy-code", "codebuddy"),
        ("bob", "bob"),
        ("dirac", "dirac auth"),
        ("vtcode", "vtcode"),
        ("dimcode", "dim auth login"),
        ("kimchi", "kimchi"),
        ("pi-acp", "pi"),
        ("autohand", "autohand"),
        ("junie", "junie"),
    ] {
        let out = w.run(&["login", id, "--json"]);
        success(&out);
        let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(plan[0]["command"], command, "{id}");
    }
    for bad in ["fake;echo", "/tmp/codex", "unknown-agent"] {
        assert!(!w.run(&["login", "--list", "--", bad]).status.success());
    }
    assert!(native(&w).is_empty() && w.log().is_empty());
}

#[test]
fn a_chat_button_can_only_start_its_still_pending_cli_and_shared_profiles() {
    let mut w = Workspace::new();
    w.config.agents.clear();
    for id in ["claude", "codex"] {
        install(&w, id);
        let mut agent = orochi::harness::known().get(id).unwrap().agent();
        agent.command = w
            .dir
            .path()
            .join("data/toolchain/bin")
            .join(id)
            .display()
            .to_string();
        w.config.agents.push(agent);
        w.store().request_login(id).unwrap();
    }
    let mut reviewer = w.config.agents[1].clone();
    reviewer.id = "reviewer".into();
    w.config.agents.push(reviewer);
    let cli = w.store();
    cli.request_login("reviewer").unwrap();
    let first = cli.login_requests().unwrap()["reviewer"].to_string();
    cli.request_login("reviewer").unwrap();
    let at = cli.login_requests().unwrap()["reviewer"].to_string();
    assert_ne!(first, at);
    let click = |observed: &str, actions: &[(&str, &str)]| {
        terminal(
            &w,
            &["login", "--pending-at", observed, "--", "reviewer"],
            actions,
        )
    };
    success(&click(&first, &[]));
    assert!(
        native(&w).is_empty(),
        "an older button cannot renew a login"
    );
    success(&click(&at, &[("NATIVE_READY", "temporary-code\n")]));
    assert_eq!(native(&w), [json!(["codex", ["login"], null])]);
    assert_eq!(
        cli.login_requests().unwrap().keys().collect::<Vec<_>>(),
        ["claude"]
    );
    success(&click(&at, &[]));
    assert_eq!(
        native(&w).len(),
        1,
        "another open window cannot renew a resolved request"
    );
    assert!(!w.run(&["login", "--pending-at", &at]).status.success());
    assert!(
        !w.run(&["login", "--pending-at", &at, "claude", "codex"])
            .status
            .success()
    );
}

#[test]
fn explicit_and_interactive_provider_selection_keep_native_accounts_separate() {
    let mut w = Workspace::new();
    install(&w, "fast-agent");
    let out = terminal(
        &w,
        &["login", "fast-agent"],
        &[
            ("Choose the fast-agent provider", "1\n"),
            ("NATIVE_READY", "temporary-code\n"),
        ],
    );
    success(&out);
    assert_eq!(
        native(&w),
        [json!([
            "fast-agent",
            ["auth", "provider", "login", "xai"],
            null
        ])]
    );
    w.config.agents.clear();
    for (name, command, args) in [
        ("xai", "fast-agent-acp", vec![]),
        ("copilot", "fast-agent-acp", vec![]),
        ("writer", "mcode", vec!["acp", "--profile", "writing"]),
        ("review", "mcode", vec!["acp", "--profile=review"]),
        ("duplicate", "mcode", vec!["acp", "--profile=review"]),
    ] {
        w.config.agents.push(orochi::config::AgentConfig::preset(
            name,
            orochi::types::Provider::new(name).unwrap(),
            command,
            &args,
        ));
        w.store().request_login(name).unwrap();
    }
    let plan = w.run(&["--json", "login"]);
    success(&plan);
    let entries: Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(entries[0]["command"], "fast-agent auth provider login xai");
    assert_eq!(
        entries[1]["command"],
        "fast-agent auth provider login copilot"
    );
    assert_eq!(entries[2]["agents"], json!(["writer"]));
    assert_eq!(entries[3]["agents"], json!(["review", "duplicate"]));
    assert!(!String::from_utf8_lossy(&plan.stdout).contains("writing"));
}

#[test]
fn a_native_configuration_always_signs_in_with_its_cli_even_with_the_bridge_installed() {
    let mut w = Workspace::new();
    let bin = w.dir.path().join("data/toolchain/bin");
    let mut expected = vec![];
    w.config.agents.clear();
    for (cli, bridge, args) in [
        ("claude", "claude-agent-acp", json!(["auth", "login"])),
        ("codex", "codex-acp", json!(["login"])),
    ] {
        install(&w, cli);
        install(&w, bridge);
        let mut agent = orochi::harness::known().get(cli).unwrap().agent();
        agent.command = bin.join(cli).display().to_string();
        w.config.agents.push(agent);
        w.store().request_login(cli).unwrap();
        expected.push(json!([cli, args, null]));
    }
    let ok = ("NATIVE_READY", "temporary-code\n");
    success(&terminal(&w, &["login"], &[ok, ok]));
    assert_eq!(native(&w), expected);
    assert!(w.store().login_requests().unwrap().is_empty());
    fs::remove_file(bin.join("claude")).unwrap();
    let out = terminal(&w, &["login", "claude"], &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("claude is not installed"));
    assert_eq!(native(&w), expected);
}

#[test]
fn a_completed_sign_in_cannot_erase_a_later_request_in_another_window() {
    let w = Workspace::new();
    let console = w.store();
    let desktop = w.store();
    console.request_login("test").unwrap();
    let observed = desktop.login_requests().unwrap()["test"];
    desktop.signed_in("test", observed - 1).unwrap();
    assert_eq!(console.login_requests().unwrap()["test"], observed);
    desktop.signed_in("test", observed).unwrap();
    assert!(console.login_requests().unwrap().is_empty());
}

#[test]
fn one_batch_runs_each_distinct_official_login_once_and_keeps_failed_accounts() {
    let mut w = Workspace::new();
    let profiles = [
        ("writer", "codex"),
        ("review", "codex"),
        ("alternate", "codex"),
        ("claude", "claude"),
        ("grok-build", "grok-build"),
        ("cursor", "cursor"),
    ];
    w.config.agents.clear();
    for (id, harness) in profiles {
        let mut agent = fixture(id, "success", "sol-test", &w.dir.path().join("agent.jsonl"));
        agent.harness = Some(harness.into());
        agent.env.insert(
            "SHOULD_BE_PRIVATE".into(),
            "sensitive-profile-secret".into(),
        );
        if id == "alternate" {
            agent.env.insert(
                "CODEX_HOME".into(),
                w.dir.path().join("separate-profile").display().to_string(),
            );
        }
        w.config.agents.push(agent);
        w.store().request_login(id).unwrap();
    }
    for name in ["codex", "claude", "grok", "cursor-agent"] {
        install(&w, name);
    }
    let plan = w.run(&["login", "--json"]);
    success(&plan);
    let text = String::from_utf8(plan.stdout).unwrap();
    assert!(!text.contains("sensitive-profile-secret") && !text.contains("separate-profile"));
    let plan: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(plan.as_array().unwrap().len(), 5);
    assert_eq!(
        plan[0],
        json!({"agents":["writer","review"],"command":"codex login"})
    );
    let ok = ("NATIVE_READY", "temporary-code\n");
    let out = terminal(
        &w,
        &["login"],
        &[ok, ok, ("NATIVE_READY", "fail\n"), ok, ok],
    );
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("unfinished for claude"),
        "{out:?}"
    );
    assert_eq!(
        native(&w),
        vec![
            json!(["codex", ["login"], null]),
            json!(["codex", ["login"], w.dir.path().join("separate-profile")]),
            json!(["claude", ["auth", "login"], null]),
            json!(["grok", ["login"], null]),
            json!(["cursor-agent", ["login"], null]),
        ]
    );
    assert_eq!(
        w.store()
            .login_requests()
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
        ["claude"]
    );
    w.store().request_login("cursor").unwrap();
    let out = terminal(&w, &["login"], &[("NATIVE_READY", "cancel\n")]);
    assert!(!out.status.success());
    assert_eq!(native(&w).len(), 6, "cancel stops the batch");
    assert_eq!(w.store().login_requests().unwrap().len(), 2);
    success(&terminal(&w, &["login", "--", "claude"], &[ok]));
    assert_eq!(
        w.store()
            .login_requests()
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
        ["cursor"]
    );
    assert!(w.log().is_empty());
}

#[test]
fn a_batch_can_start_before_an_error_and_validates_every_name_first() {
    let mut w = Workspace::new();
    for name in ["grok", "cursor-agent"] {
        install(&w, name);
    }
    for id in ["cursor", "grok-build", "claude"] {
        w.config
            .agents
            .push(orochi::harness::known().get(id).unwrap().agent());
    }
    let ok = ("NATIVE_READY", "temporary-code\n");
    let dry = terminal(&w, &["login", "--all", "--list"], &[]);
    success(&dry);
    let plans = String::from_utf8_lossy(&dry.stdout);
    assert!(
        plans.contains("cursor-agent login") && plans.contains("grok login"),
        "{plans}"
    );
    assert!(
        !plans.contains("claude") && !plans.contains("test"),
        "{plans}"
    );
    for args in [
        vec!["login", "grok", "bad;command"],
        vec!["login", "grok", "missing-user-agent"],
        vec!["login", "grok", "--all"],
    ] {
        assert!(!terminal(&w, &args, &[]).status.success());
    }
    assert!(native(&w).is_empty());
    success(&terminal(
        &w,
        &["login", "grok", "cursor", "grok-build"],
        &[ok, ok],
    ));
    assert_eq!(
        native(&w),
        [
            json!(["grok", ["login"], null]),
            json!(["cursor-agent", ["login"], null])
        ]
    );
    success(&terminal(&w, &["login", "--all"], &[ok, ok]));
    assert_eq!(native(&w).len(), 4);
    assert!(
        w.log().is_empty(),
        "a bulk sign-in must not probe arbitrary ACP servers"
    );
    let out = terminal(
        &w,
        &["chat"],
        &[
            ("What would you like to work on?", "/login grok cursor\r"),
            ok,
            ok,
            ("Sign-in command finished", "/exit\r"),
        ],
    );
    success(&out);
    assert_eq!(native(&w).len(), 6);
    assert!(!w.log().contains("session/prompt"));
}

#[test]
fn local_chat_lends_the_keyboard_to_the_cli_and_restores_it_without_sending_a_prompt() {
    let mut w = Workspace::new();
    install(&w, "codex");
    w.config.agents[0].harness = Some("codex".into());
    w.store().request_login("test").unwrap();
    let pipe = chat_with(&w, &[], "/login\n");
    success(&pipe);
    assert!(String::from_utf8_lossy(&pipe.stderr).contains("No sign-in was started"));
    assert!(!w.run(&["login"]).status.success());
    assert!(native(&w).is_empty());
    let out = terminal(
        &w,
        &["chat"],
        &[
            ("What would you like to work on?", "/login\r"),
            ("NATIVE_READY", "temporary-code\n"),
            ("Sign-in command finished", "/exit\r"),
        ],
    );
    success(&out);
    assert_eq!(native(&w).len(), 1);
    assert!(w.store().login_requests().unwrap().is_empty());
    assert!(!w.log().contains("session/prompt"));
    for entry in fs::read_dir(w.dir.path().join("data")).unwrap().flatten() {
        if entry.path().is_file() {
            assert!(
                !fs::read(entry.path())
                    .unwrap()
                    .windows(b"temporary-code".len())
                    .any(|w| w == b"temporary-code")
            );
        }
    }
}

fn acp(methods: Value) -> Workspace {
    let mut w = Workspace::new();
    w.config.agents[0]
        .env
        .insert("MOCK_AUTH_METHODS".into(), methods.to_string());
    w.store().request_login("test").unwrap();
    w
}

fn requests(w: &Workspace) -> Vec<Value> {
    w.log()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn an_agent_can_offer_its_own_oauth_flow_without_a_native_recipe() {
    let mut w = acp(json!([
        {"id":"key","type":"env_var","name":"Key","vars":[]},
        {"id":"oauth","name":"Browser sign-in"},
        {"id":"device","type":"agent","name":"Device code"}
    ]));
    w.config.agents[0]
        .env
        .insert("MOCK_TOUCH".into(), "login-cwd".into());
    success(&terminal(
        &w,
        &["login"],
        &[("Choose a sign-in method", "2\n")],
    ));
    let trace = requests(&w);
    assert_eq!(trace.len(), 2, "{trace:?}");
    assert_eq!(trace[0]["method"], "initialize");
    assert_eq!(
        trace[0]["params"]["clientCapabilities"]["auth"]["terminal"],
        true
    );
    assert_eq!(trace[1]["method"], "authenticate");
    assert_eq!(trace[1]["params"]["methodId"], "device");
    assert!(!w.dir.path().join("login-cwd").exists());
    assert!(!w.dir.path().join("repo/login-cwd").exists());
    assert!(w.store().login_requests().unwrap().is_empty());
}

#[test]
fn a_pending_login_honours_acp_status_but_a_named_login_can_renew_an_existing_sign_in() {
    for (state, capability, explicit, expected) in [
        ("authenticated", "{}", false, "initialize auth/status"),
        ("not_required", "{}", false, "initialize auth/status"),
        (
            "authenticated",
            "{}",
            true,
            "initialize authenticate auth/status",
        ),
        (
            "_new_state",
            "{}",
            false,
            "initialize auth/status authenticate auth/status",
        ),
        (
            "unknown",
            "{}",
            false,
            "initialize auth/status authenticate auth/status",
        ),
        (
            "unauthenticated",
            "{}",
            false,
            "initialize auth/status authenticate auth/status",
        ),
        ("authenticated", "null", false, "initialize authenticate"),
        ("authenticated", "true", false, "initialize authenticate"),
    ] {
        let mut w = acp(json!([{"id":"oauth","name":"Browser"}]));
        w.config.agents[0].env.extend([
            ("MOCK_AUTH_STATUS".into(), state.into()),
            ("MOCK_AUTH_STATUS_CAP".into(), capability.into()),
            ("MOCK_AFTER_AUTH".into(), "authenticated".into()),
        ]);
        let args: &[&str] = if explicit {
            &["login", "test"]
        } else {
            &["login"]
        };
        let out = terminal(&w, args, &[]);
        success(&out);
        let trace = requests(&w);
        assert!(
            trace
                .iter()
                .map(|r| r["method"].as_str().unwrap())
                .eq(expected.split_whitespace()),
            "{trace:?}"
        );
        for call in trace.iter().filter(|r| r["method"] == "auth/status") {
            assert_eq!(call["params"], json!({}));
        }
        assert!(!String::from_utf8_lossy(&out.stdout).contains("private@example.invalid"));
        assert!(w.store().login_requests().unwrap().is_empty());
    }
}

#[test]
fn a_still_unauthenticated_agent_or_terminal_cannot_clear_the_pending_request() {
    for method in [
        json!({"id":"oauth","name":"Browser"}),
        json!({"type":"terminal","id":"cli","name":"Local login","args":["--login"]}),
    ] {
        let mut w = acp(json!([method]));
        w.config.agents[0]
            .env
            .insert("MOCK_AUTH_STATUS".into(), "unauthenticated".into());
        let out = terminal(&w, &["login"], &[]);
        assert!(!out.status.success());
        let output = String::from_utf8_lossy(&out.stdout);
        assert!(output.contains("still requires sign-in"), "{output}");
        assert!(!output.contains("private@example.invalid"));
        assert_eq!(
            requests(&w)
                .iter()
                .filter(|r| r["method"] == "auth/status")
                .count(),
            2
        );
        assert_eq!(w.store().login_requests().unwrap().len(), 1);
        assert!(!w.log().contains("session/"));
    }
}

#[test]
fn acp_terminal_login_uses_the_same_command_then_reinitializes_without_authenticate() {
    let w = acp(
        json!([{"type":"terminal","id":"sign-in","name":"Login","args":["--login","two words"],"env":{"MOCK_LOGIN":"enabled"}}]),
    );
    success(&terminal(&w, &["login", "test"], &[]));
    let args = fs::read_to_string(w.dir.path().join("agent.jsonl.terminal")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&args).unwrap(),
        json!([["--login", "two words"], "enabled", true])
    );
    assert_eq!(
        requests(&w)
            .iter()
            .map(|r| r["method"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>(),
        ["initialize", "initialize"]
    );
    assert!(w.store().login_requests().unwrap().is_empty());
}

#[test]
fn cancelling_an_acp_terminal_stops_the_batch_and_keeps_every_open_request() {
    let mut w =
        acp(json!([{"type":"terminal","id":"account","name":"Sign in","args":["--login"]}]));
    w.config.agents[0]
        .env
        .insert("MOCK_TERMINAL_STATUS".into(), "130".into());
    w.config
        .agents
        .push(orochi::harness::known().get("cursor").unwrap().agent());
    w.store().request_login("cursor").unwrap();
    install(&w, "cursor-agent");
    let out = terminal(&w, &["login"], &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("sign-in cancelled"));
    assert_eq!(requests(&w).len(), 1);
    assert!(native(&w).is_empty());
    assert_eq!(w.store().login_requests().unwrap().len(), 2);
}

#[test]
fn unsupported_or_failed_sign_in_stays_pending_and_never_starts_a_session() {
    for method in [
        json!({"type":"env_var","id":"key","name":"Key","vars":[]}),
        json!({"type":"unknown","id":"future","name":"Unknown"}),
        json!({"type":"terminal","id":"invalid","name":"Login","args":[null, "--login"]}),
        json!({"type":"terminal","id":"path","name":"Login","args":["--login"],"env":{"PATH":"/tmp"}}),
        json!({"type":"terminal","id":"eval","name":"Login","args":["-c","exit 0"]}),
        json!({"type":"terminal","id":"token","name":"Login","args":["--token=private-auth-detail"]}),
        json!({"id":"oauth","name":"Browser"}),
    ] {
        let mut w = acp(json!([method]));
        w.config.agents[0]
            .env
            .insert("MOCK_AUTH_REFUSED".into(), "1".into());
        let out = terminal(&w, &["login"], &[]);
        assert!(!out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("private-auth-detail"));
        assert_eq!(w.store().login_requests().unwrap().len(), 1);
        assert!(!w.dir.path().join("agent.jsonl.terminal").exists());
        assert!(!w.log().contains("session/"));
    }
}

#[test]
fn cursor_and_grok_reuse_cli_credentials_on_each_acp_connection_before_session_creation() {
    for (harness, key, method) in [
        ("cursor", "", "cursor_login"),
        ("grok-build", "", "cached_token"),
        ("grok-build", "fixture-xai-private", "xai.api_key"),
    ] {
        let mut w = Workspace::new();
        // What is tested happens as an agent starts for the second message.
        w.config.scheduler.keep_warm_secs = 0;
        let agent = &mut w.config.agents[0];
        agent.harness = Some(harness.into());
        agent.env.insert("XAI_API_KEY".into(), key.into());
        agent.env.insert(
            "MOCK_AUTH_METHODS".into(),
            json!([
                {"id":"browser","name":"Sign in interactively"},
                {"id":"cursor_login","name":"Cursor Login"},
                {"id":"cached_token","name":"Grok cached"},
                {"id":"xai.api_key","name":"Grok key"},
            ])
            .to_string(),
        );
        success(&chat_with(
            &w,
            &["--agent", "test"],
            "Write a greeting\nmake it shorter\n",
        ));
        assert!(!w.log().contains("fixture-xai-private"));
        let trace = requests(&w);
        let mut connections = 0;
        for (index, row) in trace.iter().enumerate() {
            if row["method"] == "initialize" {
                connections += 1;
                assert_eq!(trace[index + 1]["method"], "authenticate");
                let params = &trace[index + 1]["params"];
                assert_eq!(params["methodId"], method);
                assert_eq!(
                    params["_meta"]["headless"].as_bool(),
                    (harness == "grok-build").then_some(true)
                );
                assert!(matches!(
                    trace[index + 2]["method"].as_str(),
                    Some("session/load" | "session/new")
                ));
            }
        }
        assert_eq!(connections, 2);
        assert_eq!(
            trace
                .iter()
                .filter(|r| r["method"] == "authenticate")
                .count(),
            connections
        );
    }
}

#[test]
fn only_a_declared_and_advertised_non_interactive_method_can_run_during_discovery() {
    for (harness, methods) in [
        (None, json!([{"id":"cursor_login","name":"Untrusted"}])),
        (
            Some("cursor"),
            json!([{"id":"cursor_login","type":"terminal","name":"Log in","args":["--login"]}]),
        ),
        (
            Some("grok-build"),
            json!([{"id":"xai.api_key","name":"Missing key"},{"id":"signin","name":"Interactive"}]),
        ),
    ] {
        let mut w = Workspace::new();
        w.config.agents[0].harness = harness.map(str::to_owned);
        w.config.agents[0]
            .env
            .insert("XAI_API_KEY".into(), "".into());
        w.config.agents[0]
            .env
            .insert("MOCK_AUTH_METHODS".into(), methods.to_string());
        success(&w.run(&["--dry-run", "--agent", "test", "Write a greeting"]));
        assert!(w.log().contains("session/new"));
        assert!(!w.log().contains("authenticate"));
        assert!(!w.log().contains("session/prompt"));
        assert!(!w.dir.path().join("agent.jsonl.terminal").exists());
    }
}

#[test]
fn a_rejected_cached_login_asks_the_person_without_a_session_or_another_agent() {
    let mut w = Workspace::new();
    w.config.agents[0].harness = Some("cursor".into());
    w.config.agents[0].env.extend([
        (
            "MOCK_AUTH_METHODS".into(),
            json!([{"id":"cursor_login","name":"Cursor Login"}]).to_string(),
        ),
        ("MOCK_AUTH_REFUSED".into(), "yes".into()),
    ]);
    w.config.agents.push(fixture(
        "spare",
        "success",
        "sol-test",
        &w.dir.path().join("spare.jsonl"),
    ));
    let out = chat_with(&w, &["--agent", "test"], "Write a greeting\n");
    // A pipe fails on discovery, while a TTY or desktop host stays open.
    assert!(!out.status.success());
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        log.contains("cursor-agent login") && log.contains("/login"),
        "{log}"
    );
    assert!(!log.contains("private-auth-detail"));
    assert_eq!(requests(&w).len(), 2);
    assert!(!w.dir.path().join("spare.jsonl").exists());
    assert!(w.store().login_requests().unwrap().contains_key("test"));
}

#[test]
fn acp_editors_can_launch_the_same_sign_in_batch_without_ever_receiving_a_credential() {
    for mode in ["auth", "level-standard-auth"] {
        let mut w = Workspace::new();
        install(&w, "codex");
        w.config.agents[0].harness = Some("codex".into());
        w.config.agents[0].env.insert(
            "MOCK_ERROR".into(),
            json!({"code":-32000,"message":"fixture-private-value"}).to_string(),
        );
        drop(w.command());
        let home = w.dir.path();
        let reply = Command::new("python3")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gateway_client.py"))
            .args([mode, env!("CARGO_BIN_EXE_orochi")])
            .arg(home.join("config.toml"))
            .arg(home.join("data"))
            .arg(home.join("repo"))
            .output()
            .unwrap();
        success(&reply);
        assert!(!String::from_utf8_lossy(&reply.stdout).contains("fixture-private-value"));
        assert!(w.store().login_requests().unwrap().contains_key("test"));
        assert!(native(&w).is_empty());
        success(&terminal(
            &w,
            &["serve", "--login"],
            &[("NATIVE_READY", "temporary-code\n")],
        ));
        assert_eq!(native(&w), vec![json!(["codex", ["login"], null])]);
        assert!(w.store().login_requests().unwrap().is_empty());
    }
}

#[test]
fn a_v2_agent_can_offer_a_login_without_opening_a_session_or_spending_a_prompt() {
    let mut w = Workspace::new();
    let mut agent = super::v2_fixture("test", &w.dir.path().join("agent.jsonl"));
    agent.enabled = false;
    w.config.agents = vec![agent];
    w.store().request_login("test").unwrap();
    success(&terminal(&w, &["login", "test"], &[]));
    let trace = requests(&w);
    assert_eq!(
        trace
            .iter()
            .map(|r| r["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["initialize", "auth/login", "auth/status"]
    );
    assert_eq!(trace[1]["params"]["methodId"], "official");
    assert!(w.store().login_requests().unwrap().is_empty());
}
