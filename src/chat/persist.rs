//! The persistent level (the user's request 2026-12-17, after Codex's own "Persistent: keep
//! working on long-running tasks"): a request the person makes is carried through by the team
//! until every step of the lead's plan is done or blocked. Whatever the work is — code,
//! research, writing — "done" is the lead's plan and its own word, never a check that only
//! code has. Orochi wakes the lead each time the team goes quiet with work still open, and
//! stops on its own when the plan is done, the lead says it is, two rounds in a row moved
//! nothing, or `scheduler.persist_total_secs` has passed.
use super::manager::Plan;
use crate::types::TaskDescriptor;
use std::path::Path;
use std::time::{Duration, Instant};

/// Rounds in a row that may change neither the plan nor the files before the level stops.
const STALLS: usize = 2;
/// The most rounds one request is woken for, whatever else is said.
const ROUNDS: usize = 200;
/// The request as quoted in each wake, at most.
const REQUEST_CHARS: usize = 4000;

/// What the persistent level says to the lead at the start of a request it carries through.
pub const BRIEF: &str = "Work level: persistent. The person wants this carried through to the end without stopping to check in, whatever kind of work it is. Break it into steps and keep them with set_plan, marking each step's status (todo, doing, done, blocked) as it moves; start helpers with start_agent for parts that can go on alongside. The plan is the record of where the work stands, for the person and for whoever takes it over: bring it up to date the moment a step starts or ends, never only at the end. Another agent looks over the work from time to time and may send you a message while you work; weigh it and change course where it is right. Orochi wakes you again while any step is still open, so end a turn whenever it suits, but do not call the work finished until everything asked is done. Mark a step blocked, with the reason, when it needs the person's decision or something you cannot get. When everything is done or blocked, end your reply with a last line `STATUS: done` or `STATUS: blocked`.";

pub struct Persisting {
    started: Instant,
    pub descriptor: TaskDescriptor,
    request: String,
    pub rounds: usize,
    stalls: usize,
    /// The plan and the tree as they were when the lead was last woken (or the request began).
    mark: (Option<String>, Option<String>),
    /// What the lead's last reply ended saying: `done`, `blocked`, or nothing.
    said: Option<&'static str>,
    /// The last round ended in a failure rather than a reply.
    pub failed: bool,
}

pub enum Round {
    Go(String),
    Stop(String),
}

impl Persisting {
    pub fn new(request: &str, descriptor: &TaskDescriptor, root: &Path) -> Self {
        Self {
            started: Instant::now(),
            descriptor: descriptor.clone(),
            request: crate::context::bounded(request, REQUEST_CHARS),
            rounds: 0,
            stalls: 0,
            mark: (None, crate::context::tree_fingerprint(root)),
            said: None,
            failed: false,
        }
    }

    pub fn request(&self) -> &str {
        &self.request
    }

    /// The lead's reply to the last round.
    pub fn heard(&mut self, reply: &str) {
        self.said = status_line(reply);
    }

    /// Whether to wake the lead again, and with what.
    pub fn next(&mut self, plan: Option<&Plan>, tree: Option<String>, limit: Duration) -> Round {
        let planned = plan.filter(|p| !p.plan.is_empty());
        let open: Vec<&str> = planned.map(Plan::open).unwrap_or_default();
        if let Some(said) = self.said {
            return Round::Stop(match said {
                "blocked" => "persistent level · the lead is blocked and says what it needs".into(),
                _ => "persistent level · the lead reports everything done".into(),
            });
        }
        if planned.is_some() && open.is_empty() {
            return Round::Stop(
                "persistent level · every step of the plan is done or blocked".into(),
            );
        }
        if self.started.elapsed() >= limit {
            return Round::Stop(format!(
                "persistent level · stopped after {} (scheduler.persist_total_secs); steps still open are in /work",
                hours(limit)
            ));
        }
        if self.rounds >= ROUNDS {
            return Round::Stop(format!("persistent level · stopped after {ROUNDS} rounds"));
        }
        let mark = (planned.and_then(|p| serde_json::to_string(p).ok()), tree);
        let moved = mark != self.mark;
        // The first wake comes after the request's own turn, which is measured against the
        // state it began in, so a request that did something is never a stall.
        self.stalls = if moved && !self.failed {
            0
        } else {
            self.stalls + 1
        };
        self.failed = false;
        self.mark = mark;
        if self.stalls >= STALLS {
            return Round::Stop(format!(
                "persistent level · {STALLS} rounds in a row changed neither the plan nor any file; stopping"
            ));
        }
        self.rounds += 1;
        Round::Go(self.wake(planned, &open))
    }

    fn wake(&self, plan: Option<&Plan>, open: &[&str]) -> String {
        let mut text = String::from(
            "Orochi (persistent level): the work you were given is not finished yet, and nothing is waiting on the person.",
        );
        match plan {
            Some(_) => {
                text.push_str("\n\nSteps still open:\n");
                for (index, step) in open.iter().enumerate() {
                    text.push_str(&format!("{}. {step}\n", index + 1));
                }
                text.push_str("\nCarry on with the next of them: do it yourself or give it to a helper with start_agent. Update the plan with set_plan as steps move, marking each done, or blocked with the reason.");
            }
            None => text.push_str("\n\nYou have kept no plan. Write one with set_plan listing what is left of the request, each step with its status, and carry on with it. If everything asked is already done, say so."),
        }
        text.push_str(" When everything is done or blocked, end your reply with a last line `STATUS: done` or `STATUS: blocked`.");
        text.push_str(&format!("\n\nThe person's request:\n{}", self.request));
        text
    }
}

/// `STATUS: done` / `STATUS: blocked` on the reply's last line.
fn status_line(reply: &str) -> Option<&'static str> {
    let last = reply.lines().rev().find(|l| !l.trim().is_empty())?;
    let word = last
        .trim()
        .trim_matches(|c: char| c == '`' || c == '*' || c == '_')
        .strip_prefix("STATUS:")
        .or_else(|| last.trim().trim_matches('`').strip_prefix("Status:"))?
        .trim()
        .trim_matches(|c: char| c == '`' || c == '*' || c == '.')
        .to_ascii_lowercase();
    match word.as_str() {
        "done" | "complete" | "completed" | "finished" => Some("done"),
        "blocked" => Some("blocked"),
        _ => None,
    }
}

fn hours(limit: Duration) -> String {
    let minutes = limit.as_secs() / 60;
    if minutes >= 60 && minutes.is_multiple_of(60) {
        format!("{} h", minutes / 60)
    } else {
        format!("{minutes} min")
    }
}
