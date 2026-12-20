#![cfg(unix)]
//! The harnesses Orochi manages, as files: what the bundled descriptors say, how an agent entry
//! finds its own, what the conformance check reads from an agent, and what the ACP registry may
//! put in.
use orochi::{
    config::{AgentConfig, Config, LeanConfig},
    harness::{self, Harness, Set, registry},
    types::Provider,
};
use serde_json::json;
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
};

#[test]
fn the_presets_are_the_bundled_harnesses_marked_so_in_the_order_they_always_had() {
    let set = Set::bundled();
    let presets = set.presets();
    let shape: Vec<(&str, &str, Vec<&str>, bool)> = presets
        .iter()
        .map(|a| {
            (
                a.id.as_str(),
                a.command.as_str(),
                a.args.iter().map(String::as_str).collect(),
                a.web,
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            ("codex", "codex-acp", vec![], true),
            ("claude", "claude-agent-acp", vec![], true),
            ("antigravity", "agy_acp_server.par", vec![], false),
            ("opencode", "opencode", vec!["acp"], true),
        ]
    );
    assert_eq!(presets[3].provider, Provider::OPENCODE);
    // Gemini CLI is described and is no preset: Antigravity is its successor.
    assert!(!set.get("gemini").unwrap().preset);
    for harness in set.all() {
        harness.validate().unwrap();
        assert!(!harness.sources.is_empty(), "{} cites nothing", harness.id);
    }
}

#[test]
fn an_agent_entry_finds_its_harness_by_its_command_then_its_id_and_a_named_one_wins() {
    let set = Set::bundled();
    let by_command = AgentConfig::preset("work", Provider::ANTHROPIC, "/opt/bin/claude", &[]);
    assert_eq!(set.of(&by_command).unwrap().id, "claude");
    // The same id under another provider is somebody else's agent.
    let fixture = AgentConfig::preset("claude", Provider::OPENAI, "python3", &["mock.py"]);
    assert!(set.of(&fixture).is_none());
    let by_id = AgentConfig::preset("claude", Provider::ANTHROPIC, "/opt/wrapper.sh", &[]);
    assert_eq!(set.of(&by_id).unwrap().id, "claude");
    // A second account of the same CLI is named after it, and is that CLI: a whole word of
    // the id under the same provider, never a fragment and never another vendor's.
    let second = AgentConfig::preset("work-codex", Provider::OPENAI, "/opt/wrapper.sh", &[]);
    assert_eq!(set.of(&second).unwrap().id, "codex");
    let fragment = AgentConfig::preset("codexer", Provider::OPENAI, "/opt/wrapper.sh", &[]);
    assert!(set.of(&fragment).is_none());
    let other = AgentConfig::preset("work-codex", Provider::ANTHROPIC, "/opt/wrapper.sh", &[]);
    assert!(set.of(&other).is_none());
    let mut named = AgentConfig::preset("mine", Provider::OPENAI, "/opt/wrapper.sh", &[]);
    assert!(set.of(&named).is_none());
    named.harness = Some("codex".into());
    assert_eq!(set.of(&named).unwrap().id, "codex");
    // A wrapper that names its harness is asked a bare question in that harness's words.
    assert_eq!(named.lean_session(), LeanConfig::known("codex-acp"));
    assert!(!named.lean_session().is_empty());
}

#[test]
fn a_limit_is_read_in_the_providers_own_words_and_an_unknown_provider_against_all_of_them() {
    let set = Set::bundled();
    assert!(set.limits(Provider::GOOGLE).contains(&"resource_exhausted"));
    assert!(!set.limits(Provider::GOOGLE).contains(&"insufficient_quota"));
    let unknown = set.limits(Provider::new("acme").unwrap());
    assert!(unknown.contains(&"resource_exhausted") && unknown.contains(&"insufficient_quota"));
    assert!(set.model_scoped(Provider::OPENCODE));
    assert!(!set.model_scoped(Provider::ANTHROPIC));
}

#[test]
fn an_agent_a_harness_runs_inside_a_tool_call_is_read_where_its_descriptor_says_it_is() {
    let set = Set::bundled();
    let task = set.nested(&json!({"claudeCode": {"toolName": "Task"}}));
    assert!(task.starts_agent && task.parent.is_none());
    let inner = set.nested(&json!({"claudeCode": {"toolName": "Read", "parentToolUseId": "t1"}}));
    assert_eq!(inner.parent.as_deref(), Some("t1"));
    assert!(!inner.starts_agent);
    // Another harness's `_meta` is its own namespace and says nothing here.
    assert_eq!(
        set.nested(&json!({"other": {"toolName": "Task"}})),
        Default::default()
    );
    assert_eq!(set.nested(&serde_json::Value::Null), Default::default());
    // A harness that says it elsewhere is read there, with no code naming it.
    let mut acme = Harness::parse(ADDED).unwrap();
    acme.subagents.parent = Some("acme.parent".into());
    acme.subagents.name = Some("acme.tool".into());
    acme.subagents.tools = vec!["spawn".into()];
    let data = tempfile::tempdir().unwrap();
    harness::save(data.path(), &acme).unwrap();
    let nested = Set::read(data.path()).nested(&json!({"acme": {"tool": "spawn", "parent": "p9"}}));
    assert!(nested.starts_agent);
    assert_eq!(nested.parent.as_deref(), Some("p9"));
}

const ADDED: &str = r#"
id = "acme"
name = "Acme Agent"
provider = "acme"
command = "acme-acp"
args = ["--acp"]
preset = true

[adapter]
npm = "@acme/agent"
version = "1.2.3"

[errors]
limit = ["acme is out of credits"]
"#;

#[test]
fn an_installed_descriptor_adds_a_preset_or_replaces_a_bundled_one_and_a_broken_file_is_only_named()
{
    let data = tempfile::tempdir().unwrap();
    let directory = harness::directory(data.path());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("acme.toml"), ADDED).unwrap();
    let mut codex = (*Set::bundled().get("codex").unwrap()).clone();
    codex.adapter.as_mut().unwrap().version = "9.9.9".into();
    harness::save(data.path(), &codex).unwrap();
    std::fs::write(directory.join("broken.toml"), "id = 'broken'\n").unwrap();
    // A file is named after its harness, so one cannot quietly stand in for another.
    std::fs::write(
        directory.join("other.toml"),
        ADDED.replace("acme", "claude").replace("Acme", "Claude"),
    )
    .unwrap();

    let set = Set::read(data.path());
    let presets = set.presets();
    let ids: Vec<&str> = presets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["codex", "claude", "antigravity", "opencode", "acme"]);
    assert_eq!(
        set.get("codex").unwrap().adapter.as_ref().unwrap().version,
        "9.9.9"
    );
    assert_eq!(set.get("claude").unwrap().command, "claude-agent-acp");
    assert_eq!(
        set.limits(Provider::new("acme").unwrap()),
        ["acme is out of credits"]
    );
    let named: Vec<String> = set
        .problems
        .iter()
        .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(named, ["broken.toml", "other.toml"]);

    assert!(
        harness::remove(data.path(), "claude")
            .unwrap_err()
            .to_string()
            .contains("built in")
    );
    harness::remove(data.path(), "acme").unwrap();
    assert!(Set::read(data.path()).get("acme").is_none());
}

#[test]
fn a_descriptor_that_could_run_or_carry_something_it_does_not_say_is_refused() {
    let refused = |edit: &dyn Fn(&mut Harness)| {
        let mut harness = Harness::parse(ADDED).unwrap();
        edit(&mut harness);
        harness.validate().is_err()
    };
    assert!(refused(&|h| h.command = "bin/acme-acp".into()));
    for line in [
        "other-agent login",
        "acme-acp login; echo",
        "acme-acp --eval code",
        "acme-acp --prompt text",
        "acme-acp login --token secret",
    ] {
        assert!(refused(&|h| h.signin.login = Some(line.into())), "{line}");
    }
    assert!(!refused(&|h| h.signin.login = Some("acme-acp login".into())));
    assert!(refused(&|h| {
        h.command = "bash".into();
        h.signin.login = Some("bash login".into());
    }));
    assert!(refused(&|h| h.id = "../acme".into()));
    assert!(refused(
        &|h| h.adapter.as_mut().unwrap().npm = Some("--prefix=/tmp".into())
    ));
    assert!(refused(
        &|h| h.adapter.as_mut().unwrap().version = "1.2.3 && rm".into()
    ));
    assert!(refused(
        &|h| h.signin.files = vec!["../.ssh/id_ed25519".into()]
    ));
    assert!(refused(&|h| h.signin.files = vec!["/etc/passwd".into()]));
    assert!(refused(&|h| h.errors.limit = vec!["Usage Limit".into()]));
    let archive = |url: &str, sha: &str, cmd: &str| harness::Archive {
        archive: url.into(),
        sha256: sha.into(),
        cmd: cmd.into(),
    };
    let sum = "a".repeat(64);
    let with = |a: harness::Archive| {
        refused(&move |h| {
            let adapter = h.adapter.as_mut().unwrap();
            adapter.npm = None;
            adapter.binary = [("darwin-aarch64".to_owned(), a.clone())].into();
        })
    };
    assert!(!with(archive(
        "https://example.com/a.tar.gz",
        &sum,
        "./acme-acp"
    )));
    assert!(with(archive(
        "http://example.com/a.tar.gz",
        &sum,
        "./acme-acp"
    )));
    assert!(with(archive(
        "https://example.com/a.tar.gz",
        "",
        "./acme-acp"
    )));
    assert!(with(archive(
        "https://example.com/a.tar.gz",
        &sum,
        "../../bin/sh"
    )));
    // An unknown key is a mistake in the file, not something to read past.
    assert!(Harness::parse(&format!("{ADDED}\n[surprise]\nx = 1\n")).is_err());
}

fn entry(distribution: serde_json::Value) -> registry::Entry {
    serde_json::from_value(json!({
        "id": "acme-agent", "name": "Acme", "version": "2.0.1", "description": "d",
        "repository": "https://example.com/acme", "distribution": distribution,
    }))
    .unwrap()
}
fn entry_named(id: &str, distribution: serde_json::Value) -> registry::Entry {
    serde_json::from_value(json!({
        "id": id, "name": id, "version": "1.0.0", "description": "d",
        "distribution": distribution,
    }))
    .unwrap()
}

#[test]
fn a_registry_entry_becomes_a_descriptor_only_where_it_is_pinned_and_can_be_verified() {
    let platform = harness::platform().expect("a platform the registry names");
    let sum = "b".repeat(64);

    let npm = entry(
        json!({"npx": {"package": "@acme/agent@2.0.1", "args": ["--acp"],
        "env": {"ACME_NO_UPDATE": "1"}}}),
    );
    assert_eq!(npm.way(), registry::Way::Npm);
    let described = registry::describe(&npm, None).unwrap();
    let adapter = described.adapter.as_ref().unwrap();
    assert_eq!(
        (adapter.npm.as_deref(), adapter.version.as_str()),
        (Some("@acme/agent"), "2.0.1")
    );
    assert_eq!(described.args, ["--acp"]);
    assert_eq!(described.env["ACME_NO_UPDATE"], "1");
    assert_eq!(described.provider, Provider::new("acme-agent").unwrap());
    assert!(described.preset && described.registry.is_some());
    // A package with no version could be anything tomorrow.
    assert!(registry::describe(&entry(json!({"npx": {"package": "@acme/agent"}})), None).is_err());

    let archive = entry(json!({"binary": {
        platform.clone(): {"archive": "https://example.com/acme.tar.gz", "cmd": "./bin/acme", "sha256": sum.to_uppercase()},
        "plan9-mips": {"archive": "https://example.com/other.tar.gz", "cmd": "./acme"},
    }}));
    assert_eq!(archive.way(), registry::Way::Archive);
    let described = registry::describe(&archive, Provider::new("acme")).unwrap();
    assert_eq!(described.command, "acme");
    assert_eq!(described.provider, Provider::new("acme").unwrap());
    let binary = &described.adapter.as_ref().unwrap().binary;
    assert_eq!(binary.len(), 1, "an archive with no checksum is not kept");
    assert_eq!(binary[&platform].sha256, sum);

    let unsummed = entry(json!({"binary": {platform.clone(): {
        "archive": "https://example.com/acme.tar.gz", "cmd": "./acme"}}}));
    let refusal = registry::describe(&unsummed, None).unwrap_err().to_string();
    assert!(refusal.contains("without a checksum") && refusal.contains("https://example.com/acme"));
    // Unverifiable where an npm package is also offered: the package is taken.
    let either = entry(
        json!({"npx": {"package": "acme@2.0.1"}, "binary": {platform: {
        "archive": "https://example.com/acme.tar.gz", "cmd": "./acme"}}}),
    );
    assert_eq!(either.way(), registry::Way::Npm);

    // A Python package at an exact version is installed from wheels; a loose one is not.
    let python = entry(json!({"uvx": {"package": "acme-agent[cli]==2.0.1", "args": ["acp"]}}));
    assert_eq!(python.way(), registry::Way::Python);
    let described = registry::describe(&python, None).unwrap();
    let adapter = described.adapter.as_ref().unwrap();
    assert_eq!(
        (
            adapter.pypi.as_deref(),
            adapter.version.as_str(),
            described.command.as_str()
        ),
        (Some("acme-agent"), "2.0.1", "acme-agent")
    );
    assert_eq!(described.args, ["acp"]);
    for loose in ["acme", "acme>=2", "acme==2.*"] {
        let loose = entry(json!({"uvx": {"package": loose}}));
        assert!(matches!(loose.way(), registry::Way::ByHand(_)), "{loose:?}");
        assert!(registry::describe(&loose, None).is_err());
    }

    let mut known =
        entry(json!({"npx": {"package": "@agentclientprotocol/claude-agent-acp@1.0.0"}}));
    known.id = "claude-acp".into();
    assert_eq!(known.way(), registry::Way::BuiltIn("claude"));
    assert!(
        registry::describe(&known, None)
            .unwrap_err()
            .to_string()
            .contains("built in")
    );
}

// --- Through the binary -------------------------------------------------------------------

struct Workspace {
    dir: tempfile::TempDir,
    config: Config,
}
impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("repo")).unwrap();
        let mut config = Config::default();
        config.discovery.auto_add = false;
        // The daily look reads the ACP registry; never from a test that did not point it at
        // its own.
        config.discovery.detect = false;
        config.research.enabled = false;
        config.decision.backend = Some(orochi::config::DecisionBackend::Off);
        config.mcp.keychain = false;
        config.mcp.sign_in = false;
        config.notify.mac = false;
        config.notify.keychain = false;
        config.browser.enabled = false;
        config.simulator.enabled = false;
        config.android.enabled = false;
        config.extensions.machine = false;
        config.quota.refresh_before_run = false;
        config.decision.keychain = false;
        config.scheduler.discovery_timeout_secs = 10;
        config.scheduler.prompt_timeout_secs = 20;
        config.agents = vec![];
        Self { dir, config }
    }
    fn fixture(&mut self, id: &str, env: &[(&str, &str)]) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
        let mut agent = AgentConfig::preset(id, Provider::new("fixture").unwrap(), "python3", &[]);
        agent.args = vec![script.to_string_lossy().into_owned()];
        agent.env.insert(
            "MOCK_LOG".into(),
            self.dir
                .path()
                .join(format!("{id}.jsonl"))
                .to_string_lossy()
                .into_owned(),
        );
        for (key, value) in env {
            agent.env.insert((*key).into(), (*value).into());
        }
        self.config.agents.push(agent);
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn command(&self) -> Command {
        let config = self.dir.path().join("config.toml");
        std::fs::write(&config, toml::to_string(&self.config).unwrap()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_orochi"));
        command.args([
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            self.data().to_str().unwrap(),
            "--cwd",
            self.dir.path().join("repo").to_str().unwrap(),
        ]);
        command
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}
fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
fn finding<'a>(report: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == key)
        .unwrap_or_else(|| panic!("no finding {key} in {report:#}"))
}

#[test]
fn a_check_reads_what_an_agent_advertises_and_says_what_orochi_does_about_each_answer() {
    let mut w = Workspace::new();
    w.fixture(
        "full",
        &[
            ("MOCK_MCP_HTTP", "1"),
            ("MOCK_EFFORT", "low,medium,persistent"),
            ("MOCK_TOUCH", "left-by-the-agent"),
        ],
    );
    w.fixture(
        "bare",
        &[
            ("MOCK_BEHAVIOR", "default_only"),
            ("MOCK_NO_LOAD", "1"),
            ("MOCK_NO_IMAGE", "1"),
        ],
    );
    let here = w.dir.path().join("repo");
    let output = w
        .command()
        .args(["--json", "agents", "check"])
        .current_dir(&here)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    // The agent is started in the empty folder its session is in, never where Orochi was
    // run from: one that keeps state beside itself (measured: fast-agent) left a folder in
    // the repository.
    assert!(!here.join("left-by-the-agent").exists());
    let reports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let (bare, full) = (&reports[0], &reports[1]);
    assert_eq!(
        (bare["agent"].as_str(), full["agent"].as_str()),
        (Some("bare"), Some("full"))
    );

    assert_eq!(full["name"], "fixture");
    assert_eq!(full["model_selector"], "config_option");
    assert_eq!(full["models"], json!(["sol-test", "astra-test"]));
    assert_eq!(full["load_session"], true);
    assert_eq!(full["mcp_http"], true);
    assert_eq!(finding(full, "session_load")["level"], "ok");
    assert_eq!(finding(full, "models")["level"], "ok");
    assert_eq!(finding(full, "modes")["level"], "ok");
    // No descriptor says how it is asked a bare question or what its figures cover.
    assert_eq!(finding(full, "lean")["level"], "gap");
    assert_eq!(finding(full, "usage")["level"], "note");
    assert!(
        full["turn"].is_null(),
        "nothing is asked unless --prompt is given"
    );

    assert_eq!(bare["model_selector"], "none");
    assert_eq!(bare["models"], json!(["agent-default"]));
    assert_eq!(finding(bare, "session_load")["level"], "gap");
    assert_eq!(finding(bare, "models")["level"], "gap");
    assert_eq!(finding(bare, "effort")["level"], "gap");
    assert_eq!(finding(bare, "images")["level"], "note");
    assert_eq!(finding(bare, "mcp_remote")["level"], "note");

    // Looking sent no prompt, and what was read is kept for the next reader.
    for id in ["full", "bare"] {
        let log = std::fs::read_to_string(w.dir.path().join(format!("{id}.jsonl"))).unwrap();
        assert!(
            log.contains("session/new") && !log.contains("session/prompt"),
            "{log}"
        );
        assert_eq!(harness::check::read(&w.data(), id).unwrap().agent, id);
    }
    // The session was opened in a folder of its own, never in the project.
    let log = std::fs::read_to_string(w.dir.path().join("full.jsonl")).unwrap();
    assert!(
        !log.contains(w.dir.path().join("repo").to_str().unwrap()),
        "{log}"
    );

    let shown = w.run(&["agents", "check", "full"]);
    let shown = text(&shown);
    assert!(shown.contains("full — fixture 1"), "{shown}");
    assert!(shown.contains("ok   loads its own sessions"), "{shown}");
    assert!(shown.contains("no descriptor (ACP only)"), "{shown}");
    assert!(
        !shown.lines().any(|line| line.starts_with("bare")),
        "{shown}"
    );
}

#[test]
fn a_spending_check_measures_a_turn_a_cancellation_and_a_reload_and_only_when_asked() {
    let mut w = Workspace::new();
    w.fixture(
        "stops",
        &[("MOCK_CANCELLABLE", "1"), ("MOCK_USAGE_UPDATES", "2")],
    );
    w.fixture("deaf", &[]);
    let output = w.run(&["--json", "agents", "check", "--prompt"]);
    assert!(output.status.success(), "{}", text(&output));
    let reports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let (deaf, stops) = (&reports[0], &reports[1]);

    let turn = &stops["turn"];
    assert_eq!(turn["replied"], true);
    assert_eq!(turn["usage"]["total_tokens"], 150);
    assert_eq!(turn["usage"]["requests"], 2);
    assert_eq!(turn["cancel"]["honoured"], true);
    assert_eq!(turn["loaded"], true);
    assert_eq!(finding(stops, "cancel")["level"], "ok");
    assert_eq!(finding(stops, "session_load_measured")["level"], "ok");
    assert_eq!(finding(stops, "usage_reported")["level"], "ok");
    let log = std::fs::read_to_string(w.dir.path().join("stops.jsonl")).unwrap();
    assert!(
        log.contains("session/cancel") && log.contains("session/load"),
        "{log}"
    );
    // The question names no project and is asked in an empty folder with nothing allowed.
    assert!(log.contains("Reply with the single word OK"), "{log}");

    // An agent that answers the whole of a turn it was told to stop is said to be one.
    assert_eq!(deaf["turn"]["cancel"]["honoured"], false);
    assert_eq!(finding(deaf, "cancel")["level"], "gap");
}

#[test]
fn a_check_that_needs_authentication_is_actionable_from_login_with_or_without_a_prompt() {
    for on_start in [true, false] {
        let mut w = Workspace::new();
        let mut args = vec!["agents", "check", "example"];
        if on_start {
            w.fixture("example", &[("MOCK_BEHAVIOR", "auth")]);
        } else {
            args.push("--prompt");
            w.fixture(
                "example",
                &[(
                    "MOCK_ERROR",
                    r#"{"code":401,"message":"private-auth-detail"}"#,
                )],
            );
        }
        let output = w.run(&args);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(
            text(&output).contains("/login example"),
            "{}",
            text(&output)
        );
        assert!(!text(&output).contains("private-auth-detail"));
        let pending = w.run(&["--json", "login"]);
        let requests: serde_json::Value = serde_json::from_slice(&pending.stdout).unwrap();
        assert_eq!(requests[0]["agents"], json!(["example"]));
    }
}

#[test]
fn an_agent_that_cannot_be_started_is_a_report_that_says_so_and_nothing_is_kept_of_it() {
    let mut w = Workspace::new();
    w.fixture("broken", &[("MOCK_BEHAVIOR", "broken")]);
    w.config.agents.push(AgentConfig::preset(
        "absent",
        Provider::new("fixture").unwrap(),
        "/nonexistent/acp-agent",
        &[],
    ));
    let output = w.run(&["--json", "agents", "check", "broken", "absent"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let reports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        reports[0]["failed"].as_str().unwrap().contains("not found"),
        "{reports:#?}"
    );
    assert!(reports[1]["failed"].is_string());
    assert!(harness::check::read(&w.data(), "broken").is_none());
    assert_eq!(w.run(&["agents", "check", "nobody"]).status.code(), Some(1));
}

/// `python3 -m http.server` on a loopback port of the system's choosing, stopped when dropped.
struct Served {
    child: Child,
    url: String,
}
impl Served {
    fn new(dir: &Path) -> Self {
        let mut child = Command::new("python3")
            .args([
                "-u",
                "-m",
                "http.server",
                "0",
                "--bind",
                "127.0.0.1",
                "--directory",
            ])
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line
            .split("port ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .unwrap_or_else(|| panic!("no port in {line:?}"))
            .to_owned();
        Self {
            child,
            url: format!("http://127.0.0.1:{port}"),
        }
    }
}
impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A registry of one agent, distributed as an archive: a script that is the ACP fixture.
fn registry_of_one(site: &Path, url: &str, tamper: bool) {
    let stage = site.join("stage");
    std::fs::create_dir_all(stage.join("bin")).unwrap();
    let agent = stage.join("bin/pocket-acp");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    std::fs::write(
        &agent,
        format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture.display()),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let packed = Command::new("tar")
        .args(["-czf"])
        .arg(site.join("pocket.tar.gz"))
        .arg("-C")
        .arg(&stage)
        .arg("bin")
        .status()
        .unwrap();
    assert!(packed.success());
    use sha2::{Digest, Sha256};
    let mut sum = format!(
        "{:x}",
        Sha256::digest(std::fs::read(site.join("pocket.tar.gz")).unwrap())
    );
    if tamper {
        sum = "0".repeat(64);
    }
    let index = json!({"version": "1.0.0", "extensions": [], "agents": [
        {"id": "pocket", "name": "Pocket Agent", "version": "0.3.0", "description": "A fixture",
         "website": "https://example.com/pocket", "license_url": "https://example.com/l",
         "distribution": {"binary": {harness::platform().unwrap(): {
             "archive": format!("{url}/pocket.tar.gz"), "cmd": "./bin/pocket-acp", "sha256": sum}}}},
        {"id": "snake", "name": "Snake", "version": "1.0.0", "description": "Python",
         "distribution": {"uvx": {"package": "snake==1.0.0"}}},
        {"id": "loose", "name": "Loose", "version": "1.0.0", "description": "Unpinned",
         "website": "https://example.com/loose",
         "distribution": {"uvx": {"package": "loose"}}},
        {"id": "codex-acp", "name": "Codex CLI", "version": "1.0.0", "description": "Known",
         "distribution": {"npx": {"package": "@agentclientprotocol/codex-acp@1.0.0"}}},
    ]});
    std::fs::write(site.join("registry.json"), index.to_string()).unwrap();
}

#[test]
fn an_agent_added_from_the_registry_is_installed_checked_routable_and_removed_without_a_trace() {
    let site = tempfile::tempdir().unwrap();
    let served = Served::new(site.path());
    registry_of_one(site.path(), &served.url, false);
    let mut w = Workspace::new();
    w.config.discovery.auto_add = true;
    let index = format!("{}/registry.json", served.url);
    let run = |w: &Workspace, args: &[&str]| {
        w.command()
            .args(args)
            .env("OROCHI_ACP_REGISTRY", &index)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };

    let listed = text(&run(&w, &["agents", "registry"]));
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("pocket") && l.contains("archive")),
        "{listed}"
    );
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("snake") && l.contains("python (uv)")),
        "{listed}"
    );
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("loose") && l.contains("by hand")),
        "{listed}"
    );
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("codex-acp") && l.contains("built in (codex)")),
        "{listed}"
    );

    let added = run(&w, &["agents", "add", "pocket"]);
    let said = text(&added);
    assert!(added.status.success(), "{said}");
    let descriptor = harness::directory(&w.data()).join("pocket.toml");
    assert!(descriptor.is_file(), "{said}");
    let installed = w.data().join("adapters/pocket-acp-0.3.0/bin/pocket-acp");
    assert!(installed.is_file(), "{said}");
    // It was asked what it supports as soon as it was in.
    assert!(
        said.contains("pocket — fixture 1") && said.contains("loads its own sessions"),
        "{said}"
    );
    let described = Harness::parse(&std::fs::read_to_string(&descriptor).unwrap()).unwrap();
    assert_eq!(described.registry.as_ref().unwrap().version, "0.3.0");
    assert_eq!(described.provider, Provider::new("pocket").unwrap());

    // With no line of configuration written, it is an agent like the built-in ones.
    let agents: serde_json::Value =
        serde_json::from_slice(&run(&w, &["--json", "agents"]).stdout).unwrap();
    let pocket = agents
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "pocket")
        .unwrap();
    assert_eq!(pocket["availability"]["status"], "ready");
    let shown = text(&run(&w, &["agents", "show", "pocket"]));
    assert!(
        shown.contains("sha256") && shown.contains("Last checked"),
        "{shown}"
    );

    // A Python package is installed by `uv` from wheels only, at its exact version, into
    // Orochi's own cache, and started through a launcher that works wherever the folder is.
    let tools = w.data().join("toolchain/bin");
    std::fs::create_dir_all(&tools).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    std::fs::write(
        tools.join("uv"),
        format!(
            "#!/bin/sh\necho \"$@\" > '{log}'\nwhile [ $# -gt 0 ]; do [ \"$1\" = --target ] && site=$2; shift; done\n\
             mkdir -p \"$site/bin\"\nprintf '#!/bin/sh\\n[ -n \"$PYTHONPATH\" ] || exit 9\\nexec python3 %s \"$@\"\\n' '{fixture}' > \"$site/bin/snake\"\n\
             chmod +x \"$site/bin/snake\"\n",
            log = w.dir.path().join("uv.log").display(),
            fixture = fixture.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(tools.join("uv"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let python = run(&w, &["agents", "add", "snake"]);
    assert!(python.status.success(), "{}", text(&python));
    assert!(
        text(&python).contains("snake — fixture 1"),
        "{}",
        text(&python)
    );
    let asked = std::fs::read_to_string(w.dir.path().join("uv.log")).unwrap();
    assert!(
        asked.contains("--only-binary :all:") && asked.contains("snake==1.0.0"),
        "{asked}"
    );
    assert!(
        asked.contains("--index-url https://pypi.org/simple"),
        "{asked}"
    );
    assert!(w.data().join("adapters/snake-1.0.0/bin/snake").is_file());
    assert!(run(&w, &["agents", "remove", "snake"]).status.success());
    assert!(!w.data().join("adapters/snake-1.0.0").exists());

    // What Orochi does not install it says, with the reason, and writes nothing.
    let loose = run(&w, &["agents", "add", "loose"]);
    assert!(!loose.status.success());
    assert!(
        text(&loose).contains("no exact version"),
        "{}",
        text(&loose)
    );
    assert!(
        text(&loose).contains("https://example.com/loose"),
        "{}",
        text(&loose)
    );
    assert!(text(&run(&w, &["agents", "add", "codex-acp"])).contains("built in as `codex`"));
    assert!(!harness::directory(&w.data()).join("loose.toml").exists());

    let removed = run(&w, &["agents", "remove", "pocket"]);
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(!descriptor.exists() && !w.data().join("adapters/pocket-acp-0.3.0").exists());
    assert!(harness::check::read(&w.data(), "pocket").is_none());
    let agents = text(&run(&w, &["agents"]));
    assert!(!agents.contains("pocket"), "{agents}");
}

#[test]
fn an_archive_that_does_not_match_its_checksum_is_never_unpacked() {
    let site = tempfile::tempdir().unwrap();
    let served = Served::new(site.path());
    registry_of_one(site.path(), &served.url, true);
    let mut w = Workspace::new();
    w.config.discovery.auto_add = true;
    let added = w
        .command()
        .args(["agents", "add", "pocket"])
        .env(
            "OROCHI_ACP_REGISTRY",
            format!("{}/registry.json", served.url),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(added.status.code(), Some(1), "{}", text(&added));
    assert!(
        text(&added).contains("does not match its pinned checksum"),
        "{}",
        text(&added)
    );
    let adapters = w.data().join("adapters");
    let left: Vec<_> = walkdir::WalkDir::new(&adapters)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() == "pocket-acp")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn the_gateway_shows_what_the_harness_did_takes_images_and_loads_a_session_in_a_new_process() {
    let mut w = Workspace::new();
    w.config.evaluator.auto = false;
    w.config.classifier.enabled = false;
    w.fixture("test", &[("MOCK_TOOL", "1")]);
    let _ = w.command(); // Persist the configuration this client reads.
    let output = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gateway_client.py"))
        .args(["load", env!("CARGO_BIN_EXE_orochi")])
        .arg(w.dir.path().join("config.toml"))
        .arg(w.data())
        .arg(w.dir.path().join("repo"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    // The loaded session went on in the thread it was: three prompts, one conversation.
    let threads = w.run(&["--json", "threads", "--all"]);
    let threads: serde_json::Value = serde_json::from_slice(&threads.stdout).unwrap();
    let listed: Vec<&serde_json::Value> = threads["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|project| project["threads"].as_array().into_iter().flatten())
        .collect();
    assert_eq!(listed.len(), 1, "{threads:#}");
    // The image reached the agent as an image, the embedded file as text of the prompt.
    let log = std::fs::read_to_string(w.dir.path().join("test.jsonl")).unwrap();
    let last = log
        .lines()
        .rfind(|line| line.contains("session/prompt"))
        .unwrap();
    let prompt: serde_json::Value = serde_json::from_str(last).unwrap();
    let blocks = prompt["params"]["prompt"].as_array().unwrap();
    assert!(
        blocks[0]["text"].as_str().unwrap().contains("NOTES-BODY"),
        "{last}"
    );
    assert!(
        blocks[0]["text"].as_str().unwrap().contains("[Image #1]"),
        "{last}"
    );
    assert_eq!(blocks[1]["type"], "image", "{last}");
    assert_eq!(blocks[1]["mimeType"], "image/png", "{last}");
    // What says which thread a session is holds ids and the folder, and nothing said in it.
    let remembered = std::fs::read_to_string(w.data().join("gateway/sessions.json")).unwrap();
    assert!(
        !remembered.contains("fixture task") && !remembered.contains("NOTES"),
        "{remembered}"
    );
}

#[test]
fn a_figure_that_covers_one_request_of_the_turn_is_listed_as_one_and_left_as_reported() {
    let mut w = Workspace::new();
    w.config.evaluator.auto = false;
    w.config.classifier.enabled = false;
    w.fixture("whole", &[]);
    w.fixture("part", &[]);
    // The second agent says it is a Codex: its descriptor says a figure is one request's.
    w.config.agents[1].harness = Some("codex".into());
    w.config.agents[1].provider = Provider::OPENAI;
    for agent in ["whole", "part"] {
        let output = w.run(&["--agent", agent, "Implement the fixture task"]);
        assert!(output.status.success(), "{}", text(&output));
    }
    let runs: serde_json::Value = serde_json::from_slice(&w.run(&["runs"]).stdout).unwrap();
    let of = |agent: &str| {
        runs.as_array()
            .unwrap()
            .iter()
            .find(|run| run["candidate"]["agent"] == agent)
            .unwrap_or_else(|| panic!("{runs:#}"))
    };
    assert_eq!(of("part")["usage_covers"], "request");
    assert!(of("whole").get("usage_covers").is_none());
    assert_eq!(
        of("part")["usage"]["total_tokens"],
        of("whole")["usage"]["total_tokens"]
    );
}

/// One `orochi serve` session taken past `light`, as `gateway_client.py` drives it: what the
/// prompt was answered, how many questions reached the client, and every update it was sent.
fn hosted(w: &Workspace, mode: &str) -> serde_json::Value {
    hosted_with(w, mode, "[]")
}
fn hosted_with(w: &Workspace, mode: &str, servers: &str) -> serde_json::Value {
    let _ = w.command(); // Persist the configuration this client reads.
    let output = Command::new("python3")
        .env("GATEWAY_MCP", servers)
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gateway_client.py"))
        .args([mode, env!("CARGO_BIN_EXE_orochi")])
        .arg(w.dir.path().join("config.toml"))
        .arg(w.data())
        .arg(w.dir.path().join("repo"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    // The editor has gone, so the host it started for the conversation goes too.
    let store = orochi::activity::Activity::attach(&w.data(), 0).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let thread: String = store
        .connection()
        .query_row("SELECT id FROM threads", [], |r| r.get(0))
        .unwrap();
    while orochi::chat::host::running(&store, &thread).unwrap() {
        assert!(
            std::time::Instant::now() < deadline,
            "a host outlived its gateway"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    serde_json::from_slice(
        output
            .stdout
            .split(|b| *b == b'\n')
            .rfind(|l| !l.is_empty())
            .unwrap(),
    )
    .unwrap()
}
fn thoughts(run: &serde_json::Value) -> String {
    run["updates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_thought_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect()
}

#[test]
fn a_gateway_session_past_light_is_the_console_with_its_phases_and_the_seat_beside_the_lead() {
    let mut w = Workspace::new();
    w.config.evaluator.auto = false;
    w.config.classifier.enabled = false;
    w.fixture("test", &[("MOCK_TOOL", "1")]);
    let run = hosted(&w, "level-thorough-end");
    assert_eq!(
        run["response"]["result"]["stopReason"], "end_turn",
        "{run:#}"
    );
    // Who is on the work and in what part, which only Orochi can say.
    let said = thoughts(&run);
    let order: Vec<usize> = [
        "[design] test",
        "[implement] test",
        "[partner] test",
        "[review] test",
    ]
    .iter()
    .map(|seat| {
        said.find(seat)
            .unwrap_or_else(|| panic!("no {seat} in {said}"))
    })
    .collect();
    assert!(order.is_sorted(), "{said}");
    // What each agent did, as what it was: a tool call with its output, a change as a patch.
    let updates = run["updates"].as_array().unwrap();
    let tools: Vec<&serde_json::Value> = updates
        .iter()
        .filter(|u| u["sessionUpdate"] == "tool_call")
        .collect();
    assert!(
        tools.iter().any(|t| t["title"] == "List fixture files"
            && t["kind"] == "execute"
            && t["content"][0]["content"]["text"] == "a.txt\nb.txt"),
        "{tools:#?}"
    );
    assert!(
        tools.iter().any(|t| t["content"][0]["content"]["text"]
            .as_str()
            .is_some_and(|patch| patch.contains("+new line"))),
        "{tools:#?}"
    );
    assert!(
        updates
            .iter()
            .any(|u| u["sessionUpdate"] == "agent_message_chunk")
    );
    assert!(updates.iter().any(|u| u["sessionUpdate"] == "plan"));
    // It is one conversation, at the level the session chose, like any other thread.
    let store = orochi::activity::Activity::attach(&w.data(), 0).unwrap();
    let (level, shape): (String, String) = store
        .connection()
        .query_row(
            "SELECT t.level, tn.shape FROM threads t JOIN turns tn ON tn.thread_id=t.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((level.as_str(), shape.as_str()), ("thorough", "phases"));
}

#[test]
fn a_hosted_gateway_session_gives_the_editors_mcp_servers_to_every_agent_of_the_team() {
    let mut w = Workspace::new();
    w.config.evaluator.auto = false;
    w.config.classifier.enabled = false;
    w.config.mailbox.enabled = false;
    w.fixture("test", &[]);
    let run = hosted_with(
        &w,
        "level-thorough-end",
        r#"[{"name": "notes", "command": "/usr/bin/false", "args": ["--quiet"],
             "env": [{"name": "TOKEN", "value": "x"}]}]"#,
    );
    assert_eq!(
        run["response"]["result"]["stopReason"], "end_turn",
        "{run:#}"
    );
    let log = std::fs::read_to_string(w.dir.path().join("test.jsonl")).unwrap();
    let sessions: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|r| {
            r["method"] == "session/new"
                && !r["params"]["cwd"].as_str().unwrap().contains("orochi-")
        })
        .collect();
    // A discovery session lists models and is given no servers; every seat that works is.
    let given = sessions
        .iter()
        .filter(|session| {
            session["params"]["mcpServers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|server| server["name"] == "notes" && server["args"] == json!(["--quiet"]))
        })
        .count();
    assert!(given >= 3, "{log}");
    // What the servers are started with was the session's, and went with the gateway.
    let left = std::fs::read_dir(w.data().join("gateway/mcp"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(left, 0);
}

#[test]
fn a_hosted_gateway_session_asks_the_editor_and_stops_when_the_editor_says_so() {
    for (mode, behavior) in [
        ("level-standard-allow", "permission"),
        ("level-standard-deny", "permission"),
        ("level-standard-cancel", "hang"),
    ] {
        let mut w = Workspace::new();
        w.config.evaluator.auto = false;
        w.config.classifier.enabled = false;
        w.config.scheduler.permission = orochi::config::PermissionMode::Ask;
        w.fixture("test", &[("MOCK_BEHAVIOR", behavior)]);
        let run = hosted(&w, mode);
        let done = w.dir.path().join("repo/completed.txt").exists();
        let stop = &run["response"]["result"]["stopReason"];
        match mode {
            "level-standard-allow" => {
                assert_eq!(
                    (stop.as_str(), run["asked"].as_u64(), done),
                    (Some("end_turn"), Some(1), true),
                    "{run:#}"
                )
            }
            "level-standard-deny" => {
                assert_eq!(
                    (stop.as_str(), run["asked"].as_u64(), done),
                    (Some("cancelled"), Some(1), false),
                    "{run:#}"
                )
            }
            _ => {
                assert_eq!((stop.as_str(), done), (Some("cancelled"), false), "{run:#}");
                let pid: i32 = std::fs::read_to_string(w.dir.path().join("repo/child.pid"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while unsafe { libc::kill(pid, 0) } == 0 && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                assert_ne!(
                    unsafe { libc::kill(pid, 0) },
                    0,
                    "the agent's child outlived the cancel"
                );
            }
        }
    }
}

#[test]
fn a_persistent_gateway_prompt_stays_open_while_the_lead_is_woken_and_shows_its_plan_moving() {
    let mut w = Workspace::new();
    w.config.evaluator.auto = false;
    w.config.classifier.enabled = false;
    w.config.scheduler.prompt_timeout_secs = 40;
    w.fixture("test", &[("MOCK_BEHAVIOR", "persist")]);
    let repo = w.dir.path().join("repo");
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let run = hosted(&w, "level-persistent-end");
    assert_eq!(
        run["response"]["result"]["stopReason"], "end_turn",
        "{run:#}"
    );
    // The one prompt covered the request and every round the lead was woken for.
    let log = std::fs::read_to_string(repo.join(".orochi/persist-log.txt")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["FIRST", "WAKE", "WAKE", "WAKE"]
    );
    let plans: Vec<Vec<&str>> = run["updates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["sessionUpdate"] == "plan")
        .map(|u| {
            u["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["status"].as_str().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(plans.first().unwrap()[0], "in_progress", "{plans:?}");
    assert!(
        plans.last().unwrap().iter().all(|s| *s == "completed"),
        "{plans:?}"
    );
}

#[test]
fn what_a_harness_keeps_on_a_machine_is_in_its_descriptor_and_the_sandbox_image_agrees() {
    let set = Set::bundled();
    assert_eq!(set.color(Provider::ANTHROPIC), Some(209));
    assert_eq!(set.color(Provider::new("acme").unwrap()), None);
    assert_eq!(
        set.reads(),
        [
            ".claude/settings.json",
            ".codex/config.toml",
            ".gemini/settings.json",
            "CLAUDE.md",
            "GEMINI.md"
        ]
    );
    assert_eq!(
        set.get("codex").unwrap().unattended_mode.as_deref(),
        Some("agent-full-access")
    );
    assert_eq!(
        set.get("claude").unwrap().skills.as_deref(),
        Some(".claude/skills")
    );
    // The image makes one credential store per CLI it carries; the descriptors that ask for
    // one are mounted from there, so the two lists are the same list.
    let image = include_str!("../src/sandbox/host.sh");
    let stores: Vec<&str> = set
        .all()
        .iter()
        .filter(|h| h.signin.sandbox_dir.is_some())
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(stores, ["codex", "claude"]);
    for id in &stores {
        assert!(image.contains(&format!("/var/lib/sbx/creds/{id}")), "{id}");
    }
    assert_eq!(image.matches("/var/lib/sbx/creds/").count(), stores.len());
}

#[test]
fn an_acp_agent_found_on_this_machine_is_listed_off_and_only_what_was_found_is_ever_removed() {
    use orochi::harness::detect;
    let data = tempfile::tempdir().unwrap();
    let entries = vec![
        entry_named(
            "goose",
            json!({"binary": {harness::platform().unwrap(): {
            "archive": "https://example.com/goose.tar.bz2", "cmd": "./goose", "args": ["acp"]}}}),
        ),
        entry_named(
            "copilot-cli",
            json!({"npx": {"package": "@github/copilot@1.0.0", "args": ["--acp"]}}),
        ),
        entry_named("snake", json!({"uvx": {"package": "snake-agent==1.0.0"}})),
        entry_named(
            "codex-acp",
            json!({"npx": {"package": "@agentclientprotocol/codex-acp@1.0.0"}}),
        ),
    ];
    // The command is the one the distribution starts: the archive's executable, else the
    // command named after the package, with the distribution's own arguments.
    let found = detect::find(&entries[1], &|name| name == "copilot").unwrap();
    assert_eq!(
        (found.command.as_str(), found.args.as_slice()),
        ("copilot", ["--acp".to_owned()].as_slice())
    );
    assert!(detect::find(&entries[2], &|name| name == "snake").is_none());

    // Everything is "installed" here, a built-in harness's bridge included: that one is
    // already described and is never written a second time.
    let changes = detect::sync(data.path(), &entries, &|_| true).unwrap();
    // The bundled, optional agents join the list when their commands are here.
    assert_eq!(
        changes.found,
        [
            "gemini",
            "grok-build",
            "cursor",
            "goose",
            "copilot-cli",
            "snake"
        ]
    );
    assert!(Set::read(data.path()).get("gemini").unwrap().off);
    let set = Set::read(data.path());
    for (id, cli, args, login) in [
        ("grok-build", "grok", vec!["agent", "stdio"], "grok login"),
        ("cursor", "cursor-agent", vec!["acp"], "cursor-agent login"),
    ] {
        let agent = set.get(id).unwrap();
        assert!(agent.preset && agent.off && agent.detected);
        assert_eq!(agent.command, cli);
        assert_eq!(agent.args, args);
        assert_eq!(agent.signin.login.as_deref(), Some(login));
    }
    let goose = set.get("goose").unwrap();
    assert!(goose.preset && goose.off && goose.detected && goose.adapter.is_none());
    assert_eq!(
        (goose.command.as_str(), goose.args.as_slice()),
        ("goose", ["acp".to_owned()].as_slice())
    );
    // Listed with the presets, and off: found by a name is not chosen by anyone.
    let presets = set.presets();
    assert!(!presets.iter().find(|a| a.id == "goose").unwrap().enabled);
    // On by default are the major three; OpenCode is listed and off like anything found.
    let on: Vec<&str> = presets
        .iter()
        .filter(|a| a.enabled)
        .map(|a| a.id.as_str())
        .collect();
    assert_eq!(on, ["codex", "claude", "antigravity"]);

    // One the person wrote by hand under the same folder is theirs, whatever is installed.
    let mut mine = (*set.get("snake").unwrap()).clone();
    mine.detected = false;
    harness::save(data.path(), &mine).unwrap();
    let changes = detect::sync(data.path(), &entries, &|name| name == "copilot").unwrap();
    assert_eq!(
        changes.gone,
        ["gemini", "grok-build", "cursor", "goose"],
        "a found agent goes with its command"
    );
    // Gemini is as bundled again: described, and not listed.
    assert!(!Set::read(data.path()).get("gemini").unwrap().preset);
    assert!(changes.found.is_empty());
    let set = Set::read(data.path());
    assert!(set.get("goose").is_none() && set.get("snake").is_some());

    // Taken out by the person, it is not put back by the next look.
    harness::remove(data.path(), "copilot-cli").unwrap();
    detect::dismiss(data.path(), "copilot-cli").unwrap();
    let changes = detect::sync(data.path(), &entries, &|_| true).unwrap();
    assert_eq!(changes.found, ["gemini", "grok-build", "cursor", "goose"]);
}

#[test]
fn offline_detection_matches_real_command_names_without_running_any_of_them() {
    let mut w = Workspace::new();
    w.config.discovery.auto_add = true;
    let data = w.data();
    let bin = data.join("toolchain/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../harnesses/acp-commands.json")).unwrap();
    let mut commands = std::collections::BTreeSet::new();
    let marker = data.join("ran");
    for row in &entries {
        let cli = row["command"].as_str().unwrap();
        assert!(commands.insert(cli), "duplicate command: {cli}");
        assert!(
            cli.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        );
        let path = bin.join(cli);
        std::fs::write(&path, "#!/bin/sh\ntouch \"$HOME/data/ran\"\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |args: &[&str]| {
        let output = w
            .command()
            .args(args)
            .env_clear()
            .env("HOME", w.dir.path())
            .env("SHLVL", "1")
            .env("PATH", "/usr/bin:/bin")
            .env("OROCHI_SEARCH_DIRS", "")
            .env("OROCHI_ACP_REGISTRY", "must-not-be-read")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let detected = run(&["--json", "agents", "detect", "--offline"]);
    assert_eq!(detected["found"].as_array().unwrap().len(), entries.len());
    let set = Set::read(&data);
    assert!(set.problems.is_empty(), "{:?}", set.problems);
    for row in &entries {
        let h = set.get(row["id"].as_str().unwrap()).unwrap();
        assert!(h.off && h.detected && h.preset && h.adapter.is_none());
        assert_eq!(row["command"], h.command);
        assert_eq!(row["args"], json!(h.args));
    }
    let plan = run(&["--json", "login", "--all"]);
    for (id, cli) in [
        ("github-copilot-cli", "copilot login"),
        ("qwen-code", "qwen"),
        ("dirac", "dirac auth"),
        ("dimcode", "dim auth login"),
        ("codebuddy-code", "codebuddy"),
        ("kiro", "kiro-cli login"),
        ("poolside", "pool login"),
    ] {
        assert!(
            plan.as_array()
                .unwrap()
                .iter()
                .any(|group| group["agents"] == json!([id]) && group["command"] == cli),
            "{id}: {plan}"
        );
    }
    assert!(run(&["--json", "login"]).as_array().unwrap().is_empty());
    assert_eq!(
        run(&["--json", "agents", "detect", "--offline"])["found"],
        json!([])
    );
    assert!(harness::detect::due(&data));
    assert!(!marker.exists(), "detection and previews never start a CLI");
    let entry = entry_named(
        "qwen-code",
        json!({"npx":{"package":"@qwen-code/qwen-code@0.30.8","args":["--acp","--experimental-skills"]}}),
    );
    let qwen = harness::detect::find(&entry, &|name| name == "qwen").unwrap();
    assert_eq!(qwen.args, ["--acp", "--experimental-skills"]);
}

#[tokio::test]
async fn antigravity_supports_the_standalone_cli_and_keeps_an_explicit_server() {
    let w = Workspace::new();
    let mut agent = Set::bundled().get("antigravity").unwrap().agent();
    agent
        .env
        .insert("PATH".into(), w.dir.path().display().to_string());
    let cli = w.dir.path().join("agy");
    std::fs::write(&cli, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let discovery = &w.config.discovery;
    let data = w.data();
    let launch = orochi::discovery::prepare(&agent, discovery, &data)
        .await
        .unwrap();
    assert_eq!(Path::new(&launch.command), cli);
    assert_eq!(launch.args, ["acp"]);
    let server = w.dir.path().join("agy_acp_server.par");
    std::fs::copy(&cli, &server).unwrap();
    let launch = orochi::discovery::prepare(&agent, discovery, &data)
        .await
        .unwrap();
    assert_eq!(Path::new(&launch.command), server);
    assert!(launch.args.is_empty());
    agent.command = cli.display().to_string();
    agent.args = vec!["acp".into(), "--process-per-session".into()];
    let launch = orochi::discovery::prepare(&agent, discovery, &data)
        .await
        .unwrap();
    assert_eq!(launch.args, agent.args);
    agent.command = "/missing/agy_acp_server.par".into();
    agent.args.clear();
    assert!(
        orochi::discovery::prepare(&agent, discovery, &data)
            .await
            .is_err()
    );
}

#[test]
fn grok_and_cursor_are_detected_offline_enabled_explicitly_and_open_in_their_native_acp_modes() {
    let mut w = Workspace::new();
    w.config.discovery.auto_add = true;
    w.config.classifier.enabled = false;
    let base = w.command();
    let bin = w.data().join("toolchain/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let run = |args: &[&str]| {
        let out = Command::new(base.get_program())
            .args(base.get_args())
            .args(args)
            .env_clear()
            .env("HOME", w.dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("OROCHI_SEARCH_DIRS", "")
            .env("OROCHI_ACP_REGISTRY", "disabled-for-this-test")
            .env("FIXTURE", &fixture)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        out
    };
    let agents = [
        (
            "grok-build",
            "grok",
            json!(["agent", "stdio"]),
            "cached_token",
        ),
        ("cursor", "cursor-agent", json!(["acp"]), "cursor_login"),
    ];
    for (_, cli, args, method) in &agents {
        let path = bin.join(cli);
        std::fs::write(
            &path,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
assert sys.argv[1:] == {args}, sys.argv
os.environ["MOCK_LOG"] = os.path.join(os.environ["HOME"], "{cli}.log")
os.environ["MOCK_AUTH_METHODS"] = json.dumps([dict(id="{method}",name="Existing sign-in")])
os.execv(sys.executable, [sys.executable, os.environ["FIXTURE"]])
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let detected = run(&["--json", "agents", "detect", "--offline"]);
    let changes: serde_json::Value = serde_json::from_slice(&detected.stdout).unwrap();
    assert_eq!(changes["found"], json!(["grok-build", "cursor"]));
    assert!(harness::detect::due(&w.data()));
    let shown: serde_json::Value =
        serde_json::from_slice(&run(&["--json", "config", "show"]).stdout).unwrap();
    let roster: serde_json::Value =
        serde_json::from_slice(&run(&["--json", "roster", "show"]).stdout).unwrap();
    for (id, cli, args, method) in agents {
        let row = roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap();
        assert_eq!(row["installed"], true);
        assert_eq!(row["enabled"], false);
        let agent = shown["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap();
        assert_eq!(agent["enabled"], false);
        assert_eq!(agent["command"], cli);
        assert_eq!(agent["args"], args);
        let plan: serde_json::Value =
            serde_json::from_slice(&run(&["--json", "login", id]).stdout).unwrap();
        assert_eq!(plan[0]["command"], format!("{cli} login"));
        let trace = w.dir.path().join(format!("{cli}.log"));
        assert!(!trace.exists());
        run(&["roster", "set", id]);
        run(&["--no-eval", "--agent", id, "Write a greeting"]);
        let log = std::fs::read_to_string(trace).unwrap();
        let requests: Vec<serde_json::Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(requests[0]["method"], "initialize");
        assert_eq!(requests[1]["method"], "authenticate");
        assert_eq!(requests[1]["params"]["methodId"], method);
        assert_eq!(requests[2]["method"], "session/new");
        assert_eq!(
            requests
                .iter()
                .filter(|r| r["method"] == "session/prompt")
                .count(),
            1
        );
    }
    assert!(!w.data().join("adapters").exists());
}

#[test]
fn detecting_from_the_command_line_lists_an_installed_agent_off_until_the_roster_turns_it_on() {
    let site = tempfile::tempdir().unwrap();
    let served = Served::new(site.path());
    let index = json!({"version": "1.0.0", "agents": [
        {"id": "pocket", "name": "Pocket Agent", "version": "0.3.0", "description": "A fixture",
         "distribution": {"npx": {"package": "@pocket/pocket-acp@0.3.0"}}},
        {"id": "absent", "name": "Absent", "version": "1.0.0", "description": "Not here",
         "distribution": {"npx": {"package": "absent-agent-nobody-has@1.0.0"}}},
    ]});
    std::fs::write(site.path().join("registry.json"), index.to_string()).unwrap();
    let mut w = Workspace::new();
    w.config.discovery.auto_add = true;
    // Written once: the roster's own save must not be written over by the next command.
    drop(w.command());
    // On Orochi's own search path, as an agent installed by the person would be on theirs.
    let tools = w.data().join("toolchain/bin");
    std::fs::create_dir_all(&tools).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    std::fs::write(
        tools.join("pocket-acp"),
        format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture.display()),
    )
    .unwrap();
    std::fs::set_permissions(
        tools.join("pocket-acp"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(w.dir.path().join("config.toml"))
            .arg("--data-dir")
            .arg(w.data())
            .arg("--cwd")
            .arg(w.dir.path().join("repo"))
            .args(args)
            .env(
                "OROCHI_ACP_REGISTRY",
                format!("{}/registry.json", served.url),
            )
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };

    let detected = run(&["agents", "detect"]);
    assert!(detected.status.success(), "{}", text(&detected));
    assert!(
        text(&detected).contains("Found pocket"),
        "{}",
        text(&detected)
    );
    assert!(!text(&detected).contains("absent"), "{}", text(&detected));
    assert!(
        !w.data().join("adapters").exists(),
        "nothing is installed for it"
    );

    let shown: serde_json::Value =
        serde_json::from_slice(&run(&["--json", "config", "show"]).stdout).unwrap();
    let agent = |shown: &serde_json::Value| {
        shown["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "pocket")
            .cloned()
            .unwrap()
    };
    assert_eq!(agent(&shown)["enabled"], false);
    assert_eq!(agent(&shown)["command"], "pocket-acp");

    // The person's word turns it on, and it stays on.
    assert!(run(&["roster", "set", "pocket"]).status.success());
    let shown: serde_json::Value =
        serde_json::from_slice(&run(&["--json", "config", "show"]).stdout).unwrap();
    assert_eq!(agent(&shown)["enabled"], true);
    let checked = run(&["agents", "check", "pocket"]);
    assert!(
        text(&checked).contains("opened a session"),
        "{}",
        text(&checked)
    );

    // A second look finds nothing new and changes nothing.
    assert!(text(&run(&["agents", "detect"])).contains("Nothing new"));
}

/// codex-acp reports a server that did not start as a failed tool call, on every turn; it is
/// read as what it is, with the server and the reason the person can act on.
#[test]
fn a_server_that_did_not_start_is_read_from_the_tool_call_codex_reports_it_as() {
    let update = serde_json::json!({
        "sessionUpdate": "tool_call", "toolCallId": "mcp_startup.figma", "kind": "other",
        "title": "mcp__figma__startup", "status": "failed",
        "content": [{"type": "content", "content": {"type": "text", "text":
            "[codex-acp forwarded startup error] MCP server `figma` failed to start: The figma MCP server is not logged in. Run `codex mcp login figma`."}}]});
    assert_eq!(
        orochi::acp::server_trouble(&update),
        Some((
            "figma".to_owned(),
            "The figma MCP server is not logged in. Run `codex mcp login figma`.".to_owned()
        ))
    );
    let call = serde_json::json!({"toolCallId": "c1", "title": "mcp__figma__get_file", "status": "failed"});
    assert_eq!(
        orochi::acp::server_trouble(&call),
        None,
        "a tool of the server is a tool call"
    );
}

/// What of an agent's form can be asked as a choice, and what cannot be asked that way at all.
#[test]
fn a_form_is_asked_as_choices_and_one_that_needs_typing_is_left_to_the_reply() {
    let choice = |labels: &[&str]| {
        serde_json::json!({"type": "string", "oneOf": labels.iter().map(|l| serde_json::json!({
            "const": l, "title": l, "description": format!("about {l}")})).collect::<Vec<_>>()})
    };
    let other = serde_json::json!({"type": "string", "title": "Other",
        "_meta": {"_askUserQuestionCustomAnswer": {"isCustomAnswer": true}}});
    let mut many = choice(&["a", "b"]);
    many["description"] = "First?".into();
    let form = serde_json::json!({"mode": "form", "message": "Please answer the following questions.",
        "requestedSchema": {"type": "object", "properties": {
            "question_0": many, "question_0_custom": other,
            "question_1": {"type": "array", "description": "Which of these?",
                "items": {"anyOf": [{"const": "x", "title": "X"}, {"const": "y", "title": "Y"}]}},
            "question_1_custom": other,
            "sure": {"type": "boolean", "title": "Sure?"}}}});
    let asked = orochi::acp::questions(&form).unwrap();
    let read: Vec<(&str, &str, usize, bool)> = asked
        .iter()
        .map(|q| (q.key.as_str(), q.text.as_str(), q.choices.len(), q.multi))
        .collect();
    assert_eq!(
        read,
        [
            ("question_0", "First?", 2, false),
            ("question_1", "Which of these?", 2, true),
            ("sure", "Sure?", 2, false)
        ]
    );
    let shown = orochi::acp::question_request(&"s1".into(), Some("ask-1"), &asked[0]);
    assert_eq!(shown["orochi"]["detail"], "a — about a\nb — about b");
    assert_eq!(
        orochi::acp::question_choices(&shown).unwrap(),
        [
            ("answer:0".to_owned(), "a".to_owned()),
            ("answer:1".to_owned(), "b".to_owned())
        ]
    );
    // A place to visit, a form with nothing to choose, and one that requires typing.
    assert!(
        orochi::acp::questions(&serde_json::json!({"mode": "url", "url": "https://example.com"}))
            .is_none()
    );
    assert!(
        orochi::acp::questions(&serde_json::json!({"mode": "form", "message": "Proceed?",
        "requestedSchema": {"type": "object", "properties": {}}}))
        .is_none()
    );
    assert!(
        orochi::acp::questions(&serde_json::json!({"mode": "form", "message": "Name it",
        "requestedSchema": {"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string"}, "kind": {"type": "string", "enum": ["a", "b"]}}}}))
        .is_none()
    );
}
