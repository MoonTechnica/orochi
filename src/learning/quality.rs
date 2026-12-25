//! Recent, independently checked work. This only changes the ordering of
//! eligible choices or moves one advertised reasoning step, never a permission,
//! quota, policy, or minimum success threshold.
use crate::types::{CheckResult, Complexity, ExecutionCandidate, Outcome, Pace, RunRecord};
use std::collections::BTreeSet;

pub(super) fn unavailable(check: &CheckResult) -> bool {
    !check.passed
        && (check.unavailable
            || check.timed_out
            || matches!(check.exit_code, None | Some(126 | 127)))
}

/// One observation per task, newest first. A successful retry does not prove
/// first-pass reliability. Unknown usage is never a zero-cost observation.
#[derive(Debug, Default)]
pub(crate) struct Evidence {
    pub passed: usize,
    failed: usize,
    repaired: usize,
    tokens: Vec<f64>,
    elapsed: Vec<f64>,
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.len() < 3 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some(values[values.len() / 2])
}

impl Evidence {
    pub fn collect<'a>(runs: impl Iterator<Item = &'a RunRecord>) -> Self {
        let mut evidence = Self::default();
        let mut seen = BTreeSet::new();
        // Only compare checked attempts on this very route. A predecessor's
        // sign-in failure, timeout or outage tells us nothing about a successor.
        let checked: Vec<_> = runs
            .filter(|run| {
                super::label(run).is_some()
                    && run.error_kind.is_none()
                    && matches!(run.outcome, Outcome::Success | Outcome::Failure)
                    && run.checks.iter().any(|c| {
                        !c.name.starts_with("git_") && c.passed == (run.outcome == Outcome::Success)
                    })
            })
            .collect();
        for run in &checked {
            if !seen.insert(&run.task_id) {
                continue;
            }
            if run.outcome == Outcome::Success {
                evidence.passed += 1;
                if run.attempt > 0
                    && checked.iter().any(|older| {
                        older.task_id == run.task_id
                            && older.attempt < run.attempt
                            && older.outcome == Outcome::Failure
                    })
                {
                    evidence.repaired += 1;
                }
                let units = run.context_size.max(1) as f64;
                if let Some(tokens) = run
                    .usage
                    .weighted_turn(&run.candidate.agent)
                    .filter(|x| *x > 0.0)
                {
                    evidence.tokens.push(tokens / units);
                }
                if run.duration_ms > 0 {
                    evidence.elapsed.push(run.duration_ms as f64 / units);
                }
            } else {
                evidence.failed += 1;
            }
            if evidence.count() == 8 {
                break;
            }
        }
        evidence
    }

    fn count(&self) -> usize {
        self.passed + self.failed
    }
    fn reliable(&self) -> bool {
        self.passed >= 3 && self.failed == 0 && self.repaired == 0
    }
    pub fn struggling(&self) -> bool {
        self.failed >= 2 && self.failed * 2 >= self.count()
    }

    /// Any reduction needs evidence at both levels, an actual cost reduction,
    /// comparable latency and clean first-pass completions. Hard work is never
    /// made cheaper just because some easy tasks went well.
    pub fn effort(&self, lower: impl FnOnce() -> Self, difficulty: Complexity) -> Option<Pace> {
        if self.struggling() {
            return Some(Pace::Deeper);
        }
        if !self.reliable() || difficulty != Complexity::Normal {
            return None;
        }
        let lower = lower();
        if lower.reliable()
            && median(lower.tokens)? <= median(self.tokens.clone())? * 0.85
            && median(lower.elapsed)? <= median(self.elapsed.clone())? * 1.15
        {
            return Some(Pace::Faster);
        }
        None
    }

    /// Charge for rework separately from the long-run success estimate.
    /// A short streak must not outweigh arbitrary differences in price.
    pub fn apply(&self, candidate: &mut ExecutionCandidate) {
        if self.count() < 2 {
            return;
        }
        let multiplier = if self.struggling() {
            1.75
        } else if self.reliable() {
            0.85
        } else {
            1.0 + 0.35 * self.repaired as f64 / self.count() as f64
        };
        candidate.expected_cost *= multiplier;
        candidate.reasons.push(format!(
            "recent verified {} / {} passed at this level ({} after a failed check on this route); cost factor {:.2}",
            self.passed, self.count(), self.repaired, multiplier));
    }
}
