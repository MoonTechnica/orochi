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
        r#"{"mcpServers": {"kit-tools": {"command": "/bin/sh", "args": ["${PLUGIN_ROOT}/serve.sh"]}}}"#,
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

    ext::toggle(&config, "plugin:orochi/kit", false).unwrap();
    let listing = ext::mcp_list(&config, &data, None).await.unwrap();
    assert_eq!(listing.servers.len(), 1);
    assert!(ext::toggle(&config, "agent:x", false).is_err());
}
