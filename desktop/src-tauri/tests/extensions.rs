//! Settings → MCP servers, Skills, Plugins, as the window reads and writes them.
use orochi::config::{Config, McpServerConfig, McpTransport};
use orochi_desktop::extensions as ext;

fn workspace() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let data = dir.path().join("data");
    let mut start = Config::default();
    // This machine's own plugins would otherwise be listed.
    start.extensions.machine = false;
    start.mcp.keychain = false;
    start.mcp.servers = vec![McpServerConfig {
        name: "notes".into(),
        command: "/bin/cat".into(),
        env: [("TOKEN".to_string(), "secret".to_string())]
            .into_iter()
            .collect(),
        ..Default::default()
    }];
    start.save(&config).unwrap();
    (dir, config, data)
}

#[test]
fn an_edited_server_keeps_the_secret_left_redacted_and_a_bad_one_is_refused() {
    let (_dir, config, data) = workspace();
    let form = ext::mcp_get(&config, "notes").unwrap();
    assert_eq!(form.env, [("TOKEN".to_string(), "[redacted]".to_string())]);
    let mut edited = form;
    edited.args = vec!["--quiet".into()];
    ext::mcp_save(&config, Some("notes"), edited).unwrap();
    let saved = Config::load(&config).unwrap();
    assert_eq!(
        saved.mcp.servers[0].env["TOKEN"], "secret",
        "never written as the word"
    );
    assert_eq!(saved.mcp.servers[0].args, ["--quiet"]);

    let relative = ext::McpForm {
        name: "bad".into(),
        transport: McpTransport::Stdio,
        command: "./run".into(),
        args: vec![],
        env: vec![],
        url: String::new(),
        headers: vec![],
    };
    assert!(ext::mcp_save(&config, None, relative).is_err());
    let plain = ext::McpForm {
        name: "remote".into(),
        transport: McpTransport::Http,
        command: String::new(),
        args: vec![],
        env: vec![],
        url: "http://example.com/mcp".into(),
        headers: vec![],
    };
    assert!(
        ext::mcp_save(&config, None, plain).is_err(),
        "plaintext beyond localhost"
    );
    let fresh = ext::McpForm {
        name: "fresh".into(),
        transport: McpTransport::Stdio,
        command: "/bin/echo".into(),
        args: vec![],
        env: vec![("KEY".into(), "[redacted]".into())],
        url: String::new(),
        headers: vec![],
    };
    assert!(
        ext::mcp_save(&config, None, fresh).is_err(),
        "a new server has no value to keep"
    );
    ext::mcp_remove(&config, &data, "notes").unwrap();
    assert!(Config::load(&config).unwrap().mcp.servers.is_empty());
}

#[tokio::test]
async fn the_mcp_page_lists_a_plugins_servers_beside_the_configured_ones() {
    let (_dir, config, data) = workspace();
    let kit = orochi::plugins::dir(&data).join("kit");
    std::fs::create_dir_all(kit.join(".claude-plugin")).unwrap();
    std::fs::write(kit.join(".claude-plugin/plugin.json"), r#"{"name": "kit"}"#).unwrap();
    std::fs::write(
        kit.join(".mcp.json"),
        r#"{"mcpServers": {"kit-tools": {"command": "/bin/sh", "args": ["${PLUGIN_ROOT}/serve.sh"], "env": {"KEY": "plugin-secret"}}}}"#,
    )
    .unwrap();
    let listing = ext::mcp_list(&config, &data, None).await.unwrap();
    let rows: Vec<(&str, &str)> = listing
        .servers
        .iter()
        .map(|s| (s.name.as_str(), s.from.as_str()))
        .collect();
    assert_eq!(rows, [("notes", "config"), ("kit-tools", "plugin")]);
    assert_eq!(listing.servers[0].env, ["TOKEN"], "names only");
    assert_eq!(listing.servers[1].owner.as_deref(), Some("orochi/kit"));
    let cards = serde_json::to_string(&ext::extensions(&config, &data)).unwrap();
    assert!(cards.contains("kit-tools"));
    assert!(!cards.contains("plugin-secret"));

    ext::toggle(&config, "plugin:orochi/kit", false).unwrap();
    let listing = ext::mcp_list(&config, &data, None).await.unwrap();
    assert_eq!(listing.servers.len(), 1);
    assert!(ext::toggle(&config, "agent:x", false).is_err());
}

#[test]
fn offline_preview_uses_the_bundled_cli_and_treats_a_leading_flag_as_task_text() {
    use orochi::{acp::ModelCapabilities, config::AgentConfig, types::Provider};
    let (dir, config, data) = workspace();
    // Tauri places the CLI next to the desktop binary, one directory above the test.
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_orochi-desktop"))
        .with_file_name(format!("orochi{}", std::env::consts::EXE_SUFFIX));
    let mut settings = Config::load(&config).unwrap();
    settings.discovery.auto_add = false;
    settings.discovery.detect = false;
    settings.agents = vec![AgentConfig::preset(
        "mock",
        Provider::OPENAI,
        "missing-agent",
        &[],
    )];
    settings.profiles.push(orochi::profiles::Profile {
        name: "preview".into(),
        system_prompt: "private context".into(),
        mcp: Some(vec![]),
        ..Default::default()
    });
    settings.save(&config).unwrap();
    let preview = |task: &str| {
        ext::preview_profile(
            &binary,
            &config,
            &data,
            &ext::PreviewRequest {
                root: dir.path().into(),
                task: task.into(),
                agent: Some("mock".into()),
                model: Some("sol-test".into()),
                reasoning: Some("low".into()),
                mode: Some("ask".into()),
                read_only: true,
            },
        )
    };
    assert!(preview(" ").is_err());
    let miss = preview("--help").unwrap_err().to_string();
    assert!(miss.contains("no saved ACP capabilities"), "{miss}");
    orochi::discovery::remember(
        &data,
        "mock",
        &[ModelCapabilities {
            model: "sol-test".into(),
            name: None,
            description: None,
            reasoning: Some(orochi::acp::Selector {
                id: "effort".into(),
                current: "medium".into(),
                values: vec!["low".into(), "medium".into()],
            }),
            modes: Some(orochi::acp::Selector {
                id: "mode".into(),
                current: "default".into(),
                values: vec!["default".into(), "ask".into()],
            }),
        }],
        123,
    )
    .unwrap();
    let plan = preview("--help").unwrap();
    assert_eq!(plan["candidates"][0]["agent"], "mock");
    assert_eq!(plan["candidates"][0]["reasoning_level"], "low");
    assert_eq!(plan["candidates"][0]["mode"], "ask");
    assert_eq!(plan["cached_at"], 123);
    assert_eq!(plan["execution"]["read_only"], true);
    assert_eq!(
        plan["execution"]["profiles"],
        serde_json::json!(["preview"])
    );
    assert_eq!(plan["execution"]["mcp"], serde_json::json!([]));
    assert!(!plan.to_string().contains("private context"));
}

#[test]
fn profile_edits_reject_stale_or_invalid_updates_and_leave_credentials_untouched() {
    let (_dir, config, data) = workspace();
    let before = ext::profiles(&config).unwrap();
    assert!(before.is_empty());
    let first = orochi::profiles::Profile {
        name: "review".into(),
        system_prompt: "private review instructions".into(),
        mcp: Some(vec![]),
        ..Default::default()
    };
    ext::save_profiles(&config, &before, vec![first.clone()]).unwrap();
    assert!(ext::save_profiles(&config, &before, vec![]).is_err());
    let loaded = ext::profiles(&config).unwrap();
    assert_eq!(loaded, std::slice::from_ref(&first));
    assert!(ext::save_profiles(&config, &loaded, vec![first.clone(), first]).is_err());
    assert_eq!(ext::profiles(&config).unwrap(), loaded);
    let client = orochi_desktop::view::Client::open(&data)
        .unwrap()
        .with_config(&config);
    let mut general = client.settings().unwrap();
    assert!(!general.to_string().contains("private review instructions"));
    assert!(!general.to_string().contains("\"secret\""));
    general["activity"]["retention_days"] = serde_json::json!(42);
    client.save_settings(&general).unwrap();
    let after = Config::load(&config).unwrap();
    assert_eq!(after.profiles, loaded);
    assert_eq!(after.mcp.servers[0].env["TOKEN"], "secret");
    assert_eq!(after.activity.retention_days, 42);
}

#[test]
fn saving_an_open_settings_page_keeps_newer_agent_and_extension_changes() {
    let (_dir, config, data) = workspace();
    let client = orochi_desktop::view::Client::open(&data)
        .unwrap()
        .with_config(&config);
    let mut open = client.settings().unwrap();
    Config::edit(&config, &Config::default(), |c| {
        c.agents[0].models = vec!["chosen".into()];
        c.extensions.set("skill:orochi/demo", false);
        Ok(())
    })
    .unwrap();
    open["activity"]["retention_days"] = serde_json::json!(12);
    client.save_section("activity", &open["activity"]).unwrap();
    client
        .save_section("browser.remote", &open["browser"]["remote"])
        .unwrap();
    let after = Config::load(&config).unwrap();
    assert_eq!(after.activity.retention_days, 12);
    assert_eq!(after.agents[0].models, ["chosen"]);
    assert!(
        after
            .extensions
            .disabled
            .iter()
            .any(|id| id == "skill:orochi/demo")
    );
    assert_eq!(after.mcp.servers[0].env["TOKEN"], "secret");
}
