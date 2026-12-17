use crate::{
    agents::{AgentError, ErrorKind, QuotaObservation},
    types::*,
};

pub fn fail(state: &mut RuntimeState, error: &AgentError, time: i64) {
    state.last_failure_at = Some(time);
    state.consecutive_failures = state.consecutive_failures.saturating_add(1);
    if error.kind == ErrorKind::RateLimit {
        state.rate_limit_count = state.rate_limit_count.saturating_add(1);
    }
    if error.kind == ErrorKind::RateLimit
        || error.kind == ErrorKind::Authentication
        || error.kind == ErrorKind::Unavailable
        || state.consecutive_failures >= 3
    {
        let backoff =
            [300, 900, 1800, 3600][state.consecutive_failures.saturating_sub(1).min(3) as usize];
        state.cooldown_until = Some(error.reset_at.unwrap_or(time.saturating_add(backoff)));
        state.status = RuntimeStatus::Cooldown;
    }
}
pub fn succeed(state: &mut RuntimeState, time: i64) {
    state.last_success_at = Some(time);
    state.consecutive_failures = 0;
    state.cooldown_until = None;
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
        state.status = RuntimeStatus::Cooldown;
        state.cooldown_until = Some(quota.reset_at.filter(|t| *t > time).unwrap_or(time + 300));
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
