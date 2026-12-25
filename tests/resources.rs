//! What is left running, whose it is and when it ends (`docs/resource-lifetime-design.md`).
#![cfg(unix)]
use orochi::{
    leftovers::{app_of, name_of, names, read_sockets},
    process::{self, Identity},
    resources::{Gate, Machine, Room, figure},
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const GB: u64 = 1 << 30;

fn until(secs: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn room_is_read_from_what_is_free_and_not_from_old_swap() {
    let room = |free_percent, swap, pressure| {
        Machine {
            total: 64 * GB,
            free_percent,
            swap: swap * GB,
            pressure,
            ..Machine::default()
        }
        .room()
    };
    assert_eq!(room(80, 0, 1), Room::Plenty);
    // Swap stays after the shortage that filled it.
    assert_eq!(room(54, 24, 1), Room::Plenty);
    // The Mac this was made for, which the system itself called normal.
    assert_eq!(room(32, 24, 1), Room::Tight);
    assert_eq!(room(32, 1, 1), Room::Plenty);
    assert_eq!(room(80, 0, 2), Room::Tight);
    assert_eq!(room(80, 0, 4), Room::Short);
    assert_eq!(room(8, 0, 1), Room::Short);
    // A machine that cannot be read is not treated as full.
    assert_eq!(Machine::default().room(), Room::Plenty);
}

#[test]
fn somebody_connected_is_told_from_its_own_connections() {
    let listening = "p10\nf3\nn127.0.0.1:8787\nTST=LISTEN\nTQR=0\n";
    let read = read_sockets(listening);
    assert_eq!((read.listening, read.visited), (vec![8787], false));
    // A browser on the page.
    let visited = format!("{listening}f4\nn127.0.0.1:8787->127.0.0.1:51000\nTST=ESTABLISHED\n");
    assert!(read_sockets(&visited).visited);
    // Its own worker asking it, and its own call to a database.
    let own = format!(
        "{visited}p11\nf5\nn127.0.0.1:51000->127.0.0.1:8787\nTST=ESTABLISHED\nf6\nn127.0.0.1:51001->127.0.0.1:5432\nTST=ESTABLISHED\n"
    );
    assert!(!read_sockets(&own).visited);
}

#[test]
fn an_app_is_the_one_a_command_named() {
    let studio = "/Applications/RobloxStudio.app/Contents/MacOS/RobloxStudio";
    assert_eq!(app_of(studio).as_deref(), Some("RobloxStudio"));
    assert_eq!(
        app_of("/Applications/A.app/Contents/Frameworks/H.app/Contents/MacOS/H"),
        None
    );
    assert_eq!(app_of("/usr/sbin/cfprefsd"), None);
    assert!(names("open -a RobloxStudio build/a.rbxl", "RobloxStudio"));
    assert!(names("open -a 'Roblox Studio'", "RobloxStudio"));
    assert!(names(
        r"open /Applications/Android\ Studio.app",
        "Android Studio"
    ));
    // Opened by the person while the agent built something.
    assert!(!names("cargo build --release", "Preview"));
    // Too short to be told from a word.
    assert!(!names("open the arcade", "Arc"));
    assert_eq!(
        name_of(&["/opt/x/bin/node".into(), "secret.js".into()]),
        "node"
    );
    assert_eq!(
        figure(
            r#""PerformanceStatistics" = {"Device Utilization %"=37,"x"=1}"#,
            "Device Utilization %"
        ),
        Some(37)
    );
}

/// A supervised "agent" that starts a server behind itself, quickly enough that following the
/// tree never sees who started it, beside one it keeps.
fn agent(dir: &Path, leads: bool) -> (Child, PathBuf) {
    let script = dir.join("agent.py");
    std::fs::write(
        &script,
        r#"
import os, subprocess, sys, time
d = sys.argv[1]
time.sleep(0.3)
kept = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
open(d + "/kept", "w").write(str(kept.pid))
if os.fork() == 0:
    os.setsid()
    p = subprocess.Popen([sys.executable, "-c", """
import socket, sys, time
s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(4)
open(sys.argv[1] + "/port", "w").write(str(s.getsockname()[1]))
held = []
while True: held.append(s.accept())
""", d], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    open(d + "/server", "w").write(str(p.pid))
    os._exit(0)
os.wait()
time.sleep(60)
"#,
    )
    .unwrap();
    let lease = dir.join("lease.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_orochi"));
    command
        .arg(process::SUPERVISE_FLAG)
        .arg(&lease)
        .arg("python3")
        .arg(&script)
        .arg(dir)
        .stdin(Stdio::null());
    if leads {
        command.process_group_of_its_own();
    }
    (command.spawn().unwrap(), lease)
}

fn pid(dir: &Path, name: &str) -> Identity {
    let path = dir.join(name);
    let mut found = None;
    assert!(until(15, || {
        found = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| s.parse().ok())
            .and_then(process::identity);
        found.is_some()
    }));
    found.unwrap()
}

fn detached(lease: &Path) -> Vec<Identity> {
    std::fs::read(lease)
        .ok()
        .and_then(|b| serde_json::from_slice::<process::Lease>(&b).ok())
        .map(|l| l.detached)
        .unwrap_or_default()
}

#[test]
fn what_an_agent_detached_is_known_and_kept_only_where_asked() {
    for keep in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (supervisor, lease) = agent(dir.path(), true);
        let _supervisor = Kill(supervisor);
        let (kept, server) = (pid(dir.path(), "kept"), pid(dir.path(), "server"));
        // The process between them ends a moment after it has written the server's number.
        assert!(until(15, || detached(&lease) == [server]));
        assert!(!detached(&lease).contains(&kept));
        // It does not hold the agent up, and what the agent still runs does.
        assert!(process::under(&lease).contains(&kept));
        assert!(!process::under(&lease).contains(&server));

        let left = process::release(&lease, keep);
        assert!(until(5, || !process::alive(kept)));
        if keep {
            assert_eq!(left, BTreeSet::from([server]));
            assert!(process::alive(server));
            process::end(&left);
        } else {
            assert!(left.is_empty());
        }
        assert!(until(5, || !process::alive(server)));
        assert!(!lease.exists());
    }
}

/// A supervisor started in somebody's process group ends the agent and nothing else in it. The
/// group here is made for the test: while this was wrong it took the shell that ran the tests.
#[test]
fn a_supervisor_leaves_the_group_it_was_started_in_alone() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().join("outer.py");
    std::fs::write(
        &outer,
        r#"
import subprocess, sys, time
d = sys.argv[1]
beside = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
open(d + "/beside", "w").write(str(beside.pid))
subprocess.run([sys.argv[2], sys.argv[3], d + "/group.json", sys.executable, "-c",
                "import time; time.sleep(1.5)"])
open(d + "/done", "w").write(str(beside.poll()))
time.sleep(60)
"#,
    )
    .unwrap();
    let _outer = Kill(
        Command::new("python3")
            .arg(&outer)
            .arg(dir.path())
            .arg(env!("CARGO_BIN_EXE_orochi"))
            .arg(process::SUPERVISE_FLAG)
            .stdin(Stdio::null())
            .process_group_of_its_own()
            .spawn()
            .unwrap(),
    );
    let beside = pid(dir.path(), "beside");
    let done = dir.path().join("done");
    let ended = until(20, || done.exists());
    let alive = process::alive(beside);
    process::end(&BTreeSet::from([beside]));
    assert!(ended && alive, "the agent's end took what ran beside it");
}

/// Runs the process that keeps time over one left server, with the store saying `sql`.
fn kept(
    sql: &str,
    visit: bool,
    secs: u64,
) -> (
    tempfile::TempDir,
    Kill,
    Identity,
    Option<std::net::TcpStream>,
) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let store = orochi::activity::Activity::open(data, 0).unwrap();
    store.project("proj", data).unwrap();
    let thread = store
        .create_thread(
            "proj",
            data,
            None,
            "repo",
            orochi::activity::Origin::Console,
            &Default::default(),
            "ask",
        )
        .unwrap();
    store
        .connection()
        .execute_batch(&sql.replace("$T", &thread))
        .unwrap();
    let server = Command::new("python3")
        .args([
            "-c",
            "import socket,sys\ns=socket.socket();s.bind(('127.0.0.1',0));s.listen(4)\nopen(sys.argv[1],'w').write(str(s.getsockname()[1]))\nh=[]\nwhile True: h.append(s.accept())",
        ])
        .arg(data.join("port"))
        .stdin(Stdio::null())
        .process_group_of_its_own()
        .spawn()
        .unwrap();
    let id = process::identity(server.id() as i32).unwrap();
    let mut port = 0u16;
    assert!(until(10, || {
        port = std::fs::read_to_string(data.join("port"))
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        port != 0
    }));
    let visitor = visit.then(|| std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
    std::fs::create_dir_all(data.join("left")).unwrap();
    std::fs::write(
        data.join("left/one.json"),
        serde_json::json!({"kind": "process", "thread": thread, "name": "python3", "used": 0,
            "members": [id], "ports": [port]})
        .to_string(),
    )
    .unwrap();
    let keeper = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg(orochi::leftovers::FLAG)
        .arg(data)
        .args([secs.to_string(), secs.to_string()])
        .env("OROCHI_MEMORY_ROOM", "plenty")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    std::mem::forget(server);
    (dir, Kill(keeper), id, visitor)
}

trait OwnGroup {
    fn process_group_of_its_own(&mut self) -> &mut Self;
}
impl OwnGroup for Command {
    fn process_group_of_its_own(&mut self) -> &mut Self {
        std::os::unix::process::CommandExt::process_group(self, 0)
    }
}

fn gone(id: Identity) -> bool {
    // The test is its parent, so it stays a zombie until waited for.
    unsafe {
        libc::waitpid(id.pid, std::ptr::null_mut(), libc::WNOHANG) != 0 || !process::alive(id)
    }
}

const QUIET: &str = "INSERT INTO turns(id,thread_id,ordinal,state,source,created_at,ended_at) VALUES('t','$T',1,'completed','desktop',1,1);";
const BUSY: &str = "INSERT INTO turns(id,thread_id,ordinal,state,source,created_at) VALUES('t','$T',1,'running','desktop',1);";

#[test]
fn a_server_nobody_uses_is_ended_and_its_conversation_can_be_told() {
    let (dir, mut keeper, id, _) = kept(QUIET, false, 60);
    assert!(until(20, || gone(id)));
    // With nothing left to wait for, it leaves.
    assert!(until(10, || keeper.0.try_wait().unwrap().is_some()));
    let left: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("left/one.json")).unwrap()).unwrap();
    assert!(left["ended"].as_i64().is_some_and(|at| at > 0));
}

#[test]
fn a_server_is_kept_while_it_is_used_or_its_conversation_works() {
    let in_use = kept(QUIET, true, 60);
    let working = kept(BUSY, false, 60);
    let for_good = kept(QUIET, false, 0);
    std::thread::sleep(Duration::from_secs(6));
    for (_, _, id, _) in [&in_use, &working, &for_good] {
        assert!(process::alive(*id) && !gone(*id));
        process::end(&BTreeSet::from([*id]));
    }
}

#[test]
fn a_deleted_conversation_ends_what_it_left_at_once() {
    let (dir, _keeper, id, _visitor) = kept("DELETE FROM threads WHERE id='$T';", true, 3600);
    assert!(until(20, || gone(id)));
    assert!(until(5, || !dir.path().join("left/one.json").exists()));
}

#[test]
fn an_agent_and_what_it_starts_give_way_to_the_persons_programs() {
    let dir = tempfile::tempdir().unwrap();
    let said = dir.path().join("nice");
    let code = format!(
        "import subprocess, sys; subprocess.run([sys.executable, '-c', \
         'import os; open({:?}, \"w\").write(str(os.nice(0)))'])",
        said.display().to_string()
    );
    let status = Command::new(env!("CARGO_BIN_EXE_orochi"))
        .arg(process::SUPERVISE_FLAG)
        .arg(dir.path().join("give-way.json"))
        .args(["python3", "-c", &code])
        .process_group_of_its_own()
        .status()
        .unwrap();
    assert!(status.success());
    let mine = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let its: i32 = std::fs::read_to_string(said).unwrap().parse().unwrap();
    assert_eq!(its, (mine + 10).min(19));
}

/// An update used to leave the old server, and all it held, up for as long as it was asked.
#[test]
fn a_decision_server_ends_once_its_program_is_replaced_and_nothing_asks() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("orochi");
    std::fs::copy(env!("CARGO_BIN_EXE_orochi"), &program).unwrap();
    let server = dir.path().join("server.py");
    std::fs::write(
        &server,
        "#!/usr/bin/env python3\nimport time\ntime.sleep(60)\n",
    )
    .unwrap();
    std::fs::set_permissions(&server, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let data = dir.path().join("models");
    std::fs::create_dir(&data).unwrap();
    let used = std::fs::File::create(data.join("used")).unwrap();
    let ago = |secs| std::time::SystemTime::now() - Duration::from_secs(secs);
    used.set_modified(ago(100)).unwrap();
    let mut serving = Kill(
        Command::new(&program)
            .env("OROCHI_MEMORY_ROOM", "plenty")
            .arg(orochi::decision::local::SERVE_FLAG)
            .arg(&data)
            .args(["1800", "lev", "1"])
            .arg(&server)
            .arg(dir.path().join("model.gguf"))
            .process_group_of_its_own()
            .spawn()
            .unwrap(),
    );
    assert!(until(10, || data.join("server.json").exists()));
    std::thread::sleep(Duration::from_secs(6));
    assert!(serving.0.try_wait().unwrap().is_none(), "ended unreplaced");
    used.set_modified(ago(0)).unwrap();
    let next = dir.path().join("next");
    std::fs::copy(env!("CARGO_BIN_EXE_orochi"), &next).unwrap();
    // A copy keeps the time of what it was made from, which an update does not have.
    std::fs::File::options()
        .write(true)
        .open(&next)
        .unwrap()
        .set_modified(ago(0))
        .unwrap();
    std::fs::rename(&next, &program).unwrap();
    std::thread::sleep(Duration::from_secs(6));
    assert!(serving.0.try_wait().unwrap().is_none(), "ended while asked");
    used.set_modified(ago(100)).unwrap();
    assert!(until(10, || serving.0.try_wait().unwrap().is_some()));
    assert!(!data.join("server.json").exists());
}

#[tokio::test]
async fn a_check_gives_way_to_the_persons_programs() {
    let dir = tempfile::tempdir().unwrap();
    let config: orochi::config::EvaluatorConfig = toml::from_str(
        r#"
[[checks]]
name = "nice"
command = "python3"
args = ["-c", "import os; open('nice', 'w').write(str(os.nice(0)))"]
"#,
    )
    .unwrap();
    let results = orochi::evaluator::evaluate(&config, dir.path()).await;
    assert!(results.iter().all(|r| r.passed), "{results:?}");
    let mine = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let its = std::fs::read_to_string(dir.path().join("nice")).unwrap();
    assert_eq!(its.parse::<i32>().unwrap(), (mine + 10).min(19));
}

fn mac(free_percent: u64) -> Machine {
    Machine {
        total: 64 * GB,
        free_percent,
        pressure: 1,
        ..Default::default()
    }
}
const LIMIT: Duration = Duration::from_secs(600);

#[test]
fn another_agent_waits_for_memory_and_never_for_ever() {
    // What the person asked for starts while there is any; a helper leaves some over.
    let free =
        |percent, person| Gate::default().enter("a", person, LIMIT, mac(percent), 9, 1_000_000);
    assert!(free(50, true) && free(50, false));
    assert!(free(15, true) && !free(15, false));
    assert!(!free(8, true) && !free(8, false));
    // Swap stays in use after a shortage is over.
    let swapped = Machine {
        swap: 30 * GB,
        ..mac(28)
    };
    assert!(Gate::default().enter("a", false, LIMIT, swapped, 9, 1_000_000));
    // With nobody whose end would give any back, and for the one its helper is waited for by.
    assert!(Gate::default().enter("a", true, LIMIT, mac(2), 0, 1_000_000));
    assert!(!Gate::default().enter("a", true, LIMIT, mac(2), 1, 1_000_000));
    assert!(Gate::default().enter("a", false, LIMIT, mac(2), 1, 1_000_000));
    // A machine nobody can read holds nobody.
    assert!(Gate::default().enter("a", false, LIMIT, Machine::default(), 9, 1_000_000));

    // Two whose time is up are not let in together.
    let mut gate = Gate::default();
    let mut let_in = vec![];
    for second in 0..1_300 {
        for id in ["one", "two"] {
            if !let_in.iter().any(|(who, _)| *who == id)
                && gate.enter(id, false, LIMIT, mac(2), 9, 1_000_000 + second * 1000)
            {
                let_in.push((id, second));
            }
        }
    }
    assert_eq!(let_in, [("one", 600), ("two", 660)]);
}

#[test]
fn a_burst_is_counted_before_the_machine_shows_it_and_the_person_goes_first() {
    // 30 % of 64 GB leaves room for ten more above the fifth kept free, not for thirty.
    let mut gate = Gate::default();
    let started = (0..30)
        .filter(|n| gate.enter(&n.to_string(), false, LIMIT, mac(30), 0, 1_000_000 + n))
        .count();
    assert!((8..=12).contains(&started), "{started}");
    // Those still wait, in their order, and the person's comes before them.
    let now = 1_001_000;
    assert!(!gate.enter("person", true, LIMIT, mac(5), 9, now));
    assert!(!gate.enter("29", false, LIMIT, mac(90), 9, now));
    assert!(gate.enter("person", true, LIMIT, mac(90), 9, now + 1));
    // One that stopped asking holds nobody up.
    assert!(gate.enter("late", false, LIMIT, mac(90), 9, now + 6_000));
    assert!(gate.waiting.is_empty());
}

/// A conversation made into JSON is such a buffer, and the window makes one at every read.
#[test]
fn a_large_buffer_that_grew_gives_its_memory_back_when_dropped() {
    let held = || process::memory(std::process::id() as i32) >> 20;
    let before = held();
    for _ in 0..20 {
        let mut buffer: Vec<u8> = Vec::new();
        for byte in 0..8_000_000u32 {
            buffer.push(byte as u8);
        }
        std::hint::black_box(&buffer);
    }
    assert!(held() < before + 40, "{} MB more", held() - before);
}
