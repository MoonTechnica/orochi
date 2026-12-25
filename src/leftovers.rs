//! What an agent leaves running when it ends, and the one process per machine that ends it once
//! nobody needs it (`docs/resource-lifetime-design.md`).
//!
//! One file per thing under `<data>/left/`, holding who it belongs to and never a command line.
//! A process is ended after its conversation has been quiet and nobody has been connected to
//! it; a simulator Orochi booted is shut down on the same terms; an app is only listed, since
//! it may hold unsaved work.
use crate::{
    config::ResourcesConfig,
    process::{self, Identity},
    resources::{Held, Room, room},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::Mutex,
    time::Duration,
};

pub const FLAG: &str = "--internal-leftovers";
const TICK: Duration = Duration::from_secs(2);
/// How long a record of something ended waits for its conversation to be told.
const TELL_SECS: i64 = 7 * 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Process,
    App,
    Simulator,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Left {
    kind: Kind,
    thread: Option<String>,
    name: String,
    /// The last time it was needed, as far as is known (seconds).
    used: i64,
    #[serde(default)]
    members: BTreeSet<Identity>,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    udid: Option<String>,
    #[serde(default)]
    xcrun: Option<PathBuf>,
    /// When it was ended, for its conversation to hear of.
    #[serde(default)]
    ended: Option<i64>,
    /// Its conversation's agent has been told that it runs.
    #[serde(default)]
    told: bool,
}

fn dir(data: &Path) -> PathBuf {
    data.join("left")
}

fn write(path: &Path, left: &Left) -> Result<()> {
    let parent = path.parent().context("no folder")?;
    std::fs::create_dir_all(parent)?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, left)?;
    temp.persist(path)?;
    Ok(())
}

fn all(data: &Path) -> Vec<(PathBuf, Left)> {
    std::fs::read_dir(dir(data))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .filter_map(|path| {
            let left = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            Some((path, left))
        })
        .collect()
}

// --- Whose it is ----------------------------------------------------------------------------

/// The conversation this process works for. A host and a console have one at a time.
static CONVERSATION: Mutex<Option<String>> = Mutex::new(None);

pub fn work_for(thread: Option<&str>) {
    *CONVERSATION.lock().expect("conversation") = thread.map(str::to_owned);
}
pub fn conversation() -> Option<String> {
    CONVERSATION.lock().expect("conversation").clone()
}

static KEEPER: Mutex<Option<(PathBuf, PathBuf, ResourcesConfig)>> = Mutex::new(None);

/// Names the program that keeps time and what it is told, for this process (the binary only).
pub fn register(executable: PathBuf, data: &Path, config: &ResourcesConfig) {
    *KEEPER.lock().expect("leftovers") = Some((executable, data.to_path_buf(), config.clone()));
    // Read by the process that keeps time and by an agent's simulator server, neither of which
    // is given the configuration.
    if settings(data).as_ref() != Some(config)
        && std::fs::create_dir_all(dir(data)).is_ok()
        && let Ok(text) = serde_json::to_vec(config)
    {
        let _ = std::fs::write(dir(data).join("settings"), text);
    }
    if all(data).iter().any(|(_, left)| left.ends()) {
        start();
    }
}

fn settings(data: &Path) -> Option<ResourcesConfig> {
    serde_json::from_slice(&std::fs::read(dir(data).join("settings")).ok()?).ok()
}

fn data() -> Option<PathBuf> {
    KEEPER
        .lock()
        .expect("leftovers")
        .as_ref()
        .map(|(_, data, _)| data.clone())
}

/// Starts the process that keeps time. One that already does makes a second leave at once.
fn start() {
    let Some((executable, data, config)) = KEEPER.lock().expect("leftovers").clone() else {
        return;
    };
    use std::os::unix::process::CommandExt;
    let _ = Command::new(executable)
        .arg(FLAG)
        .arg(data)
        .arg(config.left_secs.to_string())
        .arg(config.tight_secs.to_string())
        .env_remove(process::LEASE)
        .env_remove(process::THREAD)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

/// What an agent had detached goes on under its conversation's name.
pub fn keep(ids: &BTreeSet<Identity>) {
    // A terminal is somebody's window: not Orochi's to end, nor to list.
    let Some(data) = data().filter(|_| !ids.is_empty() && !process::on_a_terminal(ids)) else {
        return;
    };
    let left = Left {
        kind: Kind::Process,
        thread: conversation(),
        name: ids
            .iter()
            .map(|id| name_of(&process::arguments(*id)))
            .find(|name| !SHELLS.contains(&name.as_str()))
            .unwrap_or_else(|| "sh".into()),
        used: crate::types::now(),
        members: ids.clone(),
        ports: sockets(ids).listening,
        udid: None,
        xcrun: None,
        ended: None,
        told: false,
    };
    if write(
        &dir(&data).join(format!("{}.json", uuid::Uuid::new_v4())),
        &left,
    )
    .is_ok()
    {
        start();
    }
}

/// A simulator Orochi booted, from the session that did (another process than the console's).
pub fn booted(data: &Path, udid: &str, name: &str, xcrun: Option<&Path>, thread: Option<String>) {
    let _ = write(
        &dir(data).join(format!("simulator-{udid}.json")),
        &Left {
            kind: Kind::Simulator,
            thread,
            name: name.to_owned(),
            used: crate::types::now(),
            members: BTreeSet::new(),
            ports: vec![],
            udid: Some(udid.to_owned()),
            xcrun: xcrun.map(Path::to_path_buf),
            ended: None,
            told: false,
        },
    );
    if let (Ok(executable), Some(config)) = (std::env::current_exe(), settings(data)) {
        *KEEPER.lock().expect("leftovers") = Some((executable, data.to_path_buf(), config));
        start();
    }
}

const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "dash", "fish", "env"];

pub fn name_of(args: &[String]) -> String {
    args.first()
        .and_then(|first| Path::new(first).file_name())
        .map(|name| name.to_string_lossy().trim_start_matches('-').to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "process".into())
}

// --- Apps -----------------------------------------------------------------------------------

/// The apps a command opened: started since it began (`since`, milliseconds), and named by its
/// own words, what it printed, or a script of the project it ran. Anything else that started
/// meanwhile is the person's.
pub fn opened(command: &str, output: &str, cwd: &Path, since: i64) {
    let Some(data) = data().filter(|_| cfg!(target_os = "macos")) else {
        return;
    };
    let new: Vec<(Identity, String)> = process::unparented()
        .into_iter()
        .filter(|(id, _)| id.start as i64 / 1000 >= since - 1_000)
        .filter_map(|(id, path)| Some((id, app_of(&path)?)))
        .collect();
    if new.is_empty() {
        return;
    }
    let mut words = format!("{command}\n{output}");
    for script in command
        .split(|c: char| c.is_whitespace() || ";&|()'\"".contains(c))
        .filter(|word| word.contains('/') || word.ends_with(".sh"))
        .take(16)
    {
        let inside = cwd
            .join(script)
            .canonicalize()
            .ok()
            .filter(|path| cwd.canonicalize().is_ok_and(|cwd| path.starts_with(cwd)))
            .filter(|path| {
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.len() < 65_536)
            });
        if let Some(text) = inside.and_then(|path| std::fs::read_to_string(path).ok()) {
            words.push_str(&text);
        }
    }
    for (id, name) in new.into_iter().filter(|(_, name)| names(&words, name)) {
        let path = dir(&data).join(format!("app-{}-{}.json", id.pid, id.start));
        if !path.exists() {
            let _ = write(
                &path,
                &Left {
                    kind: Kind::App,
                    thread: conversation(),
                    name,
                    used: crate::types::now(),
                    members: BTreeSet::from([id]),
                    ports: vec![],
                    udid: None,
                    xcrun: None,
                    ended: None,
                    told: false,
                },
            );
        }
    }
}

/// `/Applications/RobloxStudio.app/Contents/MacOS/RobloxStudio` is `RobloxStudio`; a helper
/// inside an app's own bundle is not an app of its own.
pub fn app_of(path: &str) -> Option<String> {
    let (bundle, inside) = path.split_once(".app/")?;
    let main = inside.strip_prefix("Contents/MacOS/")?;
    (!main.contains('/')).then(|| bundle.rsplit('/').next().unwrap_or(bundle).to_owned())
}

/// Whether `words` name the app, however it is spaced: `Roblox Studio`, `RobloxStudio`.
pub fn names(words: &str, app: &str) -> bool {
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '\\' | '"' | '\''))
            .flat_map(char::to_lowercase)
            .collect()
    };
    let app = plain(app);
    app.chars().count() >= 4 && plain(words).contains(&app)
}

// --- In use --------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Sockets {
    pub listening: Vec<u16>,
    /// Somebody other than themselves is connected to a port they listen on.
    pub visited: bool,
}

pub fn sockets(ids: &BTreeSet<Identity>) -> Sockets {
    if ids.is_empty() {
        return Sockets::default();
    }
    let pids: Vec<String> = ids.iter().map(|id| id.pid.to_string()).collect();
    let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof"]
        .into_iter()
        .find(|path| Path::new(path).exists());
    let Some(output) = lsof.and_then(|lsof| {
        Command::new(lsof)
            .args(["-nP", "-a", "-iTCP", "-p", &pids.join(","), "-FnT"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
    }) else {
        return Sockets::default();
    };
    read_sockets(&String::from_utf8_lossy(&output.stdout))
}

/// `lsof -FnT`: for each socket a line `n<local>[-><remote>]` and one `TST=<state>`.
pub fn read_sockets(text: &str) -> Sockets {
    let port = |address: &str| address.rsplit(':').next()?.parse::<u16>().ok();
    let mut listening = BTreeSet::new();
    let mut open = Vec::new();
    let (mut name, mut state) = (None, None);
    for line in text.lines().chain(["f"]) {
        match line.split_at_checked(1) {
            Some(("n", rest)) => name = Some(rest.to_owned()),
            Some(("T", rest)) => {
                if let Some(rest) = rest.strip_prefix("ST=") {
                    state = Some(rest.to_owned());
                }
            }
            Some(("f" | "p", _)) => {
                if let (Some(name), Some(state)) = (name.take(), state.take()) {
                    match (state.as_str(), name.split_once("->")) {
                        ("LISTEN", _) => listening.extend(port(&name)),
                        ("ESTABLISHED", Some((local, remote))) => {
                            open.push((local.to_owned(), remote.to_owned()));
                        }
                        _ => {}
                    }
                }
                (name, state) = (None, None);
            }
            _ => {}
        }
    }
    let own: BTreeSet<&String> = open.iter().map(|(local, _)| local).collect();
    Sockets {
        visited: open.iter().any(|(local, remote)| {
            port(local).is_some_and(|p| listening.contains(&p)) && !own.contains(remote)
        }),
        listening: listening.into_iter().collect(),
    }
}

/// What the store says of a conversation.
#[derive(Debug, PartialEq)]
enum Talk {
    /// Deleted, or in a store that is not there.
    Gone,
    Running,
    /// Since then (seconds).
    Quiet(i64),
}

fn talk(data: &Path, thread: &str) -> Option<Talk> {
    let db = rusqlite::Connection::open_with_flags(
        data.join("activity.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    db.busy_timeout(Duration::from_secs(1)).ok()?;
    let (exists, running, ended): (bool, bool, i64) = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1),
                    EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state IN ('queued','running')),
                    COALESCE((SELECT MAX(ended_at) FROM turns WHERE thread_id=?1), 0)",
            [thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    Some(match (exists, running) {
        (false, _) => Talk::Gone,
        (_, true) => Talk::Running,
        _ => Talk::Quiet(ended / 1000),
    })
}

// --- Keeping time ---------------------------------------------------------------------------

impl Left {
    /// Whether Orochi will end it, sooner or later.
    fn ends(&self) -> bool {
        self.kind != Kind::App && self.ended.is_none()
    }
    /// The seconds it is kept without being needed; none where it is kept for good.
    fn limit(&self, config: &ResourcesConfig) -> Option<i64> {
        if config.left_secs == 0 || !self.ends() {
            return None;
        }
        let secs = match room() {
            Room::Plenty => config.left_secs,
            Room::Tight => config.left_secs.min(config.tight_secs),
            Room::Short => config.left_secs.min(config.tight_secs).min(60),
        };
        Some(secs as i64)
    }
    fn running(&mut self) -> bool {
        if self.kind == Kind::Simulator {
            return self.ended.is_none();
        }
        self.members = process::with_children(&self.members);
        !self.members.is_empty()
    }
    fn in_use(&self, data: &Path) -> bool {
        match &self.udid {
            None => sockets(&self.members).visited,
            Some(udid) => {
                crate::simulator::lease::driver(data, udid).is_some()
                    || crate::simulator::lease::person_driving(data, udid).is_some()
                    // Its screen is streamed to the window or a phone by serve-sim.
                    || sockets(&process::named("serve-sim", "")).visited
                    || process::unparented()
                        .iter()
                        .any(|(_, path)| app_of(path).as_deref() == Some("Simulator"))
            }
        }
    }
    fn end(&self) {
        match &self.udid {
            None => {
                process::end(&self.members);
            }
            Some(udid) => {
                let _ = crate::simulator::ctl::Ctl::new(self.xcrun.as_deref()).shutdown(udid);
            }
        }
    }
}

/// `orochi --internal-leftovers <data> <left secs> <tight secs>`.
pub fn serve(args: &[OsString]) -> ExitCode {
    let [data, left_secs, tight_secs] = args else {
        return ExitCode::from(2);
    };
    let number = |arg: &OsString| arg.to_string_lossy().parse::<u64>().ok();
    let (Some(left_secs), Some(tight_secs)) = (number(left_secs), number(tight_secs)) else {
        return ExitCode::from(2);
    };
    let data = PathBuf::from(data);
    let mut config = ResourcesConfig {
        left_secs,
        tight_secs,
        ..Default::default()
    };
    let Ok(lock) = std::fs::create_dir_all(dir(&data)).and_then(|()| {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir(&data).join("lock"))
    }) else {
        return ExitCode::FAILURE;
    };
    // The one that holds it may be about to leave, having looked just before this file came.
    let mut held = false;
    for _ in 0..30 {
        held = lock.try_lock().is_ok();
        if held {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !held {
        return ExitCode::SUCCESS;
    }
    let program = std::env::current_exe().ok();
    let stamp = || {
        let meta = std::fs::metadata(program.as_ref()?).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    };
    let built = stamp();
    loop {
        // A person who changed the setting does not wait for a new process to hear of it.
        if let Some(now) = settings(&data) {
            config = now;
        }
        let mut waiting = false;
        for (path, mut left) in all(&data) {
            waiting |= step(&data, &config, &path, &mut left);
        }
        if !waiting {
            return ExitCode::SUCCESS;
        }
        // An update put another program in this one's place: the new one goes on.
        if let (Some(built), Some(now), Some(program)) = (built, stamp(), &program)
            && built != now
        {
            use std::os::unix::process::CommandExt;
            drop(lock);
            let _ = Command::new(program).arg(FLAG).args(args).exec();
            return ExitCode::FAILURE;
        }
        std::thread::sleep(TICK);
    }
}

/// One look at one thing. Whether it is still to be watched.
fn step(data: &Path, config: &ResourcesConfig, path: &Path, left: &mut Left) -> bool {
    let now = crate::types::now();
    if let Some(ended) = left.ended {
        if now - ended > TELL_SECS {
            let _ = std::fs::remove_file(path);
        }
        return false;
    }
    if !left.running() {
        let _ = std::fs::remove_file(path);
        return false;
    }
    if left.kind == Kind::App {
        return false;
    }
    let mut gone = false;
    match left.thread.as_deref().and_then(|t| talk(data, t)) {
        Some(Talk::Gone) => gone = true,
        Some(Talk::Running) => left.used = now,
        Some(Talk::Quiet(since)) => left.used = left.used.max(since),
        None => {}
    }
    let due = left
        .limit(config)
        .is_some_and(|limit| now - left.used >= limit);
    if due && !gone && left.in_use(data) {
        left.used = now;
    } else if due || gone {
        left.end();
        left.ended = Some(now);
        left.members.clear();
        if gone || left.thread.is_none() {
            let _ = std::fs::remove_file(path);
            return false;
        }
    }
    // Told meanwhile, by the conversation: that word is not written over.
    left.told |= std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Left>(&bytes).ok())
        .is_some_and(|now| now.told);
    let _ = write(path, left);
    left.ended.is_none()
}

// --- Telling ---------------------------------------------------------------------------------

/// What the conversation's agent is to know at its next message: what it left running, said
/// once, and what was ended since. `None` where there is nothing new.
pub fn note(thread: &str) -> Option<String> {
    let data = data()?;
    let mut running = Vec::new();
    let mut ended = Vec::new();
    for (path, mut left) in all(&data) {
        if left.thread.as_deref() != Some(thread) {
            continue;
        }
        let ports = match left.ports.as_slice() {
            [] => String::new(),
            ports => format!(
                " on port {}",
                ports
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        if left.ended.is_some() {
            ended.push(format!("{}{ports}", left.name));
            let _ = std::fs::remove_file(&path);
        } else if !left.told && left.running() {
            let pid = left
                .members
                .first()
                .map_or(String::new(), |id| format!(" (pid {})", id.pid));
            let bytes: u64 = left.members.iter().map(|id| process::memory(id.pid)).sum();
            let size = if bytes == 0 {
                String::new()
            } else {
                format!(", {} MB", bytes >> 20)
            };
            running.push(format!("{}{pid}{ports}{size}", left.name));
            left.told = true;
            let _ = write(&path, &left);
        }
    }
    let mut out = String::new();
    if !running.is_empty() {
        out.push_str(&format!(
            "Still running from earlier work in this conversation: {}. Reuse it rather than starting another. Close what is no longer needed once you are done, unless the user wants it open or it may hold work that is not saved.",
            running.join("; ")
        ));
    }
    if !ended.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!(
            "Orochi ended these because nobody had used them for a while: {}. Start them again only if this request needs them.",
            ended.join("; ")
        ));
    }
    (!out.is_empty()).then_some(out)
}

pub fn held(config: &ResourcesConfig, data: &Path) -> Vec<Held> {
    all(data)
        .into_iter()
        .filter(|(_, left)| left.ended.is_none())
        .filter_map(|(path, mut left)| {
            let running = left.running();
            // A booted simulator is a `launchd_sim` of its own, named with the device's folder.
            let ids = match &left.udid {
                Some(udid) => process::with_children(&process::named("launchd_sim", udid)),
                None => left.members.clone(),
            };
            running.then(|| Held {
                id: path.file_stem().map(|id| id.to_string_lossy().into_owned()),
                kind: match left.kind {
                    Kind::Process => "process",
                    Kind::App => "app",
                    Kind::Simulator => "simulator",
                },
                thread: left.thread.clone(),
                bytes: ids.iter().map(|id| process::memory(id.pid)).sum(),
                cpu_percent: 0,
                pids: ids.iter().map(|id| id.pid).collect(),
                processes: ids.len(),
                ports: left.ports.clone(),
                ends_in: left
                    .limit(config)
                    .map(|limit| (left.used + limit - crate::types::now()).max(0)),
                name: left.name,
            })
        })
        .collect()
}

/// The person asked for it to end.
pub fn stop(data: &Path, id: &str) -> Result<()> {
    let (path, mut left) = all(data)
        .into_iter()
        .find(|(path, _)| path.file_stem().is_some_and(|stem| stem == id))
        .context("that is no longer running")?;
    if left.kind == Kind::App {
        // The app's own quit, which asks about what is not saved. A signal would not.
        for member in left.members.iter().filter(|id| process::alive(**id)) {
            let script = format!(
                "ObjC.import('AppKit'); $.NSRunningApplication.runningApplicationWithProcessIdentifier({}).terminate",
                member.pid
            );
            let status = Command::new("/usr/bin/osascript")
                .args(["-l", "JavaScript", "-e", &script])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            anyhow::ensure!(status.success(), "{} could not be asked to quit", left.name);
        }
        return Ok(());
    }
    if left.running() {
        left.end();
    }
    let _ = std::fs::remove_file(path);
    Ok(())
}
