//! First-run setup: Node.js and a CLI put in under the data directory, and the `PATH` Orochi
//! looks things up on. What depends on the environment is driven through the binary with the
//! environment set on the child; nothing here reaches nodejs.org, the npm registry or the
//! keychain.
#![cfg(unix)]
use orochi::{
    config::{AgentConfig, Config},
    sandbox::jobs::Request,
    setup,
    types::Provider,
};
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

fn executable(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn serve_sim_installs_when_the_data_directory_is_a_symlink() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let alias = scratch.path().join("alias");
    let bin = setup::bin(&data);
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&data, &alias).unwrap();
    executable(
        &bin.join("npm"),
        r#"#!/bin/sh
set -eu
test "$2" = --prefix
test "$3" = "$(pwd -P)"
mkdir -p node_modules/serve-sim/dist
touch node_modules/serve-sim/dist/serve-sim.js
cat >node_modules/.package-lock.json <<'EOF'
{"packages":{"node_modules/serve-sim":{"integrity":"sha512-Q2SC29YDY30+qrfNA7Auv4etGqe++FYT3bionmpnKi3kd1xgisI/ohSyrrLqD9N5UsBMXjITcVecxMCQAV5sgg=="}}}
EOF
"#,
    );
    setup::install_serve_sim(&alias).await.unwrap();
    assert!(orochi::simulator::installed_serve_sim(&data).is_file());
}

/// A stand-in for nodejs.org: the release index, one release's checksums, and its archive
/// for this machine, holding a `node` that says its version and an `npm` that installs by
/// writing the command a package would have put in `node_modules/.bin`.
fn node_dist(dir: &Path, tamper: bool) -> (PathBuf, PathBuf) {
    let platform = setup::node_platform().expect("a platform nodejs.org publishes for");
    let name = format!("node-v24.0.0-{platform}");
    let build = dir.join("build").join(&name).join("bin");
    std::fs::create_dir_all(&build).unwrap();
    executable(&build.join("node"), "#!/bin/sh\necho v24.0.0\n");
    let log = dir.join("npm.log");
    let python = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let python = String::from_utf8(python.stdout).unwrap().trim().to_string();
    executable(
        &build.join("npm"),
        &format!(
            r#"#!{python}
import json, pathlib, sys
with open({log}, 'a') as log: log.write(json.dumps(sys.argv[1:]) + '\n')
spec = sys.argv[-1]
package = spec.rsplit('@', 1)[0]
command = {{'@google/gemini-cli': 'gemini', '@anthropic-ai/claude-code': 'claude',
           '@openai/codex': 'codex'}}.get(package, package.rsplit('/', 1)[-1])
prefix = pathlib.Path(sys.argv[sys.argv.index('--prefix') + 1])
target = prefix / 'node_modules/.bin' / command
target.parent.mkdir(parents=True, exist_ok=True)
target.write_text('#!/bin/sh\necho 0.1.0\n')
target.chmod(0o755)
"#,
            log = serde_json::to_string(&log).unwrap(),
        ),
    );
    let dist = dir.join("dist");
    let release = dist.join("v24.0.0");
    std::fs::create_dir_all(&release).unwrap();
    let archive = release.join(format!("{name}.tar.gz"));
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(dir.join("build"))
            .arg(&name)
            .status()
            .unwrap()
            .success()
    );
    let sum = {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha256::digest(std::fs::read(&archive).unwrap())
        )
    };
    let sum = if tamper {
        sum.replace(|c: char| c.is_ascii_hexdigit(), "0")
    } else {
        sum
    };
    std::fs::write(
        release.join("SHASUMS256.txt"),
        format!("{sum}  {name}.tar.gz\n{sum}  {name}.tar.xz\n"),
    )
    .unwrap();
    std::fs::write(
        dist.join("index.json"),
        r#"[{"version":"v24.0.0","lts":"Krypton"},{"version":"v22.0.0","lts":"Jod"}]"#,
    )
    .unwrap();
    gh_release(&dist.join("gh"), false);
    (dist, log)
}

/// A stand-in for the GitHub CLI's release: its checksums file and the archive for this
/// machine, which unpacks as one directory named after itself holding `bin/gh`, as the real
/// one does (a zip on macOS, a tarball on Linux).
fn gh_release(releases: &Path, tamper: bool) -> PathBuf {
    let (platform, extension) = setup::gh_platform().expect("a platform gh publishes for");
    let name = format!("gh_{}_{platform}", setup::GH_VERSION);
    let build = releases.join("build").join(&name);
    std::fs::create_dir_all(build.join("bin")).unwrap();
    std::fs::create_dir_all(build.join("share/man")).unwrap();
    executable(
        &build.join("bin/gh"),
        "#!/bin/sh\ncase $1 in --version) echo \"gh version fixture\";; esac\n",
    );
    let release = releases.join(format!("v{}", setup::GH_VERSION));
    std::fs::create_dir_all(&release).unwrap();
    let archive = release.join(format!("{name}.{extension}"));
    let status = if extension == "zip" {
        Command::new("zip")
            .arg("-qr")
            .arg(&archive)
            .arg(&name)
            .current_dir(releases.join("build"))
            .status()
    } else {
        Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(releases.join("build"))
            .arg(&name)
            .status()
    };
    assert!(status.unwrap().success());
    let sum = {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha256::digest(std::fs::read(&archive).unwrap())
        )
    };
    let sum = if tamper {
        sum.replace(|c: char| c.is_ascii_hexdigit(), "0")
    } else {
        sum
    };
    std::fs::write(
        release.join(format!("gh_{}_checksums.txt", setup::GH_VERSION)),
        format!("{sum}  {name}.{extension}\n"),
    )
    .unwrap();
    releases.to_path_buf()
}

/// A stand-in for this repository's release of the running version: the engine's archive for
/// this machine, which unpacks as one directory named after itself holding `orochi-servo`, and
/// the `.sha256` beside it.
fn servo_release(releases: &Path, tamper: bool) -> PathBuf {
    let target = setup::servo_target().expect("a target the engine is published for");
    let version = env!("CARGO_PKG_VERSION");
    let name = format!("orochi-servo-{version}-{target}");
    let build = releases.join("build").join(&name);
    std::fs::create_dir_all(&build).unwrap();
    executable(
        &build.join("orochi-servo"),
        "#!/bin/sh\necho engine fixture\n",
    );
    let release = releases.join(format!("v{version}"));
    std::fs::create_dir_all(&release).unwrap();
    let archive = release.join(format!("{name}.tar.gz"));
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(releases.join("build"))
            .arg(&name)
            .status()
            .unwrap()
            .success()
    );
    let sum = {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha256::digest(std::fs::read(&archive).unwrap())
        )
    };
    let sum = if tamper {
        sum.replace(|c: char| c.is_ascii_hexdigit(), "0")
    } else {
        sum
    };
    std::fs::write(
        release.join(format!("{name}.tar.gz.sha256")),
        format!("{sum}  {name}.tar.gz\n"),
    )
    .unwrap();
    releases.to_path_buf()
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

/// The binary, with nothing of this machine's environment but what the test gives it: a
/// `PATH` holding only `tar`, a home of its own, no login shell to ask (`SHLVL` set) and no
/// fixed directories after them (`OROCHI_SEARCH_DIRS` empty).
struct Machine {
    dir: tempfile::TempDir,
}
impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        let tar = Command::new("sh")
            .args(["-c", "command -v tar"])
            .output()
            .unwrap();
        let tar = String::from_utf8(tar.stdout).unwrap().trim().to_string();
        std::os::unix::fs::symlink(&tar, bin.join("tar")).unwrap();
        Self { dir }
    }
    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn config(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }
    fn orochi(&self, dist: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_orochi"));
        cmd.env_clear()
            .env("PATH", self.dir.path().join("bin"))
            .env("HOME", self.home())
            .env("SHLVL", "1")
            // Nor this machine's Homebrew or system directories, which hold a Node.js on a
            // developer's Mac and on CI's macOS runner alike.
            .env("OROCHI_SEARCH_DIRS", "")
            .env("OROCHI_NODE_DIST", dist)
            .env("OROCHI_GH_RELEASES", format!("{dist}/gh"))
            // Never this repository's real releases: a test reaches nothing outside the machine.
            .env("OROCHI_SERVO_RELEASES", format!("{dist}/servo"))
            // Nor this machine's Xcode: the iOS Simulator's helper is not what these test.
            .env("OROCHI_XCRUN", "/nonexistent/xcrun")
            // Nor Google's Chrome, which is 290 MB from Google itself.
            .env("OROCHI_NO_CHROME", "1")
            .args(["--config", self.config().to_str().unwrap()])
            .args(["--data-dir", self.data().to_str().unwrap()]);
        cmd
    }
    fn check(&self, dist: &str) -> serde_json::Value {
        let out = self
            .orochi(dist)
            .args(["--json", "setup", "--check"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn setup_puts_node_and_a_cli_under_the_data_directory_from_checked_downloads_and_nothing_else() {
    let fixture = tempfile::tempdir().unwrap();
    let (dist, log) = node_dist(fixture.path(), false);
    servo_release(&dist.join("servo"), false);
    let served = Served::new(&dist);
    let machine = Machine::new();

    // Before: no Node, nothing installed, and a window would have to ask.
    let before = machine.check(&served.url);
    assert_eq!(before["node"]["ok"], false);
    assert_eq!(before["ready"], false);
    assert_eq!(before["config_file"], false);
    let claude = before["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "claude")
        .unwrap();
    assert_eq!(claude["status"], "not_installed");
    assert_eq!(claude["installable"], true);
    assert_eq!(claude["package"], "@anthropic-ai/claude-code");

    let out = machine
        .orochi(&served.url)
        .args(["setup", "--install", "claude"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("Node.js v24.0.0 installed"), "{stdout}");
    assert!(stdout.contains("@anthropic-ai/claude-code at"), "{stdout}");
    assert!(stdout.contains(&format!("wrote {}", machine.config().display())));
    let toolchain = machine.data().join("toolchain");
    assert!(toolchain.join("node/current/bin/node").is_file());
    assert!(toolchain.join("node/v24.0.0/bin/node").is_file());
    // The GitHub CLI goes in on every setup, since a helper's worktree may end as a pull
    // request — unless this machine has one already: the lookup also reads the places a
    // user's tools go, so what the step did here depends on the machine running the test.
    let progress = setup::Progress::read(&machine.data()).unwrap();
    let gh_step = progress.steps[2].name.clone();
    if gh_step == "Installing the GitHub CLI" {
        assert!(
            stdout.contains(&format!("GitHub CLI {} under", setup::GH_VERSION)),
            "{stdout}"
        );
        assert!(
            toolchain
                .join(format!("gh/{}/bin/gh", setup::GH_VERSION))
                .is_file()
        );
        assert!(toolchain.join("bin/gh").is_file());
    } else {
        assert_eq!(gh_step, "Checking the GitHub CLI");
        assert_eq!(progress.steps[2].state, "skipped");
    }
    let shim = toolchain.join("bin/claude");
    assert!(shim.symlink_metadata().unwrap().file_type().is_symlink());
    assert!(shim.is_file());
    assert_eq!(
        machine.config().metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The CLI came from the registry with install scripts disabled, into the toolchain.
    // `npm --version` is asked on every check; two installs were run, the CLI and then its
    // adapter, both from the registry with install scripts disabled.
    let installs: String = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|l| l.contains("\"install\""))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(installs.lines().count(), 2, "{installs}");
    assert!(installs.contains("@anthropic-ai/claude-code@latest"));
    assert!(installs.contains("@agentclientprotocol/claude-agent-acp@"));
    assert!(installs.lines().all(|l| l.contains("--ignore-scripts")));
    assert!(
        installs
            .lines()
            .all(|l| l.contains("--registry=https://registry.npmjs.org"))
    );
    assert!(installs.contains(&toolchain.join("cli").display().to_string()));
    assert!(toolchain.join("bin/claude").is_file());
    // And nothing landed anywhere else. (A real `gh` already on the machine writes its own
    // device id under `~/.local/state/gh` when its version is asked; that is gh's, not ours.)
    assert!(!machine.home().join(".npm").exists());
    assert_eq!(
        std::fs::read_dir(machine.home())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name() != ".local")
            .count(),
        0
    );

    // The run reported itself step by step, as a window follows it: decided up front, each
    // timed, the config written, Node put in, claude installed and, since claude is driven
    // through a bridge, its adapter prepared right after.
    let progress = setup::Progress::read(&machine.data()).unwrap();
    assert!(progress.finished_at.is_some());
    let steps: Vec<(&str, &str)> = progress
        .steps
        .iter()
        .map(|s| (s.name.as_str(), s.state.as_str()))
        .collect();
    assert_eq!(
        steps,
        [
            ("Writing the configuration file", "done"),
            ("Installing Node.js", "done"),
            (gh_step.as_str(), progress.steps[2].state.as_str()),
            ("Installing claude", "done"),
            ("Preparing the ACP adapter for claude", "done"),
            ("Installing the browser engine", "done"),
        ]
    );
    for step in &progress.steps {
        assert!(step.started_at.is_some() && step.finished_at >= step.started_at);
    }
    assert!(
        progress.steps[1]
            .detail
            .as_deref()
            .unwrap()
            .contains("v24.0.0")
    );

    // After: the Node Orochi put in is the one found, and claude is ready (its adapter was
    // prepared) but has no credentials file under this home; its own sign-in leaves one, and
    // that file is what makes it usable.
    let after = machine.check(&served.url);
    assert_eq!(after["node"]["ok"], true);
    assert_eq!(after["node"]["managed"], true);
    assert_eq!(after["node"]["version"], "v24.0.0");
    assert_eq!(after["gh"]["ok"], true);
    assert_eq!(after["config_file"], true);
    let claude = |status: &serde_json::Value| {
        status["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "claude")
            .unwrap()
            .clone()
    };
    assert_eq!(claude(&after)["status"], "ready");
    assert_eq!(claude(&after)["signed_in"], false);
    assert_eq!(claude(&after)["login"], "claude auth login");
    assert_eq!(after["ready"], false);
    std::fs::create_dir_all(machine.home().join(".claude")).unwrap();
    std::fs::write(machine.home().join(".claude/.credentials.json"), "{}").unwrap();
    let signed = machine.check(&served.url);
    assert_eq!(claude(&signed)["signed_in"], true);
    assert_eq!(claude(&signed)["usable"], true);
    assert_eq!(signed["ready"], true);

    // Running it again changes nothing and downloads nothing.
    let again = machine.orochi(&served.url).arg("setup").output().unwrap();
    let stdout = String::from_utf8_lossy(&again.stdout);
    assert!(again.status.success());
    assert!(stdout.contains("Node.js v24.0.0 at"), "{stdout}");
    assert!(!stdout.contains("downloading"), "{stdout}");
    let again = setup::Progress::read(&machine.data()).unwrap();
    assert_eq!(again.steps.len(), 4);
    assert!(
        again.steps.iter().all(|s| s.state == "skipped"),
        "{again:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|l| l.contains("\"install\""))
            .count(),
        2,
        "nothing was installed again"
    );
}

#[test]
fn a_node_archive_that_does_not_match_its_published_checksum_is_never_unpacked() {
    let fixture = tempfile::tempdir().unwrap();
    let (dist, _) = node_dist(fixture.path(), true);
    let served = Served::new(&dist);
    let machine = Machine::new();
    let out = machine.orochi(&served.url).arg("setup").output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("does not match its published checksum"),
        "{stderr}"
    );
    // The step it failed on says so, and nothing after it was started.
    let progress = setup::Progress::read(&machine.data()).unwrap();
    assert_eq!(progress.steps[1].state, "failed");
    assert!(
        progress.steps[1]
            .detail
            .as_deref()
            .unwrap()
            .contains("checksum")
    );
    assert!(progress.finished_at.is_some());
    let node = machine.data().join("toolchain/node");
    assert!(!node.join("current").exists());
    assert!(!node.join("v24.0.0").exists());
    // The stage is gone with the failure; nothing half-unpacked is left to be found.
    let leftovers: Vec<_> = std::fs::read_dir(&node)
        .map(|d| d.filter_map(|e| e.ok()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn the_search_path_puts_orochis_own_toolchain_first_and_keeps_only_absolute_entries() {
    let data = tempfile::tempdir().unwrap();
    let path = setup::search_path(Some(data.path()));
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    assert_eq!(dirs[0], data.path().join("toolchain/bin"));
    assert_eq!(dirs[1], data.path().join("toolchain/node/current/bin"));
    assert!(dirs.iter().all(|d| d.is_absolute()), "{dirs:?}");
    assert!(dirs.contains(&PathBuf::from("/usr/local/bin")));
    assert!(dirs.contains(&PathBuf::from("/usr/bin")));
    let mut seen = std::collections::HashSet::new();
    assert!(
        dirs.iter().all(|d| seen.insert(d)),
        "no entry twice: {dirs:?}"
    );
    // Without a data directory the toolchain is not guessed at.
    let bare: Vec<PathBuf> = std::env::split_paths(&setup::search_path(None)).collect();
    assert!(!bare.iter().any(|d| d.ends_with("toolchain/bin")));
}

#[test]
fn a_setup_job_is_the_setup_command_a_person_would_type() {
    let request = Request::Prepare {
        install: vec!["claude".into(), "gemini".into()],
        sandbox: true,
    };
    assert_eq!(
        request.args(),
        [
            "setup",
            "--install",
            "claude",
            "--install",
            "gemini",
            "--sandbox"
        ]
    );
    assert_eq!(request.root(), None);
    assert_eq!(
        serde_json::from_str::<Request>(r#"{"op":"prepare","install":["claude"]}"#).unwrap(),
        Request::Prepare {
            install: vec!["claude".into()],
            sandbox: false,
        }
    );
    assert_eq!(
        serde_json::from_str::<Request>(r#"{"op":"prepare"}"#)
            .unwrap()
            .args(),
        ["setup"]
    );
}

#[test]
fn the_sign_in_command_is_the_agents_own_login_with_the_toolchain_in_front() {
    let data = tempfile::tempdir().unwrap();
    let config = Config::default();
    let codex = setup::login_command(&config, data.path(), "codex").unwrap();
    assert!(codex.ends_with(" codex login"), "{codex}");
    assert!(codex.starts_with(&format!(
        "PATH='{}':'{}':\"$PATH\" ",
        data.path().join("toolchain/bin").display(),
        data.path().join("toolchain/node/current/bin").display()
    )));
    assert!(
        setup::login_command(&config, data.path(), "claude")
            .unwrap()
            .ends_with(" claude auth login")
    );
    // Antigravity's login command does not need the interactive TUI.
    assert!(
        setup::login_command(&config, data.path(), "antigravity")
            .unwrap()
            .ends_with(" agy login")
    );
    // Gemini CLI is no preset; written in, it signs in its own way, and that way is named.
    let mut with_gemini = config.clone();
    with_gemini.agents.push(AgentConfig::preset(
        "gemini",
        Provider::GOOGLE,
        "gemini",
        &["--acp"],
    ));
    assert!(
        setup::login_command(&with_gemini, data.path(), "gemini")
            .unwrap()
            .ends_with(" gemini")
    );
    assert!(
        setup::login_command(&config, data.path(), "nobody")
            .unwrap_err()
            .to_string()
            .contains("no such agent")
    );
}

#[test]
fn the_report_names_what_can_be_installed_and_where_the_rest_comes_from() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let mut config = Config::default();
    config.discovery.auto_add = false;
    let mut gemini = AgentConfig::preset("gemini", Provider::GOOGLE, "gemini", &["--acp"]);
    gemini
        .env
        .insert("PATH".into(), empty.display().to_string());
    let mut custom = AgentConfig::preset(
        "acme",
        Provider::new("acme").unwrap(),
        "/nowhere/acme-acp",
        &[],
    );
    custom
        .env
        .insert("PATH".into(), empty.display().to_string());
    let mut adviser = AgentConfig::preset("judge", Provider::OPENAI, "codex-acp", &[]);
    adviser.routing_only = true;
    config.agents = vec![gemini, custom, adviser];
    let status = setup::status_with(&config, &dir.path().join("config.toml"), dir.path(), false);
    assert!(!status.config_file);
    // An adviser is never offered: it runs no work.
    assert_eq!(status.agents.len(), 2);
    // Gemini CLI is not offered: Antigravity is its successor. It still says where it is.
    let gemini = &status.agents[0];
    assert_eq!(gemini.status, "not_installed");
    assert!(!gemini.installable);
    assert_eq!(gemini.package, None);
    assert!(gemini.docs.as_deref().unwrap().contains("geminicli.com"));
    assert!(!gemini.usable);
    let custom = &status.agents[1];
    assert!(!custom.installable);
    assert_eq!(custom.package, None);
    assert_eq!(custom.docs, None);
    // Nothing is known of how it signs in, so nothing is claimed.
    assert_eq!(custom.signed_in, None);
    assert!(!status.ready);
    let text = setup::describe(&status);
    assert!(
        text.contains("install by hand: https://geminicli.com"),
        "{text}"
    );
    assert!(text.contains("Not ready"), "{text}");
    // And Antigravity is what Orochi offers to put in, with the CLI that signs it in.
    let mut agy = AgentConfig::preset("antigravity", Provider::GOOGLE, "agy_acp_server.par", &[]);
    agy.env.insert("PATH".into(), empty.display().to_string());
    config.agents = vec![agy];
    let status = setup::status_with(&config, &dir.path().join("config.toml"), dir.path(), false);
    let agy = &status.agents[0];
    assert!(agy.installable);
    assert!(agy.package.as_deref().unwrap().contains("ACP server"));
    assert_eq!(agy.login.as_deref(), Some("agy login"));
    assert!(setup::describe(&status).contains("orochi setup --install antigravity"));
    // The sandbox host is reported beside them: nothing is created by looking.
    assert_eq!(status.sandbox.client, "lima");
    assert!(!status.sandbox.ready);
    assert!(!status.sandbox.managed);
    assert!(text.contains("sandbox"), "{text}");
}

/// A stand-in for Lima's GitHub release: `SHA256SUMS` and the archive for this machine,
/// which unpacks as `bin/` and `share/` with no directory above them, as the real one does.
fn lima_release(dir: &Path, tamper: bool) -> PathBuf {
    let platform = setup::lima_platform().expect("a platform Lima publishes for");
    let build = dir.join("build");
    std::fs::create_dir_all(build.join("bin")).unwrap();
    std::fs::create_dir_all(build.join("share/lima")).unwrap();
    executable(
        &build.join("bin/limactl"),
        "#!/bin/sh\ncase $1 in --version) echo limactl version fixture;; list) ;; esac\n",
    );
    std::fs::write(build.join("share/lima/README"), "templates").unwrap();
    let release = dir.join(format!("releases/v{}", setup::LIMA_VERSION));
    std::fs::create_dir_all(&release).unwrap();
    let name = format!("lima-{}-{platform}.tar.gz", setup::LIMA_VERSION);
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(release.join(&name))
            .arg("-C")
            .arg(&build)
            .arg(".")
            .status()
            .unwrap()
            .success()
    );
    let sum = {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha256::digest(std::fs::read(release.join(&name)).unwrap())
        )
    };
    let sum = if tamper {
        sum.replace(|c: char| c.is_ascii_hexdigit(), "0")
    } else {
        sum
    };
    std::fs::write(release.join("SHA256SUMS"), format!("{sum}  {name}\n")).unwrap();
    dir.join("releases")
}

#[tokio::test]
async fn lima_is_put_under_the_toolchain_from_a_checked_release_and_found_from_there() {
    let fixture = tempfile::tempdir().unwrap();
    let releases = lima_release(fixture.path(), false);
    let served = Served::new(&releases);
    let data = tempfile::tempdir().unwrap();
    setup::install_lima(data.path(), &served.url).await.unwrap();
    let toolchain = data.path().join("toolchain");
    assert!(
        toolchain
            .join(format!("lima/{}/bin/limactl", setup::LIMA_VERSION))
            .is_file()
    );
    assert!(toolchain.join("lima/current/share/lima/README").is_file());
    let shim = toolchain.join("bin/limactl");
    assert!(shim.symlink_metadata().unwrap().file_type().is_symlink());
    // The lookup everything Orochi starts uses finds it, so the sandbox code's bare
    // `limactl` resolves to this one and the report says it is Orochi's.
    let found = orochi::discovery::find_in("limactl", &setup::search_path(Some(data.path())));
    assert_eq!(found, Some(shim));
    let mut config = Config::default();
    config.discovery.auto_add = false;
    let status = setup::status_with(&config, &data.path().join("c.toml"), data.path(), false);
    assert_eq!(status.sandbox.limactl, Some(toolchain.join("bin/limactl")));
    assert!(status.sandbox.managed);
    assert_eq!(status.sandbox.vm, None, "the fixture lists no VM");
    assert!(!status.sandbox.ready);

    // A release whose checksum does not match is refused before anything is unpacked.
    let tampered = tempfile::tempdir().unwrap();
    let releases = lima_release(tampered.path(), true);
    let served = Served::new(&releases);
    let fresh = tempfile::tempdir().unwrap();
    let error = setup::install_lima(fresh.path(), &served.url)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    assert!(!fresh.path().join("toolchain/lima/current").exists());
}

#[tokio::test]
async fn the_github_cli_is_put_under_the_toolchain_from_a_checked_release() {
    let fixture = tempfile::tempdir().unwrap();
    let releases = gh_release(&fixture.path().join("gh"), false);
    let served = Served::new(&releases);
    let data = tempfile::tempdir().unwrap();
    setup::install_gh(data.path(), &served.url).await.unwrap();
    let toolchain = data.path().join("toolchain");
    let shim = toolchain.join("bin/gh");
    assert!(shim.symlink_metadata().unwrap().file_type().is_symlink());
    let out = Command::new(&shim).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "gh version fixture"
    );
    assert_eq!(
        orochi::discovery::find_in("gh", &setup::search_path(Some(data.path()))),
        Some(shim)
    );

    let tampered = tempfile::tempdir().unwrap();
    let releases = gh_release(&tampered.path().join("gh"), true);
    let served = Served::new(&releases);
    let fresh = tempfile::tempdir().unwrap();
    let error = setup::install_gh(fresh.path(), &served.url)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    assert!(!fresh.path().join("toolchain/gh/current").exists());
}

#[test]
fn a_running_setup_job_can_be_stopped_and_is_written_down_as_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    // In place of the binary: something that would run for a long time, in a child of its own,
    // as a download or an npm install would be.
    let slow = dir.path().join("slow");
    executable(&slow, "#!/bin/sh\nsleep 300 &\nwait\n");
    let id = orochi::sandbox::jobs::start(
        &slow,
        &dir.path().join("config.toml"),
        &data,
        Request::Prepare {
            install: vec![],
            sandbox: false,
        },
    )
    .unwrap();
    let job = orochi::sandbox::jobs::list(&data, 1).unwrap().remove(0);
    assert_eq!(job.id, id);
    assert_eq!(job.exit, None);
    let pid = job.pid.expect("a job knows its process group");
    std::thread::sleep(std::time::Duration::from_millis(300));
    orochi::sandbox::jobs::cancel(&data, &id).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let job = orochi::sandbox::jobs::list(&data, 1).unwrap().remove(0);
    assert_eq!(job.exit, Some(130));
    // The whole group is gone, the sleep with it.
    let alive = unsafe { libc::kill(-(pid as i32), 0) } == 0;
    assert!(!alive, "the job's process group is still there");
    // Stopping it again, or something that is not a job, changes nothing and says so.
    orochi::sandbox::jobs::cancel(&data, &id).unwrap();
    assert!(orochi::sandbox::jobs::cancel(&data, "../../etc").is_err());
    assert!(orochi::sandbox::jobs::cancel(&data, "nope").is_err());
}

/// A stand-in for Antigravity's two sources: the ACP server's zip as the ACP registry lists
/// it, and the CLI's manifest and archive as its install script reads them.
fn antigravity_release(dir: &Path, tamper: bool) -> (PathBuf, String) {
    let (archive, _, manifest) = setup::antigravity_build().expect("a build for this machine");
    let acp = dir.join("acp");
    std::fs::create_dir_all(&acp).unwrap();
    executable(
        &acp.join("agy_acp_server.par"),
        "#!/bin/sh\necho acp-server-fixture \"$@\"\n",
    );
    std::fs::write(acp.join("localharness_external"), "harness").unwrap();
    let zip = dir.join("releases").join(archive);
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    assert!(
        Command::new("python3")
            .args(["-c", "import sys,zipfile\nz=zipfile.ZipFile(sys.argv[1],'w')\nfor f in sys.argv[2:]:\n    z.write(f, f.rsplit('/',1)[-1])\nz.close()"])
            .arg(&zip)
            .arg(acp.join("agy_acp_server.par"))
            .arg(acp.join("localharness_external"))
            .status()
            .unwrap()
            .success()
    );
    let sha256 = {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(std::fs::read(&zip).unwrap()))
    };
    let cli = dir.join("cli");
    std::fs::create_dir_all(&cli).unwrap();
    executable(&cli.join("antigravity"), "#!/bin/sh\necho 1.3.6-fixture\n");
    let tarball = dir.join("releases/cli.tar.gz");
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(&tarball)
            .arg("-C")
            .arg(&cli)
            .arg("antigravity")
            .status()
            .unwrap()
            .success()
    );
    let sha512 = {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha512::digest(std::fs::read(&tarball).unwrap())
        )
    };
    let sha512 = if tamper {
        sha512.replace(|c: char| c.is_ascii_hexdigit(), "0")
    } else {
        sha512
    };
    let manifests = dir.join("releases/manifests");
    std::fs::create_dir_all(&manifests).unwrap();
    // The manifest names the archive by URL, which is filled in once the server has a port.
    std::fs::write(
        manifests.join(format!("{manifest}.json")),
        format!(r#"{{"version":"1.3.6","url":"__BASE__/cli.tar.gz","sha512":"{sha512}"}}"#),
    )
    .unwrap();
    (dir.join("releases"), sha256)
}

fn antigravity_source(
    releases: &Path,
    served: &Served,
    sha256: String,
) -> setup::AntigravitySource {
    let (_, _, manifest) = setup::antigravity_build().unwrap();
    let path = releases.join(format!("manifests/{manifest}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("__BASE__", &served.url);
    std::fs::write(&path, text).unwrap();
    setup::AntigravitySource {
        acp_releases: served.url.clone(),
        cli_manifests: format!("{}/manifests", served.url),
        acp_sha256: Some(sha256),
    }
}

#[tokio::test]
async fn antigravity_is_put_under_the_toolchain_from_its_vendors_checked_downloads() {
    let fixture = tempfile::tempdir().unwrap();
    let (releases, sha256) = antigravity_release(fixture.path(), false);
    let served = Served::new(&releases);
    let source = antigravity_source(&releases, &served, sha256);
    let data = tempfile::tempdir().unwrap();
    setup::install_antigravity(data.path(), &source)
        .await
        .unwrap();
    let bin = data.path().join("toolchain/bin");
    // The server runs in place, beside the second executable it keeps, through the wrapper.
    let out = Command::new(bin.join("agy_acp_server.par"))
        .arg("--x")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with("acp-server-fixture"), "{said}");
    assert!(said.trim().ends_with("--x"), "{said}");
    assert!(
        data.path()
            .join("toolchain/antigravity/current/localharness_external")
            .is_file()
    );
    let out = Command::new(bin.join("agy")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1.3.6-fixture");
    // What the lookup finds is what the preset launches, and the report says it is there.
    let mut config = Config::default();
    config.discovery.auto_add = false;
    config.agents = vec![AgentConfig::preset(
        "antigravity",
        Provider::GOOGLE,
        "agy_acp_server.par",
        &[],
    )];
    let status = setup::status_with(&config, &data.path().join("c.toml"), data.path(), false);
    assert_eq!(status.agents[0].status, "ready");
    assert_eq!(
        status.agents[0].native,
        Some(bin.join("agy_acp_server.par"))
    );

    // The pinned checksum is what guards the ACP server: a different archive is refused.
    let other = tempfile::tempdir().unwrap();
    let wrong = setup::AntigravitySource {
        acp_sha256: Some("00".repeat(32)),
        ..source.clone()
    };
    let error = setup::install_antigravity(other.path(), &wrong)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    assert!(
        !other
            .path()
            .join("toolchain/bin/agy_acp_server.par")
            .exists()
    );

    // And the manifest's SHA-512 guards the CLI.
    let tampered = tempfile::tempdir().unwrap();
    let (releases, sha256) = antigravity_release(tampered.path(), true);
    let served = Served::new(&releases);
    let source = antigravity_source(&releases, &served, sha256);
    let fresh = tempfile::tempdir().unwrap();
    let error = setup::install_antigravity(fresh.path(), &source)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("manifest's checksum"), "{error}");
    assert!(!fresh.path().join("toolchain/bin/agy").exists());
}

/// OpenCode with a provider of its own written in -- a local server, say -- is a working agent
/// with nothing to sign in to, and the report must not say otherwise.
#[test]
fn opencode_with_a_local_provider_configured_counts_as_signed_in() {
    let home = tempfile::tempdir().unwrap();
    assert!(!setup::opencode_has_provider(home.path()));
    let dir = home.path().join(".config/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("opencode.json");
    std::fs::write(&config, r#"{"$schema":"https://opencode.ai/config.json"}"#).unwrap();
    assert!(!setup::opencode_has_provider(home.path()));
    std::fs::write(&config, r#"{"providers":{}}"#).unwrap();
    assert!(!setup::opencode_has_provider(home.path()));
    // The 2.x CLI writes `providers`; the documentation shows `provider`. Either is one.
    std::fs::write(
        &config,
        r#"{"providers":{"lmstudio":{"settings":{"baseURL":"http://127.0.0.1:1235/v1"}}}}"#,
    )
    .unwrap();
    assert!(setup::opencode_has_provider(home.path()));
    std::fs::write(
        &config,
        r#"{"provider":{"ollama":{"npm":"@ai-sdk/openai-compatible"}}}"#,
    )
    .unwrap();
    assert!(setup::opencode_has_provider(home.path()));
    std::fs::write(&config, "not json").unwrap();
    assert!(!setup::opencode_has_provider(home.path()));
}

#[tokio::test]
async fn the_browser_engine_is_put_under_the_toolchain_from_a_checked_release_and_found_from_there()
{
    let fixture = tempfile::tempdir().unwrap();
    let releases = servo_release(&fixture.path().join("servo"), false);
    let served = Served::new(&releases);
    let data = tempfile::tempdir().unwrap();
    // `mise run servo` leaves `current` a directory; the install makes it a link.
    std::fs::create_dir_all(data.path().join("toolchain/servo/current")).unwrap();
    setup::install_servo(data.path(), &served.url)
        .await
        .unwrap();
    let engine = data.path().join("toolchain/servo/current/orochi-servo");
    let out = Command::new(&engine).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "engine fixture"
    );
    assert!(
        data.path()
            .join("toolchain/servo/current")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // The place the broker looks is this one.
    let config = orochi::config::BrowserConfig::default();
    assert_eq!(
        orochi::browser::engine::find_servo(&config, data.path()),
        Some(engine)
    );

    let tampered = tempfile::tempdir().unwrap();
    let releases = servo_release(&tampered.path().join("servo"), true);
    let served = Served::new(&releases);
    let fresh = tempfile::tempdir().unwrap();
    let error = setup::install_servo(fresh.path(), &served.url)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    assert!(!fresh.path().join("toolchain/servo/current").exists());
}

#[test]
fn setup_installs_the_browser_engine_last_and_a_release_without_one_does_not_fail_it() {
    let fixture = tempfile::tempdir().unwrap();
    let (dist, _log) = node_dist(fixture.path(), false);
    let machine = Machine::new();

    // A release that carries no engine: the step fails, and setup goes on.
    let served = Served::new(&dist);
    let out = machine
        .orochi(&served.url)
        .args(["setup"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let progress = setup::Progress::read(&machine.data()).unwrap();
    let last = progress.steps.last().unwrap();
    assert_eq!(last.name, "Installing the browser engine");
    assert_eq!(last.state, "failed", "{last:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("the browser engine was not installed"));

    // And one that carries it puts it in.
    let releases = servo_release(&dist.join("servo"), false);
    assert!(releases.is_dir());
    let again = machine
        .orochi(&served.url)
        .args(["setup"])
        .output()
        .unwrap();
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    let progress = setup::Progress::read(&machine.data()).unwrap();
    assert_eq!(progress.steps.last().unwrap().state, "done");
    assert!(
        machine
            .data()
            .join("toolchain/servo/current/orochi-servo")
            .is_file()
    );

    // Present already: nothing is downloaded again.
    let third = machine
        .orochi(&served.url)
        .args(["setup"])
        .output()
        .unwrap();
    assert!(third.status.success());
    let progress = setup::Progress::read(&machine.data()).unwrap();
    assert_eq!(progress.steps.last().unwrap().state, "skipped");
}

#[test]
fn antigravity_upgrades_legacy_server_only_when_cli_supports_acp() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let agy = bin.join("agy");
    executable(
        &agy,
        "#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then\n  printf 'Available subcommands:\\n  acp  Start ACP server\\n'\n  exit 0\nfi\nexit 1\n",
    );

    // Default enabled legacy install switches to `agy acp`.
    let mut config = Config::default();
    config.discovery.auto_add = false;
    let mut entry = AgentConfig::preset("antigravity", Provider::GOOGLE, "agy_acp_server.par", &[]);
    entry.env.insert("PATH".into(), bin.display().to_string());
    config.agents = vec![entry];
    assert!(setup::upgrade_antigravity_acp(
        &mut config,
        Some(dir.path())
    ));
    assert_eq!(config.agents[0].command, agy.display().to_string());
    assert_eq!(config.agents[0].args, vec!["acp"]);

    // Older CLI lacking `acp` keeps the legacy standalone server fallback.
    let old_bin = dir.path().join("old-bin");
    std::fs::create_dir_all(&old_bin).unwrap();
    executable(
        &old_bin.join("agy"),
        "#!/bin/sh\nprintf 'Available subcommands:\\n  login  Sign in\\n'\nexit 0\n",
    );
    let mut old_cfg = Config::default();
    old_cfg.discovery.auto_add = false;
    let mut old_entry =
        AgentConfig::preset("antigravity", Provider::GOOGLE, "agy_acp_server.par", &[]);
    old_entry
        .env
        .insert("PATH".into(), old_bin.display().to_string());
    old_cfg.agents = vec![old_entry];
    assert!(!setup::upgrade_antigravity_acp(
        &mut old_cfg,
        Some(dir.path())
    ));
    assert_eq!(old_cfg.agents[0].command, "agy_acp_server.par");
    assert!(old_cfg.agents[0].args.is_empty());

    // Manually configured command is preserved even when `agy` supports `acp`.
    let mut custom_cfg = Config::default();
    custom_cfg.discovery.auto_add = false;
    let mut custom_entry = AgentConfig::preset(
        "antigravity",
        Provider::GOOGLE,
        "/custom/path/agy_acp_server.par",
        &[],
    );
    custom_entry
        .env
        .insert("PATH".into(), bin.display().to_string());
    custom_cfg.agents = vec![custom_entry];
    assert!(!setup::upgrade_antigravity_acp(
        &mut custom_cfg,
        Some(dir.path())
    ));
    assert_eq!(
        custom_cfg.agents[0].command,
        "/custom/path/agy_acp_server.par"
    );
}

#[test]
fn antigravity_signed_in_recognizes_login_status_without_reading_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let agy = bin.join("agy");
    executable(
        &agy,
        "#!/bin/sh\nif [ \"$1\" = \"login\" ] && [ \"$2\" = \"--status\" ]; then\n  echo \"SECRET_TOKEN_SHOULD_NOT_APPEAR\"\n  exit 0\nfi\nexit 1\n",
    );

    let mut config = Config::default();
    config.discovery.auto_add = false;
    let mut entry = AgentConfig::preset(
        "antigravity",
        Provider::GOOGLE,
        &agy.display().to_string(),
        &["acp"],
    );
    entry.env.insert("PATH".into(), bin.display().to_string());
    config.agents = vec![entry];

    let status = setup::status_with(&config, &dir.path().join("config.toml"), dir.path(), true);
    let agy_state = &status.agents[0];
    assert_eq!(agy_state.signed_in, Some(true));
    assert!(agy_state.usable);
    assert!(!setup::describe(&status).contains("SECRET_TOKEN_SHOULD_NOT_APPEAR"));

    // Non-zero exit status does not fail or leak anything; on machines without a local
    // settings.json/credentials file, signed_in will not be Some(true).
    executable(
        &agy,
        "#!/bin/sh\nif [ \"$1\" = \"login\" ] && [ \"$2\" = \"--status\" ]; then\n  echo \"SECRET_TOKEN_SHOULD_NOT_APPEAR\"\n  exit 1\nfi\nexit 1\n",
    );
    let status = setup::status_with(&config, &dir.path().join("config.toml"), dir.path(), true);
    assert!(!setup::describe(&status).contains("SECRET_TOKEN_SHOULD_NOT_APPEAR"));
    if !std::env::var_os("HOME").is_some_and(|h| {
        let home = PathBuf::from(h);
        home.join(".gemini/antigravity-cli/settings.json").is_file()
            || home
                .join(".config/gcloud/application_default_credentials.json")
                .is_file()
    }) {
        assert_ne!(status.agents[0].signed_in, Some(true));
    }
}

#[test]
fn antigravity_config_only_settings_is_not_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "{\"modelProvider\":\"gemini\"}\n").unwrap();

    let h = orochi::harness::known()
        .get("antigravity")
        .expect("antigravity harness");
    assert!(
        h.signin
            .carried
            .contains(&".gemini/antigravity-cli/settings.json".to_owned()),
        "settings.json must be marked carried so config-only files are not treated as credentials"
    );
    assert!(
        h.signin
            .files
            .contains(&".config/gcloud/application_default_credentials.json".to_owned())
            && !h
                .signin
                .carried
                .contains(&".config/gcloud/application_default_credentials.json".to_owned()),
        "ADC file must remain a credential file"
    );
}

#[test]
fn login_requests_clear_only_matching_or_older_observations_for_cli_and_acp() {
    let dir = tempfile::tempdir().unwrap();
    let store = orochi::storage::Store::open(dir.path()).unwrap();

    // Ordinary CLI agent (claude) and ACP provider (antigravity).
    store.request_login("claude").unwrap();
    store.request_login("antigravity").unwrap();
    let initial = store.login_requests().unwrap();
    let claude_t1 = *initial.get("claude").expect("claude pending");
    let agy_t1 = *initial.get("antigravity").expect("antigravity pending");

    // Stale completion timestamp must not clear either pending request.
    store.signed_in("claude", claude_t1 - 1).unwrap();
    store.signed_in("antigravity", agy_t1 - 1).unwrap();
    let after_stale = store.login_requests().unwrap();
    assert_eq!(after_stale.get("claude"), Some(&claude_t1));
    assert_eq!(after_stale.get("antigravity"), Some(&agy_t1));

    // Exact observed timestamp clears the matching request.
    store.signed_in("claude", claude_t1).unwrap();
    store.signed_in("antigravity", agy_t1).unwrap();
    let after_clear = store.login_requests().unwrap();
    assert!(!after_clear.contains_key("claude"));
    assert!(!after_clear.contains_key("antigravity"));

    // Concurrent newer request recorded after start remains after older session succeeds.
    store.request_login("claude").unwrap();
    let claude_t2 = *store.login_requests().unwrap().get("claude").unwrap();
    store.request_login("claude").unwrap();
    let claude_t3 = *store.login_requests().unwrap().get("claude").unwrap();
    assert!(claude_t3 > claude_t2);
    store.signed_in("claude", claude_t2).unwrap();
    assert_eq!(
        store.login_requests().unwrap().get("claude"),
        Some(&claude_t3)
    );
}
