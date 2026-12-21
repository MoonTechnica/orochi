#![cfg(unix)]
//! ACP v2 preview on stdio, exercised without a provider.
use orochi::{
    acp::{Client, ExecutionEvent, Progress, Steering},
    agents::ErrorKind,
    config::{AgentConfig, McpServerConfig, McpTransport, PermissionMode},
    harness::AcpVersion,
    types::Provider,
};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::mpsc;

const LIMIT: Duration = Duration::from_secs(5);
fn config(root: &Path) -> AgentConfig {
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mock_acp_v2.py");
    let mut agent = AgentConfig::preset(
        "v2test",
        Provider::new("test").unwrap(),
        "python3",
        &[fixture],
    );
    agent.acp_version = AcpVersion::V2;
    agent
        .env
        .insert("MOCK_LOG".into(), root.join("log").display().to_string());
    agent
}
async fn start(root: &Path) -> (Client, mpsc::UnboundedReceiver<ExecutionEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let client =
        Client::start_with_events(config(root), root, PermissionMode::Deny, LIMIT, Some(tx))
            .await
            .unwrap();
    (client, rx)
}

#[tokio::test]
async fn a_queued_instruction_always_follows_the_prompt_on_both_protocols() {
    for version in [AcpVersion::V1, AcpVersion::V2] {
        let room = tempfile::tempdir().unwrap();
        let mut agent = config(room.path());
        agent.acp_version = version;
        if version == AcpVersion::V1 {
            agent.args =
                vec![concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mock_acp.py").into()];
        }
        agent.env.insert("MOCK_STEERING".into(), "4".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut client =
            Client::start_with_events(agent, room.path(), PermissionMode::Deny, LIMIT, Some(tx))
                .await
                .unwrap();
        assert!(client.steers());
        // Both futures are immediately ready on the first poll. A rejected
        // early delivery and a later successful retry must not look like a pass.
        for _ in 0..8 {
            let steering = Arc::new(Steering::default());
            let offered = steering.offer("keep it short");
            client.steering = Some(steering);
            assert!(client.prompt("wait".into(), LIMIT).await.unwrap());
            let mut accepted = Vec::new();
            while let Ok(event) = rx.try_recv() {
                if let ExecutionEvent::Progress(Progress::Steered { offer, .. }) = event {
                    accepted.push(offer);
                }
            }
            assert_eq!(accepted, [Some(offered)]);
        }
        client.stop().await;
        let log = std::fs::read_to_string(room.path().join("log")).unwrap();
        let methods: Vec<_> = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter_map(|message| match message["method"].as_str()? {
                "session/prompt" => Some("prompt"),
                "_session/steering" => Some("steer"),
                _ => None,
            })
            .collect();
        assert_eq!(methods, ["prompt", "steer"].repeat(8), "{version:?}");
    }
}

#[tokio::test]
async fn v2_waits_for_both_receipt_and_idle_and_does_not_echo_replay_or_upserts() {
    let room = tempfile::tempdir().unwrap();
    let (mut client, mut rx) = start(room.path()).await;
    assert!(client.capabilities.image && client.capabilities.embedded);
    assert!(!client.capabilities.mcp.stdio);
    assert_eq!(client.advertised["authMethods"][0]["id"], "official");
    assert_eq!(client.capabilities.models.len(), 2);
    client.use_model("two").await.unwrap();
    assert_eq!(client.current_model().as_deref(), Some("two"));
    client.load_session("s2", room.path()).await.unwrap();
    assert!(client.resumed());
    for prompt in ["early", "late"] {
        assert!(client.prompt(prompt.into(), LIMIT).await.unwrap());
        let mut text = String::new();
        let mut calls = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                ExecutionEvent::Text(part, id) => {
                    assert_eq!(id.as_deref(), Some("m"));
                    text.push_str(&part);
                }
                ExecutionEvent::Progress(Progress::Tool(t)) => calls.push(t.status.unwrap()),
                _ => {}
            }
        }
        assert_eq!(text, "Hi there");
        assert_eq!(calls, ["in_progress", "completed"]);
    }
    assert!(!client.prompt("max_tokens".into(), LIMIT).await.unwrap());
    client.stop().await;
    let log = std::fs::read_to_string(room.path().join("log")).unwrap();
    assert!(log.contains("session/close"));
}

#[tokio::test]
async fn v2_reports_failures_and_never_mistakes_a_denied_action_for_success() {
    let room = tempfile::tempdir().unwrap();
    let (mut client, _) = start(room.path()).await;
    for (request, expected) in [
        ("refusal", ErrorKind::Refusal),
        ("cancelled", ErrorKind::Cancelled),
        ("denied", ErrorKind::Cancelled),
        ("quota", ErrorKind::RateLimit),
        ("empty", ErrorKind::Configuration),
    ] {
        let error = client.prompt(request.into(), LIMIT).await.unwrap_err();
        assert_eq!(error.kind, expected, "{request} {error}");
    }
    client.stop().await;
}

#[tokio::test]
async fn v2_disconnect_after_receipt_and_missing_idle_are_not_completions() {
    for (prompt, kind, timeout) in [
        ("drop", ErrorKind::Unavailable, LIMIT),
        ("wait", ErrorKind::Timeout, Duration::from_millis(180)),
    ] {
        let room = tempfile::tempdir().unwrap();
        let (mut client, _) = start(room.path()).await;
        let error = client.prompt(prompt.into(), timeout).await.unwrap_err();
        assert_eq!(error.kind, kind, "{prompt} {error}");
        client.stop().await;
        if prompt == "wait" {
            assert!(
                std::fs::read_to_string(room.path().join("log"))
                    .unwrap()
                    .contains("session/cancel")
            );
        }
    }
}

#[tokio::test]
async fn v2_requires_session_support_and_reports_missing_authentication() {
    let room = tempfile::tempdir().unwrap();
    for (key, kind) in [
        ("V2_NO_SESSION", ErrorKind::Configuration),
        ("V2_NO_ID", ErrorKind::Configuration),
        ("V2_AUTH", ErrorKind::Authentication),
    ] {
        let mut agent = config(room.path());
        agent.env.insert(key.into(), "1".into());
        let error = Client::start(agent, room.path(), PermissionMode::Deny, LIMIT)
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind, kind, "{key} {error}");
    }
}

#[tokio::test]
async fn v2_permissions_require_the_active_session_and_follow_the_seats_policy() {
    for (read_only, prompt, allowed) in [
        (false, "allowed", true),
        (true, "denied", false),
        (false, "malformed", false),
        (false, "other-session", false),
    ] {
        let room = tempfile::tempdir().unwrap();
        let mut client = Client::start_named(
            config(room.path()),
            room.path(),
            PermissionMode::Allow,
            LIMIT,
            None,
            None,
            None,
            read_only,
            vec![],
        )
        .await
        .unwrap();
        let outcome = client.prompt(prompt.into(), LIMIT).await;
        if allowed {
            assert!(outcome.unwrap());
        } else {
            assert_eq!(outcome.unwrap_err().kind, ErrorKind::Cancelled, "{prompt}");
        }
        client.stop().await;
        let log = std::fs::read_to_string(room.path().join("log")).unwrap();
        let decision = log
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|msg| msg["id"] == "p")
            .expect("permission decision");
        assert_eq!(decision["result"]["outcome"]["optionId"] == "once", allowed);
    }
}

#[tokio::test]
async fn v2_passes_only_explicitly_supported_mcp_transports_to_the_session() {
    for offered in ["", "http", "stdio", "stdio,http"] {
        let room = tempfile::tempdir().unwrap();
        let mut agent = config(room.path());
        agent.env.insert("V2_MCP".into(), offered.into());
        let servers = vec![
            McpServerConfig {
                name: "local".into(),
                command: "/usr/bin/true".into(),
                args: vec!["one two".into()],
                ..Default::default()
            },
            McpServerConfig {
                name: "remote".into(),
                transport: McpTransport::Http,
                url: "https://invalid.example/mcp".into(),
                ..Default::default()
            },
            McpServerConfig {
                name: "legacy".into(),
                transport: McpTransport::Sse,
                url: "https://invalid.example/events".into(),
                ..Default::default()
            },
        ];
        let mut client = Client::start_named(
            agent,
            room.path(),
            PermissionMode::Deny,
            LIMIT,
            None,
            None,
            Some("member"),
            false,
            servers,
        )
        .await
        .unwrap();
        if !offered.contains("stdio") {
            assert!(client.peer_note().is_none() && client.peer_id().is_none());
        }
        client.stop().await;
        let log = std::fs::read_to_string(room.path().join("log")).unwrap();
        let new = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|msg| msg["method"] == "session/new")
            .unwrap();
        let mcp = new["params"]["mcpServers"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let includes =
            |name: &str, kind: &str| mcp.iter().any(|s| s["name"] == name && s["type"] == kind);
        assert_eq!(
            includes("local", "stdio"),
            offered.contains("stdio"),
            "{mcp:?}"
        );
        assert_eq!(includes("remote", "http"), offered.contains("http"));
        assert!(mcp.iter().all(|s| s["name"] != "legacy"));
    }
}
