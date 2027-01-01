//! The conversation: what the user asked, what the agents answered, what they did to the
//! repository and what they said to each other. It is the store a desktop client reads and
//! the memory a console session no longer has to keep in RAM.
//!
//! It is a **separate file** from `telemetry.sqlite3` on purpose. Telemetry holds labels and
//! numbers and must stay free of content (it is the file a user might hand over for
//! debugging); this one holds the content, `0600`, with `secure_delete` so a deleted thread
//! leaves nothing behind, a retention window, and `activity.enabled = false` to keep nothing
//! at all. The link between the two points one way: an attempt names a telemetry run, and
//! telemetry never names a thread.
//!
//! Every write names its columns, and additive changes do not move `user_version`, so an
//! older Orochi sharing the data directory keeps working (`storage::minor_migrations` makes
//! the same promise for telemetry).
pub mod artifacts;
pub mod assignments;
pub mod board;
mod development;
pub mod names;
pub mod reactions;
mod replies;
mod work_page;
pub use board::{Board, Task, Ticket};
pub use development::{DevelopmentTeam, TeamRoute};
pub mod recorder;
pub mod residents;
pub mod routines;
mod stop;
pub(crate) use stop::{StopSeats, TurnStop};
pub mod work_notices;

use crate::prepared::{KEPT, Prepared};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// A change an older reader cannot survive moves this; additive ones do not (§5.3 of
/// `docs/desktop-app-design.md`).
const USER_VERSION: i64 = 2;
/// `PRAGMA application_id`: "OROA" as a big-endian i32, so the file identifies itself.
const APPLICATION_ID: i64 = 0x4f_52_4f_41;
/// How near a turn Orochi will begin by itself has to be for the conversation to read as going on.
const CARRYING_SECS: i64 = 600;
/// What the app is promised. A client that does not know this number refuses to read rather
/// than rendering a view whose columns moved.
pub const VIEW_API: i64 = 2;

/// Item text past this keeps its tail and is marked truncated: a runaway tool output must not
/// be able to fill the disk, and nobody reads the middle of a megabyte of log.
const MAX_TEXT: usize = 256 * 1024;
/// `rawInput` / `rawOutput` are shown in a detail pane, not read as prose.
pub const MAX_RAW: usize = 16 * 1024;
/// A diff past this is summarized by its stats; the working tree is the authority anyway.
const MAX_PATCH: usize = 512 * 1024;
/// The last lines of a *failed* check (§10.3). Passing checks store nothing.
pub const CHECK_TAIL_LINES: usize = 200;

fn index_media(
    connection: &Connection,
    data: &Path,
    thread: &str,
    kept: &crate::media::Kept,
) -> Result<()> {
    connection.execute(
        "INSERT OR IGNORE INTO media (thread_id, sha, mime, bytes, name, kind, kept, created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            thread,
            kept.sha,
            kept.mime,
            kept.bytes as i64,
            kept.name,
            serde_json::to_value(kept.kind)?.as_str().unwrap_or("image"),
            i64::from(kept.kept),
            millis()
        ],
    )?;
    loop {
        let used: i64 = connection.query_row(
            "SELECT COALESCE(sum(bytes),0) FROM media WHERE thread_id=?1 AND kept=1",
            [thread],
            |r| r.get(0),
        )?;
        if used as u64 <= crate::media::THREAD_CAP {
            return Ok(());
        }
        let oldest: Option<String> = connection
            .query_row(
                "SELECT sha FROM media WHERE thread_id=?1 AND kept=1 AND sha<>?2
                 ORDER BY created_at, rowid LIMIT 1",
                params![thread, kept.sha],
                |r| r.get(0),
            )
            .optional()?;
        let Some(sha) = oldest else {
            return Ok(());
        };
        crate::media::remove_file(data, thread, &sha);
        connection.execute(
            "UPDATE media SET kept=0 WHERE thread_id=?1 AND sha=?2",
            params![thread, sha],
        )?;
    }
}

/// A file an agent handed to the person with `share_file`, kept and put in the conversation by
/// the mailbox's own process. The recorder reads the same thing out of the tool's result where
/// the adapter passes that on, but a report must not hang on an adapter's echo: with codex-acp
/// every such file was announced as shared and none arrived. `Ok(false)` is a peer working in
/// no recorded conversation, or a file that is not media; the same file twice is one row.
pub fn share_media(
    connection: &Connection,
    data: &Path,
    peer: &str,
    path: &Path,
    caption: &str,
) -> Result<bool> {
    let Some((thread, turn, attempt)) = connection
        .query_row(
            "SELECT t.thread_id, t.id, a.id FROM attempts a
             JOIN seats s ON s.id = a.seat_id JOIN turns t ON t.id = s.turn_id
             WHERE a.peer_id = ?1 ORDER BY a.started_at DESC LIMIT 1",
            [peer],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(false);
    };
    let reference = crate::media::MediaRef {
        name: path
            .file_name()
            .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned()),
        source: crate::media::Source::Path(path.to_path_buf()),
    };
    let Some(kept) = crate::media::keep(data, &thread, &reference)? else {
        return Ok(false);
    };
    index_media(connection, data, &thread, &kept)?;
    let mut item = serde_json::to_value(&kept)?;
    if !caption.trim().is_empty() {
        item["caption"] = bounded_tail(caption.trim(), 500).0.into();
    }
    let key = format!("media:{}", kept.sha);
    let at = millis();
    let updated = connection.execute(
        "UPDATE items SET data=?3, updated_at=?4 WHERE attempt_id=?1 AND key=?2",
        params![attempt, key, item.to_string(), at],
    )?;
    if updated == 0 {
        connection.execute(
            "INSERT INTO items (thread_id, turn_id, attempt_id, kind, status, key, text, data,
                truncated, created_at, updated_at)
             VALUES (?1,?2,?3,'media','completed',?4,?5,?6,0,?7,?7)",
            params![thread, turn, attempt, key, kept.name, item.to_string(), at],
        )?;
    }
    connection.execute(
        "UPDATE threads SET updated_at=?2 WHERE id=?1",
        params![thread, at],
    )?;
    Ok(true)
}

pub fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Keeps the tail: the end of a log is where the error is.
fn bounded_tail(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    let start = text.len() - max;
    let start = (start..text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    (text[start..].to_owned(), true)
}

/// A name for a conversation, from the first thing said in it. A message is often pasted —
/// a heading, wrapped lines, trailing blanks — and a sidebar wants a line of prose, so the
/// markup goes and the wrapping is undone. Nothing is asked of an agent to get this (R6).
const TITLE_CHARS: usize = 60;

/// How the text Orochi puts ahead of a task begins (`mailbox::prompt_note_for`,
/// `chat::LANGUAGE`, a memory note, a helper's brief). An agent title starting with one of these
/// is the preamble echoed back.
const ORCHESTRATION: [&str; 12] = [
    "Orochi instructions for this turn",
    "Skills: read the named file before use.",
    // The skills note opens a fresh session's prompt (`skills::note`).
    "Skills: instructions for particular kinds of work",
    "Coordination: you are peer",
    "Language: write your answer",
    "What you have told Orochi",
    // The memory note opens with these words since the note was reworded (`memory.rs`).
    "What Orochi remembers from earlier sessions",
    "You are `",
    "Previous conversation (context):",
    // What a lead is told when the whole request is its to divide, and when it is resumed.
    "You lead this work and the user has given it to you whole",
    "Your reports have finished",
    "You are the development lead for this new Orochi project session.",
];

fn derive_title(text: &str) -> String {
    // The first paragraph, unwrapped: a pasted message is one thought across several lines,
    // and the first of them alone ("## Fix the") names nothing.
    let paragraph: String = text
        .lines()
        .map(|line| {
            line.trim_start_matches(|c: char| {
                matches!(c, '#' | '>' | '-' | '*' | '=' | '`') || c.is_whitespace()
            })
        })
        .skip_while(|line| line.trim().is_empty())
        .take_while(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let words: Vec<&str> = paragraph.split_whitespace().collect();
    let mut title = String::new();
    for (index, word) in words.iter().enumerate() {
        let separator = usize::from(!title.is_empty());
        if title.chars().count() + separator + word.chars().count() > TITLE_CHARS {
            title.push('…');
            return title;
        }
        if separator == 1 {
            title.push(' ');
        }
        title.push_str(word);
        // Something was left behind, here or on a later line: say so, so two messages that
        // begin the same way are still told apart.
        if index + 1 == words.len() && paragraph.trim().len() < text.trim().len() {
            title.push('…');
        }
    }
    title
}

/// The last `lines` lines, for a failed check's output.
pub fn tail_lines(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

/// Lines of context kept either side of a change.
const CONTEXT: usize = 3;

/// ACP reports an edit as the whole old and new file text. Storing the diff instead keeps the
/// review pane's input while holding a fraction of the source.
///
/// This trims the common prefix and suffix and emits the region between them as **one** hunk.
/// It is a valid unified diff and linear in the file's size, but it is not a minimal one: two
/// edits far apart in a file come back as a single hunk spanning both. That is the right
/// trade here — the working tree is the authority for review (§6.5), and this record exists
/// for the turn that has already scrolled past.
fn unified_diff(path: &str, old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let common = |a: &[&str], b: &[&str]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let head = common(&old_lines, &new_lines);
    let max_tail = old_lines.len().min(new_lines.len()) - head;
    let tail = old_lines
        .iter()
        .rev()
        .zip(new_lines.iter().rev())
        .take(max_tail)
        .take_while(|(x, y)| x == y)
        .count();
    if head == old_lines.len() && old_lines.len() == new_lines.len() {
        return String::new();
    }
    let start = head.saturating_sub(CONTEXT);
    let old_end = (old_lines.len() - tail + CONTEXT).min(old_lines.len());
    let new_end = (new_lines.len() - tail + CONTEXT).min(new_lines.len());
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        start + 1,
        old_end - start,
        start + 1,
        new_end - start
    ));
    for line in &old_lines[start..head] {
        out.push_str(&format!(" {line}\n"));
    }
    for line in &old_lines[head..old_lines.len() - tail] {
        out.push_str(&format!("-{line}\n"));
    }
    for line in &new_lines[head..new_lines.len() - tail] {
        out.push_str(&format!("+{line}\n"));
    }
    for line in &old_lines[old_lines.len() - tail..old_end] {
        out.push_str(&format!(" {line}\n"));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Console,
    Run,
    Collaborate,
    Serve,
    Desktop,
}
impl Origin {
    pub fn key(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Run => "run",
            Self::Collaborate => "collaborate",
            Self::Serve => "serve",
            Self::Desktop => "desktop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    Queued,
    Running,
    Completed,
    Failed,
    Interrupted,
    Withdrawn,
}
impl TurnState {
    pub fn key(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Withdrawn => "withdrawn",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatState {
    Choosing,
    Starting,
    Working,
    Asking,
    Checking,
    Done,
    Failed,
    Cancelled,
}
impl SeatState {
    pub fn key(self) -> &'static str {
        match self {
            Self::Choosing => "choosing",
            Self::Starting => "starting",
            Self::Working => "working",
            Self::Asking => "asking",
            Self::Checking => "checking",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// What a timeline row is. `Acp` is the escape hatch: an update kind this version does not
/// know is stored as received, so a thread recorded today still renders when the protocol
/// grows a kind tomorrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    UserMessage,
    AgentMessage,
    Thought,
    ToolCall,
    Plan,
    Route,
    Unavailable,
    Note,
    Checks,
    Mode,
    Context,
    Commands,
    Handover,
    Merge,
    Apply,
    ProjectLaunch,
    BrainAction,
    BrainCheckReport,
    Acp,
    /// A picture, a sound or a video the conversation produced; its bytes are a file
    /// (`media.rs`) and this row says which and where it came from.
    Media,
    /// An interface an agent composed from the catalog (`surface.rs`), as checked.
    Surface,
    /// A step in the turn's preparation or verification, and when it started.
    Stage,
}
impl ItemKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::UserMessage => "user_message",
            Self::AgentMessage => "agent_message",
            Self::Thought => "thought",
            Self::ToolCall => "tool_call",
            Self::Plan => "plan",
            Self::Route => "route",
            Self::Unavailable => "unavailable",
            Self::Note => "note",
            Self::Checks => "checks",
            Self::Mode => "mode",
            Self::Context => "context",
            Self::Commands => "commands",
            Self::Handover => "handover",
            Self::Merge => "merge",
            Self::Apply => "apply",
            Self::ProjectLaunch => "project_launch",
            Self::BrainAction => "brain_action",
            Self::BrainCheckReport => "brain_check_report",
            Self::Acp => "acp",
            Self::Media => "media",
            Self::Surface => "surface",
            Self::Stage => "stage",
        }
    }
    /// Kinds that exist once per attempt and are replaced rather than appended: a plan, the
    /// context gauge, the agent's command list, the current mode.
    fn singleton(self) -> bool {
        matches!(
            self,
            Self::Plan | Self::Context | Self::Commands | Self::Mode
        )
    }
}

/// One row of `v_media`.
#[derive(Debug, Clone, Serialize)]
pub struct MediaRow {
    pub seq: i64,
    pub turn_id: String,
    pub created_at: i64,
    pub sha: String,
    pub mime: String,
    pub bytes: u64,
    pub name: String,
    pub kind: String,
    pub kept: bool,
}

/// One row of `v_sidebar`, as a client renders it. `status` is derived at read time rather
/// than stored, because one of its values depends on whether a process is still alive and
/// SQLite cannot ask that.
#[derive(Debug, Clone, Serialize)]
pub struct ThreadRow {
    pub id: String,
    pub project: String,
    pub project_id: String,
    pub project_root: String,
    pub title: String,
    pub cwd: String,
    pub branch: Option<String>,
    pub origin: String,
    pub worktree: bool,
    pub pinned: bool,
    pub archived: bool,
    pub updated_at: i64,
    pub status: &'static str,
    pub seats: i64,
    pub asking: i64,
    pub unread: i64,
    /// When the person last had this conversation open (milliseconds), so a client can open it
    /// at the first message after that, as a chat app does; None where it never recorded one.
    pub seen_at: Option<i64>,
    pub work_completion_notice: bool,
    pub unread_notifications: i64,
    /// When a request held for an agent's limit resumes (unix seconds), if one is held.
    pub held_until: Option<i64>,
    /// Identifies the wait the user actually saw, even if two limits reset at the same time.
    pub held_since: Option<i64>,
    /// The thread is being run by a terminal rather than a headless host.
    pub terminal: bool,
    /// Nothing runs, and Orochi is about to go on with the work by itself: a turn that failed or
    /// ended with work left is being judged, or its next turn is moments away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carrying: bool,
    /// The lead's running tool call, while a turn runs.
    pub doing: Option<String>,
    /// Seats working in the background, outliving the turn that started them.
    pub background: i64,
    /// When the running turn started; `None` when nothing runs.
    pub running_since: Option<i64>,
    /// The route the user pinned (`/model`), empty when Orochi chooses.
    pub overrides: crate::types::Overrides,
    /// The agent the conversation's lead last ran on, and its provider: what the list draws
    /// the conversation as.
    pub agent: Option<String>,
    pub provider: Option<String>,
    /// Every agent that has taken a seat in this conversation, in the order they first did:
    /// one conversation is routinely several agents at once (a lead, a seat beside it,
    /// helpers) and different ones turn by turn.
    pub agents: Vec<AgentUse>,
    /// What each of them is called, by its key (`lead`, or the member's own name).
    pub names: std::collections::BTreeMap<String, String>,
}

/// One member of a conversation: a role, and the agent and model that filled it. The same role
/// on another model is another member, since that is who said what.
#[derive(Debug, Clone, Serialize)]
pub struct AgentUse {
    /// `implement`, `reviewer`, `facilitator`, a helper's name.
    pub role: String,
    pub agent: String,
    pub provider: String,
    pub model: String,
    /// Seats it has filled, over every turn.
    pub seats: i64,
    /// Seats it is filling right now.
    pub live: i64,
    /// It led a turn rather than sitting beside one.
    pub lead: bool,
    /// A helper started in the background.
    pub background: bool,
    /// When it last took a seat.
    pub last_at: i64,
    /// The lead that hired it, by name; none for the conversation's own lead and for a helper
    /// the lead started itself, which the chart hangs from the lead.
    #[serde(default)]
    pub manager: Option<String>,
    /// The role it was hired in, where that is not its name.
    pub org_role: Option<String>,
    /// When it last led a turn, if it ever did. A turn's lead seat is named for that turn's work
    /// (`design`, `tester`, …), so one lead is several members over a conversation; the Office
    /// draws only the latest of them, as the one lead.
    pub led_at: Option<i64>,
    /// Lead seats it is filling right now.
    pub led_live: i64,
    /// It has also sat beside a lead, as a member or a helper.
    pub beside: bool,
    /// No longer of the team (`rolled_off`): its work is done and the team has others free.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
}

/// How many members with nothing to do stay of a team beside those at work: a team grows and
/// shrinks with the work (the user's word 2026-12-27; a conversation had kept all 77 it ever
/// had). Whoever left comes back when work is given to them again.
pub const BENCH: usize = 2;

/// Which of a conversation's members have left it: those with nothing to do and nothing owed,
/// but the `BENCH` who finished last. `idle` is each such member's index and when it last worked.
fn rolled_off(mut idle: Vec<(usize, i64)>) -> Vec<usize> {
    idle.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    idle.into_iter()
        .skip(BENCH)
        .map(|(index, _)| index)
        .collect()
}

/// A project section of the sidebar, with the threads under it.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub root: String,
    pub pinned: bool,
    pub collapsed: bool,
    /// The folder is no longer there (a temporary directory, a deleted checkout): its
    /// conversations can be read but nothing can be started in it.
    pub missing: bool,
    /// The checkout's own branch, read where there is no conversation to say it: a project with
    /// none still has its primary checkout, and the list draws it by this name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `owner/name` where the folder's remote is a GitHub repository: what has issues to list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    pub threads: Vec<ThreadRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_root: Option<String>,
    pub seq: i64,
    pub turn: String,
    pub turn_ordinal: i64,
    pub lane: Option<i64>,
    pub role: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub kind: String,
    pub status: Option<String>,
    pub text: String,
    pub data: Option<serde_json::Value>,
    pub truncated: bool,
    pub patches: i64,
    /// When it was written, so a client can read the conversation and what the agents said to
    /// each other as the one exchange they were.
    pub at: i64,
    /// The attempt this came from did not work out, and another one followed. What such an
    /// attempt said is usually the provider explaining itself, which is worth keeping and not
    /// worth reading as if the agent had said it.
    pub failed: bool,
    /// `background` when Orochi wrote the turn to hand helpers' results back.
    pub turn_origin: Option<String>,
    /// The conversation member whose seat this is, so a client draws its words in its thread,
    /// or in the channel where it answered the person there.
    pub member: Option<String>,
    /// The seat it came from: two seats of one member can sit under one turn at one ordinal (a
    /// member continued later), and only the seat says which of them answered where.
    pub seat_id: Option<String>,
    /// Whose it is, for drawing the speaker as the agent it is.
    pub provider: Option<String>,
    /// A tool call's own id, which the calls made inside it (`data.parent`) name.
    pub key: Option<String>,
    /// How many lines the text has, where a reader was given only the beginning of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clipped: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeatRow {
    pub seat_id: String,
    pub turn: String,
    pub ordinal: i64,
    pub role: String,
    pub lead: bool,
    pub read_only: bool,
    pub phase: Option<String>,
    pub state: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub outcome: Option<String>,
    pub peer: Option<String>,
    pub peer_status: Option<String>,
    pub doing: Option<String>,
    pub title: Option<String>,
    pub background: bool,
    pub origin: Option<String>,
    pub member: Option<String>,
    /// A background seat's result has been handed back to the lead.
    pub reported: bool,
}

/// Every thread as `(id, cwd)`, and every project's root.
#[derive(Debug, Default)]
pub struct Places {
    pub threads: Vec<(String, String)>,
    pub roots: Vec<String>,
}

/// A helper's worktree as the team view shows it (`v_team`): the manifest's row, the seat
/// that worked in it, and where its latest merge trial stands.
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceRow {
    pub id: String,
    pub name: String,
    pub title: String,
    pub root: String,
    pub base: String,
    /// `open`, else what became of it: `applied`, `merged`, `pr`, `patch`, `failed`, `closed`.
    pub state: String,
    /// What closing it did, as `workspaces::Closed`, once it is closed.
    pub closed: Option<serde_json::Value>,
    pub created_at: i64,
    pub closed_at: Option<i64>,
    pub seat_id: Option<String>,
    pub seat_state: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub usage: Option<serde_json::Value>,
    pub reported: bool,
    pub doing: Option<String>,
    /// The latest merge trial of this worktree, and its state.
    pub trial: Option<String>,
    pub trial_state: Option<String>,
    pub trials: i64,
    /// The lead that hired the member working here, and the role it was hired in.
    pub manager: Option<String>,
    pub org_role: Option<String>,
}

/// A merge trial as `v_merges` shows it.
#[derive(Debug, Clone, Serialize)]
pub struct MergeRow {
    pub id: String,
    pub workspace: String,
    pub n: i64,
    pub state: String,
    pub files: Vec<String>,
    pub overlap: Vec<String>,
    pub conflicts: Vec<String>,
    pub checks: Vec<serde_json::Value>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A conversation's team as a client draws it: the lead's plan, its helpers' worktrees and
/// the merge trials of each.
#[derive(Debug, Clone, Serialize)]
pub struct Team {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub development: Option<DevelopmentTeam>,
    pub plan: Option<serde_json::Value>,
    /// Where the work stands, as tickets: the plan, the members, the person's own tasks.
    pub board: Board,
    pub workspaces: Vec<WorkspaceRow>,
    pub merges: Vec<MergeRow>,
    /// Who is working, each with the lead above it: the organization as a tree to draw.
    pub members: Vec<Member>,
}

impl Team {
    /// The members as indented lines, each under the lead that hired it (`docs/org-design.md`).
    pub fn chart(&self) -> Vec<String> {
        fn walk(members: &[Member], manager: Option<&str>, depth: usize, lines: &mut Vec<String>) {
            for member in members
                .iter()
                .filter(|m| !m.left && m.manager.as_deref() == manager)
            {
                let role = member
                    .org_role
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                let state = if member.live {
                    "working"
                } else {
                    &member.state
                };
                lines.push(format!(
                    "{}{}{role}  {state}{}",
                    "  ".repeat(depth),
                    member.name,
                    member
                        .title
                        .as_deref()
                        .map(|t| format!("  {t}"))
                        .unwrap_or_default()
                ));
                if depth < 16 {
                    walk(members, Some(&member.name), depth + 1, lines);
                }
            }
        }
        let mut lines = vec![];
        walk(&self.members, None, 0, &mut lines);
        let left = self.members.iter().filter(|m| m.left).count();
        if left > 0 {
            lines.push(format!("{left} left the team, their work done"));
        }
        lines
    }
}

/// A thread a search found, with the words around the match when it was found by content.
#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub thread_id: String,
    pub title: String,
    pub project: String,
    pub snippet: Option<String>,
}

/// A seat that has a turn's main place though it is a member and not the lead: the decision
/// model gave it the person's message (`decision::dispatch`). It answers in the channel in its
/// own name, as a member spoken to does, but it is the turn's own seat and no background job.
const IN_CHARGE: &str = "s.lead=0 AND s.background=0 AND s.origin='user-channel'";

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(crate::context::bounded(line, 160))
}

/// One agent the lead works with in a conversation, as the channel draws its thread: a name,
/// whatever seat it last held, and what waits on the user in it (`docs/team-channel-design.md`).
#[derive(Debug, Clone, Serialize)]
pub struct Member {
    pub thread_id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub seat_id: String,
    pub role: String,
    pub read_only: bool,
    pub state: String,
    pub live: bool,
    pub agent: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub doing: Option<String>,
    pub reported: bool,
    pub title: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub seats: i64,
    pub replies: i64,
    /// Seconds, as the mailbox keeps them.
    pub last_reply_at: Option<i64>,
    pub workspace_state: Option<String>,
    pub trial_state: Option<String>,
    /// What waits on the user: `asking`, `mention`, `worktree` or `trial`.
    pub needs: Option<String>,
    /// The lead above it (none: a report of the lead in the user's tree) and the role it was
    /// hired in (`docs/org-design.md`).
    pub manager: Option<String>,
    pub org_role: Option<String>,
    /// What the lead called the piece of work it is on, or did last, where that is not its
    /// own name: a member keeps its name and takes one piece after another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// No longer of the team: its work is done and others are free (`BENCH`). Its thread and
    /// what it said stay, and it comes back when work is given to it again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
}

/// One line of a member's thread.
#[derive(Debug, Clone, Serialize)]
pub struct MemberLine {
    pub at: i64,
    pub who: String,
    /// `task` (the lead's assignment), `post`, `report` or `work`.
    pub kind: String,
    pub text: String,
}

/// A post or reply that mentions the user and has not been seen.
#[derive(Debug, Clone, Serialize)]
pub struct Mention {
    pub message_id: i64,
    pub thread_id: String,
    pub project_id: String,
    pub thread_title: String,
    pub project: String,
    pub who: String,
    pub member: Option<String>,
    pub parent: Option<i64>,
    pub text: String,
    /// Seconds, as the mailbox keeps them.
    pub at: i64,
}

/// A seat still working, across threads: the sidebar's child rows and the Activity screen.
#[derive(Debug, Clone, Serialize)]
pub struct LiveSeat {
    pub seat_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub turn: String,
    pub ordinal: i64,
    pub role: String,
    pub lead: bool,
    pub read_only: bool,
    pub title: Option<String>,
    pub background: bool,
    pub state: String,
    pub started_at: i64,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub doing: Option<String>,
    pub usage: Option<serde_json::Value>,
    pub provider: Option<String>,
}

/// An agent a seat's own CLI is running inside one of its tool calls — Claude Code's `Task`
/// — while it runs: the row under the seat's row in the sidebar, and the branch under it in
/// the console's listing. It is a tool call in `items` (`data.tool_name`), and the calls the
/// inner agent makes are the items that name it as `data.parent`.
#[derive(Debug, Clone, Serialize)]
pub struct LiveTask {
    pub item_id: i64,
    pub thread_id: String,
    pub project_id: String,
    pub turn: String,
    /// The seat whose agent runs it.
    pub seat_id: String,
    pub role: String,
    /// The tool call's own id.
    pub key: Option<String>,
    /// What the agent was asked to do, as the Task's title says.
    pub title: Option<String>,
    pub started_at: i64,
    /// Calls made inside it so far.
    pub calls: i64,
    /// The call it is making right now, if one is open.
    pub doing: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRow {
    pub turn: String,
    pub path: String,
    pub change: String,
    pub added: i64,
    pub removed: i64,
    pub latest_patch: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    pub thread: ThreadRow,
    pub running_turn: Option<String>,
    /// `threads.level`: what a client's level picker shows as chosen.
    pub level: Option<String>,
    pub items: Vec<ItemRow>,
    pub seats: Vec<SeatRow>,
    pub files: Vec<FileRow>,
}

/// A conversation as the window holds it. With `base`, `thread.items` are only the rows that
/// changed since that point of the `changes` feed, and `count` is how many there are now: a
/// holder that ends with another number missed a deletion and reads the whole again.
#[derive(Debug, Clone, Serialize)]
pub struct Update {
    #[serde(flatten)]
    pub thread: Thread,
    pub cursor: i64,
    pub base: Option<i64>,
    pub count: i64,
    /// The ordinal of the first turn given, where the conversation was read from there
    /// (`Span`), and whether turns before it hold anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<i64>,
    /// Where the first turn given is itself given from a row on (`Span::from_seq`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_seq: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub earlier: bool,
}

/// The part of a conversation a reader asks for, in whole turns: from the turn with ordinal
/// `from` on, only turns before `before`, and with `tail` as few of the newest of those turns
/// as hold that many rows. A conversation of forty thousand rows took 1.3 s to read and was
/// 48 MB to hand to the window, each time it was opened (the user's store, 2026-12-31).
///
/// A turn is cut only where it is far larger than what is asked for: one turn of the user's
/// store held nineteen thousand rows. `from_seq` is then the first row given of the turn
/// `from`, and `before_seq` the row of the turn `before` that what is read ends ahead of.
#[derive(Debug, Clone, Copy, Default)]
pub struct Span {
    pub from: Option<i64>,
    pub before: Option<i64>,
    pub tail: Option<usize>,
    pub from_seq: Option<i64>,
    pub before_seq: Option<i64>,
}

/// The rows of a span, over `v_timeline`: `?3` and `?4` are `from` and `before`, `?5` and `?6`
/// the rows they are cut at.
const IN_SPAN: &str =
    "(?3 IS NULL OR turn_ordinal>?3 OR (turn_ordinal=?3 AND (?5 IS NULL OR seq>=?5)))
   AND (?4 IS NULL OR turn_ordinal<?4 OR (turn_ordinal=?4 AND ?6 IS NOT NULL AND seq<?6))";

/// The rows of a conversation (`?1`) that anything since `?2` in the feed may have changed.
const CHANGED_ITEMS: &str = "
  SELECT CAST(row AS INTEGER) FROM changes WHERE id>?2 AND thread_id=?1 AND tbl='items'
  UNION SELECT p.item_id FROM changes c JOIN patches p ON p.id=CAST(c.row AS INTEGER)
    WHERE c.id>?2 AND c.thread_id=?1 AND c.tbl='patches'
  UNION SELECT i.id FROM items i LEFT JOIN attempts a ON a.id=i.attempt_id
    WHERE i.thread_id=?1 AND (
      i.attempt_id IN (SELECT row FROM changes WHERE id>?2 AND thread_id=?1 AND tbl='attempts')
      OR COALESCE(a.seat_id,i.seat_id) IN
        (SELECT row FROM changes WHERE id>?2 AND thread_id=?1 AND tbl='seats')
      OR i.turn_id IN (SELECT row FROM changes WHERE id>?2 AND thread_id=?1 AND tbl='turns'))";

/// One connection, shared by everything in this process that writes the store.
///
/// A connection per writer looked cheaper and was not: SQLite serializes writers to a
/// database anyway, so the connections contend; `busy_timeout` then *sleeps*, and on an async
/// task that stops every agent the task is driving. Closing one is worse — `sqlite3_close` of
/// a WAL connection takes the VFS's shared-memory mutex, so opening and closing them from
/// several tasks at once deadlocked the seats of one collaboration against each other.
///
/// One connection behind a mutex has none of that: writes are short and local, and nothing is
/// ever opened or closed while agents are running.
pub type Shared = std::sync::Arc<std::sync::Mutex<Activity>>;

/// A project folder's branch, its GitHub repository and whether the folder is gone. The sidebar
/// asks this of every project on every change, and two `git` processes each held the store for
/// 140 ms, so an answer stands while `HEAD` and `config` are the files they were, for a minute
/// at most (what else `git` reads, such as the user's own configuration, is not looked at).
///
/// **The store is never held for a folder that does not answer**: `git` is asked on a thread of
/// its own and waited for `CHECKOUT_WAIT`; past that the last answer is given, and the folder is
/// asked behind the listing, one look at a time, until it answers in time again. macOS made
/// every open on an external disk wait twenty seconds for a permission nobody was there to
/// give, every listing took minutes with the store held, and a phone saw the desktop offline.
type Checkout = (Option<String>, Option<String>, bool);

const CHECKOUT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
const CHECKOUT_AGAIN: std::time::Duration = std::time::Duration::from_secs(5);

fn checkout(root: &str) -> Checkout {
    type Stamp = [Option<std::time::SystemTime>; 2];
    #[derive(Default)]
    struct Known {
        stamp: Stamp,
        at: Option<std::time::Instant>,
        answer: Checkout,
        slow: bool,
        asking: bool,
    }
    static KNOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Known>>> =
        std::sync::LazyLock::new(Default::default);
    fn lock() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, Known>> {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn stamp_of(root: &str) -> (Stamp, bool) {
        let git = Path::new(root).join(".git");
        let stamp = ["HEAD", "config"]
            .map(|name| git.join(name).metadata().and_then(|m| m.modified()).ok());
        // A linked worktree's `.git` is a file, and a reftable repository's HEAD never changes.
        let told = stamp.iter().all(Option::is_some) && !git.join("reftable").exists();
        (stamp, told)
    }
    fn stands(known: &Known, stamp: &Stamp, told: bool) -> bool {
        // Where no file tells, a folder that is no repository among them, `git` ran at every
        // change.
        let good = if told { 60 } else { 10 };
        known.stamp == *stamp
            && known
                .at
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(good))
    }
    let slow = {
        let mut known = lock();
        let known = known.entry(root.to_owned()).or_default();
        if known.asking || (known.slow && known.at.is_some_and(|at| at.elapsed() < CHECKOUT_AGAIN))
        {
            return known.answer.clone();
        }
        known.slow
    };
    // A folder that answers is looked at here, which costs two `stat`s; one that did not is
    // not touched by the thread that holds the store.
    let ahead = (!slow).then(|| stamp_of(root));
    if let Some((stamp, told)) = &ahead
        && let Some(known) = lock().get(root)
        && stands(known, stamp, *told)
    {
        return known.answer.clone();
    }
    lock().entry(root.to_owned()).or_default().asking = true;
    let (done, answered) = std::sync::mpsc::channel();
    let asked = root.to_owned();
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        let (stamp, told) = ahead.unwrap_or_else(|| stamp_of(&asked));
        let standing = lock()
            .get(&asked)
            .filter(|known| stands(known, &stamp, told))
            .map(|known| known.answer.clone());
        let answer = standing.unwrap_or_else(|| {
            (
                checkout_branch(&asked),
                checkout_github(&asked),
                !Path::new(&asked).is_dir(),
            )
        });
        let mut known = lock();
        let known = known.entry(asked).or_default();
        known.stamp = stamp;
        known.at = Some(std::time::Instant::now());
        known.answer = answer.clone();
        known.slow = began.elapsed() > CHECKOUT_WAIT;
        known.asking = false;
        let _ = done.send(answer);
    });
    if slow {
        return lock()
            .get(root)
            .map(|k| k.answer.clone())
            .unwrap_or_default();
    }
    match answered.recv_timeout(CHECKOUT_WAIT) {
        Ok(answer) => answer,
        Err(_) => {
            let mut known = lock();
            let known = known.entry(root.to_owned()).or_default();
            // Still at it: the listings after this one do not wait for it either.
            known.slow = known.asking || known.slow;
            if known.at.is_none() {
                known.at = Some(std::time::Instant::now());
            }
            known.answer.clone()
        }
    }
}

/// The branch a project's own checkout is on now, as `git` says it; none when the folder is
/// gone or HEAD is detached.
fn checkout_branch(root: &str) -> Option<String> {
    Path::new(root)
        .is_dir()
        .then(|| crate::context::git(Path::new(root), &["rev-parse", "--abbrev-ref", "HEAD"]))
        .flatten()
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty() && b != "HEAD")
}

/// `owner/name` of the GitHub repository the folder's remote names, if it names one.
fn checkout_github(root: &str) -> Option<String> {
    Path::new(root)
        .is_dir()
        .then(|| crate::github::repository(Path::new(root)))
        .flatten()
        .map(|repo| repo.slug())
}

pub fn share(activity: Activity) -> Shared {
    std::sync::Arc::new(std::sync::Mutex::new(activity))
}

/// A run that is one agent doing one thing: a thread, a turn already claimed, and the seat
/// that fills it. Free rather than a method because a `SeatRef` carries the store it writes
/// through, and a method would hand out a handle to itself.
#[allow(clippy::too_many_arguments)]
pub fn start_turn(
    store: &Shared,
    root: &Path,
    salt: &str,
    repository_id: &str,
    origin: Origin,
    task: &str,
    attachments: &[crate::types::Attachment],
    overrides: &crate::types::Overrides,
    permission: &str,
    role: &str,
) -> Result<(SeatRef, String)> {
    let activity = store.lock().expect("activity store");
    let (thread, turn, host) = activity.start_thread(
        root,
        salt,
        repository_id,
        origin,
        task,
        attachments,
        overrides,
        permission,
        "solo",
    )?;
    let seat = activity.create_seat(&turn, 0, role, true, false, None, None)?;
    Ok((
        SeatRef {
            thread,
            turn,
            seat,
            store: store.clone(),
        },
        host,
    ))
}

/// Where a run writes its rows, and what it writes through. The caller decides the shape of a
/// turn — one seat or several, phases, a collaboration — and hands the scheduler the one place
/// it is filling; the scheduler only ever adds attempts under it.
#[derive(Clone)]
pub struct SeatRef {
    pub thread: String,
    pub turn: String,
    pub seat: String,
    pub store: Shared,
}
impl std::fmt::Debug for SeatRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeatRef")
            .field("thread", &self.thread)
            .field("turn", &self.turn)
            .field("seat", &self.seat)
            .finish()
    }
}

pub struct Activity {
    connection: Connection,
    retention_days: i64,
    /// The data directory: the media files a thread kept live beside the database.
    data: std::path::PathBuf,
}

impl Activity {
    /// Opens (and creates) the store. `secure_delete` is on for every connection, so a
    /// deleted thread's text is overwritten rather than left in free pages.
    pub fn open(data: &Path, retention_days: i64) -> Result<Self> {
        std::fs::create_dir_all(data)?;
        let path = data.join("activity.sqlite3");
        let connection = Connection::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.set_prepared_statement_cache_capacity(KEPT);
        crate::storage::setup(
            &connection,
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON;",
        )?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= USER_VERSION,
            "the activity database is newer than this Orochi version"
        );
        if version < USER_VERSION {
            crate::storage::setup(
                &connection,
                &format!(
                    "BEGIN IMMEDIATE; {SCHEMA} {TRIGGERS}
                     PRAGMA application_id={APPLICATION_ID};
                     PRAGMA user_version={USER_VERSION}; COMMIT;"
                ),
            )?;
        }
        added(&connection)?;
        // A table added after a store reached its version is created here, on every writer open:
        // the schema above runs only when the version is behind, and a store without this table
        // makes the sidebar fail to read.
        connection.execute_batch(HOLDS)?;
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender,id);
                 -- A list of members counted every message ever sent, once per member.
                 CREATE INDEX IF NOT EXISTS messages_thread ON messages(thread_id,id);",
        )?;
        // What an agent is doing now is asked for every seat at every change. Without this each
        // seat read every item ever kept: a team took 1.6 s, on the window's drawing thread.
        connection.execute_batch(
            // `items_launches` and `items_actions` are named by the host's own queries (`INDEXED BY`): the planner takes
            // the conversation's index instead and reads all of it, ten times a second.
            "CREATE INDEX IF NOT EXISTS items_attempt ON items(attempt_id, kind, status, id);
             -- v_timeline counts patches once per item, including every mobile refresh.
             CREATE INDEX IF NOT EXISTS patches_item ON patches(item_id);
             CREATE INDEX IF NOT EXISTS items_launches ON items(thread_id)
               WHERE kind='project_launch';
             CREATE INDEX IF NOT EXISTS items_actions ON items(thread_id)
               WHERE kind='brain_action';
             -- What runs under a tool call: `v_live_tasks` asks it of every call under way, and
             -- read every item of every agent at work, 143 ms with 300 of them.
             CREATE INDEX IF NOT EXISTS items_parent ON items(attempt_id, json_extract(data,'$.parent'))
               WHERE json_extract(data,'$.parent') IS NOT NULL;
             CREATE INDEX IF NOT EXISTS items_stage ON items(seat_id, id) WHERE kind='stage';
             -- The board titles a request by the message that asked it, at every change.
             CREATE INDEX IF NOT EXISTS items_said ON items(turn_id, id) WHERE kind='user_message';
             CREATE INDEX IF NOT EXISTS seats_member ON seats(member) WHERE member IS NOT NULL;",
        )?;
        repair_checked_seats(&connection)?;
        repair_merges(&connection)?;
        // Threads an agent named after Orochi's own preamble before that was refused: named
        // again from the message that opened them.
        repair_titles(&connection)?;
        VIEWS.ensure(&connection)?;
        let activity = Self {
            connection,
            retention_days,
            data: data.to_path_buf(),
        };
        activity.prune()?;
        activity.christen_all()?;
        Ok(activity)
    }

    /// A second connection to a store that is already set up: the writers inside one run —
    /// a seat's recorder, a collaboration participant — each need their own, and a SQLite
    /// connection is cheap. `open` is not: its schema step takes a write transaction and
    /// retries a busy one by **sleeping**, which on an async task stops every agent that task
    /// is driving. Attach does neither, so the seats of one turn cannot stall each other.
    pub fn attach(data: &Path, retention_days: i64) -> Result<Self> {
        let path = data.join("activity.sqlite3");
        ensure!(path.exists(), "no activity database at {}", path.display());
        let connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.set_prepared_statement_cache_capacity(KEPT);
        connection.execute_batch("PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON;")?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= USER_VERSION,
            "the activity database is newer than this Orochi version (v{version} against v{USER_VERSION})"
        );
        ensure!(
            version == USER_VERSION,
            "the activity database has not been set up by this Orochi version yet"
        );
        Ok(Self {
            connection,
            retention_days,
            data: data.to_path_buf(),
        })
    }

    /// A reader's connection: never writes, and never migrates. `query_only` is what makes
    /// that true of the *connection* rather than of the caller's good intentions. The file is
    /// opened read-write at the OS level on purpose — a `mode=ro` open of a WAL database
    /// fails when `-shm` / `-wal` are not there yet.
    pub fn open_read_only(data: &Path) -> Result<Connection> {
        let path = data.join("activity.sqlite3");
        ensure!(path.exists(), "no activity database at {}", path.display());
        let connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.set_prepared_statement_cache_capacity(KEPT);
        let id: i64 = connection.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        ensure!(
            id == APPLICATION_ID,
            "{} is not an Orochi activity database",
            path.display()
        );
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= USER_VERSION,
            "the activity database is newer than this Orochi version"
        );
        connection.execute_batch("PRAGMA query_only=ON;")?;
        Ok(connection)
    }

    /// Drops threads past the retention window (pinned ones are exempt) and the change feed's
    /// old rows. `0` keeps everything until it is deleted by hand.
    pub fn prune(&self) -> Result<()> {
        self.connection.run(
            "DELETE FROM changes WHERE at < ?1 AND id < (SELECT COALESCE(max(id),0)-10000 FROM changes)",
            [millis() - 3_600_000],
        )?;
        if self.retention_days <= 0 {
            return Ok(());
        }
        let cutoff = millis() - self.retention_days * 86_400_000;
        self.connection.run(
            "DELETE FROM threads WHERE pinned=0 AND updated_at < ?1",
            [cutoff],
        )?;
        self.sweep_media();
        Ok(())
    }

    /// The media files of threads that no longer exist, whichever way they went: deleted by
    /// hand, by retention, or cascaded with their project.
    fn sweep_media(&self) {
        if let Ok(live) = self.all_threads() {
            crate::media::sweep(&self.data, &live);
        }
    }

    /// A thread's media in the order it appeared, as `v_media` reads them: what `orochi threads
    /// media` lists and the desktop's gallery draws.
    pub fn media(&self, thread: &str) -> Result<Vec<MediaRow>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT seq, turn_id, created_at, sha, mime, bytes, name, kind, kept
             FROM v_media WHERE thread_id=?1 ORDER BY seq",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(MediaRow {
                seq: r.get(0)?,
                turn_id: r.get(1)?,
                created_at: r.get(2)?,
                sha: r.get(3)?,
                mime: r.get(4)?,
                bytes: r.get::<_, i64>(5)? as u64,
                name: r.get(6)?,
                kind: r.get(7)?,
                kept: r.get::<_, i64>(8)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    pub fn thread_cwd(&self, thread: &str) -> Option<String> {
        self.connection
            .one("SELECT cwd FROM threads WHERE id=?1", [thread], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
    }

    /// Indexes a kept file and holds the thread to its cap, oldest first. A row is never
    /// removed with its file: `kept = 0` is how the timeline says "no longer kept".
    pub fn keep_media(&self, thread: &str, kept: &crate::media::Kept) -> Result<()> {
        index_media(&self.connection, &self.data, thread, kept)
    }

    /// Everything about a thread, including its text. Used by `orochi threads delete` and by
    /// the app's delete; `secure_delete` makes it a real deletion.
    pub fn delete_thread(&self, id: &str) -> Result<bool> {
        let deleted = self
            .connection
            .run("DELETE FROM threads WHERE id=?1", [id])?
            == 1;
        self.sweep_media();
        Ok(deleted)
    }

    /// Where every thread works and every project's root: what `reclaim` needs to tell what a
    /// deleted thread left on disk from what a live one still uses.
    pub fn places(&self) -> Result<Places> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id, cwd FROM threads")?;
        let threads = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut statement = self
            .connection
            .prepare_cached("SELECT DISTINCT root FROM projects")?;
        let roots = statement
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Places { threads, roots })
    }

    /// Every thread there is, archived and in hidden projects included: what `delete --all`
    /// and the window's "delete every conversation" go through.
    pub fn all_threads(&self) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare_cached("SELECT id FROM threads")?;
        let ids = statement.query_map([], |r| r.get(0))?;
        ids.map(|id| Ok(id?)).collect()
    }

    /// A pinned thread heads its project's list and outlives the retention window.
    pub fn pin_thread(&self, id: &str, pinned: bool) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE threads SET pinned=?2 WHERE id=?1",
            params![id, i64::from(pinned)],
        )? == 1)
    }

    /// An archived thread leaves the sidebar and is no longer what `--continue` picks up; its
    /// rows stay, so it still reads back and can be brought back.
    pub fn archive_thread(&self, id: &str, archived: bool) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE threads SET archived_at=?2 WHERE id=?1",
            params![id, archived.then(millis)],
        )? == 1)
    }

    /// The user's own name for a project. Empty is refused rather than written: a section
    /// with no heading cannot be found by eye, which is what the name is for.
    pub fn rename_project(&self, id: &str, name: &str) -> Result<bool> {
        let name = crate::context::bounded(name.trim(), 120);
        ensure!(!name.is_empty(), "a project needs a name");
        Ok(self
            .connection
            .run("UPDATE projects SET name=?2 WHERE id=?1", params![id, name])?
            == 1)
    }

    /// A pinned project heads the sidebar.
    pub fn pin_project(&self, id: &str, pinned: bool) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE projects SET pinned=?2 WHERE id=?1",
            params![id, i64::from(pinned)],
        )? == 1)
    }

    /// A hidden project leaves the sidebar and the folder picker, conversations intact, until
    /// something works in it again (`project` clears it).
    pub fn hide_project(&self, id: &str, hidden: bool) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE projects SET hidden_at=?2 WHERE id=?1",
            params![id, hidden.then(millis)],
        )? == 1)
    }

    /// A project and every conversation under it (R4: delete means gone). What is outside
    /// this store goes through `reclaim::forget_project`; the folder on disk stays.
    pub fn delete_project(&self, id: &str) -> Result<bool> {
        let deleted = self
            .connection
            .run("DELETE FROM projects WHERE id=?1", [id])?
            == 1;
        self.sweep_media();
        Ok(deleted)
    }

    /// The telemetry runs of attempts deleted since they were last taken.
    pub fn gone_runs(&self) -> Result<Vec<String>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT run_id FROM gone_runs")?;
        let runs = statement
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(runs)
    }

    /// Those runs are gone from telemetry too, so they need not be remembered.
    pub fn runs_taken(&self, runs: &[String]) -> Result<()> {
        for run in runs {
            self.connection
                .run("DELETE FROM gone_runs WHERE run_id=?1", [run])?;
        }
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Hands the connection to the mailbox, which owns the room's tables in this same file.
    pub fn into_connection(self) -> Connection {
        self.connection
    }

    /// The sidebar: projects by name, pinned first, each with its threads newest first. The
    /// ordering is the one a client renders and is decided here rather than in the client, so
    /// `orochi threads` and the app agree about what the list looks like. A hidden project is
    /// not in it, archived or not: `all_threads` is the list of everything.
    pub fn sidebar(&self, limit: usize, archived: bool) -> Result<Vec<ProjectRow>> {
        self.listing(limit, archived, false)
    }

    /// The sidebar's rows, with or without the projects the user hid: a thread in a hidden
    /// project is still a thread, and reads back by its id.
    pub(crate) fn listing(
        &self,
        limit: usize,
        archived: bool,
        hidden: bool,
    ) -> Result<Vec<ProjectRow>> {
        let mut projects: Vec<ProjectRow> = Vec::new();
        for (id, name, root, pinned, collapsed, thread) in self.rows(None, archived, hidden)? {
            let project = match projects.iter_mut().find(|p| p.id == id) {
                Some(project) => project,
                None => {
                    let (branch, github, missing) = checkout(&root);
                    projects.push(ProjectRow {
                        id,
                        name,
                        missing,
                        branch,
                        github,
                        root,
                        pinned,
                        collapsed,
                        threads: vec![],
                    });
                    projects.last_mut().expect("just pushed")
                }
            };
            if project.threads.len() < limit {
                project.threads.push(thread);
            }
        }
        // A project with every thread archived or deleted keeps its place, so the list of
        // projects is stable between visits.
        let mut statement = self.connection.prepare_cached(
            "SELECT id, name, root, pinned, collapsed FROM projects WHERE ?1 OR hidden_at IS NULL",
        )?;
        let empty = statement.query_map(params![hidden], |r| {
            let root: String = r.get(2)?;
            let (branch, github, missing) = checkout(&root);
            Ok(ProjectRow {
                id: r.get(0)?,
                name: r.get(1)?,
                missing,
                branch,
                github,
                root,
                pinned: r.get::<_, i64>(3)? != 0,
                collapsed: r.get::<_, i64>(4)? != 0,
                threads: vec![],
            })
        })?;
        for project in empty {
            let project = project?;
            if !projects.iter().any(|p| p.id == project.id) {
                projects.push(project);
            }
        }
        projects.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(projects)
    }

    /// The conversations, each with its project (id, name, root, pinned, collapsed), in the
    /// sidebar's order; with `only`, that one, and nothing asked about any project's folder.
    #[allow(clippy::type_complexity)]
    fn rows(
        &self,
        only: Option<&str>,
        archived: bool,
        hidden: bool,
    ) -> Result<Vec<(String, String, String, bool, bool, ThreadRow)>> {
        self.reap_hosts()?;
        self.rows_as_they_are(only, archived, hidden)
    }

    #[allow(clippy::type_complexity)]
    fn rows_as_they_are(
        &self,
        only: Option<&str>,
        archived: bool,
        hidden: bool,
    ) -> Result<Vec<(String, String, String, bool, bool, ThreadRow)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, project, project_id, project_root, project_pinned, project_collapsed,
                    title, cwd, branch, origin, worktree, pinned, archived_at, updated_at,
                    running, queued, asking, seats, last_state, last_item, last_seen_item,
                    host_kind, host_pid, host_start, doing, background, running_since, overrides,
                    lead_route,
                    (SELECT wake FROM holds WHERE holds.thread_id = v_sidebar.id) AS held_until,
                    (SELECT seen_at FROM ui_state WHERE ui_state.thread_id = v_sidebar.id) AS seen_at,
                    EXISTS (SELECT 1 FROM work_notices w WHERE w.kind='completed' AND w.target=(
                        SELECT id FROM turns WHERE thread_id=v_sidebar.id AND brain_check=0
                        ORDER BY ordinal DESC LIMIT 1)),
                    COALESCE((SELECT count FROM v_notified_threads WHERE thread_id=v_sidebar.id), 0),
                    (SELECT created_at FROM holds WHERE holds.thread_id = v_sidebar.id),
                    (SELECT due FROM follows WHERE follows.thread_id = v_sidebar.id)
             FROM v_sidebar WHERE (?1 OR archived_at IS NULL)
               AND (?2 OR project_id IN (SELECT id FROM projects WHERE hidden_at IS NULL))
               AND (?3 IS NULL OR id=?3)
             ORDER BY project_pinned DESC, project_sort, pinned DESC, updated_at DESC",
        )?;
        let rows = statement.query_map(params![archived, hidden, only], |r| {
            let running: i64 = r.get(14)?;
            let queued: i64 = r.get(15)?;
            let asking: i64 = r.get(16)?;
            let last_state: Option<String> = r.get(18)?;
            let last_item: Option<i64> = r.get(19)?;
            let last_seen: i64 = r.get(20)?;
            let host: Option<String> = r.get(21)?;
            let pid: Option<i64> = r.get(22)?;
            let start: Option<i64> = r.get(23)?;
            let background: i64 = r.get(25)?;
            let held_until: Option<i64> = r.get(29)?;
            // A wait the agent asked for is hours away and is not work about to go on.
            let carrying = r
                .get::<_, Option<i64>>(34)?
                .is_some_and(|due| due - millis() / 1000 <= CARRYING_SECS);
            let route = r.get::<_, Option<String>>(28)?.and_then(|route| {
                route
                    .split_once('\u{1f}')
                    .map(|(a, p)| (a.to_owned(), p.to_owned()))
            });
            // The one judgement SQL cannot make: a turn still `running` under a process that
            // is gone was interrupted, not working.
            let alive = match (pid, start) {
                (Some(pid), Some(start)) => crate::process::owner_alive(pid, start),
                _ => false,
            };
            let status = if asking > 0 {
                "needs_you"
            } else if running > 0 && alive {
                "working"
            } else if held_until.is_some() {
                // A request waiting for an agent's limit to lift; it resumes by itself then.
                "held"
            } else if queued > 0 || (carrying && !(background > 0 && alive)) {
                // "failed" over a turn Orochi is already taking up again read as a stop.
                "queued"
            } else if background > 0 && alive {
                "background"
            } else if running > 0 || last_state.as_deref() == Some("interrupted") {
                "interrupted"
            } else if last_state.as_deref() == Some("failed") {
                "failed"
            } else if last_item.unwrap_or(0) > last_seen {
                "unread"
            } else {
                "idle"
            };
            Ok((
                r.get::<_, String>(2)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)? != 0,
                ThreadRow {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    project_id: r.get(2)?,
                    project_root: r.get(3)?,
                    title: r.get(6)?,
                    cwd: r.get(7)?,
                    branch: r.get(8)?,
                    origin: r.get(9)?,
                    worktree: r.get::<_, i64>(10)? != 0,
                    pinned: r.get::<_, i64>(11)? != 0,
                    archived: r.get::<_, Option<i64>>(12)?.is_some(),
                    updated_at: r.get(13)?,
                    status,
                    seats: r.get(17)?,
                    asking,
                    unread: (last_item.unwrap_or(0) - last_seen).max(0),
                    seen_at: r.get(30)?,
                    work_completion_notice: r.get(31)?,
                    unread_notifications: r.get(32)?,
                    terminal: host.as_deref() == Some("terminal") && alive,
                    carrying: carrying && asking == 0 && !(running > 0 && alive),
                    doing: r.get::<_, Option<String>>(24)?.filter(|_| alive),
                    background: if alive { background } else { 0 },
                    running_since: r.get::<_, Option<i64>>(26)?.filter(|_| alive),
                    overrides: r
                        .get::<_, Option<String>>(27)?
                        .and_then(|o| serde_json::from_str(&o).ok())
                        .unwrap_or_default(),
                    agent: route.as_ref().map(|(agent, _)| agent.clone()),
                    provider: route.map(|(_, provider)| provider),
                    held_until,
                    held_since: r.get(33)?,
                    agents: vec![],
                    names: Default::default(),
                },
            ))
        })?;
        let mut agents = self.agents_by_thread()?;
        let mut names = self.names_by_thread()?;
        let mut found = Vec::new();
        for row in rows {
            let (id, name, root, pinned, collapsed, mut thread) = row?;
            thread.agents = agents.remove(&thread.id).unwrap_or_default();
            thread.names = names.remove(&thread.id).unwrap_or_default();
            // A seat under a host that is gone is not working, whatever its row says.
            if thread.running_since.is_none() && thread.background == 0 {
                for agent in &mut thread.agents {
                    agent.live = 0;
                }
            }
            found.push((id, name, root, pinned, collapsed, thread));
        }
        Ok(found)
    }

    /// Which agents each conversation has had, from the latest attempt of every seat.
    fn agents_by_thread(&self) -> Result<std::collections::BTreeMap<String, Vec<AgentUse>>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT tn.thread_id, s.role, a.agent, a.provider, a.model, count(*),
                    sum(s.ended_at IS NULL), max(s.lead), max(s.background), max(s.started_at),
                    max(s.manager), max(CASE WHEN s.lead THEN s.started_at END),
                    sum(s.lead AND s.ended_at IS NULL), max(NOT s.lead), max(s.org_role),
                    max(EXISTS (SELECT 1 FROM workspaces w WHERE w.thread_id=tn.thread_id
                      AND lower(w.name)=lower(s.role) AND w.state='open'))
             FROM seats s
             JOIN turns tn ON tn.id=s.turn_id
             JOIN attempts a ON a.seat_id=s.id
               AND a.n=(SELECT max(a2.n) FROM attempts a2 WHERE a2.seat_id=s.id)
             GROUP BY tn.thread_id, s.role, a.agent, a.provider, a.model
             ORDER BY tn.thread_id, max(s.lead) DESC, min(s.started_at)",
        )?;
        let mut by_thread: std::collections::BTreeMap<String, Vec<(AgentUse, bool)>> =
            Default::default();
        for row in statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                AgentUse {
                    role: r.get(1)?,
                    agent: r.get(2)?,
                    provider: r.get(3)?,
                    model: r.get(4)?,
                    seats: r.get(5)?,
                    live: r.get(6)?,
                    lead: r.get::<_, i64>(7)? != 0,
                    background: r.get::<_, i64>(8)? != 0,
                    last_at: r.get(9)?,
                    manager: r.get(10)?,
                    org_role: r.get(14)?,
                    led_at: r.get(11)?,
                    led_live: r.get(12)?,
                    beside: r.get::<_, i64>(13)? != 0,
                    left: false,
                },
                r.get::<_, i64>(15)? != 0,
            ))
        })? {
            let (thread, used, owed) = row?;
            by_thread.entry(thread).or_default().push((used, owed));
        }
        Ok(by_thread
            .into_iter()
            .map(|(thread, rows)| {
                // A member that ran on several models is several rows and one person.
                let mut people: Vec<(String, bool, i64)> = vec![];
                for (m, owed) in rows.iter().filter(|(m, _)| !m.lead) {
                    let name = m.role.to_lowercase();
                    let busy = m.live > 0 || *owed;
                    match people.iter_mut().find(|(known, ..)| *known == name) {
                        Some(person) => {
                            person.1 |= busy;
                            person.2 = person.2.max(m.last_at);
                        }
                        None => people.push((name, busy, m.last_at)),
                    }
                }
                let idle = people
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, busy, _))| !busy)
                    .map(|(index, (.., at))| (index, *at))
                    .collect();
                let gone: Vec<&str> = rolled_off(idle)
                    .into_iter()
                    .map(|index| people[index].0.as_str())
                    .collect();
                let rows = rows
                    .into_iter()
                    .map(|(mut m, _)| {
                        m.left = !m.lead && gone.contains(&m.role.to_lowercase().as_str());
                        m
                    })
                    .collect();
                (thread, rows)
            })
            .collect())
    }

    /// The thread an id names, whole or as much of it as `orochi threads` prints. A prefix
    /// that fits more than one names none of them: answering with either would be a guess.
    pub fn resolve_thread(&self, id: &str) -> Result<Option<String>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id FROM threads WHERE id=?1 OR id LIKE ?1 || '%' LIMIT 2")?;
        let mut found: Vec<String> = statement
            .query_map(params![id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(exact) = found.iter().position(|candidate| candidate == id) {
            return Ok(Some(found.swap_remove(exact)));
        }
        Ok(match found.len() {
            1 => found.pop(),
            _ => None,
        })
    }

    /// Everything one thread's screens need, in one read.
    pub fn thread(&self, id: &str) -> Result<Option<Thread>> {
        self.reap_hosts()?;
        self.thread_rows(id, None, Span::default())
    }

    /// The conversation, or where the feed still reaches back to `since`, what changed in it.
    pub fn thread_since(&self, id: &str, since: Option<i64>) -> Result<Option<Update>> {
        self.thread_span(id, since, Span::default())
    }

    /// The turn a span begins at, the row it is cut at there, and whether anything lies
    /// before it.
    fn span_start(&self, id: &str, span: Span) -> Result<(Option<i64>, Option<i64>, bool)> {
        let Some(tail) = span.tail else {
            return Ok((span.from, span.from_seq, span.from.is_some()));
        };
        let turns: Vec<(i64, usize)> = self
            .connection
            .prepare_cached(&format!(
                "SELECT turn_ordinal, count(*) FROM v_timeline WHERE thread_id=?1 AND ?2 IS NULL
                   AND {IN_SPAN} GROUP BY turn_ordinal ORDER BY turn_ordinal DESC"
            ))?
            .query_map(
                params![
                    id,
                    None::<i64>,
                    span.from,
                    span.before,
                    span.from_seq,
                    span.before_seq
                ],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        let (mut held, mut start) = (0usize, None);
        for (turn, rows) in turns {
            if held >= tail {
                return Ok((start, None, true));
            }
            // Whole, it would be more than twice what was asked for: its newest rows.
            if held + rows > tail * 2 {
                let seq: i64 = self.connection.one(
                    &format!(
                        "SELECT seq FROM v_timeline WHERE thread_id=?1 AND turn_ordinal=?2
                           AND {IN_SPAN} ORDER BY seq DESC LIMIT 1 OFFSET ?7"
                    ),
                    params![
                        id,
                        turn,
                        span.from,
                        span.before,
                        span.from_seq,
                        span.before_seq,
                        (tail - held - 1) as i64
                    ],
                    |r| r.get(0),
                )?;
                return Ok((Some(turn), Some(seq), true));
            }
            start = Some(turn);
            held += rows;
        }
        // Everything asked for fits: nothing is cut off at this end.
        Ok((span.from, span.from_seq, span.from.is_some()))
    }

    /// `thread_since` for a part of the conversation. A holder of a part names its first turn
    /// in `span.from` at every later reading, so `count` is of that part.
    pub fn thread_span(&self, id: &str, since: Option<i64>, span: Span) -> Result<Option<Update>> {
        // Before the transaction: it writes, and what is only read here is rolled back.
        self.reap_hosts()?;
        // One look at the store, so the rows are the ones the cursor stands for.
        let tx = self.connection.unchecked_transaction()?;
        let (first, cursor): (i64, i64) = tx.one(
            "SELECT COALESCE(min(id),0), COALESCE(max(id),0) FROM changes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let base = since.filter(|since| (first - 1..=cursor).contains(since));
        let (from, from_seq, earlier) = self.span_start(id, span)?;
        let part = Span {
            from,
            from_seq,
            tail: None,
            ..span
        };
        let Some(thread) = self.thread_rows(id, base, part)? else {
            return Ok(None);
        };
        let count = match base {
            None => thread.items.len() as i64,
            Some(_) => tx.one(
                &format!(
                    "SELECT count(*) FROM v_timeline WHERE thread_id=?1 AND ?2 IS NULL AND {IN_SPAN}"
                ),
                params![
                    id,
                    None::<i64>,
                    from,
                    span.before,
                    from_seq,
                    span.before_seq
                ],
                |r| r.get(0),
            )?,
        };
        Ok(Some(Update {
            thread,
            cursor,
            base,
            count,
            from,
            from_seq,
            earlier,
        }))
    }

    fn thread_rows(&self, id: &str, since: Option<i64>, span: Span) -> Result<Option<Thread>> {
        let Some(thread) = self
            .rows_as_they_are(Some(id), true, true)?
            .into_iter()
            .map(|(.., thread)| thread)
            .next()
        else {
            return Ok(None);
        };
        let items = self
            .connection
            .prepare_cached(&format!(
                "SELECT seq, turn_id, turn_ordinal, lane, role, agent, model, kind, status,
                        text, data, truncated, patches, created_at,
                        (SELECT a.outcome FROM attempts a WHERE a.id=attempt_id), turn_origin,
                        provider, key, member, seat_id,
                        CASE WHEN kind='agent_message' AND seq >
                             (SELECT channel_after FROM seats WHERE id=v_timeline.seat_id)
                        THEN NULL ELSE COALESCE((SELECT reply_root FROM seats WHERE id=v_timeline.seat_id),
                             (SELECT reply_root FROM turns WHERE id=v_timeline.turn_id)) END
                 FROM v_timeline WHERE thread_id=?1 {} AND {IN_SPAN}
                 ORDER BY seq",
                match since {
                    Some(_) => format!("AND seq IN ({CHANGED_ITEMS})"),
                    None => "AND ?2 IS NULL".into(),
                }
            ))?
            .query_map(
                params![
                    id,
                    since,
                    span.from,
                    span.before,
                    span.from_seq,
                    span.before_seq
                ],
                |r| {
                Ok(ItemRow {
                    seq: r.get(0)?,
                    turn: r.get(1)?,
                    turn_ordinal: r.get(2)?,
                    lane: r.get(3)?,
                    role: r.get(4)?,
                    agent: r.get(5)?,
                    model: r.get(6)?,
                    kind: r.get(7)?,
                    status: r.get(8)?,
                    text: r.get(9)?,
                    data: r
                        .get::<_, Option<String>>(10)?
                        .and_then(|d| serde_json::from_str(&d).ok()),
                    truncated: r.get::<_, i64>(11)? != 0,
                    patches: r.get(12)?,
                    at: r.get(13)?,
                    failed: matches!(
                        r.get::<_, Option<String>>(14)?.as_deref(),
                        Some("failure" | "cancelled")
                    ),
                    turn_origin: r.get(15)?,
                    provider: r.get(16)?,
                    key: r.get(17)?,
                    member: r.get(18)?,
                    seat_id: r.get(19)?,
                    reply_root: r.get(20)?,
                    clipped: None,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let seats = self
            .connection
            .prepare_cached(
                "SELECT seat_id, turn_id, ordinal, role, lead, read_only, phase, state,
                        agent, model, reasoning, outcome, peer, peer_status, doing,
                        title, background, reported, seat_origin, member
                 FROM v_roster WHERE thread_id=?1 ORDER BY turn_id, ordinal",
            )?
            .query_map([id], |r| {
                Ok(SeatRow {
                    seat_id: r.get(0)?,
                    turn: r.get(1)?,
                    ordinal: r.get(2)?,
                    role: r.get(3)?,
                    lead: r.get::<_, i64>(4)? != 0,
                    read_only: r.get::<_, i64>(5)? != 0,
                    phase: r.get(6)?,
                    state: r.get(7)?,
                    agent: r.get(8)?,
                    model: r.get(9)?,
                    reasoning: r.get(10)?,
                    outcome: r.get(11)?,
                    peer: r.get(12)?,
                    peer_status: r.get(13)?,
                    doing: r.get(14)?,
                    title: r.get(15)?,
                    background: r.get::<_, i64>(16)? != 0,
                    reported: r.get::<_, i64>(17)? != 0,
                    origin: r.get(18)?,
                    member: r.get(19)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let files = self
            .connection
            .prepare_cached(
                "SELECT turn_id, path, change, added, removed, latest_patch
                 FROM v_turn_files WHERE thread_id=?1 ORDER BY turn_id, path",
            )?
            .query_map([id], |r| {
                Ok(FileRow {
                    turn: r.get(0)?,
                    path: r.get(1)?,
                    change: r.get(2)?,
                    added: r.get(3)?,
                    removed: r.get(4)?,
                    latest_patch: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let running_turn = self.connection.one(
            "SELECT id FROM turns WHERE thread_id=?1 AND state='running' ORDER BY ordinal LIMIT 1",
            [id],
            |row| row.get(0),
        ).optional()?;
        let level = self.level(id)?;
        Ok(Some(Thread {
            thread,
            running_turn,
            level,
            items,
            seats,
            files,
        }))
    }

    /// One stored patch, for a review pane.
    pub fn patch_text(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .connection
            .one("SELECT patch FROM patches WHERE id=?1", [id], |r| r.get(0))
            .optional()?)
    }

    /// The repository a thread belongs to, by the identity the mailbox already uses for a
    /// room (the git common dir), so every worktree of one repository lands in one section of
    /// the sidebar and in one room. Created on first sight, including from a terminal run:
    /// the sidebar is a map of the work, not a list of what the app happened to start.
    pub fn project(&self, id: &str, root: &Path) -> Result<()> {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        // Working in a hidden project is what brings it back: there is no list of hidden ones.
        self.connection.run(
            "INSERT INTO projects (id, root, name, created_at) VALUES (?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET root=excluded.root, hidden_at=NULL",
            params![id, root.display().to_string(), name, millis()],
        )?;
        Ok(())
    }

    /// The project a working directory belongs to, created if it is new. Identified the way
    /// the mailbox identifies a room — the git repository all its worktrees share — so a run
    /// started from a terminal and a thread started in the app land in one section of the
    /// sidebar and one room, and `root` is the main worktree rather than whichever worktree
    /// happened to be first.
    /// Every project the user has not hidden, as `(id, root, name)`: the id is the mailbox
    /// channel, so a project is addressed as its room is.
    pub fn projects(&self) -> Result<Vec<(String, String, String)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, root, name FROM projects WHERE hidden_at IS NULL ORDER BY created_at",
        )?;
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn project_for(&self, root: &Path, salt: &str) -> Result<String> {
        let id = crate::mailbox::channel(root, salt);
        let main = crate::context::git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .map(|out| std::path::PathBuf::from(out.trim()))
        .and_then(|git| git.parent().map(Path::to_path_buf))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| root.to_path_buf());
        self.project(&id, &main)?;
        Ok(id)
    }

    /// A run that is not a conversation — `orochi run`, a `serve` session, a collaboration —
    /// is still a thread of one turn, because that is what a client renders. The turn is
    /// opened already claimed by this process; its seats are the caller's to add.
    #[allow(clippy::too_many_arguments)]
    pub fn start_thread(
        &self,
        root: &Path,
        salt: &str,
        repository_id: &str,
        origin: Origin,
        task: &str,
        attachments: &[crate::types::Attachment],
        overrides: &crate::types::Overrides,
        permission: &str,
        shape: &str,
    ) -> Result<(String, String, String)> {
        let project = self.project_for(root, salt)?;
        let branch = crate::context::git(root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty() && b != "HEAD");
        let thread = self.create_thread(
            &project,
            root,
            branch.as_deref(),
            repository_id,
            origin,
            overrides,
            permission,
        )?;
        let host = self.register_host(Some(&thread), "terminal")?;
        let turn = self.queue_turn(&thread, task, attachments, shape, "stdin")?;
        ensure!(self.claim_turn(&turn, &host)?, "the turn was already taken");
        self.turn_shape(&turn, Some(shape), None)?;
        Ok((thread, turn, host))
    }

    /// What a finished turn leaves behind for a reader: the seat closed, the turn in its final
    /// state, and the host released.
    pub fn end_turn(&self, seat: &SeatRef, host: &str, state: TurnState) -> Result<()> {
        self.seat_state(
            &seat.seat,
            match state {
                TurnState::Completed => SeatState::Done,
                TurnState::Interrupted => SeatState::Cancelled,
                _ => SeatState::Failed,
            },
        )?;
        self.turn_state(&seat.turn, state)?;
        self.unregister_host(host)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_thread(
        &self,
        project_id: &str,
        cwd: &Path,
        branch: Option<&str>,
        repository_id: &str,
        origin: Origin,
        overrides: &crate::types::Overrides,
        permission: &str,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let at = millis();
        self.connection.run(
            "INSERT INTO threads (id, project_id, cwd, branch, repository_id, origin, overrides,
                permission, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)",
            params![
                id,
                project_id,
                cwd.display().to_string(),
                branch,
                repository_id,
                origin.key(),
                serde_json::to_string(overrides)?,
                permission,
                at
            ],
        )?;
        Ok(id)
    }

    fn touch(&self, thread: &str) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET updated_at=?2 WHERE id=?1",
            params![thread, millis()],
        )?;
        Ok(())
    }

    /// Names a thread. The user's own name for it wins and is never replaced; an agent may
    /// offer one through ACP `session_info_update`, which replaces only a name Orochi derived.
    /// No call of Orochi's own is ever made to write one (R6).
    pub fn title(&self, thread: &str, title: &str, from_user: bool) -> Result<()> {
        // An agent names its session after the prompt it was sent, and Orochi opens that prompt
        // with its own instructions: such a title names Orochi's preamble, not the work.
        if !from_user
            && ORCHESTRATION
                .iter()
                .any(|lead| title.trim_start().starts_with(lead))
        {
            return Ok(());
        }
        let title = if from_user {
            crate::context::bounded(title.trim(), 120)
        } else {
            derive_title(title)
        };
        self.connection.run(
            "UPDATE threads SET title=?2, titled=?3, updated_at=?4
             WHERE id=?1 AND (?3=1 OR titled=0)",
            params![thread, title, i64::from(from_user), millis()],
        )?;
        Ok(())
    }

    /// The opening message names the conversation. Later messages do not: a thread is called
    /// after what it was started to do.
    fn autotitle(&self, thread: &str, text: &str) -> Result<()> {
        let title = derive_title(text);
        self.connection.run(
            "UPDATE threads SET title=?2 WHERE id=?1 AND title=''",
            params![thread, title],
        )?;
        Ok(())
    }

    /// The lead's plan, as `set_plan` wrote it.
    pub fn set_management(&self, thread: &str, management: &str) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET management=?2, updated_at=?3 WHERE id=?1",
            params![thread, management, millis()],
        )?;
        Ok(())
    }
    pub(crate) fn clear_management(&self, thread: &str) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET management=NULL WHERE id=?1 AND management IS NOT NULL",
            [thread],
        )?;
        Ok(())
    }
    /// A side seat is a future owned by the foreground turn. A dropped future cannot
    /// emit its final event. Do not touch background helpers, which can outlive the turn.
    pub fn reconcile_side_seats(&self, thread: &str) -> Result<usize> {
        Ok(self.connection.run(
            "UPDATE seats SET state='cancelled', ended_at=(SELECT ended_at FROM turns WHERE id=seats.turn_id)
             WHERE lead=0 AND background=0 AND ended_at IS NULL
               AND state IN ('choosing','starting','working','asking','checking')
               AND turn_id IN (SELECT id FROM turns WHERE thread_id=?1 AND ended_at IS NOT NULL
                   AND state IN ('completed','interrupted','failed'))",
            [thread],
        )?)
    }

    pub fn management(&self, thread: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one(
                "SELECT management FROM threads WHERE id=?1 AND management IS NOT NULL",
                [thread],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// A merge trial the moment it starts, so its row is dated from then and a client can show
    /// it running; `record_merge` fills the row in when it ends and keeps that date.
    pub fn merge_started(&self, thread: &str, id: &str, workspace: &str, n: usize) -> Result<()> {
        self.connection.run(
            "INSERT OR IGNORE INTO merges (id, thread_id, workspace, n, state, trial, created_at,
                updated_at) VALUES (?1,?2,?3,?4,'running','{}',?5,?5)",
            params![id, thread, workspace, n as i64, millis()],
        )?;
        Ok(())
    }

    /// A merge trial as it stands, written whole each time it changes.
    pub fn record_merge(&self, thread: &str, trial: &crate::merge::Trial) -> Result<()> {
        let state = serde_json::to_value(&trial.state)?;
        self.connection.run(
            "INSERT INTO merges (id, thread_id, workspace, n, state, trial, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?7)
             ON CONFLICT(thread_id, id) DO UPDATE SET state=excluded.state, trial=excluded.trial,
                updated_at=excluded.updated_at",
            params![
                trial.id,
                thread,
                trial.workspace,
                trial.n as i64,
                state.as_str().unwrap_or("unknown"),
                serde_json::to_string(trial)?,
                millis()
            ],
        )?;
        Ok(())
    }
    pub fn merges(&self, thread: &str) -> Result<Vec<crate::merge::Trial>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT trial FROM merges WHERE thread_id=?1 ORDER BY created_at")?;
        let rows = statement.query_map([thread], |r| r.get::<_, String>(0))?;
        let mut trials = vec![];
        for row in rows {
            if let Ok(trial) = serde_json::from_str(&row?) {
                trials.push(trial);
            }
        }
        Ok(trials)
    }

    /// A worktree opened for a helper, as the manifest records it.
    pub fn open_workspace(
        &self,
        thread: &str,
        workspace: &crate::workspaces::Workspace,
        seat: Option<&str>,
    ) -> Result<String> {
        // The review token returned by start_team identifies this exact checkout.
        let id = workspace.id.unwrap_or_else(uuid::Uuid::new_v4).to_string();
        self.connection.run(
            "INSERT INTO workspaces (id, thread_id, name, title, root, base, seat_id, state,
                created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,'open',?8)",
            params![
                id,
                thread,
                workspace.name,
                workspace.title,
                workspace.root.display().to_string(),
                workspace.base,
                seat,
                millis()
            ],
        )?;
        Ok(id)
    }

    /// What became of a worktree, on the thread's open row of that name. False when the
    /// thread has no such worktree open.
    pub fn close_workspace(
        &self,
        thread: &str,
        closed: &crate::workspaces::Closed,
    ) -> Result<bool> {
        let changed = self.connection.run(
            "UPDATE workspaces SET state=?3, closed=?4, closed_at=?5
             WHERE id=(SELECT id FROM workspaces WHERE thread_id=?1 AND name=?2 AND state='open'
                       ORDER BY created_at DESC LIMIT 1)",
            params![
                thread,
                closed.name,
                closed.outcome(),
                serde_json::to_string(closed)?,
                millis()
            ],
        )?;
        Ok(changed > 0)
    }

    /// The same for a worktree known by its path alone: `orochi workspaces prune` closes what
    /// other conversations left behind without knowing their threads.
    pub fn close_workspace_at(
        &self,
        worktree: &Path,
        closed: &crate::workspaces::Closed,
    ) -> Result<bool> {
        if closed.how == "retained" {
            return Ok(false);
        }
        let worktree = worktree.display().to_string();
        let changed = self.connection.run(
            "UPDATE workspaces SET state=?2, closed=?3, closed_at=?4
             WHERE state='open' AND (root=?1 OR root LIKE ?1 || '/%')",
            params![
                worktree,
                closed.outcome(),
                serde_json::to_string(closed)?,
                millis()
            ],
        )?;
        Ok(changed > 0)
    }

    /// The team of a thread: the plan the lead set, every worktree opened in it with its seat
    /// and latest trial, and every merge trial.
    pub fn team(&self, thread: &str) -> Result<Team> {
        let mut team = self.team_board(thread)?;
        team.development = self.development_team(thread)?;
        let json = |text: Option<String>| text.and_then(|t| serde_json::from_str(&t).ok());
        let list = |text: Option<String>| -> Vec<String> {
            json(text)
                .and_then(|v: serde_json::Value| serde_json::from_value(v).ok())
                .unwrap_or_default()
        };
        let workspaces = self
            .connection
            .prepare_cached(
                "SELECT workspace_id, name, title, root, base, state, closed, created_at,
                        closed_at, seat_id, seat_state, agent, model, reasoning, started_at,
                        ended_at, usage, reported, doing, trial_id, trial_state, trials,
                        manager, org_role
                 FROM v_team WHERE thread_id=?1 ORDER BY created_at",
            )?
            .query_map([thread], |r| {
                Ok(WorkspaceRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    title: r.get(2)?,
                    root: r.get(3)?,
                    base: r.get(4)?,
                    state: r.get(5)?,
                    closed: json(r.get(6)?),
                    created_at: r.get(7)?,
                    closed_at: r.get(8)?,
                    seat_id: r.get(9)?,
                    seat_state: r.get(10)?,
                    agent: r.get(11)?,
                    model: r.get(12)?,
                    reasoning: r.get(13)?,
                    started_at: r.get(14)?,
                    ended_at: r.get(15)?,
                    usage: json(r.get(16)?),
                    reported: r.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
                    doing: r.get(18)?,
                    trial: r.get(19)?,
                    trial_state: r.get(20)?,
                    trials: r.get(21)?,
                    manager: r.get(22)?,
                    org_role: r.get(23)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let merges = self
            .connection
            .prepare_cached(
                "SELECT merge_id, workspace, n, state, files, overlap, conflicts, checks, error,
                        created_at, updated_at
                 FROM v_merges WHERE thread_id=?1 ORDER BY created_at",
            )?
            .query_map([thread], |r| {
                Ok(MergeRow {
                    id: r.get(0)?,
                    workspace: r.get(1)?,
                    n: r.get(2)?,
                    state: r.get(3)?,
                    files: list(r.get(4)?),
                    overlap: list(r.get(5)?),
                    conflicts: list(r.get(6)?),
                    checks: json(r.get(7)?)
                        .and_then(|v: serde_json::Value| serde_json::from_value(v).ok())
                        .unwrap_or_default(),
                    error: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        team.workspaces = workspaces;
        team.merges = merges;
        Ok(team)
    }

    pub fn team_board(&self, thread: &str) -> Result<Team> {
        let management = self.management(thread)?;
        let plan = management
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok());
        let steps: Option<crate::chat::manager::Plan> = management
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok());
        let members = self.members(thread)?;
        let board = self.board(thread, steps.as_ref(), &members)?;
        Ok(Team {
            development: None,
            plan,
            board,
            workspaces: vec![],
            merges: vec![],
            members,
        })
    }

    /// What was said in a thread, as (user, agent) pairs per turn, oldest first: what a fresh
    /// session of an agent without `session/load` is told the conversation was.
    pub fn transcript(&self, thread: &str) -> Result<Vec<(String, String)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT i.turn_id, i.kind, i.text FROM items i JOIN turns t ON t.id=i.turn_id
             WHERE i.thread_id=?1
               AND ((t.brain_check=0 AND (i.kind='user_message'
                        OR (i.kind='agent_message' AND i.status='completed'
                         AND NOT EXISTS(SELECT 1 FROM attempts a JOIN seats s ON s.id=a.seat_id
                          WHERE a.id=i.attempt_id AND s.lead=0
                            AND NOT (s.background=0 AND s.origin='user-channel')))))
                    OR i.kind='brain_check_report')
             ORDER BY t.ordinal, i.id",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut turns: Vec<(String, String, String)> = vec![];
        for row in rows {
            let (turn, kind, text) = row?;
            match turns.last_mut() {
                Some(last) if last.0 == turn => {
                    if kind == "user_message" {
                        last.1 = text;
                    } else {
                        last.2 = text;
                    }
                }
                _ => {
                    let (user, agent) = if kind == "user_message" {
                        (text, String::new())
                    } else {
                        (String::new(), text)
                    };
                    turns.push((turn, user, agent));
                }
            }
        }
        Ok(turns
            .into_iter()
            .filter(|(_, user, agent)| !user.is_empty() && !agent.is_empty())
            .map(|(_, user, agent)| (user, agent))
            .collect())
    }

    pub(crate) fn save_follow(&self, thread: &str, due: i64, data: &str) -> Result<()> {
        self.connection.run(
            "INSERT INTO follows (thread_id, due, data) VALUES (?1, ?2, ?3)
             ON CONFLICT(thread_id) DO UPDATE SET due=excluded.due, data=excluded.data",
            params![thread, due, data],
        )?;
        Ok(())
    }

    pub(crate) fn follow(&self, thread: &str) -> Result<Option<(i64, String)>> {
        Ok(self
            .connection
            .one(
                "SELECT due, data FROM follows WHERE thread_id=?1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn drop_follow(&self, thread: &str) -> Result<()> {
        self.connection
            .run("DELETE FROM follows WHERE thread_id=?1", [thread])?;
        Ok(())
    }

    /// The conversations whose work is to be taken up again by themselves, with when: what the
    /// keeper starts a host for where none is left.
    pub(crate) fn resuming(&self) -> Result<Vec<(String, i64)>> {
        Ok(self
            .connection
            .prepare_cached(
                "SELECT thread_id, due FROM follows UNION ALL
                 SELECT h.thread_id, h.wake FROM holds h JOIN threads t ON t.id=h.thread_id
                 WHERE t.origin='desktop'",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a turn of `thread` is still to run or running.
    pub(crate) fn unfinished(&self, thread: &str) -> Result<bool> {
        Ok(self.connection.one(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state IN ('queued','running'))",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// Something Orochi Brain needs of the person, in the conversation's channel, where it
    /// counts as a mention of them until they have read it.
    pub(crate) fn brain_asks(&self, thread: &str, text: &str) -> Result<()> {
        self.connection.run(
            "INSERT INTO messages (project_id, thread_id, sender, sender_name, recipient,
                recipient_name, via, body, sent_at, mentions, broadcast)
             SELECT project_id, id, 'orochi', 'Orochi Brain', '', 'you', 'mailbox', ?2, ?3,
                '[\"you\"]', 0 FROM threads WHERE id=?1",
            params![thread, format!("@you {text}"), crate::types::now()],
        )?;
        Ok(())
    }

    /// The agents' own questions still open in `thread` for at least `secs`: (prompt, turn,
    /// request). Never a tool call to approve, and never one of a routine's.
    pub(crate) fn unanswered(
        &self,
        thread: &str,
        secs: i64,
    ) -> Result<Vec<(String, String, String)>> {
        Ok(self
            .connection
            .prepare_cached(
                "SELECT p.id, p.turn_id, p.request FROM prompts p JOIN turns t ON t.id=p.turn_id
                 WHERE p.thread_id=?1 AND p.answer IS NULL AND p.kind='permission'
                   AND p.attempt_id IS NOT NULL AND p.expires_at IS NULL AND p.created_at<=?2
                   AND t.origin IS NOT 'routine' AND t.source<>'acp'
                   AND json_extract(p.request,'$.orochi.question')=1",
            )?
            .query_map(params![thread, millis() - secs * 1000], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Holds a request for `thread` until `wake` (unix seconds), replacing any hold it had.
    pub fn set_hold(&self, thread: &str, wake: i64, request: &str) -> Result<()> {
        self.save_hold(thread, wake, request).map(|_| ())
    }

    pub(crate) fn save_hold(&self, thread: &str, wake: i64, request: &str) -> Result<i64> {
        Ok(self.connection.one(
            "INSERT INTO holds (thread_id, wake, request, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(thread_id) DO UPDATE SET wake=excluded.wake, request=excluded.request,
                created_at=max(holds.created_at+1, excluded.created_at) RETURNING created_at",
            params![thread, wake, request, millis()],
            |row| row.get(0),
        )?)
    }

    /// Polling for cancellation should never load a request or its attachments.
    pub(crate) fn hold_since(&self, thread: &str) -> Result<Option<i64>> {
        Ok(self
            .connection
            .one(
                "SELECT created_at FROM holds WHERE thread_id=?1",
                [thread],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The request `thread` holds, with the unix second it resumes at, if it holds one.
    pub fn held(&self, thread: &str) -> Result<Option<(i64, String)>> {
        Ok(self.saved_hold(thread)?.map(|(wake, raw, _)| (wake, raw)))
    }

    pub(crate) fn saved_hold(&self, thread: &str) -> Result<Option<(i64, String, i64)>> {
        Ok(self
            .connection
            .one(
                "SELECT wake, request, created_at FROM holds WHERE thread_id=?1",
                [thread],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }

    /// Older holds had no ID. Only the last turn with matching input can own
    /// such a request. Never resurrect a completed or externally owned turn.
    pub(crate) fn held_owner(
        &self,
        thread: &str,
        turn: Option<&str>,
        text: &str,
    ) -> Result<(String, Option<String>, bool)> {
        let legacy_input = turn.is_none().then(|| bounded_tail(text, MAX_TEXT).0);
        self.connection.one(
            "SELECT t.id, t.origin, EXISTS (
                SELECT 1 FROM seats s WHERE s.turn_id=t.id AND s.lead=1 AND s.read_only=1
             ) FROM turns t
             WHERE t.thread_id=?1 AND t.source!='acp' AND t.state IN ('failed','interrupted')
               AND t.id=COALESCE(?2, (SELECT id FROM turns WHERE thread_id=?1 ORDER BY ordinal DESC LIMIT 1))
               AND (?2 IS NOT NULL OR EXISTS (
                   SELECT 1 FROM items i WHERE i.turn_id=t.id AND i.kind='user_message' AND i.text=?3
               ))",
            params![thread, turn, legacy_input],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        ).context("the original request is no longer waiting in this conversation")
    }

    /// Keep the same routine, permissions and client-visible turn. A withdrawn
    /// or already finished turn may never be revived by an old saved request.
    pub(crate) fn resume_held_turn(
        &self,
        thread: &str,
        turn: Option<&str>,
        host: Option<&str>,
        since: Option<i64>,
    ) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        if let Some(since) = since
            && tx.run(
                "DELETE FROM holds WHERE thread_id=?1 AND created_at=?2",
                params![thread, since],
            )? == 0
        {
            return Ok(false);
        }
        let resumed = match turn {
            Some(turn) => {
                tx.run(
                    "UPDATE turns SET state='running', host_id=?3, ended_at=NULL
                     WHERE id=?2 AND thread_id=?1 AND source!='acp' AND state IN ('failed','interrupted')
                       AND NOT EXISTS(SELECT 1 FROM stop_requests WHERE turn_id=?2)",
                    params![thread, turn, host],
                )? == 1
            }
            None => true,
        };
        tx.commit()?;
        Ok(resumed)
    }

    /// Race a wake in one write transaction. A stale button must never become a
    /// free-standing interrupt that could hit an entirely different request.
    pub fn cancel_hold(&self, thread: &str, since: Option<i64>) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let cancelled = self.cancel_hold_in_transaction(thread, since)?;
        tx.commit()?;
        Ok(cancelled)
    }

    fn cancel_hold_in_transaction(&self, thread: &str, since: Option<i64>) -> Result<bool> {
        let tx = &self.connection;
        let turn: Option<Option<String>> = tx.one(
            "DELETE FROM holds WHERE thread_id=?1 AND (?2 IS NULL OR created_at=?2)
             RETURNING CASE WHEN json_valid(request) THEN CAST(json_extract(request, '$.checkpoint.turn') AS TEXT) END",
            params![thread, since], |row| row.get(0)
        ).optional()?;
        let Some(turn) = turn else { return Ok(false) };
        if let Some(turn) = turn {
            tx.run(
                "UPDATE turns SET state='interrupted', ended_at=?3
                 WHERE id=?1 AND thread_id=?2 AND state IN ('running','failed')",
                params![turn, thread, millis()],
            )?;
            // A deliberate cancellation should not generate an incident
            // notification. Account for any work already performed.
            tx.run(
                "UPDATE firings SET settled=1, tokens=?2 WHERE turn_id=?1 AND settled=0
                 AND EXISTS(SELECT 1 FROM turns WHERE id=?1 AND thread_id=?3 AND state='interrupted')",
                params![turn, self.turn_tokens(&turn)?, thread],
            )?;
        }
        tx.run(
            "UPDATE threads SET updated_at=?2 WHERE id=?1",
            params![thread, millis()],
        )?;
        Ok(true)
    }

    /// Gives up the request `thread` holds, if it holds one.
    pub fn clear_hold(&self, thread: &str) -> Result<()> {
        self.connection
            .run("DELETE FROM holds WHERE thread_id=?1", [thread])?;
        Ok(())
    }

    /// Recent user requests, including turns interrupted before an agent answered.
    pub fn recent_user_requests(&self, thread: &str) -> Result<Vec<(String, String)>> {
        let mut query = self.connection.prepare_cached(
            "SELECT i.turn_id, i.text FROM items i JOIN turns t ON t.id=i.turn_id
             WHERE i.thread_id=?1 AND i.kind='user_message' AND t.origin IS NULL
               AND i.id=(SELECT min(u.id) FROM items u WHERE u.turn_id=t.id AND u.kind='user_message')
             ORDER BY t.ordinal DESC LIMIT 20",
        )?;
        let rows = query.query_map([thread], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn user_corrections(&self, turn: &str) -> Result<String> {
        let mut query = self.connection.prepare_cached(
            "SELECT text FROM items WHERE turn_id=?1 AND kind='note' AND key='user_correction'
             ORDER BY id DESC LIMIT 64",
        )?;
        let mut entries = query
            .query_map([turn], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        entries.reverse();
        let text = entries.join("\n");
        let start = text.ceil_char_boundary(text.len().saturating_sub(16_384));
        Ok(text[start..].to_owned())
    }

    pub fn set_continuation(&self, thread: &str, continuation: Option<&str>) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET continuation=?2, updated_at=?3 WHERE id=?1",
            params![thread, continuation, millis()],
        )?;
        Ok(())
    }

    /// Sending a message is inserting a queued turn and its `user_message` in one
    /// transaction: a turn is never visible without the text that asked for it.
    pub fn queue_turn(
        &self,
        thread: &str,
        text: &str,
        attachments: &[crate::types::Attachment],
        steps: &str,
        source: &str,
    ) -> Result<String> {
        // Copied before the transaction: a large picture must not hold up every other writer.
        let files = self.sent_files(thread, attachments);
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let id = self.queue_turn_in_transaction(thread, text, &files, steps, source)?;
        tx.commit()?;
        Ok(id)
    }

    /// What a turn records of the files sent with it, each kept where a client draws it from.
    pub(crate) fn sent_files(
        &self,
        thread: &str,
        attachments: &[crate::types::Attachment],
    ) -> Vec<serde_json::Value> {
        attachments
            .iter()
            .map(|a| {
                let mut file = serde_json::json!({
                    "name": a.name, "path": a.path.display().to_string(),
                    "bytes": a.bytes, "image": a.image,
                });
                // What a client draws it from; a file that cannot be kept is still sent.
                if let Ok(Some(kept)) =
                    crate::media::keep_sent(&self.data, thread, &a.path, &a.name)
                {
                    file["sha"] = kept.sha.into();
                    file["mime"] = kept.mime.into();
                    file["kind"] = serde_json::json!(kept.kind);
                }
                file
            })
            .collect()
    }

    /// Queues a turn inside the transaction of a caller creating its conversation.
    pub(crate) fn queue_turn_in_transaction(
        &self,
        thread: &str,
        text: &str,
        files: &[serde_json::Value],
        steps: &str,
        source: &str,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let at = millis();
        let ordinal: i64 = self.connection.one(
            "SELECT COALESCE(max(ordinal),0)+1 FROM turns WHERE thread_id=?1",
            [thread],
            |r| r.get(0),
        )?;
        self.connection.run(
            "INSERT INTO turns (id, thread_id, ordinal, state, source, steps, created_at)
             VALUES (?1,?2,?3,'queued',?4,?5,?6)",
            params![id, thread, ordinal, source, steps, at],
        )?;
        let (text, truncated) = bounded_tail(text, MAX_TEXT);
        self.connection.run(
            "INSERT INTO items (thread_id, turn_id, kind, text, data, truncated, created_at, updated_at)
             VALUES (?1,?2,'user_message',?3,?4,?5,?6,?6)",
            params![
                thread,
                id,
                text,
                (!files.is_empty())
                    .then(|| serde_json::json!({ "attachments": files }).to_string()),
                i64::from(truncated),
                at
            ],
        )?;
        self.connection.run(
            "UPDATE threads SET updated_at=?2 WHERE id=?1",
            params![thread, at],
        )?;
        self.autotitle(thread, text.as_str())?;
        Ok(id)
    }

    /// Takes a queued turn. The row count decides who won, so two hosts racing for one thread
    /// cannot both run it.
    pub fn claim_turn(&self, turn: &str, host: &str) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE turns SET state='running', host_id=?2, started_at=?3
             WHERE id=?1 AND state='queued'",
            params![turn, host, millis()],
        )? == 1)
    }

    /// A queued message that was said into the turn already running instead: the row goes,
    /// with its text, which the running turn now holds as an item of its own.
    pub fn absorb_queued(&self, turn: &str) -> Result<()> {
        // A host has claimed the row by the time the console holds the message; nothing has
        // run under it while it has no seat.
        self.connection.run(
            "DELETE FROM turns WHERE id=?1 AND state IN ('queued','running')
               AND NOT EXISTS (SELECT 1 FROM seats WHERE turn_id=?1)",
            [turn],
        )?;
        Ok(())
    }

    pub fn turn_state(&self, turn: &str, state: TurnState) -> Result<()> {
        self.write_turn_state(turn, state)?;
        if state == TurnState::Completed {
            crate::notify::work::wake_remembered(&self.data);
        }
        Ok(())
    }

    fn write_turn_state(&self, turn: &str, state: TurnState) -> Result<()> {
        let done = !matches!(state, TurnState::Queued | TurnState::Running);
        // An interrupt can win just after the host saved a hold and before
        // it writes the attempt's failure. Preserve the person's cancellation.
        self.connection.run(
            "UPDATE turns SET state=?2, ended_at=CASE WHEN ?3 THEN ?4 ELSE ended_at END
             WHERE id=?1 AND NOT (state='interrupted' AND ?2='failed')",
            params![turn, state.key(), done, millis()],
        )?;
        Ok(())
    }

    /// What the turn became. Neither field is overwritten once set: a phase split is decided
    /// before the first phase runs, and each phase would otherwise report itself as the shape
    /// of the whole turn.
    pub fn turn_shape(
        &self,
        turn: &str,
        shape: Option<&str>,
        descriptor: Option<&str>,
    ) -> Result<()> {
        self.connection.run(
            "UPDATE turns SET shape=COALESCE(shape, ?2), descriptor=COALESCE(descriptor, ?3)
             WHERE id=?1",
            params![turn, shape, descriptor],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_seat(
        &self,
        turn: &str,
        ordinal: usize,
        role: &str,
        lead: bool,
        read_only: bool,
        phase: Option<&str>,
        workspace: Option<&Path>,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.connection.run(
            "INSERT INTO seats (id, turn_id, ordinal, role, lead, read_only, phase, workspace,
                state, started_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'choosing',?9)",
            params![
                id,
                turn,
                ordinal as i64,
                role,
                i64::from(lead),
                i64::from(read_only),
                phase,
                workspace.map(|w| w.display().to_string()),
                millis()
            ],
        )?;
        if lead {
            self.christen_seat(&id)?;
        }
        Ok(id)
    }

    /// Which step of a collaboration a seat belongs to, and which wave and part of the work
    /// graph it is running.
    pub fn seat_work(
        &self,
        seat: &str,
        stage: usize,
        wave: Option<usize>,
        part: Option<&str>,
    ) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET stage=?2, wave=?3, part_id=?4 WHERE id=?1",
            params![seat, stage as i64, wave.map(|w| w as i64), part],
        )?;
        Ok(())
    }

    pub fn seat_state(&self, seat: &str, state: SeatState) -> Result<()> {
        let done = matches!(
            state,
            SeatState::Done | SeatState::Failed | SeatState::Cancelled
        );
        self.connection.run(
            "UPDATE seats SET state=?2, ended_at=CASE WHEN ?3 THEN ?4 ELSE ended_at END WHERE id=?1",
            params![seat, state.key(), done, millis()],
        )?;
        Ok(())
    }

    /// What a seat is for and whether it outlives its turn.
    pub fn seat_details(
        &self,
        seat: &str,
        title: Option<&str>,
        background: bool,
        origin: &str,
    ) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET title=?2, background=?3, origin=?4 WHERE id=?1",
            params![seat, title, i64::from(background), origin],
        )?;
        Ok(())
    }

    /// What a background seat handed back, bounded by the caller.
    pub fn seat_result(&self, seat: &str, result: &str) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET result=?2 WHERE id=?1",
            params![seat, result],
        )?;
        Ok(())
    }

    /// The route the user pinned for a thread; what its host starts from next time.
    pub fn set_overrides(&self, thread: &str, overrides: &crate::types::Overrides) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET overrides=?2 WHERE id=?1",
            params![thread, serde_json::to_string(overrides)?],
        )?;
        Ok(())
    }

    /// Pins the next route and hands the same change to an already running host.
    pub fn set_route(&self, thread: &str, route: Option<&str>) -> Result<()> {
        let mut overrides = crate::types::Overrides::default();
        if let Some(route) = route {
            let mut words = route.split_whitespace();
            let (agent, model) = match words.next().unwrap_or("").split_once('/') {
                Some((agent, model)) => (agent.to_owned(), Some(model.to_owned())),
                None => (
                    route.split_whitespace().next().unwrap_or("").to_owned(),
                    None,
                ),
            };
            anyhow::ensure!(!agent.is_empty(), "a route names an agent");
            overrides.agent = Some(agent);
            overrides.model = model.filter(|m| !m.is_empty());
            overrides.reasoning = words.next().map(str::to_owned);
        }
        self.set_overrides(thread, &overrides)?;
        self.control(thread, "reroute", Some(route.unwrap_or("auto")))
    }

    /// How far the conversation takes each request: what a client chose, or what its console last
    /// set. The host reads it and moves its session there (`chat::host`).
    pub fn set_level(&self, thread: &str, level: crate::types::Level) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET level=?2 WHERE id=?1 AND level IS NOT ?2",
            params![thread, level.key()],
        )?;
        Ok(())
    }

    pub fn level(&self, thread: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one("SELECT level FROM threads WHERE id=?1", [thread], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten())
    }

    /// Marks a turn Orochi wrote rather than someone typed.
    pub fn turn_origin(&self, turn: &str, origin: &str) -> Result<()> {
        self.connection.run(
            "UPDATE turns SET origin=?2 WHERE id=?1",
            params![turn, origin],
        )?;
        Ok(())
    }

    /// Agent requests expire after a day. Keep the assigned scope with the work instead.
    pub fn seat_paths(&self, seat: &str, paths: &[String]) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET assigned_paths=?2 WHERE id=?1",
            params![seat, serde_json::to_string(paths)?],
        )?;
        Ok(())
    }

    /// The helpers of a conversation whose last piece of work has ended, those that have done
    /// `area` before first and then the one that ended last: (name, read-only, the lead above
    /// it, the role it was hired in, what it did last, whether `area` was its own before).
    #[allow(clippy::type_complexity)]
    pub fn idle_members(
        &self,
        thread: &str,
        area: &str,
    ) -> Result<
        Vec<(
            String,
            bool,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
        )>,
    > {
        self.idle_members_for_paths(thread, area, &[])
    }

    /// A scope match selects a familiar person, but only a matching area may
    /// continue a session or reopen an existing workspace.
    #[allow(clippy::type_complexity)]
    pub fn idle_members_for_paths(
        &self,
        thread: &str,
        area: &str,
        paths: &[String],
    ) -> Result<
        Vec<(
            String,
            bool,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
        )>,
    > {
        let mut statement = self.connection.prepare_cached(
            "SELECT s.member, s.read_only, s.manager, s.org_role, s.title,
                    EXISTS (SELECT 1 FROM seats d JOIN turns dt ON dt.id=d.turn_id
                      WHERE dt.thread_id=?1 AND d.member=s.member
                        AND lower(COALESCE(d.area, d.member))=lower(?2)) AS did
             FROM seats s JOIN turns t ON t.id=s.turn_id
             WHERE t.thread_id=?1 AND s.member IS NOT NULL AND s.background=1 AND s.origin='lead'
               AND s.ended_at IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM seats n JOIN turns nt ON nt.id=n.turn_id
                 WHERE nt.thread_id=?1 AND n.member=s.member
                   AND (n.started_at, n.ordinal) > (s.started_at, s.ordinal))
             ORDER BY did DESC,
               CASE WHEN ?3 <> '[]' THEN (
                 SELECT max(CASE WHEN old.value=new.value THEN 2
                   WHEN instr(old.value || '/', new.value || '/')=1
                     OR instr(new.value || '/', old.value || '/')=1 THEN 1 END)
                 FROM seats d JOIN turns dt ON dt.id=d.turn_id,
                   json_each(d.assigned_paths) old, json_each(?3) new
                 WHERE dt.thread_id=?1 AND d.member=s.member AND d.state='done'
                   AND d.read_only=s.read_only AND d.manager IS s.manager AND d.org_role IS s.org_role
               ) END DESC, s.ended_at DESC, s.ordinal DESC",
        )?;
        let rows =
            statement.query_map(params![thread, area, serde_json::to_string(paths)?], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The seat a member last did `area` in, and the session it left there.
    pub fn area_seat(
        &self,
        thread: &str,
        member: &str,
        area: &str,
    ) -> Result<Option<(String, Option<serde_json::Value>)>> {
        Ok(self
            .connection
            .one(
                "SELECT s.id, s.continuation FROM seats s JOIN turns t ON t.id=s.turn_id
                 WHERE t.thread_id=?1 AND lower(s.member)=lower(?2)
                   AND lower(COALESCE(s.area, s.member))=lower(?3)
                 ORDER BY s.started_at DESC, s.ordinal DESC LIMIT 1",
                params![thread, member, area],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?
                            .and_then(|json| serde_json::from_str(&json).ok()),
                    ))
                },
            )
            .optional()?)
    }

    /// What the lead called the piece of work a seat is for.
    pub fn seat_area(&self, seat: &str, area: &str) -> Result<()> {
        self.connection
            .run("UPDATE seats SET area=?2 WHERE id=?1", params![seat, area])?;
        Ok(())
    }

    /// Seats still working under a live host, oldest first.
    /// The agents the lead works with in a conversation, running ones first.
    pub fn members(&self, thread: &str) -> Result<Vec<Member>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT thread_id, name, seat_id, role, read_only, state, live, agent, provider, model,
                    reasoning, doing, reported, title, started_at, ended_at, seats, replies,
                    last_reply_at, workspace_state, trial_state, needs, manager, org_role,
                    (SELECT NULLIF(a.value,'') FROM ui_state u, json_each(u.member_names) a
                     WHERE u.thread_id=v_members.thread_id AND a.key=lower(v_members.name)),
                    area
             FROM v_members WHERE thread_id=?1 ORDER BY live DESC, started_at",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(Member {
                thread_id: r.get(0)?,
                name: r.get(1)?,
                display_name: r.get(24)?,
                seat_id: r.get(2)?,
                role: r.get(3)?,
                read_only: r.get::<_, i64>(4)? != 0,
                state: r.get(5)?,
                live: r.get::<_, i64>(6)? != 0,
                agent: r.get(7)?,
                provider: r.get(8)?,
                model: r.get(9)?,
                reasoning: r.get(10)?,
                doing: r.get(11)?,
                reported: r.get::<_, i64>(12)? != 0,
                title: r.get(13)?,
                started_at: r.get(14)?,
                ended_at: r.get(15)?,
                seats: r.get(16)?,
                replies: r.get(17)?,
                last_reply_at: r.get(18)?,
                workspace_state: r.get(19)?,
                trial_state: r.get(20)?,
                needs: r.get(21)?,
                manager: r.get(22)?,
                org_role: r.get(23)?,
                area: r.get(25)?,
                left: false,
            })
        })?;
        let mut members: Vec<Member> = rows.collect::<rusqlite::Result<_>>()?;
        let idle = members
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                !m.live
                    && m.needs.is_none()
                    && m.state != "asking"
                    && m.workspace_state.as_deref() != Some("open")
            })
            .map(|(index, m)| (index, m.ended_at.unwrap_or(m.started_at)))
            .collect();
        for index in rolled_off(idle) {
            members[index].left = true;
        }
        // Whoever still has a report of the team above it is drawn with it.
        loop {
            let needed: Vec<String> = members
                .iter()
                .filter(|m| !m.left)
                .filter_map(|m| m.manager.as_ref().map(|name| name.to_lowercase()))
                .collect();
            let Some(kept) = members
                .iter_mut()
                .find(|m| m.left && needed.contains(&m.name.to_lowercase()))
            else {
                break;
            };
            kept.left = false;
        }
        Ok(members)
    }

    /// A name the person can mention, stored against the member's stable conversation key.
    /// An empty value restores the member's original name.
    pub fn rename_member(&self, thread: &str, member: &str, name: &str) -> Result<()> {
        let name = name.trim();
        anyhow::ensure!(
            name.chars().count() <= 32
                && (name.is_empty()
                    || name.chars().next().is_some_and(char::is_alphanumeric)
                        && name.chars().last().is_some_and(char::is_alphanumeric)
                        && name
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))),
            "Use up to 32 letters, numbers, periods, underscores or hyphens, without spaces.",
        );
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let roster = self.members(thread)?;
        let key = roster
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(member))
            .context("No such member in this conversation.")?
            .name
            .to_ascii_lowercase();
        let name = if name.eq_ignore_ascii_case(member) {
            ""
        } else {
            name
        };
        if !name.is_empty() {
            let folded = name.to_lowercase();
            anyhow::ensure!(
                !matches!(
                    folded.as_str(),
                    "lead" | "you" | "all" | "channel" | "everyone"
                ) && !roster.iter().any(|m| !m.name.eq_ignore_ascii_case(member)
                    && (m.name.eq_ignore_ascii_case(name)
                        || m.display_name
                            .as_deref()
                            .is_some_and(|n| n.to_lowercase() == folded)))
                    && self
                        .given_names(thread)?
                        .get(names::LEAD)
                        .is_none_or(|n| n.to_lowercase() != folded),
                "That name is already used in this conversation.",
            );
        }
        tx.run(
            "INSERT INTO ui_state (thread_id, member_names, name_version)
             VALUES (?1,json_object(?2,?3),1)
             ON CONFLICT(thread_id) DO UPDATE SET
                 name_version=1, member_names=json_patch(ui_state.member_names,json_object(?2,?3))",
            params![thread, key, name],
        )?;
        tx.run(
            "INSERT INTO changes(tbl,row,thread_id,at) VALUES ('ui_state',?1,?1,?2)",
            params![thread, millis()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Mentions of the user nobody has seen yet, for one conversation or for all.
    pub fn mentions(&self, thread: Option<&str>) -> Result<Vec<Mention>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT message_id, thread_id, project_id, thread_title, project, who, member, parent,
                    text, at FROM v_mentions WHERE (?1 IS NULL OR thread_id=?1)
             ORDER BY message_id",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(Mention {
                message_id: r.get(0)?,
                thread_id: r.get(1)?,
                project_id: r.get(2)?,
                thread_title: r.get(3)?,
                project: r.get(4)?,
                who: r.get(5)?,
                member: r.get(6)?,
                parent: r.get(7)?,
                text: r.get(8)?,
                at: r.get(9)?,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// The user has read what this conversation's agents said to them up to now.
    pub fn see_mentions(&self, thread: &str) -> Result<()> {
        self.connection.run(
            "INSERT INTO ui_state (thread_id, seen_mention)
             VALUES (?1, COALESCE((SELECT max(id) FROM messages WHERE thread_id=?1), 0))
             ON CONFLICT(thread_id) DO UPDATE SET seen_mention=excluded.seen_mention",
            [thread],
        )?;
        Ok(())
    }

    /// Names a seat as the member it is, and the seat of that member it continues. A member is
    /// a name within one conversation: every seat that ran under it is the same thread.
    pub fn seat_member(&self, seat: &str, member: &str, continues: Option<&str>) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET member=?2, continues=?3 WHERE id=?1",
            params![seat, member, continues],
        )?;
        self.christen_seat(seat)
    }

    /// Where a member sits in the organization: the lead that hired it and the role.
    pub fn seat_org(&self, seat: &str, manager: Option<&str>, role: Option<&str>) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET manager=?2, org_role=?3 WHERE id=?1",
            params![seat, manager, role],
        )?;
        Ok(())
    }

    /// How to resume a member: what its last seat said it ran and the session it left.
    pub fn seat_continuation(&self, seat: &str, continuation: &serde_json::Value) -> Result<()> {
        self.connection.run(
            "UPDATE seats SET continuation=?2 WHERE id=?1",
            params![seat, continuation.to_string()],
        )?;
        Ok(())
    }

    /// What was said in a member's thread and what it reported, oldest first and bounded: all a
    /// continued member has of its earlier work when its agent cannot load the session.
    pub fn member_history(&self, thread: &str, member: &str, chars: usize) -> Result<String> {
        let mut lines: Vec<(i64, String)> = vec![];
        let mut messages = self.connection.prepare_cached(
            "SELECT sent_at, sender_name, body FROM messages
             WHERE thread_id=?1 AND lower(member)=lower(?2) ORDER BY id",
        )?;
        for row in messages.query_map(params![thread, member], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (at, who, body) = row?;
            lines.push((at, format!("{who}: {body}")));
        }
        let mut reports = self.connection.prepare_cached(
            "SELECT s.started_at / 1000, s.result FROM seats s JOIN turns t ON t.id=s.turn_id
             WHERE t.thread_id=?1 AND lower(s.member)=lower(?2) AND s.result IS NOT NULL
             ORDER BY s.started_at",
        )?;
        for row in reports.query_map(params![thread, member], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (at, result) = row?;
            lines.push((at, format!("{member} reported: {result}")));
        }
        lines.sort_by_key(|(at, _)| *at);
        let text: Vec<String> = lines.into_iter().map(|(_, line)| line).collect();
        let joined = text.join("\n");
        // The newest is what a continuation needs most.
        let skip = joined.chars().count().saturating_sub(chars);
        Ok(joined.chars().skip(skip).collect())
    }

    /// Where a conversation runs, when it was made to run somewhere other than its project's
    /// setting.
    pub fn thread_sandbox(&self, thread: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one("SELECT sandbox FROM threads WHERE id=?1", [thread], |r| {
                r.get(0)
            })
            .optional()?
            .flatten())
    }

    pub fn set_thread_sandbox(&self, thread: &str, mode: Option<&str>) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET sandbox=?2 WHERE id=?1",
            params![thread, mode],
        )?;
        Ok(())
    }

    /// The mailbox room a conversation's posts are written to.
    pub fn thread_project(&self, thread: &str) -> Result<String> {
        Ok(self.connection.one(
            "SELECT project_id FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// One member's thread in time order: what was said in it, what the member reported and
    /// what it did, as plain lines — what `orochi threads show --member` prints.
    pub fn member_thread(&self, thread: &str, member: &str) -> Result<Vec<MemberLine>> {
        let mut lines: Vec<MemberLine> = vec![];
        let mut messages = self.connection.prepare_cached(
            "SELECT sent_at * 1000, sender_name, body, via FROM messages
             WHERE thread_id=?1 AND lower(member)=lower(?2) ORDER BY id",
        )?;
        for row in messages.query_map(params![thread, member], |r| {
            Ok(MemberLine {
                at: r.get(0)?,
                who: r.get(1)?,
                text: r.get(2)?,
                kind: match r.get::<_, String>(3)?.as_str() {
                    "handoff" => "task",
                    _ => "post",
                }
                .to_owned(),
            })
        })? {
            lines.push(row?);
        }
        let mut items = self.connection.prepare_cached(
            "SELECT created_at, kind, text, role FROM v_timeline
             WHERE thread_id=?1 AND lower(member)=lower(?2)
               AND kind IN ('agent_message','tool_call') ORDER BY seq",
        )?;
        for row in items.query_map(params![thread, member], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })? {
            let (at, kind, text, role) = row?;
            lines.push(MemberLine {
                at,
                who: role.unwrap_or_else(|| member.to_owned()),
                text,
                kind: if kind == "agent_message" {
                    "report"
                } else {
                    "work"
                }
                .to_owned(),
            });
        }
        lines.sort_by_key(|line| line.at);
        Ok(lines)
    }

    /// Notes the person wrote to a member that was not there to hear them, oldest first: what
    /// continues a finished member (`docs/team-channel-design.md` §5). A reply in a member's
    /// thread is for that member; a post in the channel is for each member it mentions, and is
    /// marked as written in the channel so the member answers there.
    pub fn unheard_notes(&self, thread: &str) -> Result<Vec<(i64, String, String, bool)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, member, body, recipient_name='channel' FROM messages
             WHERE thread_id=?1 AND via='user' AND recipient='-' AND member IS NOT NULL
             UNION
             SELECT m.id, j.value, m.body, 1 FROM messages m, json_each(m.mentions) j
             WHERE m.thread_id=?1 AND m.via='user' AND m.recipient='-' AND m.member IS NULL
               AND m.mentions IS NOT NULL AND j.value NOT IN ('you','channel')
             UNION
             SELECT id, recipient_name, body, 1 FROM messages
             WHERE thread_id=?1 AND via='user' AND recipient='-' AND member IS NULL
               AND recipient_name NOT IN ('channel','you','all')
             UNION
             SELECT m.id, m.recipient_name, m.body, m.member IS NULL
             FROM messages m JOIN peers p ON p.id=m.recipient
             WHERE m.thread_id=?1 AND m.via='user' AND m.sender='user'
               AND m.steering!=2 AND p.left_at IS NOT NULL AND m.id > p.last_read
             ORDER BY 1",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// Whether anything of a conversation is under way: a turn, an agent, a held request or a
    /// question waiting for its answer.
    pub fn occupied(&self, thread: &str) -> Result<bool> {
        let running: bool = self.connection.one(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running')",
            [thread],
            |r| r.get(0),
        )?;
        Ok(running
            || self.hold_since(thread)?.is_some()
            || self.has_open_prompt(thread)?
            || self.live_seats()?.iter().any(|s| s.thread_id == thread))
    }

    /// The newest `limit` things said in a conversation, oldest first, each as `who: text`
    /// on one bounded line: what the person and the agents said, in the channel and in the
    /// members' threads, without the text Orochi wrote to hand results back. What a decision
    /// model reads to tell who an unaddressed message is for.
    pub fn recent_said(&self, thread: &str, limit: usize) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT at, who, text FROM (
               SELECT created_at AS at,
                      CASE WHEN kind='user_message' THEN 'user'
                           WHEN member IS NOT NULL THEN member ELSE 'lead' END AS who, text
               FROM v_timeline
               WHERE thread_id=?1 AND kind IN ('user_message','agent_message')
                 AND (kind='agent_message' OR turn_origin IS NULL)
                 AND (lead=1 OR member IS NOT NULL OR kind='user_message')
               UNION ALL
               SELECT sent_at * 1000, sender_name, body FROM messages
               WHERE thread_id=?1 AND via<>'handoff')
             ORDER BY at DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![thread, limit as i64], |r| {
            Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })?;
        let mut said = vec![];
        for row in rows {
            let (who, text) = row?;
            let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let line: String = line.chars().take(300).collect();
            said.push(format!("{who}: {line}"));
        }
        said.reverse();
        Ok(said)
    }

    /// Ties an item written before its seat's first attempt to that seat.
    pub fn item_seat(&self, item: i64, seat: &str) -> Result<()> {
        self.connection.run(
            "UPDATE items SET seat_id=?2 WHERE id=?1",
            params![item, seat],
        )?;
        Ok(())
    }

    /// Recover reports already delivered to this lead. A replacement gets no other
    /// conversation, private exchanges between peers or background work. Bind both
    /// endpoints to attempts on this turn, not to names or wall-clock timestamps.
    pub(crate) fn reports_for_lead(&self, lead: &SeatRef) -> Result<Vec<(String, String)>> {
        let mut query = self.connection.prepare_cached(
            "SELECT s.role, substr(m.body,1,1500) FROM messages m
             JOIN attempts a ON a.peer_id = m.sender
             JOIN seats s ON s.id = a.seat_id
             WHERE m.thread_id = ?1 AND s.turn_id = ?2 AND s.lead = 0
             AND s.background = 0 AND s.read_only = 1
             AND (m.recipient = '*' OR m.recipient IN
               (SELECT peer_id FROM attempts WHERE seat_id = ?3))
             ORDER BY m.id DESC LIMIT 6",
        )?;
        let mut reports = query
            .query_map(params![lead.thread, lead.turn, lead.seat], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        reports.reverse();
        Ok(reports)
    }

    /// The conversation an agent session belongs to, by the start of its mailbox peer's id.
    pub fn peer_thread(&self, peer: &str) -> Result<Option<String>> {
        ensure!(
            !peer.is_empty() && peer.bytes().all(|b| b.is_ascii_hexdigit()),
            "not the start of a peer's id"
        );
        Ok(self
            .connection
            .one(
                "SELECT t.thread_id FROM attempts a
                 JOIN seats s ON s.id = a.seat_id JOIN turns t ON t.id = s.turn_id
                 WHERE a.peer_id GLOB ?1 || '*' ORDER BY a.started_at DESC LIMIT 1",
                [peer],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The turn a seat sits under, for a member continued between turns.
    pub fn seat_turn(&self, seat: &str) -> Result<String> {
        Ok(self
            .connection
            .one("SELECT turn_id FROM seats WHERE id=?1", [seat], |r| {
                r.get(0)
            })?)
    }

    /// The member that has a turn's main seat, where the turn was given to one instead of the
    /// lead, so that carrying the turn on goes back to it.
    pub fn in_charge(&self, turn: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one(
                &format!(
                    "SELECT s.member FROM seats s WHERE s.turn_id=?1 AND {IN_CHARGE}
                     ORDER BY s.started_at DESC LIMIT 1"
                ),
                [turn],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// What a member was asked for, newest first, and the start of what it last answered.
    pub fn member_work(&self, thread: &str, member: &str, limit: usize) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT s.title, s.result FROM seats s JOIN turns t ON t.id=s.turn_id
             WHERE t.thread_id=?1 AND lower(s.member)=lower(?2)
             ORDER BY s.started_at DESC, s.ordinal DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![thread, member, limit as i64], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })?;
        let mut work = vec![];
        for (index, row) in rows.enumerate() {
            let (title, result) = row?;
            work.extend(title);
            if index == 0 {
                work.extend(result.as_deref().and_then(first_line));
            }
        }
        Ok(work)
    }

    /// What the lead was asked for and worked on itself, newest first: the turns in which its
    /// own seat used a tool. What was only talked over is nobody's work.
    pub fn lead_work(&self, thread: &str, limit: usize) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT (SELECT u.text FROM items u WHERE u.turn_id=t.id AND u.kind='user_message'
                      ORDER BY u.id LIMIT 1)
             FROM turns t
             WHERE t.thread_id=?1 AND t.origin IS NULL AND EXISTS(
                 SELECT 1 FROM items i JOIN attempts a ON a.id=i.attempt_id
                   JOIN seats s ON s.id=a.seat_id
                  WHERE i.turn_id=t.id AND i.kind='tool_call' AND s.lead=1)
             ORDER BY t.ordinal DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![thread, limit as i64], |r| {
            r.get::<_, Option<String>>(0)
        })?;
        let mut work = vec![];
        for row in rows {
            work.extend(row?.as_deref().and_then(first_line));
        }
        Ok(work)
    }

    /// What a seat was for and whether it wrote, so a continuation asks for the same.
    pub fn seat_title_and_write(&self, seat: &str) -> Result<(String, bool)> {
        Ok(self.connection.one(
            "SELECT COALESCE(title, role), read_only=0 FROM seats WHERE id=?1",
            [seat],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )?)
    }

    /// Marks a note as taken up, so it is not continued twice.
    pub fn heard_note(&self, id: i64) -> Result<()> {
        self.connection
            .run("UPDATE messages SET recipient='-heard' WHERE id=?1", [id])?;
        Ok(())
    }

    /// The last seat a member held in a conversation, with the continuation it left.
    pub fn member_seat(
        &self,
        thread: &str,
        member: &str,
    ) -> Result<Option<(String, Option<serde_json::Value>)>> {
        Ok(self
            .connection
            .one(
                "SELECT s.id, s.continuation FROM seats s JOIN turns t ON t.id=s.turn_id
                 WHERE t.thread_id=?1 AND lower(s.member)=lower(?2)
                 ORDER BY s.started_at DESC, s.ordinal DESC LIMIT 1",
                params![thread, member],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?
                            .and_then(|json| serde_json::from_str(&json).ok()),
                    ))
                },
            )
            .optional()?)
    }

    pub fn live_seats(&self) -> Result<Vec<LiveSeat>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT seat_id, thread_id, project_id, turn_id, ordinal, role, lead, read_only,
                    title, background, state, started_at, agent, model, doing, usage,
                    host_pid, host_start, provider
             FROM v_live_seats ORDER BY started_at, ordinal",
        )?;
        let rows = statement.query_map([], |r| {
            let pid: Option<i64> = r.get(16)?;
            let start: Option<i64> = r.get(17)?;
            Ok((
                LiveSeat {
                    seat_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    project_id: r.get(2)?,
                    turn: r.get(3)?,
                    ordinal: r.get(4)?,
                    role: r.get(5)?,
                    lead: r.get::<_, i64>(6)? != 0,
                    read_only: r.get::<_, i64>(7)? != 0,
                    title: r.get(8)?,
                    background: r.get::<_, i64>(9)? != 0,
                    state: r.get(10)?,
                    started_at: r.get(11)?,
                    agent: r.get(12)?,
                    model: r.get(13)?,
                    doing: r.get(14)?,
                    usage: r
                        .get::<_, Option<String>>(15)?
                        .and_then(|u| serde_json::from_str(&u).ok()),
                    provider: r.get(18)?,
                },
                pid.zip(start),
            ))
        })?;
        let mut live = vec![];
        for row in rows {
            let (seat, host) = row?;
            if host.is_some_and(|(pid, start)| crate::process::owner_alive(pid, start)) {
                live.push(seat);
            }
        }
        Ok(live)
    }

    /// Every agent a seat's CLI is running inside a `Task` right now, across threads, under a
    /// host that is still alive — read with `live_seats`, whose rows these hang under.
    pub fn live_tasks(&self) -> Result<Vec<LiveTask>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT item_id, thread_id, project_id, turn_id, seat_id, role, key, title,
                    started_at, calls, doing, host_pid, host_start
             FROM v_live_tasks ORDER BY started_at, item_id",
        )?;
        let rows = statement.query_map([], |r| {
            let pid: Option<i64> = r.get(11)?;
            let start: Option<i64> = r.get(12)?;
            Ok((
                LiveTask {
                    item_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    project_id: r.get(2)?,
                    turn: r.get(3)?,
                    seat_id: r.get(4)?,
                    role: r.get(5)?,
                    key: r.get(6)?,
                    title: r.get(7)?,
                    started_at: r.get(8)?,
                    calls: r.get(9)?,
                    doing: r.get(10)?,
                },
                pid.zip(start),
            ))
        })?;
        let mut live = vec![];
        for row in rows {
            let (task, host) = row?;
            if host.is_some_and(|(pid, start)| crate::process::owner_alive(pid, start)) {
                live.push(task);
            }
        }
        Ok(live)
    }

    /// Threads by what they are called, then by what was said in them: the words in `query`
    /// each as a prefix, all of them required. A thread appears once, at its best match.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|word| word.replace('"', ""))
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let mut hits: Vec<SearchHit> = vec![];
        let like = format!("%{}%", query.trim().replace('%', "\\%").replace('_', "\\_"));
        let mut statement = self.connection.prepare_cached(
            "SELECT t.id, t.title, p.name FROM threads t JOIN projects p ON p.id=t.project_id
             WHERE t.title LIKE ?1 ESCAPE '\\' ORDER BY t.updated_at DESC LIMIT ?2",
        )?;
        for row in statement.query_map(params![like, limit as i64], |r| {
            Ok(SearchHit {
                thread_id: r.get(0)?,
                title: r.get(1)?,
                project: r.get(2)?,
                snippet: None,
            })
        })? {
            hits.push(row?);
        }
        let fts: String = words
            .iter()
            .map(|word| format!("\"{word}\"*"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut statement = self.connection.prepare_cached(
            "SELECT s.thread_id, t.title, p.name,
                    snippet(search, 0, '[', ']', '…', 12)
             FROM search s JOIN threads t ON t.id=s.thread_id JOIN projects p ON p.id=t.project_id
             JOIN items i ON i.id=s.item_id JOIN turns w ON w.id=i.turn_id
             WHERE search MATCH ?1 AND w.brain_check=0 ORDER BY rank LIMIT ?2",
        )?;
        for row in statement.query_map(params![fts, (limit * 4) as i64], |r| {
            Ok(SearchHit {
                thread_id: r.get(0)?,
                title: r.get(1)?,
                project: r.get(2)?,
                snippet: r.get(3)?,
            })
        })? {
            let row = row?;
            if hits.len() < limit && !hits.iter().any(|h| h.thread_id == row.thread_id) {
                hits.push(row);
            }
        }
        Ok(hits)
    }

    /// One pass of the scheduler's retry loop. A failover is the next attempt in the same
    /// seat, which is what lets the timeline say "codex hit a rate limit, continuing on
    /// claude" without inventing a second turn.
    pub fn create_attempt(
        &self,
        seat: &str,
        candidate: &crate::types::ExecutionCandidate,
        resumed: bool,
        considered: Option<&str>,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let n: i64 = tx.one(
            "SELECT COALESCE(max(n),0)+1 FROM attempts WHERE seat_id=?1",
            [seat],
            |r| r.get(0),
        )?;
        tx.run(
            "INSERT INTO attempts (id, seat_id, n, agent, provider, model, reasoning, mode,
                resumed, considered, started_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                id,
                seat,
                n,
                candidate.agent,
                candidate.provider.to_string(),
                candidate.model,
                candidate.reasoning_level,
                candidate.mode,
                i64::from(resumed),
                considered,
                millis()
            ],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn attempt_session(&self, attempt: &str, session: &str, peer: Option<&str>) -> Result<()> {
        self.connection.run(
            "UPDATE attempts SET acp_session_id=?2, peer_id=COALESCE(?3, peer_id) WHERE id=?1",
            params![attempt, session, peer],
        )?;
        Ok(())
    }

    /// A failed load or an adapter that changes the chosen model in plan mode
    /// can require a new session before the first prompt is sent.
    pub(crate) fn attempt_ready(
        &self,
        attempt: &str,
        session: &str,
        mode: Option<&str>,
        resumed: bool,
    ) -> Result<()> {
        self.connection.run(
            "UPDATE attempts SET acp_session_id=?2, mode=?3, resumed=?4 WHERE id=?1",
            params![attempt, session, mode, resumed],
        )?;
        Ok(())
    }

    /// The labels and numbers a thread's UI needs, copied onto the attempt so that reading a
    /// conversation never needs the telemetry file. `run_id` is the one-way link to it.
    #[allow(clippy::too_many_arguments)]
    pub fn attempt_finished(
        &self,
        attempt: &str,
        run_id: Option<&str>,
        outcome: Option<&str>,
        error_kind: Option<&str>,
        error: Option<&str>,
        checks: Option<&str>,
        usage: Option<&crate::types::Usage>,
    ) -> Result<()> {
        self.connection.run(
            "UPDATE attempts SET run_id=COALESCE(?2, run_id), outcome=?3, error_kind=?4,
                error=?5, checks=?6, usage=?7, ended_at=?8 WHERE id=?1",
            params![
                attempt,
                run_id,
                outcome,
                error_kind,
                error,
                checks,
                usage.map(serde_json::to_string).transpose()?,
                millis()
            ],
        )?;
        Ok(())
    }

    /// Appends a new timeline row. `key` makes it upsertable (an ACP `toolCallId`); a
    /// singleton kind replaces the attempt's previous one instead of piling up.
    #[allow(clippy::too_many_arguments)]
    pub fn item(
        &self,
        thread: &str,
        turn: &str,
        attempt: Option<&str>,
        kind: ItemKind,
        status: Option<&str>,
        key: Option<&str>,
        text: &str,
        data: Option<&str>,
    ) -> Result<i64> {
        let (text, truncated) = bounded_tail(text, MAX_TEXT);
        let at = millis();
        if kind.singleton()
            && let Some(attempt) = attempt
            && let Some(id) = self
                .connection
                .one(
                    "SELECT id FROM items WHERE attempt_id=?1 AND kind=?2 ORDER BY id DESC LIMIT 1",
                    params![attempt, kind.key()],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
        {
            self.connection.run(
                "UPDATE items SET text=?2, data=?3, status=?4, truncated=?5, updated_at=?6 WHERE id=?1",
                params![id, text, data, status, i64::from(truncated), at],
            )?;
            self.touch(thread)?;
            return Ok(id);
        }
        self.connection.run(
            "INSERT INTO items (thread_id, turn_id, attempt_id, kind, status, key, text, data,
                truncated, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)",
            params![
                thread,
                turn,
                attempt,
                kind.key(),
                status,
                key,
                text,
                data,
                i64::from(truncated),
                at
            ],
        )?;
        let id = self.connection.last_insert_rowid();
        self.touch(thread)?;
        Ok(id)
    }

    /// Grows a streaming row. The head is kept, because a reply is read from the top; a
    /// stream that will not stop is clipped rather than allowed to fill the disk.
    pub fn append(&self, item: i64, chunk: &str) -> Result<()> {
        self.connection.run(
            "UPDATE items SET text=substr(text || ?2, 1, ?3),
                truncated=CASE WHEN length(text)+length(?2) > ?3 THEN 1 ELSE truncated END,
                updated_at=?4 WHERE id=?1",
            params![item, chunk, MAX_TEXT as i64, millis()],
        )?;
        Ok(())
    }

    pub fn item_status(&self, item: i64, status: &str) -> Result<()> {
        self.connection.run(
            "UPDATE items SET status=?2, updated_at=?3 WHERE id=?1",
            params![item, status, millis()],
        )?;
        Ok(())
    }

    /// Finds an attempt's tool-call row by its ACP id, so an update merges into the call it
    /// belongs to instead of appending a second line for the same call.
    /// Puts a row's words and data in place of what it had: an interface shown again under
    /// the same name is the same row, where an update to a tool call is merged.
    pub fn replace_item(&self, item: i64, text: &str, data: &str) -> Result<()> {
        let (text, truncated) = bounded_tail(text, MAX_TEXT);
        self.connection.run(
            "UPDATE items SET text=?2, data=?3, truncated=?4, updated_at=?5 WHERE id=?1",
            params![item, text, data, i64::from(truncated), millis()],
        )?;
        Ok(())
    }

    pub fn tool_item(&self, attempt: &str, key: &str) -> Result<Option<i64>> {
        Ok(self
            .connection
            .one(
                "SELECT id FROM items WHERE attempt_id=?1 AND key=?2",
                params![attempt, key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The shell command a call ran, where it ran and when it began; none for any other call.
    pub fn command_of(&self, item: i64) -> Result<Option<(String, Option<String>, i64)>> {
        let (data, began): (Option<String>, i64) = self.connection.one(
            "SELECT json_extract(data,'$.raw_input'), created_at FROM items WHERE id=?1",
            [item],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let input: serde_json::Value = data
            .and_then(|d| serde_json::from_str(&d).ok())
            .unwrap_or_default();
        let command = match &input["command"] {
            serde_json::Value::String(command) => command.clone(),
            serde_json::Value::Array(words) => words
                .iter()
                .filter_map(|word| word.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            _ => return Ok(None),
        };
        Ok(Some((
            command,
            input["cwd"].as_str().map(str::to_owned),
            began,
        )))
    }

    /// Merges an ACP `tool_call_update` into the call it belongs to. The protocol says a field
    /// the update leaves out keeps its previous value, so `data` is merged rather than
    /// replaced — `json_patch` is RFC 7396, which is exactly that rule, and the caller passes
    /// only the fields the update carried.
    pub fn update_tool(
        &self,
        item: i64,
        status: Option<&str>,
        text: Option<&str>,
        data: Option<&str>,
    ) -> Result<()> {
        let bounded = text.map(|t| bounded_tail(t, MAX_TEXT));
        self.connection.run(
            "UPDATE items SET status=COALESCE(?2, status), text=COALESCE(?3, text),
                data=CASE WHEN ?4 IS NULL THEN data
                     ELSE json_patch(COALESCE(data,'{}'), ?4) END,
                truncated=CASE WHEN ?5 THEN 1 ELSE truncated END, updated_at=?6 WHERE id=?1",
            params![
                item,
                status,
                bounded.as_ref().map(|(t, _)| t.as_str()),
                data,
                bounded.as_ref().is_some_and(|(_, t)| *t),
                millis()
            ],
        )?;
        Ok(())
    }

    /// What the agent said it changed. The working tree stays the authority for review; this
    /// is what remains once the tree has moved on, and the only record for an agent that
    /// edits through a shell.
    pub fn patch(
        &self,
        item: i64,
        turn: &str,
        path: &str,
        old: Option<&str>,
        new: &str,
    ) -> Result<()> {
        // A real agent names the file with an absolute path; a review pane wants the one the
        // repository uses. A file outside the thread's own directory keeps the only name it
        // has, because there is nothing to make it relative to.
        let relative = self.thread_relative(turn, path);
        let path = relative.as_deref().unwrap_or(path);
        let change = match old {
            None => "add",
            Some(_) if new.is_empty() => "delete",
            Some(_) => "modify",
        };
        let diff = unified_diff(path, old.unwrap_or(""), new);
        let added = diff
            .lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .count();
        let removed = diff
            .lines()
            .filter(|l| l.starts_with('-') && !l.starts_with("---"))
            .count();
        let (patch, truncated) = bounded_tail(&diff, MAX_PATCH);
        self.connection.run(
            "INSERT INTO patches (item_id, turn_id, path, change, added, removed, patch, truncated)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                item,
                turn,
                path,
                change,
                added as i64,
                removed as i64,
                patch,
                i64::from(truncated)
            ],
        )?;
        Ok(())
    }

    /// The conversation this directory was last having, for `--continue`. Archived threads
    /// and threads of other directories are not it.
    pub fn latest_thread(&self, repository_id: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one(
                "SELECT id FROM threads WHERE repository_id=?1 AND archived_at IS NULL
                 AND origin IN ('console','desktop') ORDER BY updated_at DESC LIMIT 1",
                [repository_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The next turn waiting to run in a thread, oldest first: its id, its text and the paths of
    /// the files it was sent with.
    pub fn next_queued(&self, thread: &str) -> Result<Option<(String, String, Vec<PathBuf>)>> {
        let row: Option<(String, String, Option<String>)> = self
            .connection
            .one(
                "SELECT t.id,
                    COALESCE((SELECT i.text FROM items i WHERE i.turn_id=t.id
                        AND i.kind='user_message' ORDER BY i.id LIMIT 1), ''),
                    (SELECT i.data FROM items i WHERE i.turn_id=t.id
                        AND i.kind='user_message' ORDER BY i.id LIMIT 1)
                 FROM turns t WHERE t.thread_id=?1 AND t.state='queued'
                 ORDER BY t.ordinal LIMIT 1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.map(|(id, text, data)| {
            let files = data
                .and_then(|data| serde_json::from_str::<serde_json::Value>(&data).ok())
                .and_then(|data| data["attachments"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|file| file["path"].as_str().map(PathBuf::from))
                .collect();
            (id, text, files)
        }))
    }

    /// What a thread was left routed to, for a turn that continues it.
    pub fn continuation(&self, thread: &str) -> Result<Option<serde_json::Value>> {
        Ok(self
            .connection
            .one(
                "SELECT continuation FROM threads WHERE id=?1 AND continuation IS NOT NULL",
                [thread],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|value| serde_json::from_str(&value).ok()))
    }

    pub fn thread_settings(&self, thread: &str) -> Result<Option<(String, String, String)>> {
        Ok(self
            .connection
            .one(
                "SELECT cwd, overrides, permission FROM threads WHERE id=?1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// A control a client asked for, and marking it taken. Controls are how the app presses
    /// the keys the terminal has: interrupt, change mode, start again.
    pub fn take_control(&self, thread: &str) -> Result<Option<(String, Option<String>)>> {
        Ok(self
            .take_host_control(thread)?
            .map(|(kind, payload, _)| (kind, payload)))
    }

    #[allow(clippy::type_complexity)]
    pub(crate) fn take_host_control(
        &self,
        thread: &str,
    ) -> Result<Option<(String, Option<String>, Option<String>)>> {
        // Asked all the time and hardly ever answered: the lock every writer needs is taken
        // only where there is something to take.
        if !self.connection.one(
            "SELECT EXISTS(SELECT 1 FROM controls WHERE thread_id=?1 AND consumed_at IS NULL)",
            [thread],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let next = tx
            .one(
                "SELECT id, kind, payload, interrupt_turn FROM controls
                 WHERE thread_id=?1 AND consumed_at IS NULL ORDER BY id LIMIT 1",
                [thread],
                |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((id, ..)) = &next {
            tx.run(
                "UPDATE controls SET consumed_at=?2 WHERE id=?1",
                params![id, millis()],
            )?;
        }
        tx.commit()?;
        Ok(next.map(|(_, kind, payload, turn)| (kind, payload, turn)))
    }

    pub fn control(&self, thread: &str, kind: &str, payload: Option<&str>) -> Result<()> {
        if kind == "interrupt" && payload.is_none() {
            return self.queue_interrupt(thread);
        }
        if kind == "stop"
            && let Some(payload) = payload
        {
            return self.queue_seat_stop(thread, payload);
        }
        self.connection.run(
            "INSERT INTO controls (thread_id, kind, payload, created_at) VALUES (?1,?2,?3,?4)",
            params![thread, kind, payload, millis()],
        )?;
        Ok(())
    }

    /// Opens a question the user has to answer. `answer` is NULL while it is open, the empty
    /// string when it was refused, and otherwise the ACP option that was chosen.
    #[allow(clippy::too_many_arguments)]
    pub fn open_prompt(
        &self,
        thread: &str,
        turn: &str,
        attempt: Option<&str>,
        item: Option<i64>,
        kind: &str,
        request: &str,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.connection.run(
            "INSERT INTO prompts (id, thread_id, turn_id, attempt_id, item_id, kind, request,
                created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, thread, turn, attempt, item, kind, request, millis()],
        )?;
        crate::notify::work::wake_remembered(&self.data);
        Ok(id)
    }

    /// Answers one. Whoever gets here first decides: the row count is the race, so a terminal
    /// dialog and a client's card cannot both answer the same question.
    pub fn answer_prompt(&self, id: &str, answer: Option<&str>, by: &str) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE prompts SET answer=?2, answered_by=?3, answered_at=?4
             WHERE id=?1 AND answer IS NULL",
            params![id, answer.unwrap_or(""), by, millis()],
        )? == 1)
    }

    /// How the conversation answers its agents' requests: what its next host starts with.
    pub fn set_permission(&self, thread: &str, permission: &str) -> Result<()> {
        self.connection.run(
            "UPDATE threads SET permission=?2 WHERE id=?1 AND permission IS NOT ?2",
            params![thread, permission],
        )?;
        Ok(())
    }

    /// The agents' requests still open, answered yes once each: the person has just said they
    /// are not to be asked. An agent's question has no such answer, and a card of Orochi's own
    /// (no attempt behind it) is not an agent's request.
    pub fn allow_open_requests(&self, thread: &str) -> Result<()> {
        let open = self
            .connection
            .prepare_cached(
                "SELECT id, request FROM prompts WHERE thread_id=?1 AND answer IS NULL
                 AND kind='permission' AND attempt_id IS NOT NULL",
            )?
            .query_map([thread], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        for (id, request) in open {
            let request: serde_json::Value = serde_json::from_str(&request)?;
            if let Some(option) = crate::acp::allow_once_option(&request) {
                self.answer_prompt(&id, Some(&option), "policy")?;
            }
        }
        Ok(())
    }

    /// What a question was answered, if it has been.
    pub fn prompt_answer(&self, id: &str) -> Result<Option<Option<String>>> {
        Ok(self
            .connection
            .one(
                "SELECT answer FROM prompts WHERE id=?1 AND answer IS NOT NULL",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|answer| (!answer.is_empty()).then_some(answer)))
    }

    /// `path` as the thread's directory would name it, when it is inside it.
    fn thread_relative(&self, turn: &str, path: &str) -> Option<String> {
        let candidate = Path::new(path);
        if candidate.is_relative() {
            return None;
        }
        let cwd: String = self
            .connection
            .one(
                "SELECT t.cwd FROM threads t JOIN turns tn ON tn.thread_id=t.id WHERE tn.id=?1",
                [turn],
                |r| r.get(0),
            )
            .ok()?;
        let cwd = Path::new(&cwd);
        let strip = |base: &Path| {
            candidate
                .strip_prefix(base)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        };
        // `/tmp` and `/private/tmp` are the same directory on macOS, and an agent may name
        // either, so a failed strip is retried against the resolved path.
        strip(cwd).or_else(|| strip(&cwd.canonicalize().ok()?))
    }

    /// Registers this process as the thread's owner. The unique index is what stops two hosts
    /// from running one thread; a dead owner's row is cleared first, judged the way
    /// `mailbox::prune` judges a peer's.
    pub fn register_host(&self, thread: Option<&str>, kind: &str) -> Result<String> {
        self.reap_hosts()?;
        let id = uuid::Uuid::new_v4().to_string();
        let (pid, start) = crate::process::owner_identity()?;
        let at = millis();
        self.connection.run(
            "INSERT INTO hosts (id, pid, start, kind, thread_id, version, started_at, heartbeat_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?7)",
            params![id, pid, start, kind, thread, env!("CARGO_PKG_VERSION"), at],
        )?;
        // It started after all: what was said about a start that failed no longer holds.
        if let Some(thread) = thread {
            self.connection.run(
                "DELETE FROM items WHERE thread_id=?1 AND kind='note'
                   AND json_extract(data,'$.host_failed') IS NOT NULL
                   AND turn_id IN (SELECT id FROM turns WHERE thread_id=?1 AND state='queued')",
                [thread],
            )?;
        }
        Ok(id)
    }

    /// Says, under each message of a thread still waiting to run, why nothing is running it.
    /// A message whose host could not start otherwise sits queued with nothing said — for 36
    /// minutes once (2026-12-18) — or fails with the reason on some process's stderr. The same
    /// note is rewritten while the cause lasts and removed by the host that does start.
    pub fn host_failed(&self, thread: &str, reason: &str) -> Result<()> {
        let turns: Vec<String> = self
            .connection
            .prepare_cached(
                "SELECT id FROM turns WHERE thread_id=?1 AND state='queued' ORDER BY ordinal",
            )?
            .query_map([thread], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let (text, _) = bounded_tail(reason, 600);
        let text = format!("could not start this conversation's agent host: {text}");
        let at = millis();
        let mut changed = false;
        for turn in turns {
            let said: Option<String> = self
                .connection
                .one(
                    "SELECT text FROM items WHERE turn_id=?1 AND kind='note'
                       AND json_extract(data,'$.host_failed') IS NOT NULL",
                    [&turn],
                    |r| r.get(0),
                )
                .optional()?;
            // Said already: a write would wake every client, and a client that sees a waiting
            // message starts a host again.
            if said.as_deref() == Some(text.as_str()) {
                continue;
            }
            changed = true;
            if said.is_some() {
                self.connection.run(
                    "UPDATE items SET text=?2, updated_at=?3 WHERE turn_id=?1 AND kind='note'
                       AND json_extract(data,'$.host_failed') IS NOT NULL",
                    params![turn, text, at],
                )?;
            } else {
                self.connection.run(
                    "INSERT INTO items (thread_id, turn_id, kind, status, text, data, created_at,
                        updated_at) VALUES (?1,?2,'note','failed',?3,?4,?5,?5)",
                    params![thread, turn, text, r#"{"host_failed":true}"#, at],
                )?;
            }
        }
        if changed {
            self.touch(thread)?;
        }
        Ok(())
    }

    /// The main folder of the project a thread belongs to.
    pub fn thread_project_root(&self, thread: &str) -> Result<String> {
        Ok(self.connection.one(
            "SELECT p.root FROM threads t JOIN projects p ON p.id=t.project_id WHERE t.id=?1",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// Moves a conversation whose folder was removed to another folder of its project, and
    /// says so under the messages waiting to run. The agent session it had is let go: it was
    /// opened in the folder that is gone, and what was said is replayed to a new one.
    pub fn move_thread(
        &self,
        thread: &str,
        to: &Path,
        branch: Option<&str>,
        repository_id: &str,
        said: &str,
    ) -> Result<()> {
        let at = millis();
        let tx = self.connection.unchecked_transaction()?;
        tx.run(
            "UPDATE threads SET cwd=?2, branch=?3, repository_id=?4, continuation=NULL,
                updated_at=?5 WHERE id=?1",
            params![thread, to.display().to_string(), branch, repository_id, at],
        )?;
        tx.run(
            "INSERT INTO items (thread_id, turn_id, kind, text, data, created_at, updated_at)
             SELECT thread_id, id, 'note', ?2, '{\"moved\":true}', ?3, ?3 FROM turns
             WHERE thread_id=?1 AND state='queued'",
            params![thread, said, at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Lets a question stand for `secs` more and then be declined by itself.
    pub fn expire_prompt_after(&self, prompt: &str, secs: i64) -> Result<()> {
        self.connection.run(
            "UPDATE prompts SET expires_at=?2 WHERE id=?1 AND answer IS NULL",
            params![prompt, millis() + secs * 1000],
        )?;
        Ok(())
    }

    /// Declines a question whose time has run out. The empty answer is a refusal, and
    /// `answered_by = 'expired'` is how a reader tells it from a person's.
    pub fn expire_prompt(&self, prompt: &str) -> Result<bool> {
        Ok(self.connection.run(
            "UPDATE prompts SET answer='', answered_by='expired', answered_at=?2
             WHERE id=?1 AND answer IS NULL AND expires_at IS NOT NULL AND expires_at<=?2",
            params![prompt, millis()],
        )? == 1)
    }

    /// Whether the turn was written by a routine.
    pub fn turn_is_routine(&self, turn: &str) -> Result<bool> {
        Ok(self.connection.one(
            "SELECT COALESCE(origin = 'routine', 0) FROM turns WHERE id=?1",
            [turn],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn acp_turn(&self, turn: &str) -> Result<bool> {
        Ok(self
            .connection
            .one("SELECT source='acp' FROM turns WHERE id=?1", [turn], |r| {
                r.get(0)
            })?)
    }

    pub fn queued_origin(&self, turn: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .one("SELECT origin FROM turns WHERE id=?1", [turn], |r| r.get(0))?)
    }

    /// Whether a question in this thread is still waiting for an answer.
    pub fn has_open_prompt(&self, thread: &str) -> Result<bool> {
        Ok(self.connection.one(
            "SELECT EXISTS(SELECT 1 FROM prompts WHERE thread_id=?1 AND answer IS NULL)",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// Whether anything was committed to the store since the last look, by this process or any
    /// other: two counters, no table read.
    pub fn moved(&self, seen: &mut (i64, u64)) -> bool {
        let now = (
            self.connection
                .one("PRAGMA data_version", [], |r| r.get(0))
                .unwrap_or(seen.0 + 1),
            self.connection.total_changes(),
        );
        std::mem::replace(seen, now) != now
    }

    pub fn heartbeat(&self, host: &str) -> Result<()> {
        self.connection.run(
            "UPDATE hosts SET heartbeat_at=?2 WHERE id=?1",
            params![host, millis()],
        )?;
        Ok(())
    }

    pub fn unregister_host(&self, host: &str) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        tx.run(
            "UPDATE turns SET state='interrupted', ended_at=?2
             WHERE host_id=?1 AND state='running'",
            params![host, millis()],
        )?;
        tx.run("DELETE FROM hosts WHERE id=?1", [host])?;
        close_orphan_seats(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// A host whose process is gone releases its thread, and a turn still `running` under it
    /// is what the reader shows as interrupted.
    pub fn reap_hosts(&self) -> Result<()> {
        let dead: Vec<String> = self
            .connection
            .prepare_cached("SELECT id, pid, start FROM hosts")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .filter_map(Result::ok)
            .filter(|(_, pid, start)| !crate::process::owner_alive(*pid, *start))
            .map(|(id, ..)| id)
            .collect();
        for id in dead {
            self.connection.run(
                "UPDATE turns SET state='interrupted', ended_at=?2
                 WHERE host_id=?1 AND state='running'",
                params![id, millis()],
            )?;
            self.connection.run("DELETE FROM hosts WHERE id=?1", [id])?;
        }
        // Older hosts could unregister without finishing their turn. There is no process
        // left to finish it, and the missing host cannot be found by the loop above.
        self.connection.run(
            "UPDATE turns SET state='interrupted', ended_at=?1
             WHERE state='running' AND host_id IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM hosts WHERE id=turns.host_id)",
            [millis()],
        )?;
        close_orphan_seats(&self.connection)?;
        Ok(())
    }
}

/// Pre-fix ACP streams ended before their evaluator ran. Only repair seats
/// already closed on a finished turn, and only from its last recorded outcome.
fn repair_checked_seats(connection: &Connection) -> Result<()> {
    let pending: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE state='checking' AND ended_at IS NOT NULL)",
        [],
        |r| r.get(0),
    )?;
    if pending {
        connection.execute(
            "UPDATE seats SET state=(
              SELECT CASE a.outcome WHEN 'success' THEN 'done' WHEN 'partial_success' THEN 'done'
                     WHEN 'cancelled' THEN 'cancelled' WHEN 'failure' THEN 'failed' ELSE seats.state END
              FROM attempts a WHERE a.seat_id=seats.id ORDER BY a.n DESC LIMIT 1
             ) WHERE state='checking' AND ended_at IS NOT NULL
               AND EXISTS(SELECT 1 FROM attempts a WHERE a.seat_id=seats.id)
               AND EXISTS(SELECT 1 FROM turns t WHERE t.id=seats.turn_id AND t.ended_at IS NOT NULL)",
            [],
        )?;
    }
    Ok(())
}

/// A seat runs inside the process that claimed its turn, helpers included, so one whose
/// process is gone is over whatever its row says. Left open, it read as working as soon as
/// a later process took the thread up again (seen: 32-day-old seats counted beside the live one).
fn close_orphan_seats(connection: &Connection) -> Result<()> {
    connection.execute(
        "UPDATE seats SET ended_at=?1,
                state=CASE WHEN state IN ('done','failed','cancelled') THEN state ELSE 'cancelled' END
         WHERE ended_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM turns t JOIN hosts h ON h.id=t.host_id
                            WHERE t.id=seats.turn_id)",
        [millis()],
    )?;
    Ok(())
}

/// The schema. Split from `open` so a reader (the desktop app) can be told exactly what it is
/// reading, and so the view definitions sit next to the tables they are a contract over.
/// Columns added since `USER_VERSION` 2. Additive, so the version does not move and an older
/// Orochi sharing the data directory keeps working; but `SCHEMA` only runs when the version
/// moves, so these are added on open, each at most once (`added`).
const ADDED: &[(&str, &str, &str)] = &[
    ("assignments", "need", "TEXT"),
    ("assignments", "asks", "INTEGER"),
    ("assignments", "held_told", "INTEGER"),
    ("assignments", "held_brain", "INTEGER"),
    (
        "controls",
        "interrupt_turn",
        "TEXT REFERENCES turns(id) ON DELETE CASCADE",
    ),
    ("controls", "applied_at", "INTEGER"),
    (
        "work_notices",
        "brain_report",
        work_notices::BRAIN_REPORT_COLUMN,
    ),
    ("firings", "waiting", "INTEGER NOT NULL DEFAULT 0"),
    ("routines", "member", "TEXT"),
    ("routines", "brain_checked_at", "INTEGER"),
    // What a resident's routine turns may change (`read`, `home`, `full`); none: `residents.access`.
    ("residents", "reach", "TEXT"),
    (
        "residents",
        "brain_check_provisioned",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    // What a seat was started for, in a few words (a background seat's title), whether it
    // outlives its turn, who started it, and what it reported back. Content, so here only.
    ("seats", "title", "TEXT"),
    ("seats", "background", "INTEGER NOT NULL DEFAULT 0"),
    ("seats", "origin", "TEXT"),
    ("seats", "result", "TEXT"),
    // `background` for a turn Orochi wrote to hand results back; NULL for one someone typed.
    ("turns", "origin", "TEXT"),
    // Between automatic rounds, Esc still has an owner until the handoff to
    // the next running turn. A new user turn never inherits this reservation.
    ("turns", "wake_reserved", "INTEGER NOT NULL DEFAULT 0"),
    ("turns", "brain_check", "INTEGER NOT NULL DEFAULT 0"),
    // The lead's plan for the conversation, as it wrote it with `set_plan`; content, so here.
    ("threads", "management", "TEXT"),
    // Where this conversation runs, as chosen when it was made (`host`, `runner`, `container`,
    // `vm`); NULL takes the project's own setting.
    ("threads", "sandbox", "TEXT"),
    // The channel (`docs/team-channel-design.md` §7): the member a seat is, the seat it
    // continues, and how to resume it; a reply's parent post and thread, who it mentions, and
    // whether it was also sent to the channel; the newest mention of the user that was seen.
    ("seats", "member", "TEXT"),
    ("seats", "continues", "TEXT"),
    ("seats", "continuation", "TEXT"),
    ("messages", "reply_root", "TEXT"),
    ("turns", "reply_root", "TEXT"),
    ("seats", "reply_root", "TEXT"),
    ("seats", "channel_after", "INTEGER"),
    ("messages", "parent", "INTEGER"),
    ("messages", "member", "TEXT"),
    ("messages", "mentions", "TEXT"),
    ("messages", "broadcast", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "steering", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "reactions", "TEXT"),
    ("ui_state", "seen_mention", "INTEGER NOT NULL DEFAULT 0"),
    ("ui_state", "member_names", "TEXT NOT NULL DEFAULT '{}'"),
    ("ui_state", "name_version", "INTEGER NOT NULL DEFAULT 0"),
    ("seats", "assigned_paths", "TEXT"),
    ("ui_state", "seen_at", "INTEGER"),
    // Where a member sits in the agent organization (`docs/org-design.md`): the lead above it
    // (NULL for a report of the lead in the user's tree) and the role it was hired in.
    ("seats", "manager", "TEXT"),
    ("seats", "org_role", "TEXT"),
    // What the lead called the piece of work a helper's seat is for (`docs/org-design.md`
    // §11): a member is a person of the team and does many, so the name of one is not it.
    ("seats", "area", "TEXT"),
    // When an unanswered question is declined by itself (a routine's turn has nobody to ask),
    // in milliseconds; NULL waits for an answer as a person's question does.
    ("prompts", "expires_at", "INTEGER"),
    // The seat an item was written for when it came before the seat's first attempt (a routing
    // note, say), so it is drawn with that seat and not as the turn's own.
    ("items", "seat_id", "TEXT"),
    // How far the conversation takes each request (`types::Level`), as a client chose it or the
    // console last set it; NULL is the configured default.
    ("threads", "level", "TEXT"),
];

/// Tables added since `USER_VERSION` 2, each created (and filled from what is already there)
/// the first time an open finds it missing.
const ADDED_TABLES: &[(&str, &str)] = &[
    ("stop_requests", stop::SCHEMA),
    // The tasks the person put on a conversation's board (`docs/board-design.md`): their
    // words, so here only.
    ("tasks", board::SCHEMA),
    ("cut_tickets", board::CUT_TICKETS),
    ("artifacts", artifacts::SCHEMA),
    ("artifact_plan_imports", artifacts::PLAN_IMPORTS),
    // Work the lead gave out while every member was busy (`docs/org-design.md` §11).
    ("waiting", board::WAITING),
    (
        "media",
        r#"
CREATE TABLE IF NOT EXISTS media (
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  sha TEXT NOT NULL,
  mime TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  kept INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (thread_id, sha));
"#,
    ),
    (
        "agent_requests",
        r#"
CREATE TABLE IF NOT EXISTS agent_requests (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  thread_id TEXT,
  requester TEXT NOT NULL,
  requester_name TEXT NOT NULL,
  name TEXT NOT NULL,
  title TEXT NOT NULL,
  task TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open','started','refused','expired')),
  reason TEXT,
  seat_id TEXT,
  created_at INTEGER NOT NULL, answered_at INTEGER);
CREATE INDEX IF NOT EXISTS agent_requests_open ON agent_requests(project_id) WHERE state='open';
CREATE TRIGGER IF NOT EXISTS ch_agent_requests_i AFTER INSERT ON agent_requests BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('agent_requests',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_agent_requests_u AFTER UPDATE ON agent_requests BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('agent_requests',new.id,new.thread_id,new.created_at); END;
"#,
    ),
    // Routines and what became of each due time (`docs/resident-agent-design.md` §15). Instants
    // are unix seconds. Content (an instruction is text), so here and never in telemetry.
    (
        "routines",
        r#"
CREATE TABLE IF NOT EXISTS routines (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  name TEXT NOT NULL, instruction TEXT NOT NULL,
  schedule TEXT, schedule_parsed TEXT,
  watch TEXT, every_secs INTEGER, watch_hash TEXT, watch_failures INTEGER NOT NULL DEFAULT 0,
  access TEXT NOT NULL CHECK (access IN ('read','home','worktree')),
  notify TEXT NOT NULL DEFAULT 'mention' CHECK (notify IN ('always','mention','never')),
  catch_up TEXT NOT NULL DEFAULT 'once' CHECK (catch_up IN ('once','skip')),
  descriptor TEXT,
  made_by TEXT NOT NULL CHECK (made_by IN ('user','agent')),
  expires_at INTEGER, paused INTEGER NOT NULL DEFAULT 0,
  next_at INTEGER, last_at INTEGER, created_at INTEGER NOT NULL,
  -- An agent's proposal: held paused, and run only once the person allows it.
  proposed INTEGER NOT NULL DEFAULT 0,
  -- The member of the conversation's team that runs it; none: the lead does.
  member TEXT,
  brain_checked_at INTEGER,
  CHECK ((schedule IS NULL) <> (watch IS NULL)));
CREATE INDEX IF NOT EXISTS routines_due ON routines(next_at) WHERE paused = 0;
CREATE INDEX IF NOT EXISTS routines_thread ON routines(thread_id);
CREATE TRIGGER IF NOT EXISTS ch_routines_i AFTER INSERT ON routines BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('routines',new.id,new.thread_id,CAST(strftime('%s','now') AS INTEGER)*1000); END;
CREATE TRIGGER IF NOT EXISTS ch_routines_u AFTER UPDATE ON routines BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('routines',new.id,new.thread_id,CAST(strftime('%s','now') AS INTEGER)*1000); END;
CREATE TABLE IF NOT EXISTS firings (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
  due_at INTEGER NOT NULL, started_at INTEGER,
  turn_id TEXT REFERENCES turns(id) ON DELETE SET NULL,
  skipped TEXT CHECK (skipped IN
    ('paused','overlap','budget','quota','late','gate','unchanged','failed')),
  -- Whether the finished turn has been looked at (its notes kept, its notice made), and
  -- what it cost in weighted tokens, which the day's budget adds up.
  settled INTEGER NOT NULL DEFAULT 0, tokens INTEGER,
  -- A turn that started read-only helpers is not over until they have reported: its report
  -- is the turn they wake, which takes this firing over.
  waiting INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS firings_routine ON firings(routine_id, id);
"#,
    ),
    // A resident is a thread with a folder of its own; a notice is one thing the user should
    // hear of, whether or not it reached them (`docs/resident-agent-design.md` §13, §15).
    (
        "residents",
        r#"
CREATE TABLE IF NOT EXISTS residents (
  thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
  name TEXT NOT NULL UNIQUE, home TEXT NOT NULL,
  instruction TEXT NOT NULL, access TEXT NOT NULL CHECK (access IN ('read','home')),
  paused INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
  reach TEXT, brain_check_provisioned INTEGER NOT NULL DEFAULT 0);
CREATE TRIGGER IF NOT EXISTS ch_residents_i AFTER INSERT ON residents BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('residents',new.thread_id,new.thread_id,CAST(strftime('%s','now') AS INTEGER)*1000); END;
CREATE TRIGGER IF NOT EXISTS ch_residents_u AFTER UPDATE ON residents BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('residents',new.thread_id,new.thread_id,CAST(strftime('%s','now') AS INTEGER)*1000); END;
"#,
    ),
    // Things about the app itself, not a thread: when a person last used the window.
    (
        "app_state",
        r#"
CREATE TABLE IF NOT EXISTS app_state (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
"#,
    ),
    (
        "notices",
        r#"
CREATE TABLE IF NOT EXISTS notices (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL CHECK (kind IN
    ('ask','report','mention','trouble','scheduled','budget','keeper')),
  thread_id TEXT REFERENCES threads(id) ON DELETE CASCADE,
  routine_id TEXT REFERENCES routines(id) ON DELETE SET NULL,
  prompt_id TEXT REFERENCES prompts(id) ON DELETE SET NULL,
  title TEXT NOT NULL, body TEXT,
  mac TEXT, phone TEXT,
  created_at INTEGER NOT NULL, read_at INTEGER);
CREATE INDEX IF NOT EXISTS notices_unread ON notices(created_at) WHERE read_at IS NULL;
CREATE TRIGGER IF NOT EXISTS ch_notices_i AFTER INSERT ON notices BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('notices',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_notices_u AFTER UPDATE ON notices BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('notices',new.id,new.thread_id,new.created_at); END;
"#,
    ),
    ("work_notices", work_notices::SCHEMA),
    // What Orochi Brain handed to a project conversation and what became of it.
    ("assignments", assignments::SCHEMA),
    // A merge trial of a helper's worktree and what it found, as `merge::Trial` serializes it:
    // paths and check names, content, so here only (`docs/manager-design.md` §5).
    ("merges", MERGES),
    // A helper's worktree from the moment it is opened to what became of it, as
    // `workspaces::Closed` says it: the manifest mirrored, so a client can draw the team
    // (`docs/manager-design.md` §5). Paths and a patch's name, content, so here only.
    (
        "workspaces",
        r#"
CREATE TABLE IF NOT EXISTS workspaces (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  root TEXT NOT NULL,
  base TEXT NOT NULL,
  seat_id TEXT,
  state TEXT NOT NULL CHECK (state IN ('open','applied','merged','pr','patch','failed','closed')),
  closed TEXT,
  created_at INTEGER NOT NULL, closed_at INTEGER);
CREATE INDEX IF NOT EXISTS workspaces_thread ON workspaces(thread_id, created_at);
CREATE TRIGGER IF NOT EXISTS ch_workspaces_i AFTER INSERT ON workspaces BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('workspaces',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_workspaces_u AFTER UPDATE ON workspaces BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('workspaces',new.id,new.thread_id,COALESCE(new.closed_at,new.created_at)); END;
"#,
    ),
    // What was said, searchable: the user's messages and the agents' finished replies. An
    // agent's reply is indexed once it completes, not on every streamed chunk, and a deleted
    // thread takes its rows with it through the items it cascades.
    (
        "search",
        r#"
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(text, item_id UNINDEXED, thread_id UNINDEXED);
CREATE TRIGGER IF NOT EXISTS search_user AFTER INSERT ON items
  WHEN new.kind='user_message' BEGIN
  INSERT INTO search (text, item_id, thread_id) VALUES (new.text, new.id, new.thread_id); END;
CREATE TRIGGER IF NOT EXISTS search_reply AFTER UPDATE OF status ON items
  WHEN new.kind='agent_message' AND new.status='completed' AND old.status IS NOT 'completed' BEGIN
  DELETE FROM search WHERE item_id=new.id;
  INSERT INTO search (text, item_id, thread_id) VALUES (new.text, new.id, new.thread_id); END;
CREATE TRIGGER IF NOT EXISTS search_gone AFTER DELETE ON items BEGIN
  DELETE FROM search WHERE item_id=old.id; END;
INSERT INTO search (text, item_id, thread_id)
  SELECT text, id, thread_id FROM items
  WHERE kind='user_message' OR (kind='agent_message' AND status='completed');
"#,
    ),
];

/// A trial's id (`<workspace>-<n>`) is unique within its conversation and nowhere else, so
/// the key is the pair. The first shape keyed on the id alone, and a second conversation's
/// `backend-1` then overwrote the first's; `repair_merges` rebuilds such a table.
const MERGES: &str = r#"
CREATE TABLE IF NOT EXISTS merges (
  id TEXT NOT NULL,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  workspace TEXT NOT NULL,
  n INTEGER NOT NULL,
  state TEXT NOT NULL,
  trial TEXT NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  PRIMARY KEY (thread_id, id));
CREATE INDEX IF NOT EXISTS merges_thread ON merges(thread_id, created_at);
CREATE TRIGGER IF NOT EXISTS ch_merges_i AFTER INSERT ON merges BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('merges',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_merges_u AFTER UPDATE ON merges BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('merges',new.id,new.thread_id,new.updated_at); END;
"#;

/// Rebuilds a `merges` table keyed on the trial id alone around the (thread, id) pair, keeping
/// its rows. The views over it are dropped here and written again with the rest.
fn repair_merges(connection: &Connection) -> Result<()> {
    let keyed_on_id_alone: bool = connection.query_row(
        "SELECT count(*) = 1 AND max(name = 'id') = 1
         FROM pragma_table_info('merges') WHERE pk > 0",
        [],
        |r| r.get(0),
    )?;
    if !keyed_on_id_alone {
        return Ok(());
    }
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(&format!(
        "ALTER TABLE merges RENAME TO merges_old;
         DROP VIEW IF EXISTS v_merges; DROP VIEW IF EXISTS v_team;
         {MERGES}
         INSERT OR IGNORE INTO merges (id, thread_id, workspace, n, state, trial, created_at, updated_at)
           SELECT id, thread_id, workspace, n, state, trial, created_at, updated_at FROM merges_old;
         DROP TABLE merges_old;"
    ))?;
    transaction.commit()?;
    Ok(())
}

fn repair_titles(connection: &Connection) -> Result<()> {
    let mut statement = connection.prepare(
        "SELECT t.id, t.title, (SELECT i.text FROM items i WHERE i.thread_id=t.id AND i.kind='user_message'
                       ORDER BY i.id LIMIT 1)
         FROM threads t WHERE t.titled=0 AND t.title<>''",
    )?;
    let rows: Vec<(String, String, Option<String>)> = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (thread, title, first) in rows {
        // A name Orochi derived from its own preamble names the preamble, not the work.
        if !ORCHESTRATION
            .iter()
            .any(|lead| title.trim_start().starts_with(lead))
        {
            continue;
        }
        let title = first.map(|text| derive_title(&text)).unwrap_or_default();
        connection.execute(
            "UPDATE threads SET title=?2 WHERE id=?1",
            params![thread, title],
        )?;
    }
    Ok(())
}

/// Brings an existing store up to `ADDED` / `ADDED_TABLES`. Read first without a write lock,
/// so an up-to-date store costs nothing; then again *inside* the write transaction, because two
/// processes opening at once would otherwise both find a column missing and both add it, and
/// SQLite has no `ADD COLUMN IF NOT EXISTS` (the same reasoning as `storage::minor_migrations`).
fn added(connection: &Connection) -> Result<()> {
    let missing = |connection: &Connection| -> Result<Vec<(&str, &str, &str)>> {
        let mut missing = vec![];
        for (table, column, definition) in ADDED {
            let present: bool = connection.query_row(
                "SELECT count(*) > 0 FROM pragma_table_xinfo(?1) WHERE name=?2",
                params![table, column],
                |r| r.get(0),
            )?;
            if !present {
                missing.push((*table, *column, *definition));
            }
        }
        for (table, sql) in ADDED_TABLES {
            let present: bool = connection.query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )?;
            if !present {
                missing.push(("", *table, *sql));
            }
        }
        Ok(missing)
    };
    if missing(connection)?.is_empty() {
        return Ok(());
    }
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    let mut sql = String::new();
    // A column of a table that is itself missing is part of that table's own definition, and
    // a whole table is made before anything is added to one.
    let mut todo = missing(&transaction)?;
    todo.sort_by_key(|(table, ..)| !table.is_empty());
    let made: Vec<&str> = todo
        .iter()
        .filter(|(table, ..)| table.is_empty())
        .map(|(_, _, sql)| *sql)
        .collect();
    let import_plans = made.contains(&artifacts::PLAN_IMPORTS);
    for (table, column, definition) in todo {
        let created = format!("CREATE TABLE IF NOT EXISTS {table} ");
        if !table.is_empty() && made.iter().any(|sql| sql.contains(&created)) {
            continue;
        }
        if table.is_empty() {
            // A missing table: `definition` is its whole SQL.
            sql.push_str(definition);
        } else {
            sql.push_str(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition};"
            ));
        }
    }
    transaction.execute_batch(&sql)?;
    if import_plans {
        artifacts::import_old_plans(&transaction)?;
    }
    transaction.commit()?;
    Ok(())
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY,
  root TEXT NOT NULL,
  name TEXT NOT NULL,
  pinned INTEGER NOT NULL DEFAULT 0,
  collapsed INTEGER NOT NULL DEFAULT 0,
  hidden_at INTEGER,
  created_at INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS threads (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  cwd TEXT NOT NULL,
  branch TEXT,
  repository_id TEXT NOT NULL,
  origin TEXT NOT NULL CHECK (origin IN ('console','run','collaborate','serve','desktop')),
  title TEXT NOT NULL DEFAULT '',
  titled INTEGER NOT NULL DEFAULT 0,
  overrides TEXT NOT NULL DEFAULT '{}',
  permission TEXT NOT NULL DEFAULT 'ask',
  continuation TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS threads_sidebar ON threads(project_id, archived_at, updated_at DESC);

CREATE TABLE IF NOT EXISTS hosts (
  id TEXT PRIMARY KEY,
  pid INTEGER NOT NULL, start INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('terminal','headless','serve')),
  thread_id TEXT REFERENCES threads(id) ON DELETE CASCADE,
  version TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  heartbeat_at INTEGER NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS hosts_thread ON hosts(thread_id);

CREATE TABLE IF NOT EXISTS turns (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN
    ('queued','running','completed','failed','interrupted','withdrawn')),
  source TEXT NOT NULL CHECK (source IN ('terminal','desktop','stdin','acp')),
  steps TEXT NOT NULL DEFAULT 'auto',
  shape TEXT,
  descriptor TEXT,
  host_id TEXT,
  created_at INTEGER NOT NULL, started_at INTEGER, ended_at INTEGER,
  UNIQUE (thread_id, ordinal));
CREATE INDEX IF NOT EXISTS turns_queue ON turns(thread_id, state, ordinal);

CREATE TABLE IF NOT EXISTS seats (
  id TEXT PRIMARY KEY,
  turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL,
  role TEXT NOT NULL,
  lead INTEGER NOT NULL DEFAULT 0,
  read_only INTEGER NOT NULL DEFAULT 0,
  phase TEXT,
  stage INTEGER, wave INTEGER, part_id TEXT,
  workspace TEXT,
  state TEXT NOT NULL CHECK (state IN
    ('choosing','starting','working','asking','checking','done','failed','cancelled')),
  started_at INTEGER NOT NULL, ended_at INTEGER);
CREATE INDEX IF NOT EXISTS seats_turn ON seats(turn_id, ordinal);

CREATE TABLE IF NOT EXISTS attempts (
  id TEXT PRIMARY KEY,
  seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
  n INTEGER NOT NULL,
  agent TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL,
  reasoning TEXT, mode TEXT,
  resumed INTEGER NOT NULL DEFAULT 0,
  acp_session_id TEXT,
  peer_id TEXT,
  considered TEXT,
  run_id TEXT,
  outcome TEXT, error_kind TEXT, error TEXT,
  checks TEXT,
  usage TEXT,
  started_at INTEGER NOT NULL, ended_at INTEGER,
  UNIQUE (seat_id, n));
-- Every message between agents asks which conversation its sender is working in.
CREATE INDEX IF NOT EXISTS attempts_peer ON attempts(peer_id) WHERE peer_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS items (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
  attempt_id TEXT REFERENCES attempts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  status TEXT,
  key TEXT,
  text TEXT NOT NULL DEFAULT '',
  data TEXT,
  truncated INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS items_timeline ON items(thread_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS items_key ON items(attempt_id, key) WHERE key IS NOT NULL;

CREATE TABLE IF NOT EXISTS patches (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  change TEXT NOT NULL CHECK (change IN ('add','modify','delete')),
  added INTEGER NOT NULL, removed INTEGER NOT NULL,
  patch TEXT NOT NULL,
  truncated INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS patches_turn ON patches(turn_id, path);

CREATE TABLE IF NOT EXISTS prompts (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
  attempt_id TEXT REFERENCES attempts(id) ON DELETE CASCADE,
  item_id INTEGER REFERENCES items(id) ON DELETE SET NULL,
  kind TEXT NOT NULL CHECK (kind IN ('permission','team','apply')),
  request TEXT NOT NULL,
  answer TEXT,
  answered_by TEXT,
  created_at INTEGER NOT NULL, answered_at INTEGER);
CREATE INDEX IF NOT EXISTS prompts_open ON prompts(thread_id) WHERE answer IS NULL;

CREATE TABLE IF NOT EXISTS controls (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN
    ('interrupt','set_mode','set_permission','reroute','new','stop')),
  payload TEXT,
  created_at INTEGER NOT NULL, consumed_at INTEGER);
CREATE INDEX IF NOT EXISTS controls_open ON controls(thread_id, id) WHERE consumed_at IS NULL;

CREATE TABLE IF NOT EXISTS parts (
  turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  brief TEXT NOT NULL,
  paths TEXT NOT NULL DEFAULT '[]', after TEXT NOT NULL DEFAULT '[]',
  wave INTEGER,
  unit TEXT,
  state TEXT NOT NULL DEFAULT 'waiting',
  strays INTEGER,
  PRIMARY KEY (turn_id, id));

CREATE TABLE IF NOT EXISTS ui_state (
  thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
  last_seen_item INTEGER NOT NULL DEFAULT 0,
  draft TEXT);

-- A request held because every agent is out of quota, until `wake` (unix seconds). Any host
-- or console on the thread resumes it then.

CREATE TABLE IF NOT EXISTS changes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  tbl TEXT NOT NULL, row TEXT NOT NULL, thread_id TEXT, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS changes_cursor ON changes(id);

-- The mailbox (§4.7). Created here so the room views resolve; `mailbox.rs` starts writing
-- these instead of its own file in P1, at which point a peer is no longer deleted when its
-- session ends but keeps its row with `left_at` set — a room needs who *was* there.
CREATE TABLE IF NOT EXISTS peers (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  name TEXT NOT NULL,
  attempt_id TEXT REFERENCES attempts(id) ON DELETE SET NULL,
  worktree TEXT NOT NULL, branch TEXT, route TEXT,
  status TEXT NOT NULL DEFAULT '',
  owner_pid INTEGER NOT NULL, owner_start INTEGER NOT NULL,
  last_read INTEGER NOT NULL,
  started_at INTEGER NOT NULL,
  left_at INTEGER);
CREATE UNIQUE INDEX IF NOT EXISTS peers_live_name
  ON peers(project_id, lower(name)) WHERE left_at IS NULL;

CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL,
  thread_id TEXT REFERENCES threads(id) ON DELETE CASCADE,
  sender TEXT NOT NULL, sender_name TEXT NOT NULL,
  recipient TEXT NOT NULL, recipient_name TEXT NOT NULL,
  via TEXT NOT NULL DEFAULT 'mailbox' CHECK (via IN ('mailbox','handoff','user')),
  body TEXT NOT NULL,
  sent_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_room ON messages(project_id, id);

CREATE TABLE IF NOT EXISTS peer_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  peer_id TEXT NOT NULL REFERENCES peers(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('joined','left','status','route')),
  text TEXT NOT NULL DEFAULT '',
  at INTEGER NOT NULL);
"#;

/// The room on its own, for `mailbox.sqlite3` when the conversation store is switched off.
/// Same columns, without the foreign keys that only mean something beside a thread.
pub const ROOM_SCHEMA: &str = concat!(
    "PRAGMA journal_mode=WAL;",
    r#"
CREATE TABLE IF NOT EXISTS peers (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  name TEXT NOT NULL,
  attempt_id TEXT,
  worktree TEXT NOT NULL, branch TEXT, route TEXT,
  status TEXT NOT NULL DEFAULT '',
  owner_pid INTEGER NOT NULL, owner_start INTEGER NOT NULL,
  last_read INTEGER NOT NULL,
  started_at INTEGER NOT NULL,
  left_at INTEGER);
CREATE UNIQUE INDEX IF NOT EXISTS peers_live_name
  ON peers(project_id, lower(name)) WHERE left_at IS NULL;

CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL,
  thread_id TEXT,
  sender TEXT NOT NULL, sender_name TEXT NOT NULL,
  recipient TEXT NOT NULL, recipient_name TEXT NOT NULL,
  via TEXT NOT NULL DEFAULT 'mailbox' CHECK (via IN ('mailbox','handoff','user')),
  body TEXT NOT NULL,
  sent_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_room ON messages(project_id, id);

CREATE TABLE IF NOT EXISTS peer_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  peer_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('joined','left','status','route')),
  text TEXT NOT NULL DEFAULT '',
  at INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS agent_requests (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  thread_id TEXT,
  requester TEXT NOT NULL,
  requester_name TEXT NOT NULL,
  name TEXT NOT NULL,
  title TEXT NOT NULL,
  task TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open','started','refused','expired')),
  reason TEXT,
  seat_id TEXT,
  created_at INTEGER NOT NULL, answered_at INTEGER);
CREATE INDEX IF NOT EXISTS agent_requests_open ON agent_requests(project_id) WHERE state='open';
"#
);

/// `sqlite3_update_hook` only ever sees its own connection, so a reader in another process
/// learns what moved from these rows: `PRAGMA data_version` says *something* committed, the
/// feed says what. Triggers rather than writer discipline, because there are several writers
/// (hosts, the mailbox MCP subprocess, the app) and a forgotten notification is a stale UI.
/// The holds table, on its own so that every writer open creates it (see `open`).
const HOLDS: &str = r#"
CREATE TABLE IF NOT EXISTS holds (
  thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
  wake INTEGER NOT NULL,
  request TEXT NOT NULL,
  created_at INTEGER NOT NULL);
-- Work that stopped and is taken up again at `due` (unix seconds) without the person
-- (`chat/follow.rs`): kept so that a host that ended meanwhile does not lose it.
CREATE TABLE IF NOT EXISTS follows (
  thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
  due INTEGER NOT NULL,
  data TEXT NOT NULL);
-- The telemetry runs of attempts that were deleted, however they were (by hand, with their
-- project, by retention): telemetry names no thread, so this is the only way it can be told
-- which of its records belonged to a conversation that is gone. `reclaim` drains it.
CREATE TABLE IF NOT EXISTS gone_runs (run_id TEXT PRIMARY KEY);
CREATE TRIGGER IF NOT EXISTS gone_runs_attempt AFTER DELETE ON attempts
  WHEN old.run_id IS NOT NULL BEGIN
  INSERT OR IGNORE INTO gone_runs (run_id) VALUES (old.run_id); END;
"#;

const TRIGGERS: &str = r#"
CREATE TRIGGER IF NOT EXISTS ch_threads_i AFTER INSERT ON threads BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('threads',new.id,new.id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_threads_u AFTER UPDATE ON threads BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('threads',new.id,new.id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_turns_i AFTER INSERT ON turns BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('turns',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_turns_u AFTER UPDATE ON turns BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('turns',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_seats_i AFTER INSERT ON seats BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    SELECT 'seats',new.id,thread_id,new.started_at FROM turns WHERE id=new.turn_id; END;
CREATE TRIGGER IF NOT EXISTS ch_seats_u AFTER UPDATE ON seats BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    SELECT 'seats',new.id,thread_id,new.started_at FROM turns WHERE id=new.turn_id; END;
CREATE TRIGGER IF NOT EXISTS ch_attempts_i AFTER INSERT ON attempts BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    SELECT 'attempts',new.id,t.thread_id,new.started_at FROM seats s JOIN turns t ON t.id=s.turn_id
    WHERE s.id=new.seat_id; END;
CREATE TRIGGER IF NOT EXISTS ch_attempts_u AFTER UPDATE ON attempts BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    SELECT 'attempts',new.id,t.thread_id,new.started_at FROM seats s JOIN turns t ON t.id=s.turn_id
    WHERE s.id=new.seat_id; END;
CREATE TRIGGER IF NOT EXISTS ch_items_i AFTER INSERT ON items BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('items',new.id,new.thread_id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_items_u AFTER UPDATE ON items BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('items',new.id,new.thread_id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_prompts_i AFTER INSERT ON prompts BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('prompts',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_prompts_u AFTER UPDATE ON prompts BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('prompts',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_controls_i AFTER INSERT ON controls BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('controls',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_patches_i AFTER INSERT ON patches BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    SELECT 'patches',new.id,thread_id,0 FROM turns WHERE id=new.turn_id; END;
CREATE TRIGGER IF NOT EXISTS ch_messages_i AFTER INSERT ON messages BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('messages',new.id,new.thread_id,new.sent_at); END;
CREATE TRIGGER IF NOT EXISTS ch_messages_r AFTER UPDATE OF reactions ON messages BEGIN
  INSERT INTO changes (tbl,row,thread_id,at)
    VALUES ('messages',new.id,new.thread_id,new.sent_at); END;
CREATE TRIGGER IF NOT EXISTS ch_peers_i AFTER INSERT ON peers BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('peers',new.id,NULL,new.started_at); END;
CREATE TRIGGER IF NOT EXISTS ch_peers_u AFTER UPDATE ON peers BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('peers',new.id,NULL,new.started_at); END;
"#;

/// What the desktop client is allowed to read. Base tables are free to change underneath
/// these; `VIEW_API` is the number that says whether they did. `orochi threads` reads the
/// same views from a terminal, which is what keeps the contract honest — a screen that
/// cannot be produced from a view means the view is missing something.
///
/// Liveness is deliberately *not* decided here: SQLite cannot ask whether a pid is alive, so
/// the views expose `host_pid` / `host_start` and the reader applies `process::alive`, the
/// same judgement `mailbox::prune` makes.
static VIEWS: crate::storage::Views = crate::storage::Views::new(
    r#"
DROP VIEW IF EXISTS v_projects;
CREATE VIEW v_projects AS
SELECT p.id, p.root, p.name, p.pinned, p.collapsed, p.hidden_at,
       (SELECT count(*) FROM threads t WHERE t.project_id=p.id AND t.archived_at IS NULL) AS threads,
       (SELECT count(*) FROM threads t JOIN turns tn ON tn.thread_id=t.id
         WHERE t.project_id=p.id AND tn.state IN ('queued','running')) AS active,
       (SELECT count(*) FROM threads t JOIN prompts pr ON pr.thread_id=t.id
         WHERE t.project_id=p.id AND pr.answer IS NULL) AS asking,
       (SELECT max(t.updated_at) FROM threads t WHERE t.project_id=p.id) AS updated_at,
       lower(p.name) AS sort_key
FROM projects p;

DROP VIEW IF EXISTS v_sidebar;
CREATE VIEW v_sidebar AS
SELECT t.id, t.project_id, p.name AS project, p.root AS project_root, lower(p.name) AS project_sort,
       p.pinned AS project_pinned, p.collapsed AS project_collapsed,
       t.title, t.cwd, t.branch, t.origin, t.pinned, t.archived_at, t.updated_at,
       t.cwd <> p.root AS worktree,
       h.kind AS host_kind, h.pid AS host_pid, h.start AS host_start,
       (SELECT count(*) FROM turns tn WHERE tn.thread_id=t.id AND tn.state='running') AS running,
       (SELECT count(*) FROM turns tn WHERE tn.thread_id=t.id AND tn.state='queued') AS queued,
       (SELECT count(*) FROM prompts pr WHERE pr.thread_id=t.id AND pr.answer IS NULL) AS asking,
       (SELECT count(*) FROM seats s JOIN turns tn ON tn.id=s.turn_id
         WHERE tn.thread_id=t.id AND s.ended_at IS NULL) AS seats,
       (SELECT tn.state FROM turns tn WHERE tn.thread_id=t.id AND tn.brain_check=0
         ORDER BY tn.ordinal DESC LIMIT 1) AS last_state,
       (SELECT i.id FROM items i JOIN turns tn ON tn.id=i.turn_id WHERE i.thread_id=t.id
          AND (tn.brain_check=0 OR i.kind='brain_check_report') ORDER BY i.id DESC LIMIT 1) AS last_item,
       COALESCE((SELECT u.last_seen_item FROM ui_state u WHERE u.thread_id=t.id),0) AS last_seen_item,
       (SELECT i.text FROM items i
          JOIN attempts a ON a.id=i.attempt_id JOIN seats s ON s.id=a.seat_id
          JOIN turns tn ON tn.id=s.turn_id
         WHERE tn.thread_id=t.id AND tn.state='running'
           AND (s.lead=1 OR (s.background=0 AND s.origin='user-channel'))
           AND i.kind='tool_call' AND i.status='in_progress'
         ORDER BY i.id DESC LIMIT 1) AS doing,
       (SELECT count(*) FROM seats s JOIN turns tn ON tn.id=s.turn_id
         WHERE tn.thread_id=t.id AND s.background=1 AND s.ended_at IS NULL) AS background,
       (SELECT min(tn.started_at) FROM turns tn
         WHERE tn.thread_id=t.id AND tn.state='running') AS running_since,
       t.overrides,
       (SELECT a.agent || char(31) || a.provider FROM attempts a
          JOIN seats s ON s.id=a.seat_id JOIN turns tn ON tn.id=s.turn_id
         WHERE tn.thread_id=t.id
           AND (s.lead=1 OR (s.background=0 AND s.origin='user-channel'))
         ORDER BY a.started_at DESC LIMIT 1) AS lead_route,
       (SELECT count(*) FROM v_mentions mn WHERE mn.thread_id=t.id) AS mentions
FROM threads t JOIN projects p ON p.id=t.project_id
LEFT JOIN hosts h ON h.thread_id=t.id;

DROP VIEW IF EXISTS v_timeline;
CREATE VIEW v_timeline AS
SELECT i.thread_id, i.id AS seq, i.turn_id, tn.ordinal AS turn_ordinal,
       i.attempt_id, s.id AS seat_id, s.ordinal AS lane, s.role, s.lead, s.read_only, s.phase,
       a.agent, a.provider, a.model, a.reasoning,
       i.kind, i.status, i.key, i.text, i.data, i.truncated,
       i.created_at, i.updated_at,
       (SELECT count(*) FROM patches pa WHERE pa.item_id=i.id) AS patches,
       tn.origin AS turn_origin, s.member
FROM items i
JOIN turns tn ON tn.id=i.turn_id
LEFT JOIN attempts a ON a.id=i.attempt_id
LEFT JOIN seats s ON s.id=COALESCE(a.seat_id, i.seat_id)
WHERE tn.brain_check=0 OR i.kind='brain_check_report';

DROP VIEW IF EXISTS v_media;
CREATE VIEW v_media AS
SELECT i.id AS seq, i.thread_id, i.turn_id, i.created_at,
       m.sha, m.mime, m.bytes, m.name, m.kind, m.kept
FROM items i
JOIN media m ON m.thread_id=i.thread_id AND m.sha=json_extract(i.data,'$.sha')
WHERE i.kind='media';

DROP VIEW IF EXISTS v_room;
CREATE VIEW v_room AS
SELECT m.project_id, m.thread_id, m.id AS seq, 'message' AS kind,
       m.sender_name AS who, m.recipient_name AS whom, m.via, m.body AS text, m.sent_at AS at,
       a.agent, a.model, s.role, a.provider,
       m.parent, m.member, m.mentions, m.broadcast, m.reactions
FROM messages m
LEFT JOIN peers pe ON pe.id=m.sender
LEFT JOIN attempts a ON a.peer_id=pe.id
LEFT JOIN seats s ON s.id=a.seat_id
UNION ALL
SELECT pe.project_id, NULL AS thread_id, e.id AS seq, e.kind,
       pe.name AS who, NULL AS whom, 'mailbox' AS via, e.text, e.at,
       a.agent, a.model, s.role, a.provider,
       NULL, NULL, NULL, 0, NULL
FROM peer_events e
JOIN peers pe ON pe.id=e.peer_id
LEFT JOIN attempts a ON a.peer_id=pe.id
LEFT JOIN seats s ON s.id=a.seat_id;

DROP VIEW IF EXISTS v_roster;
CREATE VIEW v_roster AS
SELECT s.id AS seat_id, tn.thread_id, s.turn_id, s.ordinal, s.role, s.lead, s.read_only,
       s.phase, s.stage, s.wave, s.part_id, s.workspace, s.state, s.started_at, s.ended_at,
       a.id AS attempt_id, a.n, a.agent, a.provider, a.model, a.reasoning, a.mode, a.resumed,
       a.outcome, a.error_kind, a.usage, a.run_id,
       pe.name AS peer, pe.status AS peer_status, pe.left_at AS peer_left_at,
       COALESCE((SELECT i.text FROM items i WHERE i.attempt_id=a.id AND i.kind='tool_call'
         AND i.status='in_progress' ORDER BY i.id DESC LIMIT 1),
         -- A helper that has not begun; the lead's wait is among its start steps.
         CASE WHEN a.id IS NULL AND s.background AND s.ended_at IS NULL AND
           (SELECT w.text FROM items w WHERE w.seat_id=s.id AND w.kind='stage'
             ORDER BY w.id DESC LIMIT 1)='memory' THEN 'Waiting for free memory' END) AS doing,
       (SELECT i.data FROM items i WHERE i.attempt_id=a.id AND i.kind='context'
         ORDER BY i.id DESC LIMIT 1) AS context,
       s.title, s.background, s.origin AS seat_origin, s.result IS NOT NULL AS reported,
       s.member, s.continues, s.manager, s.org_role
FROM seats s
JOIN turns tn ON tn.id=s.turn_id
LEFT JOIN attempts a ON a.seat_id=s.id
  AND a.n=(SELECT max(a2.n) FROM attempts a2 WHERE a2.seat_id=s.id)
LEFT JOIN peers pe ON pe.id=a.peer_id;

DROP VIEW IF EXISTS v_live_seats;
CREATE VIEW v_live_seats AS
SELECT r.seat_id, r.thread_id, t.project_id, r.turn_id, r.ordinal, r.role, r.lead, r.read_only,
       r.title, r.background, r.seat_origin, r.state, r.started_at, r.agent, r.model,
       r.reasoning, r.doing, r.usage, h.pid AS host_pid, h.start AS host_start, r.provider
FROM v_roster r
JOIN threads t ON t.id=r.thread_id
LEFT JOIN hosts h ON h.thread_id=r.thread_id
WHERE r.ended_at IS NULL;

DROP VIEW IF EXISTS v_live_tasks;
CREATE VIEW v_live_tasks AS
SELECT i.id AS item_id, i.thread_id, t.project_id, i.turn_id, a.seat_id, s.role, i.key,
       COALESCE(json_extract(i.data,'$.title'), NULLIF(i.text,'')) AS title,
       i.created_at AS started_at,
       (SELECT count(*) FROM items c WHERE c.attempt_id=i.attempt_id
         AND json_extract(c.data,'$.parent')=i.key) AS calls,
       (SELECT COALESCE(json_extract(c.data,'$.detail'), json_extract(c.data,'$.title'))
          FROM items c WHERE c.attempt_id=i.attempt_id AND json_extract(c.data,'$.parent')=i.key
           AND c.status IN ('pending','in_progress') ORDER BY c.id DESC LIMIT 1) AS doing,
       h.pid AS host_pid, h.start AS host_start
-- From the seats at work, few, and not from every call an agent ever left open.
FROM seats s
CROSS JOIN attempts a ON a.seat_id=s.id
CROSS JOIN items i ON i.attempt_id=a.id
JOIN threads t ON t.id=i.thread_id
LEFT JOIN hosts h ON h.thread_id=i.thread_id
WHERE i.kind='tool_call' AND i.status IN ('pending','in_progress') AND s.ended_at IS NULL
  AND (json_extract(i.data,'$.subagent')
       OR json_extract(i.data,'$.tool_name') IN ('Task','Agent')
       OR EXISTS (SELECT 1 FROM items c WHERE c.attempt_id=i.attempt_id
                   AND json_extract(c.data,'$.parent')=i.key));

DROP VIEW IF EXISTS v_turn_files;
CREATE VIEW v_turn_files AS
SELECT pa.turn_id, tn.thread_id, pa.path,
       sum(pa.added) AS added, sum(pa.removed) AS removed,
       count(*) AS revisions, max(pa.id) AS latest_patch,
       (SELECT change FROM patches p2 WHERE p2.turn_id=pa.turn_id AND p2.path=pa.path
         ORDER BY p2.id DESC LIMIT 1) AS change
FROM patches pa JOIN turns tn ON tn.id=pa.turn_id
GROUP BY pa.turn_id, pa.path;

DROP VIEW IF EXISTS v_open_prompts;
CREATE VIEW v_open_prompts AS
SELECT pr.id, pr.thread_id, t.title AS thread_title, p.name AS project,
       pr.turn_id, pr.attempt_id, pr.item_id, pr.kind, pr.request, pr.created_at,
       pr.expires_at, a.agent, a.model, s.role, i.text AS tool_text, i.data AS tool_data,
       s.read_only, s.lead
FROM prompts pr
JOIN threads t ON t.id=pr.thread_id
JOIN projects p ON p.id=t.project_id
LEFT JOIN attempts a ON a.id=pr.attempt_id
LEFT JOIN seats s ON s.id=a.seat_id
LEFT JOIN items i ON i.id=pr.item_id
WHERE pr.answer IS NULL;

DROP VIEW IF EXISTS v_board;
CREATE VIEW v_board AS
SELECT pt.turn_id, tn.thread_id, pt.id, pt.brief, pt.paths, pt.after, pt.wave, pt.unit,
       pt.state, pt.strays,
       (SELECT s.id FROM seats s WHERE s.turn_id=pt.turn_id AND s.part_id=pt.id LIMIT 1) AS seat_id
FROM parts pt JOIN turns tn ON tn.id=pt.turn_id;

DROP VIEW IF EXISTS v_routines;
DROP VIEW IF EXISTS v_firings;
CREATE VIEW v_firings AS
SELECT f.id AS firing_id, f.routine_id, r.name, r.thread_id, f.due_at, f.started_at,
       f.turn_id, f.skipped,
       CASE WHEN EXISTS (SELECT 1 FROM holds h WHERE h.thread_id=r.thread_id
           AND CASE WHEN json_valid(h.request) THEN json_extract(h.request,'$.checkpoint.turn') END=tn.id)
         THEN 'held' ELSE tn.state END AS turn_state
FROM firings f JOIN routines r ON r.id=f.routine_id LEFT JOIN turns tn ON tn.id=f.turn_id;

CREATE VIEW v_routines AS
SELECT r.id AS routine_id, r.thread_id, t.title AS thread_title, r.name, r.instruction,
       r.schedule, r.watch, r.every_secs, r.access, r.notify, r.catch_up, r.made_by,
       r.expires_at, r.paused, r.next_at, r.last_at, r.created_at, r.proposed, r.member,
       (SELECT f.skipped FROM firings f WHERE f.routine_id=r.id ORDER BY f.id DESC LIMIT 1)
         AS last_skipped,
       (SELECT CASE WHEN r.id GLOB 'brain-check-*' AND f.settled=1
                         AND f.skipped IS NULL AND v.turn_state='completed'
                    THEN CASE WHEN EXISTS (SELECT 1 FROM items i WHERE i.turn_id=f.turn_id
                                            AND i.kind='brain_check_report')
                              THEN 'reported' ELSE 'quiet' END
                    ELSE v.turn_state END
          FROM firings f JOIN v_firings v ON v.firing_id=f.id
          WHERE f.routine_id=r.id ORDER BY f.id DESC LIMIT 1) AS last_state
FROM routines r JOIN threads t ON t.id=r.thread_id;

DROP VIEW IF EXISTS v_notified_threads;
CREATE VIEW v_notified_threads AS
SELECT n.thread_id, count(*) AS count
FROM notices n JOIN work_notices w ON w.notice_id=n.id
WHERE n.read_at IS NULL AND (n.mac='sent' OR n.phone='accepted') AND n.thread_id IS NOT NULL
GROUP BY n.thread_id;

DROP VIEW IF EXISTS v_residents;
CREATE VIEW v_residents AS
SELECT rs.thread_id, rs.name, rs.home, rs.instruction, rs.access, rs.paused, rs.created_at,
       (SELECT min(r.next_at) FROM routines r WHERE r.thread_id=rs.thread_id AND r.paused=0)
         AS next_at,
       (SELECT count(*) FROM routines r WHERE r.thread_id=rs.thread_id) AS routines,
       (SELECT count(*) FROM prompts pr WHERE pr.thread_id=rs.thread_id AND pr.answer IS NULL)
         AS asking,
       EXISTS(SELECT 1 FROM turns tn WHERE tn.thread_id=rs.thread_id AND tn.state='running')
         AS working
FROM residents rs;

DROP VIEW IF EXISTS v_notices;
CREATE VIEW v_notices AS
SELECT n.id AS notice_id, n.kind, n.thread_id, t.title AS thread_title, n.routine_id,
       n.prompt_id, n.title, n.body, n.mac, n.phone, n.created_at, n.read_at
FROM notices n LEFT JOIN threads t ON t.id=n.thread_id;

DROP VIEW IF EXISTS v_merges;
CREATE VIEW v_merges AS
SELECT m.id AS merge_id, m.thread_id, m.workspace, m.n, m.state,
       json_extract(m.trial,'$.root') AS root,
       json_extract(m.trial,'$.files') AS files,
       json_extract(m.trial,'$.overlap') AS overlap,
       json_extract(m.trial,'$.conflicts') AS conflicts,
       json_extract(m.trial,'$.checks') AS checks,
       json_extract(m.trial,'$.error') AS error,
       m.created_at, m.updated_at
FROM merges m;

DROP VIEW IF EXISTS v_team;
CREATE VIEW v_team AS
SELECT w.id AS workspace_id, w.thread_id, w.name, w.title, w.root, w.base, w.state, w.closed,
       w.created_at, w.closed_at, w.seat_id,
       r.state AS seat_state, a.agent, a.model, a.reasoning, r.started_at, r.ended_at,
       a.usage, r.result IS NOT NULL AS reported,
       (SELECT d.doing FROM v_roster d WHERE d.seat_id=w.seat_id) AS doing,
       (SELECT m.id FROM merges m WHERE m.thread_id=w.thread_id AND m.workspace=w.name
          AND m.created_at>=w.created_at ORDER BY m.n DESC LIMIT 1) AS trial_id,
       (SELECT m.state FROM merges m WHERE m.thread_id=w.thread_id AND m.workspace=w.name
          AND m.created_at>=w.created_at ORDER BY m.n DESC LIMIT 1) AS trial_state,
       (SELECT count(*) FROM merges m WHERE m.thread_id=w.thread_id AND m.workspace=w.name
          AND m.created_at>=w.created_at) AS trials,
       r.manager, r.org_role
FROM workspaces w
-- Not `v_roster`, which an outer join makes whole first: every agent there ever was.
LEFT JOIN seats r ON r.id=w.seat_id
LEFT JOIN attempts a ON a.seat_id=r.id
  AND a.n=(SELECT max(a2.n) FROM attempts a2 WHERE a2.seat_id=r.id);

DROP VIEW IF EXISTS v_mentions;
CREATE VIEW v_mentions AS
SELECT m.id AS message_id, m.thread_id, t.project_id, t.title AS thread_title, p.name AS project,
       m.sender_name AS who, m.member, m.parent, m.body AS text, m.sent_at AS at
FROM messages m
JOIN threads t ON t.id=m.thread_id
JOIN projects p ON p.id=t.project_id
-- An assignment is an instruction to a member, even where it says to ask the user.
WHERE m.mentions IS NOT NULL AND m.sender<>'user' AND m.via<>'handoff'
  AND EXISTS (SELECT 1 FROM json_each(m.mentions) j WHERE lower(j.value)='you')
  AND m.id > COALESCE((SELECT u.seen_mention FROM ui_state u WHERE u.thread_id=m.thread_id),0);

DROP VIEW IF EXISTS v_members;
CREATE VIEW v_members AS
SELECT l.thread_id, l.member AS name, l.seat_id, l.turn_id, l.role, l.read_only, l.state,
       l.agent, l.provider, l.model, l.reasoning, l.doing, l.usage, l.reported,
       l.started_at AS seat_started_at, l.ended_at,
       l.ended_at IS NULL AS live,
       -- By the member's name, few seats, and not all the conversation's once per member.
       (SELECT min(f.started_at) FROM seats f JOIN turns ft ON ft.id=f.turn_id
         WHERE ft.thread_id=l.thread_id AND f.member=l.member) AS started_at,
       (SELECT count(*) FROM seats f JOIN turns ft ON ft.id=f.turn_id
         WHERE ft.thread_id=l.thread_id AND f.member=l.member) AS seats,
       -- What it is on, or did last: a member does one piece after another.
       l.title AS title,
       (SELECT f.area FROM seats f WHERE f.id=l.seat_id) AS area,
       (SELECT count(*) FROM messages m WHERE m.thread_id=l.thread_id
         AND lower(m.member)=lower(l.member) AND m.via<>'handoff') AS replies,
       (SELECT max(m.sent_at) FROM messages m WHERE m.thread_id=l.thread_id
         AND lower(m.member)=lower(l.member)) AS last_reply_at,
       (SELECT w.state FROM workspaces w WHERE w.thread_id=l.thread_id
         AND lower(w.name)=lower(l.member) ORDER BY w.created_at DESC LIMIT 1) AS workspace_state,
       (SELECT mg.state FROM merges mg WHERE mg.thread_id=l.thread_id
         AND lower(mg.workspace)=lower(l.member) ORDER BY mg.created_at DESC LIMIT 1) AS trial_state,
       CASE
         WHEN EXISTS (SELECT 1 FROM prompts pr JOIN attempts a ON a.id=pr.attempt_id
                       JOIN seats s2 ON s2.id=a.seat_id JOIN turns t2 ON t2.id=s2.turn_id
                      WHERE pr.thread_id=l.thread_id AND t2.thread_id=l.thread_id
                        AND s2.member=l.member AND pr.answer IS NULL)
           THEN 'asking'
         WHEN EXISTS (SELECT 1 FROM v_mentions mn WHERE mn.thread_id=l.thread_id
                       AND lower(mn.member)=lower(l.member)) THEN 'mention'
         WHEN EXISTS (SELECT 1 FROM workspaces w WHERE w.thread_id=l.thread_id
                       AND lower(w.name)=lower(l.member) AND w.state='open') THEN 'worktree'
         WHEN (SELECT mg.state FROM merges mg WHERE mg.thread_id=l.thread_id
                AND lower(mg.workspace)=lower(l.member)
                ORDER BY mg.created_at DESC LIMIT 1)='clean' THEN 'trial'
       END AS needs,
       l.manager, l.org_role
FROM v_roster l
WHERE l.member IS NOT NULL
  AND l.seat_id=(SELECT f.id FROM seats f JOIN turns ft ON ft.id=f.turn_id
                  WHERE ft.thread_id=l.thread_id AND f.member=l.member ORDER BY f.started_at DESC, f.ordinal DESC LIMIT 1);

DROP VIEW IF EXISTS v_route;
CREATE VIEW v_route AS
SELECT a.id AS attempt_id, tn.thread_id, s.turn_id, s.id AS seat_id, s.role,
       a.n, a.agent, a.provider, a.model, a.reasoning, a.mode, a.resumed,
       a.considered, a.run_id, a.outcome, a.error_kind, a.error, a.checks, a.usage,
       a.started_at, a.ended_at
FROM attempts a JOIN seats s ON s.id=a.seat_id JOIN turns tn ON tn.id=s.turn_id;
"#,
);
