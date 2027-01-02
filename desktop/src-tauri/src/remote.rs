//! The phone's door (`docs/mobile-remote-design.md`).
//!
//! An HTTP + WebSocket server on the machine's Tailscale address and behind a loopback TLS proxy. It is
//! a library module so it is tested without a webview: every route ends in a call the window
//! already makes on `view::Client`, behind a whitelist, after a device token has been checked.
//! Off until the user turns it on in Settings → Smartphone.
use crate::view::{Client, Folder};
use anyhow::{Context, Result, anyhow, bail};
use axum::{
    Router,
    body::Bytes,
    extract::{
        ConnectInfo, Path as UrlPath, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{broadcast, watch};

pub const DEFAULT_PORT: u16 = 47821;
pub(crate) const MOBILE_HTTPS_PORT: u16 = 47822;
pub(crate) const MOBILE_PROXY_TARGET: &str = "http://127.0.0.1:47821";
const CODE_TTL_MS: i64 = 5 * 60 * 1000;
/// How long a computer asking to be let in waits for the person here.
const ASK_TTL_MS: i64 = 3 * 60 * 1000;
const CODE_FAILURES: u32 = 5;
const FILE_LIMIT: u64 = crate::files::MEDIA_LIMIT;

/// Read commands, then write commands: the only names `/rpc/<command>` answers. A terminal is
/// its own socket (`/term`), which Settings → Smartphone can turn off. Never here: settings, sandbox management, setup, keys, the agents' browser tools, opening local programs, places,
/// the roster and memory writers, deleting a project, notifications and the dock badge.
const READS: &[&str] = &[
    "sidebar",
    "thread",
    // The same conversation as a phone draws it, and only what changed since it last asked.
    "conversation",
    "item",
    "patch",
    "room",
    "chatter",
    "members",
    "mentions",
    "team",
    "board",
    // Every conversation's open tickets at once, for a phone's board of a whole computer.
    "boards",
    "board_issues",
    "sandbox_status",
    "open_prompts",
    "live_seats",
    "live_tasks",
    "search",
    "agents",
    "insights",
    "folders",
    "git_overview",
    "git_show",
    "tree_files",
    "tree_patch",
    "tree_list",
    "tree_read",
    "tree_media",
    "locate_paths",
    "tree_find",
    "watch",
    "agent_icons",
    "browse",
    "github_templates",
    "github_account_templates",
    "placement",
    "residents",
    "routines",
    "routine_firings",
    "notices",
    "work_notices",
    "work_notice",
    "keeper",
    // Looking at what agents drive: their browser pages and this Mac's simulators.
    "agent_pages",
    "agent_frame",
    "agent_unwatch",
    "simulators",
    "simulator_frame",
];
const WRITES: &[&str] = &[
    "artifact",
    "task_add",
    "task_set",
    "task_delete",
    "task_ask",
    "send",
    "keep_upload",
    "reply",
    "say",
    "answer",
    "interrupt",
    "cancel_wait",
    "set_level",
    "stop_seat",
    "stop_request",
    "seen",
    "see_mentions",
    "new_thread",
    "ensure_host",
    "rename_thread",
    "rename_member",
    "pin_thread",
    "archive_thread",
    "set_route",
    "comment",
    "add_project",
    "clone_project",
    "clone_project_template",
    "routine_action",
    "read_notices",
    "see_work_notice",
    "resident_add",
    "resident_action",
    // What a phone could already change by telling Brain in its conversation.
    "resident_policy",
    "save_resident_policy",
    // The person's own browser tab, opened from the phone (`own_tab`).
    "browser",
    "browser_tab",
    // Using the page an agent of a conversation has open, as the window does.
    "agent_act",
    "simulator_input",
];

fn known_folder(client: &Client, root: &str) -> Result<Folder, Failure> {
    let asked = Path::new(root).canonicalize().ok();
    client
        .folders()?
        .into_iter()
        .find(|f| asked.is_some() && Path::new(&f.root).canonicalize().ok() == asked)
        .ok_or_else(|| Failure::bad("unknown project folder"))
}

pub fn whitelisted(command: &str) -> bool {
    READS.contains(&command) || WRITES.contains(&command)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the system has a source of randomness");
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u8;
    for i in 0..a.len().max(b.len()) {
        diff |= a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

// ---- where to listen ---------------------------------------------------------------------

pub(crate) fn in_tailnet(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn tailscale_cli() -> Option<Ipv4Addr> {
    let said = crate::tailnet::cli(&["ip", "-4"])?;
    let ip = String::from_utf8_lossy(&said)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()?;
    in_tailnet(ip).then_some(ip)
}

#[cfg(unix)]
fn interface_scan() -> Option<Ipv4Addr> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list that is read only until freeifaddrs below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return None;
    }
    let mut found = None;
    let mut at = list;
    while !at.is_null() && found.is_none() {
        // SAFETY: `at` is a node of the list getifaddrs returned.
        let node = unsafe { &*at };
        if !node.ifa_addr.is_null() && unsafe { (*node.ifa_addr).sa_family } as i32 == libc::AF_INET
        {
            // SAFETY: an AF_INET address is a sockaddr_in.
            let sin = unsafe { &*(node.ifa_addr as *const libc::sockaddr_in) };
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            if in_tailnet(ip) {
                found = Some(ip);
            }
        }
        at = node.ifa_next;
    }
    // SAFETY: `list` came from getifaddrs and is not used again.
    unsafe { libc::freeifaddrs(list) };
    found
}

#[cfg(not(unix))]
fn interface_scan() -> Option<Ipv4Addr> {
    None
}

/// The address the server may listen on. `OROCHI_REMOTE_BIND` (`ip` or `ip:port`) is for tests.
pub fn bind_address() -> Result<SocketAddr> {
    if let Some(value) = std::env::var_os("OROCHI_REMOTE_BIND") {
        let value = value.to_string_lossy().into_owned();
        return value
            .parse::<SocketAddr>()
            .or_else(|_| {
                value
                    .parse::<IpAddr>()
                    .map(|ip| SocketAddr::new(ip, DEFAULT_PORT))
            })
            .with_context(|| format!("OROCHI_REMOTE_BIND={value} is not an address"));
    }
    let ip = tailscale_cli().or_else(interface_scan).ok_or_else(|| {
        anyhow!("No Tailscale address was found. Install Tailscale and sign in on this machine.")
    })?;
    Ok(SocketAddr::new(IpAddr::V4(ip), DEFAULT_PORT))
}

/// The host name without its domain (`mac.example.net` and `mac.local` are both `mac`).
fn short_host(host: &str) -> String {
    host.split('.').next().unwrap_or(host).trim().to_owned()
}

fn default_name() -> String {
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        // SAFETY: the buffer is as long as the length given.
        if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0 {
            let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
            let name = short_host(&String::from_utf8_lossy(&buffer[..end]));
            if !name.is_empty() {
                return name;
            }
        }
    }
    "orochi".into()
}

const NAME_LIMIT: usize = 40;

/// What the phone is told this desktop is called: the name chosen in Settings, else the host
/// name without its domain.
pub(crate) fn machine_name(data: &Path) -> String {
    read_machine(data)
        .get("name")
        .and_then(Value::as_str)
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(default_name)
}

fn read_machine(data: &Path) -> serde_json::Map<String, Value> {
    std::fs::read(folder(data).join("machine.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ---- devices and pairing -----------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    id: String,
    name: String,
    /// SHA-256 of the bearer token; the token itself is never kept.
    token_hash: String,
    paired_at: i64,
    /// The phone's own id for this install (the app sends it when pairing): pairing again with
    /// the same one replaces this row instead of leaving it beside the new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    /// The random id this phone registered with the push service (`orochi::notify`): what a
    /// notice is addressed to. It names nobody, and goes with the pairing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    push_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    push_subscription: Option<orochi::notify::work::Subscription>,
    /// Another desktop, not a phone: Settings lists the two apart.
    #[serde(default)]
    computer: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    devices: Vec<Stored>,
}

/// A paired phone as Settings lists it.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub paired_at: i64,
    pub last_seen: Option<i64>,
    pub computer: bool,
}

pub(crate) fn folder(data: &Path) -> PathBuf {
    data.join("remote")
}

/// The id this machine answers to, made once and kept: a phone paired with several desktops
/// tells them apart by it, and a name is not unique.
pub(crate) fn machine_id(data: &Path) -> String {
    let path = folder(data).join("machine.json");
    let kept = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
        .filter(|id| id.len() >= 16 && id.chars().all(|c| c.is_ascii_alphanumeric()));
    if let Some(id) = kept {
        return id;
    }
    let mut bytes = [0u8; 16];
    random(&mut bytes);
    let id = hex(&bytes);
    let mut kept = read_machine(data);
    kept.insert("id".into(), json!(id));
    let _ = write_private(&path, Value::Object(kept).to_string().as_bytes());
    id
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("no folder")?;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let temporary = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(&temporary)?, bytes)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// The device list. `devices.json` is the source of truth: edits made to the file while the
/// server runs (a revoked row, an emptied list) take effect on the next request, found by a
/// cheap `(modified, length)` check, and our own writes are remembered so they do not reload.
struct Devices {
    path: PathBuf,
    list: Vec<Stored>,
    seen: HashMap<String, i64>,
    stamp: Option<(SystemTime, u64)>,
}

impl Devices {
    fn load(data: &Path) -> Self {
        let mut devices = Self {
            path: folder(data).join("devices.json"),
            list: Vec::new(),
            seen: HashMap::new(),
            stamp: None,
        };
        devices.refresh();
        devices
    }

    fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Reads the file again when it is not the one last read or written. A file that is gone
    /// is an empty list (every phone revoked); one that does not parse leaves the list as it was.
    fn refresh(&mut self) {
        let now = Self::stamp_of(&self.path);
        if now == self.stamp {
            return;
        }
        match now {
            None => self.list.clear(),
            Some(_) => match std::fs::read(&self.path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<File>(&bytes).ok())
            {
                Some(file) => self.list = file.devices,
                None => return,
            },
        }
        self.stamp = now;
    }

    fn save(&mut self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&File {
            devices: self.list.clone(),
        })?;
        write_private(&self.path, &bytes)?;
        self.stamp = Self::stamp_of(&self.path);
        Ok(())
    }

    /// The device a token belongs to. Every stored hash is compared, whatever the answer.
    fn find(&mut self, token: &str) -> Option<Stored> {
        self.refresh();
        let given = token_hash(token);
        let mut found = None;
        for device in &self.list {
            if same(device.token_hash.as_bytes(), given.as_bytes()) {
                found = Some(device.clone());
            }
        }
        if let Some(device) = &found {
            self.seen.insert(device.id.clone(), now_ms());
        }
        found
    }
}

struct Code {
    code: String,
    expires_at: i64,
    failures: u32,
}

/// Another computer waiting for the person here to let it in.
struct Ask {
    id: String,
    /// Known to the asker alone: what it fetches the answer with.
    secret: String,
    number: String,
    name: String,
    body: PairBody,
    expires_at: i64,
    allowed: Option<bool>,
}

impl Ask {
    fn over(&self, data: &Path) -> bool {
        self.expires_at <= now_ms() || !findable(data)
    }
}

/// What the window asks the person about.
#[derive(Debug, Clone, Serialize)]
pub struct Asking {
    pub id: String,
    pub name: String,
    /// The same six digits the asking computer shows.
    pub number: String,
}

/// What Settings shows to pair a phone.
#[derive(Debug, Clone, Serialize)]
pub struct Pairing {
    pub svg: String,
    pub code: String,
    pub expires_at: i64,
    pub url: String,
    /// The same link by hand: for a phone that cannot scan.
    pub host: String,
    pub port: u16,
    pub name: String,
    pub id: String,
}

/// What Settings → Smartphone shows about the server.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub running: bool,
    pub address: Option<String>,
    pub name: String,
    /// What the name is when none is chosen: the host name without its domain.
    pub default_name: String,
    pub id: String,
    pub error: Option<String>,
    pub devices: usize,
    /// Where a phone's "clone a repository" puts it; none until chosen, and then it cannot.
    pub clone_dir: Option<String>,
    pub login_supported: bool,
    pub login_enabled: bool,
    /// Whether a paired phone may open a shell in a conversation's folder.
    pub terminal_enabled: bool,
    /// Whether the same person's other computers may find this one and ask to be let in.
    pub findable: bool,
}

// ---- the server --------------------------------------------------------------------------

struct Shared {
    #[cfg(unix)]
    simulator_input: Mutex<()>,
    data: PathBuf,
    binary: PathBuf,
    client: Arc<Mutex<Client>>,
    name: Mutex<String>,
    id: String,
    devices: Mutex<Devices>,
    pairing: Mutex<Option<Code>>,
    asking: Mutex<Option<Ask>>,
    events: broadcast::Sender<String>,
    /// What each phone was last told of a conversation, so the next answer is what changed.
    told: Mutex<crate::conversation::Told>,
    /// Shells the phones opened; the window's own are not these.
    terminals: crate::term::Terminals,
}

#[derive(Clone)]
struct App {
    shared: Arc<Shared>,
    stop: watch::Receiver<bool>,
}

struct Running {
    addr: SocketAddr,
    mobile_proxy: bool,
    stop: watch::Sender<bool>,
    poller: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
    proxy_task: Option<tokio::task::JoinHandle<()>>,
}

/// The remote server of one window: its devices and pairing outlive the server being turned
/// off and on.
pub struct Remote {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
    error: Mutex<Option<String>>,
    /// The address listened on was not this machine's when last looked for.
    away: AtomicBool,
}

fn enabled_file(data: &Path) -> PathBuf {
    folder(data).join("enabled")
}

/// Present when the user turned phone terminals off; they are on otherwise.
fn no_terminal_file(data: &Path) -> PathBuf {
    folder(data).join("no-terminal")
}

fn terminal_allowed(data: &Path) -> bool {
    !no_terminal_file(data).exists()
}

/// Present when the user's own other computers may ask to be let in; off otherwise.
fn findable_file(data: &Path) -> PathBuf {
    folder(data).join("findable")
}

fn findable(data: &Path) -> bool {
    findable_file(data).is_file()
}

impl Remote {
    pub(crate) fn data(&self) -> &Path {
        &self.shared.data
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn config(&self) -> PathBuf {
        locked(&self.shared.client).paths().0
    }

    /// `client` is the connection the window answers through; the server shares it and never
    /// holds it across an await.
    pub fn new(data: &Path, client: Arc<Mutex<Client>>, binary: PathBuf) -> Self {
        Self {
            shared: Arc::new(Shared {
                #[cfg(unix)]
                simulator_input: Mutex::new(()),
                data: data.to_path_buf(),
                binary,
                client,
                name: Mutex::new(machine_name(data)),
                id: machine_id(data),
                devices: Mutex::new(Devices::load(data)),
                pairing: Mutex::new(None),
                asking: Mutex::new(None),
                events: broadcast::channel(256).0,
                told: Default::default(),
                terminals: crate::term::Terminals::default(),
            }),
            running: Mutex::new(None),
            error: Mutex::new(None),
            away: AtomicBool::new(false),
        }
    }

    /// What this desktop is called to a phone.
    pub fn name(&self) -> String {
        locked(&self.shared.name).clone()
    }

    /// Settings → Smartphone's display name; an empty one goes back to the host name. It is read
    /// by `/health`, `/me` and `/pair` and shown on the phone as the desktop's name.
    pub fn set_name(&self, name: &str) -> Result<Status> {
        let clean: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.chars().any(char::is_control) {
            bail!("The name cannot contain control characters");
        }
        if clean.chars().count() > NAME_LIMIT {
            bail!("The name is longer than {NAME_LIMIT} characters");
        }
        let mut kept = read_machine(&self.shared.data);
        kept.insert("id".into(), json!(self.shared.id));
        if clean.is_empty() {
            kept.remove("name");
        } else {
            kept.insert("name".into(), json!(clean));
        }
        write_private(
            &folder(&self.shared.data).join("machine.json"),
            Value::Object(kept).to_string().as_bytes(),
        )?;
        *locked(&self.shared.name) = if clean.is_empty() {
            default_name()
        } else {
            clean
        };
        Ok(self.status())
    }

    pub fn enabled(&self) -> bool {
        enabled_file(&self.shared.data).is_file()
    }

    /// Settings → Smartphone's terminal switch. Turning it off also ends every shell a phone has open.
    pub fn set_terminal(&self, on: bool) -> Result<Status> {
        let path = no_terminal_file(&self.shared.data);
        if on {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        } else {
            write_private(&path, b"1\n")?;
            self.shared.terminals.close_all();
        }
        Ok(self.status())
    }

    /// Settings → Other computers. Turning it off refuses whoever is asking now; a computer
    /// already let in stays until it is revoked.
    pub fn set_findable(&self, on: bool) -> Result<Status> {
        let path = findable_file(&self.shared.data);
        if on {
            write_private(&path, b"1\n")?;
        } else {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(self.status())
    }

    pub fn may_be_asked(&self) -> bool {
        self.enabled() && findable(&self.shared.data)
    }

    /// The computer waiting to be let in, for the window to ask the person about.
    pub fn asking(&self) -> Option<Asking> {
        let asking = locked(&self.shared.asking);
        let ask = asking.as_ref().filter(|a| !a.over(&self.shared.data))?;
        ask.allowed.is_none().then(|| Asking {
            id: ask.id.clone(),
            name: ask.name.clone(),
            number: ask.number.clone(),
        })
    }

    /// The person's answer to the request `id`; false when it is no longer waiting.
    pub fn decide(&self, id: &str, allow: bool) -> bool {
        let mut asking = locked(&self.shared.asking);
        match asking.as_mut() {
            Some(ask) if ask.id == id && ask.allowed.is_none() && !ask.over(&self.shared.data) => {
                ask.allowed = Some(allow);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn set_enabled(&self, on: bool) -> Result<()> {
        let path = enabled_file(&self.shared.data);
        if on {
            write_private(&path, b"1\n")
        } else {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            }
        }
    }

    /// Starts the server when the user left it on. A failure is kept for `status` to show.
    pub async fn resume(&self) {
        self.resume_with_port(true).await;
    }

    pub(crate) async fn resume_with_port(&self, allow_fallback: bool) {
        if self.enabled()
            && let Err(error) = self.start(allow_fallback).await
        {
            *locked(&self.error) = Some(format!("{error:#}"));
        }
    }

    /// Starts the server where it is on and not running, and starts it again where the
    /// Tailscale address it listens on changed, or went away and came back. It was started
    /// once when the app opened, so a machine that was off its network then, or left it
    /// later, was offline to every phone until the app was opened again. At rest this is
    /// one read of the machine's interfaces, and one bind while it is on another port.
    pub async fn keep(&self, allow_fallback: bool) {
        if !self.enabled() {
            return;
        }
        if std::env::var_os("OROCHI_REMOTE_BIND").is_none() {
            let now = interface_scan();
            match self.address() {
                Some(addr) => {
                    let same = now.map(IpAddr::V4) == Some(addr.ip());
                    let was_away = self.away.swap(!same, Ordering::SeqCst);
                    if now.is_none() {
                        return;
                    }
                    // Started while its own port was taken (the app before it had not left yet),
                    // it listens on another, which no phone knows: it goes back once that is free.
                    if same && !was_away {
                        let own = SocketAddr::new(addr.ip(), DEFAULT_PORT);
                        if addr.port() == DEFAULT_PORT
                            || tokio::net::TcpListener::bind(own).await.is_err()
                        {
                            return;
                        }
                    }
                    self.stop().await;
                    self.away.store(false, Ordering::SeqCst);
                }
                // Asking the Tailscale CLI is a process: only where an address is in sight.
                None if cfg!(unix) && now.is_none() => return,
                None => {}
            }
        }
        self.resume_with_port(allow_fallback).await;
    }

    pub async fn enable(&self) -> Result<Status> {
        self.start(true).await?;
        self.set_enabled(true)?;
        Ok(self.status())
    }

    pub async fn disable(&self) -> Result<Status> {
        self.set_enabled(false)?;
        self.stop().await;
        *locked(&self.error) = None;
        *locked(&self.shared.pairing) = None;
        Ok(self.status())
    }

    async fn start(&self, allow_fallback: bool) -> Result<()> {
        if locked(&self.running).is_some() {
            return Ok(());
        }
        *locked(&self.error) = None;
        let wanted = blocking(bind_address).await??;
        let listener = match tokio::net::TcpListener::bind(wanted).await {
            Ok(listener) => listener,
            Err(_) if allow_fallback && std::env::var_os("OROCHI_REMOTE_BIND").is_none() => {
                tokio::net::TcpListener::bind(SocketAddr::new(wanted.ip(), 0)).await?
            }
            Err(error) => bail!("cannot listen on {wanted}: {error}"),
        };
        let addr = listener.local_addr()?;
        let (stop, stopped) = watch::channel(false);
        let app = App {
            shared: self.shared.clone(),
            stop: stopped.clone(),
        };
        let router = Router::new()
            .route("/health", get(health))
            .route("/pair", post(pair).delete(unpair))
            .route("/join", post(join).get(joined).delete(unjoin))
            .route("/me", get(me))
            .route("/push", post(register_push))
            .route("/push/subscription", post(update_subscription))
            // A photo from the phone travels in the body, as base64: 8 MB of file is about 11.
            .route(
                "/rpc/{command}",
                post(rpc).layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024)),
            )
            .route("/events", get(events))
            .route("/term", get(terminal))
            .route("/media/{thread}/{sha}", get(media))
            .route("/file", get(file))
            .with_state(app);
        let proxy_task = if std::env::var_os("OROCHI_REMOTE_BIND").is_none() {
            match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, DEFAULT_PORT)).await {
                Ok(listener) => {
                    let proxy = router
                        .clone()
                        .layer(axum::middleware::from_fn(require_tailnet_user));
                    let mut wait = stopped.clone();
                    Some(tokio::spawn(async move {
                        let _ = axum::serve(
                            listener,
                            proxy.into_make_service_with_connect_info::<SocketAddr>(),
                        )
                        .with_graceful_shutdown(async move {
                            let _ = wait.wait_for(|stop| *stop).await;
                        })
                        .await;
                    }))
                }
                Err(error) => {
                    *locked(&self.error) =
                        Some(format!("Cannot start the secure mobile proxy: {error}"));
                    None
                }
            }
        } else {
            None
        };
        let mut wait = stopped;
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = wait.wait_for(|stop| *stop).await;
            })
            .await;
        });
        let poller = Arc::new(AtomicBool::new(false));
        poll(self.shared.clone(), poller.clone());
        *locked(&self.running) = Some(Running {
            addr,
            mobile_proxy: proxy_task.is_some(),
            stop,
            poller,
            task,
            proxy_task,
        });
        Ok(())
    }

    pub(crate) async fn stop(&self) {
        let running = locked(&self.running).take();
        if let Some(running) = running {
            running.poller.store(true, Ordering::SeqCst);
            let _ = running.stop.send(true);
            if let Some(task) = running.proxy_task {
                task.abort();
            }
            let mut task = running.task;
            if tokio::time::timeout(Duration::from_secs(3), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
    }

    pub fn address(&self) -> Option<SocketAddr> {
        locked(&self.running).as_ref().map(|r| r.addr)
    }

    pub fn status(&self) -> Status {
        let address = self.address();
        Status {
            enabled: self.enabled(),
            running: address.is_some(),
            address: address.map(|a| a.to_string()),
            name: self.name(),
            default_name: default_name(),
            id: self.shared.id.clone(),
            error: locked(&self.error).clone(),
            devices: {
                let mut devices = locked(&self.shared.devices);
                devices.refresh();
                devices.list.len()
            },
            clone_dir: clone_dir(&self.shared.data).map(|p| p.display().to_string()),
            login_supported: cfg!(target_os = "macos"),
            login_enabled: crate::remote_login::installed(self.data()),
            terminal_enabled: terminal_allowed(&self.shared.data),
            findable: findable(&self.shared.data),
        }
    }

    /// Chooses (or, empty, forgets) the folder phones clone into. It must already exist.
    pub fn set_clone_dir(&self, path: &str) -> Result<Status> {
        let file = projects_file(&self.shared.data);
        let path = path.trim();
        if path.is_empty() {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => return Ok(self.status()),
            }
        }
        if !Path::new(path).is_absolute() {
            bail!("The clone folder must be an absolute path");
        }
        let dir = Path::new(path)
            .canonicalize()
            .with_context(|| format!("{path} does not exist"))?;
        if !dir.is_dir() {
            bail!("{} is not a folder", dir.display());
        }
        write_private(
            &file,
            json!({ "clone_dir": dir.display().to_string() })
                .to_string()
                .as_bytes(),
        )?;
        Ok(self.status())
    }

    /// A new single-use code, valid five minutes, and the QR that carries it. Any earlier
    /// unused code is void.
    pub fn pair(&self) -> Result<Pairing> {
        let addr = self
            .address()
            .context("Mobile access is off, or has no Tailscale address")?;
        self.pair_at(addr.ip().to_string(), addr.port())
    }

    pub async fn pair_securely(&self) -> Result<Pairing> {
        if !locked(&self.running)
            .as_ref()
            .is_some_and(|running| running.mobile_proxy)
        {
            bail!("The secure mobile proxy is unavailable. Check the status in Mobile settings.");
        }
        let host = crate::tailnet::secure_mobile_host().await?;
        if !locked(&self.running)
            .as_ref()
            .is_some_and(|running| running.mobile_proxy)
        {
            bail!("Mobile access was turned off.");
        }
        self.pair_at(host, MOBILE_HTTPS_PORT)
    }

    fn pair_at(&self, host: String, port: u16) -> Result<Pairing> {
        let mut digits = [0u8; 8];
        random(&mut digits);
        let code: String = digits.iter().map(|b| char::from(b'0' + (b % 10))).collect();
        let expires_at = now_ms() + CODE_TTL_MS;
        *locked(&self.shared.pairing) = Some(Code {
            code: code.clone(),
            expires_at,
            failures: 0,
        });
        let url = format!(
            "orochi://pair?host={}&port={}&code={}&name={}&id={}",
            host,
            port,
            code,
            encode(&self.name()),
            self.shared.id
        );
        let svg = qrcode::QrCode::new(url.as_bytes())?
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(240, 240)
            .quiet_zone(true)
            .dark_color(qrcode::render::svg::Color("#000000"))
            .light_color(qrcode::render::svg::Color("#ffffff"))
            .build();
        Ok(Pairing {
            svg,
            code,
            expires_at,
            url,
            host,
            port,
            name: self.name(),
            id: self.shared.id.clone(),
        })
    }

    /// Lets a test see a code run out without waiting five minutes.
    #[doc(hidden)]
    pub fn expire_pairing(&self) {
        if let Some(code) = locked(&self.shared.pairing).as_mut() {
            code.expires_at = 0;
        }
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        let mut devices = locked(&self.shared.devices);
        devices.refresh();
        devices
            .list
            .iter()
            .map(|d| DeviceView {
                id: d.id.clone(),
                name: d.name.clone(),
                paired_at: d.paired_at,
                last_seen: devices.seen.get(&d.id).copied(),
                computer: d.computer,
            })
            .collect()
    }

    pub fn revoke(&self, id: &str) -> Result<bool> {
        revoke_device(&self.shared, id)
    }
}

fn revoke_device(shared: &Shared, id: &str) -> Result<bool> {
    let mut devices = locked(&shared.devices);
    devices.refresh();
    let Some(index) = devices.list.iter().position(|device| device.id == id) else {
        return Ok(false);
    };
    let removed = devices.list.remove(index);
    if let Err(error) = devices.save() {
        devices.list.insert(index, removed);
        return Err(error);
    }
    if let Some(push) = removed.push_id {
        let _ = orochi::notify::remove_phone(&shared.data, &push);
    }
    Ok(true)
}

async fn unpair(State(app): State<App>, headers: HeaderMap) -> Response {
    let Some(device) = authenticate(&app, &headers, None) else {
        return unauthorized();
    };
    match revoke_device(&app.shared, &device.id) {
        Ok(_) => axum::Json(json!({ "ok": true })).into_response(),
        Err(error) => failure(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| anyhow!("{e}"))
}

// ---- the change poller -------------------------------------------------------------------

/// One reader of the change feed for every connected phone, on a connection and cursor of its
/// own: sharing the window's would take the changes the window is waiting for.
fn poll(shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let Ok(mut client) = Client::open(&shared.data) else {
            return;
        };
        // What is already there is not news; `hello` tells a phone to read everything.
        let _ = client.changed();
        let mut prompts: Option<Vec<String>> = None;
        let mut tick = 0u32;
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(250));
            tick += 1;
            let listening = shared.events.receiver_count() > 0;
            if let Ok(threads) = client.changed()
                && listening
                && !threads.is_empty()
            {
                let threads: Vec<String> = threads.into_iter().collect();
                let _ = shared
                    .events
                    .send(json!({"type": "changed", "threads": threads}).to_string());
            }
            if listening
                && tick.is_multiple_of(4)
                && let Ok(open) = client.open_prompts()
            {
                let ids: Vec<String> = open.into_iter().map(|p| p.id).collect();
                if prompts.as_ref().is_some_and(|before| *before != ids) {
                    let _ = shared.events.send(json!({"type": "prompts"}).to_string());
                }
                prompts = Some(ids);
            }
        }
    });
}

// ---- routes ------------------------------------------------------------------------------

fn failure(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "error": message }))).into_response()
}

fn unauthorized() -> Response {
    failure(StatusCode::UNAUTHORIZED, "unauthorized")
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_owned())
}

/// The paired device a request is from. `query` allows `?token=` for the routes a player or an
/// image view fetches without being able to set a header.
fn authenticate(
    app: &App,
    headers: &HeaderMap,
    query: Option<&HashMap<String, String>>,
) -> Option<Stored> {
    let token = bearer(headers).or_else(|| query.and_then(|q| q.get("token").cloned()))?;
    locked(&app.shared.devices).find(&token)
}

async fn health(State(app): State<App>) -> Response {
    axum::Json(json!({
        "ok": true,
        "name": locked(&app.shared.name).clone(),
        "id": app.shared.id,
        "version": env!("CARGO_PKG_VERSION"),
        "join": findable(&app.shared.data),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PairBody {
    #[serde(default)]
    code: String,
    /// "computer" from another desktop.
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    device: String,
    /// The phone's stable id for this install; see `Stored::device_id`.
    #[serde(default)]
    device_id: Option<String>,
    /// The phone's push id, when it has notifications on.
    #[serde(default)]
    push_id: Option<String>,
}

// Serve strips incoming identity headers and sets its own for authenticated tailnet users.
// Requests from the public internet won't have this header, even if Funnel is later enabled.
async fn require_tailnet_user(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if request
        .headers()
        .get("tailscale-user-login")
        .is_none_or(|login| login.is_empty())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

async fn pair(State(app): State<App>, body: Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<PairBody>(&body) else {
        return failure(StatusCode::BAD_REQUEST, "expected {code, device}");
    };
    {
        let mut pairing = locked(&app.shared.pairing);
        let accepted = match pairing.as_mut() {
            Some(open) if open.expires_at > now_ms() => {
                if same(open.code.as_bytes(), body.code.trim().as_bytes()) {
                    true
                } else {
                    open.failures += 1;
                    if open.failures >= CODE_FAILURES {
                        *pairing = None;
                    }
                    false
                }
            }
            Some(_) => {
                *pairing = None;
                false
            }
            None => false,
        };
        if !accepted {
            return failure(StatusCode::UNAUTHORIZED, "invalid or expired code");
        }
        *pairing = None;
    }
    admit(&app, body, false)
}

/// Whether a request is a program's own. A page in a browser on that computer cannot ask: a
/// browser names the page it is from, or, where a name was pointed at this address, that name.
fn direct(headers: &HeaderMap) -> bool {
    !headers.contains_key(header::ORIGIN)
        && !headers.contains_key("sec-fetch-site")
        && headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .is_some_and(|host| host.parse::<SocketAddr>().is_ok())
}

fn refused() -> Response {
    failure(StatusCode::FORBIDDEN, "not allowed")
}

/// Another of the person's computers asking to be let in with no link. Only where the person
/// turned that on here, only from a computer Tailscale says is theirs (`tailnet.rs`), one at a
/// time, and nothing is given out until they approve it here beside the number both show.
async fn join(
    State(app): State<App>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !direct(&headers) || !findable(&app.shared.data) {
        return refused();
    }
    let Ok(body) = serde_json::from_slice::<PairBody>(&body) else {
        return failure(StatusCode::BAD_REQUEST, "expected {device, device_id}");
    };
    match crate::tailnet::is_mine(from.ip()).await {
        Ok(true) => {}
        Ok(false) => return refused(),
        Err(error) => return failure(StatusCode::SERVICE_UNAVAILABLE, &error.to_string()),
    }
    let mut asking = locked(&app.shared.asking);
    if asking.as_ref().is_some_and(|a| !a.over(&app.shared.data)) {
        return failure(StatusCode::CONFLICT, "another computer is asking");
    }
    let (mut secret, mut id, mut number) = ([0u8; 32], [0u8; 8], [0u8; 8]);
    random(&mut secret);
    random(&mut id);
    random(&mut number);
    let name: String = body
        .device
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let ask = Ask {
        id: hex(&id),
        secret: hex(&secret),
        number: format!("{:06}", u64::from_le_bytes(number) % 1_000_000),
        name: if name.trim().is_empty() {
            from.ip().to_string()
        } else {
            name
        },
        body,
        expires_at: now_ms() + ASK_TTL_MS,
        allowed: None,
    };
    let told = json!({ "secret": ask.secret, "number": ask.number });
    *asking = Some(ask);
    axum::Json(told).into_response()
}

/// What became of a request, to the one who made it: 202 while the person has not answered, the
/// token once they approved it.
async fn joined(State(app): State<App>, headers: HeaderMap) -> Response {
    if !direct(&headers) {
        return refused();
    }
    let Some(secret) = bearer(&headers) else {
        return unauthorized();
    };
    let body = {
        let mut asking = locked(&app.shared.asking);
        let Some(ask) = asking
            .as_ref()
            .filter(|a| same(a.secret.as_bytes(), secret.as_bytes()))
        else {
            return failure(StatusCode::GONE, "no longer waiting");
        };
        if ask.over(&app.shared.data) {
            *asking = None;
            return failure(StatusCode::GONE, "no longer waiting");
        }
        match ask.allowed {
            None => return StatusCode::ACCEPTED.into_response(),
            Some(false) => {
                *asking = None;
                return refused();
            }
            Some(true) => asking.take().expect("checked above").body,
        }
    };
    admit(&app, body, true)
}

/// The asker gave up.
async fn unjoin(State(app): State<App>, headers: HeaderMap) -> Response {
    let secret = bearer(&headers).unwrap_or_default();
    let mut asking = locked(&app.shared.asking);
    if direct(&headers)
        && asking
            .as_ref()
            .is_some_and(|a| same(a.secret.as_bytes(), secret.as_bytes()))
    {
        *asking = None;
    }
    StatusCode::NO_CONTENT.into_response()
}

fn admit(app: &App, body: PairBody, computer: bool) -> Response {
    let mut secret = [0u8; 32];
    random(&mut secret);
    let token = hex(&secret);
    let mut id = [0u8; 8];
    random(&mut id);
    let name: String = body.device.trim().chars().take(64).collect();
    let stored = Stored {
        id: hex(&id),
        name: if name.is_empty() {
            "phone".into()
        } else {
            name
        },
        token_hash: token_hash(&token),
        paired_at: now_ms(),
        device_id: body
            .device_id
            .as_deref()
            .map(str::trim)
            .filter(|d| {
                (8..=64).contains(&d.len())
                    && d.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .map(str::to_owned),
        push_id: body
            .push_id
            .as_deref()
            .map(str::trim)
            .filter(|p| orochi::notify::valid_push_id(p))
            .map(str::to_owned),
        push_subscription: None,
        computer: computer || body.kind.as_deref() == Some("computer"),
    };
    let mut devices = locked(&app.shared.devices);
    devices.refresh();
    let before = devices.list.clone();
    // The same install pairing again replaces its earlier row (and so that token), never
    // another phone's: nothing is guessed from the name.
    if let Some(id) = &stored.device_id {
        for old in devices
            .list
            .iter()
            .filter(|d| d.device_id.as_deref() == Some(id.as_str()))
        {
            if let Some(push) = &old.push_id {
                let _ = orochi::notify::remove_phone(&app.shared.data, push);
            }
        }
        devices
            .list
            .retain(|d| d.device_id.as_deref() != Some(id.as_str()));
    }
    devices.list.push(stored.clone());
    if let Err(error) = devices.save() {
        devices.list = before;
        return failure(StatusCode::INTERNAL_SERVER_ERROR, &format!("{error:#}"));
    }
    if let Some(push) = &stored.push_id {
        let _ = orochi::notify::add_phone(&app.shared.data, push, &stored.name);
    }
    axum::Json(
        json!({ "token": token, "name": locked(&app.shared.name).clone(), "id": app.shared.id }),
    )
    .into_response()
}

#[derive(Deserialize)]
struct PushBody {
    push_id: String,
}

/// A paired phone gives (or changes) the id notices are addressed to: it only learns it once
/// the app has notification permission, which is after it paired.
async fn register_push(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(device) = authenticate(&app, &headers, None) else {
        return unauthorized();
    };
    let Ok(body) = serde_json::from_slice::<PushBody>(&body) else {
        return failure(StatusCode::BAD_REQUEST, "expected {push_id}");
    };
    let id = body.push_id.trim();
    if !orochi::notify::valid_push_id(id) {
        return failure(StatusCode::BAD_REQUEST, "that is not a push id");
    }
    let mut devices = locked(&app.shared.devices);
    devices.refresh();
    let Some(row) = devices.list.iter_mut().find(|d| d.id == device.id) else {
        return unauthorized();
    };
    if let Some(old) = row.push_id.replace(id.to_owned())
        && old != id
    {
        let _ = orochi::notify::remove_phone(&app.shared.data, &old);
    }
    let name = row.name.clone();
    if let Err(error) = devices.save() {
        return failure(StatusCode::INTERNAL_SERVER_ERROR, &format!("{error:#}"));
    }
    let _ = orochi::notify::add_phone(&app.shared.data, id, &name);
    axum::Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct SubscriptionBody {
    subscription: Option<orochi::notify::work::Subscription>,
}

async fn update_subscription(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(device) = authenticate(&app, &headers, None) else {
        return unauthorized();
    };
    let Ok(body) = serde_json::from_slice::<SubscriptionBody>(&body) else {
        return failure(StatusCode::BAD_REQUEST, "invalid subscription");
    };
    if let Some(subscription) = &body.subscription {
        let (config, data) = locked(&app.shared.client).paths();
        let enabled = orochi::config::Config::load(&config).and_then(|config| {
            orochi::notify::work::require_app(&config, subscription.app_id)?;
            anyhow::ensure!(
                orochi::notify::key::source(&data, &config.notify).is_some(),
                "OneSignal key is not configured",
            );
            Ok(())
        });
        if let Err(error) = enabled {
            return failure(StatusCode::CONFLICT, &error.to_string());
        }
        if subscription.id.is_nil() {
            return failure(StatusCode::BAD_REQUEST, "invalid subscription");
        }
    }
    let mut devices = locked(&app.shared.devices);
    devices.refresh();
    let before = devices.list.clone();
    let Some(row) = devices.list.iter_mut().find(|d| d.id == device.id) else {
        return unauthorized();
    };
    if row.push_subscription == body.subscription && row.push_id.is_none() {
        return axum::Json(json!({ "ok": true })).into_response();
    }
    row.push_subscription = body.subscription;
    let old_alias = row.push_id.take();
    if let Err(error) = devices.save() {
        devices.list = before;
        return failure(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string());
    }
    if let Some(old_alias) = old_alias {
        let _ = orochi::notify::remove_phone(&app.shared.data, &old_alias);
    }
    axum::Json(json!({ "ok": true })).into_response()
}

async fn me(State(app): State<App>, headers: HeaderMap) -> Response {
    match authenticate(&app, &headers, None) {
        Some(device) => axum::Json(json!({
            "device": device.name,
            "paired_at": device.paired_at,
            "id": app.shared.id,
            "name": locked(&app.shared.name).clone(),
        }))
        .into_response(),
        None => unauthorized(),
    }
}

struct Failure(StatusCode, String);

impl Failure {
    fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
    }
}

fn text(args: &Value, name: &str) -> Result<String, Failure> {
    args[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Failure::bad(format!("`{name}` is needed")))
}

fn maybe(args: &Value, name: &str) -> Option<String> {
    args[name].as_str().map(str::to_owned)
}

fn flag(args: &Value, name: &str) -> bool {
    args[name].as_bool().unwrap_or(false)
}

fn number(args: &Value, name: &str) -> Result<i64, Failure> {
    args[name]
        .as_i64()
        .ok_or_else(|| Failure::bad(format!("`{name}` is needed")))
}

/// The files a phone's message carries. A phone has no files on this machine, so it can name
/// only what it uploaded to this conversation; any other path is refused, never attached.
fn uploads(client: &Client, thread: &str, args: &Value) -> Result<Vec<PathBuf>, Failure> {
    let Some(files) = args["files"].as_array() else {
        return Ok(Vec::new());
    };
    files
        .iter()
        .map(|file| {
            let path = PathBuf::from(
                file.as_str()
                    .ok_or_else(|| Failure::bad("`files` are paths"))?,
            );
            if client.is_upload(thread, &path) {
                Ok(path)
            } else {
                Err(Failure::bad(
                    "only a file uploaded to this conversation can be attached",
                ))
            }
        })
        .collect()
}

fn value<T: Serialize>(result: Result<T>) -> Result<Value, Failure> {
    Ok(serde_json::to_value(result?).map_err(|e| anyhow!(e))?)
}

fn call(
    client: &mut Client,
    shared: &Shared,
    command: &str,
    args: &Value,
) -> Result<Value, Failure> {
    let thread = || text(args, "thread");
    match command {
        "sidebar" => value(client.sidebar(
            number(args, "limit").unwrap_or(50).max(0) as usize,
            flag(args, "archived"),
        )),
        // Another computer's window reads a part, as this one's does; a phone from before
        // `conversation` names no part and is answered whole.
        "thread" => {
            let part = |name: &str| number(args, name).ok();
            let span = orochi::activity::Span {
                from: part("from"),
                before: part("before"),
                tail: part("tail").map(|rows| rows.max(0) as usize),
                from_seq: part("fromSeq"),
                before_seq: part("beforeSeq"),
            };
            let since = part("since");
            if since.is_none()
                && span.from.is_none()
                && span.before.is_none()
                && span.tail.is_none()
            {
                value(client.thread(&text(args, "id")?))
            } else {
                value(client.thread_span(&text(args, "id")?, since, span))
            }
        }
        "artifact" => {
            let request = serde_json::from_value(args["request"].clone())
                .map_err(|error| Failure::bad(error.to_string()))?;
            value(client.artifact(&thread()?, request))
        }
        "conversation" => match number(args, "before") {
            Ok(before) => value(crate::conversation::earlier(
                client,
                &text(args, "id")?,
                before,
                number(args, "before_seq").ok(),
            )),
            Err(_) => value(crate::conversation::read(
                client,
                &mut locked(&shared.told),
                &text(args, "id")?,
                maybe(args, "have").as_deref(),
            )),
        },
        "item" => value(client.item(&thread()?, number(args, "seq")?)),
        "patch" => value(client.patch(number(args, "id")?)),
        "room" => value(client.room(&thread()?)),
        "chatter" => value(client.chatter(number(args, "since").unwrap_or(0), 60)),
        "members" => value(client.members(&thread()?)),
        "rename_member" => {
            value(client.rename_member(&thread()?, &text(args, "member")?, &text(args, "name")?))
        }
        "mentions" => value(client.mentions()),
        "team" => match maybe(args, "section") {
            Some(section) => {
                value(client.work_page(&thread()?, &section, args["page"].as_i64().unwrap_or(1)))
            }
            None => value(client.team(&thread()?)),
        },
        "board" => value(client.board(&thread()?)),
        "boards" => value(client.boards()),
        "open_prompts" => value(client.open_prompts()),
        "live_seats" => value(client.live_seats()),
        "live_tasks" => value(client.live_tasks()),
        "search" => value(client.search(&text(args, "query")?)),
        "agents" => value(client.agents()),
        "insights" => value(client.insights()),
        "residents" => value(client.residents()),
        "routines" => value(client.routines()),
        "routine_firings" => value(client.routine_firings(&text(args, "id")?)),
        "notices" => value(client.notices(flag(args, "unread"))),
        "work_notices" => value(client.work_notices()),
        "work_notice" => value(client.work_notice(number(args, "id")?)),
        "see_work_notice" => value(client.see_work_notice(number(args, "id")?)),
        "keeper" => value(client.keeper()),
        // What a phone may do to a routine is to run, pause or resume it, and allow or
        // decline what an agent proposed in the conversation; deleting one stays at the window.
        "routine_action" => {
            let action = text(args, "action")?;
            if !matches!(
                action.as_str(),
                "run" | "pause" | "resume" | "approve" | "decline"
            ) {
                return Err(Failure::bad(
                    "a phone can run, pause, resume, allow or decline a routine",
                ));
            }
            value(client.routine_action(&shared.binary, &text(args, "id")?, &action))
        }
        "read_notices" => value(client.read_notices(args.get("id").and_then(Value::as_i64))),
        "resident_add" => {
            let made = client.resident_add(
                &text(args, "name")?,
                args.get("instruction")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                args.get("language").and_then(Value::as_str),
            );
            if made.is_ok() {
                client.ensure_keeper(&shared.binary);
            }
            value(made)
        }
        // The phone pauses or resumes a resident, its one switch for everything the resident
        // has scheduled; deleting one stays at the window.
        "resident_action" => {
            let action = text(args, "action")?;
            if !matches!(action.as_str(), "pause" | "resume") {
                return Err(Failure::bad("a phone can pause or resume a resident"));
            }
            value(client.resident_action(&text(args, "name")?, &action))
        }
        "resident_policy" => value(client.resident_policy()),
        "save_resident_policy" => {
            value(client.save_resident_policy(&text(args, "name")?, &text(args, "policy")?))
        }
        "folders" => value(client.folders()),
        "git_overview" => value(client.git_overview(&thread()?)),
        "git_show" => value(client.git_show(&thread()?, &text(args, "hash")?)),
        "tree_files" => value(client.tree_files(&thread()?, &text(args, "scope")?)),
        "tree_patch" => {
            value(client.tree_patch(&thread()?, &text(args, "scope")?, &text(args, "path")?))
        }
        "tree_list" => value(client.tree_list(&thread()?, &text(args, "dir")?)),
        "tree_read" => value(client.tree_read(&thread()?, &text(args, "path")?)),
        "tree_media" => value(client.tree_media(&thread()?, &text(args, "path")?)),
        "locate_paths" => {
            let paths: Vec<crate::files::Written> =
                serde_json::from_value(args["paths"].clone())
                    .map_err(|_| Failure::bad("`paths` is needed"))?;
            value(
                client
                    .cwd(&thread()?)
                    .map(|cwd| crate::files::locate_all(&cwd, &paths)),
            )
        }
        "tree_find" => value(client.tree_find(
            &thread()?,
            &text(args, "query")?,
            &text(args, "by")?,
            number(args, "limit").unwrap_or(50).clamp(1, 500) as usize,
        )),
        "watch" => value(client.watch(&thread()?)),
        "agent_icons" => {
            let scratch = std::env::temp_dir().join("orochi-desktop");
            let _ = std::fs::create_dir_all(&scratch);
            Ok(serde_json::to_value(crate::view::agent_icons(&scratch)).unwrap_or(Value::Null))
        }
        "send" => {
            let thread = thread()?;
            let files = uploads(client, &thread, args)?;
            value(client.send_with(&thread, &text(args, "text")?, &files))
        }
        "reply" => {
            let thread = thread()?;
            let files = uploads(client, &thread, args)?;
            value(client.reply_with(&thread, &text(args, "root")?, &text(args, "text")?, &files))
        }
        "say" => {
            let thread = thread()?;
            let files = uploads(client, &thread, args)?;
            value(client.say_with(
                &thread,
                maybe(args, "to").as_deref(),
                &text(args, "text")?,
                maybe(args, "member").as_deref(),
                &files,
                flag(args, "also_channel"),
            ))
        }
        "keep_upload" => {
            let bytes = orochi::media::decode_base64(&text(args, "data")?)
                .ok_or_else(|| Failure::bad("the file could not be read"))?;
            value(client.keep_upload(&thread()?, &text(args, "name")?, &bytes))
        }
        "answer" => value(client.answer(&text(args, "prompt")?, maybe(args, "option").as_deref())),
        "interrupt" => value(client.interrupt(&thread()?)),
        "cancel_wait" => value(client.cancel_wait(&thread()?, number(args, "since")?)),
        "task_add" => value(client.task_add(&thread()?, &text(args, "title")?)),
        "task_set" => value(client.task_set(
            &thread()?,
            number(args, "n")?,
            maybe(args, "title").as_deref(),
            maybe(args, "status").as_deref(),
        )),
        "task_delete" => value(client.task_delete(&thread()?, number(args, "n")?)),
        "task_ask" => value(client.task_ask(&thread()?, number(args, "n")?, &text(args, "text")?)),
        "set_level" => value(client.set_level(&thread()?, &text(args, "level")?)),
        "stop_request" => value(client.stop_request(&thread()?, &text(args, "turn")?)),
        "stop_seat" => value(client.stop_seat(&thread()?, maybe(args, "seat").as_deref())),
        "seen" => value(
            client.seen(
                &thread()?,
                args.get("notifications")
                    .and_then(Value::as_bool)
                    .unwrap_or_default(),
            ),
        ),
        "see_mentions" => value(client.see_mentions(&thread()?)),
        // Where a project's conversations may run: read so the phone can choose among the
        // places already made. Making a sandbox (`place`) stays at the window.
        "placement" => {
            let known = known_folder(client, &text(args, "root")?)?;
            value(client.placement(Path::new(&known.root)))
        }
        "new_thread" => {
            // The phone may start a thread only where the window already knows a project:
            // it cannot make the desktop record a thread in an arbitrary folder.
            let known = known_folder(client, &text(args, "root")?)?;
            value(client.new_thread(
                Path::new(&known.root),
                flag(args, "worktree"),
                maybe(args, "sandbox").as_deref(),
            ))
        }
        "browse" => browse(shared, maybe(args, "path")),
        "add_project" => {
            let root = reachable(&shared.data, Path::new(&text(args, "root")?))?;
            let id = client.add_project(&root)?;
            Ok(json!({ "id": id, "root": root.display().to_string() }))
        }
        "ensure_host" => {
            let thread = thread()?;
            if !client.needs_host(&thread)? {
                return Ok(Value::Bool(false));
            }
            let (config, data) = client.paths();
            crate::view::start_host(&shared.binary, &config, &data, &thread)?;
            Ok(Value::Bool(true))
        }
        "rename_thread" => value(client.rename_thread(&thread()?, &text(args, "title")?)),
        "pin_thread" => value(client.pin_thread(&thread()?, flag(args, "pinned"))),
        "archive_thread" => value(client.archive_thread(&thread()?, flag(args, "archived"))),
        "set_route" => value(client.set_route(&thread()?, maybe(args, "route").as_deref())),
        "comment" => {
            let comments: Vec<(String, u64, String)> =
                serde_json::from_value(args["comments"].clone())
                    .map_err(|_| Failure::bad("`comments` is needed"))?;
            value(client.comment(&thread()?, &comments))
        }
        _ => Err(Failure(StatusCode::NOT_FOUND, "unknown command".into())),
    }
}

/// Below this a compressed answer saves nothing worth the work.
const COMPRESS_FROM: usize = 1_400;

/// The result as JSON, compressed where the phone takes it (its HTTP stack asks by itself).
async fn answer(headers: &HeaderMap, result: Value) -> Response {
    let takes = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|one| {
                let mut parts = one.split(';').map(str::trim);
                parts.next() == Some("gzip") && parts.next() != Some("q=0")
            })
        });
    let packed = blocking(move || -> Result<(Vec<u8>, bool)> {
        let plain = serde_json::to_vec(&result)?;
        if !takes || plain.len() < COMPRESS_FROM {
            return Ok((plain, false));
        }
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(4));
        std::io::Write::write_all(&mut gzip, &plain)?;
        Ok((gzip.finish()?, true))
    })
    .await
    .and_then(|packed| packed);
    match packed {
        Ok((body, gzip)) => {
            let mut response = (
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::VARY, "Accept-Encoding"),
                ],
                body,
            )
                .into_response();
            if gzip {
                response.headers_mut().insert(
                    header::CONTENT_ENCODING,
                    axum::http::HeaderValue::from_static("gzip"),
                );
            }
            response
        }
        Err(error) => failure(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

async fn rpc(
    State(app): State<App>,
    UrlPath(command): UrlPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(phone) = authenticate(&app, &headers, None) else {
        return unauthorized();
    };
    if !whitelisted(&command) {
        return failure(StatusCode::NOT_FOUND, "unknown command");
    }
    let args = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(args) if args.is_object() => args,
            _ => return failure(StatusCode::BAD_REQUEST, "the body must be a JSON object"),
        }
    };
    match call_rpc(app.shared.clone(), &command, args, phone.id).await {
        Ok(result) => {
            if command == "answer" {
                let _ = app
                    .shared
                    .events
                    .send(json!({"type": "prompts"}).to_string());
            }
            answer(&headers, result).await
        }
        Err(Failure(status, message)) => failure(status, &message),
    }
}

async fn call_rpc(
    shared: Arc<Shared>,
    name: &str,
    args: Value,
    phone: String,
) -> Result<Value, Failure> {
    use orochi::github::templates;
    // Network operations stay off the window's connection while they run.
    match name {
        "github_templates" => value(templates::search(&shared.data, &text(&args, "query")?).await),
        "github_account_templates" => value(templates::for_account(&shared.data).await),
        "clone_project_template" => {
            let allowed = clone_dir(&shared.data).ok_or_else(|| {
                Failure::bad(
                    "choose the clone folder in Settings → Orochi mobile app on the desktop first",
                )
            })?;
            let parent = PathBuf::from(text(&args, "parent")?)
                .canonicalize()
                .map_err(|_| Failure::bad("that folder does not exist"))?;
            if !parent.is_dir() || !parent.starts_with(allowed) {
                return Err(Failure::bad(
                    "choose a destination inside the desktop's clone folder",
                ));
            }
            let template = text(&args, "template")?;
            let name = text(&args, "name")?;
            let root = templates::clone_local(
                &shared.data,
                &template,
                flag(&args, "private"),
                &parent,
                &name,
            )
            .await
            .map_err(|error| Failure::bad(format!("{error:#}")))?;
            let id = locked(&shared.client).add_project(&root)?;
            Ok(json!({ "id": id, "root": root, "name": name }))
        }
        "browser" | "browser_tab" => {
            let tab = (name == "browser_tab")
                .then(|| text(&args, "tab"))
                .transpose()?;
            tokio::task::spawn_blocking(move || own_tab(&shared, &args, tab.as_deref()))
                .await
                .map_err(|_| {
                    Failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "the command failed".into(),
                    )
                })?
        }
        "agent_pages" | "agent_frame" | "agent_act" | "agent_unwatch" | "simulators"
        | "simulator_frame" | "simulator_input" => {
            let name = name.to_owned();
            tokio::task::spawn_blocking(move || watching(&shared, &name, &args, &phone))
                .await
                .map_err(|_| {
                    Failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "the command failed".into(),
                    )
                })?
        }
        name => {
            let name = name.to_owned();
            tokio::task::spawn_blocking(move || {
                if name == "board_issues" {
                    let (data,root)={
                        let client=locked(&shared.client);
                        (client.paths().1,client.cwd(&text(&args,"thread")?)?)
                    };
                    return value(crate::view::board_issues(&data,&root,maybe(&args,"link").as_deref()));
                }
                if name == "sandbox_status" {
                    // Resolve only the conversation's own sandbox. Release the client before
                    // asking Incus so a slow VM cannot hold up chat and approvals.
                    let ((config, data), place) = {
                        let client = locked(&shared.client);
                        let cwd = client.cwd(&text(&args, "thread")?)?;
                        (client.paths(), client.placement(&cwd)?)
                    };
                    let Some(name) = place.name.filter(|_| place.mode != "host") else {
                        return Ok(Value::Null);
                    };
                    let screen = crate::view::sandboxes(&config, &data, Some(&name))?;
                    let row = screen.projects.first();
                    let status = if screen.client == "lima" && screen.vm.as_deref() == Some("Stopped") {
                        "stopped"
                    } else if !screen.reachable {
                        "unreachable"
                    } else {
                        row.map_or("missing", |p| p.status.as_str())
                    };
                    let live = row.filter(|_| status == "running");
                    return Ok(json!({
                        "name": name, "mode": place.mode, "tier": place.tier, "docker": place.docker,
                        "status": status, "vm": screen.vm, "client": screen.client,
                        "busy": row.is_some_and(|p| p.busy),
                        "address": live.and_then(|p| p.address.as_ref()),
                        "focused": live.map_or(&[][..], |p| p.focused.as_slice()),
                        "url": live.map(|p| &p.url),
                    }));
                }
                if name == "clone_project" {
                    return clone_project(&shared, &args);
                }
                let mut client = locked(&shared.client);
                call(&mut client, &shared, &name, &args)
            })
            .await
            .map_err(|_| {
                Failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the command failed".into(),
                )
            })?
        }
    }
}
// ---- what agents drive, seen from the phone --------------------------------------------------
// The window's Agents' browser and Simulator tabs, for the phone: the pages agents' browsers
// are on and frames of them, and screenshots of this Mac's simulators. Input requires a conversation.

/// The phone's own scope at the broker, beside the window's `user:<thread>:<tab>` ones.
const PHONE_SCOPE: &str = "user:phone:watch";

fn watching(shared: &Shared, name: &str, args: &Value, _phone: &str) -> Result<Value, Failure> {
    let (config_path, root) = {
        let client = locked(&shared.client);
        let root = match maybe(args, "thread") {
            Some(thread) => Some(
                client
                    .cwd(&thread)
                    .map_err(|e| Failure::bad(format!("{e:#}")))?
                    .canonicalize()
                    .map_err(|e| Failure::bad(e.to_string()))?,
            ),
            None => None,
        };
        (client.paths().0, root)
    };
    let config = orochi::config::Config::load(&config_path).unwrap_or_default();
    match name {
        "simulators" => {
            let listed = crate::view::simulators_for(&config_path, &shared.data, root.as_deref())
                .map_err(|e| Failure::bad(format!("{e:#}")))?;
            let mut devices: Vec<Value> = listed.as_array().cloned().unwrap_or_default();
            if root.is_some() {
                devices.retain(|d| d["mine"].as_bool() == Some(true));
                #[cfg(unix)]
                for device in &mut devices {
                    device["interactive"] = json!(if device["platform"] == "android" {
                        config.android.enabled
                    } else {
                        config.simulator.enabled
                            && orochi::simulator::find_serve_sim(&config.simulator, &shared.data)
                                .is_some()
                    });
                }
            }
            Ok(Value::Array(devices))
        }
        #[cfg(unix)]
        "simulator_input" => {
            let root = root.ok_or_else(|| Failure::bad("name a conversation"))?;
            let device = text(args, "device")?;
            let input = serde_json::from_value(args["input"].clone())
                .map_err(|_| Failure::bad("invalid simulator input"))?;
            let _guard = locked(&shared.simulator_input);
            let listed = crate::view::simulators_for(&config_path, &shared.data, Some(&root))
                .map_err(|e| Failure::bad(e.to_string()))?;
            if !listed.as_array().is_some_and(|all| {
                all.iter()
                    .any(|d| d["mine"] == true && d["state"] == "Booted" && d["udid"] == device)
            }) {
                return Err(Failure::bad("device unavailable in this conversation"));
            }
            value(orochi::simulator::phone::apply(
                &config,
                &shared.data,
                &device,
                _phone,
                input,
            ))
        }
        "simulator_frame" => {
            let device = text(args, "device")?;
            let image = crate::view::simulator_screenshot(&config_path, &device)
                .map_err(|e| Failure::bad(format!("{e:#}")))?;
            Ok(json!({ "image": image }))
        }
        tool => {
            #[cfg(unix)]
            {
                // Whose page it is comes before anything else about it.
                let act = (tool == "agent_act")
                    .then(|| agent_act(shared, args))
                    .transpose()?;
                if !config.browser.enabled {
                    return Ok(json!({ "agents": [], "off": true }));
                }
                let thread = maybe(args, "thread");
                let (tool, args) = match tool {
                    "agent_pages" => ("view_agents", json!({})),
                    "agent_frame" => (
                        "view_frame",
                        json!({
                            "watch": text(args, "agent")?,
                            "since": args.get("since").cloned().unwrap_or(Value::Null),
                            "width": args.get("width").and_then(Value::as_u64).unwrap_or(390).clamp(200, 2000),
                            "height": args.get("height").and_then(Value::as_u64).unwrap_or(700).clamp(200, 3000),
                            // The page itself, opened on the phone: it takes the phone's size
                            // while it is looked at there. A thumbnail asks for no such thing.
                            "fit": args.get("fit") == Some(&Value::Bool(true)),
                            "phone": true,
                            "ratio": 2,
                        }),
                    ),
                    "agent_act" => act.expect("asked for above"),
                    _ => ("view_unwatch", json!({ "watch": text(args, "agent")? })),
                };
                orochi::browser::register(&shared.data, shared.binary.clone(), &config.browser)
                    .map_err(|e| Failure::bad(format!("{e:#}")))?;
                let mut client = orochi::browser::Client::open(&shared.binary, &shared.data)
                    .map_err(|e| Failure::bad(format!("{e:#}")))?;
                let reply = client
                    .call(&orochi::browser::broker::Request {
                        scope: if tool == "view_close_page" {
                            format!("user:{}:phone", thread.as_deref().unwrap_or_default())
                        } else {
                            PHONE_SCOPE.into()
                        },
                        tool: tool.into(),
                        args,
                        read_only: false,
                        cwd: None,
                    })
                    .map_err(|e| Failure::bad(format!("{e:#}")))?;
                let said = reply["content"][0]["text"].as_str().unwrap_or("");
                if reply["isError"] == true {
                    return Err(Failure::bad(said.to_owned()));
                }
                let mut answer: Value =
                    serde_json::from_str(said).map_err(|e| Failure::bad(e.to_string()))?;
                if let (Some(thread), Some(agents)) = (&thread, answer["agents"].as_array_mut()) {
                    locked(&shared.client)
                        .own_agents(thread, agents)
                        .map_err(|e| Failure::bad(format!("{e:#}")))?;
                    agents.retain(|a| a["mine"] == true);
                }
                Ok(answer)
            }
            #[cfg(not(unix))]
            {
                let _ = (tool, config, args);
                Ok(json!({ "agents": [], "off": true }))
            }
        }
    }
}

/// What a person does in an agent's page from the phone, as in the window: the page of an agent of
/// the conversation they are in, and no other.
#[cfg(unix)]
fn agent_act(shared: &Shared, args: &Value) -> Result<(&'static str, Value), Failure> {
    let asked = text(args, "tool")?;
    let tool = [
        "view_navigate",
        "view_back",
        "view_forward",
        "view_reload",
        "view_input",
        "view_dialog",
        "view_handoff_done",
        "view_close",
    ]
    .into_iter()
    .find(|tool| *tool == asked)
    .ok_or_else(|| Failure::bad(format!("{asked} is not done to an agent's page")))?;
    let agent = text(args, "agent")?;
    let mut of = [json!({ "scope": agent })];
    locked(&shared.client)
        .own_agents(&text(args, "thread")?, &mut of)
        .map_err(|e| Failure::bad(format!("{e:#}")))?;
    if of[0]["mine"] != true {
        return Err(Failure::bad("that page is another conversation's"));
    }
    let mut given = args.get("args").cloned().unwrap_or_else(|| json!({}));
    let Some(fields) = given.as_object_mut() else {
        return Err(Failure::bad("`args` must be an object"));
    };
    fields.insert("watch".into(), json!(agent));
    Ok((
        if tool == "view_close" {
            "view_close_page"
        } else {
            tool
        },
        given,
    ))
}

/// What the phone's own tab may be asked: the window tab's calls, less a preview (which serves a
/// folder of this Mac) and an agent's page (`agent_frame`, `agent_act`).
const OWN_TAB: &[&str] = &[
    "view_open",
    "view_navigate",
    "view_back",
    "view_forward",
    "view_reload",
    "view_resize",
    "view_frame",
    "view_input",
    "view_dialog",
    "view_unwatch",
    "view_close",
];

// Old phones have one tab. New phones use a separate command so an older
// desktop cannot silently route every tab to the same page.
fn phone_tab_scope(thread: &str, tab: Option<&str>) -> Result<String, Failure> {
    match tab {
        None => Ok(format!("user:{thread}:phone")),
        Some(id)
            if id.starts_with("web-")
                && (5..=64).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Ok(format!("user:{thread}:phone-{id}"))
        }
        _ => Err(Failure::bad("Invalid browser tab id")),
    }
}

#[test]
fn phone_tabs_have_distinct_scopes_within_and_across_threads() {
    let scope = |thread: &str, tab: Option<&str>| phone_tab_scope(thread, tab).ok().unwrap();
    let first = scope("one", Some("web-first"));
    assert_eq!(scope("one", None), "user:one:phone");
    assert_ne!(first, scope("one", None));
    assert_ne!(first, scope("two", Some("web-first")));
    assert_ne!(first, scope("one", Some("web-second")));
    assert_eq!(first, scope("one", Some("web-first")));
}

fn own_tab(shared: &Shared, args: &Value, tab: Option<&str>) -> Result<Value, Failure> {
    let tool = text(args, "tool")?;
    if !OWN_TAB.contains(&tool.as_str()) || args.get("watch").is_some() {
        return Err(Failure::bad(format!(
            "{tool} is not something the phone's tab does"
        )));
    }
    let thread = text(args, "thread")?;
    let scope = phone_tab_scope(&thread, tab)?;
    let config_path = {
        let client = locked(&shared.client);
        client
            .cwd(&thread)
            .map_err(|e| Failure::bad(format!("{e:#}")))?;
        client.paths().0
    };
    let config = orochi::config::Config::load(&config_path).unwrap_or_default();
    #[cfg(unix)]
    {
        if !config.browser.enabled {
            return Ok(json!({ "off": true }));
        }
        let mut given = args.get("args").cloned().unwrap_or_else(|| json!({}));
        if !given.is_object() {
            return Err(Failure::bad("`args` must be an object"));
        }
        if let Some(given) = given.as_object_mut() {
            for key in ["watch", "root", "path"] {
                given.remove(key);
            }
        }
        orochi::browser::register(&shared.data, shared.binary.clone(), &config.browser)
            .map_err(|e| Failure::bad(format!("{e:#}")))?;
        let mut client = orochi::browser::Client::open(&shared.binary, &shared.data)
            .map_err(|e| Failure::bad(format!("{e:#}")))?;
        let reply = client
            .call(&orochi::browser::broker::Request {
                scope,
                tool,
                args: given,
                read_only: false,
                cwd: None,
            })
            .map_err(|e| Failure::bad(format!("{e:#}")))?;
        let said = reply["content"][0]["text"].as_str().unwrap_or("");
        if reply["isError"] == true {
            return Err(Failure::bad(said.to_owned()));
        }
        serde_json::from_str(said).map_err(|e| Failure::bad(e.to_string()))
    }
    #[cfg(not(unix))]
    {
        let _ = (config, scope);
        Ok(json!({ "off": true }))
    }
}

// ---- projects started from the phone -------------------------------------------------------
// A phone may add a folder it can see from the places below, or clone into the folder chosen in
// Settings; it can never name another place for a project to live.

fn projects_file(data: &Path) -> PathBuf {
    folder(data).join("projects.json")
}

/// The folder chosen in Settings for clones; none when unset or no longer a folder.
fn clone_dir(data: &Path) -> Option<PathBuf> {
    orochi::projects::clone_parent(data)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .and_then(|h| PathBuf::from(h).canonicalize().ok())
}

/// A folder inside the user's home or the clone folder, symlinks resolved first.
fn reachable(data: &Path, path: &Path) -> Result<PathBuf, Failure> {
    let path = path
        .canonicalize()
        .map_err(|_| Failure::bad("that folder does not exist"))?;
    let inside = [clone_dir(data), home_dir()]
        .iter()
        .flatten()
        .any(|root| path.starts_with(root));
    if !path.is_dir() || !inside {
        return Err(Failure::bad(
            "that folder is not a place a phone may use (the home folder or the clone folder)",
        ));
    }
    Ok(path)
}

/// The folders under `path` (visible ones only), to pick a project from the phone.
fn browse(shared: &Shared, path: Option<String>) -> Result<Value, Failure> {
    let start = path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| clone_dir(&shared.data))
        .or_else(home_dir)
        .ok_or_else(|| Failure::bad("this desktop has no home folder to start from"))?;
    let path = reachable(&shared.data, &start)?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&path).map_err(|e| anyhow!(e))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // A symlink is followed only if it ends in a folder the phone may use anyway.
        let full = entry.path();
        if name.starts_with('.') || !(kind.is_dir() || kind.is_symlink() && full.is_dir()) {
            continue;
        }
        if reachable(&shared.data, &full).is_err() {
            continue;
        }
        entries.push(json!({ "name": name, "path": full.display().to_string(), "git": full.join(".git").exists() }));
    }
    entries.sort_by_key(|e| e["name"].as_str().unwrap_or("").to_lowercase());
    entries.truncate(500);
    let parent = path
        .parent()
        .filter(|p| reachable(&shared.data, p).is_ok())
        .map(|p| p.display().to_string());
    Ok(json!({
        "path": path.display().to_string(),
        "parent": parent,
        "git": path.join(".git").exists(),
        "clone_dir": clone_dir(&shared.data).map(|p| p.display().to_string()),
        "entries": entries,
    }))
}

/// Only addresses a person would paste from a hosting site: https, ssh, or `user@host:path`.
/// No local path, no `file://`, no helper-program transport, nothing that reads as an option.
fn check_clone_url(url: &str) -> Result<(), Failure> {
    let bad =
        || Failure::bad("that is not a repository address (https://…, ssh://… or git@host:path)");
    if url.is_empty() || url.len() > 2048 || url.starts_with('-') {
        return Err(bad());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad());
    }
    let host_ok = |authority: &str| {
        let host = authority.rsplit('@').next().unwrap_or("");
        host.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
    };
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://"))
    {
        let authority = rest.split('/').next().unwrap_or("");
        return if host_ok(authority) && rest.len() > authority.len() + 1 {
            Ok(())
        } else {
            Err(bad())
        };
    }
    if url.contains("://") {
        return Err(bad());
    }
    match url.split_once(':') {
        Some((user_host, path))
            if user_host.contains('@') && host_ok(user_host) && !path.is_empty() =>
        {
            Ok(())
        }
        _ => Err(bad()),
    }
}

fn clone_name(url: &str) -> String {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("");
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

const CLONE_SECONDS: u64 = 15 * 60;

/// `git clone` into a new folder of the clone folder, then the folder becomes a project.
fn clone_project(shared: &Shared, args: &Value) -> Result<Value, Failure> {
    let url = text(args, "url")?;
    let url = url.trim();
    check_clone_url(url)?;
    let Some(dir) = clone_dir(&shared.data) else {
        return Err(Failure::bad(
            "choose the clone folder in Settings → Orochi mobile app on the desktop first",
        ));
    };
    let name = maybe(args, "name")
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| clone_name(url));
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    if name.is_empty() || name.len() > 100 || name.starts_with('.') || !name.chars().all(plain) {
        return Err(Failure::bad(
            "the folder name may use letters, digits, `.`, `_` and `-` only",
        ));
    }
    let dest = dir.join(&name);
    if dest.symlink_metadata().is_ok() {
        return Err(Failure::bad(format!(
            "a folder named {name} already exists in the clone folder"
        )));
    }
    let mut command = std::process::Command::new("git");
    command
        .args([
            "-c",
            "protocol.ext.allow=never",
            "clone",
            "--quiet",
            "--",
            url,
        ])
        .arg(&dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let mut child = command
        .spawn()
        .map_err(|e| Failure::bad(format!("git could not start: {e}")))?;
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| anyhow!(e))? {
            Some(status) => break Some(status),
            None if started.elapsed().as_secs() > CLONE_SECONDS => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    };
    let mut reason = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        use std::io::Read;
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        reason = text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .chars()
            .take(300)
            .collect();
    }
    if !status.is_some_and(|s| s.success()) {
        // The folder did not exist before, so whatever is there is this attempt's leftovers.
        let _ = std::fs::remove_dir_all(&dest);
        return Err(Failure::bad(match status {
            None => "the clone took too long and was stopped".to_owned(),
            Some(_) if reason.is_empty() => "git could not clone that repository".to_owned(),
            Some(_) => reason,
        }));
    }
    let root = dest.canonicalize().map_err(|e| anyhow!(e))?;
    let id = locked(&shared.client).add_project(&root)?;
    Ok(json!({ "id": id, "root": root.display().to_string(), "name": name }))
}

fn reply(reply: crate::media::Reply) -> Response {
    let mut response = Response::builder().status(reply.status);
    for (name, value) in &reply.headers {
        response = response.header(*name, value);
    }
    response
        .body(axum::body::Body::from(reply.body))
        .unwrap_or_else(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply"))
}

fn range(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// The size a picture is asked for in (`side`, its longest in pixels): a tile in a conversation
/// is not worth the whole screenshot to a phone. Two sizes only, so no more are ever kept.
fn side(query: &HashMap<String, String>) -> Option<u32> {
    let asked: u32 = query.get("side")?.parse().ok()?;
    Some(if asked <= 900 {
        900
    } else {
        orochi::media::SENT_SIDE
    })
}

/// A smaller copy of a picture, or none where the picture itself is the answer.
fn small_reply(
    data: &std::path::Path,
    thread: &str,
    whole: &std::path::Path,
    side: u32,
) -> Option<crate::media::Reply> {
    let small = orochi::media::smaller(data, thread, whole, side)?;
    let file = std::fs::File::open(small).ok()?;
    let length = file.metadata().ok()?.len();
    let headers = vec![
        ("Content-Type", "image/jpeg".to_owned()),
        ("X-Content-Type-Options", "nosniff".into()),
        ("Cache-Control", "private, no-store".into()),
    ];
    Some(crate::media::ranged(file, length, headers, None))
}

async fn media(
    State(app): State<App>,
    UrlPath((thread, sha)): UrlPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if authenticate(&app, &headers, Some(&query)).is_none() {
        return unauthorized();
    }
    let data = app.shared.data.clone();
    let range = range(&headers);
    let side = side(&query);
    match blocking(move || {
        side.and_then(|side| {
            let whole = orochi::media::file(&data, &thread, &sha)?;
            small_reply(&data, &thread, &whole, side)
        })
        .unwrap_or_else(|| {
            crate::media::serve(&data, &format!("/{thread}/{sha}"), range.as_deref())
        })
    })
    .await
    {
        Ok(answer) => reply(answer),
        Err(_) => failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply"),
    }
}

fn serve_file(
    shared: &Shared,
    thread: &str,
    relative: &str,
    range: Option<&str>,
    side: Option<u32>,
) -> crate::media::Reply {
    use crate::media::plain_reply;
    let cwd = match locked(&shared.client).cwd(thread) {
        Ok(cwd) => cwd,
        Err(_) => return plain_reply(404, "not found"),
    };
    let Ok(full) = crate::files::within(&cwd, relative) else {
        return plain_reply(403, "outside this thread's folder");
    };
    let Ok(mut file) = std::fs::File::open(&full) else {
        return plain_reply(404, "not found");
    };
    let Ok(meta) = file.metadata() else {
        return plain_reply(404, "not found");
    };
    if !meta.is_file() {
        return plain_reply(404, "not found");
    }
    // A recording is played as it arrives, however long it is.
    let mut start = [0u8; 2048];
    let read = std::io::Read::read(&mut file, &mut start).unwrap_or(0);
    let _ = std::io::Seek::rewind(&mut file);
    if range.is_some()
        && orochi::media::sniff(&start[..read])
            .is_some_and(|k| k.kind != orochi::media::Kind::Image)
    {
        return crate::media::serve_tree(&cwd, relative, range);
    }
    // A picture too large to send whole is still seen.
    let side = side.or((meta.len() > FILE_LIMIT).then_some(orochi::media::SENT_SIDE));
    if let Some(small) = side.and_then(|side| small_reply(&shared.data, thread, &full, side)) {
        return small;
    }
    if meta.len() > FILE_LIMIT {
        return plain_reply(413, "too large");
    }
    let ext = full
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut mime = crate::files::mime_for_extension(&ext).to_owned();
    if mime == "application/octet-stream" {
        let mut head = [0u8; 2048];
        let read = std::io::Read::read(&mut file, &mut head).unwrap_or(0);
        let _ = std::io::Seek::rewind(&mut file);
        if let Some(kind) = orochi::media::sniff(&head[..read]) {
            mime = kind.mime.to_string();
        } else if !head[..read].contains(&0) && std::str::from_utf8(&head[..read]).is_ok() {
            mime = "text/plain; charset=utf-8".into();
        }
    }
    let headers = vec![
        ("Content-Type", mime),
        ("Accept-Ranges", "bytes".into()),
        ("X-Content-Type-Options", "nosniff".into()),
        (
            "Content-Security-Policy",
            "default-src 'none'; sandbox".into(),
        ),
        ("Cache-Control", "private, no-store".into()),
    ];
    crate::media::ranged(file, meta.len(), headers, range)
}

async fn file(
    State(app): State<App>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if authenticate(&app, &headers, Some(&query)).is_none() {
        return unauthorized();
    }
    let (Some(thread), Some(path)) = (query.get("thread").cloned(), query.get("path").cloned())
    else {
        return failure(StatusCode::BAD_REQUEST, "`thread` and `path` are needed");
    };
    let shared = app.shared.clone();
    let range = range(&headers);
    let side = side(&query);
    match blocking(move || serve_file(&shared, &thread, &path, range.as_deref(), side)).await {
        Ok(answer) => reply(answer),
        Err(_) => failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply"),
    }
}

async fn events(
    State(app): State<App>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let device = match authenticate(&app, &headers, Some(&query)) {
        Some(device) => device,
        None => return unauthorized(),
    };
    upgrade.on_upgrade(move |socket| push(app, device.id, socket))
}

/// A shell in a conversation's folder, as the window's terminal tab is: the phone's keys go in
/// as text frames (`{"type":"input","data"}`, `{"type":"resize","cols","rows"}`), what the shell
/// prints comes back as binary frames, and `{"type":"exit","code"}` ends it. Closing the socket
/// ends the shell and everything it started.
async fn terminal(
    State(app): State<App>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(device) = authenticate(&app, &headers, Some(&query)) else {
        return unauthorized();
    };
    if !terminal_allowed(&app.shared.data) {
        return failure(
            StatusCode::FORBIDDEN,
            "Terminals from a phone are turned off in Settings → Smartphone on this Mac",
        );
    }
    let Some(thread) = query.get("thread").cloned() else {
        return failure(StatusCode::BAD_REQUEST, "`thread` is needed");
    };
    let size = |key: &str, default: u16| {
        query
            .get(key)
            .and_then(|v| v.parse::<u16>().ok())
            .map_or(default, |v| v.clamp(2, 500))
    };
    let (cols, rows) = (size("cols", 80), size("rows", 24));
    let shared = app.shared.clone();
    let cwd = match blocking(move || locked(&shared.client).cwd(&thread)).await {
        Ok(Ok(cwd)) => cwd,
        Ok(Err(error)) => return failure(StatusCode::BAD_REQUEST, &format!("{error:#}")),
        Err(_) => return failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply"),
    };
    let (output, printed) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (ended, exited) = tokio::sync::oneshot::channel::<Option<i32>>();
    let opened = app.shared.terminals.open(
        &cwd,
        None,
        (cols, rows),
        move |bytes| {
            let _ = output.send(bytes);
        },
        move |_, code| {
            let _ = ended.send(code);
        },
    );
    let opened = match opened {
        Ok(opened) => opened,
        Err(error) => return failure(StatusCode::CONFLICT, &format!("{error:#}")),
    };
    upgrade.on_upgrade(move |socket| shell(app, device.id, opened.id, socket, printed, exited))
}

async fn shell(
    app: App,
    device: String,
    id: String,
    mut socket: WebSocket,
    mut printed: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    mut exited: tokio::sync::oneshot::Receiver<Option<i32>>,
) {
    let mut stop = app.stop.clone();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    let terminals = &app.shared.terminals;
    loop {
        tokio::select! {
            bytes = printed.recv() => match bytes {
                Some(bytes) => {
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                // The reader is done; what is left is the exit code.
                None => {
                    let code = (&mut exited).await.ok().flatten();
                    let line = json!({"type": "exit", "code": code}).to_string();
                    let _ = socket.send(Message::Text(line.into())).await;
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(line))) => {
                    let Ok(said) = serde_json::from_str::<Value>(&line) else { continue };
                    match said["type"].as_str() {
                        Some("input") => {
                            if let Some(data) = said["data"].as_str()
                                && terminals.write(&id, data.as_bytes()).is_err()
                            {
                                break;
                            }
                        }
                        Some("resize") => {
                            let side = |key: &str| {
                                said[key].as_u64().map(|v| v.clamp(2, 500) as u16)
                            };
                            if let (Some(cols), Some(rows)) = (side("cols"), side("rows")) {
                                let _ = terminals.resize(&id, cols, rows);
                            }
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
            _ = check.tick() => {
                // A revoked phone, or terminals turned off, ends the shell.
                if !terminal_allowed(&app.shared.data) {
                    break;
                }
                let mut devices = locked(&app.shared.devices);
                devices.refresh();
                if !devices.list.iter().any(|d| d.id == device) {
                    break;
                }
            }
            _ = stop.changed() => break,
        }
    }
    let _ = terminals.close(&id);
}

async fn push(app: App, device: String, mut socket: WebSocket) {
    let mut feed = app.shared.events.subscribe();
    let mut stop = app.stop.clone();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    let hello = json!({"type": "hello"}).to_string();
    if socket
        .send(Message::Text(hello.clone().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            event = feed.recv() => {
                let line = match event {
                    Ok(line) => line,
                    // A slow phone missed some: it is told to read everything again.
                    Err(broadcast::error::RecvError::Lagged(_)) => hello.clone(),
                    Err(_) => break,
                };
                if socket.send(Message::Text(line.into())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
            _ = check.tick() => {
                // A revoked phone is cut off, not left listening.
                let mut devices = locked(&app.shared.devices);
                devices.refresh();
                if !devices.list.iter().any(|d| d.id == device) {
                    break;
                }
            }
            _ = stop.changed() => break,
        }
    }
}
