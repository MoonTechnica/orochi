//! Agent process supervision that survives a forced Orochi exit.
//!
//! ACP agents are launched through `orochi --internal-supervise <lease> <command>...`.
//! The supervisor leads the agent's process group, keeps a durable lease listing the agent
//! and every descendant it has observed (including ones that left the group), and
//! terminates them when its owner disappears. Leases left behind when the supervisor was
//! killed as well are reaped by the next Orochi invocation. Every process is identified by
//! (pid, start time), so a recycled PID is never signalled.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::OnceLock,
    time::{Duration, Instant},
};

pub const SUPERVISE_FLAG: &str = "--internal-supervise";
const GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Identity {
    pub pid: i32,
    pub start: u64,
}

#[derive(Debug, Clone, Copy)]
struct Proc {
    id: Identity,
    ppid: i32,
    pgid: i32,
    tty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lease {
    pub owner: Identity,
    pub supervisor: Identity,
    pub agent: Option<Identity>,
    pub descendants: Vec<Identity>,
    /// Those of `descendants` whose parents no longer lead to the agent: a server started with
    /// `nohup … &`. Known only while the agent lives, since its end orphans the rest too.
    #[serde(default)]
    pub detached: Vec<Identity>,
    /// The conversation the agent works in.
    #[serde(default)]
    pub thread: Option<String>,
}

#[cfg(target_os = "macos")]
fn info(pid: i32) -> Option<Proc> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (read == size).then(|| Proc {
        id: Identity {
            pid,
            start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        },
        ppid: info.pbi_ppid as i32,
        pgid: info.pbi_pgid as i32,
        tty: info.e_tdev != 0 && info.e_tdev != u32::MAX,
    })
}

#[cfg(target_os = "macos")]
fn pids() -> Vec<i32> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return vec![];
    }
    let mut buffer = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (buffer.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    let count = unsafe { libc::proc_listallpids(buffer.as_mut_ptr().cast(), bytes) };
    buffer.truncate(count.max(0) as usize);
    buffer
}

#[cfg(target_os = "linux")]
fn info(pid: i32) -> Option<Proc> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and parentheses; fields resume after the last ')'.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    Some(Proc {
        id: Identity {
            pid,
            start: fields.get(19)?.parse().ok()?,
        },
        ppid: fields.get(1)?.parse().ok()?,
        pgid: fields.get(2)?.parse().ok()?,
        tty: fields.get(4)?.parse::<i64>().ok()? != 0,
    })
}

#[cfg(target_os = "linux")]
fn pids() -> Vec<i32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn info(_: i32) -> Option<Proc> {
    None
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn pids() -> Vec<i32> {
    vec![]
}

/// The arguments and the environment a process was started with, where the system shows them:
/// only this user's processes, and on macOS no environment of its own protected programs.
#[cfg(target_os = "macos")]
fn words(pid: i32) -> Option<(Vec<String>, Vec<String>)> {
    let mut size: libc::size_t = 0;
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let read = |buffer: *mut libc::c_void, size: &mut libc::size_t, name: &mut [i32; 3]| unsafe {
        libc::sysctl(name.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0) == 0
    };
    if !read(std::ptr::null_mut(), &mut size, &mut name) || size < 4 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    if !read(buffer.as_mut_ptr().cast(), &mut size, &mut name) || size < 4 {
        return None;
    }
    buffer.truncate(size);
    let count = i32::from_ne_bytes(buffer[..4].try_into().ok()?).max(0) as usize;
    // The program's path, padding, then the arguments and the environment, each ended by a nul.
    let rest = &buffer[4..];
    let path = rest.iter().position(|b| *b == 0)?;
    let first = path + rest[path..].iter().position(|b| *b != 0)?;
    let mut strings = rest[first..]
        .split(|b| *b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned());
    let args = strings.by_ref().take(count).collect();
    Some((args, strings.take_while(|s| !s.is_empty()).collect()))
}

#[cfg(target_os = "linux")]
fn words(pid: i32) -> Option<(Vec<String>, Vec<String>)> {
    let read = |name: &str| -> Option<Vec<String>> {
        Some(
            std::fs::read(format!("/proc/{pid}/{name}"))
                .ok()?
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect(),
        )
    };
    Some((read("cmdline")?, read("environ").unwrap_or_default()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn words(_: i32) -> Option<(Vec<String>, Vec<String>)> {
    None
}

/// The arguments a running process was started with.
pub fn arguments(id: Identity) -> Vec<String> {
    alive(id)
        .then(|| words(id.pid))
        .flatten()
        .map(|(args, _)| args)
        .unwrap_or_default()
}

/// What the process holds that nothing else could use, in bytes: the figure Activity Monitor
/// shows on macOS, resident memory on Linux.
#[cfg(target_os = "macos")]
pub fn memory(pid: i32) -> u64 {
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&raw mut usage).cast()) };
    if read == 0 {
        usage.ri_phys_footprint
    } else {
        0
    }
}
#[cfg(target_os = "linux")]
pub fn memory(pid: i32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/statm"))
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| {
            pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64
        })
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn memory(_: i32) -> u64 {
    0
}

/// The processor time a process has used, in microseconds.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn worked(pid: i32) -> u64 {
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&raw mut usage).cast()) };
    if read != 0 {
        return 0;
    }
    // In ticks of the machine's clock, 24 MHz on Apple silicon.
    let mut base = libc::mach_timebase_info { numer: 1, denom: 1 };
    unsafe { libc::mach_timebase_info(&mut base) };
    let ticks = u128::from(usage.ri_user_time + usage.ri_system_time);
    (ticks * u128::from(base.numer) / u128::from(base.denom.max(1)) / 1000) as u64
}
#[cfg(target_os = "linux")]
pub fn worked(pid: i32) -> u64 {
    let ticks = || -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
        Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
    };
    let second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    ticks().unwrap_or(0) * 1_000_000 / second
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn worked(_: i32) -> u64 {
    0
}

pub fn identity(pid: i32) -> Option<Identity> {
    info(pid).map(|p| p.id)
}
pub fn alive(id: Identity) -> bool {
    identity(id.pid) == Some(id)
}

/// This process as an owner records itself: a pid plus the start time that tells a reused pid
/// apart. Stored by the mailbox for a peer and by the activity store for a host.
pub fn owner_identity() -> anyhow::Result<(i64, i64)> {
    use anyhow::Context;
    let me = identity(std::process::id() as i32).context("cannot identify this process")?;
    Ok((i64::from(me.pid), me.start as i64))
}

/// Whether the process that recorded `(pid, start)` is still the one running under that pid.
pub fn owner_alive(pid: i64, start: i64) -> bool {
    alive(Identity {
        pid: pid as i32,
        start: start as u64,
    })
}

fn snapshot() -> Vec<Proc> {
    pids().into_iter().filter_map(info).collect()
}

/// Current descendants of `root` plus members of process group `group`.
fn family(processes: &[Proc], roots: &[i32], group: Option<i32>) -> BTreeSet<Identity> {
    let mut children: BTreeMap<i32, Vec<&Proc>> = BTreeMap::new();
    for p in processes {
        children.entry(p.ppid).or_default().push(p);
    }
    let mut found = BTreeSet::new();
    let mut queue: Vec<i32> = roots.to_vec();
    while let Some(pid) = queue.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if found.insert(child.id) {
                queue.push(child.id.pid);
            }
        }
    }
    if let Some(group) = group {
        found.extend(processes.iter().filter(|p| p.pgid == group).map(|p| p.id));
    }
    found
}

/// `roots` that still run and everything below them.
pub fn with_children(roots: &BTreeSet<Identity>) -> BTreeSet<Identity> {
    let mut found: BTreeSet<Identity> = roots.iter().copied().filter(|id| alive(*id)).collect();
    let pids: Vec<i32> = found.iter().map(|id| id.pid).collect();
    if !pids.is_empty() {
        found.extend(family(&snapshot(), &pids, None));
    }
    found
}

/// Whether any of them has a terminal, which is somebody's window.
pub fn on_a_terminal(ids: &BTreeSet<Identity>) -> bool {
    ids.iter().any(|id| info(id.pid).is_some_and(|p| p.tty))
}

/// This user's programs that no process of this user started, with their path and start: on
/// macOS that is every app opened from Finder, the Dock or `open`.
pub fn unparented() -> Vec<(Identity, String)> {
    snapshot()
        .into_iter()
        .filter(|p| p.ppid == 1)
        .filter_map(|p| Some((p.id, words(p.id.pid)?.0.into_iter().next()?)))
        .collect()
}

/// Running programs whose arguments name both.
pub fn named(program: &str, about: &str) -> BTreeSet<Identity> {
    snapshot()
        .into_iter()
        .map(|p| p.id)
        .filter(|id| {
            words(id.pid).is_some_and(|(args, _)| {
                let line = args.join(" ");
                line.contains(program) && line.contains(about)
            })
        })
        .collect()
}

/// Ends them as an agent's own are: asked first, then not asked.
pub fn end(targets: &BTreeSet<Identity>) -> usize {
    terminate(targets)
}

fn signal(targets: &BTreeSet<Identity>, signal: libc::c_int) {
    let me = std::process::id() as i32;
    for id in targets.iter().filter(|id| id.pid != me && alive(**id)) {
        unsafe {
            libc::kill(id.pid, signal);
        }
    }
}

/// SIGTERM, bounded grace, then SIGKILL. Returns how many identities were still running.
fn terminate(targets: &BTreeSet<Identity>) -> usize {
    let me = std::process::id() as i32;
    let running = targets
        .iter()
        .filter(|id| id.pid != me && alive(**id))
        .count();
    if running == 0 {
        return 0;
    }
    signal(targets, libc::SIGTERM);
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline && targets.iter().any(|id| id.pid != me && alive(*id)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    signal(targets, libc::SIGKILL);
    running
}

fn write(path: &Path, lease: &Lease) {
    let Some(parent) = path.parent() else { return };
    // Atomic replacement: a reader sees the previous or the new complete lease.
    if let Ok(mut temp) = tempfile::NamedTempFile::new_in(parent)
        && serde_json::to_writer(&mut temp, lease).is_ok()
    {
        let _ = temp.persist(path);
    }
}

fn read(path: &Path) -> Option<Lease> {
    if path.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Lets this process and everything it starts open as many files as the system allows a
/// process. A program opened from Finder is given 256 (`launchctl limit maxfiles`), a shell
/// thousands: a project's tests that passed in the agent's own shell failed in Orochi's check
/// with nine tests out of files (measured 2027-01-02, 7 of 35 failing at 256 and none at 4,096),
/// and the turn was recorded as failed.
pub fn open_files() {
    #[cfg(unix)]
    // SAFETY: two system calls on this process's own limit, before anything else runs.
    unsafe {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return;
        }
        // macOS refuses more than OPEN_MAX where the hard limit is unlimited.
        let most: libc::rlim_t = if cfg!(target_os = "macos") {
            10_240
        } else {
            65_536
        };
        let wanted = most.min(limit.rlim_max);
        if limit.rlim_cur < wanted {
            limit.rlim_cur = wanted;
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

/// Has `command` and all it starts give way to the programs a person is using. Agents build and
/// test on every core: with 36 busy processes a few milliseconds of another program's work took
/// up to 117 ms at the same priority and up to 20 ms at this one, against 18 ms on a quiet Mac
/// (measured 2026-12-24). With nothing else to run, they are as fast as before.
pub fn give_way(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `nice` is one system call, which allocates nothing and takes no lock.
    unsafe {
        command.pre_exec(|| {
            libc::nice(10);
            Ok(())
        });
    }
}

/// Entry point for `orochi --internal-supervise <lease> <command> [args...]`.
pub fn supervise(args: &[OsString]) -> ExitCode {
    let [lease_path, command, rest @ ..] = args else {
        eprintln!("orochi: invalid supervisor arguments");
        return ExitCode::from(2);
    };
    let lease_path = PathBuf::from(lease_path);
    let me = std::process::id() as i32;
    let owner_pid = unsafe { libc::getppid() };
    let (Some(owner), Some(supervisor)) = (identity(owner_pid), identity(me)) else {
        eprintln!("orochi: cannot identify supervised processes");
        return ExitCode::from(2);
    };
    // Only a group this process leads is the agent's. One it was merely started in holds whatever
    // else its caller runs, and all of that would be ended with the agent.
    let group = Some(unsafe { libc::getpgrp() }).filter(|group| *group == me);
    let mut lease = Lease {
        owner,
        supervisor,
        agent: None,
        descendants: vec![],
        detached: vec![],
        thread: std::env::var(THREAD).ok().filter(|t| !t.is_empty()),
    };
    let mark = lease_path
        .file_stem()
        .map(|id| format!("{LEASE}={}", id.to_string_lossy()));
    // Record the lease before the agent exists, so no agent can outlive an unrecorded owner.
    write(&lease_path, &lease);
    let mut launch = std::process::Command::new(command);
    launch.args(rest).env_remove(LAUNCH_DIR);
    give_way(&mut launch);
    if let Some(id) = lease_path.file_stem() {
        launch.env(LEASE, id);
    }
    // An agent asked a question of its own (an adviser, a check) is started in the empty
    // folder its session is in: some keep state wherever they are started, and that must
    // not be the folder Orochi happened to be run from.
    if let Some(dir) = std::env::var_os(LAUNCH_DIR).filter(|dir| Path::new(dir).is_dir()) {
        launch.current_dir(dir);
    }
    let mut child = match launch.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "orochi: failed to spawn {}: {error}",
                command.to_string_lossy()
            );
            let _ = std::fs::remove_file(&lease_path);
            return ExitCode::from(127);
        }
    };
    let agent_pid = child.id() as i32;
    lease.agent = identity(agent_pid);
    write(&lease_path, &lease);
    let mut tracked: BTreeSet<Identity> = lease.agent.into_iter().collect();
    // Nothing that ran before the agent can be its own. A process is looked at twice, since one
    // caught between fork and exec still reads as its parent.
    let mut known: BTreeSet<Identity> = snapshot().iter().map(|p| p.id).collect();
    let mut fresh: BTreeSet<Identity> = BTreeSet::new();
    let mut shared: BTreeSet<Identity> = BTreeSet::new();
    let mut look = |processes: &[Proc]| -> (BTreeSet<Identity>, BTreeSet<Identity>) {
        let now: BTreeSet<Identity> = processes.iter().map(|p| p.id).collect();
        let new: BTreeSet<Identity> = now.difference(&known).copied().collect();
        let mut found = BTreeSet::new();
        for id in new.union(&fresh) {
            let Some((args, env)) = words(id.pid) else {
                continue;
            };
            if args
                .get(1)
                .is_some_and(|flag| SHARED.contains(&flag.as_str()))
            {
                shared.insert(*id);
            } else if env.iter().any(|e| Some(e) == mark.as_ref()) {
                found.insert(*id);
            }
        }
        known = now;
        fresh = new;
        let roots: Vec<i32> = shared.iter().map(|id| id.pid).collect();
        let mut theirs = family(processes, &roots, None);
        theirs.extend(shared.iter().copied());
        (found, theirs)
    };
    let mut refreshed = Instant::now();
    let code = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status.code().unwrap_or_else(|| {
                128 + std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0)
            });
        }
        if unsafe { libc::getppid() } != owner_pid {
            // Owner exited without stopping us (for example SIGKILL): stop the agent tree.
            unsafe {
                libc::signal(libc::SIGTERM, libc::SIG_IGN);
            }
            let processes = snapshot();
            let (marked, shared) = look(&processes);
            tracked.extend(marked);
            tracked.extend(family(&processes, &[agent_pid, me], group));
            tracked.retain(|id| !shared.contains(id));
            terminate(&with_children(&tracked));
            let _ = child.try_wait();
            let _ = std::fs::remove_file(&lease_path);
            return ExitCode::from(1);
        }
        if refreshed.elapsed() >= Duration::from_millis(500) {
            refreshed = Instant::now();
            tracked.retain(|id| alive(*id));
            let processes = snapshot();
            let attached = family(&processes, &[agent_pid, me], group);
            let (marked, shared) = look(&processes);
            tracked.extend(marked);
            tracked.extend(attached.iter().copied());
            tracked.retain(|id| !shared.contains(id));
            tracked.remove(&supervisor);
            let detached: Vec<_> = tracked
                .iter()
                .copied()
                .filter(|id| Some(*id) != lease.agent && !attached.contains(id))
                .collect();
            let descendants: Vec<_> = tracked
                .iter()
                .copied()
                .filter(|id| Some(*id) != lease.agent)
                .collect();
            if descendants != lease.descendants || detached != lease.detached {
                lease.descendants = descendants;
                lease.detached = detached;
                write(&lease_path, &lease);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // The agent exited on its own; do not leave its background descendants running. What it had
    // detached is for whoever holds the lease to decide (`release`).
    tracked.extend(family(&snapshot(), &[me], group));
    tracked.remove(&supervisor);
    tracked.retain(|id| !lease.detached.contains(id));
    terminate(&tracked);
    if !lease.detached.iter().any(|id| alive(*id)) {
        let _ = std::fs::remove_file(&lease_path);
    }
    ExitCode::from(code.clamp(0, 255) as u8)
}

struct Supervision {
    executable: PathBuf,
    leases: PathBuf,
}
static SUPERVISION: OnceLock<Supervision> = OnceLock::new();

/// Enable supervised launches for this process (the Orochi binary only).
pub fn enable(executable: PathBuf, leases: PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(&leases)?;
    let _ = SUPERVISION.set(Supervision { executable, leases });
    Ok(())
}

/// Names the folder a supervised agent is started in, where it is not the caller's own.
pub const LAUNCH_DIR: &str = "OROCHI_LAUNCH_DIR";

/// Orochi's own processes that serve the whole machine. One may be started from below an agent
/// (its browser tools start the browser), and it is not the agent's to take along.
const SHARED: [&str; 4] = [
    "--internal-browser",
    "--internal-decision-server",
    "--internal-keeper",
    "--internal-leftovers",
];

/// Carried by everything started below a supervised agent: the lease it belongs to.
pub const LEASE: &str = "OROCHI_LEASE";
/// Tells the supervisor which conversation the agent works in.
pub const THREAD: &str = "OROCHI_THREAD";

/// Wrap an agent command when supervision is enabled. Returns the lease to release on stop.
pub fn wrap(command: &mut String, args: &mut Vec<String>) -> Option<PathBuf> {
    let supervision = SUPERVISION.get()?;
    let lease = supervision
        .leases
        .join(format!("{}.json", uuid::Uuid::new_v4()));
    let mut wrapped = vec![
        SUPERVISE_FLAG.to_owned(),
        lease.to_string_lossy().into_owned(),
        std::mem::take(command),
    ];
    wrapped.append(args);
    *args = wrapped;
    *command = supervision.executable.to_string_lossy().into_owned();
    Some(lease)
}

/// What runs under a supervised agent now. What it detached is not under it any more.
pub fn under(lease: &Path) -> BTreeSet<Identity> {
    let Some(agent) = read(lease).and_then(|lease| lease.agent) else {
        return BTreeSet::new();
    };
    family(&snapshot(), &[agent.pid], None)
}

/// The agent a lease was written for.
pub fn leases_agent(lease: &Path) -> Option<Identity> {
    read(lease).and_then(|lease| lease.agent)
}

/// The leases of agents that run now, with their names.
pub fn leases(dir: &Path) -> Vec<(String, Lease)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?.to_owned();
            read(&path).map(|lease| (id, lease))
        })
        .filter(|(_, lease)| alive(lease.owner))
        .collect()
}

/// What still runs with an agent's mark, but for the agent and Orochi's own shared servers.
fn carrying(lease: &str, agent: Option<Identity>) -> BTreeSet<Identity> {
    let Some(agent) = agent.filter(|_| !lease.is_empty()) else {
        return BTreeSet::new();
    };
    let mark = format!("{LEASE}={lease}");
    let processes = snapshot();
    let mut found = BTreeSet::new();
    let mut shared = Vec::new();
    for id in processes.iter().map(|p| p.id) {
        // Nothing older than the agent is its own, and most of a machine's processes are.
        if id == agent || id.start < agent.start {
            continue;
        }
        let Some((args, _)) = words(id.pid).filter(|(_, env)| env.contains(&mark)) else {
            continue;
        };
        if args
            .get(1)
            .is_some_and(|flag| SHARED.contains(&flag.as_str()))
        {
            shared.push(id.pid);
        } else {
            found.insert(id);
        }
    }
    let theirs = family(&processes, &shared, None);
    found.retain(|id| !theirs.contains(id));
    found
}

/// Called after the ACP connection (and with it the agent's process group) was dropped. With
/// `keep`, what the agent had detached goes on and is returned.
pub fn release(lease: &Path, keep: bool) -> BTreeSet<Identity> {
    let mut left = BTreeSet::new();
    let id = lease
        .file_stem()
        .map(|id| id.to_string_lossy().into_owned());
    if let Some(mut lease) = read(lease) {
        // The supervisor looks twice a second, so what was detached at the very end is found here.
        let attached: BTreeSet<Identity> = lease.descendants.iter().copied().collect();
        for late in carrying(id.as_deref().unwrap_or_default(), lease.agent) {
            if !attached.contains(&late) && !lease.detached.contains(&late) {
                lease.detached.push(late);
            }
        }
        if keep {
            left = with_children(&lease.detached.iter().copied().collect());
        }
        let targets = lease
            .descendants
            .iter()
            .chain(lease.detached.iter())
            .chain(lease.agent.iter())
            .chain(std::iter::once(&lease.supervisor))
            .copied()
            .filter(|id| !left.contains(id))
            .collect();
        signal(&targets, libc::SIGKILL);
    }
    let _ = std::fs::remove_file(lease);
    left
}

/// Terminate processes recorded by Orochi runs that no longer exist. Returns the number of
/// processes that were still running.
pub fn reap(leases: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(leases) else {
        return 0;
    };
    let mut reaped = 0;
    let mut processes = None;
    for entry in entries.flatten().take(4096) {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(lease) = read(&path) else {
            // Leases are replaced atomically, so an unreadable one is not in progress.
            let _ = std::fs::remove_file(&path);
            continue;
        };
        if alive(lease.owner) {
            continue;
        }
        let mut targets: BTreeSet<Identity> = lease
            .descendants
            .iter()
            .chain(lease.agent.iter())
            .copied()
            .collect();
        let processes = processes.get_or_insert_with(snapshot);
        let mut roots: Vec<i32> = targets
            .iter()
            .filter(|id| alive(**id))
            .map(|id| id.pid)
            .collect();
        let group = alive(lease.supervisor).then_some(lease.supervisor.pid);
        if let Some(group) = group {
            roots.push(group);
            targets.insert(lease.supervisor);
        }
        // Only verified live members contribute their current descendants.
        targets.extend(family(processes, &roots, group));
        reaped += terminate(&targets);
        let _ = std::fs::remove_file(&path);
    }
    reaped
}
