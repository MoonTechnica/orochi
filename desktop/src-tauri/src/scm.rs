//! Source control from the window: staging, discarding, committing, pushing, switching branch
//! and opening a pull request, each of them something the person pressed.
//!
//! No agent is given a way to any of this; an agent that commits does so through its own
//! tools, under its own permissions. Paths are checked lexically (a deleted file has nothing to
//! canonicalize) and always follow `--`, so a path can never be read as an option. Commit and
//! push run the repository's hooks and the user's own git configuration, exactly as the same
//! command typed into this folder's terminal would.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::path::{Component, Path};
use std::process::{Command, Stdio};

/// What a git command said, when it is the person who has to read it.
const SAID_LIMIT: usize = 4_000;

fn plain(paths: &[String]) -> Result<()> {
    ensure!(!paths.is_empty(), "no file was named");
    for path in paths {
        ensure!(!path.is_empty(), "no file was named");
        for component in Path::new(path).components() {
            match component {
                Component::Normal(name) if name != ".git" => {}
                _ => bail!("{path} is outside this folder"),
            }
        }
    }
    Ok(())
}

fn said(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    if text.len() <= SAID_LIMIT {
        return text.to_owned();
    }
    let mut end = SAID_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Runs git here and returns what it printed, or fails with what it complained of.
fn run(cwd: &Path, args: &[&str], paths: &[String]) -> Result<String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        // Nobody is at a terminal to be asked for a password or an editor.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true");
    if !paths.is_empty() {
        command.arg("--").args(paths);
    }
    let output = command.output().context("git could not be started")?;
    if output.status.success() {
        return Ok(said(&output.stdout));
    }
    let complaint = said(&output.stderr);
    bail!(
        "{}",
        if complaint.is_empty() {
            said(&output.stdout)
        } else {
            complaint
        }
    )
}

pub fn stage(cwd: &Path, paths: &[String]) -> Result<()> {
    plain(paths)?;
    run(cwd, &["add", "-A"], paths).map(drop)
}

pub fn stage_all(cwd: &Path) -> Result<()> {
    run(cwd, &["add", "-A"], &[]).map(drop)
}

pub fn unstage(cwd: &Path, paths: &[String]) -> Result<()> {
    plain(paths)?;
    // `reset` rather than `restore --staged`: it also works before the first commit.
    run(cwd, &["reset", "-q", "HEAD"], paths)
        .or_else(|_| run(cwd, &["rm", "-q", "--cached"], paths))
        .map(drop)
}

pub fn unstage_all(cwd: &Path) -> Result<()> {
    run(cwd, &["reset", "-q"], &[]).map(drop)
}

/// Puts files back as the index has them. A file git has never seen is removed: that is what
/// discarding a new file means, and the window asks before it calls this.
pub fn discard(cwd: &Path, paths: &[String]) -> Result<()> {
    plain(paths)?;
    let listed = run(
        cwd,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        paths,
    )?;
    let untracked: Vec<String> = listed
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let tracked: Vec<String> = paths
        .iter()
        .filter(|p| {
            !untracked
                .iter()
                .any(|u| u == *p || u.starts_with(&format!("{p}/")))
        })
        .cloned()
        .collect();
    if !tracked.is_empty() {
        run(cwd, &["checkout", "-q"], &tracked)?;
    }
    if !untracked.is_empty() {
        run(cwd, &["clean", "-fdq"], &untracked)?;
    }
    Ok(())
}

/// One changed path, as `git status` has it: what is staged of it and what is not.
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub path: String,
    /// `M`, `A`, `D`, `R`…; `None` where nothing of it is staged.
    pub staged: Option<char>,
    /// The same for the working tree; `?` is a file git has never seen, `U` a conflict.
    pub unstaged: Option<char>,
    /// Where a renamed file came from.
    pub from: Option<String>,
}

/// Paths listed from one status; a tree with more says so by being exactly this long.
pub const CHANGES_LIMIT: usize = 2_000;

pub fn changes(cwd: &Path) -> Result<Vec<Change>> {
    let output = Command::new("git")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("git could not be started")?;
    ensure!(
        output.status.success(),
        "this folder is not a git repository"
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let mut fields = text.split('\0').filter(|f| !f.is_empty());
    let mut found = vec![];
    while let Some(field) = fields.next() {
        if field.len() < 4 || found.len() >= CHANGES_LIMIT {
            break;
        }
        let mut marks = field.chars();
        let (x, y) = (marks.next().unwrap_or(' '), marks.next().unwrap_or(' '));
        let path = field[3..].to_owned();
        let from = matches!(x, 'R' | 'C')
            .then(|| fields.next().map(str::to_owned))
            .flatten();
        let conflicted = x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D');
        found.push(if conflicted {
            Change {
                path,
                staged: None,
                unstaged: Some('U'),
                from,
            }
        } else if x == '?' {
            Change {
                path,
                staged: None,
                unstaged: Some('?'),
                from,
            }
        } else {
            Change {
                path,
                staged: (x != ' ').then_some(x),
                unstaged: (y != ' ').then_some(y),
                from,
            }
        });
    }
    Ok(found)
}

#[derive(Debug, Clone, Serialize)]
pub struct Committed {
    pub hash: String,
    pub subject: String,
}

/// Commits what is staged; with nothing staged and `all`, everything changed is staged first.
pub fn commit(cwd: &Path, message: &str, all: bool) -> Result<Committed> {
    let message = message.trim();
    ensure!(!message.is_empty(), "a commit needs a message");
    let staged = run(cwd, &["diff", "--cached", "--name-only"], &[])?;
    if staged.is_empty() {
        ensure!(all, "nothing is staged");
        stage_all(cwd)?;
        ensure!(
            !run(cwd, &["diff", "--cached", "--name-only"], &[])?.is_empty(),
            "there is nothing to commit"
        );
    }
    run(cwd, &["commit", "-q", "-m", message], &[])?;
    Ok(Committed {
        hash: run(cwd, &["rev-parse", "--short", "HEAD"], &[])?,
        subject: message.lines().next().unwrap_or_default().to_owned(),
    })
}

/// Where the branch stands against the one it follows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Sync {
    pub branch: String,
    /// `origin/main`, when the branch follows one.
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Whether there is a remote to push to at all.
    pub remote: bool,
    pub staged: u32,
    pub unstaged: u32,
    pub untracked: u32,
    pub conflicted: u32,
}

pub fn sync(cwd: &Path) -> Result<Sync> {
    let status = run(cwd, &["status", "--porcelain=v2", "--branch"], &[])?;
    let mut sync = Sync {
        remote: !run(cwd, &["remote"], &[]).unwrap_or_default().is_empty(),
        ..Sync::default()
    };
    for line in status.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            sync.branch = head.to_owned();
        } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
            sync.upstream = Some(upstream.to_owned());
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            let mut parts = ab.split_whitespace();
            sync.ahead = parts
                .next()
                .and_then(|a| a.trim_start_matches('+').parse().ok())
                .unwrap_or(0);
            sync.behind = parts
                .next()
                .and_then(|b| b.trim_start_matches('-').parse().ok())
                .unwrap_or(0);
        } else if line.starts_with("? ") {
            sync.untracked += 1;
        } else if line.starts_with("u ") {
            sync.conflicted += 1;
        } else if let Some(rest) = line.strip_prefix("1 ").or_else(|| line.strip_prefix("2 ")) {
            let mut marks = rest.chars();
            if marks.next().is_some_and(|c| c != '.') {
                sync.staged += 1;
            }
            if marks.next().is_some_and(|c| c != '.') {
                sync.unstaged += 1;
            }
        }
    }
    Ok(sync)
}

/// Pushes the branch; one that follows nothing yet is published to `origin` under its own name.
pub fn push(cwd: &Path) -> Result<String> {
    let state = sync(cwd)?;
    ensure!(state.remote, "this repository has no remote to push to");
    ensure!(state.branch != "(detached)", "no branch is checked out");
    if state.upstream.is_some() {
        run(cwd, &["push", "--porcelain"], &[])
    } else {
        run(cwd, &["push", "--porcelain", "-u", "origin", "HEAD"], &[])
    }
}

/// Fetches and fast-forwards. A branch that has diverged is left for the person to settle.
pub fn pull(cwd: &Path) -> Result<String> {
    run(cwd, &["pull", "--ff-only"], &[])
}

fn branch_name(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace),
        "that is not a branch name"
    );
    Ok(name)
}

/// Switches to a branch, or with `create` makes it here first. Uncommitted changes that would
/// be overwritten make git refuse, and its words are returned.
pub fn switch(cwd: &Path, branch: &str, create: bool) -> Result<()> {
    let branch = branch_name(branch)?;
    if create {
        run(cwd, &["switch", "-q", "-c", branch], &[]).map(drop)
    } else {
        run(cwd, &["switch", "-q", branch], &[]).map(drop)
    }
}

/// The local branches, the most recently committed to first, at most a hundred.
pub fn branches(cwd: &Path) -> Result<Vec<String>> {
    let out = run(
        cwd,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--count=100",
            "--format=%(refname:short)",
            "refs/heads",
        ],
        &[],
    )?;
    Ok(out.lines().map(str::to_owned).collect())
}

/// Opens a pull request for the branch through the `gh` the person is signed in to, pushing
/// first, and returns its address. Title and body come from the commits when not given.
pub fn pull_request(cwd: &Path, gh: &Path, title: &str, body: &str, draft: bool) -> Result<String> {
    push(cwd)?;
    let mut command = Command::new(gh);
    command
        .args(["pr", "create"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1");
    if title.trim().is_empty() {
        command.arg("--fill");
    } else {
        command.args(["--title", title.trim(), "--body", body]);
    }
    if draft {
        command.arg("--draft");
    }
    let output = command.output().context("gh could not be started")?;
    if !output.status.success() {
        bail!("{}", said(&output.stderr));
    }
    let printed = said(&output.stdout);
    Ok(printed
        .lines()
        .rev()
        .find(|line| line.starts_with("https://"))
        .unwrap_or(&printed)
        .to_owned())
}
