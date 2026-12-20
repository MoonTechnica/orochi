//! ACP v1 authentication for configured agents with no native login recipe.
//! No application OAuth client, token handling, workspace or prompts.
use crate::{
    acp::Client,
    config::{AgentConfig, Config},
    discovery,
};
use agent_client_protocol::schema::v1::{AuthMethod, AuthMethodTerminal};
use anyhow::{Context, Result, bail, ensure};
use std::{io::Write, path::Path, time::Duration};

fn display(line: &str) -> String {
    line.chars().filter(|c| !c.is_control()).take(100).collect()
}

/// ACP terminal auth appends arguments to the existing executable. Never
/// send agent-controlled text to a shell or an interpreter's eval option.
pub(super) fn direct_command(program: &str) -> bool {
    let name = Path::new(program)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    !name.ends_with(".cmd")
        && !name.ends_with(".bat")
        && !matches!(
            name.trim_end_matches(".exe"),
            "sh" | "bash"
                | "zsh"
                | "dash"
                | "csh"
                | "tcsh"
                | "ksh"
                | "ash"
                | "fish"
                | "cmd"
                | "powershell"
                | "pwsh"
                | "ssh"
                | "env"
                | "osascript"
                | "sudo"
        )
}

pub(super) fn sign_in_arg(s: &str) -> bool {
    s.len() <= 256
        && !s.chars().any(char::is_control)
        && !matches!(
            s.split('=').next().unwrap_or_default(),
            "-c" | "-e"
                | "--eval"
                | "--command"
                | "-p"
                | "--prompt"
                | "--exec"
                | "--print"
                | "--api-key"
                | "--token"
                | "--auth-token"
                | "--access-token"
                | "--password"
        )
}

pub(crate) fn safe_program(config: &AgentConfig) -> bool {
    direct_command(&config.command) && config.args.iter().all(|arg| sign_in_arg(arg))
}

fn check_terminal(config: &AgentConfig, method: &AuthMethodTerminal) -> Result<()> {
    ensure!(
        safe_program(config),
        "terminal login requires a directly launched CLI"
    );
    ensure!(
        method.args.len() <= 32 && method.args.iter().all(|s| sign_in_arg(s)),
        "unsafe terminal login arguments"
    );
    // The agent can select its own interactive login mode. It cannot change
    // how the program is looked up, where credentials go, or who it trusts.
    ensure!(
        method.env.len() <= 16
            && method.env.iter().all(|(key, value)| {
                let name = key.to_ascii_uppercase();
                name.len() <= 80
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && (name.ends_with("_LOGIN")
                        || name.ends_with("_AUTH_MODE")
                        || name.ends_with("_AUTH_METHOD")
                        || name.ends_with("_LOGIN_MODE")
                        || name.ends_with("_TERMINAL_AUTH"))
                    && ![
                        "PATH", "LD_", "DYLD_", "NODE_", "BASH_", "PYTHON", "SSL_", "GIT_", "HTTP",
                        "RUST_",
                    ]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            }),
        "unsafe terminal login environment"
    );
    Ok(())
}

fn choice(methods: &[AuthMethod]) -> Result<&AuthMethod> {
    if let [one] = methods {
        return Ok(one);
    }
    ensure!(
        !methods.is_empty(),
        "no interactive authentication method advertised. Check the agent's own sign-in or API key settings."
    );
    for (i, method) in methods.iter().enumerate() {
        eprintln!("  {}. {}", i + 1, display(method.name()));
    }
    eprint!("Choose a sign-in method [1-{}] ", methods.len());
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let index = line
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1));
    index
        .and_then(|i| methods.get(i))
        .ok_or_else(|| super::Cancelled.into())
}

async fn verify(client: &mut Client) -> Result<()> {
    ensure!(
        client.login_status().await != Some(false),
        "the agent still requires sign-in"
    );
    Ok(())
}

pub(super) async fn run(
    config: &Config,
    agent: &AgentConfig,
    data: &Path,
    pending_only: bool,
) -> Result<()> {
    let launch = discovery::inspect(agent, &config.discovery, data)
        .launch
        .context("the ACP program is not installed")?;
    let dir = tempfile::tempdir()?;
    // Standalone login runs before normal workspace startup. The ACP
    // supervisor applies the isolated launch directory to the child.
    #[cfg(unix)]
    crate::process::enable(std::env::current_exe()?, data.join("processes"))?;
    let timeout = Duration::from_secs(config.scheduler.discovery_timeout_secs);
    let mut client = Client::for_login(launch.clone(), dir.path(), timeout)
        .await
        .map_err(|_| anyhow::anyhow!("the agent did not initialize for sign-in"))?;
    // An external sign-in may have resolved the pending request. A named
    // command always allows reauthorization, even for configured credentials.
    if pending_only && client.login_status().await == Some(true) {
        client.stop().await;
        eprintln!(
            "{} reports no sign-in needed. To sign in again use /login {}.",
            agent.id, agent.id
        );
        return Ok(());
    }
    let interactive: Vec<_> = client.advertised["authMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let parsed: AuthMethod = serde_json::from_value(value.clone()).ok()?;
            match (value.get("type"), &parsed) {
                (None, AuthMethod::Agent(_)) => {}
                (Some(tag), AuthMethod::Agent(_)) if tag == "agent" => {}
                (Some(tag), AuthMethod::Terminal(t))
                    if tag == "terminal"
                        && value
                            .get("args")
                            .is_none_or(|v| v == &serde_json::json!(t.args))
                        && value
                            .get("env")
                            .is_none_or(|v| v == &serde_json::json!(t.env))
                        && check_terminal(&launch, t).is_ok() => {}
                _ => return None,
            }
            Some(parsed)
        })
        .collect();
    match choice(&interactive)? {
        AuthMethod::Agent(method) => {
            eprintln!("{} · {}", agent.id, display(&method.name));
            let result = tokio::select! {
                response = async {
                    client.authenticate(method.id.clone()).await
                        .map_err(|_| anyhow::anyhow!("the agent did not complete sign-in"))?;
                    verify(&mut client).await
                } => response,
                _ = tokio::signal::ctrl_c() => Err(super::Cancelled.into()),
            };
            client.stop().await;
            result
        }
        AuthMethod::Terminal(method) => {
            client.stop().await;
            eprintln!(
                "{} · {} · additional arguments {:?} · environment {:?}",
                agent.id,
                display(&method.name),
                method.args,
                method.env
            );
            let status = tokio::process::Command::new(&launch.command)
                .args(&launch.args)
                .args(&method.args)
                .envs(&launch.env)
                .envs(&method.env)
                .current_dir(dir.path())
                .kill_on_drop(true)
                .status()
                .await?;
            super::finished(status)?;
            // Success is the terminal process's exit status. Reconnect without
            // sending authenticate, session/new or any billable prompt.
            let mut fresh = Client::for_login(launch, dir.path(), timeout)
                .await
                .map_err(|_| anyhow::anyhow!("the agent did not reconnect after sign-in"))?;
            let result = verify(&mut fresh).await;
            fresh.stop().await;
            result
        }
        _ => bail!("this authentication method uses credentials configured outside Orochi"),
    }
}
