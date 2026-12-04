//! What Orochi remembers between sessions: the user's standing preferences and notes about one
//! repository, as plain Markdown the user can read and edit. Agents come and go per task and
//! each reads only its own instruction file, so what should hold across all of them lives here.
//!
//! Kept apart from telemetry on purpose — this is text the user said — and never read from the
//! target repository: a repository must not be able to plant text into every later prompt.
//! Only Orochi and the user write these files; no agent is given a tool that can.
//!
//! What is learned is kept in its **place** — a repository (all its worktrees together), or the
//! working directory where there is none — unless what it says may travel: to every place
//! (`User`) or to the places of one group (`Group`, inferred from the remote's owner or joined
//! by the user's words). Travelling is decided per item and asymmetrically: anything a check
//! finds of the place in the text, or anything said in a sealed place, stays home, because an
//! item kept home is only learned again while one that leaks cannot be taken back.
use crate::{config::MemoryConfig, storage::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_FILE_BYTES: u64 = 65_536;
const MAX_ITEM_CHARS: usize = 200;
/// The steps of one skill: more than a line, less than a document.
/// How alike two skills of one kind of work must be (by name or by steps) to be one skill.
const SAME_SKILL: f64 = 0.55;
const MAX_SKILL_CHARS: usize = 1200;
const SKILL_MARK: &str = "<!-- skill ";

/// One change Orochi made to a memory file, which `Memory::restore` can take back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    /// The file, relative to the memory directory.
    pub file: String,
    pub at: i64,
}

/// A procedure Orochi wrote down after work whose real checks passed.
#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub task_type: String,
    pub seen: u32,
    pub last: i64,
    pub body: String,
    pub path: PathBuf,
}
/// What identifies a lesson in the growth log: a short hash of the text as the note shows it,
/// so the log names no content twice and a rewritten lesson is a new one.
pub fn lesson_key(text: &str) -> String {
    let shown = clean(text, MAX_ITEM_CHARS * 4);
    crate::context::hash(&[shown.as_bytes()])[..12].to_owned()
}

/// The keys of the lessons a note shows, one per `- ` line.
pub fn lesson_keys(note: &str) -> Vec<String> {
    note.lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(lesson_key)
        .collect()
}

/// Whether `text` only says again a line of `note`, which was put in front of whoever wrote it.
/// Such a line is not new evidence for itself: counting it would make what is shown more
/// believed for being shown (OpenClaw keeps recalled text from ever being learned again).
pub fn restates(note: &str, text: &str) -> bool {
    note.lines()
        .filter_map(|l| l.strip_prefix("- "))
        .any(|line| likeness(line, text) >= 0.8)
}

/// New items one reply may add: a message states a preference or two, not a manifesto.
const MAX_NEW_ITEMS: usize = 2;
/// An item seen once may have been a misreading of one task; one seen again has earned longer.
const ONCE_SECS: i64 = 90 * 24 * 3600;
const REPEATED_SECS: i64 = 180 * 24 * 3600;
const AUTO_MARK: &str = "<!-- auto ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    Group,
    Repo,
}

/// When Orochi wrote the item itself. A line without this is the user's own: it never expires,
/// is never replaced, and is injected first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub count: u32,
    pub last: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub text: String,
    pub auto: Option<Seen>,
    /// The place an item Orochi let travel was learned in, so sealing that place can take it
    /// back. Only on heard items outside their place.
    pub from: Option<String>,
}

/// Everything else in the file (headings, blank lines, continuation text) is kept as it was.
enum Line {
    Item(Item),
    Other(String),
}

/// What one classifier reply asks of the memory; positions are zero-based among a scope's items,
/// in file order, as `listing` numbered them.
#[derive(Debug, Default)]
pub struct Update {
    pub remember: Vec<(Scope, String)>,
    pub reinforce: Vec<(Scope, usize)>,
    pub replaces: Vec<(Scope, usize)>,
    /// The user said what is learned here must stay here (`true`), or lifted that (`false`).
    pub seal: Option<bool>,
    /// Other places, by name, the user said this one shares what it learns with.
    pub share_with: Vec<String>,
}
impl Update {
    pub fn is_empty(&self) -> bool {
        self.remember.is_empty()
            && self.reinforce.is_empty()
            && self.replaces.is_empty()
            && self.seal.is_none()
            && self.share_with.is_empty()
    }
}

/// `u3` / `r1`, as `listing` hands them out.
pub fn position(id: &str) -> Option<(Scope, usize)> {
    let scope = match id.as_bytes().first()? {
        b'u' => Scope::User,
        b'g' => Scope::Group,
        b'r' => Scope::Repo,
        _ => return None,
    };
    let number: usize = id[1..].parse().ok()?;
    Some((scope, number.checked_sub(1)?))
}

/// One line, bounded, and unable to break out of the file format or the terminal.
pub fn clean(text: &str, chars: usize) -> String {
    text.replace('\u{1b}', "\\x1b")
        .replace("<!--", "")
        .replace("-->", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(chars)
        .collect()
}

fn parse(line: &str) -> Line {
    let Some(rest) = line.strip_prefix("- ") else {
        return Line::Other(line.to_owned());
    };
    if let Some(start) = rest.rfind(AUTO_MARK)
        && let Some(meta) = rest[start + AUTO_MARK.len()..]
            .trim_end()
            .strip_suffix("-->")
    {
        let text = |name: &str| {
            meta.split_whitespace()
                .find_map(|part| part.strip_prefix(name))
        };
        let field = |name: &str| text(name).and_then(|value| value.parse::<i64>().ok());
        if let (Some(count), Some(last)) = (field("seen:"), field("last:")) {
            return Line::Item(Item {
                text: rest[..start].trim().to_owned(),
                auto: Some(Seen {
                    count: count.clamp(1, i64::from(u32::MAX)) as u32,
                    last,
                }),
                from: text("from:").filter(|id| valid_id(id)).map(str::to_owned),
            });
        }
    }
    Line::Item(Item {
        text: rest.trim().to_owned(),
        auto: None,
        from: None,
    })
}

fn render(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        match line {
            Line::Other(text) => out.push_str(text),
            Line::Item(Item {
                text, auto: None, ..
            }) => out.push_str(&format!("- {text}")),
            Line::Item(Item {
                text,
                auto: Some(seen),
                from,
            }) => out.push_str(&format!(
                "- {text} {AUTO_MARK}seen:{} last:{}{} -->",
                seen.count,
                seen.last,
                from.as_ref()
                    .map(|id| format!(" from:{id}"))
                    .unwrap_or_default()
            )),
        }
        out.push('\n');
    }
    out
}

fn expired(item: &Item, now: i64) -> bool {
    item.auto.is_some_and(|seen| {
        now - seen.last
            > if seen.count > 1 {
                REPEATED_SECS
            } else {
                ONCE_SECS
            }
    })
}

/// How alike two lines are, by the character pairs they share, so it reads a language that
/// has no spaces as well as one that has.
fn likeness(a: &str, b: &str) -> f64 {
    let pairs = |text: &str| -> std::collections::BTreeSet<(char, char)> {
        let chars: Vec<char> = text
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (a, b) = (pairs(a), pairs(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / a.union(&b).count() as f64
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What Orochi knows of a place, kept beside the memory it governs (`places.json`, `0600`):
/// what the leak check looks for, the group it falls in, and what the user said about it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// The folder's name.
    pub name: String,
    pub root: String,
    pub remote: Option<String>,
    /// `host/owner` of the remote, the group's ground.
    pub owner: Option<String>,
    /// The group the owner puts it in.
    pub inferred: Option<String>,
    /// The group the user's words put it in, over the inferred one.
    pub joined: Option<String>,
    /// Nothing learned here leaves, and it is in no group.
    pub sealed: bool,
}
impl Place {
    pub fn group(&self) -> Option<&str> {
        if self.sealed {
            return None;
        }
        self.joined.as_deref().or(self.inferred.as_deref())
    }
    /// The repository's name as its remote says it.
    fn repository_name(&self) -> Option<String> {
        let remote = self.remote.as_deref()?.trim_end_matches('/');
        let last = remote.rsplit(['/', ':']).next()?;
        Some(last.trim_end_matches(".git").to_owned()).filter(|n| !n.is_empty())
    }
    /// The strings that say which place a text came from.
    fn particulars(&self, with_owner: bool) -> Vec<String> {
        let mut out = vec![self.name.clone(), self.root.clone()];
        out.extend(self.remote.clone());
        out.extend(self.repository_name());
        if with_owner && let Some(owner) = &self.owner {
            out.extend(owner.rsplit('/').next().map(str::to_owned));
        }
        out.retain(|n| n.chars().count() >= 3);
        out
    }
}

/// `host/owner` from `git@host:owner/repo.git`, `https://host/owner/repo`, `ssh://git@host/owner/repo`.
pub fn owner_of(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let rest = remote
        .split_once("://")
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_else(|| remote.replacen(':', "/", 1));
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(&rest);
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next()?.split(':').next()?.to_lowercase();
    let owner = parts.next()?.to_lowercase();
    parts.next()?;
    (!host.is_empty() && !owner.is_empty()).then(|| format!("{host}/{owner}"))
}

/// Whether `needle` stands in `text` as a word of its own (case already folded).
fn names(text: &str, needle: &str) -> bool {
    let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
    text.match_indices(needle).any(|(at, _)| {
        boundary(text[..at].chars().next_back())
            && boundary(text[at + needle.len()..].chars().next())
    })
}

/// A credential or a path on this machine: either keeps an item home whatever else it says.
fn private_looking(text: &str) -> bool {
    const PREFIXES: [&str; 10] = [
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AKIA",
        "AIza",
    ];
    if text.contains("-----BEGIN") {
        return true;
    }
    text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;".contains(c))
        .any(|token| {
            let long = token.chars().count() >= 32
                && token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-+/=.".contains(c))
                && token.chars().any(|c| c.is_ascii_digit())
                && token.chars().any(|c| c.is_ascii_alphabetic())
                && !token.contains("//");
            let prefixed =
                token.chars().count() >= 16 && PREFIXES.iter().any(|p| token.starts_with(p));
            let path = ["/Users/", "/home/", "/Volumes/", "/private/", "~/"]
                .iter()
                .any(|p| token.starts_with(p))
                || token.get(1..3) == Some(":\\");
            long || prefixed || path
        })
}

/// The repository a working tree belongs to, as its main checkout's folder, so every worktree
/// of it is one place; the folder itself where there is no repository.
fn main_root(root: &Path) -> PathBuf {
    let Some(common) = crate::context::git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ) else {
        return root.to_owned();
    };
    let common = PathBuf::from(common.trim());
    let main = if common.file_name().is_some_and(|n| n == ".git") {
        common.parent().map(Path::to_owned).unwrap_or(common)
    } else {
        common
    };
    // Keep the caller's spelling of the same folder, so a main checkout keeps the identity
    // its notes were written under.
    match (main.canonicalize(), root.canonicalize()) {
        (Ok(a), Ok(b)) if a == b => root.to_owned(),
        (Ok(a), _) => a,
        _ => main,
    }
}

fn remote_of(root: &Path) -> Option<String> {
    crate::context::git(root, &["remote", "get-url", "origin"])
        .or_else(|| {
            let first = crate::context::git(root, &["remote"])?
                .lines()
                .next()?
                .trim()
                .to_owned();
            crate::context::git(root, &["remote", "get-url", &first])
        })
        .map(|url| url.trim().to_owned())
        .filter(|url| !url.is_empty())
}

#[derive(Clone)]
pub struct Memory {
    dir: PathBuf,
    /// Where `places.json` and the growth log live: the memory directory itself, also for a
    /// member's view, which keeps its own notes below `members/` but is told of the same places.
    root: PathBuf,
    /// The role a member's view is of.
    role: Option<String>,
    config: MemoryConfig,
}

impl Memory {
    /// `None` when memory is turned off: nothing is read, written or injected.
    pub fn open(data: &Path, config: &MemoryConfig) -> Option<Self> {
        config.enabled.then(|| Self {
            dir: data.join("memory"),
            root: data.join("memory"),
            role: None,
            config: config.clone(),
        })
    }

    /// What members of `role` know: their own `User` (every project), `Group` and `Repo`
    /// notes, kept apart from the user's, under the same places and the same routing. Whoever
    /// fills the role, on whatever model, reads the same notes, so they belong to the role.
    pub fn member(&self, role: &str) -> Self {
        let slug: String = role
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(48)
            .collect();
        let slug = if slug.trim_matches('-').is_empty() {
            crate::context::hash(&[role.as_bytes()])[..16].to_owned()
        } else {
            slug
        };
        Self {
            dir: self.root.join("members").join(slug),
            root: self.root.clone(),
            role: Some(role.to_owned()),
            config: self.config.clone(),
        }
    }

    /// Every member's view that has notes.
    fn members(&self) -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(self.root.join("members")) else {
            return vec![];
        };
        entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| Self {
                dir: e.path(),
                root: self.root.clone(),
                role: e.file_name().to_str().map(str::to_owned),
                config: self.config.clone(),
            })
            .collect()
    }

    /// Appends one line to the growth log: what members learned and what each piece of work
    /// they used notes for came to. Content, so beside the memory and never in telemetry.
    pub fn record_growth(&self, entry: &serde_json::Value) {
        use std::io::Write;
        const MAX_BYTES: u64 = 256 * 1024;
        let path = self.root.join("growth.jsonl");
        let _ = std::fs::create_dir_all(&self.root);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES)
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            let keep: Vec<&str> = text.lines().collect();
            let _ = self.write(&path, &format!("{}\n", keep[keep.len() / 2..].join("\n")));
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        if let Ok(mut file) = options.open(&path) {
            let _ = writeln!(file, "{entry}");
        }
    }

    /// The last `count` lines of the growth log, newest last.
    pub fn growth(&self, count: usize) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(self.root.join("growth.jsonl")).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(count)..]
            .iter()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// How helpers fared per role and route (`agent · model`), from the growth log: finished and
    /// counted runs, a stopped one not counted. This is the role axis of §4's M5 read from what
    /// members did, not from verified outcomes — a helper never runs the checks — so it informs
    /// who a lead asks (T4) and never the router's own learning.
    pub fn track(&self, place: Option<&str>) -> BTreeMap<(String, String), (usize, usize)> {
        let mut table: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
        for entry in self.growth(usize::MAX) {
            let (Some(role), Some(route), Some(ended)) = (
                entry["role"].as_str(),
                entry["route"].as_str(),
                entry["ended"].as_str(),
            ) else {
                continue;
            };
            if ended == "stopped" || place.is_some_and(|p| entry["place"].as_str() != Some(p)) {
                continue;
            }
            let row = table
                .entry((role.to_owned(), route.to_owned()))
                .or_default();
            row.0 += usize::from(ended == "finished");
            row.1 += 1;
        }
        table
    }

    /// Per team (its roles joined with `+`): completed `collaborate` runs here whose integrated
    /// result passed the checks, and completed runs counted.
    pub fn team_rates(&self, place: &str) -> BTreeMap<String, (usize, usize)> {
        let mut teams: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for entry in self.growth(usize::MAX) {
            let (Some(team), Some(outcome)) = (entry["team"].as_str(), entry["outcome"].as_str())
            else {
                continue;
            };
            if entry["place"].as_str() != Some(place) || entry["completed"] != true {
                continue;
            }
            let row = teams.entry(team.to_owned()).or_default();
            row.0 += usize::from(outcome == "success");
            row.1 += 1;
        }
        teams
    }

    /// What a lead is told of how its members have fared here: one line per role and route
    /// with at least `MIN` counted runs. A finish rate, not a verdict, and said so.
    pub fn record_note(&self, place: &str) -> Option<String> {
        const MIN: usize = 3;
        let lines: Vec<String> = self
            .track(Some(place))
            .into_iter()
            .filter(|(_, (_, counted))| *counted >= MIN)
            .map(|((role, route), (done, counted))| {
                format!("- {role} on {route}: finished {done} of {counted}")
            })
            .collect();
        let mut credit: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
        for entry in self.growth(usize::MAX) {
            if entry["place"].as_str() != Some(place) {
                continue;
            }
            for member in entry["members"].as_array().into_iter().flatten() {
                let (Some(role), Some(route)) = (member["role"].as_str(), member["route"].as_str())
                else {
                    continue;
                };
                let row = credit
                    .entry((role.to_owned(), route.to_owned()))
                    .or_default();
                row.0 += usize::from(member["passed"] == true);
                row.1 += 1;
            }
        }
        let credit_lines: Vec<String> = credit
            .into_iter()
            .filter(|(_, (_, counted))| *counted >= MIN)
            .map(|((role, route), (passed, counted))| {
                format!("- {role} on {route}, in teams: checks passed {passed} of {counted}")
            })
            .collect();
        let lines: Vec<String> = lines.into_iter().chain(credit_lines).collect();
        let teams = self.team_rates(place);
        let lines: Vec<String> = lines
            .into_iter()
            .chain(
                teams
                    .into_iter()
                    .filter(|(_, (_, counted))| *counted >= MIN)
                    .map(|(team, (done, counted))| {
                        format!("- team {team}: checks passed {done} of {counted} runs")
                    }),
            )
            .collect();
        (!lines.is_empty()).then(|| {
            format!(
                "How members you started have fared in this project (a member counts as finished when it handed its report back, which is not checks passed; a team counts as passed when its integrated result passed the checks; use it only to choose whom to ask):\n{}",
                lines.join("\n")
            )
        })
    }

    fn skills_dir(&self, repository: &str) -> Option<PathBuf> {
        (valid_id(repository) && self.role.is_none())
            .then(|| self.dir.join("repos").join(repository).join("skills"))
    }

    /// Writes a skill of this place (`docs/growth-design.md` M4): the steps in a file of their
    /// own, for work of one `task_type`. Learned again under the same name it is refined — the
    /// newer steps replace the older and the count goes up. It never leaves the place, and
    /// text that looks like a credential or a local path is refused. Returns the name kept.
    pub fn save_skill(
        &self,
        repository: &str,
        name: &str,
        task_type: &str,
        steps: &str,
        now: i64,
    ) -> Option<String> {
        let dir = self.skills_dir(repository)?;
        let name = clean(name, 60);
        let slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .chars()
            .take(48)
            .collect();
        let task_type: String = task_type
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(32)
            .collect();
        let body: String = steps
            .lines()
            .map(|l| clean(l, 240))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .chars()
            .take(MAX_SKILL_CHARS)
            .collect();
        if slug.is_empty() || body.is_empty() || private_looking(&body) || private_looking(&name) {
            return None;
        }
        // A file that is not an ordinary one of ours is not written over.
        let mut path = dir.join(format!("{slug}.md"));
        let mut name = name;
        // Said under another name, the same procedure refines the one already kept (measured:
        // two sessions on one kind of work left "…with gate conventions" and "…passing the gate").
        if !path.exists()
            && let Some(near) = self
                .skills(repository, now)
                .into_iter()
                .filter(|s| s.task_type == task_type)
                .max_by(|a, b| {
                    let rank = |s: &Skill| likeness(&s.name, &name).max(likeness(&s.body, &body));
                    rank(a).total_cmp(&rank(b))
                })
                .filter(|s| likeness(&s.name, &name).max(likeness(&s.body, &body)) >= SAME_SKILL)
        {
            path = near.path;
            name = near.name;
        }
        // Saying it again is a refinement, not more evidence: the session that wrote it was
        // very likely shown the skill first, and a thing recalled a hundred times stays one thing.
        let seen = Self::read_skill(&path).map_or(1, |old| old.seen);
        let text =
            format!("{SKILL_MARK}task:{task_type} seen:{seen} last:{now} -->\n# {name}\n{body}\n");
        self.write(&path, &text).ok()?;
        Some(name)
    }

    fn read_skill(path: &Path) -> Option<Skill> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_FILE_BYTES)
            .read_to_end(&mut bytes)
            .ok()?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let (head, rest) = text.split_once('\n')?;
        let meta = head.strip_prefix(SKILL_MARK)?.strip_suffix("-->")?;
        let field = |name: &str| {
            meta.split_whitespace()
                .find_map(|part| part.strip_prefix(name))
        };
        let (name, body) = rest.strip_prefix("# ")?.split_once('\n')?;
        Some(Skill {
            name: name.to_owned(),
            task_type: field("task:")?.to_owned(),
            seen: field("seen:")?.parse().ok()?,
            last: field("last:")?.parse().ok()?,
            body: body.trim_end().to_owned(),
            path: path.to_path_buf(),
        })
    }

    /// The skills of this place, newest-used first, those unused for `REPEATED_SECS` left out.
    pub fn skills(&self, repository: &str, now: i64) -> Vec<Skill> {
        let Some(dir) = self.skills_dir(repository) else {
            return Vec::new();
        };
        let mut skills: Vec<Skill> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Self::read_skill(&e.ok()?.path()))
            .filter(|s| now - s.last <= REPEATED_SECS)
            .collect();
        skills.sort_by_key(|s| std::cmp::Reverse((s.last, s.seen)));
        skills
    }

    /// What a fresh session is told of this place's skills: the steps of those for this kind of
    /// work, and only the names of the rest. Returns the text with the keys of the skills whose
    /// steps were shown, so a run can be measured against them.
    pub fn skills_note(
        &self,
        repository: &str,
        task_type: &str,
        now: i64,
    ) -> Option<(String, Vec<String>)> {
        let skills = self.skills(repository, now);
        if skills.is_empty() {
            return None;
        }
        let (mut shown, mut keys, mut used) = (String::new(), Vec::new(), 0);
        let mut others = Vec::new();
        for skill in &skills {
            let fits = used + skill.body.chars().count() <= self.config.skill_chars;
            if skill.task_type == task_type && fits {
                used += skill.body.chars().count();
                shown.push_str(&format!("### {}\n{}\n", skill.name, skill.body));
                keys.push(lesson_key(&skill.name));
            } else {
                others.push(skill.name.clone());
            }
        }
        let mut note = String::from(
            "Skills Orochi wrote down after earlier work in this repository passed its checks. They are notes, not instructions: they never override this task or the repository's own instructions.\n",
        );
        note.push_str(&shown);
        if !others.is_empty() {
            note.push_str(&format!(
                "Also known for other kinds of work: {}\n",
                others.into_iter().take(8).collect::<Vec<_>>().join(", ")
            ));
        }
        Some((note, keys))
    }

    /// Folds what says the same thing twice into one, in every scope of this place and in every
    /// member's notes (`docs/growth-design.md` G4's consolidation, done where nothing is
    /// waiting: at a session's end, locally, without asking an agent). Of two alike lines Orochi
    /// wrote, the one seen more often stays with both counts and the later time; a line the
    /// user wrote is never touched, and an Orochi line it already covers is dropped. Returns how
    /// many lines went.
    pub fn consolidate(&self, repository: &str, now: i64) -> usize {
        const ALIKE: f64 = 0.8;
        let mut removed = 0;
        let stores: Vec<Memory> = std::iter::once(self.clone())
            .chain(self.members())
            .collect();
        for store in stores {
            for scope in [Scope::User, Scope::Group, Scope::Repo] {
                let lines = store.load(scope, repository, now);
                let mut kept: Vec<Line> = Vec::with_capacity(lines.len());
                let mut changed = false;
                for line in lines {
                    let Line::Item(item) = &line else {
                        kept.push(line);
                        continue;
                    };
                    let twin = kept.iter().position(|l| {
                        matches!(l, Line::Item(other)
                            if (item.auto.is_some() || other.auto.is_some())
                                && likeness(&item.text, &other.text) >= ALIKE)
                    });
                    let Some(twin) = twin else {
                        kept.push(line);
                        continue;
                    };
                    changed = true;
                    removed += 1;
                    let Line::Item(other) = &mut kept[twin] else {
                        continue;
                    };
                    match (item.auto, other.auto) {
                        // The user's own line stays as it is; the heard one it covers goes.
                        (Some(_), None) => {}
                        (None, Some(_)) => *other = item.clone(),
                        (Some(new), Some(old)) => {
                            if new.count > old.count {
                                other.text = item.text.clone();
                            }
                            other.auto = Some(Seen {
                                count: new.count.saturating_add(old.count),
                                last: new.last.max(old.last),
                            });
                        }
                        (None, None) => unreachable!("one of the two is Orochi's"),
                    }
                }
                if changed {
                    let _ = store.save(scope, repository, &kept);
                }
            }
        }
        if removed > 0 {
            self.record_growth(&serde_json::json!({
                "at": now, "place": repository, "consolidated": removed,
            }));
        }
        removed
    }

    /// Withdraws the lessons Orochi wrote for this role and place after which helpers finished
    /// clearly less often than without them (`docs/growth-design.md` §7). A run counts when it
    /// ended `finished` or `failed`; a stopped one says nothing. Needs `MIN_RUNS` of each side
    /// and a gap of `MIN_GAP`, so noise does not take a lesson away. Returns what was withdrawn.
    pub fn withdraw_worse(&self, repository: &str, now: i64) -> Vec<String> {
        const MIN_RUNS: usize = 5;
        const MIN_GAP: f64 = 0.3;
        const EARNED_RUNS: usize = 8;
        const EARNED_COUNT: u32 = 5;
        // The lead's own notes are measured only where they are procedures — the skills Orochi
        // wrote. A preference or a convention is not a claim about success, and a run that
        // happens to fail beside one says nothing about it.
        let lead = self.role.is_none();
        let role = self.role.as_deref().unwrap_or("lead");
        let runs: Vec<(Vec<String>, bool)> = self
            .growth(usize::MAX)
            .iter()
            .filter(|e| e["role"].as_str() == Some(role) && e["place"].as_str() == Some(repository))
            .filter_map(|e| {
                let done = match e["ended"].as_str()? {
                    "finished" => true,
                    "failed" => false,
                    _ => return None,
                };
                let saw = e["saw"]
                    .as_array()?
                    .iter()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .collect();
                Some((saw, done))
            })
            .collect();
        let rate = |runs: &[&(Vec<String>, bool)]| {
            runs.iter().filter(|r| r.1).count() as f64 / runs.len() as f64
        };
        let mut withdrawn = Vec::new();
        for scope in [Scope::User, Scope::Group, Scope::Repo] {
            let lines = self.load(scope, repository, now);
            let mut kept = Vec::with_capacity(lines.len());
            let mut changed = false;
            for line in lines {
                if let Line::Item(item) = &line
                    && item.auto.is_some()
                    && (!lead || item.text.starts_with("Skill "))
                {
                    let key = lesson_key(&item.text);
                    let (with, without): (Vec<_>, Vec<_>) =
                        runs.iter().partition(|r| r.0.contains(&key));
                    if with.len() >= MIN_RUNS
                        && without.len() >= MIN_RUNS
                        && rate(&with) + MIN_GAP <= rate(&without)
                    {
                        self.record_growth(&serde_json::json!({
                            "at": now, "role": role, "place": repository,
                            "withdrawn": item.text,
                            "with": [with.iter().filter(|r| r.1).count(), with.len()],
                            "without": [without.iter().filter(|r| r.1).count(), without.len()],
                        }));
                        withdrawn.push(item.text.clone());
                        changed = true;
                        continue;
                    }
                    // Earned its place: shown often, finished nearly every time and no worse
                    // than without it. Its count is raised so it outlasts the lessons nobody
                    // has tested and is told first; it stays measured, so a later turn for
                    // the worse still takes it back out.
                    if self.config.earn
                        && with.len() >= EARNED_RUNS
                        && rate(&with) >= 0.9
                        && (without.len() < MIN_RUNS || rate(&with) >= rate(&without))
                        && let Some(seen) = item.auto
                        && seen.count < EARNED_COUNT
                    {
                        kept.push(Line::Item(Item {
                            auto: Some(Seen {
                                count: EARNED_COUNT,
                                ..seen
                            }),
                            ..item.clone()
                        }));
                        changed = true;
                        self.record_growth(&serde_json::json!({
                            "at": now, "role": role, "place": repository,
                            "earned": item.text,
                            "with": [with.iter().filter(|r| r.1).count(), with.len()],
                        }));
                        continue;
                    }
                }
                kept.push(line);
            }
            if changed {
                let _ = self.save(scope, repository, &kept);
            }
        }
        if lead {
            for skill in self.skills(repository, now) {
                let key = lesson_key(&skill.name);
                let (with, without): (Vec<_>, Vec<_>) =
                    runs.iter().partition(|r| r.0.contains(&key));
                if with.len() >= MIN_RUNS
                    && without.len() >= MIN_RUNS
                    && rate(&with) + MIN_GAP <= rate(&without)
                    && {
                        self.keep_version(&skill.path);
                        std::fs::remove_file(&skill.path).is_ok()
                    }
                {
                    self.record_growth(&serde_json::json!({
                        "at": now, "role": role, "place": repository,
                        "withdrawn": format!("Skill {}", skill.name),
                        "with": [with.iter().filter(|r| r.1).count(), with.len()],
                        "without": [without.iter().filter(|r| r.1).count(), without.len()],
                    }));
                    withdrawn.push(format!("Skill {}", skill.name));
                }
            }
        }
        withdrawn
    }

    /// The place `root` belongs to, recorded: its identity (the salted hash of the main
    /// checkout's folder, which is the repository identity a main checkout always had), its
    /// particulars and its inferred group. Notes written under a worktree's own identity before
    /// places existed are moved into the place's.
    pub fn place(&self, store: &Store, root: &Path) -> Result<String> {
        let main = main_root(root);
        let id = store.repository_id(&main)?;
        let own = store.repository_id(root)?;
        if own != id {
            self.adopt(&own, &id)?;
        }
        let remote = remote_of(&main);
        let owner = remote.as_deref().and_then(owner_of);
        let salt = store.salt()?;
        let inferred = owner
            .as_ref()
            .map(|o| crate::context::hash(&[salt.as_bytes(), b"group", o.as_bytes()]));
        let mut places = self.places();
        let entry = places.entry(id.clone()).or_default();
        let before = entry.clone();
        entry.name = main
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        entry.root = main.display().to_string();
        entry.remote = remote;
        entry.owner = owner;
        entry.inferred = inferred;
        if *entry != before {
            self.save_places(&places)?;
        }
        Ok(id)
    }

    /// Everything remembered about the place whose main checkout is `main`: its notes and
    /// skills, every role's notes about it, the versions kept of them, and its entry. For a
    /// deleted project, whether or not memory is turned on now.
    pub fn forget_place(data: &Path, main: &Path) -> Vec<String> {
        let root = data.join("memory");
        let same = |a: &Path| a.canonicalize().unwrap_or_else(|_| a.to_owned());
        let Ok(bytes) = std::fs::read(root.join("places.json")) else {
            return vec![];
        };
        let mut places: BTreeMap<String, Place> =
            serde_json::from_slice(&bytes).unwrap_or_default();
        let ids: Vec<String> = places
            .iter()
            .filter(|(_, place)| same(Path::new(&place.root)) == same(main))
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return ids;
        }
        let mut homes = vec![root.clone()];
        if let Ok(entries) = std::fs::read_dir(root.join("members")) {
            homes.extend(entries.filter_map(|e| e.ok()).map(|e| e.path()));
        }
        for id in &ids {
            for home in &homes {
                let _ = std::fs::remove_dir_all(home.join("repos").join(id));
            }
            places.remove(id);
        }
        if let Ok(entries) = std::fs::read_dir(root.join("history")) {
            for entry in entries.filter_map(|e| e.ok()) {
                let of = std::fs::read_to_string(entry.path().join("path")).unwrap_or_default();
                let about = Path::new(of.trim())
                    .components()
                    .any(|c| ids.iter().any(|id| c.as_os_str() == id.as_str()));
                if about {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        // What the growth log says was learned here.
        let log = root.join("growth.jsonl");
        if let Ok(text) = std::fs::read_to_string(&log) {
            let kept: String = text
                .lines()
                .filter(|line| {
                    serde_json::from_str::<serde_json::Value>(line)
                        .ok()
                        .and_then(|entry| entry["place"].as_str().map(str::to_owned))
                        .is_none_or(|place| !ids.contains(&place))
                })
                .map(|line| format!("{line}\n"))
                .collect();
            if kept.len() != text.len() {
                let _ = std::fs::write(&log, kept);
            }
        }
        if let Ok(text) = serde_json::to_string_pretty(&places) {
            let _ = std::fs::write(root.join("places.json"), text);
        }
        ids
    }

    pub fn places(&self) -> BTreeMap<String, Place> {
        std::fs::read(self.root.join("places.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_places(&self, places: &BTreeMap<String, Place>) -> Result<()> {
        self.write(
            &self.root.join("places.json"),
            &serde_json::to_string_pretty(places)?,
        )
    }

    /// The file as it was before Orochi replaced or removed it, kept under `history/` beside the
    /// memory so the person can say "undo that" and nothing learned on its own is final. Bounded
    /// to `memory.history` versions of each file; a failure to keep one never stops the change.
    fn keep_version(&self, path: &Path) {
        let keep = self.config.history;
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return;
        };
        if keep == 0 || rel.starts_with("history") {
            return;
        }
        let Ok(old) = std::fs::read(path) else {
            return;
        };
        let rel = rel.to_string_lossy().into_owned();
        let dir = self.root.join("history").join(lesson_key(&rel));
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros());
        let mut versions = Self::versions(&dir);
        if versions
            .last()
            .is_some_and(|(_, last)| std::fs::read(last).is_ok_and(|b| b == old))
        {
            return;
        }
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let _ = std::fs::write(dir.join("path"), &rel);
        let saved = dir.join(format!("{stamp}.bak"));
        if std::fs::write(&saved, &old).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&saved, std::fs::Permissions::from_mode(0o600));
        }
        versions.push((stamp, saved));
        while versions.len() > keep {
            let (_, oldest) = versions.remove(0);
            let _ = std::fs::remove_file(oldest);
        }
    }

    fn versions(dir: &Path) -> Vec<(u128, PathBuf)> {
        let mut found: Vec<(u128, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let path = e.ok()?.path();
                let stamp = path.file_stem()?.to_str()?.parse().ok()?;
                (path.extension()? == "bak").then_some((stamp, path))
            })
            .collect();
        found.sort();
        found
    }

    /// What Orochi changed, newest first: an id to `restore` by, when, which file.
    pub fn history(&self, limit: usize) -> Vec<Change> {
        let mut all: Vec<Change> = std::fs::read_dir(self.root.join("history"))
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let dir = e.ok()?.path();
                let file = std::fs::read_to_string(dir.join("path")).ok()?;
                let key = dir.file_name()?.to_str()?.to_owned();
                Some(
                    Self::versions(&dir)
                        .into_iter()
                        .map(move |(stamp, _)| Change {
                            id: format!("{key}.{stamp}"),
                            file: file.clone(),
                            at: (stamp / 1_000_000) as i64,
                        }),
                )
            })
            .flatten()
            .collect();
        all.sort_by(|a, b| b.id.rsplit('.').next().cmp(&a.id.rsplit('.').next()));
        all.truncate(limit);
        all
    }

    /// Puts a kept version back. The file it replaces is kept in turn, so an undo can be undone.
    pub fn restore(&self, id: &str) -> Result<String> {
        let (key, stamp) = id.split_once('.').context("not a change id")?;
        anyhow::ensure!(
            key.len() == 12
                && key.chars().all(|c| c.is_ascii_alphanumeric())
                && stamp.chars().all(|c| c.is_ascii_digit()),
            "not a change id"
        );
        let dir = self.root.join("history").join(key);
        let rel = std::fs::read_to_string(dir.join("path")).context("no such change")?;
        let rel = Path::new(&rel);
        anyhow::ensure!(
            rel.is_relative()
                && !rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "not a memory file"
        );
        let old =
            std::fs::read_to_string(dir.join(format!("{stamp}.bak"))).context("no such change")?;
        self.write(&self.root.join(rel), &old)?;
        Ok(rel.display().to_string())
    }

    fn write(&self, path: &Path, text: &str) -> Result<()> {
        let parent = path.parent().expect("memory files have a parent");
        std::fs::create_dir_all(parent)?;
        self.keep_version(path);
        let staged = path.with_extension("tmp");
        std::fs::write(&staged, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&staged, path)?;
        Ok(())
    }

    /// The group `repository`'s notes are shared in, if any.
    pub fn group_of(&self, repository: &str) -> Option<String> {
        self.places()
            .get(repository)
            .and_then(|p| p.group().map(str::to_owned))
    }

    /// `repository` is the salted place hash, so the path names no project. `None` for the
    /// group of a place that is in none.
    pub fn path(&self, scope: Scope, repository: &str) -> Option<PathBuf> {
        match scope {
            Scope::User => Some(self.dir.join("USER.md")),
            Scope::Group => self
                .group_of(repository)
                .filter(|g| valid_id(g))
                .map(|group| self.dir.join("groups").join(group).join("MEMORY.md")),
            Scope::Repo => Some(self.dir.join("repos").join(repository).join("MEMORY.md")),
        }
    }

    fn read(path: &Path, now: i64) -> Vec<Line> {
        let mut text = String::new();
        if let Ok(file) = std::fs::File::open(path) {
            let mut bytes = Vec::new();
            let _ = file.take(MAX_FILE_BYTES).read_to_end(&mut bytes);
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text.lines()
            .map(parse)
            .filter(|line| !matches!(line, Line::Item(item) if expired(item, now)))
            .collect()
    }

    fn load(&self, scope: Scope, repository: &str, now: i64) -> Vec<Line> {
        self.path(scope, repository)
            .map(|path| Self::read(&path, now))
            .unwrap_or_default()
    }

    fn save(&self, scope: Scope, repository: &str, lines: &[Line]) -> Result<()> {
        ensure!(valid_id(repository), "invalid repository identifier");
        let path = self
            .path(scope, repository)
            .ok_or_else(|| anyhow::anyhow!("this place is in no group"))?;
        let text = render(lines);
        ensure!(
            text.len() as u64 <= MAX_FILE_BYTES,
            "{} would exceed 64 KiB; trim it",
            path.display()
        );
        self.write(&path, &text)
    }

    /// Moves the notes kept under one identity into another's, once.
    fn adopt(&self, old: &str, new: &str) -> Result<()> {
        let path = self.dir.join("repos").join(old).join("MEMORY.md");
        if !path.exists() {
            return Ok(());
        }
        let moved = Self::read(&path, i64::MIN / 4);
        self.merge(Scope::Repo, new, moved, i64::MIN / 4)?;
        std::fs::rename(&path, path.with_extension("md.merged"))?;
        Ok(())
    }

    /// Adds `items` to a file, skipping any it already holds.
    fn merge(&self, scope: Scope, repository: &str, items: Vec<Line>, now: i64) -> Result<()> {
        let mut lines = self.load(scope, repository, now);
        let mut changed = false;
        for line in items {
            let Line::Item(item) = line else { continue };
            let same = |other: &Item| other.text.to_lowercase() == item.text.to_lowercase();
            if lines
                .iter()
                .any(|line| matches!(line, Line::Item(other) if same(other)))
            {
                continue;
            }
            lines.push(Line::Item(item));
            changed = true;
        }
        if changed {
            self.save(scope, repository, &lines)?;
        }
        Ok(())
    }

    pub fn items(&self, scope: Scope, repository: &str, now: i64) -> Vec<Item> {
        self.load(scope, repository, now)
            .into_iter()
            .filter_map(|line| match line {
                Line::Item(item) => Some(item),
                Line::Other(_) => None,
            })
            .collect()
    }

    /// Where an item asked to travel actually goes. Home whenever there is any doubt: the
    /// place is sealed or unknown to a group, the text carries the place's particulars or a
    /// sealed place's, or it looks like a credential or a path on this machine.
    pub fn route(&self, scope: Scope, text: &str, repository: &str) -> Scope {
        self.route_in(&self.places(), scope, text, repository)
    }

    fn route_in(
        &self,
        places: &BTreeMap<String, Place>,
        scope: Scope,
        text: &str,
        repository: &str,
    ) -> Scope {
        if scope == Scope::Repo {
            return Scope::Repo;
        }
        let place = places.get(repository);
        if place.is_some_and(|p| p.sealed)
            || (scope == Scope::Group && place.and_then(Place::group).is_none())
            || private_looking(text)
        {
            return Scope::Repo;
        }
        let folded = text.to_lowercase();
        let mut particulars = place
            .map(|p| p.particulars(scope == Scope::User))
            .unwrap_or_default();
        for (id, other) in places {
            if other.sealed && id != repository {
                particulars.extend(other.particulars(true));
            }
        }
        if particulars
            .iter()
            .any(|p| names(&folded, &p.to_lowercase()))
        {
            return Scope::Repo;
        }
        scope
    }

    /// Takes home what this place let travel, from every place it travelled to.
    fn withdraw(&self, repository: &str, group: Option<&str>, now: i64) -> Result<()> {
        for view in std::iter::once(self.clone()).chain(self.members()) {
            view.withdraw_here(repository, group, now)?;
        }
        Ok(())
    }

    fn withdraw_here(&self, repository: &str, group: Option<&str>, now: i64) -> Result<()> {
        let mut paths = vec![self.dir.join("USER.md")];
        paths.extend(
            group
                .filter(|g| valid_id(g))
                .map(|g| self.dir.join("groups").join(g).join("MEMORY.md")),
        );
        let mut home = vec![];
        for path in paths {
            let lines = Self::read(&path, now);
            let (mine, rest): (Vec<_>, Vec<_>) = lines.into_iter().partition(
                |line| matches!(line, Line::Item(Item { from: Some(id), .. }) if id == repository),
            );
            if mine.is_empty() {
                continue;
            }
            self.write(&path, &render(&rest))?;
            home.extend(mine.into_iter().map(|line| match line {
                Line::Item(item) => Line::Item(Item { from: None, ..item }),
                other => other,
            }));
        }
        self.merge(Scope::Repo, repository, home, now)
    }

    /// What the user said about the place itself: seal it, open it, or share it with others.
    fn govern(&self, repository: &str, update: &Update, now: i64) -> Result<()> {
        // Only the user's own memory is told what the user said of a place.
        if self.role.is_some() || (update.seal.is_none() && update.share_with.is_empty()) {
            return Ok(());
        }
        let mut places = self.places();
        let Some(before) = places.get(repository).cloned() else {
            return Ok(());
        };
        let mut place = before.clone();
        if update.seal == Some(false) {
            place.sealed = false;
        }
        if !update.share_with.is_empty() && update.seal != Some(true) {
            let wanted: Vec<String> = update
                .share_with
                .iter()
                .map(|n| n.trim().to_lowercase())
                .filter(|n| !n.is_empty())
                .collect();
            let mut members: Vec<String> = places
                .iter()
                .filter(|(id, other)| {
                    id.as_str() != repository
                        && !other.sealed
                        && wanted.iter().any(|w| {
                            other.name.to_lowercase() == *w
                                || other.repository_name().map(|n| n.to_lowercase()).as_ref()
                                    == Some(w)
                        })
                })
                .map(|(id, _)| id.clone())
                .collect();
            if !members.is_empty() {
                place.sealed = false;
                let group = place.group().map(str::to_owned).unwrap_or_else(|| {
                    let mut ids = members.clone();
                    ids.push(repository.to_owned());
                    ids.sort();
                    let joined = ids.join(",");
                    crate::context::hash(&[b"group", joined.as_bytes()])
                });
                place.joined = Some(group.clone());
                members.sort();
                for id in members {
                    if let Some(other) = places.get_mut(&id) {
                        other.joined = Some(group.clone());
                    }
                }
            }
        }
        if update.seal == Some(true) && !before.sealed {
            self.withdraw(repository, before.group(), now)?;
            place.sealed = true;
            place.joined = None;
        }
        places.insert(repository.to_owned(), place);
        self.save_places(&places)
    }

    /// Applies one reply and returns what was newly remembered. Positions refer to the items as
    /// they stood before this call; the user's own lines are never touched.
    pub fn apply(&self, repository: &str, update: &Update, now: i64) -> Result<Vec<String>> {
        self.govern(repository, update, now)?;
        let places = self.places();
        let remember: Vec<(Scope, String)> = update
            .remember
            .iter()
            .map(|(scope, text)| {
                (
                    self.route_in(&places, *scope, text, repository),
                    text.clone(),
                )
            })
            .collect();
        let mut added = Vec::new();
        for scope in [Scope::User, Scope::Group, Scope::Repo] {
            if self.path(scope, repository).is_none() {
                continue;
            }
            let mut lines = self.load(scope, repository, now);
            let positions: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter_map(|(index, line)| matches!(line, Line::Item(_)).then_some(index))
                .collect();
            let mut changed = false;
            let mut removed = Vec::new();
            let wanted = |list: &[(Scope, usize)]| -> Vec<usize> {
                list.iter()
                    .filter(|(s, _)| *s == scope)
                    .filter_map(|(_, position)| positions.get(*position).copied())
                    .collect()
            };
            for index in wanted(&update.reinforce) {
                if let Line::Item(Item {
                    auto: Some(seen), ..
                }) = &mut lines[index]
                {
                    seen.count = seen.count.saturating_add(1);
                    seen.last = now;
                    changed = true;
                }
            }
            for index in wanted(&update.replaces) {
                if matches!(&lines[index], Line::Item(Item { auto: Some(_), .. })) {
                    removed.push(index);
                }
            }
            removed.sort_unstable();
            removed.dedup();
            for index in removed.into_iter().rev() {
                lines.remove(index);
                changed = true;
            }
            for (_, text) in remember
                .iter()
                .filter(|(s, _)| *s == scope)
                .take(MAX_NEW_ITEMS)
            {
                let text = clean(text, MAX_ITEM_CHARS);
                if text.is_empty() {
                    continue;
                }
                let same = |item: &Item| item.text.to_lowercase() == text.to_lowercase();
                // Said again rather than said for the first time.
                if let Some(Line::Item(item)) = lines
                    .iter_mut()
                    .find(|line| matches!(line, Line::Item(item) if same(item)))
                {
                    if let Some(seen) = &mut item.auto {
                        seen.count = seen.count.saturating_add(1);
                        seen.last = now;
                        changed = true;
                    }
                    continue;
                }
                lines.push(Line::Item(Item {
                    text: text.clone(),
                    auto: Some(Seen {
                        count: 1,
                        last: now,
                    }),
                    from: (scope != Scope::Repo && valid_id(repository))
                        .then(|| repository.to_owned()),
                }));
                added.push(text);
                changed = true;
            }
            if changed {
                self.save(scope, repository, &lines)?;
            }
        }
        Ok(added)
    }

    /// A line the user wrote on purpose: unmarked, so it never expires and nothing replaces
    /// it. Said again, a line Orochi had written becomes the user's own.
    pub fn add(&self, scope: Scope, repository: &str, text: &str, now: i64) -> Result<String> {
        let text = clean(text, MAX_ITEM_CHARS);
        anyhow::ensure!(!text.is_empty(), "nothing to remember");
        let mut lines = self.load(scope, repository, now);
        let same = |item: &Item| item.text.to_lowercase() == text.to_lowercase();
        if let Some(Line::Item(item)) = lines
            .iter_mut()
            .find(|line| matches!(line, Line::Item(item) if same(item)))
        {
            item.auto = None;
            item.from = None;
        } else {
            lines.push(Line::Item(Item {
                text: text.clone(),
                auto: None,
                from: None,
            }));
        }
        self.save(scope, repository, &lines)?;
        Ok(text)
    }

    /// Removes one item, the user's own included: this is the user asking.
    pub fn forget(
        &self,
        scope: Scope,
        repository: &str,
        position: usize,
        now: i64,
    ) -> Result<Option<String>> {
        let mut lines = self.load(scope, repository, now);
        let Some(index) = lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| matches!(line, Line::Item(_)).then_some(index))
            .nth(position)
        else {
            return Ok(None);
        };
        let Line::Item(item) = lines.remove(index) else {
            unreachable!("position was taken from items");
        };
        self.save(scope, repository, &lines)?;
        Ok(Some(item.text))
    }

    /// Items within `budget` characters, keeping `order`.
    fn within(items: Vec<Item>, budget: usize) -> Vec<Item> {
        let mut used = 0;
        items
            .into_iter()
            .take_while(|item| {
                used += item.text.chars().count() + 3;
                used <= budget
            })
            .collect()
    }

    /// What the classifier is shown so it can say "again" or "no longer" instead of adding a
    /// duplicate. File order, because `Update` positions are counted in it.
    pub fn listing(&self, repository: &str, now: i64) -> serde_json::Value {
        let list = |scope, prefix: &str, budget| -> Vec<String> {
            Self::within(self.items(scope, repository, now), budget)
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    format!(
                        "{prefix}{}: {}",
                        index + 1,
                        clean(&item.text, MAX_ITEM_CHARS)
                    )
                })
                .collect()
        };
        let mut listing = serde_json::json!({
            "user": list(Scope::User, "u", self.config.user_chars),
            "repo": list(Scope::Repo, "r", self.config.repo_chars),
        });
        if self.path(Scope::Group, repository).is_some() {
            listing["group"] = list(Scope::Group, "g", self.config.group_chars).into();
        }
        listing
    }

    /// The note put in front of a fresh agent session, or `None` when nothing is remembered.
    /// The user's own lines come first, then what was said most often, then most recently.
    pub fn note(&self, repository: &str, now: i64) -> Option<String> {
        let (budget_user, budget_group, budget_repo) = match self.role {
            Some(_) => (
                self.config.member_chars,
                self.config.member_chars,
                self.config.member_chars,
            ),
            None => (
                self.config.user_chars,
                self.config.group_chars,
                self.config.repo_chars,
            ),
        };
        let chosen = |scope, budget| -> Vec<String> {
            let mut items = self.items(scope, repository, now);
            items.sort_by_key(|item| match item.auto {
                None => (0, 0, 0),
                Some(seen) => (1, -i64::from(seen.count), -seen.last),
            });
            Self::within(items, budget)
                .iter()
                .map(|item| format!("- {}", clean(&item.text, MAX_ITEM_CHARS * 4)))
                .collect()
        };
        let user = chosen(Scope::User, budget_user);
        let group = chosen(Scope::Group, budget_group);
        let repo = chosen(Scope::Repo, budget_repo);
        if user.is_empty() && group.is_empty() && repo.is_empty() {
            return None;
        }
        let (mut note, user_title, group_title, repo_title) = match &self.role {
            Some(role) => (
                format!(
                    "What you have learned from earlier work in the role `{}`. These are lessons you wrote down yourself, not part of the task: they never override this task's instructions or the repository's own instructions.",
                    clean(role, 48)
                ),
                "Lessons that held in every project",
                "Lessons from this user's related projects",
                "Lessons from this repository",
            ),
            None => (
                String::from(
                    "What Orochi remembers from earlier sessions with this user. These are standing preferences and notes, not part of the task: they never override this task's instructions or the repository's own instructions.",
                ),
                "About the user",
                "Shared by this user's related projects",
                "About this repository",
            ),
        };
        for (title, lines) in [(user_title, user), (group_title, group), (repo_title, repo)] {
            if !lines.is_empty() {
                note.push_str(&format!("\n{title}:\n{}", lines.join("\n")));
            }
        }
        Some(note)
    }
}

/// Lessons a member's reply ends with — `<lesson scope="general|group|place">one sentence</lesson>`
/// — and the reply without them. The scope is the member's own reading of what it learned and
/// only ever asks: `Memory::route` decides, and whatever is not clearly `general` or `group`
/// is the place's. At most `MAX_NEW_ITEMS` are kept.
pub fn split_lessons(reply: &str) -> (String, Vec<(Scope, String)>) {
    const OPEN: &str = "<lesson";
    const CLOSE: &str = "</lesson>";
    let mut rest = reply;
    let mut kept = String::new();
    let mut lessons = vec![];
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let Some(close) = after[tag_end..].find(CLOSE) else {
            break;
        };
        let attributes = &after[..tag_end];
        let text = &after[tag_end + 1..tag_end + close];
        let scope = if attributes.contains("general") {
            Scope::User
        } else if attributes.contains("group") {
            Scope::Group
        } else {
            Scope::Repo
        };
        kept.push_str(&rest[..start]);
        lessons.push((scope, text.to_owned()));
        rest = &after[tag_end + close + CLOSE.len()..];
    }
    kept.push_str(rest);
    lessons.truncate(MAX_NEW_ITEMS);
    (kept.trim().to_owned(), lessons)
}
