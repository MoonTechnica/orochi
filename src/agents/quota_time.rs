//! Provider clocks enter Orochi as Unix seconds. Convert at the boundary so all
//! comparisons, including those with a previously saved cooldown, agree.
use jiff::Timestamp;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn epoch(value: i64, millis: bool) -> Option<i64> {
    // 13-digit contemporary timestamps cannot represent seconds on the civil clock.
    let seconds = if millis || value >= 1_000_000_000_000 {
        value.div_euclid(1000) + i64::from(value.rem_euclid(1000) != 0)
    } else {
        value
    };
    Timestamp::from_second(seconds).ok().map(|_| seconds)
}

/// The persisted format and the versioned quota schema still require integers.
/// An unrepresentable old deadline should expire, never block an account forever.
pub(crate) fn stored<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(Option::<i64>::deserialize(d)?.map(|v| epoch(v, false).unwrap_or(0)))
}

fn absolute(value: &Value, millis: bool) -> Option<i64> {
    if let Some(n) = value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
    {
        return epoch(n, millis);
    }
    let t = value.as_str()?.trim().parse::<Timestamp>().ok()?;
    epoch(t.as_second() + i64::from(t.subsec_nanosecond() > 0), false)
}

pub(crate) fn reset(value: &Value) -> Option<i64> {
    absolute(value, false)
}

/// A valid absolute clock wins even if the outer bridge also supplies a backoff.
/// Round up fractional waits to avoid immediately retrying the exhausted window.
pub(super) fn deadline(causes: &[&Value], now: i64) -> Option<i64> {
    for cause in causes {
        for key in [
            "reset_at",
            "resets_at",
            "resetAt",
            "resetsAt",
            "reset_at_ms",
            "resets_at_ms",
            "resetAtMs",
            "resetsAtMs",
        ] {
            if let Some(at) = cause
                .get(key)
                .and_then(|v| absolute(v, key.ends_with("ms") || key.ends_with("Ms")))
                .filter(|at| *at > now)
            {
                return Some(at);
            }
        }
    }
    for cause in causes {
        for (key, unit) in [
            ("retry_after", 1.),
            ("retryAfter", 1.),
            ("retry_after_ms", 1000.),
            ("retryAfterMs", 1000.),
        ] {
            let Some(v) = cause.get(key) else { continue };
            if let Some(at) = v
                .as_f64()
                .or_else(|| v.as_str()?.trim().parse().ok())
                .filter(|n| n.is_finite() && *n > 0.)
                .and_then(|n| now.checked_add((n / unit).ceil() as i64))
                .filter(|at| *at > now && Timestamp::from_second(*at).is_ok())
            {
                return Some(at);
            }
        }
    }
    None
}
