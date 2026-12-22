//! Per-project sandboxes, driven through the real binary against `fixtures/fake_incus.py`,
//! which runs what Orochi `exec`s "inside" as a process on this machine.
use orochi::{
    config::{AgentConfig, CheckCommand, Config, McpServerConfig, SandboxClient},
    sandbox::{Mode, Project, State, Subnet, label, ops::parse_listening, shadow_ok},
    storage::Store,
    types::{Outcome, Provider},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn fixture(log: &Path) -> AgentConfig {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_acp.py");
    let mut config = AgentConfig::preset("test", Provider::OPENAI, "python3", &[]);
    config.args = vec![script.to_string_lossy().into_owned()];
    config.env.insert("MOCK_BEHAVIOR".into(), "success".into());
    config.env.insert("MOCK_MODELS".into(), "sol-test".into());
    config
        .env
        .insert("MOCK_LOG".into(), log.to_string_lossy().into_owned());
    config
}

struct Workspace {
    dir: tempfile::TempDir,
    config: Config,
}

#[test]
fn linux_group_access_preserves_arguments_without_interpreting_them() {
    let status = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/test_linux_setup.py"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn directory_storage_supports_sandboxes_without_unsupported_root_quotas() {
    let w = Workspace::new();
    success(
        &w.command()
            .env("FAKE_INCUS_DRIVER", "dir")
            .args(["sandbox", "create"])
            .output()
            .unwrap(),
    );
    assert!(!w.calls().iter().any(|args| args.starts_with(&[
        "config".into(),
        "device".into(),
        "override".into()
    ])));
    assert!(State::load(&w.data()).unwrap().exact(&w.repo()).is_some());
}

#[test]
fn initialization_reuses_a_prepared_incus_host_and_existing_image() {
    let w = Workspace::new();
    for _ in 0..2 {
        let output = w.run(&["init"]);
        success(&output);
        assert!(String::from_utf8_lossy(&output.stdout).contains("image already exists"));
    }
    assert!(
        w.calls()
            .iter()
            .all(|args| args[0] == "project" || args[0] == "image")
    );
    success(&w.run(&["init", "--host-only"]));
    assert_eq!(w.calls().last().unwrap()[0], "project");
}

#[test]
fn initialization_does_not_build_after_a_host_connection_failure() {
    let w = Workspace::new();
    let output = w
        .command()
        .env("FAKE_INCUS_FAIL", "project")
        .arg("init")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not reachable"));
    assert_eq!(w.calls().len(), 1);
}
impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_incus.py");
        let incus = dir.path().join("incus");
        std::fs::write(
            &incus,
            format!(
                "#!/bin/sh\nFAKE_INCUS_STATE='{}' FAKE_INCUS_LOG='{}' FAKE_INCUS_HOME='{}' FAKE_INCUS_SHM='{}' exec python3 '{}' \"$@\"\n",
                dir.path().join("incus.json").display(),
                dir.path().join("incus.jsonl").display(),
                dir.path().join("sandbox-home").display(),
                dir.path().join("sandbox-shm").display(),
                fake.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&incus, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut config = Config::default();
        config.discovery.auto_add = false;
        config.evaluator.auto = false;
        config.classifier.enabled = false;
        config.mcp.keychain = false;
        config.mcp.sign_in = false;
        config.scheduler.discovery_timeout_secs = 5;
        // The skills and plugins this machine's CLIs have would otherwise reach every test's
        // agent; the tests of them are `tests/extensions.rs`.
        config.extensions.machine = false;
        config.scheduler.prompt_timeout_secs = 5;
        config.sandbox.client = SandboxClient::Incus;
        config.sandbox.incus = incus.to_string_lossy().into_owned();
        config.sandbox.shadow = vec!["node_modules".into()];
        config.agents = vec![fixture(&dir.path().join("agent.jsonl"))];
        Self { dir, config }
    }
    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo").canonicalize().unwrap()
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn command(&self) -> Command {
        let config = self.dir.path().join("config.toml");
        std::fs::write(&config, toml::to_string(&self.config).unwrap()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_orochi"));
        cmd.args([
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            self.data().to_str().unwrap(),
            "--cwd",
            self.repo().to_str().unwrap(),
        ]);
        cmd
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
    /// Every call Orochi made to Incus, as argument lists without `--project sbx`.
    fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.path().join("incus.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let mut argv: Vec<String> = serde_json::from_str(l).unwrap();
                if argv.first().map(String::as_str) == Some("--project") {
                    argv.drain(..2);
                }
                argv
            })
            .collect()
    }
    fn execs(&self) -> Vec<Vec<String>> {
        self.calls()
            .into_iter()
            .filter(|c| c.first().map(String::as_str) == Some("exec"))
            .collect()
    }
    fn incus(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.dir.path().join("incus.json")).unwrap()).unwrap()
    }
    fn agent_log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("agent.jsonl")).unwrap_or_default()
    }
}
fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
fn create(w: &Workspace) {
    let output = w.run(&["sandbox", "create", "--ports", "3000"]);
    success(&output);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("http://<port>-repo.localhost:1355"),
        "creating says where its services open, with nothing to set up here"
    );
}

#[test]
fn a_project_sandbox_mounts_the_tree_at_its_own_path_with_docker_a_bounded_disk_and_the_users_ids()
{
    let w = Workspace::new();
    create(&w);
    let repo = w.repo();
    let state = State::load(&w.data()).unwrap();
    let project = state.exact(&repo).unwrap();
    assert_eq!(project.name, "repo");
    assert_eq!(
        (project.mode, project.tier),
        (Mode::Container, Mode::Container)
    );
    assert_eq!(project.ports, vec![3000]);
    let incus = w.incus();
    let instance = &incus["instances"]["repo"];
    assert_eq!(instance["status"], "Running");
    assert_eq!(
        instance["profiles"],
        serde_json::json!(["sbx-base", "sbx-docker"])
    );
    let (uid, gid) = orochi::sandbox::ids();
    assert_eq!(
        instance["config"]["raw.idmap"],
        format!("uid {uid} {uid}\ngid {gid} {gid}")
    );
    let devices = &instance["devices"];
    assert_eq!(devices["work"]["source"], repo.to_str().unwrap());
    assert_eq!(devices["work"]["path"], repo.to_str().unwrap());
    assert_eq!(
        devices["shadow-0"]["path"],
        repo.join("node_modules").to_str().unwrap()
    );
    assert_eq!(devices["claude"]["path"], "/home/dev/.claude");
    // Docker's data stays on the root disk (a clone of the golden image), which is bounded.
    assert_eq!(devices["root"]["size"], "30GiB");
    assert!(devices.get("docker").is_none());
}

#[test]
fn a_sandboxed_run_starts_its_agent_inside_in_the_same_directory_and_without_this_machines_servers()
{
    let mut w = Workspace::new();
    w.config.mcp.servers = vec![McpServerConfig {
        name: "local-tool".into(),
        command: "/bin/echo".into(),
        ..Default::default()
    }];
    create(&w);
    let output = w.run(&["Implement a small endpoint"]);
    success(&output);
    let repo = w.repo();
    let agent = w
        .execs()
        .into_iter()
        .find(|c| c.contains(&"sbx-run".to_owned()))
        .expect("the agent was started inside");
    let at = |flag: &str| agent[agent.iter().position(|a| a == flag).unwrap() + 1].clone();
    assert_eq!(at("--cwd"), repo.to_str().unwrap());
    assert_eq!(at("--user"), orochi::sandbox::ids().0.to_string());
    let run = agent.iter().position(|a| a == "sbx-run").unwrap();
    assert_eq!(agent[run + 1..run + 3], ["sh", "-c"]);
    assert_eq!(agent[run + 4], "/dev/shm/orochi-env-test");
    assert_eq!(agent[run + 5], "python3");
    assert!(agent.contains(&"HOME=/home/dev".to_owned()));
    // What the agent is configured with may be a key: it reaches the agent through a file only
    // it can read, in the sandbox's memory, never on a command line.
    assert!(
        !agent.iter().any(|a| a.contains("MOCK_BEHAVIOR")),
        "{agent:?}"
    );
    let env_file = w.dir.path().join("sandbox-shm/orochi-env-test");
    let env = std::fs::read_to_string(&env_file).unwrap();
    assert!(env.contains("export MOCK_BEHAVIOR='success'"), "{env}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&env_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(!agent.iter().any(|a| a.starts_with("PATH=")));
    // The session's cwd is the path the tree has on this machine, unchanged.
    let log = w.agent_log();
    assert!(
        log.contains(&format!("\"cwd\": \"{}\"", repo.display()))
            || log.contains(&format!("\"cwd\":\"{}\"", repo.display())),
        "{log}"
    );
    // The portable mailbox relay goes inside; host executables from other stdio servers do not.
    assert!(log.contains("orochi-mailbox"), "{log}");
    assert!(log.contains("relay-"), "{log}");
    assert!(!log.contains("local-tool"), "{log}");
    let records = Store::open(&w.data()).unwrap().recent_runs(10).unwrap();
    assert_eq!(records.len(), 1);
}

#[test]
fn checks_of_a_sandboxed_run_execute_inside_the_sandbox() {
    let mut w = Workspace::new();
    w.config.evaluator.checks = vec![CheckCommand {
        name: "tests".into(),
        command: "python3".into(),
        args: vec![
            "-c".into(),
            "import os; assert os.environ['CI'] == 'true' and os.environ['OROCHI_SANDBOX'] == 'repo'".into(),
        ],
    }];
    create(&w);
    success(&w.run(&["Implement a small endpoint"]));
    let check = w
        .execs()
        .into_iter()
        .find(|c| c.iter().any(|a| a.contains("OROCHI_SANDBOX'] == 'repo'")))
        .expect("the check ran through incus exec");
    assert!(check.contains(&"CI=true".to_owned()));
    let records = Store::open(&w.data()).unwrap().recent_runs(10).unwrap();
    assert_eq!(records[0].outcome, Outcome::Success);
}

#[test]
fn switching_a_project_to_host_runs_it_here_again_and_keeps_the_instance() {
    let w = Workspace::new();
    create(&w);
    success(&w.run(&["sandbox", "mode", "host"]));
    assert_eq!(w.incus()["instances"]["repo"]["status"], "Stopped");
    let before = w.execs().len();
    success(&w.run(&["Implement a small endpoint"]));
    assert_eq!(w.execs().len(), before, "nothing ran inside");
    assert!(w.agent_log().contains("session/prompt"));
    // And back, without recreating anything.
    success(&w.run(&["sandbox", "mode", "container"]));
    assert!(!w.calls().iter().any(|c| c[0] == "delete"));
    success(&w.run(&["Implement a small endpoint"]));
    assert!(w.execs().len() > before);
}

#[test]
fn the_sandbox_flag_runs_one_run_here_without_changing_the_project() {
    let w = Workspace::new();
    create(&w);
    let before = w.execs().len();
    success(&w.run(&["--sandbox=host", "Implement a small endpoint"]));
    assert_eq!(w.execs().len(), before);
    assert_eq!(
        State::load(&w.data())
            .unwrap()
            .exact(&w.repo())
            .unwrap()
            .mode,
        Mode::Container
    );
}

#[test]
fn naming_a_sandbox_for_a_directory_without_one_is_refused_rather_than_run_here() {
    let w = Workspace::new();
    let output = w.run(&["--sandbox=container", "Implement a small endpoint"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("orochi sandbox create"));
    assert!(!w.agent_log().contains("session/prompt"));
}

#[test]
fn a_subdirectory_runs_in_its_projects_sandbox() {
    let w = Workspace::new();
    create(&w);
    std::fs::create_dir(w.repo().join("web")).unwrap();
    let config = w.dir.path().join("config.toml");
    std::fs::write(&config, toml::to_string(&w.config).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .args([
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            w.data().to_str().unwrap(),
        ])
        .args([
            "--cwd",
            w.repo().join("web").to_str().unwrap(),
            "Implement a small endpoint",
        ])
        .output()
        .unwrap();
    success(&output);
    assert!(w.execs().iter().any(|c| c.contains(&"sbx-run".to_owned())));
}

#[test]
fn creating_without_an_image_says_how_to_build_one_and_records_nothing() {
    let w = Workspace::new();
    std::fs::write(
        w.dir.path().join("incus.json"),
        r#"{"images": [], "instances": {}, "volumes": {}}"#,
    )
    .unwrap();
    let output = w.run(&["sandbox", "create"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("orochi init"));
    assert!(State::load(&w.data()).unwrap().projects.is_empty());
}

#[test]
fn a_failed_create_leaves_no_instance_behind() {
    let w = Workspace::new();
    // Creating a volume fails half way through, after the instance exists.
    let output = w
        .command()
        .args(["sandbox", "create"])
        .env("FAKE_INCUS_FAIL", "storage")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(w.incus()["instances"], serde_json::json!({}));
    assert!(State::load(&w.data()).unwrap().projects.is_empty());
}

#[test]
fn removing_a_sandbox_drops_its_volumes_and_keeps_the_projects_files() {
    let w = Workspace::new();
    std::fs::write(w.repo().join("keep.txt"), "mine").unwrap();
    create(&w);
    success(&w.run(&["sandbox", "rm", "--yes"]));
    let incus = w.incus();
    assert_eq!(incus["instances"], serde_json::json!({}));
    assert!(incus["volumes"].get("sbx-pool/shadow-repo-0").is_none());
    assert_eq!(
        std::fs::read_to_string(w.repo().join("keep.txt")).unwrap(),
        "mine"
    );
    assert!(State::load(&w.data()).unwrap().projects.is_empty());
}

#[test]
fn removing_without_a_terminal_needs_yes() {
    let w = Workspace::new();
    create(&w);
    let output = w.run(&["sandbox", "rm"]);
    assert!(!output.status.success());
    assert!(w.incus()["instances"].get("repo").is_some());
}

#[test]
fn focus_puts_listening_ports_at_loopback_for_one_project_and_unfocus_takes_them_away() {
    let w = Workspace::new();
    create(&w);
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().port();
    let output = w
        .command()
        .args(["sandbox", "focus"])
        .env("FAKE_SS", format!("{port},{busy},22"))
        .output()
        .unwrap();
    success(&output);
    let devices = &w.incus()["instances"]["repo"]["devices"];
    let device = &devices[format!("sbx-port-{port}")];
    assert_eq!(device["type"], "proxy");
    assert_eq!(device["listen"], format!("tcp:127.0.0.1:{port}"));
    assert_eq!(device["connect"], format!("tcp:127.0.0.1:{port}"));
    // The configured port is offered too; a port held here is left alone, a system one ignored.
    assert!(
        devices.get("sbx-port-3000").is_some()
            || String::from_utf8_lossy(&output.stderr).contains(":3000")
    );
    assert!(devices.get(format!("sbx-port-{busy}")).is_none());
    assert!(devices.get("sbx-port-22").is_none());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("127.0.0.1:{busy}")));
    success(&w.run(&["sandbox", "unfocus"]));
    let devices = &w.incus()["instances"]["repo"]["devices"];
    assert!(
        !devices
            .as_object()
            .unwrap()
            .keys()
            .any(|k| k.starts_with("sbx-port-"))
    );
    assert!(State::load(&w.data()).unwrap().focus.is_none());
    drop(taken);
}

#[test]
fn snapshots_cover_the_instance_which_holds_its_docker_data() {
    let w = Workspace::new();
    create(&w);
    success(&w.run(&["sandbox", "snapshot", "--name", "before"]));
    success(&w.run(&["sandbox", "restore", "before"]));
    let calls = w.calls();
    assert!(
        calls
            .iter()
            .any(|c| c[..2] == ["snapshot", "create"] && c.contains(&"before".to_owned()))
    );
    assert!(calls.iter().any(|c| c[..2] == ["snapshot", "restore"]));
    assert_eq!(w.incus()["instances"]["repo"]["status"], "Running");
}

#[test]
fn a_sandbox_without_docker_gets_no_nesting_and_its_daemon_is_masked() {
    let w = Workspace::new();
    success(&w.run(&["sandbox", "create", "--no-docker"]));
    let incus = w.incus();
    assert_eq!(
        incus["instances"]["repo"]["profiles"],
        serde_json::json!(["sbx-base"])
    );
    assert!(
        w.execs()
            .iter()
            .any(|c| c.contains(&"mask".to_owned()) && c.contains(&"docker.socket".to_owned()))
    );
}

#[test]
fn a_second_project_with_the_same_directory_name_gets_its_own_name() {
    let w = Workspace::new();
    create(&w);
    let other = w.dir.path().join("elsewhere/repo");
    std::fs::create_dir_all(&other).unwrap();
    success(&w.run(&["sandbox", "create", other.to_str().unwrap()]));
    let state = State::load(&w.data()).unwrap();
    assert_eq!(
        state.exact(&other.canonicalize().unwrap()).unwrap().name,
        "repo-2"
    );
}

#[test]
fn names_labels_subnets_and_shadows_are_what_incus_and_dns_accept() {
    assert_eq!(label("My App_v2").as_deref(), Some("my-app-v2"));
    assert_eq!(label("2048").as_deref(), Some("p-2048"));
    assert_eq!(label("---"), None);
    assert_eq!(label(&"a".repeat(80)).unwrap().len(), 63);
    let subnet = Subnet::parse("10.203.0.1/24").unwrap();
    assert_eq!(subnet.cidr(), "10.203.0.0/24");
    assert!(Subnet::parse("10.203.0.0/24").is_none());
    assert!(Subnet::parse("10.203.0.1").is_none());
    assert!(shadow_ok("node_modules") && shadow_ok("apps/web/.next"));
    assert!(!shadow_ok("../x") && !shadow_ok("/abs") && !shadow_ok(""));
    assert_eq!(
        parse_listening(
            "LISTEN 0 4096 0.0.0.0:54321 0.0.0.0:*\nLISTEN 0 4096 [::]:54321 [::]:*\nLISTEN 0 128 127.0.0.1:22 0.0.0.0:*\n"
        ),
        vec![54321]
    );
}

#[test]
fn a_directory_belongs_to_the_nearest_registered_project() {
    let mut state = State::default();
    for (name, root) in [("outer", "/w/app"), ("inner", "/w/app/packages/api")] {
        state.projects.push(Project {
            name: name.into(),
            root: root.into(),
            ..Project::default()
        });
    }
    assert_eq!(
        state
            .project_for(Path::new("/w/app/packages/api/src"))
            .unwrap()
            .name,
        "inner"
    );
    assert_eq!(
        state.project_for(Path::new("/w/app/web")).unwrap().name,
        "outer"
    );
    assert!(state.project_for(Path::new("/w/application")).is_none());
}

#[test]
fn an_invalid_sandbox_configuration_is_refused() {
    let mut config = Config::default();
    config.sandbox.subnet = "10.0.0.0/24".into();
    assert!(config.validate().is_err());
    let mut config = Config::default();
    config.sandbox.shadow = vec!["../escape".into()];
    assert!(config.validate().is_err());
    let mut config = Config::default();
    config.sandbox.project = "Not A Label".into();
    assert!(config.validate().is_err());
    assert!(Config::default().validate().is_ok());
}

#[test]
fn an_operation_started_without_a_terminal_runs_the_same_command_and_keeps_its_output() {
    use orochi::sandbox::jobs::{Request, list, start};
    let w = Workspace::new();
    create(&w);
    let config = w.dir.path().join("config.toml");
    let binary = Path::new(env!("CARGO_BIN_EXE_orochi"));
    let id = start(
        binary,
        &config,
        &w.data(),
        Request::Snapshot { root: w.repo() },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let job = loop {
        let job = list(&w.data(), 8)
            .unwrap()
            .into_iter()
            .find(|j| j.id == id)
            .unwrap();
        if job.exit.is_some() || std::time::Instant::now() > deadline {
            break job;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert_eq!(job.exit, Some(0), "{}", job.tail);
    assert!(
        job.tail.starts_with('s'),
        "the snapshot's name is what it printed: {}",
        job.tail
    );
    assert!(w.calls().iter().any(|c| c[..2] == ["snapshot", "create"]));

    // A failure is kept with what it said.
    let other = tempfile::tempdir().unwrap();
    let id = start(
        binary,
        &config,
        &w.data(),
        Request::Remove {
            root: other.path().canonicalize().unwrap(),
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let job = loop {
        let job = list(&w.data(), 8)
            .unwrap()
            .into_iter()
            .find(|j| j.id == id)
            .unwrap();
        if job.exit.is_some() || std::time::Instant::now() > deadline {
            break job;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert_ne!(job.exit, Some(0));
    assert!(job.tail.contains("no sandbox for"), "{}", job.tail);
}

#[test]
fn what_a_window_may_ask_for_becomes_fixed_arguments_and_nothing_else() {
    use orochi::sandbox::jobs::Request;
    let root = PathBuf::from("/work/web; rm -rf /");
    assert_eq!(
        Request::Create {
            root: root.clone(),
            mode: Mode::Container,
            docker: false
        }
        .args(),
        [
            "sandbox",
            "create",
            "/work/web; rm -rf /",
            "--mode",
            "container",
            "--no-docker"
        ]
    );
    assert_eq!(
        Request::Mode {
            root: root.clone(),
            mode: Mode::Host
        }
        .args(),
        ["sandbox", "mode", "host", "/work/web; rm -rf /", "--yes"]
    );
    assert_eq!(
        Request::Image { vm: true }.args(),
        ["sandbox", "image", "--vm"]
    );
    assert_eq!(Request::Setup.args(), ["init"]);
    // Nothing a window can ask for needs an administrator: there is no network setup to run.
    assert!(serde_json::from_str::<Request>(r#"{"op":"network"}"#).is_err());
    let parsed: Request = serde_json::from_str(r#"{"op":"remove","root":"/work/web"}"#).unwrap();
    assert_eq!(parsed.args(), ["sandbox", "rm", "/work/web", "--yes"]);
    assert!(serde_json::from_str::<Request>(r#"{"op":"exec","root":"/"}"#).is_err());
    let relative = orochi::sandbox::jobs::start(
        Path::new("/bin/true"),
        Path::new("/c"),
        tempfile::tempdir().unwrap().path(),
        Request::Focus {
            root: "relative".into(),
        },
    );
    assert!(relative.is_err());
}

#[test]
fn the_gateway_routes_by_host_and_passes_upgraded_connections_through() {
    let status = Command::new("python3")
        .args([
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            "test_sandbox_gateway.py",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn the_vm_powers_itself_off_only_when_nothing_inside_or_from_here_uses_it() {
    let status = Command::new("python3")
        .args([
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            "test_sandbox_idle.py",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn ports_lists_what_listens_inside_with_the_address_each_opens_at_here() {
    let w = Workspace::new();
    create(&w);
    let output = w
        .command()
        .args(["sandbox", "ports"])
        .env("FAKE_SS", "54323,5173")
        .output()
        .unwrap();
    success(&output);
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("http://54323-repo.localhost:1355"), "{said}");
    assert!(said.contains("http://5173-repo.localhost:1355"), "{said}");
    assert!(
        !w.run(&["sandbox", "network"]).status.success(),
        "the root-only setup is gone"
    );
}

impl Workspace {
    /// Reaches Incus through a fake `limactl` whose one VM starts stopped, as the real VM is
    /// after it powered itself off while unused.
    fn behind_a_vm(mut self, running: bool) -> Self {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_limactl.py");
        let limactl = self.dir.path().join("limactl");
        std::fs::write(
            &limactl,
            format!(
                "#!/bin/sh\nFAKE_LIMA_STATE='{}' FAKE_LIMA_LOG='{}' FAKE_INCUS='{}' exec python3 '{}' \"$@\"\n",
                self.dir.path().join("vm.state").display(),
                self.dir.path().join("limactl.jsonl").display(),
                self.dir.path().join("incus").display(),
                fake.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&limactl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            self.dir.path().join("vm.state"),
            if running { "Running" } else { "Stopped" },
        )
        .unwrap();
        self.config.sandbox.client = SandboxClient::Lima;
        self.config.sandbox.limactl = limactl.to_string_lossy().into_owned();
        self.config.sandbox.mounts = vec![self.dir.path().canonicalize().unwrap()];
        self.config.sandbox.min_free_gib = 0;
        self
    }
    fn vm(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("vm.state")).unwrap()
    }
    fn set_vm(&self, state: &str) {
        std::fs::write(self.dir.path().join("vm.state"), state).unwrap();
    }
    fn starts(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("limactl.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("[\"start\""))
            .count()
    }
}

#[test]
fn a_run_in_a_sandboxed_project_starts_the_vm_that_stopped_itself_and_then_works() {
    let w = Workspace::new().behind_a_vm(true);
    create(&w);
    // The VM powered itself off while nothing used it.
    w.set_vm("Stopped");
    success(&w.run(&["Implement a small endpoint"]));
    assert_eq!(w.vm(), "Running");
    assert_eq!(w.starts(), 1, "started once, for the run that needed it");
    assert!(w.execs().iter().any(|c| c.contains(&"sbx-run".to_owned())));
    assert!(w.agent_log().contains("session/prompt"));
}

/// Lima lists a VM as Running as soon as its host agent is up, well before the guest answers;
/// a run arriving while another process starts it (the console's warm-up, measured 2026-12-11)
/// waits for that start instead of meeting "Connection refused".
#[test]
fn a_run_arriving_while_another_process_starts_the_vm_waits_for_it() {
    let w = Workspace::new().behind_a_vm(true);
    create(&w);
    let tmp = w.dir.path().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    w.set_vm("Booting");
    let state = w.dir.path().join("vm.state");
    let mut starter = Command::new("python3")
        .args([
            "-c",
            "import fcntl, sys, time\n\
             lock = open(sys.argv[1], 'w')\n\
             fcntl.flock(lock, fcntl.LOCK_EX)\n\
             print('held', flush=True)\n\
             time.sleep(2)\n\
             open(sys.argv[2], 'w').write('Running')\n",
            tmp.join("orochi-sandbox-sbx-host.lock").to_str().unwrap(),
            state.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(starter.stdout.as_mut().unwrap()),
        &mut line,
    )
    .unwrap();
    assert_eq!(line.trim(), "held");
    let output = w
        .command()
        .env("TMPDIR", &tmp)
        .args(["Implement a small endpoint"])
        .output()
        .unwrap();
    starter.wait().unwrap();
    success(&output);
    assert_eq!(w.starts(), 0, "the start under way is the one waited for");
    assert!(w.agent_log().contains("session/prompt"));
}

#[test]
fn looking_at_sandboxes_never_starts_the_vm() {
    let w = Workspace::new().behind_a_vm(true);
    create(&w);
    w.set_vm("Stopped");
    let output = w.run(&["sandbox", "status"]);
    success(&output);
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("stopped (starts when needed)"), "{said}");
    assert!(said.contains("repo") && said.contains("stopped"), "{said}");
    success(&w.run(&["sandbox", "gc"]));
    assert_eq!(w.vm(), "Stopped");
    assert_eq!(w.starts(), 0);
}

#[test]
fn an_operation_that_needs_the_vm_starts_it_and_says_so() {
    let w = Workspace::new().behind_a_vm(false);
    let output = w.run(&["sandbox", "create"]);
    success(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Starting the sandbox VM"));
    assert_eq!(w.vm(), "Running");
    assert_eq!(w.starts(), 1);
}

#[test]
fn a_vm_that_was_never_created_is_named_rather_than_started() {
    let w = Workspace::new().behind_a_vm(false);
    std::fs::write(w.dir.path().join("vm.state"), "").unwrap();
    // The fake lists no VM when its state is empty: mimic `limactl list` knowing none.
    let fake = w.dir.path().join("limactl");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    let output = w.run(&["sandbox", "create"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("orochi sandbox up"));
}

#[test]
fn status_says_what_keeps_the_vm_up_or_how_long_it_has_been_unused() {
    use orochi::sandbox::ops::describe_idle;
    let working = serde_json::json!({"idle_minutes": 30, "idle_for": 0, "verdict": "active",
        "why": [{"agents": {"demo": ["claude-agent-a", "node"]}, "processes": 3}, {"connected": true}]});
    assert_eq!(
        describe_idle(&working),
        "in use: agent work in demo (claude-agent-a, node); a connection from this machine"
    );
    let unsure =
        serde_json::json!({"idle_minutes": 30, "why": [{"unknown": "incus query failed"}]});
    assert!(describe_idle(&unsure).contains("so kept running"));
    let idle =
        serde_json::json!({"idle_minutes": 30, "idle_for": 725, "verdict": "wait", "why": []});
    assert_eq!(
        describe_idle(&idle),
        "unused for 12 min; stops itself at 30 min"
    );
}

#[test]
fn in_runner_mode_the_agent_runs_here_with_the_sandbox_tools_and_its_checks_run_inside() {
    let mut w = Workspace::new();
    w.config.evaluator.checks = vec![CheckCommand {
        name: "tests".into(),
        command: "python3".into(),
        args: vec![
            "-c".into(),
            "import os; assert os.environ['OROCHI_SANDBOX'] == 'repo'".into(),
        ],
    }];
    success(&w.run(&["sandbox", "create", "--mode", "runner"]));
    let state = State::load(&w.data()).unwrap();
    let project = state.exact(&w.repo()).unwrap();
    assert_eq!(
        (project.mode, project.tier),
        (Mode::Runner, Mode::Container)
    );
    success(&w.run(&["Implement a small endpoint"]));
    // The agent itself was not started through incus exec…
    assert!(
        !w.execs()
            .iter()
            .any(|c| c.iter().any(|a| a.ends_with("mock_acp.py"))),
        "{:?}",
        w.execs()
    );
    // …it was given the sandbox's tools and told to use them…
    let log = w.agent_log();
    assert!(log.contains("orochi-sandbox"), "{log}");
    assert!(log.contains("--internal-sandbox-runner"), "{log}");
    assert!(
        log.contains("this project's runtime is a Linux sandbox"),
        "{log}"
    );
    // …and Orochi's check ran in the sandbox.
    assert!(w.execs().iter().any(|c| c.contains(&"CI=true".to_owned())));
    let records = Store::open(&w.data()).unwrap().recent_runs(10).unwrap();
    assert_eq!(records[0].outcome, Outcome::Success);
}

#[test]
fn the_sandbox_tools_run_commands_inside_and_keep_them_inside_the_project() {
    use std::io::{BufRead, BufReader, Write};
    let w = Workspace::new();
    success(&w.run(&["sandbox", "create", "--mode", "runner"]));
    std::fs::create_dir(w.repo().join("web")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .args([
            "--internal-sandbox-runner",
            w.data().to_str().unwrap(),
            w.repo().to_str().unwrap(),
            &serde_json::to_string(&w.config.sandbox).unwrap(),
        ])
        .env("FAKE_SS", "54323")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, method: &str, params: serde_json::Value| -> serde_json::Value {
        let request =
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(stdin, "{request}").unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let call = |reply: serde_json::Value| -> (serde_json::Value, bool) {
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (
            serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
            result["isError"].as_bool().unwrap(),
        )
    };
    assert_eq!(
        ask(1, "initialize", serde_json::json!({}))["result"]["serverInfo"]["name"],
        "orochi-sandbox"
    );
    let tools: Vec<String> = ask(2, "tools/list", serde_json::json!({}))["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        tools,
        [
            "sandbox_exec",
            "sandbox_start",
            "sandbox_logs",
            "sandbox_stop",
            "sandbox_ports"
        ]
    );
    let (result, error) = call(ask(
        3,
        "tools/call",
        serde_json::json!({"name": "sandbox_exec",
        "arguments": {"command": "pwd; echo from-the-sandbox; exit 3", "cwd": "web"}}),
    ));
    assert!(!error, "{result}");
    assert_eq!(result["exit_code"], 3);
    let output = result["output"].as_str().unwrap();
    assert!(output.contains("from-the-sandbox"), "{output}");
    assert!(
        output.contains("/repo/web"),
        "ran in the project's own directory: {output}"
    );
    let (result, error) = call(ask(
        4,
        "tools/call",
        serde_json::json!({"name": "sandbox_exec",
        "arguments": {"command": "true", "cwd": "../elsewhere"}}),
    ));
    assert!(
        error,
        "a directory outside the project is refused: {result}"
    );
    let (result, error) = call(ask(
        5,
        "tools/call",
        serde_json::json!({"name": "sandbox_ports", "arguments": {}}),
    ));
    assert!(!error, "{result}");
    assert_eq!(result[0]["url"], "http://54323-repo.localhost:1355");
    let (_, error) = call(ask(
        6,
        "tools/call",
        serde_json::json!({"name": "sandbox_start",
        "arguments": {"name": "Bad Name", "command": "sleep 1"}}),
    ));
    assert!(error, "a background command's name is a plain label");
    drop(stdin);
    child.wait().unwrap();
    // Every command ran as the agent's work, marked for the VM's idle check.
    assert!(
        w.execs()
            .iter()
            .any(|c| c.contains(&"OROCHI_SANDBOX=repo".to_owned()))
    );
}

#[test]
fn a_sign_in_goes_in_before_a_run_and_a_refresh_inside_comes_back_after_it() {
    let mut w = Workspace::new();
    // The agent keeps its sign-in in a file under the home directory, as Codex does.
    let here = w.dir.path().join("home-here");
    std::fs::create_dir_all(here.join(".probe")).unwrap();
    std::fs::write(here.join(".probe/auth.json"), "v1").unwrap();
    w.config.agents[0].sandbox_files = vec![".probe/auth.json".into()];
    w.config.agents[0].sandbox_env = vec!["PROBE_KEY".into()];
    create(&w);
    let run = |w: &Workspace| {
        let output = w
            .command()
            .args(["Implement a small endpoint"])
            .env("HOME", &here)
            .env("PROBE_KEY", "from-this-shell")
            .output()
            .unwrap();
        success(&output);
    };
    run(&w);
    let inside = w.dir.path().join("sandbox-home/.probe/auth.json");
    assert_eq!(
        std::fs::read_to_string(&inside).unwrap(),
        "v1",
        "in before the run"
    );
    let env = std::fs::read_to_string(w.dir.path().join("sandbox-shm/orochi-env-test")).unwrap();
    assert!(env.contains("export PROBE_KEY='from-this-shell'"), "{env}");
    // The agent refreshes its sign-in inside; it comes back.
    std::fs::write(&inside, "v2").unwrap();
    run(&w);
    assert_eq!(
        std::fs::read_to_string(here.join(".probe/auth.json")).unwrap(),
        "v2"
    );
    // This machine signs in again; that goes in, and is not overwritten by the old copy.
    std::fs::write(here.join(".probe/auth.json"), "v3").unwrap();
    run(&w);
    assert_eq!(std::fs::read_to_string(&inside).unwrap(), "v3");
    assert_eq!(
        std::fs::read_to_string(here.join(".probe/auth.json")).unwrap(),
        "v3"
    );
}

#[test]
fn which_side_wins_is_decided_from_what_both_last_held() {
    use orochi::sandbox::auth::{Step, step};
    assert_eq!(
        step(Some("a"), None, None),
        Step::In,
        "first time: this machine's goes in"
    );
    assert_eq!(step(Some("a"), Some("a"), Some("a")), Step::Nothing);
    assert_eq!(
        step(Some("a"), Some("b"), Some("a")),
        Step::Out,
        "refreshed inside"
    );
    assert_eq!(
        step(Some("c"), Some("a"), Some("a")),
        Step::In,
        "signed in again here"
    );
    assert_eq!(
        step(Some("c"), Some("b"), Some("a")),
        Step::In,
        "both moved: this machine wins"
    );
    assert_eq!(step(None, Some("b"), Some("a")), Step::Out);
    assert_eq!(
        step(None, Some("a"), Some("a")),
        Step::Nothing,
        "signed out here stays out"
    );
}

#[test]
fn each_agent_is_given_what_its_own_documentation_says_a_headless_one_needs() {
    use orochi::sandbox::auth::recipe;
    let config = Config::default();
    let by = |id: &str| recipe(config.agents.iter().find(|a| a.id == id).unwrap());
    assert_eq!(by("codex").files, [".codex/auth.json"]);
    assert!(
        !by("claude")
            .env
            .contains(&"CLAUDE_CODE_OAUTH_TOKEN".to_owned())
    );
    assert!(
        by("claude").files.is_empty(),
        "a keychain login is not a file to carry"
    );
    // Gemini CLI is no preset any more, but one written in gets its own recipe.
    let gemini = orochi::config::AgentConfig::preset(
        "gemini",
        orochi::types::Provider::GOOGLE,
        "gemini",
        &["--acp"],
    );
    assert!(recipe(&gemini).env.contains(&"GEMINI_API_KEY".to_owned()));
    assert!(by("antigravity").env.contains(&"GEMINI_API_KEY".to_owned()));
    assert!(by("antigravity").hint.unwrap().contains("keychain"));
    // OpenCode: the keys `/connect` stored, and the config that names its local providers.
    assert!(
        by("opencode")
            .files
            .contains(&".local/share/opencode/auth.json".to_owned())
    );
    assert!(
        by("opencode")
            .files
            .contains(&".config/opencode/opencode.json".to_owned())
    );
    assert!(by("opencode").env.contains(&"OPENCODE_API_KEY".to_owned()));
    // Anything else says what it needs in its own entry.
    let mut other = AgentConfig::preset("acme", Provider::OPENAI, "acme-acp", &[]);
    other.sandbox_files = vec![".local/share/acme/auth.json".into()];
    other.sandbox_env = vec!["OPENROUTER_API_KEY".into()];
    let r = recipe(&other);
    assert_eq!(r.files, [".local/share/acme/auth.json"]);
    assert_eq!(r.env, ["OPENROUTER_API_KEY"]);
}

#[test]
fn claude_code_subscription_credentials_stay_local_even_with_old_sandbox_settings() {
    use orochi::sandbox::auth::{Secrets, login, recipe, variables};
    let w = Workspace::new();
    let mut agent = orochi::harness::known().get("claude").unwrap().agent();
    let name = "CLAUDE_CODE_OAUTH_TOKEN";
    let value = "private-mock-value";
    agent.env.insert(name.into(), value.into());
    agent.sandbox_env = vec![name.into()];
    agent.sandbox_files = vec![
        ".claude/.credentials.json".into(),
        ".claude//.credentials.json".into(),
        ".CLAUDE/.credentials.json".into(),
        ".other-profile/.credentials.json".into(),
    ];
    let plan = recipe(&agent);
    assert!(plan.files.is_empty());
    assert!(!plan.env.iter().any(|key| key == name));
    let secrets = Secrets::open(w.dir.path(), &w.config.mcp);
    assert!(!variables(&agent, &plan, &secrets).contains_key(name));
    assert!(
        !secrets
            .set(name, value)
            .unwrap_err()
            .to_string()
            .contains(value)
    );
    assert!(secrets.get(name).is_none());
    let out = w.run(&["sandbox", "secret", "set", name]);
    assert!(!out.status.success());
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(
        message.contains("API key") && !message.contains("not shown"),
        "{message}"
    );
    let guidance = login(&agent, w.dir.path(), &w.config.mcp).unwrap();
    assert!(guidance.contains("API key") && !guidance.contains("setup-token"));
}

#[test]
fn a_secret_is_stored_without_echo_and_listed_by_name_only() {
    let w = Workspace::new();
    let mut child = w
        .command()
        .args(["sandbox", "secret", "set", "OPENROUTER_API_KEY"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"sk-or-very-secret\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    success(&output);
    let listed = w.run(&["sandbox", "secret", "list"]);
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout).trim(),
        "OPENROUTER_API_KEY"
    );
    for out in [&output, &listed] {
        assert!(!String::from_utf8_lossy(&out.stdout).contains("very-secret"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("very-secret"));
    }
    assert!(
        !w.run(&["sandbox", "secret", "set", "not a name"])
            .status
            .success()
    );
}

#[test]
fn sandbox_exec_runs_a_command_inside_and_passes_its_exit_code_through() {
    let w = Workspace::new();
    create(&w);
    let output = w.run(&["sandbox", "exec", "--", "sh", "-c", "echo inside; exit 4"]);
    assert_eq!(output.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&output.stdout).contains("inside"));
}

#[test]
fn a_local_model_server_here_is_reached_as_localhost_inside() {
    let w = Workspace::new().behind_a_vm(true);
    create(&w);
    success(&w.run(&["Implement a small endpoint"]));
    let devices = &w.incus()["instances"]["repo"]["devices"];
    let ollama = &devices["host-port-11434"];
    assert_eq!(ollama["type"], "proxy");
    assert_eq!(ollama["bind"], "instance");
    assert_eq!(ollama["listen"], "tcp:127.0.0.1:11434");
    assert_eq!(
        ollama["connect"], "tcp:192.168.5.2:11434",
        "Lima's address for this machine"
    );
    assert!(devices.get("host-port-1234").is_some());
}

#[test]
fn conversations_get_distinct_sandboxes_and_all_their_workspaces_share_one() {
    let w = Workspace::new();
    success(&w.run(&["sandbox", "create", "--no-docker"]));
    let source = w.repo();
    let first = orochi::workspaces::Workspaces::open(
        &source,
        &orochi::workspaces::directory(&Default::default(), &source, "first"),
    )
    .unwrap();
    let second = orochi::workspaces::Workspaces::open(
        &source,
        &orochi::workspaces::directory(&Default::default(), &source, "second"),
    )
    .unwrap();
    orochi::sandbox::ops::session(&w.config.sandbox, &w.data(), &first).unwrap();
    orochi::sandbox::ops::session(&w.config.sandbox, &w.data(), &second).unwrap();
    orochi::sandbox::ops::session(&w.config.sandbox, &w.data(), &first).unwrap();
    let state = State::load(&w.data()).unwrap();
    assert_eq!(state.projects.len(), 3);
    let a = state.exact(&first.directory).unwrap();
    let b = state.exact(&second.directory).unwrap();
    assert_ne!(a.name, b.name);
    assert!(!a.docker && !b.docker);
    assert!(a.mounts.contains(&source));
    let mut config = w.config.sandbox.clone();
    config.session_root = Some(first.directory.clone());
    for root in [
        &source,
        &first.directory.join("alice"),
        &first.directory.join("bob"),
    ] {
        let place = orochi::sandbox::placement_for(&w.data(), root, &config)
            .unwrap()
            .unwrap();
        assert_eq!(place.name, a.name);
        assert_eq!(place.root, *root);
    }
    config.session_root = Some(second.directory);
    assert_eq!(
        orochi::sandbox::placement_for(&w.data(), &source, &config)
            .unwrap()
            .unwrap()
            .name,
        b.name
    );
    config.force = Some(Mode::Host);
    assert!(
        orochi::sandbox::placement_for(&w.data(), &source, &config)
            .unwrap()
            .is_none()
    );
}

#[test]
fn chat_turns_share_their_session_sandbox_and_a_new_chat_gets_another() {
    use std::io::Write;
    let w = Workspace::new();
    create(&w);
    for input in ["First\nSecond\n", "Third\n"] {
        let mut child = w
            .command()
            .arg("chat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        success(&child.wait_with_output().unwrap());
    }
    let state = State::load(&w.data()).unwrap();
    assert_eq!(state.projects.len(), 3);
    let agents: Vec<_> = w
        .execs()
        .into_iter()
        .filter(|c| c.contains(&"sbx-run".to_owned()))
        .collect();
    assert_eq!(agents.len(), 3);
    assert_eq!(agents[0][1], agents[1][1]);
    assert_ne!(agents[0][1], agents[2][1]);
    assert_ne!(agents[0][1], "repo");
}

#[test]
fn sandboxed_leads_can_start_writable_helpers_through_the_portable_mailbox_relay() {
    sandboxed_worktrees(false);
}

#[test]
fn sandboxed_leads_can_finish_a_batch_through_the_portable_mailbox_relay() {
    sandboxed_worktrees(true);
}

fn sandboxed_worktrees(finish_team: bool) {
    use std::io::Write;
    let mut w = Workspace::new();
    let root = w.repo();
    for args in [
        vec!["init"],
        vec!["config", "user.name", "Test"],
        vec!["config", "user.email", "test@localhost"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(root.join("source.txt"), "baseline").unwrap();
    assert!(
        Command::new("git")
            .current_dir(&root)
            .args(["add", "."])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&root)
            .args(["commit", "-m", "initial"])
            .status()
            .unwrap()
            .success()
    );
    w.config.mailbox.enabled = true;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BEHAVIOR".into(), "delegate".into());
    env.insert(
        "MOCK_HELPERS".into(),
        "alice:Implement A,bob:Implement B".into(),
    );
    env.insert("MOCK_WRITERS".into(), "alice,bob".into());
    env.insert("MOCK_LEAD_DELAY".into(), "4".into());
    if finish_team {
        env.insert("MOCK_BATCH_FINISH".into(), "1".into());
    }
    w.config.scheduler.prompt_timeout_secs = 40;
    w.config.scheduler.discovery_timeout_secs = 20;
    create(&w);
    let mut child = w
        .command()
        .args(["--permission", "allow", "chat"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"Implement both components and add verification\n")
        .unwrap();
    success(&child.wait_with_output().unwrap());
    let replies: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("started.txt")).unwrap()).unwrap();
    // Each worker wrote in a worktree of its own and nothing reached the user's tree; the
    // conversation's end closed both worktrees, keeping each one's work as a patch.
    for (reply, name) in replies.as_array().unwrap().iter().zip(["alice", "bob"]) {
        let worker = Path::new(reply["workspace"].as_str().unwrap());
        assert!(
            !worker.exists(),
            "{} outlived the conversation",
            worker.display()
        );
        let output = root.join(format!("helper-{name}.txt"));
        if finish_team {
            assert!(output.is_file(), "missing {}", output.display());
            continue;
        }
        assert!(!output.exists());
        let patch = worker.parent().unwrap().join(format!("{name}.patch"));
        assert!(
            std::fs::read_to_string(&patch)
                .unwrap_or_default()
                .contains(&format!("helper-{name}.txt")),
            "{}",
            patch.display()
        );
    }
    let state = State::load(&w.data()).unwrap();
    assert_eq!(state.projects.len(), 2);
    let instance = &state.projects[1].name;
    for launch in w
        .execs()
        .iter()
        .filter(|c| c.contains(&"sbx-run".to_owned()))
    {
        assert_eq!(launch[1], *instance);
    }
    // Peer metadata reports each worker's own directory, rather than the host's cwd.
    let activity = orochi::activity::Activity::open(&w.data(), 30).unwrap();
    if finish_team {
        let reply: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("finished.txt")).unwrap()).unwrap();
        assert_eq!(reply["results"].as_array().unwrap().len(), 2, "{reply}");
        assert!(
            reply["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["status"] == "merged"),
            "{reply}"
        );
        let received: i64 = activity.connection().query_row(
            "SELECT count(*) FROM agent_requests WHERE kind='finish_team' AND json_extract(payload, '$.received')=1",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(received, 1);
    }
    let paths: Vec<String> = activity
        .connection()
        .prepare("SELECT worktree FROM peers WHERE name IN ('alice','bob') ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(paths.len(), 2);
    assert_ne!(paths[0], paths[1]);
}

#[test]
fn deleting_a_thread_deletes_the_sandbox_its_conversation_was_given_and_no_other() {
    use orochi::activity::{Activity, Origin};
    let w = Workspace::new();
    success(&w.run(&["sandbox", "create", "--no-docker"]));
    let source = w.repo();
    let activity = Activity::open(&w.data(), 0).unwrap();
    let project = activity.project_for(&source, "salt").unwrap();
    let thread = || {
        activity
            .create_thread(
                &project,
                &source,
                None,
                "repo",
                Origin::Desktop,
                &orochi::types::Overrides::default(),
                "ask",
            )
            .unwrap()
    };
    let (gone, kept) = (thread(), thread());
    for id in [&gone, &kept] {
        let work = orochi::workspaces::Workspaces::open(
            &source,
            &orochi::workspaces::directory(&Default::default(), &source, id),
        )
        .unwrap();
        orochi::sandbox::ops::session(&w.config.sandbox, &w.data(), &work).unwrap();
    }
    let names: Vec<String> = State::load(&w.data())
        .unwrap()
        .projects
        .iter()
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(names.len(), 3);
    assert!(activity.delete_thread(&gone).unwrap());
    let taken = orochi::reclaim::reclaim(&w.config, &w.data(), &activity, true).unwrap();
    assert_eq!(taken.sandboxes.len(), 1, "{:?}", taken.lines());
    let state = State::load(&w.data()).unwrap();
    assert_eq!(state.projects.len(), 2);
    assert!(
        state.exact(&source).is_some(),
        "the project's own sandbox stays"
    );
    assert!(
        state
            .exact(
                &orochi::workspaces::directory(&Default::default(), &source, &kept)
                    .canonicalize()
                    .unwrap()
            )
            .is_some()
    );
    assert!(!orochi::workspaces::directory(&Default::default(), &source, &gone).exists());
    let deleted: Vec<_> = w.calls().into_iter().filter(|c| c[0] == "delete").collect();
    assert_eq!(deleted.len(), 1);
    assert!(deleted[0].contains(&taken.sandboxes[0]));
    // Again: nothing is left to take.
    assert!(
        orochi::reclaim::reclaim(&w.config, &w.data(), &activity, true)
            .unwrap()
            .is_empty()
    );

    // The project itself deleted: its own sandbox and its last conversation's go with it.
    let places = [source.to_string_lossy().into_owned()];
    assert!(activity.delete_project(&project).unwrap());
    let taken =
        orochi::reclaim::forget_project(&w.config, &w.data(), &activity, &places[0], &places, true)
            .unwrap();
    assert!(taken.errors.is_empty(), "{:?}", taken.lines());
    assert_eq!(taken.sandboxes.len(), 2, "{:?}", taken.lines());
    assert!(State::load(&w.data()).unwrap().projects.is_empty());
}

#[test]
fn the_first_sandbox_on_a_machine_without_the_vm_creates_the_vm_first_and_the_next_reuses_it() {
    let w = Workspace::new().behind_a_vm(false);
    // Nothing was set up at first launch: Lima is here, the VM is not.
    w.set_vm("absent");
    let output = w.run(&["sandbox", "create", "--no-docker"]);
    success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Creating the sandbox VM"), "{stdout}");
    assert!(stdout.contains("Sandbox repo ready"), "{stdout}");
    let created: Vec<String> = std::fs::read_to_string(w.dir.path().join("limactl.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| l.contains("\"--name\""))
        .map(str::to_owned)
        .collect();
    assert_eq!(created.len(), 1, "the VM is created once");
    assert_eq!(w.vm(), "Running");
    assert!(State::load(&w.data()).unwrap().exact(&w.repo()).is_some());

    // A machine that has it pays one look and sets nothing up again.
    std::fs::create_dir(w.dir.path().join("other")).unwrap();
    let output = w.run(&[
        "sandbox",
        "create",
        "--no-docker",
        w.dir.path().join("other").to_str().unwrap(),
    ]);
    success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("once"), "{stdout}");
}

#[test]
fn a_machine_whose_sandbox_host_is_ready_creates_without_setting_anything_up() {
    let w = Workspace::new().behind_a_vm(true);
    let output = w.run(&["sandbox", "create", "--no-docker"]);
    success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("once"), "{stdout}");
    assert_eq!(w.starts(), 0);
}
