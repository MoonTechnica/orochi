//! Explicit local registration. No catalog lookup, downloads or shell parsing.
//! The person operating the CLI or desktop chooses a trusted program. A
//! successful ACP exchange proves protocol support, never program safety.
use super::{AcpVersion, Harness, Set, check, registry};
use crate::{config::Config, discovery, types::Provider};
use anyhow::{Context, Result, ensure};
use std::path::Path;

#[derive(Debug, clap::Args, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    /// A new local agent ID.
    pub id: String,
    /// Display name for the harness.
    #[arg(long)]
    pub name: Option<String>,
    /// The provider for routing and cost history (defaults to the ID).
    #[arg(long)]
    pub provider: Option<String>,
    /// The version to negotiate. V2 is in preview.
    #[arg(long, value_enum, default_value = "v1")]
    pub protocol: AcpVersion,
    /// A trusted program and its arguments after --. No shell expansion.
    #[arg(last = true, required = true, num_args = 1.., allow_hyphen_values = true)]
    pub launch: Vec<String>,
}

/// Accidental credentials in command lines would be visible in the process
/// list and in the saved descriptor. Login and key management stay with the
/// CLI. Secret names (e.g. Deno's --allow-env) are not secret values.
fn check_arg(arg: &str) -> Result<()> {
    ensure!(
        arg.len() <= 8192 && !arg.chars().any(char::is_control),
        "invalid launch argument"
    );
    ensure!(
        !arg.contains('<') || !arg.contains('>'),
        "replace all setup placeholders before registering"
    );
    let lower = arg.to_ascii_lowercase();
    let key = lower
        .split(['=', ' ', ':'])
        .next()
        .unwrap_or_default()
        .trim_start_matches('-')
        .replace('_', "-");
    let sensitive = [
        "key",
        "api-key",
        "apikey",
        "access-token",
        "accesstoken",
        "token",
        "auth-token",
        "authtoken",
        "refresh-token",
        "refreshtoken",
        "password",
        "passwd",
        "authorization",
        "bearer",
        "cookie",
        "secret",
        "client-secret",
        "clientsecret",
    ];
    let credential = sensitive.contains(&key.as_str())
        || ((lower.starts_with('-') || lower.contains('='))
            && ["-api-key", "-token", "-password", "-secret", "-auth-key"]
                .iter()
                .any(|suffix| key.ends_with(suffix)))
        || [
            "bearer ",
            "authorization:",
            "api_key=",
            "api-key=",
            "apikey=",
            "token=",
            "password=",
            "secret=",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        || lower.split(['=', ' ', ':']).any(|part| {
            ["sk-", "ghp_", "github_pat_", "xoxb-"]
                .iter()
                .any(|prefix| part.starts_with(prefix))
        })
        || lower.split_once("://").is_some_and(|(_, url)| {
            url.split('/').next().unwrap_or_default().contains('@') || url.contains(['?', '#'])
        });
    ensure!(
        !credential,
        "do not put credentials in ACP arguments. Use the agent's own login or credential manager"
    );
    Ok(())
}

impl Registration {
    /// Validate before exposing local arguments to the CLI sidecar. Pass each
    /// as a separate OS argument, even when a path contains spaces.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.id.len() <= 64
                && self.id.starts_with(|c: char| c.is_ascii_lowercase())
                && self
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c)),
            "invalid local agent ID"
        );
        if let Some(name) = &self.name {
            ensure!(
                name.chars().count() <= 100 && !name.chars().any(char::is_control),
                "invalid ACP display name"
            );
        }
        if let Some(provider) = &self.provider {
            ensure!(Provider::new(provider).is_some(), "invalid provider name");
        }
        let command = self
            .launch
            .first()
            .context("supply an ACP program after --")?;
        ensure!(
            !command.trim().is_empty() && !command.starts_with('-'),
            "invalid ACP executable"
        );
        ensure!(self.launch.len() <= 129, "too many ACP arguments");
        for arg in &self.launch {
            check_arg(arg)?;
        }
        Ok(())
    }

    fn descriptor(self, config: &Config, data: &Path) -> Result<Harness> {
        self.validate()?;
        let Self {
            id,
            name,
            provider,
            protocol,
            launch,
        } = self;
        let mut launch = launch.into_iter();
        let command = launch.next().context("supply an ACP program after --")?;
        let provider = match provider {
            Some(name) => Provider::new(&name).context("invalid provider name")?,
            None => registry::provider_for(&id)?,
        };
        let mut harness = Harness {
            id,
            name: name.unwrap_or_default(),
            command,
            args: launch.collect(),
            provider,
            acp_version: protocol,
            registered: true,
            preset: true,
            off: true,
            ..Harness::blank()
        };
        harness.validate()?;
        let id = &harness.id;
        ensure!(
            registry::local_id(id) == id
                && Set::read(data).get(id).is_none()
                && !super::directory(data).join(format!("{id}.toml")).exists()
                && !config.agents.iter().any(|a| a.id == *id),
            "agent {id} already exists or names a registry alias. Choose another ID"
        );
        let search = crate::setup::search_path(Some(data));
        let resolved = discovery::find_in(&harness.command, &search)
            .context("ACP executable not found. Install it first or use an absolute path")?;
        // Preserve the launch name of symlinked commands while protecting
        // subsequent sessions from changes in the user's search path.
        harness.command = resolved
            .to_str()
            .context("ACP executable path is not UTF-8")?
            .to_owned();
        Ok(harness)
    }

    pub(crate) async fn run(self, config: &Config, data: &Path) -> Result<check::Report> {
        let harness = self.descriptor(config, data)?;
        let report = check::registration(config, data, &harness).await?;
        super::save_new(data, &harness)?;
        // A report is a cache. A failure to cache must not turn an already
        // persisted registration into an apparent failed operation.
        if let Err(error) = check::keep(data, &report) {
            tracing::warn!(%error, "could not keep the ACP check");
        }
        super::load(data);
        Ok(report)
    }
}
