//! The persistent level (the user's request 2026-12-17, after Codex's own "Persistent: keep
//! working on long-running tasks"): a request the person makes is carried through by the team
//! until every step of the lead's plan is done or blocked. Whatever the work is — code,
//! research, writing — "done" is the lead's plan and its own word, never a check that only
//! code has. Orochi wakes the lead each time the team goes quiet with work still open, and
//! stops on its own when the plan is done, the lead says it is, two rounds in a row make
//! no new progress, or `scheduler.persist_total_secs` has passed.
use super::manager::Plan;
use crate::types::TaskDescriptor;
use std::path::Path;
use std::time::{Duration, Instant};

/// Consecutive rounds without a new plan or workspace state before the level stops.
const STALLS: usize = 2;
/// The most rounds one request is woken for, whatever else is said.
const ROUNDS: usize = 200;
/// How many rounds one session is resumed for before the work goes on in a new one.
const FRESH_EVERY: usize = 5;
/// Rounds in a row the lead is given checks that failed to put right.
const MENDS: usize = 3;
type Mark = (Option<String>, Option<String>);

/// What the persistent level says to the lead at the start of a request it carries through.
pub const BRIEF: &str = "Work level: persistent. The person wants this carried through to the end without stopping to check in, whatever kind of work it is. Break it into steps and keep them with set_plan, marking each step's status (todo, doing, done, blocked) as it moves and its owner where a helper has it; when isolated writers are available, dispatch all ready independent implementation steps together via set_plan.dispatch or start_team with queue=true. Give each a distinct name, exact step title, concrete task, disjoint paths and checks. Orochi starts queued work as slots free up. Keep coordinating, reviewing and integrating while members implement. Check list_work before each wave, never reissue waiting or running work. On a partial report review the preserved changes and delegate the remaining scope before marking it done. When a stage is finished, size the next one again and divide it if it is large enough. The plan is the record of where the work stands, for the person and for whoever takes it over: bring it up to date the moment a step starts or ends, never only at the end. Another agent looks over the work from time to time and may send you a message while you work; weigh it and change course where it is right. Orochi wakes you again while any step is still open, so end a turn whenever it suits, but do not call the work finished until everything asked is done. Decide what can be undone yourself, designs and drafts included, and say what you decided; never stop for an approval of it. Only a payment, a sign-in, publishing or sending something outside, and deleting what cannot be got back are the person's: mark such a step blocked, with what you need, and go on with every step that does not depend on it. Where all that is left is to wait for something to finish, end your reply with a last line `STATUS: wait 40m` or `STATUS: wait 22:20` and Orochi wakes you then: never ask the person to come back and say so. When everything is done or blocked, end your reply with a last line `STATUS: done` or `STATUS: blocked`.";

pub struct Persisting {
    started: Instant,
    pub descriptor: TaskDescriptor,
    request: String,
    corrections: String,
    pub rounds: usize,
    /// The round just decided starts in a new session.
    pub fresh: bool,
    stalls: usize,
    /// The plan and the tree as they were when the lead was last woken (or the request began).
    mark: Mark,
    /// One more state is enough to recognize a two-state loop.
    prior: Option<Mark>,
    /// What the lead's last reply ended saying.
    said: Option<Status>,
    /// The time it was waiting for has just come.
    waited: bool,
    /// The plan and the tree when the lead last said it was blocked and was answered.
    answered: Option<Mark>,
    /// The last round ended in a failure rather than a reply.
    pub failed: bool,
    /// What the checks printed when they failed after the last round. The lead's turn was
    /// over by then, so it has not seen it.
    pub checks: Option<String>,
    mends: usize,
}

/// What a reply says of the work on its last line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Done,
    Blocked,
    /// Nothing to do before this moment (unix seconds).
    Wait(i64),
}

pub enum Round {
    Go(String),
    /// Every way on needs a decision.
    Blocked,
    Wait(i64),
    Stop(String),
}

impl Persisting {
    pub fn new(request: &str, descriptor: &TaskDescriptor, root: &Path) -> Self {
        Self {
            started: Instant::now(),
            descriptor: descriptor.clone(),
            request: request.to_owned(),
            corrections: String::new(),
            rounds: 0,
            fresh: false,
            stalls: 0,
            mark: (None, crate::context::progress_fingerprint(root)),
            prior: None,
            said: None,
            waited: false,
            answered: None,
            failed: false,
            checks: None,
            mends: 0,
        }
    }

    pub fn request(&self) -> String {
        super::with_corrections(&self.request, &self.corrections)
    }

    /// Retain accepted corrections in the request used by wakes and monitoring.
    pub fn steered(&mut self, text: &str) {
        super::append_correction(&mut self.corrections, text);
    }

    /// Taken up again after `idle` of waiting, which is no part of the time it may work.
    /// `waited` is for something of its own, so that nothing changed says nothing.
    pub fn resumed(&mut self, idle: Duration, waited: bool) {
        self.said = None;
        self.started += idle;
        self.waited = waited;
    }

    /// The lead's reply to the last round.
    pub fn heard(&mut self, reply: &str) {
        self.said = status_line(reply);
    }

    /// Whether to wake the lead again, using only the current request's plan.
    pub fn next(&mut self, plan: Option<&Plan>, tree: Option<String>, limit: Duration) -> Round {
        let planned = plan.filter(|p| !p.plan.is_empty());
        let open: Vec<&str> = planned.map(Plan::open).unwrap_or_default();
        // Checks that failed are open work whatever the plan and the reply say: the lead called
        // work finished five times over a test that failed each time (2026-12-25).
        let mend = self.checks.take();
        if mend.is_none() {
            self.mends = 0;
        } else if self.mends >= MENDS {
            return Round::Stop(format!(
                "persistent level · the checks still fail after {MENDS} rounds given to them. Stopping."
            ));
        }
        // Blocked is the plan's to say: a step marked blocked, with its reason. A lead that
        // only says the word over steps still open has stopped, not been stopped (2026-12-27:
        // "the turn ended before I could begin. STATUS: blocked", after one empty tool call),
        // so it is woken as for any round, and two that move nothing end it as before.
        let plan_mark = planned.and_then(|p| serde_json::to_string(p).ok());
        let tree_moved =
            matches!((&self.mark.1, &tree), (Some(before), Some(now)) if before != now);
        let moved = plan_mark != self.mark.0 || tree_moved;
        let named = planned.is_some_and(|p| (0..p.plan.len()).any(|i| p.status_of(i) == "blocked"));
        let idle = matches!(self.said, Some(Status::Blocked))
            && !named
            && (!open.is_empty() || (planned.is_none() && !moved));
        if let Some(said) = self.said.filter(|_| mend.is_none() && !idle) {
            match said {
                Status::Done => {
                    return Round::Stop(
                        "persistent level · the lead reports everything done".into(),
                    );
                }
                Status::Blocked => return self.blocked(planned, tree),
                Status::Wait(until) if until > crate::types::now() => return Round::Wait(until),
                Status::Wait(_) => {}
            }
        }
        if planned.is_some() && open.is_empty() && mend.is_none() {
            if planned.is_some_and(|p| p.status.iter().any(|s| s == "blocked")) {
                return self.blocked(planned, tree);
            }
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
        // A reply that left no plan and changed nothing was the answer to a question. Told from
        // what happened: the decision model read one of three such questions as one (2026-12-23).
        // Not where the request was read as something to make or mend: a lead that said "I
        // will fix it" and ended had the level stop as answered, five times in one evening
        // (the user's store, 2026-12-27). A question misread so costs one round, which asks
        // the lead to carry on or to say that all of it is done.
        if self.rounds == 0
            && planned.is_none()
            && !moved
            && !idle
            && !self.failed
            && self.corrections.is_empty()
            && !self.descriptor.whole
            && !self.descriptor.long_horizon
            && !makes(&self.descriptor.task_type)
        {
            return Round::Stop("persistent level · answered".into());
        }
        let mark = (plan_mark, tree.or_else(|| self.mark.1.clone()));
        let repeated = self.prior.as_ref() == Some(&mark);
        // The first wake comes after the request's own turn, which is measured against the
        // state it began in, so a request that did something is never a stall.
        let waited = std::mem::take(&mut self.waited);
        self.stalls = if waited {
            self.stalls
        } else if moved && !repeated && (!self.failed || mend.is_some()) {
            0
        } else {
            self.stalls + 1
        };
        let broke = std::mem::take(&mut self.failed);
        self.prior = Some(std::mem::replace(&mut self.mark, mark));
        if self.stalls >= STALLS {
            return Round::Stop(format!(
                "persistent level · the last {STALLS} rounds changed neither the plan nor the workspace to a new state. Stopping."
            ));
        }
        self.rounds += 1;
        // A round that got nowhere is given one more in a session that has not talked itself
        // into a corner; a round an agent broke off in has its own way back.
        self.fresh =
            !broke && !waited && (self.stalls > 0 || self.rounds.is_multiple_of(FRESH_EVERY));
        self.mends += usize::from(mend.is_some());
        let mut text = self.wake(planned, &open, mend.as_deref());
        if waited {
            text.insert_str(0, "The time you were waiting for has come: see first how what you waited for ended.\n\n");
        }
        Round::Go(text)
    }

    /// Blocked again just as it was when it was last answered: an answer does not help it.
    fn blocked(&mut self, planned: Option<&Plan>, tree: Option<String>) -> Round {
        let mark = (planned.and_then(|p| serde_json::to_string(p).ok()), tree);
        if self.answered.as_ref() == Some(&mark) {
            return Round::Stop(
                "persistent level · still blocked after it was answered; the lead says what it needs".into(),
            );
        }
        self.answered = Some(mark);
        Round::Blocked
    }

    fn wake(&self, plan: Option<&Plan>, open: &[&str], mend: Option<&str>) -> String {
        let mut text = String::from(
            "Orochi (persistent level): the work you were given is not finished yet, and nothing is waiting on the person.",
        );
        if let Some(failed) = mend {
            text.push_str(&format!("\n\nAfter your last turn Orochi ran the project's checks and they failed. You have not seen this, and your reply did not mention it.\n{failed}\nPut this right before anything else and run the check yourself until it passes; the work is not done while it fails. If it cannot be yours to fix, say why in your reply and keep it in the plan as a blocked step.",));
        }
        match plan {
            Some(_) if open.is_empty() => {}
            Some(_) => {
                text.push_str("\n\nSteps still open:\n");
                for (index, step) in open.iter().enumerate() {
                    text.push_str(&format!("{}. {step}\n", index + 1));
                }
                text.push_str("\nCheck list_work and send all newly ready independent steps to isolated writers together when available. Handle dependent work in order. Update the plan with set_plan as steps move, marking each done, or blocked with the reason.");
            }
            None => text.push_str("\n\nYou have kept no plan. Write one with set_plan listing what is left of the request, each step with its status, and carry on with it. If everything asked is already done, say so."),
        }
        if self.fresh {
            text.push_str(" You begin with an empty conversation on purpose. Read the checkout and judge what is there for yourself, do not take the plan's word for it: find where the result is wrong or missing first, then carry on.");
        }
        text.push_str(" When everything is done or blocked, end your reply with a last line `STATUS: done` or `STATUS: blocked`.");
        text.push_str(&format!("\n\nThe person's request:\n{}", self.request()));
        text
    }
}

/// The reply without the closing word that is for Orochi and not for the person.
pub fn spoken(reply: &str) -> &str {
    match status_line(reply) {
        Some(_) => {
            let kept = reply.trim_end();
            kept[..kept.rfind('\n').unwrap_or(0)].trim_end()
        }
        None => reply,
    }
}

/// `STATUS: done` / `STATUS: blocked` on the reply's last line.
pub fn status_line(reply: &str) -> Option<Status> {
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
        "done" | "complete" | "completed" | "finished" => Some(Status::Done),
        "blocked" => Some(Status::Blocked),
        _ => {
            let when = word
                .strip_prefix("waiting")
                .or_else(|| word.strip_prefix("wait"))?;
            moment(when, crate::types::now(), crate::routines::Zone::Local).map(Status::Wait)
        }
    }
}

/// The longest a reply may put the work off.
const LONGEST: i64 = 24 * 3600;

/// `40m`, `2h`, `90 minutes`, `until 22:20`: the moment meant, at most a day away.
fn moment(text: &str, now: i64, zone: crate::routines::Zone) -> Option<i64> {
    let text = text.trim();
    let text = ["until", "for"]
        .iter()
        .find_map(|word| text.strip_prefix(word))
        .unwrap_or(text)
        .trim();
    if let Some((hour, minute)) = text.split_once(':') {
        let (hour, minute) = (
            hour.trim().parse::<u32>().ok()?,
            minute.trim().parse().ok()?,
        );
        if hour > 23 || minute > 59 {
            return None;
        }
        let today = zone.parts(now);
        let at = zone.at(today.year, today.month, today.day, hour, minute)?;
        // A clock already past is tomorrow's, but one only just past was reached meanwhile.
        return Some(if at + 600 < now { at + 86_400 } else { at });
    }
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let amount = text[..digits].parse::<i64>().ok()?;
    let unit = match text[digits..].trim() {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        _ => return None,
    };
    Some(now + amount.checked_mul(unit)?.min(LONGEST))
}

fn hours(limit: Duration) -> String {
    let minutes = limit.as_secs() / 60;
    if minutes >= 60 && minutes.is_multiple_of(60) {
        format!("{} h", minutes / 60)
    } else {
        format!("{minutes} min")
    }
}

/// Whether a request of this kind is done by changing something, so that a turn which changed
/// nothing has not done it.
fn makes(task_type: &str) -> bool {
    matches!(
        task_type,
        "bug_fix" | "implementation" | "refactor" | "migration" | "small_edit" | "test"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::progress_fingerprint;
    use crate::types::Complexity;
    use std::fs::{self, File};
    use std::time::UNIX_EPOCH;

    const LIMIT: Duration = Duration::from_secs(600);

    fn request(text: &str, root: &Path) -> Persisting {
        Persisting::new(
            text,
            &TaskDescriptor::synthetic("implementation", Complexity::Simple),
            root,
        )
    }

    #[test]
    fn a_reply_says_when_to_wake_it() {
        let zone = crate::routines::Zone::Utc;
        let now = 1_798_276_800; // 2026-12-26 08:00 UTC... only the distance is read
        for (text, secs) in [
            ("40m", 2_400),
            ("2 hours", 7_200),
            ("for 90 min", 5_400),
            ("900h", LONGEST),
        ] {
            assert_eq!(moment(text, now, zone), Some(now + secs), "{text}");
        }
        let clock = |at: i64| {
            let p = zone.parts(at);
            format!("until {:02}:{:02}", p.hour, p.minute)
        };
        assert_eq!(moment(&clock(now + 3_600), now, zone), Some(now + 3_600));
        assert_eq!(moment(&clock(now - 3_600), now, zone), Some(now + 82_800));
        assert_eq!(moment(&clock(now - 60), now, zone), Some(now - 60));
        for text in ["", "a while", "25:00", "40", "40 days"] {
            assert_eq!(moment(text, now, zone), None, "{text}");
        }
        let reply = "The recording runs.\n\n`STATUS: wait 40m`";
        assert!(matches!(status_line(reply), Some(Status::Wait(_))));
        assert_eq!(spoken(reply), "The recording runs.");
    }

    #[test]
    fn a_lead_blocked_again_just_as_it_was_answered_is_left() {
        let root = tempfile::tempdir().unwrap();
        let mut run = request("update app", root.path());
        let mut plan = Plan {
            plan: vec!["Draw it".into(), "Build it".into()],
            status: vec!["done".into(), "blocked".into()],
            ..Plan::default()
        };
        let tree = || Some("A".to_owned());
        assert!(matches!(
            run.next(Some(&plan), tree(), LIMIT),
            Round::Blocked
        ));
        run.resumed(Duration::ZERO, false);
        assert!(matches!(
            run.next(Some(&plan), tree(), LIMIT),
            Round::Stop(reason) if reason.contains("still blocked")
        ));
        plan.plan.push("Test it".into());
        plan.status.push("todo".into());
        run.heard("STATUS: blocked");
        assert!(matches!(
            run.next(Some(&plan), tree(), LIMIT),
            Round::Blocked
        ));
    }

    #[test]
    fn persistent_same_content_rewrites_stall() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app");
        let rewrite = |second| {
            fs::write(&path, "same contents").unwrap();
            File::open(&path)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(second))
                .unwrap();
        };
        rewrite(100);
        let metadata_mark = crate::context::tree_fingerprint(root.path()).unwrap();
        let mut run = request("update app", root.path());
        // Not a question that its first reply answered.
        run.descriptor.whole = true;
        rewrite(200);
        assert_ne!(
            crate::context::tree_fingerprint(root.path()).as_ref(),
            Some(&metadata_mark)
        );
        assert!(matches!(
            run.next(None, progress_fingerprint(root.path()), LIMIT),
            Round::Go(_)
        ));
        rewrite(300);
        assert!(matches!(
            run.next(None, progress_fingerprint(root.path()), LIMIT),
            Round::Stop(reason) if reason.contains("changed neither")
        ));
    }

    #[test]
    fn a_round_that_got_nowhere_is_followed_by_one_in_a_new_session() {
        let root = tempfile::tempdir().unwrap();
        let mut run = request("update app", root.path());
        let mut step = |n: usize, failed: bool| {
            run.failed = failed;
            let text = match run.next(None, Some(n.to_string()), LIMIT) {
                Round::Go(text) => text,
                Round::Stop(reason) => panic!("{reason}"),
                Round::Blocked | Round::Wait(_) => panic!("nothing asked"),
            };
            assert_eq!(run.fresh, text.contains("empty conversation"));
            run.fresh
        };
        let moving: Vec<_> = (1..=6).map(|n| step(n, false)).collect();
        assert_eq!(moving, [false, false, false, false, true, false]);
        assert!(step(6, false), "nothing changed");
        assert!(!step(7, false), "it moves again");
        assert!(!step(8, true), "a broken round has its own way back");
    }

    #[test]
    fn persistent_content_cycle_stalls_but_equal_length_edits_advance() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app");
        let rewrite = |contents: &str, second| {
            fs::write(&path, contents).unwrap();
            File::open(&path)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(second))
                .unwrap();
        };
        rewrite("A", 100);
        let metadata_mark = crate::context::tree_fingerprint(root.path()).unwrap();
        let mut run = request("update app", root.path());
        rewrite("B", 100);
        assert_eq!(
            crate::context::tree_fingerprint(root.path()).as_ref(),
            Some(&metadata_mark)
        );
        assert!(matches!(
            run.next(None, progress_fingerprint(root.path()), LIMIT),
            Round::Go(_)
        ));
        let mut step = |contents: &str, second| {
            rewrite(contents, second);
            run.next(None, progress_fingerprint(root.path()), LIMIT)
        };
        assert!(matches!(step("B", 200), Round::Go(_)));
        assert!(matches!(step("C", 300), Round::Go(_)));
        assert!(matches!(step("B", 400), Round::Go(_)));
        assert!(matches!(
            step("C", 500),
            Round::Stop(reason) if reason.contains("changed neither")
        ));
    }

    #[test]
    fn persistent_plan_can_advance_when_workspace_repeats() {
        let root = tempfile::tempdir().unwrap();
        let mut run = request("finish both steps", root.path());
        let mut plan = Plan {
            plan: vec!["Implement".into(), "Verify".into()],
            status: vec!["todo".into(), "todo".into()],
            ..Plan::default()
        };
        for (first, second, tree) in [
            ("todo", "todo", "A"),
            ("doing", "todo", "B"),
            ("done", "todo", "A"),
            ("done", "doing", "B"),
        ] {
            plan.status = vec![first.into(), second.into()];
            assert!(matches!(
                run.next(Some(&plan), Some(tree.into()), LIMIT),
                Round::Go(_)
            ));
        }
        plan.status[1] = "done".into();
        assert!(matches!(
            run.next(Some(&plan), Some("A".into()), LIMIT),
            Round::Stop(_)
        ));
    }

    #[test]
    fn persistent_new_request_wake_preserves_its_full_instruction_and_correction() {
        let root = tempfile::tempdir().unwrap();
        let old_plan = Plan {
            plan: vec!["OLD task".into()],
            status: vec!["doing".into()],
            ..Plan::default()
        };
        let mut old = request("OLD task", root.path());
        assert!(matches!(
            old.next(Some(&old_plan), None, LIMIT),
            Round::Go(wake) if wake.contains("OLD task")
        ));
        old.heard("STATUS: done");
        assert!(matches!(
            old.next(Some(&old_plan), None, LIMIT),
            Round::Stop(_)
        ));

        let text = format!(
            "別件です。単独でNEWを実装。{}末尾の制約を守る。",
            "詳".repeat(4100)
        );
        let mut new = request(&text, root.path());
        new.steered("検証は既存のテストで行う。");
        new.heard("次の工程で検証します");
        let Round::Go(wake) = new.next(None, progress_fingerprint(root.path()), LIMIT) else {
            panic!("the new request still needs verification");
        };
        assert!(wake.contains(&text));
        assert!(wake.contains("検証は既存のテストで行う。"));
        assert!(!wake.contains("OLD task"));
    }
}
