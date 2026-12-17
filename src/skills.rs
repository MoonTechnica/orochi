//! Skills every agent Orochi starts can use, whichever CLI it is (the user's requirement,
//! 2026-12-11: what Orochi is given must work with all of its agents).
//!
//! A skill is a folder with a `SKILL.md` — the Agent Skills format Claude Code, Codex and the
//! `~/.agents` convention share: YAML front matter with `name` and `description`, then the
//! instructions. No agent protocol carries skills, so Orochi does what the CLIs do themselves:
//! a fresh session opens with the list (name, description, where the file is) and the agent reads
//! the file when the work calls for it. A plugin's commands are prompts in the same shape and are
//! offered the same way.
//!
//! Where they come from, first one of a name wins: Orochi's own (`<data>/skills/<name>`),
//! the enabled plugins' (`plugins.rs`), then — with `extensions.machine` — the folders the CLIs
//! here keep their own in.
use crate::config::ExtensionsConfig;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Skill,
    /// A plugin's command: a prompt the person may ask for by name, as `/name`.
    Command,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    /// `skill:<origin>/<name>`, what `extensions.disabled` names.
    pub id: String,
    pub name: String,
    pub description: String,
    /// The `SKILL.md` (or the command's `.md`).
    pub path: PathBuf,
    /// `orochi`, `plugin:<id>`, `claude`, `codex` or `agents`.
    pub origin: String,
    pub kind: Kind,
    pub enabled: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Orochi's own skills.
pub fn dir(data: &Path) -> PathBuf {
    data.join("skills")
}

/// The machine's skill folders, by the CLI that keeps them.
fn machine_dirs(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let Some(home) = home else {
        return vec![];
    };
    // Each CLI's own folder is in its harness's descriptor; `~/.agents/skills` is the one
    // several of them share.
    let mut dirs: Vec<(String, PathBuf)> = crate::harness::known()
        .all()
        .iter()
        .filter_map(|harness| Some((harness.id.clone(), home.join(harness.skills.as_ref()?))))
        .collect();
    // The first of a name wins, so the order is fixed: by id, which is the order it always was.
    dirs.sort();
    dirs.push(("agents".into(), home.join(".agents/skills")));
    dirs
}

/// A Markdown file's front matter, as flat `key: value` pairs. Enough of YAML for what these
/// files write: plain, quoted, and folded (`>`/`|`) values.
pub fn front_matter(text: &str) -> Vec<(String, String)> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return vec![];
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut folding = false;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if indented {
            if folding && let Some((_, value)) = pairs.last_mut() {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(line.trim());
            }
            continue;
        }
        folding = false;
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let value = if matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
            folding = true;
            String::new()
        } else {
            let unquoted = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            unquoted.to_owned()
        };
        pairs.push((key.trim().to_owned(), value));
    }
    pairs
}

fn field(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// One skill folder (or a command file), as found.
pub fn read(path: &Path, origin: &str, kind: Kind, prefix: Option<&str>) -> Option<Skill> {
    let file = if path.is_dir() {
        path.join("SKILL.md")
    } else {
        path.to_path_buf()
    };
    let text = std::fs::read_to_string(&file).ok()?;
    let pairs = front_matter(&text);
    let stem = match kind {
        Kind::Skill => path.file_name(),
        Kind::Command => file.file_stem(),
    }?
    .to_string_lossy()
    .into_owned();
    let own = match kind {
        Kind::Skill => field(&pairs, "name").unwrap_or(stem),
        Kind::Command => stem,
    };
    let name = match prefix {
        Some(prefix) => format!("{prefix}:{own}"),
        None => own,
    };
    // A file with no description is still offered, by the first line of its body.
    let body = match text.strip_prefix("---") {
        Some(rest) => rest.split_once("\n---").map_or(rest, |(_, body)| body),
        None => text.as_str(),
    };
    let description = field(&pairs, "description").unwrap_or_else(|| {
        body.lines()
            .map(|l| l.trim().trim_start_matches('#').trim())
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_owned()
    });
    Some(Skill {
        id: format!("skill:{origin}/{name}"),
        name,
        description,
        path: file,
        origin: origin.to_owned(),
        kind,
        enabled: true,
    })
}

/// The skills in one folder of skills. A folder holding folders of skills (Claude's `synced/`)
/// is read one level further.
pub fn in_dir(dir: &Path, origin: &str) -> Vec<Skill> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
    paths.sort();
    for path in paths {
        if path.join("SKILL.md").is_file() {
            found.extend(read(&path, origin, Kind::Skill, None));
        } else if path.is_dir() {
            let Ok(inner) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut inner: Vec<PathBuf> = inner.filter_map(|e| Some(e.ok()?.path())).collect();
            inner.sort();
            for path in inner {
                if path.join("SKILL.md").is_file() {
                    found.extend(read(&path, origin, Kind::Skill, None));
                }
            }
        }
    }
    found
}

/// Every skill Orochi knows of, the turned-off ones marked, for a listing. The first of a name
/// is the one used; a later one of the same name is left out.
pub fn all(data: &Path, config: &ExtensionsConfig) -> Vec<Skill> {
    all_from(data, config, home().as_deref())
}

/// `all`, with the home folder the machine's CLIs keep theirs in named.
pub fn all_from(data: &Path, config: &ExtensionsConfig, home: Option<&Path>) -> Vec<Skill> {
    let mut found = in_dir(&dir(data), "orochi");
    for plugin in crate::plugins::all_from(data, config, home) {
        if plugin.enabled {
            found.extend(plugin.skills);
        }
    }
    if config.machine {
        for (origin, dir) in machine_dirs(home) {
            found.extend(in_dir(&dir, &origin));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    found.retain(|skill| seen.insert(skill.name.clone()));
    for skill in &mut found {
        skill.enabled = config.enabled(&skill.id);
    }
    found
}

/// What a fresh session is given: the skills turned on.
pub fn active(data: &Path, config: &ExtensionsConfig) -> Vec<Skill> {
    active_from(data, config, home().as_deref())
}

pub fn active_from(data: &Path, config: &ExtensionsConfig, home: Option<&Path>) -> Vec<Skill> {
    all_from(data, config, home)
        .into_iter()
        .filter(|s| s.enabled)
        .collect()
}

const DESCRIPTION_CHARS: usize = 240;

/// The list that opens a fresh session, bounded by `note_chars`; `None` when there is nothing.
pub fn note(data: &Path, config: &ExtensionsConfig) -> Option<String> {
    note_from(data, config, home().as_deref())
}

pub fn note_from(data: &Path, config: &ExtensionsConfig, home: Option<&Path>) -> Option<String> {
    let skills = active_from(data, config, home);
    if skills.is_empty() {
        return None;
    }
    let mut out = String::from(
        "Skills: instructions for particular kinds of work, which Orochi gives every agent. When \
         the request matches one, read its file (the path given) before starting and follow it; \
         paths in it are relative to its folder. A command is a prompt the person may ask for \
         by name, as /name: read its file and do what it says.\n",
    );
    let mut left = 0;
    for skill in &skills {
        let mut description: String = skill.description.chars().take(DESCRIPTION_CHARS).collect();
        if skill.description.chars().count() > DESCRIPTION_CHARS {
            description.push('…');
        }
        let kind = match skill.kind {
            Kind::Skill => "",
            Kind::Command => " (command)",
        };
        let line = format!(
            "- {}{kind}: {} [{}]\n",
            skill.name,
            description.replace('\n', " "),
            skill.path.display()
        );
        if out.len() + line.len() > config.note_chars {
            left += 1;
            continue;
        }
        out.push_str(&line);
    }
    if left > 0 {
        out.push_str(&format!("({left} more not listed for length.)\n"));
    }
    Some(out.trim_end().to_owned())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let target = to.join(&name);
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        } else if kind.is_symlink() {
            // A link is followed once: what it names is copied, so the copy stands alone.
            let real = std::fs::canonicalize(entry.path())?;
            if real.is_dir() {
                copy_dir(&real, &target)?;
            } else {
                std::fs::copy(&real, &target)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    copy_dir(from, to)
}

/// Adds a skill folder (one with a `SKILL.md`) as Orochi's own: copied, so it stays as it was
/// added whatever happens to the original.
pub fn add(data: &Path, from: &Path) -> Result<Skill> {
    let found = read(from, "orochi", Kind::Skill, None)
        .with_context(|| format!("{} has no SKILL.md", from.display()))?;
    ensure!(
        valid_name(&found.name),
        "a skill's name is letters, digits, - _ and ."
    );
    let target = dir(data).join(&found.name);
    if target.exists() {
        bail!("a skill named {} is already Orochi's", found.name);
    }
    copy_dir(from, &target)?;
    read(&target, "orochi", Kind::Skill, None).context("the copied skill could not be read")
}

/// Writes a new skill of Orochi's own from what the person typed.
pub fn create(data: &Path, name: &str, description: &str, body: &str) -> Result<Skill> {
    ensure!(
        valid_name(name),
        "a skill's name is letters, digits, - _ and ."
    );
    ensure!(!description.trim().is_empty(), "say when the skill is for");
    let target = dir(data).join(name);
    if target.exists() {
        bail!("a skill named {name} is already Orochi's");
    }
    std::fs::create_dir_all(&target)?;
    let description = description.trim().replace('\n', " ");
    std::fs::write(
        target.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {}\n---\n\n{}\n",
            serde_json::to_string(&description)?,
            body.trim()
        ),
    )?;
    read(&target, "orochi", Kind::Skill, None).context("the new skill could not be read")
}

/// Removes one of Orochi's own skills. Another CLI's or a plugin's is turned off instead.
pub fn remove(data: &Path, name: &str) -> Result<()> {
    ensure!(valid_name(name), "no such skill");
    let target = dir(data).join(name);
    ensure!(
        target.join("SKILL.md").is_file(),
        "no skill of Orochi's is named {name}"
    );
    std::fs::remove_dir_all(target)?;
    Ok(())
}
