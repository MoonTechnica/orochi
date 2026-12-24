//! The other computers this window opens (`docs/desktop-remote-design.md`).
//!
//! The other half of `remote.rs`: a desktop pairs with another one exactly as a phone does and
//! asks it the same whitelisted questions, so a computer that already lets a phone in needs
//! nothing new. The page never holds a token or an address: it names a computer by its key and
//! this module makes the request.
//!
//! The link is plain HTTP and relies on Tailscale for encryption, so an address outside the
//! tailnet is refused here before a token could travel to it.
use crate::media::{Reply, plain_reply};
use crate::remote::{
    DEFAULT_PORT, folder, hex, in_tailnet, locked, machine_id, machine_name, random, whitelisted,
    write_private,
};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, RANGE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io::Read,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

/// The most one answer may be once unpacked: a conversation has been measured at 10 MB.
const ANSWER_LIMIT: u64 = 64 * 1024 * 1024;
const UPLOAD_LIMIT: u64 = 8 * 1024 * 1024;
/// A link nobody has asked about for this long has no window behind it any more.
const UNWATCHED: Duration = Duration::from_secs(60);
const PING: Duration = Duration::from_secs(15);
/// Nothing heard for this long, pings included: the other computer slept or left the network,
/// which a TCP connection does not say by itself.
const SILENT: Duration = Duration::from_secs(40);

pub const NEEDS_PAIRING: &str =
    "That computer no longer accepts this one. Remove it in Settings and pair again.";
pub const NOT_REMOTE: &str = "That can only be done on the computer itself.";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    key: String,
    /// The other computer's own id, which outlives its name and address.
    machine_id: String,
    name: String,
    host: IpAddr,
    port: u16,
    token: String,
    added_at: i64,
}

impl Stored {
    fn address(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

/// A computer as the page sees it: no token.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PeerView {
    pub key: String,
    pub name: String,
    pub address: String,
}

/// What happened over there since the window last asked.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Changes {
    /// Read everything again: the link has just been made, or a question opened or closed.
    pub all: bool,
    pub threads: Vec<String>,
    pub connected: bool,
    pub error: Option<String>,
}

struct Link {
    all: bool,
    threads: BTreeSet<String>,
    connected: bool,
    error: Option<String>,
    asked: Instant,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// By window and computer: what moved is told once, so two windows cannot share a link.
type Links = HashMap<(String, String), Arc<Mutex<Link>>>;

pub struct Peers {
    data: PathBuf,
    http: reqwest::Client,
    links: Mutex<Links>,
    port: u16,
    /// The computer being asked to let this one in, and what its answer is fetched with.
    asking: Mutex<Option<(SocketAddr, String)>>,
}

/// One of the person's own computers, found through Tailscale and not in the list yet.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Nearby {
    pub name: String,
    pub host: IpAddr,
    /// `ready` to be asked, `closed` until requests are turned on there, `old` when its Orochi has no
    /// such setting, `silent` when no Orochi answers.
    pub state: &'static str,
}

struct Invitation {
    host: IpAddr,
    port: u16,
    code: String,
    id: Option<String>,
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let pair = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(pair, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn invitation(link: &str) -> Result<Invitation> {
    let query = link
        .trim()
        .strip_prefix("orochi://pair?")
        .context("That is not a pairing link. It starts with orochi://pair?")?;
    let fields: HashMap<&str, String> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter_map(|(name, value)| Some((name, decode(value)?)))
        .collect();
    let field = |name: &str| {
        fields
            .get(name)
            .filter(|v| !v.is_empty())
            .cloned()
            .with_context(|| format!("The pairing link has no {name}"))
    };
    let host: IpAddr = field("host")?
        .parse()
        .context("The pairing link does not name an address")?;
    if !allowed(host) {
        bail!("Only a computer on your tailnet can be added: {host} is not a Tailscale address");
    }
    Ok(Invitation {
        host,
        port: field("port")?
            .parse()
            .ok()
            .filter(|p| *p != 0)
            .context("The pairing link does not name a port")?,
        code: field("code")?,
        id: fields.get("id").cloned(),
    })
}

/// A Tailscale address; loopback too where a test has put the server there.
pub(crate) fn allowed(host: IpAddr) -> bool {
    match host {
        IpAddr::V4(ip) if in_tailnet(ip) => true,
        ip => ip.is_loopback() && std::env::var_os("OROCHI_REMOTE_BIND").is_some(),
    }
}

fn unreachable(name: &str, error: &reqwest::Error) -> anyhow::Error {
    // The library's own message carries the address and a chain nobody can act on.
    let why = if error.is_timeout() {
        "did not answer in time"
    } else {
        "cannot be reached"
    };
    anyhow!("{name} {why}. Check that it is awake, on Tailscale, and lets devices connect.")
}

impl Peers {
    pub fn new(data: &Path) -> Self {
        Self {
            data: data.to_path_buf(),
            // Never through a proxy and never redirected: either would hand the token to
            // somebody other than the computer it is for.
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(90))
                .build()
                .expect("an HTTP client can be made"),
            links: Mutex::default(),
            port: DEFAULT_PORT,
            asking: Mutex::default(),
        }
    }

    /// Where a test's server listens, in place of the port every Orochi has.
    #[doc(hidden)]
    pub fn on_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    async fn look(&self, mate: crate::tailnet::Mate) -> (Option<String>, Nearby) {
        let host = IpAddr::V4(mate.ip);
        let answer = async {
            let answer = self
                .http
                .get(format!(
                    "http://{}/health",
                    SocketAddr::new(host, self.port)
                ))
                .timeout(Duration::from_secs(4))
                .send()
                .await
                .ok()?;
            serde_json::from_slice::<Value>(&body(answer).await.ok()?).ok()
        }
        .await
        .filter(|health| health["id"].is_string());
        let Some(health) = answer else {
            let state = "silent";
            return (
                None,
                Nearby {
                    name: mate.name,
                    host,
                    state,
                },
            );
        };
        let name = health["name"].as_str().unwrap_or(&mate.name);
        let nearby = Nearby {
            name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
            host,
            state: match health["join"].as_bool() {
                Some(true) => "ready",
                Some(false) => "closed",
                None => "old",
            },
        };
        (health["id"].as_str().map(str::to_owned), nearby)
    }

    /// The person's other computers that are on and not listed yet, as Tailscale knows them.
    pub async fn nearby(&self) -> Result<Vec<Nearby>> {
        let known = self.load()?;
        let own = machine_id(&self.data);
        let mates = crate::tailnet::mates().await?;
        let found = futures_util::future::join_all(mates.into_iter().map(|m| self.look(m))).await;
        Ok(found
            .into_iter()
            .filter(|(id, near)| match id {
                Some(id) => *id != own && !known.iter().any(|p| p.machine_id == *id),
                None => !known.iter().any(|p| p.host == near.host),
            })
            .map(|(_, near)| near)
            .collect())
    }

    /// Asks one of the person's own computers to let this one in. Answers with the number both
    /// screens show; `answered` is then asked until the person there has decided.
    pub async fn ask(&self, host: IpAddr) -> Result<String> {
        // Only one Tailscale says is theirs is told anything, or believed.
        if !crate::tailnet::mates().await?.iter().any(|m| m.ip == host) {
            bail!("That computer is not on, or is not signed in to Tailscale as you");
        }
        self.load()?;
        self.give_up().await;
        let at = SocketAddr::new(host, self.port);
        let answer = self
            .http
            .post(format!("http://{at}/join"))
            .json(&json!({
                "device": machine_name(&self.data),
                "device_id": machine_id(&self.data),
            }))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| unreachable("That computer", &e))?;
        match answer.status() {
            s if s.is_success() => {}
            reqwest::StatusCode::CONFLICT => {
                bail!("That computer is already being asked by another one. Try again shortly.")
            }
            _ => bail!(
                "That computer does not take requests. Turn them on there in Settings → Other computers."
            ),
        }
        #[derive(Deserialize)]
        struct Told {
            secret: String,
            number: String,
        }
        let told: Told = serde_json::from_slice(&body(answer).await?)
            .context("That address did not answer as Orochi does")?;
        *locked(&self.asking) = Some((at, told.secret));
        Ok(told.number)
    }

    /// The computer once it let this one in, or none while the person there has not answered.
    pub async fn answered(&self) -> Result<Option<PeerView>> {
        let (at, secret) = locked(&self.asking)
            .clone()
            .context("Nothing is being asked")?;
        let answer = self
            .http
            .get(format!("http://{at}/join"))
            .header(AUTHORIZATION, format!("Bearer {secret}"))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map_err(|e| unreachable("That computer", &e))?;
        if answer.status() == reqwest::StatusCode::ACCEPTED {
            return Ok(None);
        }
        locked(&self.asking).take_if(|(_, s)| *s == secret);
        match answer.status() {
            s if s.is_success() => self.keep(at, answer).await.map(Some),
            reqwest::StatusCode::FORBIDDEN => bail!("The request was declined there"),
            _ => bail!("Nobody answered there in time. Ask again."),
        }
    }

    /// Takes back what is being asked, so the other screen stops asking the person.
    pub async fn give_up(&self) {
        let Some((at, secret)) = locked(&self.asking).take() else {
            return;
        };
        let _ = self
            .http
            .delete(format!("http://{at}/join"))
            .header(AUTHORIZATION, format!("Bearer {secret}"))
            .timeout(Duration::from_secs(4))
            .send()
            .await;
    }

    fn path(&self) -> PathBuf {
        folder(&self.data).join("peers.json")
    }

    fn load(&self) -> Result<Vec<Stored>> {
        match std::fs::read(self.path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .context("the list of other computers (remote/peers.json) cannot be read"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, peers: &[Stored]) -> Result<()> {
        write_private(&self.path(), &serde_json::to_vec_pretty(peers)?)
    }

    fn find(&self, key: &str) -> Result<Stored> {
        self.load()?
            .into_iter()
            .find(|p| p.key == key)
            .context("That computer is no longer in the list")
    }

    pub fn list(&self) -> Result<Vec<PeerView>> {
        Ok(self.load()?.iter().map(view).collect())
    }

    pub fn get(&self, key: &str) -> Result<PeerView> {
        self.find(key).map(|p| view(&p))
    }

    /// Pairs with the computer a link (Settings → Smartphone there) names. Pairing again with one
    /// already listed replaces its address and token and keeps its key.
    pub async fn add(&self, link: &str) -> Result<PeerView> {
        let asked = invitation(link)?;
        let own = machine_id(&self.data);
        if asked.id.as_deref() == Some(own.as_str()) {
            bail!("That link is this computer's own");
        }
        // Read before the code is spent: a list that cannot be read could not be added to.
        self.load()?;
        let answer = self
            .http
            .post(format!(
                "http://{}/pair",
                SocketAddr::new(asked.host, asked.port)
            ))
            .json(&json!({
                "code": asked.code,
                "device": machine_name(&self.data),
                "device_id": own,
                "kind": "computer",
            }))
            .send()
            .await
            .map_err(|e| unreachable("That computer", &e))?;
        if answer.status() == reqwest::StatusCode::UNAUTHORIZED {
            bail!("The code was wrong, already used, or older than five minutes. Make a new one.");
        }
        if !answer.status().is_success() {
            bail!("That computer refused to pair ({})", answer.status());
        }
        self.keep(SocketAddr::new(asked.host, asked.port), answer)
            .await
    }

    /// Lists the computer that has just let this one in.
    async fn keep(&self, at: SocketAddr, answer: reqwest::Response) -> Result<PeerView> {
        #[derive(Deserialize)]
        struct Paired {
            token: String,
            name: String,
            id: String,
        }
        let paired: Paired = serde_json::from_slice(&body(answer).await?)
            .context("That address did not answer as Orochi does")?;
        let mut peers = self.load()?;
        let known = peers.iter().position(|p| p.machine_id == paired.id);
        let key = match known {
            Some(at) => peers[at].key.clone(),
            None => {
                let mut bytes = [0u8; 8];
                random(&mut bytes);
                hex(&bytes)
            }
        };
        let peer = Stored {
            key,
            machine_id: paired.id,
            name: paired.name.chars().filter(|c| !c.is_control()).collect(),
            host: at.ip(),
            port: at.port(),
            token: paired.token,
            added_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        };
        let shown = view(&peer);
        match known {
            Some(at) => peers[at] = peer,
            None => peers.push(peer),
        }
        self.save(&peers)?;
        self.unlink(&shown.key);
        Ok(shown)
    }

    /// Forgets a computer, and asks it to forget this one. True when it was told; one that is
    /// off keeps listing this computer until it is revoked there.
    pub async fn remove(&self, key: &str) -> Result<bool> {
        let peer = self.find(key)?;
        let told = self
            .http
            .delete(format!("http://{}/pair", peer.address()))
            .header(AUTHORIZATION, format!("Bearer {}", peer.token))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .is_ok_and(|r| {
                r.status().is_success() || r.status() == reqwest::StatusCode::UNAUTHORIZED
            });
        let mut peers = self.load()?;
        peers.retain(|p| p.key != key);
        self.save(&peers)?;
        self.unlink(key);
        Ok(told)
    }

    fn unlink(&self, key: &str) {
        locked(&self.links).retain(|(_, of), link| {
            if of != key {
                return true;
            }
            if let Some(task) = locked(link).task.take() {
                task.abort();
            }
            false
        });
    }

    pub async fn call(&self, key: &str, command: &str, args: &Value) -> Result<Value> {
        // The other side checks this too; asking here keeps the reason readable.
        if !whitelisted(command) {
            bail!(NOT_REMOTE);
        }
        let peer = self.find(key)?;
        let answer = self
            .http
            .post(format!("http://{}/rpc/{command}", peer.address()))
            .header(AUTHORIZATION, format!("Bearer {}", peer.token))
            .header(ACCEPT_ENCODING, "gzip")
            .json(args)
            .send()
            .await
            .map_err(|e| unreachable(&peer.name, &e))?;
        let status = answer.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            bail!(NEEDS_PAIRING);
        }
        let value: Value = serde_json::from_slice(&body(answer).await?)
            .with_context(|| format!("{} gave an answer that cannot be read", peer.name))?;
        if status == reqwest::StatusCode::NOT_FOUND && value["error"] == "unknown command" {
            bail!("{} runs an older Orochi that cannot do this", peer.name);
        }
        if !status.is_success() {
            bail!(
                "{}",
                value["error"].as_str().unwrap_or("the request failed")
            );
        }
        Ok(value)
    }

    /// Sends a file of this computer to a conversation of the other one, and returns where it is
    /// there. A path here means nothing to that machine.
    pub async fn upload(&self, key: &str, thread: &str, path: &Path) -> Result<Value> {
        let from = path.to_path_buf();
        let data = tokio::task::spawn_blocking(move || -> Result<String> {
            let file = std::fs::File::open(&from)?;
            if !file.metadata()?.is_file() {
                bail!("only a file can be attached");
            }
            let mut bytes = Vec::new();
            file.take(UPLOAD_LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > UPLOAD_LIMIT {
                bail!("a file sent to another computer can be up to 8 MB");
            }
            Ok(base64(&bytes))
        })
        .await??;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.call(
            key,
            "keep_upload",
            &json!({ "thread": thread, "name": name, "data": data }),
        )
        .await
    }

    /// What `orochi-media` answers for `/peer/<key>/<thread>/<sha>` and
    /// `/peer/<key>/tree/<thread>/<path>`.
    pub async fn media(&self, request: &str, range: Option<&str>) -> Reply {
        let parts: Vec<&str> = request.trim_start_matches('/').split('/').collect();
        let (key, thread, sha, file) = match parts[..] {
            ["peer", key, thread, sha] => (key, thread, sha, None),
            // A file of that conversation's folder, its path percent-encoded as one part.
            ["peer", key, "tree", thread, file] => match crate::media::decode(file) {
                Some(file) => (key, thread, "file", Some(file)),
                None => return plain_reply(404, "not found"),
            },
            _ => return plain_reply(404, "not found"),
        };
        let plain = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        };
        if !plain(thread) || !plain(sha) {
            return plain_reply(404, "not found");
        }
        let Ok(peer) = self.find(key) else {
            return plain_reply(404, "not found");
        };
        let mut address = match reqwest::Url::parse(&format!("http://{}/file", peer.address())) {
            Ok(address) => address,
            Err(_) => return plain_reply(404, "not found"),
        };
        match &file {
            Some(file) => {
                address
                    .query_pairs_mut()
                    .append_pair("thread", thread)
                    .append_pair("path", file);
            }
            None => address.set_path(&format!("/media/{thread}/{sha}")),
        }
        let mut asked = self
            .http
            .get(address)
            .header(AUTHORIZATION, format!("Bearer {}", peer.token));
        if let Some(range) = range {
            asked = asked.header(RANGE, range);
        }
        let Ok(answer) = asked.send().await else {
            return plain_reply(502, "the other computer cannot be reached");
        };
        let status = answer.status().as_u16();
        let headers = [
            "Content-Type",
            "Accept-Ranges",
            "Content-Range",
            "X-Content-Type-Options",
            "Content-Security-Policy",
            "Cache-Control",
        ]
        .into_iter()
        .filter_map(|name| {
            let value = answer.headers().get(name)?.to_str().ok()?.to_owned();
            Some((name, value))
        })
        .collect::<Vec<_>>();
        match body(answer).await {
            Ok(body) => {
                let mut headers = headers;
                headers.push(("Content-Length", body.len().to_string()));
                Reply {
                    status,
                    headers,
                    body,
                }
            }
            Err(_) => plain_reply(502, "the answer broke off"),
        }
    }

    /// What changed over there since this window last asked. The first call opens the link, which
    /// lasts while somebody goes on asking. Called from inside the async runtime.
    pub fn changed(&self, window: &str, key: &str) -> Result<Changes> {
        let mut links = locked(&self.links);
        let place = (window.to_owned(), key.to_owned());
        let link = match links.get(&place) {
            Some(link) => link.clone(),
            None => {
                let peer = self.find(key)?;
                let link = Arc::new(Mutex::new(Link {
                    all: false,
                    threads: BTreeSet::new(),
                    connected: false,
                    error: None,
                    asked: Instant::now(),
                    task: None,
                }));
                links.insert(place, link.clone());
                locked(&link).task = Some(tokio::spawn(follow(peer, link.clone())));
                link
            }
        };
        let mut open = locked(&link);
        open.asked = Instant::now();
        if open.task.as_ref().is_none_or(|t| t.is_finished()) {
            let peer = self.find(key)?;
            open.task = Some(tokio::spawn(follow(peer, link.clone())));
        }
        Ok(Changes {
            all: std::mem::take(&mut open.all),
            threads: std::mem::take(&mut open.threads).into_iter().collect(),
            connected: open.connected,
            error: open.error.clone(),
        })
    }
}

fn view(peer: &Stored) -> PeerView {
    PeerView {
        key: peer.key.clone(),
        name: peer.name.clone(),
        address: peer.address().to_string(),
    }
}

/// An answer's bytes, unpacked, and never more than `ANSWER_LIMIT` of either.
async fn body(mut answer: reqwest::Response) -> Result<Vec<u8>> {
    let packed = answer
        .headers()
        .get(CONTENT_ENCODING)
        .is_some_and(|v| v == "gzip");
    let mut bytes = Vec::new();
    while let Some(chunk) = answer
        .chunk()
        .await
        .map_err(|_| anyhow!("the answer broke off"))?
    {
        if (bytes.len() + chunk.len()) as u64 > ANSWER_LIMIT {
            bail!("the answer is too large");
        }
        bytes.extend_from_slice(&chunk);
    }
    if !packed {
        return Ok(bytes);
    }
    tokio::task::spawn_blocking(move || {
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take(ANSWER_LIMIT + 1)
            .read_to_end(&mut plain)?;
        if plain.len() as u64 > ANSWER_LIMIT {
            bail!("the answer is too large");
        }
        Ok(plain)
    })
    .await?
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ABC[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// Keeps one computer's change feed open for as long as a window asks about it.
async fn follow(peer: Stored, link: Arc<Mutex<Link>>) {
    let mut wait = Duration::from_secs(1);
    loop {
        let began = Instant::now();
        let ended = listen(&peer, &link).await;
        {
            let mut link = locked(&link);
            link.connected = false;
            if link.asked.elapsed() > UNWATCHED {
                return;
            }
            link.error = Some(match ended {
                Err(refused) => refused.to_string(),
                Ok(()) => format!("The link to {} was lost. Trying again.", peer.name),
            });
        }
        if began.elapsed() > SILENT {
            wait = Duration::from_secs(1);
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(15));
    }
}

/// One connection, until it ends. `Err` is one that never opened.
async fn listen(peer: &Stored, link: &Mutex<Link>) -> Result<()> {
    let cannot = || {
        anyhow!(
            "{} cannot be reached. Check that it is awake, on Tailscale, and lets devices connect.",
            peer.name
        )
    };
    let mut request = format!("ws://{}/events", peer.address()).into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {}", peer.token).parse()?);
    let opened = tokio::time::timeout(Duration::from_secs(10), async {
        let stream = tokio::net::TcpStream::connect(peer.address())
            .await
            .map_err(|_| cannot())?;
        tokio_tungstenite::client_async(request, stream)
            .await
            .map_err(|error| match error {
                tungstenite::Error::Http(answer) if answer.status().as_u16() == 401 => {
                    anyhow!(NEEDS_PAIRING)
                }
                _ => cannot(),
            })
    })
    .await
    .map_err(|_| cannot())?;
    let (mut socket, _) = opened?;
    {
        let mut link = locked(link);
        link.connected = true;
        link.error = None;
        // Whatever happened while nobody listened was not told.
        link.all = true;
    }
    let mut ping = tokio::time::interval(PING);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            message = socket.next() => match message {
                Some(Ok(message)) => {
                    heard = Instant::now();
                    if let Message::Text(text) = message {
                        told(&mut locked(link), &text);
                    }
                }
                _ => return Ok(()),
            },
            _ = ping.tick() => {
                if heard.elapsed() > SILENT
                    || locked(link).asked.elapsed() > UNWATCHED
                    || socket.send(Message::Ping(Vec::new().into())).await.is_err()
                {
                    return Ok(());
                }
            }
        }
    }
}

fn told(link: &mut Link, text: &str) {
    let Ok(event) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match (event["type"].as_str(), event["threads"].as_array()) {
        (Some("changed"), Some(threads)) => link
            .threads
            .extend(threads.iter().filter_map(|t| t.as_str().map(str::to_owned))),
        _ => link.all = true,
    }
}
