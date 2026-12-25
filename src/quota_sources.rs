//! Read-only CLI quota probes. Credentials stay with the installed CLI.
use crate::{
    config::{AgentConfig, Config, QuotaProbe, QuotaProbeKind},
    storage::Store,
    types::*,
};
use anyhow::{Context, Result, ensure};
use futures::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub bucket: String,
    pub remaining: f64,
    #[serde(default, deserialize_with = "crate::agents::quota_time::stored")]
    pub reset_at: Option<i64>,
    pub model: Option<String>,
    /// Unknown Codex bucket-to-model mappings are displayed but never guessed.
    pub affects_routing: bool,
    /// A credit balance as the agent reports it (`unlimited`, `0`, or the amount). A credit
    /// window carries no quota fraction that routing could use; it only says what is left to pay
    /// with, so it is shown and never routed on.
    #[serde(default)]
    pub balance: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub agent: String,
    pub source: String,
    pub observed_at: i64,
    pub valid_until: i64,
    pub windows: Vec<Window>,
}
#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub agent: String,
    pub status: &'static str,
    pub detail: Option<String>,
    pub snapshot: Option<Snapshot>,
}

pub fn parse_codex(value: &Value, time: i64) -> Result<Vec<Window>> {
    let mut windows = vec![];
    let buckets: BTreeMap<String, Value> = if let Some(map) = value["rateLimitsByLimitId"]
        .as_object()
        .filter(|m| !m.is_empty())
    {
        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    } else if value["rateLimits"].is_object() {
        let bucket = value["rateLimits"]["limitId"].as_str().unwrap_or("codex");
        BTreeMap::from([(bucket.into(), value["rateLimits"].clone())])
    } else {
        BTreeMap::new()
    };
    for (bucket, limits) in buckets {
        for period in ["primary", "secondary"] {
            let v = &limits[period];
            let Some(used) = v["usedPercent"].as_f64() else {
                continue;
            };
            ensure!(
                used.is_finite() && (0.0..=100.0).contains(&used),
                "invalid quota percentage"
            );
            let reset_at = crate::agents::quota_time::reset(&v["resetsAt"]);
            if reset_at.is_some_and(|t| t <= time) {
                continue;
            }
            windows.push(Window {
                bucket: format!("{bucket}/{period}"),
                remaining: 1.0 - used / 100.0,
                reset_at,
                model: None,
                affects_routing: bucket == "codex",
                balance: None,
            });
        }
        // The app-server's own credit snapshot, beside the windows: `balance` is text it sends
        // (null when there is none to name), `hasCredits` and `unlimited` say the rest.
        let credits = &limits["credits"];
        if let Some(has) = credits["hasCredits"].as_bool() {
            let unlimited = credits["unlimited"].as_bool().unwrap_or(false);
            let balance = if unlimited {
                "unlimited".to_owned()
            } else if !has {
                // No credit to spend is a balance of zero, shown as one.
                "0".to_owned()
            } else {
                credits["balance"]
                    .as_str()
                    .filter(|b| !b.is_empty() && b.len() <= 24)
                    .map(str::to_owned)
                    .unwrap_or_else(|| "unknown".to_owned())
            };
            windows.push(Window {
                bucket: format!("{bucket}/credits"),
                remaining: 1.0,
                reset_at: None,
                model: None,
                affects_routing: false,
                balance: Some(balance),
            });
        }
    }
    Ok(windows)
}

/// Official Claude Code statusline payload; context-window percentages are unrelated to quota.
pub fn parse_claude_statusline(value: &Value, time: i64) -> Result<Vec<Window>> {
    let mut windows = vec![];
    for bucket in ["five_hour", "seven_day", "seven_day_fable", "spend_limit"] {
        let v = &value["rate_limits"][bucket];
        let Some(used) = v["used_percentage"].as_f64() else {
            continue;
        };
        ensure!(
            used.is_finite() && used >= 0.0 && (bucket == "spend_limit" || used <= 100.0),
            "invalid Claude quota percentage"
        );
        let reset_at = crate::agents::quota_time::reset(&v["resets_at"]);
        if reset_at.is_some_and(|t| t <= time) {
            continue;
        }
        windows.push(Window {
            bucket: bucket.into(),
            remaining: (1.0 - used / 100.0).clamp(0.0, 1.0),
            reset_at,
            model: None,
            affects_routing: bucket != "seven_day_fable",
            balance: None,
        });
    }
    Ok(windows)
}

pub fn apply(map: &mut RuntimeMap, snapshot: &Snapshot, time: i64) {
    if snapshot.observed_at > time {
        return;
    }
    for (_, state) in map
        .iter_mut()
        .filter(|((agent, _), _)| agent == &snapshot.agent)
    {
        state.clear_quota_snapshot();
    }
    let fresh = snapshot.valid_until > time;
    let live = |window: &&Window| {
        window.reset_at.is_none_or(|at| at > time)
            && (fresh || window.remaining == 0.0 && window.reset_at.is_some())
    };
    // A weekly pool of one tier (`seven_day_fable`) does not route the agent, but it does spend
    // its own models: while it is out, those are not offered, and the rest of the account is.
    for window in snapshot
        .windows
        .iter()
        .filter(live)
        .filter(|w| !w.affects_routing && w.model.is_none())
    {
        let Some(tier) = window
            .bucket
            .strip_prefix("seven_day_")
            .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase()))
        else {
            continue;
        };
        let key = format!("{}{tier}", crate::scheduler::quota::TIER);
        let state = map
            .entry((snapshot.agent.clone(), key.clone()))
            .or_insert_with(|| RuntimeState::new(&snapshot.agent, &key));
        observe_snapshot(
            state,
            &crate::agents::QuotaObservation {
                remaining: window.remaining,
                reset_at: window.reset_at.or(Some(snapshot.valid_until)),
                model: Some(key),
            },
            time,
        );
    }
    let mut groups: BTreeMap<String, Vec<&Window>> = BTreeMap::new();
    for window in snapshot
        .windows
        .iter()
        .filter(live)
        .filter(|w| w.affects_routing)
    {
        groups
            .entry(window.model.clone().unwrap_or("*".into()))
            .or_default()
            .push(window);
    }
    for (model, windows) in groups {
        let limiting = windows
            .iter()
            .min_by(|a, b| a.remaining.total_cmp(&b.remaining))
            .unwrap();
        let state = map
            .entry((snapshot.agent.clone(), model.clone()))
            .or_insert_with(|| RuntimeState::new(&snapshot.agent, &model));
        let exhausted: Vec<_> = windows.iter().filter(|w| w.remaining <= 0.0).collect();
        let reset_at = if exhausted.is_empty() {
            limiting.reset_at
        } else {
            Some(
                exhausted
                    .iter()
                    .map(|w| w.reset_at.unwrap_or(snapshot.valid_until))
                    .max()
                    .unwrap(),
            )
        };
        observe_snapshot(
            state,
            &crate::agents::QuotaObservation {
                remaining: limiting.remaining,
                reset_at,
                model: Some(model),
            },
            time,
        );
    }
}

fn observe_snapshot(
    state: &mut RuntimeState,
    observation: &crate::agents::QuotaObservation,
    time: i64,
) {
    state.before_quota_snapshot = Some(QuotaRuntime {
        status: state.status,
        remaining: state.quota_estimate,
        reset_at: state.reset_at,
        cooldown_until: state.cooldown_until,
        cooldown_reason: state.cooldown_reason,
    });
    crate::scheduler::quota::observe(state, observation, time);
}

#[cfg_attr(not(unix), allow(dead_code))]
struct ProcessGuard(Option<u32>);
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

async fn probe(
    probe: &QuotaProbe,
    agent: &AgentConfig,
    config: &Config,
    time: i64,
    workspace: &std::path::Path,
) -> Result<Snapshot> {
    // Antigravity asks once whether to trust a folder, and remembers the answer for that folder:
    // a fresh temporary folder would ask every time, so its probe runs in one kept under the
    // data directory. Every other probe starts in an empty temporary folder.
    let temporary;
    let directory: &std::path::Path = if matches!(probe.kind, QuotaProbeKind::AntigravityUsage) {
        std::fs::create_dir_all(workspace)?;
        workspace
    } else {
        temporary = tempfile::tempdir()?;
        temporary.path()
    };
    let terminal = matches!(
        probe.kind,
        QuotaProbeKind::ClaudeUsage | QuotaProbeKind::AntigravityUsage
    );
    let mut command = if terminal {
        let mut command = tokio::process::Command::new("python3");
        command.args([
            "-c",
            include_str!("quota_terminal.py"),
            if matches!(probe.kind, QuotaProbeKind::ClaudeUsage) {
                "claude_usage"
            } else {
                "antigravity_usage"
            },
            &config
                .quota
                .timeout_secs
                .saturating_sub(1)
                .max(1)
                .to_string(),
            &probe.command,
        ]);
        command
    } else {
        tokio::process::Command::new(&probe.command)
    };
    command
        .args(&probe.args)
        .envs(crate::pane::quiet_hooks())
        .envs(&agent.env)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if matches!(probe.kind, QuotaProbeKind::CodexAppServer) {
        command.arg("app-server");
    }
    #[cfg(unix)]
    command.process_group(0);
    // Starting the vendors' CLIs took 5 s of processor time and 740 MB at its peak (measured
    // 2026-12-25), every five minutes, for a meter: it is never in the person's way.
    #[cfg(unix)]
    crate::process::give_way(command.as_std_mut());
    let mut child = command.spawn().context("quota CLI could not be started")?;
    let _guard = ProcessGuard(child.id());
    let output = child.stdout.take().context("quota stdout unavailable")?;
    let work = async {
        let value: Value = match probe.kind {
            QuotaProbeKind::CodexAppServer => {
                let mut input = child.stdin.take().context("quota stdin unavailable")?;
                input.write_all(format!("{}\n", json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"orochi-quota","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}})).as_bytes()).await?;
                let mut lines = BufReader::new(output.take(1_048_577)).lines();
                let mut received = 0;
                let mut initialized = false;
                loop {
                    let line = lines
                        .next_line()
                        .await?
                        .context("quota CLI closed the connection")?;
                    received += line.len();
                    ensure!(received <= 1_048_576, "quota output too large");
                    let message: Value =
                        serde_json::from_str(&line).context("invalid quota RPC response")?;
                    if message["id"] == 1 && !initialized {
                        ensure!(
                            message.get("error").is_none(),
                            "quota CLI initialization failed"
                        );
                        initialized = true;
                        input.write_all(b"{\"method\":\"initialized\",\"params\":{}}\n{\"id\":2,\"method\":\"account/rateLimits/read\"}\n").await?;
                    } else if message["id"] == 2 && initialized {
                        ensure!(
                            message.get("error").is_none(),
                            "quota request failed; check CLI login and account support"
                        );
                        break message["result"].clone();
                    }
                }
            }
            QuotaProbeKind::Command
            | QuotaProbeKind::ClaudeUsage
            | QuotaProbeKind::AntigravityUsage => {
                drop(child.stdin.take());
                let mut bytes = Vec::new();
                output.take(1_048_577).read_to_end(&mut bytes).await?;
                ensure!(bytes.len() <= 1_048_576, "quota output too large");
                ensure!(child.wait().await?.success(), "quota command failed");
                serde_json::from_slice(&bytes).context("invalid quota command JSON")?
            }
        };
        let windows = match probe.kind {
            QuotaProbeKind::CodexAppServer => parse_codex(&value, time)?,
            QuotaProbeKind::Command
            | QuotaProbeKind::ClaudeUsage
            | QuotaProbeKind::AntigravityUsage => {
                ensure!(
                    value["schema_version"] == 1,
                    "quota command requires schema_version=1"
                );
                serde_json::from_value::<Vec<Window>>(value["windows"].clone())?
            }
        };
        ensure!(windows.len() <= 128, "too many quota windows");
        let mut ids = std::collections::BTreeSet::new();
        for w in &windows {
            ensure!(
                w.remaining.is_finite()
                    && (0.0..=1.0).contains(&w.remaining)
                    && !w.bucket.is_empty()
                    && ids.insert((&w.bucket, &w.model))
                    && w.reset_at.is_none_or(|t| t > time)
                    && w.model.as_ref().is_none_or(|s| !s.is_empty() && s != "*"),
                "invalid quota window"
            );
        }
        Ok::<_, anyhow::Error>(Snapshot {
            agent: probe.agent.clone(),
            source: match probe.kind {
                QuotaProbeKind::CodexAppServer => "codex_app_server",
                QuotaProbeKind::Command => "command",
                QuotaProbeKind::ClaudeUsage => "claude_usage",
                QuotaProbeKind::AntigravityUsage => "antigravity_usage",
            }
            .into(),
            observed_at: time,
            valid_until: time.saturating_add(config.quota.max_age_secs),
            windows,
        })
    };
    let result = work.await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

/// Every configured probe, now: what `/usage` and `orochi quota` ask for.
pub async fn refresh(config: &Config, store: &Store) -> Result<Vec<ProbeResult>> {
    refresh_agents(config, store, true, None).await
}

/// Reuse a successful reading for `quota.max_age_secs`, even across concurrent runs.
pub async fn refresh_stale(config: &Config, store: &Store) -> Result<Vec<ProbeResult>> {
    refresh_for_run(config, store, None).await
}

pub(crate) async fn refresh_for_run(
    config: &Config,
    store: &Store,
    only: Option<&str>,
) -> Result<Vec<ProbeResult>> {
    refresh_agents(config, store, false, only).await
}

/// The oldest reading a run goes by while a newer one is fetched.
const LEND_SECS: i64 = 6 * 3600;

/// Before a message of a conversation: the accounts are read again without holding it. A
/// reading takes about ten seconds and was due whenever five minutes had passed, so it was most
/// of what the person waited for (measured 2026-12-23). The run goes by the last reading, and an
/// account that has run out since answers so and is passed over, as with any limit met on the
/// way. `false` where an account has never been read, which is worth waiting for once.
pub(crate) fn refresh_behind(config: &Config, store: &Store, only: Option<&str>) -> Result<bool> {
    let time = now();
    let retry = config.quota.max_age_secs.min(30);
    let mut due = Vec::new();
    for agent in config
        .agents
        .iter()
        .filter(|a| a.enabled && only.is_none_or(|id| a.id == id))
    {
        if cached(store, &agent.id)?.is_some() || source(config, store, agent).is_none() {
            continue;
        }
        let empty = store.last_empty_probe(&agent.id)?;
        match store.quota_state(&agent.id)?.1 {
            // Lent for a minute, which also keeps other runs from reading the same account.
            Some(mut last) if (0..LEND_SECS).contains(&time.saturating_sub(last.observed_at)) => {
                last.valid_until = time.saturating_add(60);
                store.save_quota_snapshot(&last)?;
            }
            Some(_) => {}
            None if empty.is_some() => {}
            None => return Ok(false),
        }
        if empty.is_none_or(|at| !(0..retry).contains(&time.saturating_sub(at))) {
            due.push(agent.id.clone());
        }
    }
    if due.is_empty() {
        return Ok(true);
    }
    let (config, data) = (config.clone(), store.data_dir().to_path_buf());
    std::thread::spawn(move || {
        let read = || -> Result<()> {
            let store = Store::open(&data)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    futures::future::join_all(
                        config
                            .agents
                            .iter()
                            .filter(|a| due.contains(&a.id))
                            .map(|agent| refresh_agent(&config, &store, agent, true)),
                    )
                    .await;
                });
            Ok(())
        };
        if let Err(error) = read() {
            tracing::debug!(%error, "accounts were not read again");
        }
    });
    Ok(true)
}

async fn refresh_agents(
    config: &Config,
    store: &Store,
    force: bool,
    only: Option<&str>,
) -> Result<Vec<ProbeResult>> {
    // A slow first CLI must not keep a free slot idle. Restore the configured
    // order only when reporting. Cancelling the run drops all pending probes.
    let agents = config
        .agents
        .iter()
        .filter(|a| a.enabled && only.is_none_or(|id| a.id == id));
    let mut results: Vec<_> = stream::iter(agents.enumerate())
        .map(|(index, agent)| async move {
            refresh_agent(config, store, agent, force)
                .await
                .map(|result| (index, result))
        })
        .buffer_unordered(4)
        .try_collect()
        .await?;
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

fn cached(store: &Store, agent: &str) -> Result<Option<ProbeResult>> {
    let (runtime, snapshot) = store.quota_state(agent)?;
    let time = now();
    let (status, detail) = if runtime.is_some_and(|s| !s.available(time)) {
        ("cooldown", "account in cooldown")
    } else if snapshot.is_some_and(|s| s.observed_at <= time && s.valid_until > time) {
        ("fresh", "read within quota.max_age_secs")
    } else {
        return Ok(None);
    };
    Ok(Some(ProbeResult {
        agent: agent.to_owned(),
        status,
        detail: Some(detail.into()),
        snapshot: None,
    }))
}

fn source(config: &Config, store: &Store, agent: &AgentConfig) -> Option<QuotaProbe> {
    if let Some(p) = config.quota.probes.iter().find(|p| p.agent == agent.id) {
        return Some(p.clone());
    }
    let harness = crate::harness::of(agent).filter(|h| h.provider == agent.provider)?;
    let source = harness.quota.as_ref()?;
    let path = match &source.command {
        Some(command) => {
            let native = AgentConfig {
                command: command.clone(),
                args: vec![],
                harness: None,
                ..agent.clone()
            };
            crate::discovery::inspect(&native, &config.discovery, store.data_dir()).executable
        }
        None => crate::discovery::inspect(agent, &config.discovery, store.data_dir()).native_cli,
    }?;
    Some(QuotaProbe {
        agent: agent.id.clone(),
        kind: source.probe,
        command: path.to_string_lossy().into_owned(),
        args: match source.probe {
            QuotaProbeKind::ClaudeUsage => vec![
                "--tools".into(),
                "".into(),
                "--strict-mcp-config".into(),
                "--mcp-config".into(),
                "{\"mcpServers\":{}}".into(),
            ],
            _ => vec![],
        },
    })
}

/// A process may be running a conversation in another checkout with the
/// same account. Serialize only that account's readers, never the whole DB.
async fn probe_lock(store: &Store, agent: &str) -> Result<std::fs::File> {
    let dir = store.data_dir().join("locks");
    std::fs::create_dir_all(&dir)?;
    let key = crate::context::hash(&[agent.as_bytes()]);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(format!("quota-{key}.lock")))?;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

async fn refresh_agent(
    config: &Config,
    store: &Store,
    agent: &AgentConfig,
    force: bool,
) -> Result<ProbeResult> {
    if !force && let Some(hit) = cached(store, &agent.id)? {
        return Ok(hit);
    }
    let status = |status, detail: String| ProbeResult {
        agent: agent.id.clone(),
        status,
        detail: Some(detail),
        snapshot: None,
    };
    let Some(p) = source(config, store, agent) else {
        return Ok(status(
            "unsupported",
            "No configured direct quota source; ACP runtime observations remain available.".into(),
        ));
    };
    let budget = Duration::from_secs(config.quota.timeout_secs);
    // Waiting for a concurrent reader uses the same timeout as launching the CLI.
    let start = tokio::time::Instant::now();
    let _lock = match tokio::time::timeout(budget, probe_lock(store, &agent.id)).await {
        Ok(Ok(lock)) => lock,
        Ok(Err(error)) => return Ok(status("unavailable", error.to_string())),
        Err(_) => return Ok(status("unavailable", "quota reader is busy".into())),
    };
    if !force {
        if let Some(hit) = cached(store, &agent.id)? {
            return Ok(hit);
        }
        // A service that yields no reading must not turn a burst of requests
        // into a queue of identical timeouts. It can still be used for work.
        let retry = config.quota.max_age_secs.min(30);
        if store
            .last_empty_probe(&agent.id)?
            .is_some_and(|at| (0..retry).contains(&now().saturating_sub(at)))
        {
            return Ok(status(
                "deferred",
                "recent quota check returned no reading".into(),
            ));
        }
    }
    let workspace = store.data_dir().join("quota").join(&agent.id);
    let result = tokio::time::timeout(
        budget.saturating_sub(start.elapsed()),
        probe(&p, agent, config, now(), &workspace),
    )
    .await
    .context("quota probe timed out")
    .and_then(|result| result);
    match result {
        Ok(snapshot) => {
            let empty = snapshot.windows.is_empty();
            if empty {
                store.record_empty_probe(&agent.id)?;
            } else {
                store.save_quota_snapshot(&snapshot)?;
            }
            Ok(ProbeResult {
                agent: agent.id.clone(),
                status: if empty { "unknown" } else { "fresh" },
                detail: None,
                snapshot: Some(snapshot),
            })
        }
        Err(error) => {
            store.record_empty_probe(&agent.id)?;
            Ok(status("unavailable", error.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::quota;

    fn snapshot(common: f64, dedicated: f64, reset_at: Option<i64>) -> Snapshot {
        let mut windows = parse_claude_statusline(
            &json!({
                "rate_limits": {
                    "seven_day": {"used_percentage": (1.0 - common) * 100.0},
                    "seven_day_fable": {"used_percentage": (1.0 - dedicated) * 100.0}
                }
            }),
            10,
        )
        .unwrap();
        assert_eq!(windows.len(), 2);
        for window in &mut windows {
            window.reset_at = reset_at;
        }
        Snapshot {
            agent: "claude".into(),
            source: "statusline".into(),
            observed_at: 10,
            valid_until: 20,
            windows,
        }
    }

    #[test]
    fn exhausted_windows_survive_snapshot_expiry_until_their_own_reset() {
        let fable = "claude-fable-5";
        let sonnet = "claude-sonnet-4-6";
        for at in [19, 20, 21, 99, 100] {
            for (common, dedicated) in [(0.0, 0.44), (0.44, 0.0)] {
                let mut map = RuntimeMap::new();
                apply(&mut map, &snapshot(common, dedicated, Some(100)), at);
                assert_eq!(quota::available(&map, "claude", fable, at), at == 100);
                assert_eq!(
                    quota::available(&map, "claude", sonnet, at),
                    common > 0.0 || at == 100
                );
            }
        }

        let mut map = RuntimeMap::new();
        apply(&mut map, &snapshot(0.0, 0.0, None), 20);
        assert!(map.is_empty());
        apply(&mut map, &snapshot(0.12, 0.44, Some(100)), 20);
        assert!(map.is_empty());

        // A refresh replaces the old observation. A real error has its own lifetime.
        apply(&mut map, &snapshot(0.0, 0.0, Some(100)), 20);
        assert!(!quota::available(&map, "claude", fable, 20));
        let mut recovered = snapshot(0.44, 0.44, Some(100));
        recovered.observed_at = 21;
        recovered.valid_until = 31;
        apply(&mut map, &recovered, 21);
        assert!(quota::available(&map, "claude", fable, 21));
        let mut error = RuntimeState::new("claude", "*");
        error.status = RuntimeStatus::Cooldown;
        error.cooldown_until = Some(50);
        map.insert(("claude".into(), "*".into()), error);
        apply(&mut map, &snapshot(0.0, 0.44, Some(100)), 20);
        apply(&mut map, &recovered, 21);
        assert!(!quota::available(&map, "claude", fable, 21));
        assert!(quota::available(&map, "claude", fable, 50));
    }
}
