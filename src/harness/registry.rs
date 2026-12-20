//! Harnesses taken from the ACP registry (`orochi agents add`).
//!
//! The registry (<https://github.com/agentclientprotocol/registry>, format read 2026-12-17)
//! lists agents that speak ACP and how each is distributed: an npm package at a pinned
//! version, an archive per platform with an optional SHA-256, or a Python package for `uvx`.
//! An entry becomes a descriptor here, and only where Orochi's own rule for anything it
//! installs can be kept — a pinned version, nothing run at install, a checksum for whatever is
//! downloaded. So an archive without a checksum and a Python package with no exact version
//! are named and left to the person, never fetched.
use super::{Adapter, Archive, Harness, Listed};
use crate::types::Provider;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path, time::Duration};

pub const INDEX: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
/// The registry's ids for harnesses Orochi already describes, and the id each has here.
const BUILT_IN: [(&str, &str); 8] = [
    ("claude-acp", "claude"),
    ("codex-acp", "codex"),
    ("antigravity-acp", "antigravity"),
    ("opencode", "opencode"),
    ("opencode-v2", "opencode"),
    ("gemini", "gemini"),
    ("grok-build", "grok-build"),
    ("cursor", "cursor"),
];

#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    pub distribution: Distribution,
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Distribution {
    #[serde(default)]
    pub npx: Option<Package>,
    #[serde(default)]
    pub uvx: Option<Package>,
    #[serde(default)]
    pub binary: BTreeMap<String, Binary>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Binary {
    pub archive: String,
    pub cmd: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct Index {
    agents: Vec<Entry>,
}

/// How Orochi would put an entry in on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Npm,
    Archive,
    /// A PyPI package at one version, installed from wheels with `uv`.
    Python,
    /// Already described by a bundled harness.
    BuiltIn(&'static str),
    /// Listed, but nothing Orochi installs: the reason is the entry's.
    ByHand(&'static str),
}
/// An id as published by the ACP registry, including an older published alias.
pub fn bundled_id(id: &str) -> Option<&'static str> {
    BUILT_IN
        .iter()
        .find(|(listed, _)| *listed == id)
        .map(|(_, here)| *here)
}

impl Entry {
    pub fn built_in(&self) -> Option<&'static str> {
        bundled_id(&self.id)
    }
    fn archive(&self) -> Option<&Binary> {
        self.distribution.binary.get(&super::platform()?)
    }
    pub fn way(&self) -> Way {
        if let Some(here) = self.built_in() {
            return Way::BuiltIn(here);
        }
        if self.archive().is_some_and(|b| b.sha256.is_some()) {
            return Way::Archive;
        }
        if self.distribution.npx.is_some() {
            return Way::Npm;
        }
        if self.archive().is_some() {
            return Way::ByHand("its archive is published without a checksum");
        }
        if !self.distribution.binary.is_empty() {
            return Way::ByHand("no build is published for this platform");
        }
        if let Some(uvx) = &self.distribution.uvx {
            // The launcher beside the package is a shell script.
            return match requirement(&uvx.package) {
                Some(_) if cfg!(unix) => Way::Python,
                Some(_) => Way::ByHand("Python packages are installed on macOS and Linux only"),
                None => Way::ByHand("its Python package names no exact version"),
            };
        }
        Way::ByHand("it names no distribution")
    }
}

/// The registry's index. `OROCHI_ACP_REGISTRY` points a test at its own copy.
pub async fn fetch() -> Result<Vec<Entry>> {
    let url = std::env::var("OROCHI_ACP_REGISTRY").unwrap_or_else(|_| INDEX.into());
    ensure!(
        url.starts_with("https://")
            || url.starts_with("http://127.0.0.1:")
            || url.starts_with("http://localhost:"),
        "the registry is read over https"
    );
    let client = reqwest::Client::builder()
        .user_agent(concat!("orochi/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()?;
    let response = client
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .context("the ACP registry could not be read")?;
    let bytes = response.bytes().await?;
    ensure!(
        bytes.len() <= 8 << 20,
        "the registry index is larger than 8 MiB"
    );
    let index: Index =
        serde_json::from_slice(&bytes).context("the registry index is not in its format")?;
    Ok(index.agents)
}

/// `@scope/name@1.2.3` or `name@1.2.3` as (package, version). A package with no version is
/// not pinned and is not taken.
fn pinned(spec: &str) -> Option<(&str, &str)> {
    let at = spec.rfind('@').filter(|at| *at > 0)?;
    let (package, version) = (&spec[..at], &spec[at + 1..]);
    (!package.is_empty() && !version.is_empty()).then_some((package, version))
}

/// `name==1.2.3` or `name@1.2.3`, extras dropped, as (package, version): the command `uvx`
/// runs is the one named after the package.
fn requirement(spec: &str) -> Option<(&str, &str)> {
    let (package, version) = spec.split_once("==").or_else(|| pinned(spec))?;
    let package = package.split('[').next()?.trim();
    let exact = !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
    (!package.is_empty() && exact).then_some((package, version.trim()))
}

/// A provider name for a harness nobody has written a policy for: its own id, cut to what a
/// provider name may be. It is priced by the generic policy until one is written.
pub(super) fn provider_for(id: &str) -> Result<Provider> {
    let name: String = id.chars().take(Provider::MAX).collect();
    Provider::new(name.trim_end_matches(['-', '_']))
        .with_context(|| format!("{id:?} cannot be a provider name; pass --provider"))
}

/// The descriptor an entry becomes on this machine. `command` is still the package's own name
/// for an npm entry; `add` asks npm which command the package installs.
pub fn describe(entry: &Entry, provider: Option<Provider>) -> Result<Harness> {
    let way = entry.way();
    let (adapter, command, args, env) = match way {
        Way::BuiltIn(here) => bail!("{} is built in as `{here}`", entry.id),
        Way::ByHand(reason) => bail!(
            "Orochi does not install {}: {reason}. Install it yourself and add it as an \
             [[agents]] entry with its ACP command{}",
            entry.id,
            entry
                .repository
                .as_deref()
                .or(entry.website.as_deref())
                .map(|url| format!(" ({url})"))
                .unwrap_or_default()
        ),
        Way::Archive => {
            let binary = entry.archive().expect("an archive for this platform");
            let command = Path::new(binary.cmd.trim_start_matches("./"))
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (
                Adapter {
                    npm: None,
                    pypi: None,
                    version: entry.version.clone(),
                    // Every platform's pinned archive, so the file is the same on each machine.
                    binary: entry
                        .distribution
                        .binary
                        .iter()
                        .filter_map(|(platform, b)| {
                            Some((
                                platform.clone(),
                                Archive {
                                    archive: b.archive.clone(),
                                    sha256: b.sha256.clone()?.to_ascii_lowercase(),
                                    cmd: b.cmd.replace('\\', "/"),
                                },
                            ))
                        })
                        .collect(),
                },
                command,
                binary.args.clone(),
                binary.env.clone(),
            )
        }
        Way::Python => {
            let uvx = entry.distribution.uvx.as_ref().expect("a Python package");
            let (package, version) = requirement(&uvx.package).expect("an exact version");
            (
                Adapter {
                    npm: None,
                    pypi: Some(package.to_owned()),
                    version: version.to_owned(),
                    binary: BTreeMap::new(),
                },
                package.to_owned(),
                uvx.args.clone(),
                uvx.env.clone(),
            )
        }
        Way::Npm => {
            let npx = entry.distribution.npx.as_ref().expect("an npm package");
            let (package, version) = pinned(&npx.package).with_context(|| {
                format!("{} names no pinned version ({})", entry.id, npx.package)
            })?;
            (
                Adapter {
                    npm: Some(package.to_owned()),
                    pypi: None,
                    version: version.to_owned(),
                    binary: BTreeMap::new(),
                },
                package.rsplit('/').next().unwrap_or(package).to_owned(),
                npx.args.clone(),
                npx.env.clone(),
            )
        }
    };
    let harness = Harness {
        id: entry.id.clone(),
        name: crate::context::bounded(&entry.name, 80),
        provider: match provider {
            Some(provider) => provider,
            None => provider_for(&entry.id)?,
        },
        command,
        args,
        env,
        aliases: vec![],
        preset: true,
        off: false,
        detected: false,
        web: false,
        browser: false,
        image: false,
        native: None,
        adapter: Some(adapter),
        lean: Default::default(),
        prompt_meta: None,
        errors: Default::default(),
        usage: Default::default(),
        subagents: Default::default(),
        unattended_mode: None,
        reads: vec![],
        skills: None,
        color: None,
        quota: None,
        signin: Default::default(),
        install: super::Install {
            docs: entry.website.clone().or(entry.repository.clone()),
            ..Default::default()
        },
        registry: Some(Listed {
            id: entry.id.clone(),
            version: entry.version.clone(),
        }),
        sources: vec![INDEX.into()],
    };
    harness.validate()?;
    Ok(harness)
}

/// An optional bundled harness, turned on with the registry's pin as
/// the way to put its command in. What Orochi already knows of it stays.
pub fn adopt(entry: &Entry, bundled: &Harness) -> Harness {
    let mut harness = bundled.clone();
    harness.preset = true;
    harness.registry = Some(Listed {
        id: entry.id.clone(),
        version: entry.version.clone(),
    });
    if harness.adapter.is_none()
        && harness.native.is_none()
        && let Some(npx) = &entry.distribution.npx
        && let Some((package, version)) = pinned(&npx.package)
        && npx.args == harness.args
    {
        harness.adapter = Some(Adapter {
            npm: Some(package.to_owned()),
            pypi: None,
            version: version.to_owned(),
            binary: BTreeMap::new(),
        });
    }
    harness
}

/// The command an npm package installs, asked of the npm registry without installing anything
/// (`npm view <package>@<version> bin --json`): the one named after the package, else its only
/// one.
pub async fn command_of(package: &str, version: &str, data: &Path) -> Result<String> {
    let path = crate::setup::search_path(Some(data));
    let npm = crate::discovery::find_in("npm", &path)
        .context("npm was not found; `orochi setup` puts Node.js in")?;
    let output = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::process::Command::new(npm)
            .args(["view", "--registry=https://registry.npmjs.org"])
            .arg(format!("{package}@{version}"))
            .args(["bin", "--json"])
            .env("PATH", &path)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("npm did not answer in time")??;
    ensure!(
        output.status.success(),
        "npm could not find {package}@{version}: {}",
        crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 500)
    );
    let bins: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let base = package.rsplit('/').next().unwrap_or(package);
    let name = match &bins {
        serde_json::Value::Object(map) if map.contains_key(base) => base.to_owned(),
        serde_json::Value::Object(map) if map.len() == 1 => {
            map.keys().next().expect("one key").clone()
        }
        serde_json::Value::Object(map) if !map.is_empty() => bail!(
            "{package} installs several commands ({}); add it by hand with the one that \
             speaks ACP",
            map.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
        serde_json::Value::String(_) => base.to_owned(),
        _ => bail!("{package}@{version} installs no command"),
    };
    Ok(name)
}
