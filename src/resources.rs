//! What this machine has left and what Orochi holds of it (`docs/resource-lifetime-design.md`).
use crate::config::Config;
#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, bail};
use serde::Serialize;
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The program file this process was started from. An update puts another in its place, and
/// what stays keeps the old behaviour: on macOS a host also loses the app's permission to read
/// the project's folder, so every agent it starts fails there (measured 2026-12-23), and a
/// decision model went on holding the 8.6 GB its next version had stopped asking for.
#[derive(Clone)]
pub struct Program {
    pub path: std::path::PathBuf,
    built: (std::time::SystemTime, u64),
}
impl Program {
    pub fn running() -> Option<Self> {
        let path = std::env::current_exe().ok()?;
        let built = Self::stamp(&path)?;
        Some(Self { path, built })
    }
    fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }
    /// A path with nothing at it is an update half way through.
    pub fn replaced(&self) -> bool {
        Self::stamp(&self.path).is_some_and(|now| now != self.built)
    }
}

/// How much memory there is to spare. It shortens how long things nobody uses are kept, and
/// never decides who may be ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Room {
    Plenty,
    Tight,
    Short,
}

/// The machine's memory: how much of it could be given out, and what was moved to disk.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Machine {
    pub total: u64,
    pub free_percent: u64,
    pub swap: u64,
    /// The system's own word for it (macOS): 1 normal, 2 warning, 4 critical.
    pub pressure: u32,
    /// Work waiting for the processor over the last minute, as a share of what it can do.
    pub load_percent: u64,
    /// How busy the graphics processor is, and the memory it holds of the machine's (macOS).
    pub gpu_percent: Option<u64>,
    pub gpu_bytes: Option<u64>,
}

#[cfg(unix)]
fn load_percent() -> u64 {
    let mut load = [0f64; 1];
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    if unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } != 1 {
        return 0;
    }
    (load[0] * 100.0 / cores as f64) as u64
}

/// The figures `ioreg` prints for the graphics processor. It starts a program, so it is read
/// for somebody looking and never on the way of a turn.
#[cfg(target_os = "macos")]
fn graphics(machine: &mut Machine) {
    let Ok(output) = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-r", "-d", "1", "-w0", "-c", "IOAccelerator"])
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    machine.gpu_percent = figure(&text, "Device Utilization %");
    machine.gpu_bytes = figure(&text, "In use system memory");
}

/// `"<name>"=<number>` in a property list as `ioreg` writes one.
pub fn figure(text: &str, name: &str) -> Option<u64> {
    let rest = text.split_once(&format!("\"{name}\"="))?.1;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..digits].parse().ok()
}

impl Machine {
    /// Measured 2026-12-24 on a Mac that had become hard to use: 22 to 32 % free, 24 GB of swap
    /// on 64 GB of memory, and the system still calling its pressure normal. So its word alone
    /// is not waited for. Swap stays in use long after the shortage, so it does not count alone.
    pub fn room(&self) -> Room {
        let swapping = self.swap > self.total / 4;
        if self.total == 0 {
            Room::Plenty
        } else if self.pressure >= 4 || self.free_percent < 12 {
            Room::Short
        } else if self.pressure >= 2
            || self.free_percent < 20
            || (swapping && self.free_percent < 35)
        {
            Room::Tight
        } else {
            Room::Plenty
        }
    }
}

#[cfg(target_os = "macos")]
fn sysctl<T: Default>(name: &std::ffi::CStr) -> Option<T> {
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>();
    let read = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (read == 0 && size == std::mem::size_of::<T>()).then_some(value)
}

#[cfg(target_os = "macos")]
pub fn machine() -> Option<Machine> {
    // `xsw_usage`: total, available and used, then what is not read here.
    let swap: [u64; 4] = sysctl(c"vm.swapusage").unwrap_or_default();
    Some(Machine {
        total: sysctl(c"hw.memsize")?,
        free_percent: u64::from(sysctl::<u32>(c"kern.memorystatus_level")?),
        swap: swap[2],
        pressure: sysctl(c"kern.memorystatus_vm_pressure_level").unwrap_or(1),
        load_percent: load_percent(),
        gpu_percent: None,
        gpu_bytes: None,
    })
}

#[cfg(target_os = "linux")]
pub fn machine() -> Option<Machine> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let read = |name: &str| -> Option<u64> {
        let line = info.lines().find_map(|l| l.strip_prefix(name))?;
        Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
    };
    let total = read("MemTotal:").filter(|t| *t > 0)?;
    Some(Machine {
        total,
        free_percent: read("MemAvailable:")? * 100 / total,
        swap: read("SwapTotal:")
            .unwrap_or(0)
            .saturating_sub(read("SwapFree:").unwrap_or(0)),
        pressure: 1,
        load_percent: load_percent(),
        gpu_percent: None,
        gpu_bytes: None,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn machine() -> Option<Machine> {
    None
}

/// Says what `room` answers, for a test.
const ROOM: &str = "OROCHI_MEMORY_ROOM";

/// What the machine has to spare now, looked at again every few seconds.
pub fn room() -> Room {
    match std::env::var(ROOM).as_deref() {
        Ok("plenty") => return Room::Plenty,
        Ok("tight") => return Room::Tight,
        Ok("short") => return Room::Short,
        _ => {}
    }
    static LAST: Mutex<Option<(Instant, Room)>> = Mutex::new(None);
    let mut last = LAST.lock().expect("memory reading");
    match *last {
        Some((at, room)) if at.elapsed() < Duration::from_secs(5) => room,
        _ => {
            let room = machine().unwrap_or_default().room();
            *last = Some((Instant::now(), room));
            room
        }
    }
}

/// How long to keep something started for speed alone.
pub fn keep(plenty: Duration, tight: u64, short: u64) -> Duration {
    match room() {
        Room::Plenty => plenty,
        Room::Tight => plenty.min(Duration::from_secs(tight)),
        Room::Short => plenty.min(Duration::from_secs(short)),
    }
}

/// How long an agent waits, unused, for its conversation's next message.
pub fn keep_warm(config: &Config) -> Duration {
    keep(Duration::from_secs(config.scheduler.keep_warm_secs), 60, 0)
}

/// One thing that runs on Orochi's account.
#[derive(Debug, Clone, Serialize)]
pub struct Held {
    /// What `stop` takes; none where it ends with something else.
    pub id: Option<String>,
    /// `agent`, `model`, `browser`, `process`, `app` or `simulator`.
    pub kind: &'static str,
    pub name: String,
    pub thread: Option<String>,
    pub bytes: u64,
    /// The share of one processor core it takes now.
    pub cpu_percent: u64,
    /// What `cpu_percent` is measured over.
    #[serde(skip)]
    pub pids: Vec<i32>,
    pub processes: usize,
    pub ports: Vec<u16>,
    /// Seconds until Orochi ends it if nobody uses it before.
    pub ends_in: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Resources {
    pub machine: Option<Machine>,
    pub room: Room,
    pub held: Vec<Held>,
}

#[cfg(unix)]
pub fn read(config: &Config, data: &Path) -> Resources {
    use crate::process::{self, Identity};
    use std::collections::BTreeSet;
    let size = |ids: &BTreeSet<Identity>| ids.iter().map(|id| process::memory(id.pid)).sum();
    let mut held = Vec::new();
    for (_, lease) in process::leases(&data.join("processes")) {
        let Some(agent) = lease.agent else { continue };
        let ids = process::with_children(&BTreeSet::from([agent]));
        if ids.is_empty() {
            continue;
        }
        held.push(Held {
            id: None,
            kind: "agent",
            name: agent_name(&process::arguments(agent)),
            thread: lease.thread.clone(),
            bytes: size(&ids),
            cpu_percent: 0,
            pids: ids.iter().map(|id| id.pid).collect(),
            processes: ids.len(),
            ports: vec![],
            ends_in: None,
        });
        let detached = process::with_children(&lease.detached.iter().copied().collect());
        if let Some(first) = detached.first() {
            held.push(Held {
                id: Some(format!("{}:{}", first.pid, first.start)),
                kind: "process",
                name: crate::leftovers::name_of(&process::arguments(*first)),
                thread: lease.thread,
                bytes: size(&detached),
                cpu_percent: 0,
                pids: detached.iter().map(|id| id.pid).collect(),
                processes: detached.len(),
                ports: crate::leftovers::sockets(&detached).listening,
                ends_in: None,
            });
        }
    }
    let home = crate::decision::local::home(data, &config.decision);
    let mut shared = |kind, name: String, id: Option<String>, pid: Option<i32>| {
        let ids = process::with_children(&pid.and_then(process::identity).into_iter().collect());
        if !ids.is_empty() {
            held.push(Held {
                id,
                kind,
                name,
                thread: None,
                bytes: size(&ids),
                cpu_percent: 0,
                pids: ids.iter().map(|id| id.pid).collect(),
                processes: ids.len(),
                ports: vec![],
                ends_in: None,
            });
        }
    };
    if let Some((model, pid)) = crate::decision::local::server(&home) {
        shared("model", model, Some("model".into()), Some(pid as i32));
    }
    shared(
        "browser",
        "browser".into(),
        None,
        std::fs::read_to_string(data.join("browser").join("broker.pid"))
            .ok()
            .and_then(|pid| pid.trim().parse().ok())
            // The file outlives its writer, and the number may be another program's by now.
            .filter(|pid| {
                process::identity(*pid).is_some_and(|id| {
                    process::arguments(id)
                        .get(1)
                        .is_some_and(|flag| flag == crate::browser::BROKER_FLAG)
                })
            }),
    );
    held.extend(crate::leftovers::held(&config.resources, data));
    held.sort_by_key(|h| std::cmp::Reverse(h.bytes));
    let worked = |h: &Held| -> u64 { h.pids.iter().map(|pid| process::worked(*pid)).sum() };
    let before: Vec<u64> = held.iter().map(worked).collect();
    let since = Instant::now();
    std::thread::sleep(Duration::from_millis(250));
    for (held, before) in held.iter_mut().zip(before) {
        let took = since.elapsed().as_micros().max(1) as u64;
        held.cpu_percent = worked(held).saturating_sub(before) * 100 / took;
    }
    #[allow(unused_mut)]
    let mut machine = machine();
    #[cfg(target_os = "macos")]
    if let Some(machine) = &mut machine {
        graphics(machine);
    }
    Resources {
        machine,
        room: room(),
        held,
    }
}

#[cfg(not(unix))]
pub fn read(_: &Config, _: &Path) -> Resources {
    Resources {
        machine: machine(),
        room: room(),
        held: vec![],
    }
}

/// `…/adapters/claude-agent-acp-0.77.0/…/claude-agent-acp` is `claude-agent-acp`.
#[cfg(unix)]
fn agent_name(args: &[String]) -> String {
    let base = |word: &String| {
        Path::new(word)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    };
    let interpreter = |name: &String| matches!(name.as_str(), "node" | "python3" | "env" | "sh");
    args.iter()
        .take(3)
        .filter_map(base)
        .find(|name| !interpreter(name))
        .unwrap_or_else(|| "agent".into())
}

/// Ends one of them because the person asked. An app is asked to quit, so it can ask about
/// what is not saved.
#[cfg(unix)]
pub fn stop(config: &Config, data: &Path, id: &str) -> Result<()> {
    if id == "model" {
        crate::decision::local::stop(&crate::decision::local::home(data, &config.decision));
        return Ok(());
    }
    // Only what `read` lists: an id is never taken for any process on the machine.
    let listed = read(config, data);
    let held = listed
        .held
        .iter()
        .find(|h| h.id.as_deref() == Some(id))
        .context("that is no longer running")?;
    match id.split_once(':') {
        Some((pid, start)) if held.kind == "process" => {
            let root = crate::process::Identity {
                pid: pid.parse()?,
                start: start.parse()?,
            };
            let lease = crate::process::leases(&data.join("processes"))
                .into_iter()
                .find(|(_, lease)| lease.detached.contains(&root))
                .context("that is no longer running")?;
            crate::process::end(&crate::process::with_children(
                &lease.1.detached.into_iter().collect(),
            ));
            Ok(())
        }
        None => crate::leftovers::stop(data, id),
        _ => bail!("that cannot be stopped here"),
    }
}
#[cfg(not(unix))]
pub fn stop(_: &Config, _: &Path, _: &str) -> Result<()> {
    bail!("not available on this platform")
}

pub fn describe(resources: &Resources) -> String {
    let gb = |bytes: u64| {
        if bytes >= 1 << 30 {
            format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
        } else {
            format!("{} MB", bytes >> 20)
        }
    };
    let mut out = String::new();
    if let Some(m) = resources.machine {
        let room = match resources.room {
            Room::Plenty => "plenty of room",
            Room::Tight => "tight: what nobody uses is ended sooner",
            Room::Short => "short: what nobody uses is ended at once",
        };
        out.push_str(&format!(
            "Memory: {}, {} % free, {} in swap ({room})\n",
            gb(m.total),
            m.free_percent,
            gb(m.swap)
        ));
        out.push_str(&format!("Processor: {} % load", m.load_percent));
        if let (Some(busy), Some(bytes)) = (m.gpu_percent, m.gpu_bytes) {
            out.push_str(&format!(" · graphics: {busy} % busy, {}", gb(bytes)));
        }
        out.push('\n');
    }
    if resources.held.is_empty() {
        out.push_str("Orochi holds nothing.\n");
    }
    for held in &resources.held {
        let mut notes = vec![format!("{} process(es)", held.processes)];
        if !held.ports.is_empty() {
            let ports: Vec<_> = held.ports.iter().map(u16::to_string).collect();
            notes.push(format!("port {}", ports.join(", ")));
        }
        if let Some(thread) = &held.thread {
            notes.push(format!("conversation {}", &thread[..thread.len().min(8)]));
        }
        if let Some(secs) = held.ends_in {
            notes.push(format!("ends in {} min if unused", (secs + 59) / 60));
        }
        if let Some(id) = &held.id {
            notes.push(format!("stop: orochi resources stop {id}"));
        }
        out.push_str(&format!(
            "{:>8} {:>4} %  {:<9} {}  ({})\n",
            gb(held.bytes),
            held.cpu_percent,
            held.kind,
            held.name,
            notes.join(" · ")
        ));
    }
    out
}
