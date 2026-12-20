use crate::{
    agents::{AgentError, ErrorKind, QuotaObservation},
    types::*,
};

/// A weekly limit can span several days. Include the local date and offset
/// wherever Orochi tells the user when an account can be tried again.
pub(crate) fn reset_label(at: i64) -> Option<String> {
    let local = jiff::Timestamp::from_second(at)
        .ok()?
        .to_zoned(jiff::tz::TimeZone::system());
    Some(local.strftime("%Y-%m-%d %H:%M %:z").to_string())
}

/// Separate sessions can finish out of order. A shorter window or a generic
/// backoff must not release a known weekly limit on the same account.
fn cool_until(state: &mut RuntimeState, until: i64, reason: ErrorKind) {
    if state.cooldown_until.is_none_or(|at| until > at) {
        state.cooldown_until = Some(until);
        state.cooldown_reason = Some(reason);
    }
    state.status = RuntimeStatus::Cooldown;
}

pub fn fail(state: &mut RuntimeState, error: &AgentError, time: i64) {
    if error.kind == ErrorKind::Authentication || error.kind.stops_turn() {
        return;
    }
    state.last_failure_at = Some(time);
    state.consecutive_failures = state.consecutive_failures.saturating_add(1);
    if error.kind == ErrorKind::RateLimit {
        state.rate_limit_count = state.rate_limit_count.saturating_add(1);
    }
    if error.kind == ErrorKind::RateLimit
        || error.kind == ErrorKind::Unavailable
        || state.consecutive_failures >= 3
    {
        let backoff =
            [300, 900, 1800, 3600][state.consecutive_failures.saturating_sub(1).min(3) as usize];
        let until = error
            .reset_at
            .filter(|at| *at > time)
            .unwrap_or_else(|| time.saturating_add(backoff));
        cool_until(state, until, error.kind);
    }
}
pub fn succeed(state: &mut RuntimeState, time: i64) {
    state.last_success_at = Some(time);
    state.consecutive_failures = 0;
    state.cooldown_until = None;
    state.cooldown_reason = None;
    if state.reset_at.is_some_and(|t| t <= time) {
        state.quota_estimate = None;
        state.reset_at = None;
    }
    state.status = if state.quota_estimate.is_some_and(|q| q < 0.15) {
        RuntimeStatus::SoftLimit
    } else {
        RuntimeStatus::Available
    };
}
pub fn observe(state: &mut RuntimeState, quota: &QuotaObservation, time: i64) {
    state.quota_estimate = Some(quota.remaining);
    state.reset_at = quota.reset_at;
    if quota.remaining <= 0.0 {
        let until = quota
            .reset_at
            .filter(|t| *t > time)
            .unwrap_or_else(|| time.saturating_add(300));
        cool_until(state, until, ErrorKind::RateLimit);
    } else if state.available(time) {
        state.status = if quota.remaining < 0.15 {
            RuntimeStatus::SoftLimit
        } else {
            RuntimeStatus::Available
        };
    }
}
pub fn available(map: &RuntimeMap, agent: &str, model: &str, time: i64) -> bool {
    ["*", model].iter().all(|m| {
        map.get(&(agent.into(), (*m).into()))
            .is_none_or(|s| s.available(time))
    }) && !tier_limited(map, agent, model, time)
        && upstream(model).is_none_or(|u| {
            map.get(&(agent.into(), format!("{UPSTREAM}{u}")))
                .is_none_or(|s| s.available(time))
        })
}

/// Use the active window, including snapshots written before the reason was stored.
pub(crate) fn cooldown_reason(map: &RuntimeMap, agent: &str, model: &str, time: i64) -> ErrorKind {
    for key in ["*", model] {
        if let Some(state) = map
            .get(&(agent.to_owned(), key.to_owned()))
            .filter(|s| !s.available(time))
        {
            return state_reason(state);
        }
    }
    if tier_limited(map, agent, model, time) {
        ErrorKind::RateLimit
    } else {
        ErrorKind::Unavailable
    }
}

fn state_reason(state: &RuntimeState) -> ErrorKind {
    state.cooldown_reason.unwrap_or_else(|| {
        if state.rate_limit_count > 0 || state.quota_estimate == Some(0.0) {
            ErrorKind::RateLimit
        } else {
            ErrorKind::Unavailable
        }
    })
}

/// The key an upstream's reachability is kept under (`upstream:lmstudio`).
pub const UPSTREAM: &str = "upstream:";

/// The upstream a model ID names before its first `/`, where it names one.
pub fn upstream(model: &str) -> Option<&str> {
    model
        .split_once('/')
        .map(|(u, _)| u)
        .filter(|u| !u.is_empty() && *u != "*")
}

/// The key a tier's own allowance is kept under: Claude's Fable week is a pool of its own that
/// the usage page names no model ID for (`tier:fable`), and that spends only the models whose ID
/// carries the tier's name.
pub const TIER: &str = "tier:";

/// Whether the model belongs to a tier whose own allowance is spent. The agent's other models
/// are not: a pool that one tier has used up says nothing of the account's.
pub fn tier_limited(map: &RuntimeMap, agent: &str, model: &str, time: i64) -> bool {
    let id = model.to_ascii_lowercase();
    map.iter().any(|((a, m), state)| {
        a == agent
            && m.strip_prefix(TIER)
                .is_some_and(|tier| !tier.is_empty() && id.contains(tier))
            && !state.available(time)
    })
}
/// What an account has left for this model, the smaller of the agent-wide and the model's own
/// reading, or `None` where nothing current is known. Nothing measured is not the same as empty.
pub fn headroom(map: &RuntimeMap, agent: &str, model: &str, time: i64) -> Option<f64> {
    ["*", model]
        .iter()
        .filter_map(|m| map.get(&(agent.into(), (*m).into())))
        .filter(|s| s.reset_at.is_none_or(|t| t > time))
        .filter_map(|s| s.quota_estimate)
        .reduce(f64::min)
        .map(|r| r.clamp(0.0, 1.0))
}
pub fn shadow_price(map: &RuntimeMap, agent: &str, model: &str, time: i64) -> f64 {
    ["*", model]
        .iter()
        .filter_map(|m| map.get(&(agent.into(), (*m).into())))
        .map(|s| s.shadow_price(time))
        .fold(1.0, f64::max)
}

/// Evidence for holding *this* request. A missing preset is not an available
/// alternative. A model-specific limit only blocks the agent if every offered
/// model is exhausted. An outage or unknown deadline is not a quota wakeup.
#[derive(Default)]
pub(super) struct Limits {
    missing: std::collections::BTreeSet<String>,
    models: std::collections::BTreeMap<String, Vec<String>>,
}

impl Limits {
    pub(super) fn discovered(&mut self, failures: &[super::DiscoveryFailure]) {
        self.missing.extend(
            failures
                .iter()
                .filter(|f| f.missing)
                .map(|f| f.agent.clone()),
        );
    }

    pub(super) fn offered(&mut self, client: &crate::acp::Client, pinned: Option<&str>) {
        self.models.insert(
            client.config.id.clone(),
            crate::router::scorer::roster_models(&client.config, &client.capabilities, pinned)
                .map(|m| m.model.clone())
                .collect(),
        );
    }

    pub(super) fn agent_reset(&self, agent: &str, runtime: &RuntimeMap, time: i64) -> Option<i64> {
        let models = self.models.get(agent).map_or(&[][..], Vec::as_slice);
        let mut first = None;
        for model in models
            .iter()
            .map(String::as_str)
            .chain(models.is_empty().then_some("*"))
        {
            let at = release(runtime, agent, model, time)?;
            first = Some(first.map_or(at, |other: i64| other.min(at)));
        }
        first
    }

    pub(super) fn wake(
        &self,
        config: &crate::config::Config,
        runtime: &RuntimeMap,
        time: i64,
    ) -> Option<i64> {
        let mut wake = None;
        for agent in config
            .agents
            .iter()
            .filter(|a| a.enabled && !a.routing_only && !self.missing.contains(&a.id))
        {
            let first = self.agent_reset(&agent.id, runtime, time)?;
            wake = Some(wake.map_or(first, |other: i64| other.min(first)));
        }
        wake
    }
}

// A route must wait for the last of its overlapping account, model and tier
// windows. A different route can have an earlier release.
fn release(runtime: &RuntimeMap, agent: &str, model: &str, time: i64) -> Option<i64> {
    let id = model.to_ascii_lowercase();
    let mut until = None;
    for ((owner, key), state) in runtime {
        if owner != agent || state.available(time) {
            continue;
        }
        let tier = key
            .strip_prefix(TIER)
            .is_some_and(|t| !t.is_empty() && id.contains(t));
        if key != "*" && key != model && !tier {
            if key
                .strip_prefix(UPSTREAM)
                .is_some_and(|u| upstream(model) == Some(u))
            {
                return None;
            }
            continue;
        }
        if !tier && state_reason(state) != ErrorKind::RateLimit {
            return None;
        }
        let at = state.cooldown_until.filter(|t| *t > time)?;
        until = Some(until.map_or(at, |other: i64| other.max(at)));
    }
    until
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AgentConfig, Config};

    fn block(map: &mut RuntimeMap, agent: &str, model: &str, until: i64, kind: ErrorKind) {
        let mut state = RuntimeState::new(agent, model);
        let mut error = AgentError::new(kind, "fixture");
        error.reset_at = Some(until);
        fail(&mut state, &error, 10);
        map.insert((agent.into(), model.into()), state);
    }

    #[test]
    fn a_route_waits_for_its_last_window_and_a_thread_for_its_first_route() {
        let agent = |name| AgentConfig::preset(name, Provider::OPENAI, "fixture", &[]);
        let mut config = Config {
            agents: vec![
                agent("a"),
                agent("b"),
                agent("missing"),
                agent("off"),
                agent("judge"),
            ],
            ..Config::default()
        };
        config.agents[3].enabled = false;
        config.agents[4].routing_only = true;
        let mut limits = Limits::default();
        limits.missing.insert("missing".into());
        limits
            .models
            .insert("a".into(), vec!["lab/Plus".into(), "basic".into()]);
        let mut map = RuntimeMap::new();
        block(&mut map, "a", "*", 70, ErrorKind::RateLimit);
        block(&mut map, "a", "tier:plus", 90, ErrorKind::RateLimit);
        block(&mut map, "a", "lab/Plus", 50, ErrorKind::RateLimit);
        block(&mut map, "a", "basic", 80, ErrorKind::RateLimit);
        assert_eq!(limits.agent_reset("a", &map, 20), Some(80));
        assert_eq!(limits.wake(&config, &map, 20), None);
        block(&mut map, "b", "*", 60, ErrorKind::RateLimit);
        assert_eq!(limits.wake(&config, &map, 20), Some(60));
        assert_eq!(limits.wake(&config, &map, 60), None);
        assert_eq!(limits.agent_reset("a", &map, 80), None);
        block(&mut map, "b", "*", 100, ErrorKind::RateLimit);
        assert_eq!(limits.wake(&config, &map, 20), Some(80));
    }

    #[test]
    fn service_and_upstream_outages_are_not_quota_deadlines() {
        let mut limits = Limits::default();
        limits.models.insert("a".into(), vec!["lab/model".into()]);
        let mut map = RuntimeMap::new();
        block(&mut map, "a", "*", 70, ErrorKind::RateLimit);
        block(&mut map, "a", "upstream:other", 200, ErrorKind::Unavailable);
        assert_eq!(limits.agent_reset("a", &map, 20), Some(70));
        block(&mut map, "a", "upstream:lab", 60, ErrorKind::Unavailable);
        assert_eq!(limits.agent_reset("a", &map, 20), None);
        assert_eq!(limits.agent_reset("a", &map, 60), Some(70));
        block(&mut map, "a", "lab/model", 120, ErrorKind::Unavailable);
        assert_eq!(limits.agent_reset("a", &map, 60), None);
    }
}
