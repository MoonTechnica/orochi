//! What Orochi knows about each harness it manages, one file per harness.
//!
//! Orochi drives other agent harnesses over ACP, and the protocol is the same for all of them;
//! what differs is everything around it — the command that speaks ACP and where it comes from,
//! how a bare question is asked, how a spent account words its refusal, what a reported token
//! figure covers, where a sign-in lives. That knowledge is data here (`harnesses/*.toml`,
//! compiled in, and `<data>/harnesses/*.toml` for the ones a person added), so a new harness is
//! a file and not a change to seven modules. What a harness does on this machine is measured
//! rather than written down: `check` asks it, and keeps the answer beside the descriptor.
use crate::{
    config::{AgentConfig, LeanConfig, QuotaProbeKind},
    types::Provider,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

pub mod check;
pub mod detect;
mod register;
pub use register::Registration;
pub mod registry;

/// Select a wire protocol per launch. V2 is opt-in while in preview.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AcpVersion {
    #[default]
    V1,
    V2,
}

impl AcpVersion {
    pub(crate) fn is_v1(&self) -> bool {
        *self == Self::V1
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::V1 => "v1",
            Self::V2 => "v2",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Harness {
    /// The agent id it is configured under, and its name in `orochi agents`.
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub provider: Provider,
    /// The command that speaks ACP on stdio.
    pub command: String,
    #[serde(default, skip_serializing_if = "AcpVersion::is_v1")]
    pub acp_version: AcpVersion,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Other names its command goes by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Configured for everyone unless an agent of this id is written in
    /// (`discovery.auto_add`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub preset: bool,
    /// Listed with the presets but not routed to until the person turns it on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub off: bool,
    /// Written by `agents detect` for a command found on this machine, and removed by it when
    /// the command is gone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub detected: bool,
    /// A user-supplied stdio launch checked before registration. A shared
    /// executable (Docker or a Python interpreter) never identifies it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub registered: bool,
    /// What its own tools can do that ACP has no field for. Read from the CLI, never assumed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub web: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub browser: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub image: bool,
    /// The CLI the ACP command drives, where they are two programs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<Native>,
    /// How Orochi puts the ACP command in when it is not on `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<Adapter>,
    #[serde(default, skip_serializing_if = "LeanConfig::is_empty")]
    pub lean: LeanConfig,
    /// _meta template on an execution session, with {instruction} replaced by
    /// additional system instructions. Independent of bare routing questions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_meta: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Errors::is_empty")]
    pub errors: Errors,
    #[serde(default, skip_serializing_if = "UsageShape::is_empty")]
    pub usage: UsageShape,
    #[serde(default, skip_serializing_if = "Subagents::is_empty")]
    pub subagents: Subagents,
    /// The session mode in which it asks for nothing, taken when the person has said every
    /// request is allowed and the agent advertises it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_mode: Option<String>,
    /// How a model in this harness reaches an MCP tool, where the tools a session was given
    /// are not all in the list the model sees. Said ahead of Orochi's own note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_hint: Option<String>,
    /// Files in a repository it reads as its own configuration: a change in one is a change
    /// in what it will advertise there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// The folder under the home directory its CLI keeps skills in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<String>,
    /// The 256-colour number its provider's name is drawn in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<QuotaSource>,
    #[serde(default, skip_serializing_if = "SignIn::is_empty")]
    pub signin: SignIn,
    #[serde(default, skip_serializing_if = "Install::is_empty")]
    pub install: Install,
    /// Set on a harness taken from the ACP registry: its id and version there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<Listed>,
    /// Where each fact above was read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Native {
    pub command: String,
    /// The variable the ACP command reads the CLI's path from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// The CLI can also speak ACP directly if its standalone bridge is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_args: Option<Vec<String>>,
}

/// A pinned ACP command: an npm package installed with its scripts disabled, or an archive
/// whose SHA-256 is written here. Either lands under `<data>/adapters/`, never anywhere global.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adapter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    /// A package on PyPI, installed from wheels only into Orochi's own cache with `uv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pypi: Option<String>,
    pub version: String,
    /// Per platform, in the ACP registry's spelling (`darwin-aarch64`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub binary: BTreeMap<String, Archive>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub archive: String,
    pub sha256: String,
    /// The executable inside the archive, relative to its root.
    pub cmd: String,
}
impl Adapter {
    pub fn spec(&self) -> Option<String> {
        self.npm
            .as_ref()
            .map(|package| format!("{package}@{}", self.version))
    }
    /// The Python requirement, where it is one.
    pub fn requirement(&self) -> Option<String> {
        self.pypi
            .as_ref()
            .map(|package| format!("{package}=={}", self.version))
    }
    /// The archive for this machine. A musl system takes the musl build or none, as the
    /// registry's format says.
    pub fn archive(&self) -> Option<&Archive> {
        self.binary.get(&platform()?)
    }
}

/// This machine in the ACP registry's spelling.
pub fn platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        "x86_64" => "x86_64",
        _ => return None,
    };
    let musl = if cfg!(target_env = "musl") {
        "-musl"
    } else {
        ""
    };
    Some(format!("{os}-{arch}{musl}"))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Errors {
    /// Its provider's own wording for an account with nothing left, lowercase.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limit: Vec<String>,
    /// How it says so as the whole of a reply that ends normally, for one that does.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reply: Vec<String>,
    /// A failure is the model's and never the agent's: one agent in front of many upstreams.
    #[serde(skip_serializing_if = "is_false")]
    pub model_scoped: bool,
}
impl Errors {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// What the token figure a turn ends with covers. The adapters disagree, nothing in the
/// protocol says which, and a figure for one request is not comparable with one for a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Covers {
    Turn,
    Request,
}
/// How the agents a harness runs inside its own tool calls show in what it sends. ACP has no
/// field for it, so each harness that says anything says it in `_meta`, its own way.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Subagents {
    /// Dotted path under a tool update's `_meta` to the call this one runs inside.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Dotted path under `_meta` to the tool's own name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The tool names that start an agent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}
impl Subagents {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    fn at<'a>(meta: &'a serde_json::Value, path: &str) -> Option<&'a str> {
        path.split('.')
            .try_fold(meta, |value, key| value.get(key))?
            .as_str()
            .filter(|text| !text.is_empty())
    }
}
/// What a tool update's `_meta` says of the agent it belongs to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Nested {
    pub parent: Option<String>,
    pub tool_name: Option<String>,
    /// This call starts an agent of the harness's own.
    pub starts_agent: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UsageShape {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covers: Option<Covers>,
}
impl UsageShape {
    fn is_empty(&self) -> bool {
        self.covers.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaSource {
    pub probe: QuotaProbeKind,
    /// The command the probe runs, where it is not the native CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SignIn {
    /// Paths under the home directory its login is kept in, carried into a sandbox.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Variables it reads its credentials or endpoint from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    /// What to do when nothing is provided, in its own documented terms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// The command that signs it in, which only a terminal can run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// A session opens without a working login and only the prompt is refused, so opening one
    /// does not show that someone signed in.
    #[serde(skip_serializing_if = "is_false")]
    pub refused_at_prompt: bool,
    /// Noninteractive methods that select credentials already held by the CLI,
    /// in order of preference. Never guess a method from its display text.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acp: Vec<StoredLogin>,
    /// Files that show a sign-in on this machine but are not carried anywhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub here: Vec<String>,
    /// The keychain item (its service name) a login here is kept in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keychain: Option<String>,
    /// Files among `files` that are carried but are no sign-in by themselves (a config file).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<String>,
    /// A JSON file under the home directory whose `provider`/`providers` object, when it
    /// names one, is a model to run with no sign-in at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub providers: Option<String>,
    /// The folder under the home directory a sandbox image keeps its sign-in in, mounted
    /// from the image's own store so it outlives an instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_dir: Option<String>,
    /// Its documented way to make a credential a headless session can use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<Token>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredLogin {
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_env: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub headless: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    /// The command that prints the token, run in a terminal.
    pub command: Vec<String>,
    /// The variable the token is then kept under.
    pub env: String,
    /// What to say once it is kept.
    pub done: String,
}
impl SignIn {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Where the CLI itself comes from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Install {
    /// Its vendor's npm package, installed at its latest with scripts disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    /// An install Orochi has its own procedure for (`antigravity`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
}
impl Install {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    pub id: String,
    pub version: String,
}

/// Registry command names omit the Windows executable suffix. Keep the
/// original path for launch, even when a native CLI is configured by path.
pub(crate) fn name_of(command: &str) -> &str {
    let name = Path::new(command)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if cfg!(windows)
        && name
            .as_bytes()
            .last_chunk::<4>()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(b".exe"))
    {
        &name[..name.len() - 4]
    } else {
        name
    }
}

/// Muse exits before the first ACP reply when either switch is closed.
/// Honor the CLI's explicit opt-out without guessing about the account or
/// forcing a remote/enterprise policy open. Never publish the setting value.
pub(crate) fn disabled_acp_gate(agent: &AgentConfig) -> Option<&'static str> {
    if agent.sandboxed
        || name_of(&agent.command) != "muse"
        || agent.args.first().is_none_or(|arg| arg != "acp")
    {
        return None;
    }
    ["MUSE_EXPERIMENTAL_ACP", "MUSE_EXPERIMENTAL_SDK_ENABLED"]
        .into_iter()
        .find(|key| {
            agent
                .env
                .get(*key)
                .cloned()
                .or_else(|| std::env::var(*key).ok())
                .is_some_and(|value| {
                    !matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "on")
                })
        })
}
fn word(text: &str, extra: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}
fn home_relative(path: &str) -> bool {
    let path = Path::new(path);
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

impl Harness {
    pub fn parse(text: &str) -> Result<Self> {
        let harness: Self = toml::from_str(text)?;
        harness.validate()?;
        Ok(harness)
    }
    /// A descriptor names programs to run and files to carry, so nothing in it is taken that
    /// could mean something other than what it says.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.id.len() <= 64
                && self.id.starts_with(|c: char| c.is_ascii_lowercase())
                && self
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c)),
            "harness id must be lowercase letters, digits, `-` or `_`: {:?}",
            self.id
        );
        let bare = |command: &str| {
            Path::new(command).is_absolute() || Path::new(command).components().count() == 1
        };
        ensure!(
            !self.command.is_empty() && bare(&self.command),
            "{}: command must be a bare name or an absolute path",
            self.id
        );
        if let Some(template) = &self.prompt_meta {
            fn has_slot(value: &serde_json::Value) -> bool {
                use serde_json::Value;
                match value {
                    Value::Object(properties) => properties.values().any(has_slot),
                    Value::Array(items) => items.iter().any(has_slot),
                    Value::String(text) => text.contains("{instruction}"),
                    _ => false,
                }
            }
            ensure!(
                template.is_object() && has_slot(template),
                "{}: prompt_meta must be a table containing {{instruction}}",
                self.id
            );
        }
        for alias in &self.aliases {
            ensure!(word(alias, "._-"), "{}: invalid alias {alias:?}", self.id);
        }
        if let Some(native) = &self.native {
            ensure!(
                !native.command.is_empty() && bare(&native.command),
                "{}: native.command must be a bare name or an absolute path",
                self.id
            );
            if let Some(env) = &native.env {
                ensure!(word(env, "_"), "{}: invalid native.env", self.id);
            }
        }
        if let Some(adapter) = &self.adapter {
            ensure!(
                word(&adapter.version, ".-+"),
                "{}: adapter.version must be a plain version",
                self.id
            );
            ensure!(
                usize::from(adapter.npm.is_some())
                    + usize::from(adapter.pypi.is_some())
                    + usize::from(!adapter.binary.is_empty())
                    == 1,
                "{}: adapter is an npm package, a PyPI package or archives, one of the three",
                self.id
            );
            if let Some(package) = &adapter.pypi {
                ensure!(
                    word(package, "._-") && !package.starts_with(['-', '.']),
                    "{}: invalid PyPI package name",
                    self.id
                );
            }
            // The adapter's directory and its executable are named after the command.
            ensure!(
                Path::new(&self.command).components().count() == 1 && word(&self.command, "._-"),
                "{}: a harness with an adapter names its command plainly",
                self.id
            );
            if let Some(package) = &adapter.npm {
                ensure!(
                    word(package, "@/._-") && !package.starts_with('-') && !package.contains(".."),
                    "{}: invalid npm package name",
                    self.id
                );
            }
            for (platform, archive) in &adapter.binary {
                ensure!(
                    word(platform, "_-"),
                    "{}: invalid platform {platform:?}",
                    self.id
                );
                ensure!(
                    archive.archive.starts_with("https://")
                        || archive.archive.starts_with("http://127.0.0.1:"),
                    "{}: an archive is fetched over https",
                    self.id
                );
                ensure!(
                    archive.sha256.len() == 64
                        && archive.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                    "{}: an archive is pinned by its SHA-256",
                    self.id
                );
                ensure!(
                    home_relative(archive.cmd.trim_start_matches("./")),
                    "{}: cmd must stay inside the archive",
                    self.id
                );
            }
        }
        for file in self
            .signin
            .files
            .iter()
            .chain(&self.signin.here)
            .chain(&self.signin.carried)
            .chain(&self.signin.providers)
            .chain(&self.signin.sandbox_dir)
            .chain(&self.skills)
            .chain(&self.reads)
        {
            ensure!(
                home_relative(file),
                "{}: sign-in files are paths under the home directory: {file:?}",
                self.id
            );
        }
        if let Some(token) = &self.signin.token {
            ensure!(
                token.command.first().is_some_and(|command| bare(command)) && word(&token.env, "_"),
                "{}: a sign-in token is a command and the variable it is kept under",
                self.id
            );
        }
        for variable in &self.signin.env {
            ensure!(
                word(variable, "_"),
                "{}: invalid variable {variable:?}",
                self.id
            );
        }
        if let Some(login) = &self.signin.login {
            ensure!(
                crate::login::descriptor_command(self, login).is_some(),
                "{}: signin.login must use the native CLI or an alias with fixed sign-in arguments",
                self.id
            );
        }
        for stored in &self.signin.acp {
            ensure!(
                word(&stored.method, "._-:")
                    && stored
                        .requires_env
                        .as_ref()
                        .is_none_or(|v| self.signin.env.contains(v)),
                "{}: ACP sign-in needs a method ID and, if required, a declared sign-in variable",
                self.id
            );
        }
        if let Some(package) = &self.install.npm {
            ensure!(
                word(package, "@/._-") && !package.starts_with('-') && !package.contains(".."),
                "{}: invalid npm package name",
                self.id
            );
        }
        for phrase in self.errors.limit.iter().chain(&self.errors.reply) {
            ensure!(
                !phrase.trim().is_empty() && *phrase == phrase.to_lowercase(),
                "{}: limit phrases are lowercase and not empty",
                self.id
            );
        }
        Ok(())
    }
    /// Every name its ACP command or its CLI goes by.
    fn commands(&self) -> impl Iterator<Item = &str> {
        [self.command.as_str()]
            .into_iter()
            .chain(self.native.as_ref().map(|n| n.command.as_str()))
            .chain(self.aliases.iter().map(String::as_str))
    }
    /// The agent entry this harness is, as a preset.
    pub fn agent(&self) -> AgentConfig {
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        let mut agent = AgentConfig::preset(&self.id, self.provider, &self.command, &args);
        agent.acp_version = self.acp_version;
        if self.registered {
            agent.harness = Some(self.id.clone());
        }
        agent.env = self.env.clone();
        agent.web = self.web;
        agent.browser = self.browser;
        agent.image = self.image;
        agent.enabled = !self.off;
        agent
    }
    /// A descriptor that says nothing yet, for the ones written here to start from.
    pub fn blank() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            provider: Provider::new("unknown").expect("a provider name"),
            command: String::new(),
            acp_version: AcpVersion::default(),
            args: vec![],
            env: Default::default(),
            aliases: vec![],
            preset: false,
            off: false,
            detected: false,
            registered: false,
            web: false,
            browser: false,
            image: false,
            native: None,
            adapter: None,
            lean: Default::default(),
            prompt_meta: None,
            errors: Default::default(),
            usage: Default::default(),
            subagents: Default::default(),
            unattended_mode: None,
            mcp_hint: None,
            reads: vec![],
            skills: None,
            color: None,
            quota: None,
            signin: Default::default(),
            install: Default::default(),
            registry: None,
            sources: vec![],
        }
    }
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// The harnesses known in one place: the bundled ones, and over them the ones installed there.
#[derive(Debug, Clone, Default)]
pub struct Set {
    harnesses: Vec<Arc<Harness>>,
    /// Installed files that were not taken, and why.
    pub problems: Vec<(PathBuf, String)>,
}
const BUNDLED: [&str; 8] = [
    include_str!("../harnesses/codex.toml"),
    include_str!("../harnesses/claude.toml"),
    include_str!("../harnesses/antigravity.toml"),
    include_str!("../harnesses/opencode.toml"),
    include_str!("../harnesses/gemini.toml"),
    include_str!("../harnesses/grok-build.toml"),
    include_str!("../harnesses/cursor.toml"),
    include_str!("../harnesses/muse-code.toml"),
];
pub fn directory(data: &Path) -> PathBuf {
    data.join("harnesses")
}
impl Set {
    pub fn bundled() -> Self {
        // A roster refresh and a registry scan can both consult the same
        // descriptors repeatedly. Only the per-directory overlay changes.
        static BUILT_INS: OnceLock<Set> = OnceLock::new();
        BUILT_INS
            .get_or_init(|| Self {
                harnesses: BUNDLED
                    .iter()
                    .map(|text| Arc::new(Harness::parse(text).expect("bundled harness")))
                    .collect(),
                problems: vec![],
            })
            .clone()
    }
    /// The bundled harnesses and the ones under `<data>/harnesses/`. An installed file of a
    /// bundled id replaces it — that is how a pin is moved without a release — and one that
    /// does not parse is left out and named, never fatal.
    pub fn read(data: &Path) -> Self {
        let mut set = Self::bundled();
        let Ok(entries) = std::fs::read_dir(directory(data)) else {
            return set;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        paths.sort();
        for path in paths {
            let parsed = std::fs::read_to_string(&path)
                .map_err(anyhow::Error::from)
                .and_then(|text| Harness::parse(&text))
                .and_then(|harness| {
                    ensure!(
                        path.file_stem().is_some_and(|s| *s == *harness.id),
                        "the file is named after the harness id ({}.toml)",
                        harness.id
                    );
                    Ok(harness)
                });
            match parsed {
                Ok(harness) => set.put(harness),
                Err(error) => set.problems.push((path, format!("{error:#}"))),
            }
        }
        set
    }
    fn put(&mut self, mut harness: Harness) {
        // Old auto-detected files follow the same launch defaults as a fresh
        // scan. Leave user-authored descriptors and explicit installs alone.
        if harness.detected
            && harness
                .registry
                .as_ref()
                .is_some_and(|r| r.id == harness.id)
        {
            registry::launch_defaults(&harness.id, &mut harness.args, &mut harness.env);
        }
        match self.harnesses.iter_mut().find(|h| h.id == harness.id) {
            Some(existing) => {
                // Files discovered before this CLI was bundled had no sign-in
                // information. Preserve their install pin and roster settings.
                if harness
                    .registry
                    .as_ref()
                    .is_some_and(|listing| registry::local_id(&listing.id) == existing.id)
                    && harness.signin.is_empty()
                    && harness.command == existing.command
                    && !existing.preset
                {
                    harness.signin = existing.signin.clone();
                    if harness.detected {
                        if harness.provider.as_str() == harness.id {
                            harness.provider = existing.provider;
                        }
                        if harness.skills.is_none() {
                            harness.skills.clone_from(&existing.skills);
                        }
                        if harness.reads.is_empty() {
                            harness.reads.clone_from(&existing.reads);
                        }
                    }
                }
                *existing = Arc::new(harness);
            }
            None => self.harnesses.push(Arc::new(harness)),
        }
    }
    pub fn all(&self) -> &[Arc<Harness>] {
        &self.harnesses
    }
    pub fn get(&self, id: &str) -> Option<Arc<Harness>> {
        self.harnesses.iter().find(|h| h.id == id).cloned()
    }
    /// The harness a command is, by the name of its file.
    pub fn by_command(&self, command: &str) -> Option<Arc<Harness>> {
        let name = name_of(command);
        self.harnesses
            .iter()
            .find(|h| !h.registered && h.commands().any(|c| name_of(c) == name))
            .cloned()
    }
    /// The harness an agent entry is: the one it names, else by its command, else by its id
    /// where the provider is the same — one rule for every place that asks.
    pub fn of(&self, agent: &AgentConfig) -> Option<Arc<Harness>> {
        if let Some(named) = &agent.harness {
            return self.get(named);
        }
        self.by_command(&agent.command)
            .or_else(|| self.get(&agent.id).filter(|h| h.provider == agent.provider))
            .or_else(|| self.named_in(agent))
    }
    /// The harness an id is a variant of: `my-codex` under Codex's provider is a Codex. A
    /// whole word of the id, never a fragment, and never across providers.
    fn named_in(&self, agent: &AgentConfig) -> Option<Arc<Harness>> {
        self.harnesses
            .iter()
            .find(|h| {
                !h.registered
                    && h.provider == agent.provider
                    && agent.id.split(['-', '_']).any(|word| word == h.id)
            })
            .cloned()
    }
    pub fn presets(&self) -> Vec<AgentConfig> {
        self.harnesses
            .iter()
            .filter(|h| h.preset)
            .map(|h| h.agent())
            .collect()
    }
    /// A provider's wording for a spent account. A provider nobody wrote any for is read
    /// against all of them: every one of these phrases means a limit whoever says it.
    pub fn limits(&self, provider: Provider) -> Vec<&str> {
        let own: Vec<&str> = self
            .harnesses
            .iter()
            .filter(|h| h.provider == provider)
            .flat_map(|h| h.errors.limit.iter().map(String::as_str))
            .collect();
        if !own.is_empty() {
            return own;
        }
        self.harnesses
            .iter()
            .flat_map(|h| h.errors.limit.iter().map(String::as_str))
            .collect()
    }
    /// Whether a finished reply opens with this provider's words for a spent account, among those
    /// known to give them as a reply.
    pub fn says_spent(&self, provider: Provider, reply: &str) -> bool {
        let reply = reply.to_lowercase();
        self.harnesses
            .iter()
            .filter(|h| h.provider == provider)
            .flat_map(|h| &h.errors.reply)
            .any(|phrase| reply.starts_with(phrase.as_str()))
    }
    /// Reads a tool update's `_meta` in every harness's words. The paths are each harness's
    /// own namespace, so reading all of them cannot take one harness's field for another's,
    /// and the update need not say which harness sent it.
    pub fn nested(&self, meta: &serde_json::Value) -> Nested {
        let mut nested = Nested::default();
        for shape in self.harnesses.iter().map(|h| &h.subagents) {
            if nested.parent.is_none() {
                nested.parent = shape
                    .parent
                    .as_deref()
                    .and_then(|path| Subagents::at(meta, path))
                    .map(str::to_owned);
            }
            if nested.tool_name.is_none()
                && let Some(name) = shape
                    .name
                    .as_deref()
                    .and_then(|path| Subagents::at(meta, path))
            {
                nested.starts_agent = shape.tools.iter().any(|tool| tool == name);
                nested.tool_name = Some(name.to_owned());
            }
        }
        nested
    }
    /// The colour a provider's name is drawn in, where a harness of it names one.
    pub fn color(&self, provider: Provider) -> Option<u8> {
        self.harnesses
            .iter()
            .filter(|h| h.provider == provider)
            .find_map(|h| h.color)
    }
    /// Every repository file some harness reads as its own configuration, in a fixed order.
    pub fn reads(&self) -> Vec<&str> {
        let mut files: Vec<&str> = self
            .harnesses
            .iter()
            .flat_map(|h| h.reads.iter().map(String::as_str))
            .collect();
        files.sort_unstable();
        files.dedup();
        files
    }
    /// What an agent's token figure covers, where its harness says.
    pub fn covers(&self, agent: &AgentConfig) -> Option<Covers> {
        self.of(agent).and_then(|h| h.usage.covers)
    }
    pub fn model_scoped(&self, provider: Provider) -> bool {
        self.harnesses
            .iter()
            .any(|h| h.provider == provider && h.errors.model_scoped)
    }
}

static KNOWN: OnceLock<RwLock<Arc<Set>>> = OnceLock::new();
fn cell() -> &'static RwLock<Arc<Set>> {
    KNOWN.get_or_init(|| RwLock::new(Arc::new(Set::bundled())))
}
/// The harnesses this process knows: the bundled ones until `load` has read a data directory.
pub fn known() -> Arc<Set> {
    cell().read().expect("harness set").clone()
}
/// Reads the harnesses installed under a data directory into this process's set.
pub fn load(data: &Path) -> Arc<Set> {
    let set = Arc::new(Set::read(data));
    *cell().write().expect("harness set") = set.clone();
    set
}
/// Resolve a proposed install in the one-shot `agents add` process. Other
/// readers keep the previous roster until installation succeeds and the
/// descriptor is atomically written by `save`.
pub(crate) fn stage_install(harness: &Harness) -> Result<()> {
    harness.validate()?;
    let mut set = cell().write().expect("harness set");
    Arc::make_mut(&mut set).put(harness.clone());
    Ok(())
}
pub fn of(agent: &AgentConfig) -> Option<Arc<Harness>> {
    known().of(agent)
}
pub fn by_command(command: &str) -> Option<Arc<Harness>> {
    known().by_command(command)
}

/// Writes a descriptor under `<data>/harnesses/`, whole or not at all.
pub fn save(data: &Path, harness: &Harness) -> Result<PathBuf> {
    write_descriptor(data, harness, true)
}

fn save_new(data: &Path, harness: &Harness) -> Result<PathBuf> {
    write_descriptor(data, harness, false)
}

fn write_descriptor(data: &Path, harness: &Harness, replace: bool) -> Result<PathBuf> {
    harness.validate()?;
    let directory = directory(data);
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{}.toml", harness.id));
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    use std::io::Write;
    file.write_all(toml::to_string_pretty(harness)?.as_bytes())?;
    if replace {
        file.persist(&path)?;
    } else {
        file.persist_noclobber(&path)?;
    }
    Ok(path)
}
/// Removes an installed descriptor and what was measured of it. A bundled harness has no file
/// to remove: it is turned off in the configuration (`enabled = false`).
pub fn remove(data: &Path, id: &str) -> Result<()> {
    ensure!(word(id, "-_"), "invalid harness id");
    let path = directory(data).join(format!("{id}.toml"));
    if !path.is_file() {
        if Set::bundled().get(id).is_some() {
            bail!(
                "{id} is built in; turn it off with `enabled = false` under its [[agents]] entry"
            );
        }
        bail!("no installed harness named {id}");
    }
    std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    let _ = std::fs::remove_file(check::path(data, id));
    Ok(())
}
