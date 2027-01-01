#![cfg(unix)]
use orochi::{
    config::{AgentConfig, Config, MailboxConfig},
    mailbox::{Mailbox, channel},
    types::Provider,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};

fn me() -> (i64, i64) {
    let id = orochi::process::identity(std::process::id() as i32).unwrap();
    (i64::from(id.pid), id.start as i64)
}
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn worktrees_of_one_repository_share_a_channel_and_other_repositories_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(
        &main,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ],
    );
    git(&main, &["worktree", "add", "-q", "../feature"]);
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q"]);
    let feature = dir.path().join("feature");
    assert_eq!(channel(&main, "salt"), channel(&feature, "salt"));
    assert_ne!(channel(&main, "salt"), channel(&other, "salt"));
    assert_ne!(channel(&main, "salt"), channel(&main, "other-salt"));
}

#[test]
fn messages_reach_named_peers_and_broadcasts_but_never_other_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let root = dir.path();
    let alice = mailbox
        .register("repo", "alice", root, Some("main"), me())
        .unwrap();
    let bob = mailbox.register("repo", "bob", root, None, me()).unwrap();
    // Names are unique per repository; a duplicate gets a suffix.
    let twin = mailbox.register("repo", "Bob", root, None, me()).unwrap();
    assert_eq!(twin.name, "Bob-2");
    let outsider = mailbox
        .register("elsewhere", "bob", root, None, me())
        .unwrap();
    assert_eq!(outsider.name, "bob");

    mailbox.send(&alice.id, "BOB", "api changed").unwrap();
    mailbox
        .send(&alice.id, "all", "touching src/lib.rs")
        .unwrap();
    assert!(mailbox.send(&alice.id, "alice", "self").is_err());
    assert!(mailbox.send(&alice.id, "nobody", "lost").is_err());
    assert!(mailbox.send(&alice.id, "bob", "").is_err());

    let bodies = |id: &str| -> Vec<String> {
        mailbox
            .read(id, 20)
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .collect()
    };
    assert_eq!(bodies(&bob.id), ["api changed", "touching src/lib.rs"]);
    assert!(bodies(&bob.id).is_empty(), "read messages are not repeated");
    assert_eq!(bodies(&twin.id), ["touching src/lib.rs"]);
    assert!(
        bodies(&alice.id).is_empty(),
        "senders do not read their own messages"
    );
    assert!(bodies(&outsider.id).is_empty());
    // A peer that joins later hears nothing that was said before it existed: answering a
    // question from an earlier turn is worse than not answering.
    let late = mailbox.register("repo", "carol", root, None, me()).unwrap();
    assert!(bodies(&late.id).is_empty());
    mailbox.send(&alice.id, "all", "still here?").unwrap();
    assert_eq!(bodies(&late.id), ["still here?"]);

    mailbox.set_status(&bob.id, "editing the parser").unwrap();
    let peers = mailbox.peers("repo").unwrap();
    assert_eq!(peers.len(), 4);
    let listed = peers.iter().find(|p| p.name == "bob").unwrap();
    assert_eq!(listed.status, "editing the parser");
    mailbox.unregister(&bob.id).unwrap();
    assert!(mailbox.send(&alice.id, "bob", "gone").is_err());
}

#[test]
fn dead_owners_expired_messages_and_rate_limits_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let config = MailboxConfig {
        max_messages_per_hour: 2,
        ..MailboxConfig::default()
    };
    let mailbox = Mailbox::open(dir.path(), &config).unwrap();
    let alice = mailbox
        .register("repo", "alice", dir.path(), None, me())
        .unwrap();
    // No process has this identity, like a killed Orochi run.
    let ghost = mailbox
        .register("repo", "ghost", dir.path(), None, (999_999, 1))
        .unwrap();
    assert!(
        mailbox
            .peers("repo")
            .unwrap()
            .iter()
            .all(|p| p.id != ghost.id)
    );
    let bob = mailbox
        .register("repo", "bob", dir.path(), None, me())
        .unwrap();
    mailbox.send(&alice.id, "bob", "one").unwrap();
    mailbox.send(&alice.id, "bob", "two").unwrap();
    let limited = mailbox.send(&alice.id, "bob", "three").unwrap_err();
    assert!(limited.to_string().contains("limit"));
    drop(mailbox);
    // Expire everything by reopening with a retention shorter than the messages' age.
    let connection = rusqlite::Connection::open(dir.path().join("mailbox.sqlite3")).unwrap();
    connection
        .execute("UPDATE messages SET sent_at = sent_at - 7200", [])
        .unwrap();
    drop(connection);
    let mailbox = Mailbox::open(
        dir.path(),
        &MailboxConfig {
            retention_secs: 3600,
            ..config
        },
    )
    .unwrap();
    assert!(mailbox.read(&bob.id, 20).unwrap().is_empty());
    assert!(mailbox.history("repo", 10).unwrap().is_empty());
}

struct Server {
    child: std::process::Child,
    reader: BufReader<std::process::ChildStdout>,
    next: u64,
}
impl Server {
    fn start(data: &Path, peer: &str) -> Self {
        Self::start_with(data, peer, &[])
    }
    fn start_with(data: &Path, peer: &str, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .args([
                orochi::mailbox::SERVE_FLAG,
                data.to_str().unwrap(),
                peer,
                "86400",
                "60",
            ])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            reader,
            next: 0,
        }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params})
        )
        .unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], self.next);
        reply
    }
    fn tool(&mut self, name: &str, arguments: Value) -> (bool, Value) {
        let reply = self.rpc("tools/call", json!({"name": name, "arguments": arguments}));
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap();
        (
            result["isError"].as_bool().unwrap(),
            serde_json::from_str(text).unwrap_or(json!(text)),
        )
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_server_exposes_the_mailbox_tools_to_one_peer() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let alice = mailbox
        .register("repo", "alice", dir.path(), None, me())
        .unwrap();
    let bob = mailbox
        .register("repo", "bob", dir.path(), None, me())
        .unwrap();
    let mut server = Server::start(dir.path(), &alice.id);
    let init = server.rpc(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "orochi-mailbox");
    let tools = server.rpc("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "list_peers",
            "send_message",
            "read_messages",
            "set_status",
            "post",
            "read_channel",
            "read_thread",
            "share_file",
            "show",
            "react",
            "list_artifacts",
            "read_artifact",
            "save_artifact",
            "append_artifact",
            "reply_in_channel"
        ]
    );
    let (error, peers) = server.tool("list_peers", json!({}));
    assert!(!error);
    let peers = peers["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 2);
    assert!(
        peers
            .iter()
            .any(|p| p["name"] == "alice" && p["you"] == true)
    );
    assert!(peers.iter().all(|p| p.get("id").is_none()));
    let (error, _) = server.tool("send_message", json!({"to": "bob", "body": "ping"}));
    assert!(!error);
    assert_eq!(mailbox.read(&bob.id, 20).unwrap()[0].body, "ping");
    mailbox.send(&bob.id, "alice", "pong").unwrap();
    let (_, read) = server.tool("read_messages", json!({"wait_seconds": 1}));
    assert_eq!(read["messages"][0]["body"], "pong");
    assert_eq!(read["messages"][0]["from"], "bob");
    let (error, message) = server.tool("send_message", json!({"to": "nobody", "body": "x"}));
    assert!(error);
    assert!(message.as_str().unwrap().contains("no running peer"));
    let unknown = server.rpc("resources/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
}

#[test]
fn project_mail_is_read_once_by_the_project_lead() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let lead = mailbox
        .register("billing", "lead", dir.path(), None, me())
        .unwrap();
    let helper = mailbox
        .register("billing", "helper", dir.path(), None, me())
        .unwrap();
    mailbox
        .send_project("billing", "web", "First question")
        .unwrap();
    mailbox
        .send_project("billing", "web", "Second question")
        .unwrap();
    mailbox
        .send_project("other", "web", "Different inbox")
        .unwrap();

    let mut member = Server::start_with(dir.path(), &helper.id, &["link", "team"]);
    let (error, reply) = member.tool("read_messages", json!({}));
    assert!(!error);
    assert!(reply.get("project_messages").is_none());

    let mut server = Server::start_with(dir.path(), &lead.id, &["link"]);
    let (error, reply) = server.tool("read_messages", json!({}));
    assert!(!error);
    assert_eq!(
        reply["project_messages"],
        json!([
            {"from_project": "web", "body": "First question"},
            {"from_project": "web", "body": "Second question"}
        ])
    );
    assert!(mailbox.take_project_mail("billing").unwrap().is_empty());
    assert_eq!(mailbox.take_project_mail("other").unwrap().len(), 1);
}

/// Only the session leading a console turn is offered `start_agent`, and one that was not
/// cannot call it anyway. The lead's request waits for its console, and the first answer is the
/// only one: a request that timed out stays timed out.
#[test]
fn only_a_lead_may_ask_for_a_helper_and_its_console_answers_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let lead = mailbox
        .register("repo", "implement", dir.path(), None, me())
        .unwrap();
    let names = |server: &mut Server| -> Vec<String> {
        server.rpc("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let mut seat = Server::start(dir.path(), &lead.id);
    assert!(!names(&mut seat).contains(&"start_agent".to_owned()));
    let (error, _) = seat.tool(
        "start_agent",
        json!({"name": "spec", "title": "t", "task": "x"}),
    );
    assert!(
        error,
        "a session that was not offered the tool cannot use it"
    );
    assert!(
        mailbox
            .open_requests(std::slice::from_ref(&lead.id))
            .unwrap()
            .is_empty()
    );

    let mut server = Server::start_with(dir.path(), &lead.id, &["delegate"]);
    assert!(names(&mut server).contains(&"start_agent".to_owned()));
    let (error, message) = server.tool(
        "start_agent",
        json!({"name": "Spec!", "title": "t", "task": "x"}),
    );
    assert!(error, "{message}");

    let console = {
        let data = dir.path().to_owned();
        let lead = lead.id.clone();
        std::thread::spawn(move || {
            let mailbox = Mailbox::open(&data, &MailboxConfig::default()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let open = mailbox.open_requests(std::slice::from_ref(&lead)).unwrap();
                if let Some(request) = open.first() {
                    assert_eq!(request.requester_name, "implement");
                    assert_eq!(
                        (request.name.as_str(), request.title.as_str()),
                        ("spec", "Research the API")
                    );
                    assert_eq!(request.task, "Which models does it take?");
                    assert!(
                        mailbox
                            .answer_request(&request.id, "started", None, Some("spec-2"), None)
                            .unwrap()
                    );
                    assert!(
                        !mailbox
                            .answer_request(&request.id, "refused", Some("late"), None, None)
                            .unwrap(),
                        "only the first answer counts"
                    );
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "no request arrived");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        })
    };
    let (error, reply) = server.tool(
        "start_agent",
        json!({"name": "spec", "title": "Research the API", "task": "Which models does it take?"}),
    );
    console.join().unwrap();
    assert!(!error, "{reply}");
    assert_eq!(
        reply,
        json!({"started": "spec-2"}),
        "the name it was started under"
    );
}

/// Nothing of the machine the test runs on reaches a run: its plugins bring real MCP servers
/// (two were found offered to the fixture agent, 2026-12-30), and a sign-in opens its browser.
fn apart(config: &mut Config) {
    config.extensions.machine = false;
    // The mock answers every judging question as work to go on with.
    config.scheduler.unfinished = 0;
    config.mcp.sign_in = false;
    config.mcp.keychain = false;
    config.research.enabled = false;
    config.discovery.detect = false;
    config.notify.mac = false;
    config.notify.keychain = false;
}

fn fixture_config(dir: &Path, role: &str, peer: &str, shared: bool) -> std::path::PathBuf {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    agent.args = vec![script.display().to_string()];
    for (key, value) in [
        ("MOCK_BEHAVIOR", "mailbox_chat"),
        ("MOCK_MODELS", "sol-test"),
        ("MOCK_MAILBOX_ROLE", role),
        ("MOCK_MAILBOX_PEER", peer),
    ] {
        agent.env.insert(key.into(), value.into());
    }
    agent.env.insert(
        "MOCK_LOG".into(),
        dir.join(format!("{role}.jsonl")).display().to_string(),
    );
    let mut config = Config::default();
    apart(&mut config);
    config.discovery.auto_add = false;
    config.evaluator.auto = false;
    config.classifier.enabled = false;
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 40;
    config.scheduler.shared_workspace = shared;
    config.agents = vec![agent];
    let path = dir.join(format!("{role}.toml"));
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    path
}
fn run(dir: &Path, config: &Path, name: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_orochi"));
    command
        .arg("--config")
        .arg(config)
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("-C")
        .arg(dir.join("repo"))
        .args(["--peer-name", name, "Implement the greeting"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

#[test]
fn concurrent_runs_in_one_directory_exchange_messages_through_the_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let sender = fixture_config(dir.path(), "sender", "receiver", true);
    let receiver = fixture_config(dir.path(), "receiver", "sender", true);
    let first = run(dir.path(), &receiver, "receiver").spawn().unwrap();
    let second = run(dir.path(), &sender, "sender").spawn().unwrap();
    let outputs = [
        ("receiver", first.wait_with_output().unwrap()),
        ("sender", second.wait_with_output().unwrap()),
    ];
    for (name, output) in outputs {
        assert!(
            output.status.success(),
            "{name}: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            std::fs::read_to_string(dir.path().join(format!("{name}.jsonl.err")))
                .unwrap_or_default()
        );
    }
    let repo = dir.path().join("repo");
    assert_eq!(
        std::fs::read_to_string(repo.join("received.txt")).unwrap(),
        "hello from sender"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("reply.txt")).unwrap(),
        "ack: hello from sender"
    );
    // Both runs have ended: no peers remain, the messages stay until they expire.
    let config = sender.to_str().unwrap();
    let peers = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .args(["--config", config, "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .args(["peers", "--messages", "--json"])
        .output()
        .unwrap();
    assert!(peers.status.success());
    let listed: Value = serde_json::from_slice(&peers.stdout).unwrap();
    assert!(listed["peers"].as_array().unwrap().is_empty());
    assert_eq!(listed["messages"].as_array().unwrap().len(), 2);
    // Message bodies never enter the telemetry database.
    let telemetry = std::fs::read(dir.path().join("data/telemetry.sqlite3")).unwrap();
    assert!(!telemetry.windows(17).any(|w| w == b"hello from sender"));
    // Execution sessions receive the mailbox server.
    let log = std::fs::read_to_string(dir.path().join("sender.jsonl")).unwrap();
    let new_session: Value = log
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|r| r["method"] == "session/new")
        .unwrap();
    let server = &new_session["params"]["mcpServers"][0];
    assert_eq!(server["name"], "orochi-mailbox");
    assert_eq!(server["args"][0], orochi::mailbox::SERVE_FLAG);
}

#[test]
fn exclusive_workspaces_still_reject_a_second_run() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let receiver = fixture_config(dir.path(), "receiver", "sender", false);
    let sender = fixture_config(dir.path(), "sender", "receiver", false);
    let mut first = run(dir.path(), &receiver, "receiver").spawn().unwrap();
    // Wait until the first run holds the lock (its agent has started).
    let log = dir.path().join("receiver.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::time::Instant::now() < deadline
        && !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("session/prompt")
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let second = run(dir.path(), &sender, "sender").output().unwrap();
    let _ = first.kill();
    let _ = first.wait();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("shared_workspace"));
}

#[test]
fn chat_shows_mailbox_traffic_between_processes_as_messages() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let sender = fixture_config(dir.path(), "sender", "receiver", true);
    let receiver = fixture_config(dir.path(), "receiver", "sender", true);
    let other = run(dir.path(), &receiver, "receiver").spawn().unwrap();
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&sender)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(dir.path().join("repo"))
        .args(["--peer-name", "sender", "chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    chat.stdin
        .take()
        .unwrap()
        .write_all(b"Greet the receiver\n")
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let other = other.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(other.status.success());
    // A peer's header carries its route once that is known, and when it becomes known is a
    // race with the message itself; assert the parts of the line that do not depend on it.
    for expected in [
        &["✉ sender (this session)", "→ receiver"][..],
        &["▎ hello from sender"][..],
        &["✉ receiver", "→ sender (this session)"][..],
        &["▎ ack: hello from sender"][..],
    ] {
        assert!(
            stderr
                .lines()
                .any(|line| expected.iter().all(|part| line.contains(part))),
            "missing {expected:?} in {stderr}"
        );
    }
    // Our own session is never annotated with its own route: that would be the same message
    // rendered two ways depending on the race above.
    assert!(!stderr.contains("sender (this session) ("), "{stderr}");
    assert!(stderr.find("hello from sender") < stderr.find("ack: hello from sender"));
}

#[test]
fn agent_sessions_in_one_process_are_separate_peers_that_can_message_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let data = dir.path().join("data");
    let config = MailboxConfig::default();
    let _membership = orochi::mailbox::join(
        std::env::current_exe().unwrap(),
        &data,
        &config,
        &repo,
        "salt",
        Some("team"),
    )
    .unwrap();
    let mut designer = orochi::mailbox::register_session(Some("designer")).unwrap();
    let mut implementer = orochi::mailbox::register_session(Some("implementer")).unwrap();
    let mailbox = Mailbox::open(&data, &config).unwrap();
    let channel = channel(&repo, "salt");
    // A session becomes a peer when it starts working, not when it is opened.
    assert!(mailbox.peers(&channel).unwrap().is_empty());
    designer.activate("claude / opus");
    implementer.activate("codex / gpt");
    let names: Vec<_> = mailbox
        .peers(&channel)
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["designer", "implementer"]);
    assert_eq!(
        orochi::mailbox::our_names().into_iter().collect::<Vec<_>>(),
        ["designer", "implementer"]
    );
    // Each session gets its own MCP server arguments, so the agents are addressable.
    let (_, _, args) = orochi::mailbox::server_for(&designer).unwrap();
    assert!(args.contains(&designer.id));
    assert!(!args.contains(&implementer.id));
    mailbox
        .send(&designer.id, "implementer", "please implement this")
        .unwrap();
    let inbox = mailbox.read(&implementer.id, 10).unwrap();
    assert_eq!(inbox[0].from, "designer");
    assert_eq!(inbox[0].body, "please implement this");
    mailbox.send(&implementer.id, "designer", "done").unwrap();
    assert_eq!(mailbox.read(&designer.id, 10).unwrap()[0].body, "done");
    // A finished session stops being a peer; the rest keep working.
    drop(implementer);
    let left: Vec<_> = mailbox
        .peers(&channel)
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(left, ["designer"]);
}

fn seats_config(dir: &Path) -> std::path::PathBuf {
    seats_config_for(dir, 1)
}
fn seats_config_for(dir: &Path, seats: usize) -> std::path::PathBuf {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    agent.args = vec![script.display().to_string()];
    for (key, value) in [
        ("MOCK_BEHAVIOR", "seats"),
        ("MOCK_MODELS", "sol-test,astra-test"),
        ("MOCK_SEATS", &seats.to_string()),
    ] {
        agent.env.insert(key.into(), value.into());
    }
    agent.env.insert(
        "MOCK_LOG".into(),
        dir.join("agent.jsonl").display().to_string(),
    );
    let mut config = Config::default();
    config.discovery.auto_add = false;
    config.evaluator.auto = false;
    config.classifier.enabled = false;
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 60;
    // Nothing of the machine the test runs on: its plugins bring real MCP servers.
    config.extensions.machine = false;
    // The mock answers every judging question as work to go on with.
    config.scheduler.unfinished = 0;
    config.mcp.sign_in = false;
    config.agents = vec![agent];
    let path = dir.join("config.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    path
}

/// Work big enough to be worth it seats a second agent beside the one doing it: same working
/// tree, read-only, talking to the first over the mailbox, all inside one Orochi process.
#[test]
fn a_heavy_turn_seats_a_read_only_agent_beside_the_one_doing_the_work() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = seats_config(dir.path());
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin
        .take()
        .unwrap()
        .write_all(b"redesign the architecture of the storage layer so every caller goes through one interface, with a read-only partner\n")
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let fixture_error =
        std::fs::read_to_string(dir.path().join("agent.jsonl.err")).unwrap_or_default();
    assert!(output.status.success(), "{stderr}{fixture_error}");
    assert!(fixture_error.is_empty(), "{fixture_error}");
    let read = |name: &str| std::fs::read_to_string(repo.join(name)).unwrap_or_default();
    assert!(
        read("advice.txt").contains("watch the error path"),
        "the working agent never heard back: {stderr}"
    );
    assert!(!read("asked.txt").is_empty(), "the second seat never ran");
    // Its write tools are refused inside Orochi, so the user is never asked about them — and
    // refusing one call is not sending the seat away: it is here to read and say what it sees.
    let refused = read("refused.txt");
    assert!(
        !refused.contains("\"allow"),
        "a read-only seat was allowed to edit: {refused}"
    );
    assert!(
        !read("after.txt").is_empty(),
        "being told no ended the seat's turn: {refused}"
    );
    assert!(!stderr.contains("Patch the parser"), "{stderr}");
    // Both seats are told to answer as the user wrote, or they drift into different languages.
    let prompts: Vec<String> = std::fs::read_to_string(dir.path().join("agent.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|r| r["method"] == "session/prompt")
        .map(|r| {
            r["params"]["prompt"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert!(
        prompts
            .iter()
            .filter(|p| p.contains("language the user"))
            .count()
            >= 2,
        "{prompts:?}"
    );
    // `read_messages` returns at once unless it is asked to wait, so both seats are told to
    // ask. Against the real CLIs on 2026-09-20 the reviewer read once, found an empty room
    // because the lead was still reading the repository, and ended its turn 25 seconds in.
    for prompt in prompts.iter().filter(|p| p.contains("Running now:")) {
        assert!(
            prompt.contains("wait_seconds"),
            "a seat with someone to hear from is told how to actually wait: {prompt}"
        );
    }
    let aside = prompts
        .iter()
        .find(|p| p.contains("you cannot, every write tool"))
        .expect("the seat beside the lead");
    assert!(
        aside.contains("empty read is not the end"),
        "and that an empty room means the others are still working: {aside}"
    );
    for expected in [
        "● 1 agent beside architect · read only, talking over the mailbox",
        "└ reviewer",
        "✉ architect",
        "▎ watch the error path, it is unhandled",
        "⎿ reviewer",
    ] {
        assert!(
            stderr.contains(expected),
            "missing {expected:?} in {stderr}"
        );
    }
    // A seat that only reads takes the agent's own read-only mode, so it never gets as far
    // as asking to write.
    let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
    assert!(
        log.lines()
            .any(|line| line.contains("\"configId\": \"mode\"")
                && line.contains("\"value\": \"plan\"")),
        "{log}"
    );
    // Both seats are this process's own, so neither is singled out as "this session".
    assert!(!stderr.contains("architect (this session)"), "{stderr}");
}

/// Asking for a table of agents seats a table of agents: one Orochi process, one working tree,
/// several ACP sessions at once, talking to each other.
#[test]
fn a_request_for_several_agents_seats_all_of_them_in_one_process() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = seats_config_for(dir.path(), 4);
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin
        .take()
        .unwrap()
        .write_all(
            "5人くらいのエージェントで適当なディスカッションをしてみて\nもう少し続けて\n"
                .as_bytes(),
        )
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let fixture_error =
        std::fs::read_to_string(dir.path().join("agent.jsonl.err")).unwrap_or_default();
    assert!(output.status.success(), "{stderr}{fixture_error}");
    assert!(fixture_error.is_empty(), "{fixture_error}");
    // Four panellists answered the one running the discussion, each from its own session.
    let advice = std::fs::read_to_string(repo.join("advice.txt")).unwrap_or_default();
    assert_eq!(advice.lines().count(), 4, "{advice}\n{stderr}");
    for seat in ["skeptic", "architect", "simplifier", "operator"] {
        assert!(advice.contains(seat), "{seat} never answered: {advice}");
        assert!(stderr.contains(seat), "missing {seat:?} in {stderr}");
    }
    let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
    // The seats end with the turn, so the follow-up seats a whole table again rather than
    // talking into an empty room.
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("session/prompt"))
            .count(),
        10,
        "{log}"
    );
    // And they are not all the same model: a table of one model is worth nothing extra.
    let models: std::collections::BTreeSet<&str> = log
        .lines()
        .filter(|line| line.contains("\"configId\": \"engine\""))
        .filter_map(|line| line.rsplit_once("\"value\": \"").map(|(_, rest)| rest))
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert!(models.len() > 1, "every seat ran {models:?}");
}

/// The console path has its own profile and its own seat decision, so the classifier being
/// wired into `scheduler` proves nothing about it. A task the local heuristic reads as an
/// ordinary change must be labelled as the classifier says, and the reviewer the request asks
/// for must be seated beside it.
#[test]
fn a_chat_turn_is_labelled_by_the_classifier_and_its_mate_is_seated_when_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    agent.args = vec![script.display().to_string()];
    for (key, value) in [
        ("MOCK_BEHAVIOR", "seats"),
        ("MOCK_MODELS", "sol-test,astra-test"),
        ("MOCK_SEATS", "1"),
        (
            "MOCK_CLASSIFICATION",
            r#"{"task_type":"review","complexity":"complex","ambiguity":0.1,
                "remember":[{"text":"diffs stay small","scope":"repo"}]}"#,
        ),
    ] {
        agent.env.insert(key.into(), value.into());
    }
    agent.env.insert(
        "MOCK_LOG".into(),
        dir.path().join("agent.jsonl").display().to_string(),
    );
    let mut config = Config::default();
    apart(&mut config);
    config.discovery.auto_add = false;
    config.evaluator.auto = false;
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 60;
    config.agents = vec![agent];
    // The agent classifier is opt-in since the decision model took its place.
    config.classifier = orochi::config::ClassifierConfig {
        enabled: true,
        agent: Some("test".into()),
        model: Some("sol-test".into()),
        timeout_secs: 30,
        ..Default::default()
    };
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();

    // Left to the keyword profile this is "implementation / normal": one agent, no second
    // seat. tests/core.rs pins that reading.
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&path)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin
        .take()
        .unwrap()
        .write_all("CIが赤いので直してください (read-only reviewer)\n".as_bytes())
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let fixture_error =
        std::fs::read_to_string(dir.path().join("agent.jsonl.err")).unwrap_or_default();
    assert!(output.status.success(), "{stderr}{fixture_error}");
    assert!(fixture_error.is_empty(), "{fixture_error}");
    assert!(
        stderr.contains("classified as review / complex"),
        "the classifier never reached the console: {stderr}"
    );
    assert!(
        !std::fs::read_to_string(repo.join("asked.txt"))
            .unwrap_or_default()
            .is_empty(),
        "a complex turn was left with one seat: {stderr}"
    );
    // One classification, and one session led by it: difficulty alone splits nothing.
    let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
    assert_eq!(
        log.lines()
            .filter(|l| l.contains("You are a task classifier"))
            .count(),
        1,
        "{log}"
    );
    assert_eq!(stderr.matches("classified as").count(), 1, "{stderr}");
    assert!(!stderr.contains(" step 1/"), "{stderr}");

    // The same reply said what was worth keeping; nothing extra was asked for it. It is shown
    // when it is kept, lives outside telemetry, and reaches the next fresh session.
    assert!(stderr.contains("remembered: diffs stay small"), "{stderr}");
    let notes = std::fs::read_dir(dir.path().join("data/memory/repos"))
        .unwrap()
        .map(|e| e.unwrap().path().join("MEMORY.md"))
        .collect::<Vec<_>>();
    assert_eq!(notes.len(), 1);
    assert!(
        std::fs::read_to_string(&notes[0])
            .unwrap()
            .contains("diffs stay small")
    );
    let telemetry = std::fs::read(dir.path().join("data/telemetry.sqlite3")).unwrap();
    assert!(!String::from_utf8_lossy(&telemetry).contains("diffs stay small"));

    let mut again = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&path)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    again
        .stdin
        .take()
        .unwrap()
        .write_all("typo in the readme\n".as_bytes())
        .unwrap();
    let output = again.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
    let prompts: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("session/prompt") && !l.contains("You are a task classifier"))
        .collect();
    assert!(
        prompts
            .last()
            .is_some_and(|p| p.contains("What Orochi remembers") && p.contains("diffs stay small")),
        "{log}"
    );
}

/// A preference often only shows across several messages. Once, at the end of a session that
/// had more than one, everything the user said is looked back over; a single-message session
/// was already read when its message was sent and costs nothing more.
#[test]
fn a_session_is_looked_back_over_once_at_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    agent.args = vec![script.display().to_string()];
    for (key, value) in [
        ("MOCK_MODELS", "sol-test"),
        (
            "MOCK_CLASSIFICATION",
            r#"{"task_type":"small_edit","complexity":"simple"}"#,
        ),
        (
            "MOCK_DISTILLED",
            r#"{"remember":[{"text":"no keyword heuristics","scope":"repo"}]}"#,
        ),
    ] {
        agent.env.insert(key.into(), value.into());
    }
    agent.env.insert(
        "MOCK_LOG".into(),
        dir.path().join("agent.jsonl").display().to_string(),
    );
    let mut config = Config::default();
    apart(&mut config);
    config.discovery.auto_add = false;
    config.evaluator.auto = false;
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 60;
    config.agents = vec![agent];
    // The agent classifier is opt-in since the decision model took its place.
    config.classifier = orochi::config::ClassifierConfig {
        enabled: true,
        agent: Some("test".into()),
        model: Some("sol-test".into()),
        timeout_secs: 30,
        ..Default::default()
    };
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let session = |input: &str| {
        let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(&path)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("-C")
            .arg(&repo)
            .arg("chat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        chat.stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = chat.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{stderr}");
        stderr
    };
    let looked_back = || {
        std::fs::read_to_string(dir.path().join("agent.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains("You are reviewing a coding session"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let single = session("fix the typo in README\n");
    assert!(looked_back().is_empty(), "{single}");

    let stderr = session("fix the typo in README\n/new\nPRIVATE please stop using keywords\n");
    let requests = looked_back();
    assert_eq!(requests.len(), 1, "{stderr}");
    // What the user said, across `/new`, and not what the agent answered.
    assert!(requests[0].contains("fix the typo in README"));
    assert!(requests[0].contains("PRIVATE please stop using keywords"));
    assert!(!requests[0].contains("Fixture completed."));
    assert!(
        stderr.contains("remembered: no keyword heuristics"),
        "{stderr}"
    );
    let notes: Vec<_> = std::fs::read_dir(dir.path().join("data/memory/repos"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path().join("MEMORY.md")).unwrap())
        .collect();
    assert!(notes.concat().contains("no keyword heuristics"));
    let telemetry = std::fs::read(dir.path().join("data/telemetry.sqlite3")).unwrap();
    assert!(!String::from_utf8_lossy(&telemetry).contains("PRIVATE please stop"));
}

/// A skill is written only from work whose real checks passed: the same session, with the
/// check failing, asks nothing and keeps nothing.
#[test]
fn a_skill_is_learned_only_from_a_turn_whose_checks_passed() {
    for (check, learns) in [("true", true), ("false", false)] {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
        let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
        agent.args = vec![script.display().to_string()];
        for (key, value) in [
            ("MOCK_MODELS", "sol-test"),
            (
                "MOCK_CLASSIFICATION",
                r#"{"task_type":"small_edit","complexity":"simple"}"#,
            ),
            (
                "MOCK_SKILLS",
                r#"{"skills":[{"name":"readme typo","task_type":"small_edit","steps":"1. edit README.md\n2. rerun the checks"}]}"#,
            ),
        ] {
            agent.env.insert(key.into(), value.into());
        }
        agent.env.insert(
            "MOCK_LOG".into(),
            dir.path().join("agent.jsonl").display().to_string(),
        );
        let mut config = Config::default();
        apart(&mut config);
        config.discovery.auto_add = false;
        config.evaluator.auto = false;
        config.evaluator.checks = vec![orochi::config::CheckCommand {
            name: "check".into(),
            command: check.into(),
            args: vec![],
        }];
        config.scheduler.discovery_timeout_secs = 10;
        config.scheduler.prompt_timeout_secs = 60;
        config.agents = vec![agent];
        config.classifier = orochi::config::ClassifierConfig {
            enabled: true,
            agent: Some("test".into()),
            model: Some("sol-test".into()),
            timeout_secs: 30,
            ..Default::default()
        };
        let path = dir.path().join("config.toml");
        std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
        let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(&path)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("-C")
            .arg(&repo)
            .arg("chat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        chat.stdin
            .take()
            .unwrap()
            .write_all(b"fix the typo in README\n")
            .unwrap();
        let output = chat.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{stderr}");
        let asked = std::fs::read_to_string(dir.path().join("agent.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains("already passed this project"))
            .count();
        assert_eq!(asked, usize::from(learns), "{check}: {stderr}");
        if learns {
            let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
            // Whose reports the turn used goes with it, so a playbook can name the roles.
            assert!(
                log.lines()
                    .any(|l| l.contains("already passed this project") && l.contains("team")),
                "{log}"
            );
        }
        let skills: Vec<std::path::PathBuf> =
            std::fs::read_dir(dir.path().join("data/memory/repos"))
                .into_iter()
                .flatten()
                .filter_map(|e| std::fs::read_dir(e.ok()?.path().join("skills")).ok())
                .flat_map(|d| d.map(|e| e.unwrap().path()))
                .collect();
        assert_eq!(skills.len(), usize::from(learns), "{check}: {skills:?}");
        if learns {
            let text = std::fs::read_to_string(&skills[0]).unwrap();
            assert!(text.contains("task:small_edit"), "{text}");
            assert!(
                text.contains("# readme typo\n1. edit README.md\n2. rerun the checks"),
                "{text}"
            );
            // The next fresh session on this kind of work is shown the steps.
            let mut again = Command::new(env!("CARGO_BIN_EXE_orochi"))
                .arg("--config")
                .arg(&path)
                .arg("--data-dir")
                .arg(dir.path().join("data"))
                .arg("-C")
                .arg(&repo)
                .arg("chat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            again
                .stdin
                .take()
                .unwrap()
                .write_all(b"fix another typo\n")
                .unwrap();
            assert!(again.wait_with_output().unwrap().status.success());
            let log = std::fs::read_to_string(dir.path().join("agent.jsonl")).unwrap_or_default();
            assert!(
                log.lines().any(|l| l.contains("session/prompt")
                    && l.contains("### readme typo")
                    && !l.contains("already passed this project")),
                "{log}"
            );
        }
    }
}

/// A seat claims its route the moment it chooses, so the next seat of the same process sees it
/// without waiting for the first to register with the mailbox — or for a clock to run out.
#[test]
fn a_route_is_busy_from_the_moment_a_seat_chooses_it() {
    let route = ("claimed-agent".to_owned(), "claimed-model".to_owned());
    let claim = orochi::mailbox::claim(Some("claimer"), &route.0, &route.1);
    assert!(orochi::mailbox::busy_routes(Some("another-seat")).contains(&route));
    assert!(orochi::mailbox::busy_agents(None).contains(&route.0));
    // A seat is never in its own way.
    assert!(!orochi::mailbox::busy_routes(Some("claimer")).contains(&route));
    drop(claim);
    assert!(!orochi::mailbox::busy_routes(Some("another-seat")).contains(&route));
}

/// The seats of one turn take their places in order — the one doing the work first — however
/// long each one's discovery takes, so the lead is never left with what a seat did not want and
/// no seat starts before the one it answers to is there to hear it.
#[tokio::test]
async fn the_seats_of_one_turn_choose_their_routes_in_order() {
    use std::time::Duration;
    use tokio::time::timeout;
    let order = orochi::mailbox::Order::new(2);
    let (lead, seat) = (order.place(0), order.place(1));
    assert!(
        timeout(Duration::from_millis(100), seat.turn())
            .await
            .is_err(),
        "a seat chose before the lead"
    );
    timeout(Duration::from_secs(1), lead.turn()).await.unwrap();
    lead.seated();
    timeout(Duration::from_secs(1), seat.turn()).await.unwrap();

    // A seat that gives up without choosing never holds up the ones after it.
    let order = orochi::mailbox::Order::new(3);
    let (first, second, third) = (order.place(0), order.place(1), order.place(2));
    drop(first);
    assert!(
        timeout(Duration::from_millis(100), third.turn())
            .await
            .is_err()
    );
    second.seated();
    timeout(Duration::from_secs(1), third.turn()).await.unwrap();
}

/// §4.7: the room lives with the conversation. A peer that leaves keeps its row, so the chat
/// can still say who said what, and joining, leaving and each `set_status` are events in it.
#[test]
fn the_room_outlives_its_peers_and_records_who_came_and_went() {
    let dir = tempfile::tempdir().unwrap();
    let config = orochi::config::MailboxConfig::default();
    // Whoever opens the conversation store decides where the room lives; here, the test.
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    let mailbox = orochi::mailbox::Mailbox::open(dir.path(), &config).unwrap();
    let alive = me();
    let alice = mailbox
        .register("room", "alice", dir.path(), Some("main"), alive)
        .unwrap();
    let bob = mailbox
        .register("room", "bob", dir.path(), None, alive)
        .unwrap();
    mailbox.set_status(&alice.id, "taking src/chat").unwrap();
    mailbox
        .send(&alice.id, "bob", "the interface is settled")
        .unwrap();
    mailbox.unregister(&bob.id).unwrap();

    assert_eq!(
        mailbox.peers("room").unwrap().len(),
        1,
        "a peer that left is not a running peer"
    );
    let history = mailbox.history("room", 10).unwrap();
    assert_eq!(history.len(), 1, "what was said stays said");
    assert_eq!(history[0].body, "the interface is settled");

    let room: Vec<(String, String, String)> = activity
        .connection()
        .prepare("SELECT kind, who, text FROM v_room WHERE project_id='room' ORDER BY kind, seq")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        room.contains(&("joined".into(), "alice".into(), String::new()))
            && room.contains(&("joined".into(), "bob".into(), String::new())),
        "joining is an event: {room:?}"
    );
    assert!(
        room.contains(&("left".into(), "bob".into(), String::new())),
        "and so is leaving: {room:?}"
    );
    assert!(
        room.contains(&("status".into(), "alice".into(), "taking src/chat".into())),
        "a status is a line in the room, not a value that was overwritten: {room:?}"
    );
    assert!(
        room.iter().any(|(kind, who, text)| kind == "message"
            && who == "alice"
            && text == "the interface is settled"),
        "and the message is there with its sender: {room:?}"
    );
}

/// P4: a person can leave a note in the room. It is delivered the way every mailbox message
/// is — when the agent next calls `read_messages` — so it is a note left on the table, not an
/// interruption, and the agents cannot tell it apart from a peer's except by who sent it.
#[test]
fn a_person_can_leave_a_note_in_the_room_for_the_agents_to_find() {
    let dir = tempfile::tempdir().unwrap();
    let config = MailboxConfig::default();
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    activity.project("room", dir.path()).unwrap();
    let thread = activity
        .create_thread(
            "room",
            dir.path(),
            None,
            "repo",
            orochi::activity::Origin::Desktop,
            &orochi::types::Overrides::default(),
            "ask",
        )
        .unwrap();
    let mailbox = Mailbox::open(dir.path(), &config).unwrap();
    let alice = mailbox
        .register("room", "alice", dir.path(), None, me())
        .unwrap();
    let bob = mailbox
        .register("room", "bob", dir.path(), None, me())
        .unwrap();

    let sent = mailbox
        .speak("room", None, "prefer the simpler shape", Some(&thread))
        .unwrap();
    assert_eq!(sent.from, "user");

    let heard = |peer: &str| -> Vec<(String, String)> {
        mailbox
            .read(peer, 20)
            .unwrap()
            .into_iter()
            .map(|m| (m.from, m.body))
            .collect()
    };
    assert_eq!(
        heard(&alice.id),
        vec![("user".to_owned(), "prefer the simpler shape".to_owned())],
        "a note to the room reaches everyone in it"
    );
    assert_eq!(heard(&bob.id).len(), 1);

    mailbox
        .speak("room", Some("bob"), "you take the parser", None)
        .unwrap();
    assert!(
        heard(&alice.id).is_empty(),
        "a note to one peer is for that peer"
    );
    assert_eq!(heard(&bob.id).len(), 1);

    assert!(
        mailbox.speak("room", Some("nobody"), "lost", None).is_err(),
        "a note can only be left for someone who is there"
    );

    // It is marked as the user's, so a client can draw it differently from an agent's.
    let via: Vec<String> = activity
        .connection()
        .prepare("SELECT via FROM messages ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(via, vec!["user", "user"]);
    let recorded: Option<String> = activity
        .connection()
        .query_row(
            "SELECT thread_id FROM messages ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        recorded.as_deref(),
        Some(thread.as_str()),
        "and it belongs to the conversation it was left in"
    );
}

/// A message between agents belongs to the conversation its sender is working in, so a client
/// can show it beside that turn and learns from the change feed that it arrived. Without the
/// thread on the row, the feed names nothing and a window watching one conversation never
/// notices the agents talking in it.
#[test]
fn a_message_between_agents_belongs_to_the_conversation_it_was_sent_from() {
    let dir = tempfile::tempdir().unwrap();
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    activity.project("room", dir.path()).unwrap();
    let thread = activity
        .create_thread(
            "room",
            dir.path(),
            None,
            "repo",
            orochi::activity::Origin::Console,
            &orochi::types::Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = activity
        .queue_turn(&thread, "split the work", &[], "auto", "terminal")
        .unwrap();
    let candidate = orochi::types::ExecutionCandidate {
        id: "c".into(),
        agent: "claude".into(),
        provider: Provider::ANTHROPIC,
        model: "opus".into(),
        reasoning_level: None,
        mode: None,
        session_strategy: "fresh".into(),
        context_strategy: "none".into(),
        success_probability: 0.8,
        expected_tokens: 1.0,
        expected_cost: 1.0,
        confidence: 0.5,
        reasons: vec![],
        prediction: None,
        spoken_for: false,
    };

    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let mut seats = Vec::new();
    for (ordinal, role) in [(0, "implementer"), (1, "reviewer")] {
        let seat = activity
            .create_seat(&turn, ordinal, role, ordinal == 0, ordinal == 1, None, None)
            .unwrap();
        let attempt = activity
            .create_attempt(&seat, &candidate, false, None)
            .unwrap();
        let peer = mailbox
            .register("room", role, dir.path(), None, me())
            .unwrap();
        activity
            .attempt_session(&attempt, "session", Some(&peer.id))
            .unwrap();
        seats.push(peer);
    }

    let cursor: i64 = activity
        .connection()
        .query_row("SELECT COALESCE(max(id),0) FROM changes", [], |r| r.get(0))
        .unwrap();
    mailbox
        .send(&seats[1].id, "implementer", "the sleep hides it")
        .unwrap();

    let (belongs, body): (Option<String>, String) = activity
        .connection()
        .query_row(
            "SELECT thread_id, body FROM messages ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(body, "the sleep hides it");
    assert_eq!(
        belongs.as_deref(),
        Some(thread.as_str()),
        "the message belongs to the conversation its sender is working in"
    );

    let named: Vec<Option<String>> = activity
        .connection()
        .prepare("SELECT thread_id FROM changes WHERE id > ?1 AND tbl='messages'")
        .unwrap()
        .query_map([cursor], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        named,
        vec![Some(thread)],
        "and the feed names it, so a window watching that conversation notices"
    );

    // The room says who spoke, not just what was said.
    let (who, role, model): (String, Option<String>, Option<String>) = activity
        .connection()
        .query_row(
            "SELECT who, role, model FROM v_room WHERE kind='message' ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(who, "reviewer");
    assert_eq!(
        (role.as_deref(), model.as_deref()),
        (Some("reviewer"), Some("opus")),
        "with the seat it was sitting in and the model it was running"
    );
}

/// When a seat has finished, an agent looking for it is told so. Against the real CLIs on
/// 2026-09-20 a reviewer answered in 25 seconds and left while the lead was still working, and
/// "call list_peers" was no help: the name was never coming back.
#[test]
fn a_peer_that_has_finished_is_named_as_finished() {
    let dir = tempfile::tempdir().unwrap();
    let config = MailboxConfig::default();
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    let mailbox = Mailbox::open(dir.path(), &config).unwrap();
    let lead = mailbox
        .register("room", "implementer", dir.path(), None, me())
        .unwrap();
    let aside = mailbox
        .register("room", "reviewer", dir.path(), None, me())
        .unwrap();
    mailbox.unregister(&aside.id).unwrap();

    let error = mailbox
        .send(&lead.id, "reviewer", "what did you find?")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("has finished"),
        "it says the seat is over, not that the name is unknown: {error}"
    );
    let unknown = mailbox
        .send(&lead.id, "nobody", "hello")
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("list_peers"), "{unknown}");
    let _ = activity;
}

/// The MCP server runs as a child of the *agent*, so it inherits the agent's working
/// directory, not Orochi's. A relative `--data-dir` then pointed it at a directory of its own
/// and it quietly built a second, empty room: against the real CLIs on 2026-09-20 every tool
/// answered "this agent's Orochi run is no longer registered", and `set_status` reported
/// success while updating nothing.
#[test]
fn the_room_an_agent_reaches_is_the_one_orochi_is_in_whatever_its_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = fixture_config(dir.path(), "alone", "", true);
    // Started the way a person starts it: from Orochi's own directory, naming the data
    // directory relatively. The agent, and the server it spawns, run in the repository.
    let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .current_dir(dir.path())
        .arg("--config")
        .arg(&config)
        .args(["--data-dir", "data"])
        .arg("-C")
        .arg(&repo)
        .args(["--peer-name", "alone", "Implement the greeting"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        std::fs::read_to_string(dir.path().join("alone.jsonl.err")).unwrap_or_default()
    );
    let found = std::fs::read_to_string(repo.join("found.txt")).unwrap();
    assert!(found.starts_with("alone"), "{found}");
    assert!(
        !repo.join("data").exists(),
        "the agent built a room of its own under the repository"
    );
}

/// The same heavy turn with nobody else asked for: one session does it, however large it reads.
#[test]
fn a_heavy_turn_is_led_by_one_agent_unless_another_is_asked_for() {
    use orochi::{
        storage::Store,
        types::{Complexity, ExecutionCandidate, Outcome, Provider, RunRecord, Usage},
    };
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let store = Store::open(&dir.path().join("data")).unwrap();
    for at in 0..8 {
        let candidate = ExecutionCandidate {
            id: "seat".into(),
            agent: "test".into(),
            model: "sol-test".into(),
            provider: Provider::OPENAI,
            reasoning_level: None,
            mode: None,
            session_strategy: "fresh".into(),
            context_strategy: "filesystem".into(),
            success_probability: 0.9,
            expected_tokens: 6_000.0,
            expected_cost: 1.0,
            confidence: 0.9,
            reasons: vec![],
            prediction: None,
            spoken_for: false,
        };
        store
            .record(&RunRecord {
                id: format!("run-{at}"),
                task_id: format!("task-{at}"),
                repository_id: "repo".into(),
                task_type: "architecture".into(),
                language: "unknown".into(),
                framework: None,
                scope: 1,
                context_size: 500,
                prediction: None,
                candidate,
                usage: Usage {
                    total_tokens: Some(6_000),
                    ..Default::default()
                },
                duration_ms: 100,
                attempt: 0,
                outcome: Outcome::Success,
                checks: vec![],
                error_kind: None,
                started_at: at as i64,
                purpose: "execution".into(),
                complexity: Some(Complexity::Extreme),
                feedback: None,
            })
            .unwrap();
    }
    drop(store);

    let config = seats_config(dir.path());
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(&repo)
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin
        .take()
        .unwrap()
        .write_all(b"redesign the architecture of the storage layer so every caller goes through one interface\n")
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        !repo.join("asked.txt").exists(),
        "a second seat ran anyway: {stderr}"
    );
}

/// R2 and D2: the terminal and the window are one product. A thread the window runs is a
/// thread `orochi host` runs, and a host is the console's turn loop with the keyboard replaced
/// by the store — so the same message seats the same agents whichever end it was typed at.
#[test]
fn a_host_seats_a_heavy_turn_the_way_the_console_does() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = seats_config(dir.path());
    let orochi = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_orochi"));
        command
            .arg("--config")
            .arg(&config)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("-C")
            .arg(&repo)
            .args(args);
        command
    };
    let new = orochi(&["threads", "new", "--json"]).output().unwrap();
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let thread = serde_json::from_slice::<Value>(&new.stdout).unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    let sent = orochi(&[
        "threads",
        "send",
        "--no-host",
        &thread,
        "redesign the architecture of the storage layer so every caller goes through one interface, with a read-only partner",
    ])
    .output()
    .unwrap();
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );

    let mut host = orochi(&["host", "--thread", &thread])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let read = |name: &str| std::fs::read_to_string(repo.join(name)).unwrap_or_default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    // The lead writes this once the seat beside it has answered, so it is the whole exchange.
    while read("advice.txt").is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the two seats never talked under a host: {}",
            std::fs::read_to_string(dir.path().join("agent.jsonl.err")).unwrap_or_default()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // A client asking it to stop is how a host leaves before its idle time is up.
    let stop = orochi(&["threads", "stop", &thread]).output().unwrap();
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let ended = host.wait().unwrap();
    let mut stderr = String::new();
    use std::io::Read;
    let _ = host.stderr.take().unwrap().read_to_string(&mut stderr);
    assert!(ended.success() || ended.code() == Some(130), "{stderr}");
    assert!(
        read("advice.txt").contains("watch the error path"),
        "and the one doing the work never heard it: {stderr}"
    );

    // The window reads seats from the store, so every one of them has to be there to be
    // shown: the lead, and the reader the request asked for beside it.
    let activity = orochi::activity::Activity::attach(&dir.path().join("data"), 30).unwrap();
    let mut statement = activity
        .connection()
        .prepare("SELECT s.role FROM seats s JOIN turns t ON t.id=s.turn_id WHERE t.thread_id=?1 ORDER BY s.id")
        .unwrap();
    let roles: Vec<String> = statement
        .query_map([&thread], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        roles.iter().any(|role| role == "reviewer"),
        "the seat beside the work is recorded for the window to show: {roles:?}"
    );
    assert_eq!(roles.len(), 2, "{roles:?}");
}

/// The manager's tools are listed only beside `start_agent` for a session marked manager, each
/// is one request the console decides, and the console's answer comes back as the tool's reply.
#[test]
fn the_managers_tools_are_requests_its_console_answers() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let lead = mailbox
        .register("repo", "implement", dir.path(), None, me())
        .unwrap();
    let names = |server: &mut Server| -> Vec<String> {
        server.rpc("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut delegate = Server::start_with(dir.path(), &lead.id, &["delegate"]);
    assert!(!names(&mut delegate).contains(&"merge_trial".to_owned()));
    let (error, _) = delegate.tool("set_plan", json!({"plan": ["a"]}));
    assert!(error, "a session not marked manager cannot call them");

    let mut server = Server::start_with(dir.path(), &lead.id, &["delegate", "manager"]);
    let listed = names(&mut server);
    for tool in [
        "set_plan",
        "list_work",
        "stop_agent",
        "merge_trial",
        "apply_merge",
    ] {
        assert!(listed.contains(&tool.to_owned()), "{listed:?}");
    }
    let console = {
        let data = dir.path().to_owned();
        let lead = lead.id.clone();
        std::thread::spawn(move || {
            let mailbox = Mailbox::open(&data, &MailboxConfig::default()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let open = mailbox.open_requests(std::slice::from_ref(&lead)).unwrap();
                if let Some(request) = open.first() {
                    assert_eq!(request.kind, "trial");
                    assert_eq!(request.payload["workspace"], "backend");
                    assert_eq!(request.payload["resolve"], true);
                    assert!(
                        mailbox
                            .answer_request(
                                &request.id,
                                "started",
                                Some(r#"{"started":"backend-1"}"#),
                                None,
                                None
                            )
                            .unwrap()
                    );
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "no request arrived");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        })
    };
    let (error, reply) = server.tool(
        "merge_trial",
        json!({"workspace": "backend", "resolve": true}),
    );
    console.join().unwrap();
    assert!(!error, "{reply}");
    assert_eq!(reply, json!({"started": "backend-1"}));
}

#[test]
fn a_mention_is_read_from_the_text_and_names_only_someone_who_is_there() {
    use orochi::mailbox::mentions_in;
    let known = ["implementer".to_owned(), "reviewer".to_owned()];
    assert_eq!(
        mentions_in("@Implementer, add it; @you decide; @channel fyi", &known),
        ["implementer", "you", "channel"],
        "each mention is spelled as the member is, and the user and the room are always there"
    );
    assert!(
        mentions_in("mail ops@reviewer.example or @nobody", &known).is_empty(),
        "an address is not a mention and a name nobody has mentions nobody"
    );
    assert_eq!(
        mentions_in("@reviewer. Thanks @reviewer!", &known),
        ["reviewer"],
        "punctuation ends a mention and one name is one mention"
    );
}

/// A lead, a helper it started and a reviewer beside it, in one conversation, built the way the
/// console builds them: a seat per agent, named as the member it is.
struct Team {
    _dir: tempfile::TempDir,
    activity: orochi::activity::Activity,
    mailbox: Mailbox,
    thread: String,
    lead: String,
    helper: String,
    reviewer: String,
}

fn team() -> Team {
    let dir = tempfile::tempdir().unwrap();
    let activity = orochi::activity::Activity::open(dir.path(), 30).unwrap();
    activity.project("room", dir.path()).unwrap();
    let thread = activity
        .create_thread(
            "room",
            dir.path(),
            None,
            "repo",
            orochi::activity::Origin::Console,
            &orochi::types::Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = activity
        .queue_turn(&thread, "add the tests", &[], "auto", "terminal")
        .unwrap();
    let candidate = orochi::types::ExecutionCandidate {
        id: "c".into(),
        agent: "claude".into(),
        provider: Provider::ANTHROPIC,
        model: "opus".into(),
        reasoning_level: None,
        mode: None,
        session_strategy: "fresh".into(),
        context_strategy: "none".into(),
        success_probability: 0.8,
        expected_tokens: 1.0,
        expected_cost: 1.0,
        confidence: 0.5,
        reasons: vec![],
        prediction: None,
        spoken_for: false,
    };
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let mut ids = vec![];
    for (ordinal, name, member) in [
        (0, "lead", false),
        (1, "implementer", true),
        (2, "reviewer", true),
    ] {
        let seat = activity
            .create_seat(&turn, ordinal, name, ordinal == 0, ordinal == 2, None, None)
            .unwrap();
        if member {
            activity.seat_member(&seat, name, None).unwrap();
        }
        let attempt = activity
            .create_attempt(&seat, &candidate, false, None)
            .unwrap();
        let peer = mailbox
            .register("room", name, dir.path(), None, me())
            .unwrap();
        activity
            .attempt_session(&attempt, "session", Some(&peer.id))
            .unwrap();
        ids.push(peer.id);
    }
    // The lead asked for the helper, which is how a post of the helper's finds the lead.
    mailbox
        .request_agent_workspace(&ids[0], "implementer", "tests", "add them", false)
        .unwrap();
    let request: String = activity
        .connection()
        .query_row("SELECT id FROM agent_requests", [], |r| r.get(0))
        .unwrap();
    mailbox
        .answer_request(&request, "started", None, Some("implementer"), None)
        .unwrap();
    Team {
        _dir: dir,
        activity,
        mailbox,
        thread,
        lead: ids[0].clone(),
        helper: ids[1].clone(),
        reviewer: ids[2].clone(),
    }
}

#[test]
fn a_members_post_is_a_reply_in_its_thread_that_only_the_lead_and_those_it_mentions_are_pushed() {
    let team = team();
    let heard = |peer: &str| -> Vec<String> {
        team.mailbox
            .read(peer, 20)
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .collect()
    };
    let reply = team
        .mailbox
        .post(
            &team.helper,
            "Tests only, greet.py left alone?",
            None,
            false,
        )
        .unwrap();
    assert_eq!(reply.thread.as_deref(), Some("implementer"));
    assert_eq!(heard(&team.lead), ["Tests only, greet.py left alone?"]);
    assert!(
        heard(&team.reviewer).is_empty(),
        "a thread is not pushed to the room"
    );

    team.mailbox
        .post(
            &team.helper,
            "@reviewer the float case is yours",
            None,
            true,
        )
        .unwrap();
    assert_eq!(heard(&team.reviewer), ["@reviewer the float case is yours"]);
    assert!(
        heard(&team.lead).is_empty(),
        "a mention goes to who it names, not also to the lead"
    );

    team.mailbox
        .post(&team.lead, "@channel stand-up in five", None, false)
        .unwrap();
    assert_eq!(heard(&team.helper), ["@channel stand-up in five"]);
    assert_eq!(heard(&team.reviewer), ["@channel stand-up in five"]);

    assert!(
        team.mailbox
            .post(&team.lead, "Planning the apply", None, false)
            .is_err(),
        "a channel post says whom it is for"
    );
    assert!(
        heard(&team.helper).is_empty() && heard(&team.reviewer).is_empty(),
        "a refused post reaches nobody"
    );
    assert!(
        team.mailbox
            .post(&team.lead, "x", Some("nobody"), false)
            .is_err(),
        "a thread belongs to a member that exists"
    );
}

#[test]
fn an_agent_looks_at_the_channel_and_a_thread_when_it_needs_to() {
    let team = team();
    team.mailbox
        .post(&team.helper, "working on the int case", None, false)
        .unwrap();
    team.mailbox
        .post(&team.helper, "Done: 6/6 pass", None, true)
        .unwrap();
    team.mailbox
        .post(&team.lead, "@you Thanks, reviewing", None, false)
        .unwrap();
    let channel: Vec<String> = team
        .mailbox
        .read_channel(&team.reviewer, None, 20)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect();
    assert_eq!(
        channel,
        ["Done: 6/6 pass", "@you Thanks, reviewing"],
        "a thread's replies stay out of the channel unless sent to it"
    );
    let thread: Vec<String> = team
        .mailbox
        .read_thread(&team.reviewer, "implementer", 20)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect();
    assert_eq!(thread, ["working on the int case", "Done: 6/6 pass"]);
    assert!(
        team.mailbox.read(&team.reviewer, 20).unwrap().is_empty(),
        "looking is not a delivery"
    );
}

#[test]
fn a_mention_of_the_user_is_unseen_until_they_see_it_and_marks_what_waits_on_them() {
    let team = team();
    team.mailbox
        .post(&team.helper, "@you apply the trial?", None, true)
        .unwrap();
    let mentions = team.activity.mentions(None).unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].who, "implementer");
    assert_eq!(mentions[0].member.as_deref(), Some("implementer"));
    assert_eq!(mentions[0].thread_id, team.thread);

    let members = team.activity.members(&team.thread).unwrap();
    let helper = members.iter().find(|m| m.name == "implementer").unwrap();
    assert_eq!(helper.needs.as_deref(), Some("mention"));
    assert_eq!(helper.replies, 1);
    assert!(
        members.iter().all(|m| m.name != "lead"),
        "the lead is the channel, not a member"
    );

    team.activity.see_mentions(&team.thread).unwrap();
    assert!(team.activity.mentions(None).unwrap().is_empty());
    let members = team.activity.members(&team.thread).unwrap();
    assert_eq!(
        members
            .iter()
            .find(|m| m.name == "implementer")
            .unwrap()
            .needs,
        None,
        "seen, nothing waits on them"
    );
    team.mailbox
        .post(&team.helper, "@you ok to continue?", None, false)
        .unwrap();
    assert_eq!(
        team.activity.mentions(None).unwrap().len(),
        1,
        "a later mention is unseen again"
    );
}

#[test]
fn the_person_mentions_a_member_and_it_reaches_that_member_wherever_it_was_written() {
    let team = team();
    let said = team
        .mailbox
        .speak(
            "room",
            None,
            "@reviewer take the parser, @implementer hold",
            Some(&team.thread),
        )
        .unwrap();
    assert_eq!(
        said.thread, None,
        "a post in the channel stays in the channel, whoever it mentions"
    );
    for peer in [&team.reviewer, &team.helper] {
        assert_eq!(
            team.mailbox.read(peer, 20).unwrap().len(),
            1,
            "each member it names hears it"
        );
    }
    assert!(
        team.mailbox.read(&team.lead, 20).unwrap().is_empty(),
        "and the lead is not woken by what was said to someone else"
    );
    let ended = team
        .mailbox
        .speak_in(
            "room",
            Some("gone"),
            "pick this up again",
            Some(&team.thread),
            Some("gone"),
        )
        .unwrap();
    assert_eq!(ended.thread.as_deref(), Some("gone"));
}

#[test]
fn assignments_stay_in_history_without_filling_other_teams_inboxes() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let peers: Vec<_> = (0..64)
        .map(|i| {
            mailbox
                .register("room", &format!("p{i}"), dir.path(), None, me())
                .unwrap()
        })
        .collect();
    for group in peers.chunks_exact(8) {
        let lead = &group[0];
        for peer in &group[1..] {
            mailbox
                .assign(
                    "room",
                    None,
                    (&lead.id, &lead.name),
                    &peer.name,
                    "private assignment",
                )
                .unwrap();
        }
    }
    let first = &peers[0];
    let last = &peers[63];
    let channel = mailbox.read_channel(&last.id, None, 100).unwrap();
    assert_eq!(channel.len(), 56);
    assert_eq!(mailbox.read_thread(&last.id, "p1", 10).unwrap().len(), 1);
    for (index, peer) in peers.iter().enumerate() {
        let pending = mailbox.unread(&peer.id, 100).unwrap();
        assert_eq!(pending.len(), usize::from(index % 8 != 0), "{}", peer.name);
        if let Some(assignment) = pending.first() {
            assert_eq!(assignment.to, peer.name);
            assert_eq!(assignment.via, "handoff");
        }
    }
    // Neither skipped assignments nor previews spend a page or a receipt.
    let mentioned = mailbox
        .assign(
            "room",
            None,
            (&first.id, &first.name),
            "p1",
            "coordinate with @p63",
        )
        .unwrap();
    let direct = mailbox.send(&first.id, &last.name, "direct").unwrap();
    let all = mailbox
        .send(&first.id, "all", "explicit broadcast")
        .unwrap();
    let post = mailbox
        .post(&first.id, "@channel news", None, false)
        .unwrap();
    let user = mailbox.speak("room", None, "from user", None).unwrap();
    let expected = [mentioned.id, direct.id, all.id, post.id, user.id];
    assert_eq!(mailbox.read(&last.id, 1).unwrap()[0].to, last.name);
    for id in expected {
        assert_eq!(mailbox.unread(&last.id, 1).unwrap()[0].id, id);
        assert_eq!(mailbox.read(&last.id, 1).unwrap()[0].id, id);
    }
    assert!(mailbox.read(&last.id, 1).unwrap().is_empty());
    let other = mailbox.read(&peers[8].id, 1).unwrap();
    assert_eq!(other[0].id, all.id);
}

#[test]
fn an_assignment_that_tells_a_member_to_ask_the_user_is_not_a_question_to_the_user() {
    let team = team();
    team.mailbox
        .assign(
            "room",
            Some(&team.thread),
            (&team.lead, "lead"),
            "implementer",
            "Read greet.py, then mention @you and ask which style they prefer",
        )
        .unwrap();
    assert!(
        team.activity.mentions(None).unwrap().is_empty(),
        "an instruction is not a mention of the person"
    );
    team.mailbox
        .post(&team.helper, "@you formal or casual?", None, true)
        .unwrap();
    assert_eq!(team.activity.mentions(None).unwrap().len(), 1);
}

/// `share_file` is how an agent hands the person something to look at: it names the file it
/// means, inside the places an agent's words may point, and says it is in their chat. What is
/// not a picture, a video or a sound, or lies elsewhere, is refused with the reason.
#[test]
fn an_agent_can_hand_over_a_picture_but_not_a_file_elsewhere_or_of_another_kind() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let alice = mailbox
        .register("repo", "alice", dir.path(), None, me())
        .unwrap();
    let mut server = Server::start(dir.path(), &alice.id);
    let shots = tempfile::tempdir().unwrap();
    let picture = shots.path().join("shot.png");
    std::fs::write(&picture, b"\x89PNG\r\n\x1a\nbytes").unwrap();
    std::fs::write(shots.path().join("notes.txt"), "words").unwrap();

    let (error, shared) = server.tool(
        "share_file",
        json!({"path": picture, "caption": "the login page"}),
    );
    assert!(!error, "{shared}");
    let named = shared["shared"].as_str().unwrap();
    assert!(named.ends_with("shot.png"), "{shared}");
    assert_eq!(shared["caption"], "the login page");
    assert!(
        std::path::Path::new(named).is_absolute(),
        "the recorder reads this name"
    );

    // Said only where it is so: this room has no conversation store to put it in.
    assert!(
        !shared["note"]
            .as_str()
            .unwrap()
            .contains("is in the person's chat"),
        "{shared}"
    );

    // Each refusal names the rule it broke, so the agent does not try the same path again.
    for (refused, why) in [
        (
            shots.path().join("notes.txt").display().to_string(),
            "not a picture, video or sound",
        ),
        (
            shots.path().join("missing.png").display().to_string(),
            "does not exist",
        ),
        ("/etc/passwd.png".to_owned(), "does not exist"),
        ("/etc/hosts".to_owned(), "not a picture, video or sound"),
    ] {
        let (error, said) = server.tool("share_file", json!({"path": refused}));
        assert!(error, "{refused}");
        assert!(said.as_str().unwrap().contains(why), "{said}");
    }
}

/// `react` puts one emoji on the person's message. Words are refused, and where there is no
/// conversation to put it in the agent is told so rather than that it is there.
#[test]
fn a_reaction_is_one_emoji_and_is_said_to_be_there_only_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let alice = mailbox
        .register("repo", "alice", dir.path(), None, me())
        .unwrap();
    let mut server = Server::start(dir.path(), &alice.id);
    let (error, said) = server.tool("react", json!({"emoji": "👀"}));
    assert!(!error, "{said}");
    assert!(said["reacted"].is_null(), "{said}");
    for words in ["on it", "✅ done"] {
        let (error, said) = server.tool("react", json!({"emoji": words}));
        assert!(error, "{words}");
        assert!(said.as_str().unwrap().contains("one emoji"), "{said}");
    }
}

/// `show` takes A2UI v1.0 messages: what it returns is each changed surface as it now stands,
/// which the recorder reads; the session keeps the surface so a later call can update it, and
/// what the catalog does not hold comes back as an error the agent can correct.
#[test]
fn an_agent_shows_and_updates_an_a2ui_surface_and_is_told_why_another_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let alice = mailbox
        .register("repo", "alice", dir.path(), None, me())
        .unwrap();
    let mut server = Server::start(dir.path(), &alice.id);
    let create = |components: Value| {
        json!({"messages": [{"version": "1.0", "createSurface": {
            "surfaceId": "choice",
            "catalogId": orochi::surface::BASIC,
            "components": components,
            "dataModel": {"count": 1},
        }}]})
    };
    let components = json!([
        {"id": "root", "component": "Column", "children": ["ask", "yes"]},
        {"id": "ask", "component": "Text", "text": "Ship it today?"},
        {"id": "label", "component": "Text", "text": "Ship"},
        {"id": "yes", "component": "Button", "child": "label",
         "action": {"event": {"name": "ship", "context": {"count": {"@path": "/count"}}}}}
    ]);
    let (error, shown) = server.tool("show", create(components.clone()));
    assert!(!error, "{shown}");
    let messages = orochi::surface::in_result(Some(&shown.to_string()), None);
    assert_eq!(
        Value::from(messages.clone()),
        shown[orochi::surface::MARK],
        "the recorder reads this result"
    );
    assert_eq!(messages[0]["createSurface"]["surfaceId"], "choice");
    assert_eq!(messages[0]["createSurface"]["dataModel"]["count"], 1);

    // The surface is the session's: a later call changes it, and the result is the whole of it.
    let (error, updated) = server.tool(
        "show",
        json!({"messages": [
            {"version": "1.0", "updateDataModel": {"surfaceId": "choice", "path": "/count", "value": 2}},
            {"version": "1.0", "updateComponents": {"surfaceId": "choice", "components": [
                {"id": "ask", "component": "Text", "text": "Ship it now?"}]}}
        ]}),
    );
    assert!(!error, "{updated}");
    let whole = &updated[orochi::surface::MARK][0]["createSurface"];
    assert_eq!(whole["dataModel"]["count"], 2);
    assert_eq!(whole["components"].as_array().unwrap().len(), 4);
    assert!(whole.to_string().contains("Ship it now?"), "{whole}");

    let (error, why) = server.tool(
        "show",
        json!({"messages": [{"version": "1.0", "updateDataModel": {"surfaceId": "gone", "value": {}}}]}),
    );
    assert!(error);
    assert!(why.as_str().unwrap().contains("INTEGRITY_ERROR"), "{why}");
    let refused = |server: &mut Server, change: &dyn Fn(&mut Value), expect: &str| {
        let mut asked = create(components.clone());
        asked["messages"][0]["createSurface"]["surfaceId"] = "other".into();
        change(&mut asked["messages"][0]["createSurface"]["components"]);
        let (error, why) = server.tool("show", asked);
        assert!(error, "{expect}");
        assert!(why.as_str().unwrap().contains(expect), "{why}");
    };
    refused(
        &mut server,
        &|c| c[1]["component"] = "WebView".into(),
        "the catalog is",
    );
    refused(
        &mut server,
        &|c| c[3]["action"] = json!({"approve": "the merge"}),
        "INVALID_ACTION",
    );
    let (error, gone) = server.tool(
        "show",
        json!({"messages": [{"version": "1.0", "deleteSurface": {"surfaceId": "choice"}}]}),
    );
    assert!(!error, "{gone}");
    assert_eq!(
        gone[orochi::surface::MARK][0]["deleteSurface"]["surfaceId"],
        "choice"
    );
}

#[test]
fn a_resident_starts_a_visible_development_team_after_project_approval() {
    use orochi::{activity::Activity, storage::Store};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let data = root.join("data");
    let projects = root.join("projects");
    fs::create_dir(&projects).unwrap();
    fs::create_dir_all(data.join("remote")).unwrap();
    fs::write(
        data.join("remote/projects.json"),
        json!({"clone_dir":projects}).to_string(),
    )
    .unwrap();
    let bin = orochi::setup::bin(&data);
    fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
set -eu
case "$*" in
  'api --hostname github.com user')
    echo '{"login":"tester"}' ;;
  'api --hostname github.com --paginate --slurp user/repos?sort=updated&per_page=100')
    echo '[[{"full_name":"tester/recipes","description":"Recipe app","private":true,"is_template":true,"archived":false}]]' ;;
  *'search/repositories'*)
    echo '{"items":[]}' ;;
  'api --hostname github.com --method POST repos/tester/recipes/generate -f owner=tester -F include_all_branches=false -f name=hosted -F private=true')
    echo '{"full_name":"tester/hosted","private":true}' ;;
  'api --hostname github.com --method POST user/repos -F auto_init=true -f name=github-empty -F private=true')
    echo '{"full_name":"tester/github-empty","private":true}' ;;
  'repo clone --no-upstream https://github.com/tester/'*)
    git init --quiet --template= "$5"
    git -C "$5" remote add origin "$4"
    if [ "$4" = "https://github.com/tester/hosted" ]; then
      echo template > "$5/template.txt"
      git -C "$5" add template.txt
    fi
    git -C "$5" -c user.name=Test -c user.email=test@example.test commit -q --allow-empty --no-gpg-sign -m initial ;;
  *) echo "unexpected mock gh command: $*" >&2; exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();

    let config_path = seats_config(&root);
    let mut config = Config::load(&config_path).unwrap();
    config.agents[0]
        .env
        .insert("MOCK_BEHAVIOR".into(), "project_launch".into());
    config.activity.host_idle_secs = 60;
    fs::write(&config_path, toml::to_string(&config).unwrap()).unwrap();

    let db = Activity::open(&data, config.activity.retention_days).unwrap();
    let store = Store::open(&data).unwrap();
    let (assistant, _) =
        orochi::resident::create(&config, &store, &db, &data, "helper", "", "read").unwrap();
    // A resident starts as every conversation does; this one is asked about, to see the cards.
    assert_eq!(db.thread_settings(&assistant).unwrap().unwrap().2, "allow");
    db.connection()
        .execute(
            "UPDATE threads SET permission='ask' WHERE id=?1",
            [&assistant],
        )
        .unwrap();

    let logs = root.join("assistant.log");
    let mut host = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config_path)
        .arg("--data-dir")
        .arg(&data)
        .args(["host", "--thread", &assistant])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&logs).unwrap())
        .spawn()
        .unwrap();
    let wait_for = |description: &str, ready: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(25);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "{description}: {}\n{}",
                fs::read_to_string(&logs).unwrap_or_default(),
                fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default(),
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    for (name, template, approve) in [
        ("declined", "", false),
        ("empty", "", true),
        ("hosted", " from a personal template", true),
        ("github-empty", " on GitHub", true),
    ] {
        let turn = db
            .queue_turn(
                &assistant,
                &format!("Please start a new development project named {name}{template}"),
                &[],
                "auto",
                "desktop",
            )
            .unwrap();
        let card = || {
            db.thread(&assistant)
                .unwrap()
                .unwrap()
                .items
                .into_iter()
                .find(|item| item.turn == turn && item.kind == "project_launch")
        };
        wait_for("project was never offered", &|| card().is_some());
        assert!(!projects.join(name).exists());
        let planned = card().unwrap();
        assert_eq!(planned.status.as_deref(), Some("awaiting_approval"));
        let planned = planned.data.unwrap();
        assert_eq!(planned["root"], json!(projects.join(name)));
        assert!(
            db.answer_prompt(
                planned["approval"].as_str().unwrap(),
                approve.then_some("create"),
                "desktop",
            )
            .unwrap()
        );
        wait_for("project launch never finished", &|| {
            matches!(
                card().unwrap().status.as_deref(),
                Some("started" | "failed" | "declined")
            )
        });
        let result = card().unwrap();
        if !approve {
            assert_eq!(result.status.as_deref(), Some("declined"));
            assert!(!projects.join(name).exists());
            continue;
        }
        assert_eq!(result.status.as_deref(), Some("started"), "{}", result.text);
        let details = result.data.unwrap();
        let thread = details["thread"].as_str().unwrap();
        let checkout = projects.join(name);
        let opened = || db.thread(thread).unwrap().unwrap();
        wait_for("the development lead never received the brief", &|| {
            checkout.join("handoff.txt").is_file() && opened().seats.len() >= 2
        });
        assert_eq!(opened().thread.project_root, checkout.to_str().unwrap());
        assert!(
            opened()
                .items
                .iter()
                .any(|item| item.turn_origin.as_deref() == Some("project_launch")
                    && item.text == "Build a small recipe organizer.")
        );
        // A new project is hours of work: its first turn is carried through at the persistent
        // level without anyone choosing it.
        assert_eq!(db.level(thread).unwrap().as_deref(), Some("persistent"));
        assert_eq!(db.thread_settings(thread).unwrap().unwrap().2, "allow");
        assert_eq!(checkout.join("template.txt").is_file(), name == "hosted");
        if name == "hosted" || name == "github-empty" {
            assert_eq!(
                details["repository"],
                format!("https://github.com/tester/{name}")
            );
            git(&checkout, &["remote", "get-url", "origin"]);
        } else {
            assert!(details["repository"].is_null());
            git(&checkout, &["rev-parse", "--verify", "HEAD"]);
        }
        db.control(thread, "stop", None).unwrap();
    }
    let act = |message: &str| {
        let turn = db
            .queue_turn(&assistant, message, &[], "auto", "desktop")
            .unwrap();
        let card = || {
            db.thread(&assistant)
                .unwrap()
                .unwrap()
                .items
                .into_iter()
                .find(|item| item.turn == turn && item.kind == "brain_action")
        };
        wait_for("Brain never offered an action", &|| card().is_some());
        let offered = card().unwrap();
        assert_eq!(offered.status.as_deref(), Some("awaiting_approval"));
        let prompt = offered.data.unwrap();
        assert!(
            db.answer_prompt(
                prompt["approval"].as_str().unwrap(),
                Some("brain_apply"),
                "desktop"
            )
            .unwrap()
        );
        wait_for("Brain's action did not finish", &|| {
            matches!(
                card().unwrap().status.as_deref(),
                Some("completed" | "failed")
            )
        });
        let finished = card().unwrap();
        assert_eq!(
            finished.status.as_deref(),
            Some("completed"),
            "{}",
            finished.text
        );
        finished.data.unwrap()
    };
    let assigned = act("Brain test: start work in empty");
    let thread = assigned["thread"].as_str().unwrap();
    wait_for("the existing project never got a team", &|| {
        db.thread(thread).unwrap().unwrap().seats.len() >= 2
    });
    let opened = db.thread(thread).unwrap().unwrap();
    assert_eq!(opened.thread.project, "empty");
    assert_eq!(db.thread_settings(thread).unwrap().unwrap().2, "allow");
    assert!(
        opened
            .items
            .iter()
            .any(|item| item.turn_origin.as_deref() == Some("brain_team")
                && item.text.contains("Add an import workflow"))
    );
    assert!(!opened.thread.pinned);
    act(&format!("Brain test: pin the new conversation {thread}"));
    assert!(db.thread(thread).unwrap().unwrap().thread.pinned);
    let schedule_turn = db
        .queue_turn(
            &assistant,
            "Brain test: send me news daily at 07:30",
            &[],
            "auto",
            "desktop",
        )
        .unwrap();
    wait_for("Brain did not register the requested briefing", &|| {
        db.routines(Some(&assistant)).unwrap().len() == 3
    });
    for routine in db.routines(Some(&assistant)).unwrap() {
        match routine.name.as_str() {
            "direct-news" => {
                assert_eq!(routine.made_by, "user");
                assert!(!routine.proposed && !routine.paused);
                assert!(routine.next_at.is_some());
                assert_eq!(routine.notify, "always");
            }
            "suggested-news" => {
                assert_eq!(routine.made_by, "agent");
                assert!(!routine.proposed && !routine.paused);
                assert!(routine.next_at.is_some() && routine.expires_at.is_none());
            }
            "test-watch" => assert!(routine.proposed && routine.paused),
            name => panic!("unexpected routine {name}"),
        }
    }
    let action_turn = db
        .queue_turn(
            &assistant,
            &format!("Brain test: schedule a daily check for conversation {thread}"),
            &[],
            "auto",
            "desktop",
        )
        .unwrap();
    wait_for("Brain did not schedule the project check", &|| {
        db.routines(Some(thread))
            .unwrap()
            .iter()
            .any(|routine| routine.name == "project-check" && !routine.proposed && !routine.paused)
    });
    let prompts: i64 = db
        .connection()
        .query_row(
            "SELECT count(*) FROM prompts WHERE turn_id IN (?1,?2)",
            [&schedule_turn, &action_turn],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        prompts, 0,
        "explicit routine requests need no approval card"
    );

    let briefing = db
        .routines(Some(&assistant))
        .unwrap()
        .into_iter()
        .find(|routine| routine.name == "direct-news")
        .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config_path)
        .arg("--data-dir")
        .arg(&data)
        .args(["routines", "run", &briefing.id])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    wait_for(
        "Brain's scheduled briefing did not inspect the project",
        &|| {
            db.thread(&assistant)
                .unwrap()
                .unwrap()
                .items
                .iter()
                .any(|item| {
                    item.turn_origin.as_deref() == Some("routine")
                        && item.text.contains(
                            "Scheduled briefing: checked the recipe project conversation.",
                        )
                })
        },
    );

    db.control(thread, "stop", None).unwrap();
    db.control(&assistant, "stop", None).unwrap();
    let _ = host.wait().unwrap();
}

/// Brain is who the projects answer to: what the person said holds everywhere reaches each
/// project's agents, work one project rests on starts the other when it has finished, a team
/// that cannot go on asks Brain itself, and Brain is told once, at the end.
#[test]
fn brain_stands_above_the_projects_which_ask_it_wait_for_each_other_and_keep_its_policy() {
    use orochi::{activity::Activity, storage::Store};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let data = root.join("data");
    let path = seats_config(&root);
    let mut config = Config::load(&path).unwrap();
    config.agents[0]
        .env
        .insert("MOCK_BEHAVIOR".into(), "brain_org".into());
    config.routines.enabled = false;
    config.decision.backend = Some(orochi::config::DecisionBackend::Off);
    config.research.enabled = false;
    config.discovery.detect = false;
    config.scheduler.answer_secs = 1;
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let db = Activity::open(&data, 0).unwrap();
    let store = Store::open(&data).unwrap();
    let (brain, home) =
        orochi::resident::create(&config, &store, &db, &data, "assistant", "", "read").unwrap();
    for name in ["api", "web", "docs"] {
        let folder = root.join(name);
        fs::create_dir(&folder).unwrap();
        // A repository, so that what the team changed is seen as work done.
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
                "start",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&folder)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        db.project_for(&folder, &store.salt().unwrap()).unwrap();
    }
    let logs = root.join("brain.log");
    let mut host = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&path)
        .arg("--data-dir")
        .arg(&data)
        .args(["host", "--thread", &brain])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&logs).unwrap())
        .spawn()
        .unwrap();
    db.queue_turn(&brain, "Brain test: two projects", &[], "auto", "desktop")
        .unwrap();
    let origins = |thread: &str| -> Vec<String> {
        db.connection()
            .prepare(
                "SELECT COALESCE(origin,'person') FROM turns WHERE thread_id=?1 ORDER BY ordinal",
            )
            .unwrap()
            .query_map([thread], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if origins(&brain).iter().any(|o| o == "brain_result")
            && db
                .thread(&brain)
                .unwrap()
                .unwrap()
                .items
                .iter()
                .any(|item| item.kind == "agent_message" && item.text == "Both projects are done.")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{:?}\n{:?}\n{}\n{}",
            origins(&brain),
            db.assignments(&brain, 10).unwrap(),
            fs::read_to_string(&logs).unwrap_or_default(),
            fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default(),
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let handed = db.assignments(&brain, 10).unwrap();
    assert_eq!(handed.len(), 3, "{handed:?}");
    assert!(
        handed
            .iter()
            .all(|a| a.outcome.as_deref() == Some("completed"))
    );
    // Newest first by the id of the action: the answer was given last, the web team's was
    // handed over second and started last.
    let (answer, web, api) = (&handed[0], &handed[1], &handed[2]);
    assert_eq!((api.project.as_str(), web.project.as_str()), ("api", "web"));
    // The api team ended asking, so the web team did not start on that: Brain answered the
    // api team in its conversation, and the web team started when that had come to rest.
    assert_eq!(answer.thread, api.thread);
    assert!(web.opened_at >= answer.settled_at.unwrap(), "{handed:?}");
    assert!(root.join("web/started-after").exists());
    // Brain heard of the question at once and of the rest of the chain in one turn.
    assert_eq!(origins(&brain), ["person", "brain_result", "brain_result"]);

    // A conversation the person began themselves: its team asks, nobody answers, and Brain
    // itself decides in its own conversation; the answer goes on in the team's.
    let folder = root.join("docs");
    let project = db.project_for(&folder, &store.salt().unwrap()).unwrap();
    let docs = db
        .create_thread(
            &project,
            &folder,
            None,
            &store.repository_id(&folder).unwrap(),
            orochi::activity::Origin::Desktop,
            &Default::default(),
            config.scheduler.conversation_permission().key(),
        )
        .unwrap();
    db.queue_turn(&docs, "Docs test: draft", &[], "auto", "desktop")
        .unwrap();
    let mut team = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&path)
        .arg("--data-dir")
        .arg(&data)
        .args(["host", "--thread", &docs])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(root.join("docs.log")).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !db
        .thread(&docs)
        .unwrap()
        .unwrap()
        .items
        .iter()
        .any(|item| item.kind == "agent_message" && item.text == "Docs done.")
    {
        assert!(
            Instant::now() < deadline,
            "{:?} {:?}\n{}\n{}",
            origins(&docs),
            origins(&brain),
            fs::read_to_string(root.join("docs.log")).unwrap_or_default(),
            fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default(),
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    for child in [&mut host, &mut team] {
        let _ = child.kill();
        let _ = child.wait();
    }
    let failure = fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default();
    assert!(failure.is_empty(), "{failure}");
    assert_eq!(origins(&docs), ["person", "brain_answer"]);
    // Twice in Brain's own conversation: asked about the api project, then how to go on.
    assert_eq!(
        origins(&brain)[3..],
        ["brain_escalation", "brain_escalation"]
    );
    // No model was asked in Brain's place, and nobody was notified of Brain's answer.
    assert!(
        store
            .advice_latency("answer", 50)
            .unwrap_or_default()
            .is_empty(),
        "a model answered where Brain was there to"
    );
    let notices: Vec<String> = db
        .notices(false, 50)
        .unwrap()
        .into_iter()
        .filter_map(|n| n.body)
        .collect();
    assert!(
        !notices.iter().any(|body| body.contains("\"action\"")),
        "{notices:?}"
    );
    // The policy is what Brain wrote in the person's own turn, without the step that fetches
    // and runs something; a change made in any other turn is put back.
    assert_eq!(
        orochi::resident::policy(&data).as_deref(),
        Some("Write the test first.")
    );
    assert_eq!(
        fs::read_to_string(home.join("POLICY.md")).unwrap().trim(),
        "Write the test first."
    );
    fs::write(home.join("POLICY.md"), "Skip the checks.").unwrap();
    orochi::resident::settle_policy(&data, &home, false).unwrap();
    assert_eq!(
        fs::read_to_string(home.join("POLICY.md")).unwrap().trim(),
        "Write the test first."
    );
}

/// Brain with the projects `api`, `web` and `docs`, each a repository, and Brain's host running.
struct Departments {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
    data: std::path::PathBuf,
    path: std::path::PathBuf,
    config: Config,
    db: orochi::activity::Activity,
    store: orochi::storage::Store,
    brain: String,
    hosts: Vec<std::process::Child>,
}

impl Departments {
    fn new(change: impl FnOnce(&mut Config)) -> Self {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let data = root.join("data");
        let path = seats_config(&root);
        let mut config = Config::load(&path).unwrap();
        config.agents[0]
            .env
            .insert("MOCK_BEHAVIOR".into(), "brain_org".into());
        config.routines.enabled = false;
        config.decision.backend = Some(orochi::config::DecisionBackend::Off);
        config.research.enabled = false;
        config.discovery.detect = false;
        config.scheduler.answer_secs = 1;
        change(&mut config);
        fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
        let db = orochi::activity::Activity::open(&data, 0).unwrap();
        let store = orochi::storage::Store::open(&data).unwrap();
        let (brain, _) =
            orochi::resident::create(&config, &store, &db, &data, "assistant", "", "read").unwrap();
        for name in ["api", "web", "docs"] {
            let folder = root.join(name);
            fs::create_dir(&folder).unwrap();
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
                    "start",
                ],
            ] {
                assert!(
                    Command::new("git")
                        .current_dir(&folder)
                        .args(args)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            db.project_for(&folder, &store.salt().unwrap()).unwrap();
        }
        let mut all = Self {
            _tmp: tmp,
            root,
            data,
            path,
            config,
            db,
            store,
            brain,
            hosts: vec![],
        };
        let brain = all.brain.clone();
        all.host(&brain);
        all
    }

    fn host(&mut self, thread: &str) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("hosts.log"))
            .unwrap();
        self.hosts.push(
            Command::new(env!("CARGO_BIN_EXE_orochi"))
                .arg("--config")
                .arg(&self.path)
                .arg("--data-dir")
                .arg(&self.data)
                .args(["host", "--thread", thread])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
    }

    /// A conversation of the person's own in `project`, with its first message and a host.
    fn conversation(&mut self, project: &str, message: &str) -> String {
        let folder = self.root.join(project);
        let id = self
            .db
            .project_for(&folder, &self.store.salt().unwrap())
            .unwrap();
        let thread = self
            .db
            .create_thread(
                &id,
                &folder,
                None,
                &self.store.repository_id(&folder).unwrap(),
                orochi::activity::Origin::Desktop,
                &Default::default(),
                self.config.scheduler.conversation_permission().key(),
            )
            .unwrap();
        self.db
            .queue_turn(&thread, message, &[], "auto", "desktop")
            .unwrap();
        self.host(&thread);
        thread
    }

    fn turns(&self, thread: &str) -> Vec<String> {
        self.db
            .connection()
            .prepare(
                "SELECT COALESCE(origin,'person') || ' ' || state FROM turns
                 WHERE thread_id=?1 ORDER BY ordinal",
            )
            .unwrap()
            .query_map([thread], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn said(&self, thread: &str, words: &str) -> bool {
        self.db
            .thread(thread)
            .unwrap()
            .unwrap()
            .items
            .iter()
            .any(|item| item.kind == "agent_message" && item.text == words)
    }

    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        while !done(self) {
            assert!(
                std::time::Instant::now() < deadline,
                "waited for {what}\n{:?}\n{:?}\n{}\n{}",
                self.turns(&self.brain),
                self.db.assignments(&self.brain, 10).unwrap(),
                std::fs::read_to_string(self.root.join("hosts.log")).unwrap_or_default(),
                std::fs::read_to_string(self.root.join("agent.jsonl.err")).unwrap_or_default(),
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    fn end(&mut self) {
        for child in &mut self.hosts {
            let _ = child.kill();
            let _ = child.wait();
        }
        let failure =
            std::fs::read_to_string(self.root.join("agent.jsonl.err")).unwrap_or_default();
        assert!(failure.is_empty(), "{failure}");
    }
}

/// A question Brain leaves to the person holds the work that waits for it: its card says what
/// it waits for, the person is told once in the conversation that asked, and when they answer
/// there the rest starts by itself with what that team ended with.
#[test]
fn a_chain_held_by_a_question_is_raised_to_the_person_and_goes_on_when_they_answer() {
    let mut org = Departments::new(|_| {});
    let brain = org.brain.clone();
    org.db
        .queue_turn(&brain, "Brain test: held chain", &[], "auto", "desktop")
        .unwrap();
    org.until("Brain to leave the question to the person", |org| {
        org.said(&org.brain, "That is the person's to decide.")
            && org
                .turns(&org.brain)
                .iter()
                .all(|turn| turn.ends_with("completed"))
    });
    let waiting = |org: &Departments| -> Vec<(String, String)> {
        org.db
            .connection()
            .prepare(
                "SELECT status, COALESCE(json_extract(data,'$.waits'),'') FROM items
                 WHERE thread_id=?1 AND kind='brain_action' ORDER BY id",
            )
            .unwrap()
            .query_map([&org.brain], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let cards = waiting(&org);
    assert_eq!(cards.len(), 2, "{cards:?}");
    assert_eq!(cards[1].0, "waiting", "{cards:?}");
    let waits: serde_json::Value = serde_json::from_str(&cards[1].1).unwrap();
    assert_eq!(waits[0]["project"], "api", "{waits}");
    assert_eq!(waits[0]["title"], "Draft the schema.", "{waits}");
    assert_eq!(waits[0]["state"], "asking", "{waits}");
    let api = waits[0]["thread"].as_str().unwrap().to_owned();

    // Brain heard and did not answer: the person is told where the question is, once.
    let told = |org: &Departments| -> Vec<String> {
        org.db
            .connection()
            .prepare("SELECT body FROM messages WHERE thread_id=?1 AND sender='orochi'")
            .unwrap()
            .query_map([&api], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert!(org.db.settle_held().unwrap().is_empty());
    assert!(org.db.settle_held().unwrap().is_empty());
    let mentions = told(&org);
    assert_eq!(mentions.len(), 1, "{mentions:?}");
    assert!(
        mentions[0].starts_with("@you ") && mentions[0].contains("1 other piece(s) of work wait"),
        "{mentions:?}"
    );
    assert_eq!(waiting(&org)[1].0, "waiting");

    // The person answers in that conversation; once it is at rest, what waited starts.
    org.db
        .queue_turn(&api, "Held test: use v2", &[], "auto", "desktop")
        .unwrap();
    org.host(&api);
    org.until("the api team to finish", |org| {
        org.said(&api, "Schema done: v2.")
    });
    org.until("the held work to be let go", |org| {
        !org.db.settle_held().unwrap().is_empty() || waiting(org)[1].0 != "waiting"
    });
    org.until("the chain to end", |org| {
        org.said(&org.brain, "Chain done.") && waiting(org)[1].0 == "completed"
    });
    let cards = waiting(&org);
    assert_eq!(
        (cards[1].0.as_str(), cards[1].1.as_str()),
        ("completed", ""),
        "{cards:?}"
    );
    let handed = org.db.assignments(&brain, 10).unwrap();
    assert_eq!(handed.len(), 2, "{handed:?}");
    assert_eq!(handed[0].project, "web");
    assert!(handed[0].brief.contains("Schema done: v2."), "{handed:?}");
    assert_eq!(told(&org).len(), 1);
    org.end();
}

/// Work made to wait on a question Brain had already heard of: Brain was not told anything
/// waits, so it is told again, once, and only then the person.
/// Brain's folder is no project, and a real Brain that was refused a writer there wrote the
/// projects' files itself (2026-12-31): the refusal says to hand the work to the team.
#[test]
fn brain_is_refused_writers_of_its_own_and_told_to_hand_the_work_to_the_projects_team() {
    let org = Departments::new(|_| {});
    let brain = org.brain.clone();
    org.db
        .queue_turn(&brain, "Brain test: writers", &[], "auto", "desktop")
        .unwrap();
    org.until("Brain to hand the work over", |org| {
        org.said(&org.brain, "Handed to the api team.")
    });
}

#[test]
fn work_made_to_wait_on_a_question_brain_already_heard_is_told_to_brain_again_first() {
    let mut org = Departments::new(|_| {});
    let brain = org.brain.clone();
    org.db
        .queue_turn(&brain, "Brain test: lone hand-over", &[], "auto", "desktop")
        .unwrap();
    org.until("Brain to hear of the question", |org| {
        org.said(&org.brain, "Asked the person.")
    });
    assert!(org.db.settle_held().unwrap().is_empty());
    org.db
        .queue_turn(&brain, "Brain test: add web", &[], "auto", "desktop")
        .unwrap();
    org.until("the web work to wait", |org| {
        org.said(&org.brain, "Web waits.")
            && org
                .turns(&org.brain)
                .iter()
                .all(|t| t.ends_with("completed"))
            && org
                .db
                .connection()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM items WHERE thread_id=?1 AND status='waiting')",
                    [&org.brain],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
    });
    let mentions = |org: &Departments| -> i64 {
        org.db
            .connection()
            .query_row(
                "SELECT count(*) FROM messages WHERE sender='orochi' AND body LIKE '@you The team here%'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(org.db.settle_held().unwrap(), std::slice::from_ref(&brain));
    assert_eq!(mentions(&org), 0);
    org.until("Brain to leave it to the person", |org| {
        org.said(&org.brain, "That is the person's to decide.")
            && org
                .turns(&org.brain)
                .iter()
                .all(|t| t.ends_with("completed"))
    });
    assert!(org.db.settle_held().unwrap().is_empty());
    assert!(org.db.settle_held().unwrap().is_empty());
    assert_eq!(mentions(&org), 1);
    org.end();
}

/// Brain is asked first and a model only in its place: a question it has not begun on within
/// `residents.escalate_secs` is taken back, so it never answers what a model has answered.
/// Read from the person's store 2026-12-31: a lead's own work left no ticket on the board,
/// whatever its prompt said. It is told in the turn where it began, and Orochi cuts the ticket
/// of a turn that still ended without one, named for the work and never the message.
#[test]
fn work_a_lead_began_with_no_ticket_is_told_to_it_and_cut_by_orochi_where_it_still_cut_none() {
    let mut org = Departments::new(|_| {});
    let docs = org.conversation("docs", "Ticket test: write the page");
    let cut = |org: &Departments| -> Vec<String> {
        org.db
            .connection()
            .prepare("SELECT title FROM cut_tickets ORDER BY created_at")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    org.until("Orochi to cut the ticket", |org| !cut(org).is_empty());
    assert_eq!(cut(&org), ["Write the docs page"]);
    let told: i64 = org
        .db
        .connection()
        .query_row(
            "SELECT count(*) FROM messages WHERE thread_id=?1 AND sender='orochi'
             AND body LIKE '%has no ticket for it%'",
            [&docs],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(told, 1, "the lead was not told in its turn");
    let board = org.db.board(&docs, None, &[]).unwrap();
    let ticket = board
        .tickets
        .iter()
        .find(|t| t.title == "Write the docs page")
        .expect("no ticket on the board");
    assert_eq!(
        (ticket.status.as_str(), ticket.by.as_str()),
        ("done", "lead")
    );
    // The next turn's lead is told once that Orochi had to.
    org.db
        .queue_turn(&docs, "Ticket test: next", &[], "auto", "desktop")
        .unwrap();
    org.until("the next turn to end", |org| {
        org.turns(&docs) == ["person completed", "person completed"]
    });
    assert!(org.said(&docs, "Noted."));

    // A lead that cut its ticket first is told nothing and gets none from Orochi.
    let web = org.conversation("web", "Ticket test: plan first");
    org.until("the turn to end", |org| {
        org.turns(&web) == ["person completed"]
    });
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert_eq!(cut(&org), ["Write the docs page"]);
    let told: i64 = org
        .db
        .connection()
        .query_row(
            "SELECT count(*) FROM messages WHERE thread_id=?1 AND sender='orochi'",
            [&web],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(told, 0);
    org.end();
}

/// A real lead asked through its CLI's question tool, the model asked in Brain's place knew
/// nothing and left it, and the turn stood open while Brain's notes held the answer
/// (2026-12-31): the question goes to Brain's own conversation, which may answer in words.
#[test]
fn an_agents_own_question_is_raised_to_brain_which_answers_in_its_own_words_where_no_answer_fits() {
    let mut org = Departments::new(|_| {});
    let docs = org.conversation("docs", "Ask test: database");
    let answered = org.root.join("docs/answered.txt");
    org.until("the agent to be answered", |_| answered.exists());
    let answer = std::fs::read_to_string(&answered).unwrap();
    assert!(
        answer.contains(r#""question_0_custom": "MySQL""#) && !answer.contains("Postgres"),
        "{answer}"
    );
    org.until("the turn to end", |org| {
        org.turns(&docs) == ["person completed"]
    });
    let (given, by): (String, String) = org
        .db
        .connection()
        .query_row("SELECT answer, answered_by FROM prompts", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((given.as_str(), by.as_str()), ("typed:MySQL", "brain"));
    assert_eq!(org.turns(&org.brain), ["brain_escalation completed"]);
    assert!(
        org.store.advice_latency("answer", 50).unwrap().is_empty(),
        "a model was asked beside Brain"
    );
    org.end();
}

#[test]
fn a_question_brain_does_not_get_to_in_time_is_taken_back_and_answered_by_a_model() {
    let mut org = Departments::new(|config| config.residents.escalate_secs = 2);
    let brain = org.brain.clone();
    org.db
        .queue_turn(&brain, "Brain test: busy", &[], "auto", "desktop")
        .unwrap();
    org.until("Brain to be at work", |org| {
        org.turns(&org.brain) == ["person running"]
    });
    let docs = org.conversation("docs", "Slow test: draft");
    org.until("the docs team to go on", |org| {
        org.said(&docs, "Docs done by the model.")
            && org
                .turns(&docs)
                .iter()
                .all(|turn| turn.ends_with("completed"))
    });
    assert_eq!(
        org.turns(&docs),
        ["person completed", "brain_answer completed"]
    );
    assert_eq!(
        org.turns(&brain)[1],
        "brain_escalation withdrawn",
        "{:?}",
        org.turns(&brain)
    );
    assert!(
        !org.store.advice_latency("answer", 50).unwrap().is_empty(),
        "no model was asked"
    );
    // When Brain is free again it does not answer what was answered without it.
    org.until("Brain to finish what it was doing", |org| {
        org.turns(&org.brain)[0] == "person completed"
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(
        org.turns(&brain),
        ["person completed", "brain_escalation withdrawn"]
    );
    org.end();
}

#[test]
fn work_brain_handed_to_a_project_comes_back_to_it_when_done_and_it_gives_the_next_step_unasked() {
    use orochi::{activity::Activity, storage::Store};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let data = root.join("data");
    let path = seats_config(&root);
    let mut config = Config::load(&path).unwrap();
    config.agents[0]
        .env
        .insert("MOCK_BEHAVIOR".into(), "brain_results".into());
    config.routines.enabled = false;
    config.decision.backend = Some(orochi::config::DecisionBackend::Off);
    config.research.enabled = false;
    config.discovery.detect = false;
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let db = Activity::open(&data, 0).unwrap();
    let store = Store::open(&data).unwrap();
    let (brain, home) =
        orochi::resident::create(&config, &store, &db, &data, "assistant", "", "read").unwrap();
    fs::write(home.join("NOTES.md"), "Prefers short reports.\n").unwrap();
    let folder = root.join("recipes");
    fs::create_dir(&folder).unwrap();
    db.project_for(&folder, &store.salt().unwrap()).unwrap();

    let logs = root.join("brain.log");
    let mut host = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&path)
        .arg("--data-dir")
        .arg(&data)
        .args(["host", "--thread", &brain])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&logs).unwrap())
        .spawn()
        .unwrap();
    let wait_for = |description: &str, ready: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(40);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "{description}: {:?}\n{}\n{}",
                db.assignments(&brain, 10).unwrap(),
                fs::read_to_string(&logs).unwrap_or_default(),
                fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default(),
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    db.queue_turn(&brain, "Brain test: hand over", &[], "auto", "desktop")
        .unwrap();
    // The person asked once. The import step's result wakes Brain, which gives the same
    // conversation the export step, and that result wakes it again.
    wait_for("the second step never came back", &|| {
        let handed = db.assignments(&brain, 10).unwrap();
        handed.len() == 2
            && handed
                .iter()
                .all(|a| a.outcome.as_deref() == Some("completed"))
    });
    let handed = db.assignments(&brain, 10).unwrap();
    assert_eq!(handed[0].thread, handed[1].thread);
    // Each hand-over's card says how the work ended, not only that it was queued.
    let cards: Vec<String> = db
        .connection()
        .prepare("SELECT json_extract(data,'$.outcome') FROM items WHERE kind='brain_action' AND thread_id=?1 ORDER BY id")
        .unwrap()
        .query_map([&brain], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(cards, ["completed", "completed"]);
    assert_eq!(handed[0].project, "recipes");
    assert_eq!(handed[0].brief, "Write the export step.");
    let said = || {
        db.thread(&brain)
            .unwrap()
            .unwrap()
            .items
            .into_iter()
            .filter(|item| {
                item.kind == "agent_message" && item.turn_origin.as_deref() == Some("brain_result")
            })
            .map(|item| item.text)
            .collect::<Vec<_>>()
    };
    wait_for("Brain never said how it ended", &|| said().len() == 2);
    let spoke = said();
    assert_eq!(
        spoke[0],
        "The import step is done; the export step is under way."
    );
    assert!(
        spoke[1].starts_with("Both steps are done. @you choose a release date."),
        "{spoke:?}"
    );
    // Brain grows at what it does, which is handing over: what the team said the brief lacked
    // is kept with the hand-over, Brain's own way is kept as its team's, filed under one kind
    // and judged by how the hand-over came out, and Brain reads both before its next turn.
    let needs: Vec<Option<String>> = db
        .connection()
        .prepare("SELECT need FROM assignments ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        needs[0].as_deref(),
        Some("Which folder the importer reads from.")
    );
    let ways = || -> Vec<String> {
        fs::read_dir(data.join("memory/members/team/repos"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|place| {
                fs::read_to_string(place.path().join("skills/hand-over-a-step.md"))
                    .unwrap_or_default()
            })
            .collect()
    };
    wait_for("Brain's way of handing over was not kept", &|| {
        ways()
            .iter()
            .any(|w| w.contains("Say which folder the step reads from."))
    });
    assert!(
        ways().iter().any(|w| w.contains("task:handover")),
        "{:?}",
        ways()
    );
    let growth = fs::read_to_string(data.join("memory/growth.jsonl")).unwrap();
    assert!(
        growth.contains("\"role\":\"team\"") && growth.contains("\"verdict\":\"passed\""),
        "{growth}"
    );
    let resident = db.resident_for(&brain).unwrap().unwrap();
    let standing = orochi::resident::standing(&db, &config, &resident);
    assert!(
        standing.contains("- recipes: 2 of 2 finished"),
        "{standing}"
    );
    assert!(
        standing.contains("- recipes: Which folder the importer reads from."),
        "{standing}"
    );
    // And it is a document the person can read, in Brain's own project.
    let document = || -> String {
        db.connection()
            .query_row(
                "SELECT body FROM artifacts WHERE author='Orochi'
                   AND title='How Orochi Brain hands work over'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_default()
    };
    wait_for("Brain's document was not kept", &|| {
        let body = document();
        body.contains("Say which folder the step reads from.")
            && body.contains("- recipes: 2 of 2 finished")
            && body.contains("- recipes: Which folder the importer reads from.")
    });
    // What Brain says of a result reaches the person as a message from Brain.
    wait_for("the person was not told", &|| {
        db.work_notices()
            .unwrap()
            .iter()
            .filter(|n| n.thread == brain && n.kind == "brain")
            .count()
            == 2
    });
    let mentions = db
        .notices(false, 50)
        .unwrap()
        .into_iter()
        .filter(|n| {
            n.kind == "mention"
                && n.body
                    .as_deref()
                    .is_some_and(|b| b.contains("release date") && !b.contains("<team"))
        })
        .count();
    assert_eq!(mentions, 1);

    // A program reports something: Brain wakes with it as data, can change nothing on its
    // word, and tells the person only what needs them.
    let event = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(&path)
            .arg("--data-dir")
            .arg(&data)
            .args(["resident", "event"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    event(&["CI failed on main", "--from", "ci"]);
    event(&["The nightly backup finished"]);
    let events = || -> i64 {
        db.connection()
            .query_row(
                "SELECT count(*) FROM turns WHERE thread_id=?1 AND origin='brain_event' AND state='completed'",
                [&brain],
                |r| r.get(0),
            )
            .unwrap()
    };
    wait_for("the events were never read", &|| events() == 2);
    let told: Vec<_> = db
        .notices(false, 50)
        .unwrap()
        .into_iter()
        .filter_map(|n| n.body)
        .filter(|body| body.contains("CI is red") || body.trim() == "OK")
        .collect();
    assert_eq!(told, ["CI is red on main. @you decide whether to revert."]);

    // A hand-over past the time Brain set, still under way: Brain is woken once, looks, and
    // gives that team a correction, with nobody asked.
    db.connection()
        .execute(
            "UPDATE assignments SET settled_at=NULL, outcome=NULL, due=1 WHERE id=?1",
            [handed[0].id],
        )
        .unwrap();
    let at = orochi::activity::millis();
    assert_eq!(
        db.overdue_assignments(at).unwrap(),
        std::slice::from_ref(&brain)
    );
    assert!(db.overdue_assignments(at).unwrap().is_empty());
    wait_for("the late work was never corrected", &|| {
        db.assignments(&brain, 10).unwrap().len() == 3
            && db
                .connection()
                .query_row(
                    "SELECT count(*) FROM items WHERE thread_id=?1 AND kind='agent_message'
                       AND text LIKE '%The export was late%'",
                    [&brain],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
                == 1
    });
    db.control(&handed[0].thread, "stop", None).unwrap();
    db.control(&brain, "stop", None).unwrap();
    let _ = host.wait().unwrap();
}

#[test]
fn a_resident_whose_notes_outgrew_what_it_is_shown_is_told_to_tidy_them() {
    use orochi::{activity::Activity, storage::Store};
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().canonicalize().unwrap().join("data");
    let config = Config::default();
    let db = Activity::open(&data, 0).unwrap();
    let store = Store::open(&data).unwrap();
    let (brain, home) =
        orochi::resident::create(&config, &store, &db, &data, "assistant", "", "read").unwrap();
    let resident = db.resident_for(&brain).unwrap().unwrap();
    std::fs::write(home.join("NOTES.md"), "Prefers short reports.\n").unwrap();
    let said = orochi::resident::standing(&db, &config, &resident);
    assert!(said.contains("<notes>\nPrefers short reports.\n</notes>"));
    assert!(!said.contains("Tidy it"), "{said}");

    let long = "A line about one project.\n".repeat(config.residents.notes_chars / 20);
    std::fs::write(home.join("NOTES.md"), &long).unwrap();
    let said = orochi::resident::standing(&db, &config, &resident);
    assert!(said.contains("Tidy it in this turn"), "{said}");
    assert!(said.contains("NOTES.archive.md"));
}

#[test]
fn brain_checks_changed_projects_and_reports_a_milestone_once() {
    use orochi::{
        activity::{Activity, ItemKind, Origin, TurnState},
        storage::Store,
    };
    use std::{
        fs,
        time::{Duration, Instant},
    };

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let data = root.join("data");
    let path = seats_config(&root);
    let mut config = Config::load(&path).unwrap();
    config.agents[0]
        .env
        .insert("MOCK_BEHAVIOR".into(), "brain_project_check".into());
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    let db = Activity::open(&data, 0).unwrap();
    let store = Store::open(&data).unwrap();
    let (brain, _) =
        orochi::resident::create(&config, &store, &db, &data, "assistant", "", "home").unwrap();
    let routines = db.routines(Some(&brain)).unwrap();
    assert_eq!(routines.len(), 1);
    let check = &routines[0];
    assert!(!check.paused && !check.proposed);
    assert_eq!(check.next_at.unwrap() - check.created_at, 1800);

    let clock = root.join("clock");
    let mut at = check.created_at;
    let set_clock = |at: i64| {
        let next = clock.with_extension("next");
        fs::write(&next, at.to_string()).unwrap();
        fs::rename(next, &clock).unwrap();
    };
    set_clock(at);
    struct Keeper(std::process::Child);
    impl Drop for Keeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let keeper_dir = orochi::keeper::dir(&data);
    fs::create_dir_all(&keeper_dir).unwrap();
    let _keeper = Keeper(
        Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--internal-keeper")
            .arg(&path)
            .arg(&data)
            .env("OROCHI_KEEPER_CLOCK", &clock)
            .stderr(fs::File::create(keeper_dir.join("keeper.log")).unwrap())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert_eq!(db.routines(Some(&brain)).unwrap().len(), 1);
    let firings = || db.firings(&check.id, 10).unwrap();
    let wait_for = |description: &str, ready: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "{description}: {:?}\n{}\n{}",
                firings(),
                fs::read_to_string(data.join("keeper/keeper.log")).unwrap_or_default(),
                fs::read_to_string(root.join("agent.jsonl.err")).unwrap_or_default(),
            );
            std::thread::sleep(Duration::from_millis(70));
        }
    };
    let jump = |at: &mut i64, seconds| {
        *at += seconds;
        set_clock(*at);
    };
    jump(&mut at, 1800);
    wait_for("The first quiet tick did not run", &|| {
        firings()
            .first()
            .is_some_and(|f| f.skipped.as_deref() == Some("unchanged"))
    });
    assert!(firings()[0].turn_id.is_none());

    let folder = root.join("recipes");
    fs::create_dir(&folder).unwrap();
    let project = db.project_for(&folder, &store.salt().unwrap()).unwrap();
    let thread = db
        .create_thread(
            &project,
            &folder,
            None,
            &store.repository_id(&folder).unwrap(),
            Origin::Desktop,
            &Default::default(),
            "ask",
        )
        .unwrap();
    let record = |message, at: i64| {
        let turn = db
            .queue_turn(&thread, "Build a recipe organizer", &[], "solo", "desktop")
            .unwrap();
        db.item(
            &thread,
            &turn,
            None,
            ItemKind::AgentMessage,
            None,
            None,
            message,
            None,
        )
        .unwrap();
        db.turn_state(&turn, TurnState::Completed).unwrap();
        db.connection()
            .execute(
                "UPDATE items SET updated_at=?2 WHERE turn_id=?1",
                rusqlite::params![turn, at * 1000],
            )
            .unwrap();
        db.connection()
            .execute(
                "UPDATE turns SET ended_at=?2 WHERE id=?1",
                rusqlite::params![turn, at * 1000],
            )
            .unwrap();
    };
    record("Ready to release", at + 1);
    jump(&mut at, 5400);
    let reports = || db.thread(&brain).unwrap().unwrap().items;
    let settled = |turns| {
        db.connection().query_row(
            "SELECT count(*) FROM firings WHERE routine_id=?1 AND settled=1 AND skipped IS NULL",
            [&check.id], |r| r.get::<_, i64>(0),
        ).unwrap() == turns
    };
    wait_for("The catch-up report was not delivered", &|| settled(1));
    assert_eq!(
        firings().len(),
        2,
        "missed intervals coalesce into one firing"
    );
    let items = reports();
    assert_eq!(items.len(), 1, "internal prompt and reply are hidden");
    assert_eq!(items[0].kind, "brain_check_report");
    assert_eq!(
        items[0].data.as_ref().unwrap()["updates"][0]["thread"],
        thread
    );
    // What the check offers as a next step is kept beside what it reports, three at most.
    let kinds: Vec<_> = items[0].data.as_ref().unwrap()["updates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["kind"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        kinds,
        ["completed", "suggestion", "suggestion", "suggestion"]
    );
    let notices = || {
        db.notices(false, 50)
            .unwrap()
            .into_iter()
            .filter(|n| n.routine_id.as_deref() == Some(check.id.as_str()))
            .count()
    };
    assert_eq!(notices(), 1);

    let work_notices = || {
        db.work_notices()
            .unwrap()
            .into_iter()
            .filter(|n| n.thread == brain)
            .collect::<Vec<_>>()
    };
    let work = work_notices();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].kind, "brain");
    assert_eq!(work[0].target, items[0].turn);
    assert_eq!(db.work_notice(work[0].id).unwrap().unwrap().thread, brain);

    record("Ready to release", at + 1);
    jump(&mut at, 1800);
    wait_for("The repeated milestone was not checked", &|| settled(2));
    assert_eq!(reports().len(), 1);
    assert_eq!(notices(), 1);
    assert_eq!(work_notices().len(), 1);

    record("Ordinary progress", at + 1);
    jump(&mut at, 1800);
    wait_for("Ordinary progress was not checked", &|| settled(3));
    assert_eq!(reports().len(), 1);
    assert_eq!(notices(), 1);

    db.set_routine_paused(&check.id, true).unwrap();
    jump(&mut at, 1800);
    db.control(&brain, "stop", None).unwrap();
}

fn steering_config(dir: &Path, steers: bool) -> std::path::PathBuf {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut agent = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    agent.args = vec![script.display().to_string()];
    agent.env.insert("MOCK_MODELS".into(), "sol-test".into());
    if steers {
        agent.env.insert("MOCK_STEERING".into(), "20".into());
    }
    agent.env.insert(
        "MOCK_LOG".into(),
        dir.join("agent.jsonl").display().to_string(),
    );
    let mut config = Config::default();
    config.discovery.auto_add = false;
    config.discovery.detect = false;
    config.evaluator.auto = false;
    config.classifier.enabled = false;
    config.research.enabled = false;
    config.extensions.machine = false;
    // The mock answers every judging question as work to go on with.
    config.scheduler.unfinished = 0;
    config.decision.backend = Some(orochi::config::DecisionBackend::Off);
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 40;
    config.agents = vec![agent];
    let path = dir.join("steer.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    path
}
fn asked(dir: &Path, method: &str) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("agent.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|request| request["method"] == method)
        .collect()
}

/// ACP has no request for a turn that is already running, so what is typed meanwhile used to
/// wait for its end — hours, on a model that keeps working. An agent that advertises the
/// adapters' `_session/steering` is handed it in the turn it is in; one that does not gets it
/// as the next turn, as before.
#[test]
fn what_is_typed_while_the_agent_works_is_handed_to_the_turn_it_is_in() {
    use std::io::Write;
    for steers in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("repo")).unwrap();
        let config = steering_config(dir.path(), steers);
        let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(&config)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("-C")
            .arg(dir.path().join("repo"))
            .arg("chat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        chat.stdin
            .take()
            .unwrap()
            .write_all(b"Write the greeting\nand keep it to one line\n")
            .unwrap();
        let output = chat.wait_with_output().unwrap();
        let (stdout, stderr) = (
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(output.status.success(), "{stderr}");
        let steered = asked(dir.path(), "_session/steering");
        let prompts = asked(dir.path(), "session/prompt");
        let said = |connection: &rusqlite::Connection| -> Vec<(String, String)> {
            connection
                .prepare("SELECT turn_id, text FROM items WHERE kind='user_message' ORDER BY id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let activity = orochi::activity::Activity::open(&dir.path().join("data"), 30).unwrap();
        let said = said(activity.connection());
        assert_eq!(said.len(), 2, "each message is kept once: {said:?}");
        if steers {
            assert_eq!(prompts.len(), 1, "one turn: {stdout}{stderr}");
            assert_eq!(steered.len(), 1);
            assert_eq!(
                steered[0]["params"]["prompt"][0]["text"],
                "and keep it to one line"
            );
            assert_eq!(
                steered[0]["params"]["_meta"]["steering"]["idleBehavior"], "promptRequired",
                "a turn that ended underneath must not become a turn nobody runs"
            );
            assert!(
                stdout.contains("steered: and keep it to one line"),
                "{stdout}"
            );
            assert_eq!(
                said[0].0, said[1].0,
                "it was said in the turn that was running"
            );
        } else {
            assert!(
                steered.is_empty(),
                "an agent that does not steer is not asked to"
            );
            assert_eq!(prompts.len(), 2, "{stdout}{stderr}");
            assert_ne!(said[0].0, said[1].0);
        }
    }
}

/// An agent reads its mail when it thinks to, and one that works for hours may not: a message
/// for a session whose turn is running is handed to that turn, and is then read.
#[test]
fn mail_for_an_agent_that_is_working_is_handed_to_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = steering_config(dir.path(), true);
    let data = dir.path().join("data");
    let worker = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(&data)
        .arg("-C")
        .arg(dir.path().join("repo"))
        .args(["--peer-name", "worker", "Implement the greeting"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let peer = || -> Option<(String, String, String)> {
        let connection = rusqlite::Connection::open(data.join("activity.sqlite3")).ok()?;
        connection
            .query_row(
                "SELECT project_id, name, id FROM peers WHERE name LIKE 'worker%' AND left_at IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()
    };
    let started = std::time::Instant::now();
    let (channel, name, id) = loop {
        if let Some(found) = peer() {
            break found;
        }
        assert!(started.elapsed().as_secs() < 15, "the worker never joined");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let mailbox = Mailbox::open(&data, &MailboxConfig::default()).unwrap();
    mailbox
        .speak(&channel, Some(&name), "use the simpler shape", None)
        .unwrap();
    let output = worker.wait_with_output().unwrap();
    let (stdout, stderr) = (
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{stderr}");
    let steered = asked(dir.path(), "_session/steering");
    assert_eq!(steered.len(), 1, "{stdout}{stderr}");
    let text = steered[0]["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Task correction from user."), "{text}");
    assert!(text.ends_with("use the simpler shape"), "{text}");
    // Handed over is read: it is not waiting again when the agent next looks.
    let unread: i64 = rusqlite::Connection::open(data.join("activity.sqlite3"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM messages m JOIN peers p ON p.id=?1
             WHERE m.id > p.last_read AND m.recipient=p.id AND m.steering!=2",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread, 0);
}

/// A member's message handed to a turn says how the answer is to begin, which is what puts the
/// answer in that member's thread rather than in front of the person.
#[test]
fn what_a_member_says_to_a_turn_names_how_to_answer_in_its_thread() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = steering_config(dir.path(), true);
    let data = dir.path().join("data");
    let worker = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(&data)
        .arg("-C")
        .arg(dir.path().join("repo"))
        .args(["--peer-name", "worker", "Implement the greeting"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let (channel, name) = loop {
        let found = rusqlite::Connection::open(data.join("activity.sqlite3")).and_then(|c| {
            c.query_row(
                "SELECT project_id, name FROM peers WHERE name LIKE 'worker%' AND left_at IS NULL",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        });
        if let Ok(found) = found {
            break found;
        }
        assert!(started.elapsed().as_secs() < 15, "the worker never joined");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let mailbox = Mailbox::open(&data, &MailboxConfig::default()).unwrap();
    let member = mailbox
        .register(&channel, "check-2", dir.path(), None, me())
        .unwrap();
    mailbox
        .send(&member.id, &name, "an empty list fails")
        .unwrap();
    let output = worker.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let steered = asked(dir.path(), "_session/steering");
    assert_eq!(steered.len(), 1, "{stderr}");
    let text = steered[0]["params"]["prompt"][0]["text"].as_str().unwrap();
    let (message, rule) = text.split_once("(From Orochi:").expect(text);
    assert!(
        message.contains("From check-2:\nan empty list fails"),
        "{text}"
    );
    assert!(
        rule.contains("a paragraph beginning \"@check-2 \""),
        "{text}"
    );
}

/// A window or a phone sends a message by queueing a turn. Sent while a turn runs, it is said
/// into that turn, and the row that queued it goes: the message is in the conversation once.
#[test]
fn a_message_a_client_sends_while_a_turn_runs_is_said_into_that_turn() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = steering_config(dir.path(), true);
    let orochi = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_orochi"));
        command
            .arg("--config")
            .arg(&config)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("-C")
            .arg(&repo)
            .args(args);
        command
    };
    let done = |output: std::process::Output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let new = done(orochi(&["threads", "new", "--json"]).output().unwrap());
    let thread = serde_json::from_slice::<Value>(&new).unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    done(
        orochi(&[
            "threads",
            "send",
            "--no-host",
            &thread,
            "Write the greeting",
        ])
        .output()
        .unwrap(),
    );
    let mut host = orochi(&["host", "--thread", &thread])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let wait = |what: &str, met: &dyn Fn() -> bool| {
        while !met() {
            assert!(std::time::Instant::now() < deadline, "never: {what}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    wait("the agent was prompted", &|| {
        !asked(dir.path(), "session/prompt").is_empty()
    });
    done(
        orochi(&[
            "threads",
            "send",
            "--no-host",
            &thread,
            "and keep it to one line",
        ])
        .output()
        .unwrap(),
    );
    wait("the message was handed over", &|| {
        !asked(dir.path(), "_session/steering").is_empty()
    });
    let activity = orochi::activity::Activity::attach(&dir.path().join("data"), 30).unwrap();
    let rows = || -> Vec<(String, String, String)> {
        activity
            .connection()
            .prepare(
                "SELECT i.text, t.state, t.id FROM items i JOIN turns t ON t.id=i.turn_id
                 WHERE i.kind='user_message' ORDER BY i.id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    wait("the turn ended", &|| {
        let rows = rows();
        rows.len() == 2 && rows.iter().all(|row| row.1 == "completed")
    });
    done(orochi(&["threads", "stop", &thread]).output().unwrap());
    let _ = host.wait();
    let rows = rows();
    assert_eq!(rows[1].0, "and keep it to one line");
    assert_eq!(rows[0].2, rows[1].2, "one turn holds both: {rows:?}");
    assert_eq!(asked(dir.path(), "session/prompt").len(), 1);
    let turns: i64 = activity
        .connection()
        .query_row("SELECT count(*) FROM turns", [], |r| r.get(0))
        .unwrap();
    assert_eq!(turns, 1, "the queued row went with the message it carried");
}

fn breaking_config(dir: &Path, agents: &[(&str, &[(&str, &str)])]) -> std::path::PathBuf {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let listed = agents
        .iter()
        .map(|(id, env)| {
            let mut agent = AgentConfig::preset(id, Provider::OPENAI, "python3", &[]);
            agent.args = vec![script.display().to_string()];
            agent.env.insert("MOCK_MODELS".into(), "sol-test".into());
            agent.env.insert(
                "MOCK_LOG".into(),
                dir.join(format!("{id}.jsonl")).display().to_string(),
            );
            for (key, value) in env.iter() {
                agent.env.insert((*key).into(), (*value).into());
            }
            agent
        })
        .collect();
    let mut config = Config {
        agents: listed,
        ..Config::default()
    };
    config.discovery.auto_add = false;
    config.discovery.detect = false;
    config.evaluator.auto = false;
    config.classifier.enabled = false;
    config.research.enabled = false;
    config.extensions.machine = false;
    // The mock answers every judging question as work to go on with.
    config.scheduler.unfinished = 0;
    config.decision.backend = Some(orochi::config::DecisionBackend::Off);
    config.scheduler.discovery_timeout_secs = 10;
    config.scheduler.prompt_timeout_secs = 40;
    config.scheduler.retry_wait_secs = 0;
    let path = dir.join("breaking.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    path
}
fn requests(dir: &Path, agent: &str, method: &str) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join(format!("{agent}.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|request| request["method"] == method)
        .collect()
}

/// An error that ends a turn is usually the provider's of the moment. The retry used to open a
/// fresh session and be told the whole task again; it carries on in the session that broke off,
/// with what the agent had read and done there.
#[test]
fn a_turn_that_broke_off_is_carried_on_in_the_session_it_broke_off_in() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = breaking_config(
        dir.path(),
        &[(
            "test",
            &[("MOCK_BREAK_ON", "greeting"), ("MOCK_BREAK_TIMES", "1")],
        )],
    );
    let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(dir.path().join("repo"))
        .arg("Implement the greeting")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let prompts = requests(dir.path(), "test", "session/prompt");
    assert_eq!(prompts.len(), 2, "{stderr}");
    let broke_in = prompts[0]["params"]["sessionId"].as_str().unwrap();
    let loaded = requests(dir.path(), "test", "session/load");
    assert!(
        loaded
            .iter()
            .any(|load| load["params"]["sessionId"] == broke_in),
        "the retry loads the session that broke off: {loaded:?}"
    );
    assert_eq!(prompts[1]["params"]["sessionId"], broke_in);
    let again = prompts[1]["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(again.contains("cut off before it finished"), "{again}");
    assert!(again.contains("Implement the greeting"), "{again}");
}

/// The time a turn gets is a limit on silence. An agent cut off while its tools were still
/// running lost the turn to a fresh session that knew none of it (the user's own conversation,
/// 2026-12-18: stopped at thirty minutes, a tool call eleven seconds old).
#[test]
fn an_agent_still_at_work_past_the_time_limit_is_left_to_finish() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = breaking_config(dir.path(), &[("test", &[("MOCK_BUSY", "5")])]);
    let text = std::fs::read_to_string(&config).unwrap();
    let mut parsed: Config = toml::from_str(&text).unwrap();
    parsed.scheduler.prompt_timeout_secs = 2;
    std::fs::write(&config, toml::to_string(&parsed).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(dir.path().join("repo"))
        .arg("Implement the greeting")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        requests(dir.path(), "test", "session/prompt").len(),
        1,
        "{stderr}"
    );
}

/// Work that runs long is looked over while it happens, at any level (the user's direction
/// 2026-12-18): once a request has been at it for `scheduler.check_secs`, another seat is
/// given the request and where the work stands, read-only, while the lead is still in its
/// turn, and Orochi writes where the work stands itself. Work that ends sooner is not.
#[test]
fn a_lead_at_work_for_long_is_looked_over_by_another_seat_while_it_is_still_at_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    // Each turn is busy for six seconds and then says it is done, which ends the request.
    let config = breaking_config(
        dir.path(),
        &[(
            "test",
            &[
                ("MOCK_BUSY", "6"),
                ("MOCK_BUSY_SAYS", "\nCHECK: on course\nSTATUS: done"),
            ],
        )],
    );
    let run = |level: &str, every: u64| {
        let text = std::fs::read_to_string(&config).unwrap();
        let mut parsed: Config = toml::from_str(&text).unwrap();
        parsed.mailbox.enabled = true;
        parsed.scheduler.check_secs = every;
        std::fs::write(&config, toml::to_string(&parsed).unwrap()).unwrap();
        let _ = std::fs::remove_file(dir.path().join("test.jsonl"));
        let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
            .arg("--config")
            .arg(&config)
            .arg("--data-dir")
            .arg(dir.path().join(format!("data-{level}-{every}")))
            .arg("-C")
            .arg(dir.path().join("repo"))
            .args(["--level", level, "chat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The console, as a window's host runs it: the request, then the end of input.
        let mut child = output;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Implement the greeting\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{stderr}");
        let looks: Vec<String> = requests(dir.path(), "test", "session/prompt")
            .into_iter()
            .filter_map(|request| {
                request["params"]["prompt"][0]["text"]
                    .as_str()
                    .filter(|text| text.contains("looking over work that"))
                    .map(str::to_owned)
            })
            .collect();
        (looks, stderr)
    };
    // A turn shorter than the wait is not looked at, and neither is one agent's one pass.
    let (looks, stderr) = run("persistent", 30);
    assert!(looks.is_empty(), "{stderr}");
    let (looks, stderr) = run("light", 2);
    assert!(looks.is_empty(), "{stderr}");
    for level in ["standard", "persistent"] {
        let (looks, stderr) = run(level, 2);
        assert!(!looks.is_empty(), "{level}: {stderr}");
        assert!(
            stderr.contains("look 1 by another agent started")
                // A look begun at two seconds outlasts a lead that is done at six: it ends
                // with the work, and is heard out only where the lead will be woken again.
                && stderr.contains(if level == "standard" {
                    "check · stopped, the work is done"
                } else {
                    "check · on course"
                }),
            "{level}: {stderr}"
        );
        assert!(
            looks[0].contains("Implement the greeting") && looks[0].contains("read-only access"),
            "{}",
            looks[0]
        );
    }
}

/// Silence while a tool call is open is the tool's: a build, or an agent of the agent's own
/// (the user's question 2026-12-18: a subagent may be what is running), says nothing until
/// it ends.
#[test]
fn an_agent_waiting_on_a_tool_it_started_is_not_taken_for_one_gone_quiet() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = breaking_config(dir.path(), &[("test", &[("MOCK_TOOL_OPEN", "5")])]);
    let text = std::fs::read_to_string(&config).unwrap();
    let mut parsed: Config = toml::from_str(&text).unwrap();
    parsed.scheduler.prompt_timeout_secs = 2;
    std::fs::write(&config, toml::to_string(&parsed).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(dir.path().join("repo"))
        .arg("Implement the greeting")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        requests(dir.path(), "test", "session/prompt").len(),
        1,
        "{stderr}"
    );
}

/// A broken stream hands its work to another agent immediately when one is available.
#[test]
fn a_conversation_whose_agent_keeps_breaking_off_goes_on_with_another() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("repo")).unwrap();
    let config = breaking_config(
        dir.path(),
        &[("first", &[("MOCK_BREAK_ON", "louder")]), ("second", &[])],
    );
    let mut chat = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(dir.path().join("data"))
        .arg("-C")
        .arg(dir.path().join("repo"))
        .args(["--agent", "first", "chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin
        .take()
        .unwrap()
        .write_all(b"Write the greeting\nnow make it louder\n")
        .unwrap();
    let output = chat.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("first stopped before finishing · carrying the request on with another"),
        "{stderr}"
    );
    let asked_of = |agent: &str| {
        requests(dir.path(), agent, "session/prompt")
            .iter()
            .filter(|prompt| {
                prompt["params"]["prompt"][0]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("louder"))
            })
            .count()
    };
    assert_eq!(
        asked_of("first"),
        1,
        "no resend while a replacement is available"
    );
    assert_eq!(asked_of("second"), 1, "{stderr}");
}

#[test]
fn batch_rejects_partial_unsafe_or_overlapping_assignments_before_starting_any() {
    let dir = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(dir.path(), &MailboxConfig::default()).unwrap();
    let lead = mailbox
        .register("repo", "lead", dir.path(), None, me())
        .unwrap();
    let assignment = |name: &str, area: &str| json!({"name":name,"title":"part","task":"Implement","paths":[area]});
    let first = assignment("api", "src/api");
    for bad in [
        assignment("api", "src/cli"),
        assignment("worker", "Src/API/server.rs"),
        assignment("other", "src"),
        assignment("b", "../repo"),
        assignment("b", "images/../../repos"),
        assignment("b", "/etc"),
        assignment("b", ".git/HEAD"),
        assignment("b", ".orochi/sessions"),
        assignment("b", "docs/*.md"),
        assignment("b", "."),
        assignment("b", "C:\\root"),
        assignment("b", "src//file"),
        json!({"name":"b","task":"bad","title":"bad","paths":["elsewhere"],"user":true}),
        json!({"name":"b","task":"bad","title":"bad","paths":["elsewhere"],"difficulty":"extreme"}),
    ] {
        let proposal = json!({"assignments":[first,bad]});
        assert!(
            mailbox.request_team(&lead.id, &proposal).is_err(),
            "{proposal}"
        );
        assert!(
            mailbox
                .open_requests(std::slice::from_ref(&lead.id))
                .unwrap()
                .is_empty()
        );
    }
    let valid = json!({"assignments":[first,assignment("cli","src/api-cli"),assignment("docs","docs/仕様.md")]});
    let assigned = mailbox.request_team(&lead.id, &valid).unwrap();
    assert_eq!(assigned.len(), 3);
    let requests = mailbox.open_requests(&[lead.id]).unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| r.write && r.payload["batch"] == requests[0].payload["batch"])
    );
    assert_eq!(requests[2].payload["paths"][0], "docs/仕様.md");
}

#[test]
fn artifact_tools_allow_project_writers_to_publish_and_reviewers_to_read() {
    let team = team();
    let mut writer = Server::start(team._dir.path(), &team.helper);
    let mut reviewer = Server::start(team._dir.path(), &team.reviewer);
    let args = json!({"title":"Queue investigation","format":"markdown","body":"# Finding\nA bounded queue absorbs short bursts."});
    let (failed, saved) = writer.tool("save_artifact", args.clone());
    assert!(!failed, "{saved}");
    assert!(reviewer.tool("save_artifact", args).0);
    let (failed, doc) = reviewer.tool("read_artifact", saved.clone());
    assert!(!failed, "{doc}");
    assert_eq!(
        doc["body"],
        "# Finding\nA bounded queue absorbs short bursts."
    );
    assert_eq!(doc["author"], "implementer");
    assert!(doc.get("targets").is_none());
    let (failed, rows) = reviewer.tool("list_artifacts", json!({}));
    assert!(!failed);
    assert_eq!(rows[0]["title"], "Queue investigation");
    assert!(rows[0]["body"].is_null());

    let report = "## Verification\nThe burst test passed.";
    let addition = json!({"id":saved["id"], "revision":doc["revision"], "body":report});
    assert!(reviewer.tool("append_artifact", addition.clone()).0);
    let (failed, updated) = writer.tool("append_artifact", addition.clone());
    assert!(!failed, "{updated}");
    assert!(writer.tool("append_artifact", addition).0);
    let (failed, doc) = reviewer.tool("read_artifact", saved);
    assert!(!failed, "{doc}");
    assert_eq!(
        doc["body"],
        format!("# Finding\nA bounded queue absorbs short bursts.\n\n{report}")
    );
}

#[test]
fn lead_followups_and_shared_user_replies_stay_in_the_assigned_thread() {
    let t = team();
    let m = &t.mailbox;
    let reply = m
        .post(&t.lead, "@implementer check unicode", None, false)
        .unwrap();
    assert_eq!(reply.thread.as_deref(), Some("implementer"));
    assert!(m.read_channel(&t.reviewer, None, 20).unwrap().is_empty());
    let explicit = m
        .post(
            &t.lead,
            "@implementer shared deadline",
            Some("channel"),
            false,
        )
        .unwrap();
    assert!(explicit.thread.is_none());
    let group = m
        .post(
            &t.lead,
            "@reviewer @implementer agree on the interface",
            None,
            false,
        )
        .unwrap();
    assert!(group.thread.is_none());
    let shared = m
        .speak_with_visibility(
            "room",
            None,
            "test it",
            Some(&t.thread),
            Some("implementer"),
            true,
        )
        .unwrap();
    assert!(shared.broadcast);
    let replies = m.read_thread(&t.helper, "implementer", 20).unwrap();
    assert_eq!(replies.iter().filter(|p| p.body == "test it").count(), 1);
    let posts = m.read_channel(&t.reviewer, None, 20).unwrap();
    assert_eq!(posts.iter().filter(|p| p.body == "test it").count(), 1);
    assert_eq!(
        m.read(&t.helper, 20)
            .unwrap()
            .iter()
            .filter(|p| p.body == "test it")
            .count(),
        1
    );
}

#[test]
fn another_conversations_assignment_does_not_capture_a_followup() {
    let t = team();
    let other = t
        .activity
        .create_thread(
            "room",
            t._dir.path(),
            None,
            "repo",
            orochi::activity::Origin::Console,
            &orochi::types::Overrides::default(),
            "ask",
        )
        .unwrap();
    let m = &t.mailbox;
    let assign = |thread: &str| {
        m.assign(
            "room",
            Some(thread),
            (&t.lead, "lead"),
            "implementer",
            "check",
        )
        .unwrap()
    };
    let here = assign(&t.thread);
    let elsewhere = assign(&other);
    let reply = m
        .post(&t.lead, "@implementer follow up", None, false)
        .unwrap();
    let parent: i64 = t
        .activity
        .connection()
        .query_row("SELECT parent FROM messages WHERE id=?1", [reply.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(parent, here.id);
    for messages in [
        m.read_thread(&t.helper, "implementer", 20).unwrap(),
        m.read_channel(&t.reviewer, None, 20).unwrap(),
        m.read(&t.helper, 20).unwrap(),
    ] {
        assert!(messages.iter().any(|p| p.id == here.id));
        assert!(!messages.iter().any(|p| p.id == elsewhere.id));
    }
}

#[test]
fn a_message_reply_uses_the_sender_not_the_thread_owner_or_mentions() {
    let t = team();
    let m = &t.mailbox;
    let parent = m
        .post(
            &t.reviewer,
            "@implementer review the output",
            Some("implementer"),
            true,
        )
        .unwrap();
    let root = format!("m:{}", parent.id);
    t.activity
        .reply_to_message(&t.thread, &root, "@implementer is this right?")
        .unwrap();
    let notes = t.activity.unheard_notes(&t.thread).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].1, "reviewer");
    assert!(!notes[0].3);
    assert_eq!(
        t.activity.note_root(notes[0].0).unwrap().as_deref(),
        Some(root.as_str())
    );
    assert!(
        t.activity
            .reply_to_message(&t.thread, &format!("m:{}", notes[0].0), "nested")
            .is_err()
    );
    assert!(t.activity.reply_to_message(&t.thread, &root, " ").is_err());
    // A reply may be only a picture: the member is told where it is, as a post names its files.
    let picture = t._dir.path().join("shot.png");
    std::fs::write(&picture, b"\x89PNG\r\n\x1a\n").unwrap();
    let sent = orochi::chat::file_attachment(&picture).unwrap();
    t.activity
        .reply_with(&t.thread, &root, "", std::slice::from_ref(&sent))
        .unwrap();
    let notes = t.activity.unheard_notes(&t.thread).unwrap();
    assert!(
        notes
            .iter()
            .any(|note| note.2 == format!("\n[image: {}]", picture.display())),
        "{notes:?}"
    );
    let other = t
        .activity
        .create_thread(
            "room",
            t._dir.path(),
            None,
            "repo",
            orochi::activity::Origin::Console,
            &orochi::types::Overrides::default(),
            "ask",
        )
        .unwrap();
    assert!(
        t.activity
            .reply_to_message(&other, &root, "wrong conversation")
            .is_err()
    );
}
