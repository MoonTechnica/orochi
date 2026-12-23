//! Provider-only observations live here; transport and session logic live in `acp`.
//! Nonstandard quota support is opt-in under `_meta["orochi.dev/quota"]`.
use crate::types::{Provider, Usage};
use jiff::{
    Timestamp,
    civil::{Date, Time},
    tz::TimeZone,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) mod quota_time;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    RateLimit,
    Authentication,
    Unavailable,
    Configuration,
    Timeout,
    Cancelled,
    Refusal,
    TurnLimit,
    Other,
}
impl ErrorKind {
    /// ACP stops that require a new user turn. Never retry or hand them to another model.
    pub fn stops_turn(self) -> bool {
        matches!(self, Self::Cancelled | Self::Refusal | Self::TurnLimit)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::RateLimit => "rate_limit",
            Self::Authentication => "authentication",
            Self::Unavailable => "unavailable",
            Self::Configuration => "configuration",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Refusal => "refusal",
            Self::TurnLimit => "turn_limit",
            Self::Other => "other",
        }
    }
}
#[derive(Debug, Clone, thiserror::Error)]
#[error("{kind:?}: {message}")]
pub struct AgentError {
    pub kind: ErrorKind,
    pub message: String,
    pub reset_at: Option<i64>,
    pub model_scoped: bool,
}
impl AgentError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            reset_at: None,
            model_scoped: false,
        }
    }

    /// A rejected login belongs to the person using this account. Keep the
    /// guidance local to its harness and never quote provider tokens or URLs.
    pub(crate) fn for_agent(mut self, agent: &crate::config::AgentConfig) -> Self {
        if self.kind == ErrorKind::Authentication {
            let action = crate::login::command(agent)
                .map(|cmd| format!("run `{cmd}` in a terminal to sign in"))
                .unwrap_or_else(|| "sign in again using the agent's own CLI".into());
            self.message = format!(
                "{} needs sign-in · use /login in Orochi, or {action}, then continue",
                agent.id
            );
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaObservation {
    pub remaining: f64,
    #[serde(default, deserialize_with = "quota_time::stored")]
    pub reset_at: Option<i64>,
    pub model: Option<String>,
}

pub trait AgentAdapter {
    fn classify_error(&self, error: &Value, fallback: &str, time: i64) -> AgentError;
    fn get_usage(&self, payload: &Value) -> Option<Usage>;
    fn get_quota(&self, payload: &Value) -> Option<QuotaObservation>;
}
pub struct ProviderAdapter(pub Provider);

/// Read the provider's clock. Claude names the time zone, while Codex prints local
/// time. Only a clock without a date can mean tomorrow.
pub fn reset_in_text(text: &str, time: i64) -> Option<i64> {
    let lower = text.to_ascii_lowercase();
    if let Some((_, retry)) = lower.split_once("try again at ") {
        return local_retry(retry, time);
    }
    // Keep the original zone name. No changes to the process time zone while
    // other agents and the scheduler may be running.
    let mut words = text.split_whitespace();
    words.find(|word| word.eq_ignore_ascii_case("resets"))?;
    let first = words.next()?;
    // Antigravity counts down: `Resets in 154h17m53s.`
    if first.eq_ignore_ascii_case("in") {
        return countdown(words.next()?).map(|left| time + left);
    }
    let (date, clock) = if let Some(month) = month_number(first) {
        let day = words.next()?.parse::<i8>().ok()?;
        if !words.next()?.eq_ignore_ascii_case("at") {
            return None;
        }
        (Some((month, day)), words.next()?)
    } else {
        (None, first)
    };
    let mut zone = words.next()?;
    let suffix = if zone.starts_with('(') {
        None
    } else {
        let suffix = zone;
        zone = words.next()?;
        Some(suffix)
    };
    let clock = parse_clock(clock, suffix, true)?;
    let name = zone.strip_prefix('(')?.split_once(')')?.0;
    let zone = TimeZone::get(name).ok()?;
    let now = zone.to_datetime(Timestamp::from_second(time).ok()?);
    let Some((month, day)) = date else {
        return next_clock(&zone, now.date(), clock, time);
    };
    let year = now.year() + i16::from((month, day) < (now.month(), now.day()));
    let at = timestamp(&zone, Date::new(year, month, day).ok()?, clock)?;
    // A yearless reset is at most one monthly window away. A stale day in
    // yesterday's message must never put the account on hold for a year.
    (at > time && at - time <= 32 * 86_400).then_some(at)
}

fn countdown(text: &str) -> Option<i64> {
    let (mut total, mut digits) = (0i64, String::new());
    for c in text.trim_end_matches(['.', ',', ')']).chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            'd' => 86_400,
            'h' => 3_600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        let count = std::mem::take(&mut digits).parse::<i64>().ok()?;
        total = total.checked_add(count.checked_mul(unit)?)?;
    }
    (digits.is_empty() && total > 0 && total <= 32 * 86_400).then_some(total)
}

fn month_number(name: &str) -> Option<i8> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    MONTHS
        .iter()
        .position(|m| name.eq_ignore_ascii_case(m))
        .map(|i| (i + 1) as i8)
}

fn parse_clock(clock: &str, suffix: Option<&str>, require_period: bool) -> Option<Time> {
    let clock = clock.trim_end_matches(['.', ',', ')']).to_ascii_lowercase();
    let suffix = suffix
        .unwrap_or("")
        .trim_end_matches(['.', ',', ')'])
        .to_ascii_lowercase();
    let (digits, period) = if let Some(hm) = clock.strip_suffix("pm") {
        (hm, "pm")
    } else if let Some(hm) = clock.strip_suffix("am") {
        (hm, "am")
    } else {
        (clock.as_str(), suffix.as_str())
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h, m.parse().ok()?),
        None if !period.is_empty() => (digits, 0),
        _ => return None,
    };
    let h = hour.parse::<i8>().ok()?;
    let h = match period {
        "am" | "pm" if (1..=12).contains(&h) => h % 12 + if period == "pm" { 12 } else { 0 },
        "" if !require_period => h,
        _ => return None,
    };
    Time::new(h, minute, 0, 0).ok()
}

/// Codex prints "try again at Nov 16th, 2026 4:54 AM" or "try again at 9:11 PM".
fn local_retry(retry: &str, time: i64) -> Option<i64> {
    let mut words = retry.split_whitespace();
    let first = words.next()?;
    let zone = TimeZone::try_system().ok()?;
    if let Some(month) = month_number(first) {
        let day = words
            .next()?
            .trim_end_matches(',')
            .trim_end_matches(char::is_alphabetic);
        let year = words.next()?.trim_end_matches(',').parse().ok()?;
        let date = Date::new(year, month, day.parse().ok()?).ok()?;
        let clock = parse_clock(words.next()?, words.next(), true)?;
        return timestamp(&zone, date, clock).filter(|at| *at > time);
    }
    let suffix = words
        .next()
        .filter(|word| word.starts_with("am") || word.starts_with("pm"));
    let clock = parse_clock(first, suffix, false)?;
    let today = zone.to_datetime(Timestamp::from_second(time).ok()?).date();
    next_clock(&zone, today, clock, time)
}

fn next_clock(zone: &TimeZone, today: Date, clock: Time, time: i64) -> Option<i64> {
    let at = timestamp(zone, today, clock)?;
    if at > time {
        Some(at)
    } else {
        timestamp(zone, today.tomorrow().ok()?, clock).filter(|t| *t > time)
    }
}

fn timestamp(zone: &TimeZone, date: Date, clock: Time) -> Option<i64> {
    // Missing or repeated civil times at a DST transition are not reliable
    // reset times. Let the scheduler use its normal backoff instead.
    zone.to_ambiguous_timestamp(date.to_datetime(clock))
        .unambiguous()
        .ok()
        .map(|t| t.as_second())
}

fn number(v: &Value, names: &[&str]) -> Option<u64> {
    names.iter().find_map(|k| v[*k].as_u64())
}
/// Messages can appear in the terminal, the activity store and a handoff.
/// Classify the original, then keep only a safe single line for those consumers.
fn diagnostic(kind: ErrorKind, message: &str, detail: Option<&str>) -> String {
    match kind {
        ErrorKind::Authentication => return "agent requires sign-in".into(),
        ErrorKind::Refusal => return "agent declined the request".into(),
        ErrorKind::Cancelled => return "agent cancelled the request".into(),
        ErrorKind::TurnLimit => return "agent reached its request limit for this turn".into(),
        _ => {}
    }
    let line = |text: &str, limit: usize| {
        let normalized = text.to_ascii_lowercase();
        if [
            "bearer ",
            "authorization:",
            "access_token",
            "refresh_token",
            "id_token",
            "device_code",
            "user_code",
            "client_secret",
            "code_verifier",
            "token=",
            "api_key",
            "api-key",
            "apikey=",
            "cookie:",
            "?code=",
            "&code=",
            "sk-ant-",
        ]
        .iter()
        .any(|marker| normalized.contains(marker))
        {
            return "[sensitive diagnostic omitted]".to_owned();
        }
        text.replace('\u{1b}', "\\x1b")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(limit)
            .collect::<String>()
    };
    let mut shown = line(message, 1000);
    if let Some(detail) = detail {
        let detail = line(detail, 200);
        if !detail.is_empty() && !shown.contains(&detail) {
            shown.push_str(": ");
            shown.push_str(&detail);
        }
    }
    crate::context::bounded(&shown, 1000)
}

impl ProviderAdapter {
    /// Treat the command in an error as evidence of an expired sign-in only.
    /// The actual program and arguments always come from the local harness.
    fn login_instruction(line: &str) -> bool {
        let Some(args) = line
            .strip_prefix("run ")
            .or_else(|| line.strip_prefix("please run "))
        else {
            return false;
        };
        let mut words = args
            .split_ascii_whitespace()
            .map(|word| word.trim_matches(['`', '\'', '"', '.', ',']));
        let Some(program) = words.next() else {
            return false;
        };
        if matches!(program, "/login" | "/auth") {
            return true;
        }
        if program.is_empty()
            || !program
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return false;
        }
        match words.next() {
            Some("login") => true,
            Some("auth") => words.next() == Some("login"),
            _ => false,
        }
    }

    /// OAuth error codes and their CLI equivalents can be wrapped by an
    /// adapter. Keep them distinct from an unreachable authentication service.
    fn needs_sign_in(text: &str) -> bool {
        let normalized = text.replace(['_', '-'], " ");
        [
            "token expired",
            "expired token",
            "token has expired",
            "expired access token",
            "credentials have expired",
            "credentials expired",
            "no cached token",
            "no saved credentials",
            "no stored credentials",
            "refresh token reused",
            "invalid grant",
            "not logged in",
            "not signed in",
            "not authenticated",
            "unauthenticated",
            "oauth session has expired",
            "oauth session expired",
            "login required",
            "log in to muse before opening a session",
            "please log in",
            "please sign in",
            "run /login",
            "sign in required",
            "unauthorized",
            "invalid token",
            "invalid access token",
            "invalid api key",
            "auth required",
            "authentication required",
            "authentication error",
            "authentication failed",
            "failed to authenticate",
        ]
        .iter()
        .any(|phrase| normalized.contains(phrase))
            || text.contains("session_expired")
            || text
                .match_indices("run ")
                .any(|(i, _)| Self::login_instruction(&text[i..]))
    }

    /// Only the start of a provider notice is authoritative. A partial
    /// answer about writing a login screen can also mention these words.
    fn sign_in_notice(line: &str) -> bool {
        let lower = line.trim_start().to_ascii_lowercase();
        [
            "not logged in",
            "not signed in",
            "not authenticated",
            "login required",
            "log in to muse before opening a session",
            "please log in again",
            "please sign in again",
            "authentication required",
            "your oauth session has expired",
            "your session has expired. please",
            "oauth token has expired",
            "oauth token expired",
            "credentials have expired",
            "no cached token",
            "api error: 401",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
            || Self::login_instruction(&lower)
    }

    fn limit_notice(&self, line: &str) -> bool {
        let lower = line.trim_start().to_ascii_lowercase();
        let Some(claim) = lower
            .strip_prefix("you've ")
            .or_else(|| lower.strip_prefix("you’ve "))
        else {
            return false;
        };
        claim.starts_with("hit your usage limit")
            || crate::harness::known()
                .limits(self.0)
                .iter()
                .any(|phrase| phrase.starts_with("hit your ") && claim.starts_with(phrase))
    }

    /// Only public assistant text is useful to a replacement. The bridge's
    /// final quota message and any account links below it stay with its owner.
    pub(crate) fn partial_reply(&self, reply: &str) -> String {
        reply
            .lines()
            .take_while(|line| !self.limit_notice(line) && !Self::sign_in_notice(line))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    /// A turn that ended normally having said only that the account is spent. Antigravity ends
    /// one so, and taken for an answer it left the work undone, the seat `done` and the account
    /// working (measured 2026-12-23). The notice must be the whole reply, one short line, so an
    /// answer about quotas is never read as one; the caller checks that no tool was used.
    pub(crate) fn spent_reply(&self, reply: &str, time: i64) -> Option<AgentError> {
        let line = reply
            .trim()
            .trim_start_matches(|c: char| !c.is_alphanumeric());
        if line.is_empty() || line.lines().count() > 1 || line.chars().count() > 300 {
            return None;
        }
        let known = crate::harness::known();
        known.says_spent(self.0, line).then(|| {
            let mut error = AgentError::new(ErrorKind::RateLimit, "usage limit reached");
            error.reset_at = reset_in_text(line, time);
            error.model_scoped = known.model_scoped(self.0);
            error
        })
    }

    /// Some ACP bridges only stream the provider's notice and then return
    /// -32603. Read it only on a failed prompt, never from a previous turn or
    /// from a successful answer discussing quotas.
    pub(crate) fn apply_failure_reply(&self, error: &mut AgentError, reply: &str, time: i64) {
        if error.kind == ErrorKind::Other {
            if reply.lines().any(Self::sign_in_notice) {
                error.kind = ErrorKind::Authentication;
            } else if reply.lines().any(|line| self.limit_notice(line)) {
                error.kind = ErrorKind::RateLimit;
            }
        }
        if error.kind == ErrorKind::RateLimit && error.reset_at.is_none() {
            error.reset_at = reset_in_text(reply, time);
        }
    }
}

/// Match the restriction and its source in one sentence. A provider may
/// qualify a policy with a repository, organization or product name.
pub(crate) fn policy_denial(answer: &str) -> bool {
    answer.split(['。', '.', '!', '！', '\n']).any(|sentence| {
        let has = |words: &[&str]| words.iter().any(|word| sentence.contains(word));
        (has(&[
            "policy",
            "policies",
            "terms of service",
            "rules",
            "guidelines",
        ]) && has(&[
            "prohibit",
            "forbid",
            "disallow",
            "not allowed",
            "not permitted",
            "does not allow",
            "doesn't allow",
            "does not permit",
            "violat",
            "prevents me",
            "conflict",
            "incompatible with",
            "contraven",
        ])) || (has(&["規約", "ポリシー", "規則", "規程", "ルール", "安全基準"])
            && has(&[
                "禁止",
                "禁じ",
                "違反",
                "抵触",
                "反し",
                "認められ",
                "許され",
                "許可され",
            ]))
    })
}

impl AgentAdapter for ProviderAdapter {
    fn classify_error(&self, error: &Value, fallback: &str, time: i64) -> AgentError {
        let message = error["message"].as_str().unwrap_or(fallback);
        // Bridges often wrap provider failures in a generic -32603 whose data carries the cause.
        let data = &error["data"];
        let causes = [data, &data["error"], &data["cause"]];
        let mut raw = crate::context::bounded(message, 4000);
        for cause in causes {
            for part in [
                cause,
                &cause["type"],
                &cause["code"],
                &cause["message"],
                &cause["details"],
            ] {
                if let Some(value) = part.as_str() {
                    raw.push(' ');
                    raw.extend(value.chars().take(4000));
                }
            }
        }
        if let Some(info) = data.get("codexErrorInfo") {
            raw.push(' ');
            raw.extend(info.to_string().chars().take(4000));
        }
        let text = raw.to_lowercase();
        let code = error["code"]
            .as_i64()
            .or_else(|| error["code"].as_str()?.parse().ok());
        let status = causes
            .into_iter()
            .flat_map(|cause| {
                [
                    "status",
                    "statusCode",
                    "httpStatus",
                    "status_code",
                    "http_status",
                    "code",
                ]
                .into_iter()
                .map(move |key| &cause[key])
            })
            .filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .find(|n| (400..600).contains(n))
            .or(code);
        // Some bridges return a JSON-RPC error for an explicit stop. Only
        // interpret machine fields, never a quotation in the assistant's reply.
        let signal = |names: &[&str]| {
            causes.iter().any(|cause| {
                [
                    "code",
                    "type",
                    "reason",
                    "stopReason",
                    "stop_reason",
                    "finish_reason",
                    "finishReason",
                ]
                .iter()
                .filter_map(|key| cause[*key].as_str())
                .any(|v| names.iter().any(|name| name.eq_ignore_ascii_case(v)))
            })
        };
        let model_unavailable = signal(&[
            "model_not_found",
            "model_not_available",
            "model_not_supported",
            "unsupported_model",
        ]);
        // Each provider's own wording for an account with nothing left (`Harness::errors`). A
        // provider nobody has written down is read against all of them: every one of these
        // phrases means a limit whoever says it, and the alternative -- an unknown provider's
        // limit classified as `Other` -- is a cooldown that never happens and a retry that
        // cannot succeed.
        let known = crate::harness::known();
        let provider_limit = known
            .limits(self.0)
            .iter()
            .any(|phrase| text.contains(phrase));
        let kind = if code == Some(-32800)
            || signal(&[
                "cancelled",
                "canceled",
                "user_cancelled",
                "user_canceled",
                "request_cancelled",
                "request_canceled",
                "user_denied",
                "user_rejected",
                "denied_by_user",
            ]) {
            ErrorKind::Cancelled
        } else if signal(&[
            "refusal",
            "content_filter",
            "content_policy_violation",
            "safety",
            "blocked_by_policy",
            "policy_denied",
            "denied_by_policy",
            "policy_violation",
        ]) || policy_denial(&text)
        {
            ErrorKind::Refusal
        } else if signal(&["max_turn_requests"]) {
            ErrorKind::TurnLimit
        } else if code == Some(-32000) || status == Some(401) {
            ErrorKind::Authentication
        } else if matches!(status, Some(402 | 429))
            || text.contains("rate_limit")
            || text.contains("rate limit")
            || text.contains("insufficient_quota")
            || text.contains("insufficient credits")
            || text.contains("credit balance is too low")
            || text.contains("quota exhausted")
            || text.contains("usagelimitexceeded")
            || provider_limit
        {
            ErrorKind::RateLimit
        } else if matches!(status, Some(408 | 504)) || text.contains("request timed out") {
            ErrorKind::Timeout
        } else if matches!(status, Some(500..=599))
            || text.contains("overloaded_error")
            || text.contains("service unavailable")
            || text.contains("connection closed")
            || text.contains("connection reset")
            || text.contains("transport closed")
            || text.contains("econnreset")
            || text.contains("broken pipe")
            || text.contains("failed to spawn")
            || unreachable(&text)
        {
            ErrorKind::Unavailable
        } else if Self::needs_sign_in(&text) {
            ErrorKind::Authentication
        } else if model_unavailable {
            ErrorKind::Configuration
        } else if status == Some(403) || signal(&["permission_denied", "insufficient_scope"]) {
            // A permission boundary is not an expired login. Do not try to
            // perform the denied action through another account.
            ErrorKind::Refusal
        } else if matches!(code, Some(-32601 | -32602)) {
            ErrorKind::Configuration
        } else {
            ErrorKind::Other
        };
        // Only an unclassified wrapper needs its cause to be actionable.
        let detail = (kind == ErrorKind::Other)
            .then(|| {
                ["details", "message", "type"]
                    .iter()
                    .find_map(|key| data[*key].as_str())
            })
            .flatten();
        let reset_at = quota_time::deadline(&causes, time).or_else(|| {
            (kind == ErrorKind::RateLimit)
                .then(|| reset_in_text(&raw, time))
                .flatten()
        });
        AgentError {
            kind,
            message: diagnostic(kind, message, detail),
            reset_at,
            // An agent in front of many upstreams (OpenCode: each model ID names its own,
            // `opencode/…` its gateway, `lmstudio/…` this machine, `anthropic/…` a key) says
            // nothing about the others when one is spent or unreachable, and must not cool
            // down the agent: the scope is the model, as the next narrowest thing the runtime
            // has.
            model_scoped: model_unavailable
                || causes.iter().any(|c| c["scope"] == "model")
                || known.model_scoped(self.0),
        }
    }
    fn get_usage(&self, payload: &Value) -> Option<Usage> {
        let v = payload
            .get("usage")
            .or_else(|| payload.pointer("/_meta/orochi.dev~1usage"))?;
        let mut input = number(v, &["inputTokens", "input_tokens", "prompt_tokens"]);
        let output = number(v, &["outputTokens", "output_tokens", "completion_tokens"]);
        // Measured 2026-09-22: claude-agent-acp reports the read in camelCase, so the
        // snake_case fold-in below never fires and the write was landing nowhere at all --
        // the dearest tokens of the run, invisible. Read both spellings for both.
        let created = number(
            v,
            &[
                "cacheCreationTokens",
                "cacheWriteTokens",
                "cache_creation_input_tokens",
                "cache_creation_tokens",
            ],
        )
        .or_else(|| {
            let breakdown = v.get("cache_creation")?;
            let of = |k: &str| breakdown.get(k).and_then(Value::as_u64).unwrap_or(0);
            let total = of("ephemeral_5m_input_tokens") + of("ephemeral_1h_input_tokens");
            (total > 0).then_some(total)
        });
        let cached = number(
            v,
            &[
                "cachedReadTokens",
                "cached_tokens",
                "cache_read_input_tokens",
            ],
        )
        .or_else(|| {
            v.pointer("/input_tokens_details/cached_tokens")
                .and_then(Value::as_u64)
        })
        .or_else(|| {
            v.pointer("/prompt_tokens_details/cached_tokens")
                .and_then(Value::as_u64)
        });
        // Anthropic's native `input_tokens` excludes cache creation and read input, so those
        // have to be folded back in or the input is undercounted. What says so is the payload,
        // not the configured provider: `cache_read_input_tokens` and
        // `cache_creation_input_tokens` are Anthropic's own spelling and nobody else's, and an
        // agent whose provider is set to anything else still reports what it reports. Reading
        // the shape also keeps the reverse safe -- an OpenAI-shaped payload configured as
        // Anthropic has neither key, and its `prompt_tokens` already includes its cache reads.
        if v.get("cache_read_input_tokens").is_some()
            || v.get("cache_creation_input_tokens").is_some()
        {
            input = input.map(|n| {
                n.saturating_add(cached.unwrap_or(0))
                    .saturating_add(created.unwrap_or(0))
            });
        }
        Some(Usage {
            total_tokens: number(v, &["totalTokens", "total_tokens"]),
            input_tokens: input,
            output_tokens: output,
            reasoning_tokens: number(v, &["thoughtTokens", "reasoningTokens", "reasoning_tokens"])
                .or_else(|| {
                    v.pointer("/output_tokens_details/reasoning_tokens")
                        .and_then(Value::as_u64)
                })
                .or_else(|| {
                    v.pointer("/completion_tokens_details/reasoning_tokens")
                        .and_then(Value::as_u64)
                }),
            cached_tokens: cached,
            cache_creation_tokens: created,
            // Counted by the session, which is what sees the turn; a payload knows nothing
            // about how many of it there were.
            requests: None,
            final_request_only: false,
        })
    }
    fn get_quota(&self, payload: &Value) -> Option<QuotaObservation> {
        let quota: QuotaObservation =
            serde_json::from_value(payload.pointer("/_meta/orochi.dev~1quota")?.clone()).ok()?;
        (quota.remaining.is_finite() && (0.0..=1.0).contains(&quota.remaining)).then_some(quota)
    }
}

/// A server that is not there: OpenCode's `ConnectionRefused: Unable to connect` for an LM Studio
/// that is not running (measured 2026-12-17: three local models tried in turn, 85 s each).
pub fn unreachable(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "connectionrefused",
        "connection refused",
        "econnrefused",
        "unable to connect",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}
