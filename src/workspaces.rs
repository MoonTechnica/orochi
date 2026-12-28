//! Worktrees owned by one Orochi conversation, and the rule that none of them outlives it.
//!
//! A writing helper gets a detached worktree of its own under `.orochi/sessions/<key>/` of
//! the repository, or wherever the `workspaces.root` template puts that repository's
//! (`sessions_dir`), so a disk other than the repository's can hold them,
//! started from a snapshot of the tree as it was when the helper was launched. The lead that
//! started it closes it (`close`): its changes are merged into the user's tree three-way,
//! opened as a pull request on a branch, or dropped — and in every case the worktree goes.
//! Whatever could not reach the tree (a conflict, a failed push, a conversation that ended
//! with the worktree still open) is kept as a patch file beside the manifest, which is small
//! and is not a worktree. `close_all` is the sweep at the end of a conversation; `prune` is
//! the same for every session directory whose process is gone (`hold` is how a live one says
//! it is not).
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// What becomes of a worktree's changes when it is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// Into the user's tree, file by file, three-way against the starting snapshot.
    Merge,
    /// A branch pushed to the remote and a pull request opened with `gh`.
    Pr,
    /// Kept only as a patch file.
    Discard,
}
impl Finish {
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "merge" => Some(Self::Merge),
            "pr" | "pull-request" | "pull_request" => Some(Self::Pr),
            "discard" | "drop" | "close" => Some(Self::Discard),
            _ => None,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Pr => "pr",
            Self::Discard => "discard",
        }
    }
}

/// What closing a worktree may need from outside the repository.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    /// The GitHub CLI, where there is one (`setup::search_path`).
    pub gh: Option<PathBuf>,
    /// What a pull request's branch is named after, before the workspace name.
    pub branch_prefix: String,
}

/// What became of one closed worktree. Nothing in it is task text: paths and a branch.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Closed {
    pub name: String,
    pub how: String,
    /// Paths the worktree changed against its starting snapshot.
    pub changed: Vec<String>,
    /// Paths written into the user's tree.
    pub merged: Vec<String>,
    /// Paths changed on both sides whose lines overlap, or deleted on one side.
    pub conflicts: Vec<String>,
    /// Where the change is kept when it did not reach the tree or a pull request.
    pub patch: Option<PathBuf>,
    pub branch: Option<String>,
    pub pr: Option<String>,
    /// What went wrong on the way, where something did.
    pub error: Option<String>,
}
impl Closed {
    /// What became of the change, in one word: the state the worktree's row is left in.
    pub fn outcome(&self) -> &'static str {
        if self.how == "applied" {
            "applied"
        } else if self.pr.is_some() {
            "pr"
        } else if !self.merged.is_empty() {
            "merged"
        } else if self.patch.is_some() {
            "patch"
        } else if self.error.is_some() {
            "failed"
        } else {
            "closed"
        }
    }

    /// One paragraph for the lead or the user.
    pub fn describe(&self) -> String {
        let state = if self.how == "retained" {
            "retained"
        } else {
            "closed"
        };
        let mut text = format!("workspace `{}` {state}", self.name);
        if self.changed.is_empty() {
            text.push_str(": it changed nothing");
        } else if !self.merged.is_empty() {
            text.push_str(&format!(
                ": {} merged into the working tree ({})",
                files(self.merged.len()),
                self.merged.join(", ")
            ));
        } else if let Some(pr) = &self.pr {
            text.push_str(&format!(": pull request {pr}"));
        } else if let Some(branch) = &self.branch {
            text.push_str(&format!(": branch `{branch}`"));
        }
        if !self.conflicts.is_empty() {
            text.push_str(&format!(
                "; conflicts in {}, so nothing was written",
                self.conflicts.join(", ")
            ));
        }
        if let Some(error) = &self.error {
            text.push_str(&format!("; {error}"));
        }
        if let Some(patch) = &self.patch {
            text.push_str(&format!(
                "; its changes are kept at {} (git apply --3way)",
                patch.display()
            ));
        }
        text
    }
}
fn files(n: usize) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Workspaces {
    pub source: PathBuf,
    pub directory: PathBuf,
    pub workspaces: Vec<Workspace>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    /// A retained name and path can both be reused after a close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<uuid::Uuid>,
    pub name: String,
    pub root: PathBuf,
    pub base: String,
    /// What the helper was for, which names its commit and pull request.
    #[serde(default)]
    pub title: String,
    /// The workspace this one was cut from and merges back into: a lead's own, where its
    /// report works for a lead other than the one in the user's tree. None is the user's tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Repository-relative ownership of one parallel assignment. Legacy/single worktrees
    /// have no such restriction. Check both ordinary finishes and managed merge trials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

impl Workspace {
    fn check_paths(&self, paths: &[String]) -> Result<()> {
        if !self.paths.is_empty() {
            for path in paths {
                ensure!(
                    self.paths
                        .iter()
                        .any(|area| Path::new(path).starts_with(area)),
                    "workspace {} changed {} outside its assignment ({})",
                    self.name,
                    path,
                    self.paths.join(", ")
                );
            }
        }
        Ok(())
    }

    pub(crate) fn check_trial(&self, head: &str) -> Result<()> {
        if !self.paths.is_empty() {
            let paths = changed(&self.root, &self.base, head)?
                .into_iter()
                .map(|(_, path)| path)
                .collect::<Vec<_>>();
            self.check_paths(&paths)?;
        }
        Ok(())
    }
}

pub const DEFAULT_TEMPLATE: &str = "{repository}/.orochi/sessions";
const VARIABLES: [&str; 3] = ["{repository}", "{name}", "{hash}"];

/// A template's variables filled in for one repository; one naming none of them gets
/// `/{name}-{hash}` after it, so two repositories never share a folder.
pub fn expand(template: &str, root: &Path) -> PathBuf {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repository")
        .to_owned();
    let digest = crate::context::hash(&[canonical.as_os_str().as_encoded_bytes()]);
    let hash = &digest[..digest.len().min(12)];
    let template = if VARIABLES.iter().any(|v| template.contains(v)) {
        template.to_owned()
    } else {
        format!("{}/{{name}}-{{hash}}", template.trim_end_matches('/'))
    };
    PathBuf::from(
        template
            .replace("{repository}", &canonical.to_string_lossy())
            .replace("{name}", &name)
            .replace("{hash}", hash),
    )
}

/// A template must come out an absolute path and name no variable Orochi does not fill.
pub fn check_template(template: &str) -> Result<()> {
    ensure!(!template.trim().is_empty(), "workspaces.root is empty");
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let close = rest[open..]
            .find('}')
            .map(|c| open + c)
            .with_context(|| format!("workspaces.root has an unclosed brace: {template}"))?;
        let variable = &rest[open..=close];
        ensure!(
            VARIABLES.contains(&variable),
            "workspaces.root names {variable}; the variables are {}",
            VARIABLES.join(", ")
        );
        rest = &rest[close + 1..];
    }
    ensure!(
        expand(template, Path::new("/repository")).is_absolute(),
        "workspaces.root must be an absolute path or start with {{repository}}"
    );
    Ok(())
}

/// Where a repository's conversations keep their session directories: the `workspaces.root`
/// template filled in for it, or inside the repository.
pub fn sessions_dir(config: &crate::config::WorkspacesConfig, root: &Path) -> PathBuf {
    expand(config.root.as_deref().unwrap_or(DEFAULT_TEMPLATE), root)
}

/// Every place a repository's session directories may be: where they go now, and inside the
/// repository, where they went before `workspaces.root` was set.
pub fn sessions_dirs(config: &crate::config::WorkspacesConfig, root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![sessions_dir(config, root), root.join(".orochi/sessions")];
    dirs.dedup();
    dirs
}

pub fn directory(config: &crate::config::WorkspacesConfig, root: &Path, id: &str) -> PathBuf {
    sessions_dir(config, root).join(crate::context::hash(&[id.as_bytes()]))
}
fn git(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git_bytes(root, args)?)?.trim().to_owned())
}
fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()?;
    ensure!(
        output.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}
/// Whether a git command that answers with its exit status succeeded.
fn git_ok(root: &Path, args: &[&str]) -> Result<bool> {
    Ok(Command::new("git")
        .current_dir(root)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?
        .success())
}
const IDENTITY: [&str; 4] = [
    "-c",
    "user.name=Orochi",
    "-c",
    "user.email=orochi@localhost",
];
const SNAPSHOT_EXCLUDES: [&str; 5] = [
    ":(glob,exclude)**/.orochi",
    ":(glob,exclude)**/.orochi/**",
    // What running the work leaves behind and no one wrote. In a repository with no
    // `.gitignore` a helper's `__pycache__` counted as an edit outside its assignment, and its
    // whole result was refused (measured 2026-12-23).
    ":(glob,exclude)**/__pycache__/**",
    ":(glob,exclude)**/.pytest_cache/**",
    ":(glob,exclude)**/.DS_Store",
];

/// The sign that a conversation is still using its session directory: a lock on `live` in
/// it, held for as long as the process is. `prune` closes only what nobody holds.
pub struct Live {
    _file: std::fs::File,
}
pub fn hold(directory: &Path) -> Result<Option<Live>> {
    std::fs::create_dir_all(directory)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("live"))?;
    Ok(file.try_lock().is_ok().then_some(Live { _file: file }))
}
/// The tree at `source` as a commit: tracked edits and nonignored new files, staged or not,
/// through a private index, so the user's HEAD, branch and index are untouched. Orochi's own
/// session directory is left out. The commit's parent is HEAD, so history reads from it.
pub fn snapshot(source: &Path) -> Result<String> {
    let repository = PathBuf::from(git(source, &["rev-parse", "--show-toplevel"])?);
    let head = git(source, &["rev-parse", "HEAD"])?;
    // Anywhere outside the tree: a temporary directory inside it would be added to it.
    let index_dir = tempfile::tempdir()?;
    let index = index_dir.path().join("index");
    let indexed = |args: &[&str]| -> Result<String> {
        let output = Command::new("git")
            .current_dir(&repository)
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()?;
        ensure!(
            output.status.success(),
            "cannot snapshot workspace: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    indexed(&["read-tree", &head])?;
    indexed(&[
        "add",
        "-A",
        "--",
        ".",
        ":(glob,exclude)**/.orochi",
        ":(glob,exclude)**/.orochi/**",
    ])?;
    let tree = indexed(&["write-tree"])?;
    git(
        source,
        &[
            "-c",
            "user.name=Orochi",
            "-c",
            "user.email=orochi@localhost",
            "commit-tree",
            &tree,
            "-p",
            &head,
            "-m",
            "Orochi workspace starting state",
        ],
    )
}

impl Workspaces {
    /// The retained workspace of that name, if the conversation has one.
    pub fn find(&self, name: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.name == name)
    }
    pub fn open(source: &Path, directory: &Path) -> Result<Self> {
        let source = source.canonicalize()?;
        std::fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let path = directory.join("workspaces.json");
        if path.exists() {
            let state: Self = serde_json::from_slice(&std::fs::read(path)?)?;
            ensure!(
                state.source == source && state.directory == directory,
                "session workspace source changed"
            );
            return Ok(state);
        }
        let state = Self {
            source,
            directory,
            workspaces: vec![],
        };
        state.save()?;
        Ok(state)
    }
    fn save(&self) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(self)?)?;
        file.persist(self.directory.join("workspaces.json"))?;
        Ok(())
    }
    /// Snapshot tracked edits and nonignored new files using a private index. The user's HEAD,
    /// branch and index are untouched. Every worker starts with the state visible at launch.
    pub fn create(&mut self, name: &str) -> Result<PathBuf> {
        self.create_titled(name, "")
    }
    pub fn create_titled(&mut self, name: &str, title: &str) -> Result<PathBuf> {
        self.create_under(name, title, None)
    }
    /// A workspace cut from `parent`'s worktree as it is now rather than from the user's tree:
    /// the branch of a lead's work a report of that lead builds on, merged back there.
    pub fn create_under(
        &mut self,
        name: &str,
        title: &str,
        parent: Option<&str>,
    ) -> Result<PathBuf> {
        self.create_scoped(name, title, parent, None, &[])
    }

    /// A group of writers branches from a single snapshot taken by the host. Neither a
    /// revision nor a worktree path can be chosen by a caller over the mailbox.
    pub(crate) fn create_scoped(
        &mut self,
        name: &str,
        title: &str,
        parent: Option<&str>,
        common_base: Option<&str>,
        paths: &[String],
    ) -> Result<PathBuf> {
        let source = match parent {
            None => self.source.clone(),
            Some(parent) => self
                .find(parent)
                .with_context(|| format!("no workspace named `{parent}` to work from"))?
                .root
                .clone(),
        };
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "invalid workspace name"
        );
        let mut ordinal = 1;
        let root = loop {
            let label = if ordinal == 1 {
                name.to_owned()
            } else {
                format!("{name}-{ordinal}")
            };
            let root = self.directory.join(&label);
            if !root.exists() {
                break (label, root);
            }
            ordinal += 1;
        };
        let repository = PathBuf::from(git(&source, &["rev-parse", "--show-toplevel"])?);
        let relative = source.strip_prefix(&repository)?;
        let paths = paths
            .iter()
            .map(|path| {
                relative
                    .join(path)
                    .to_str()
                    .map(str::to_owned)
                    .context("non-UTF8 assignment path")
            })
            .collect::<Result<Vec<_>>>()?;
        if !paths.is_empty() {
            let keys: Vec<_> = paths.iter().map(|p| p.to_lowercase()).collect();
            for other in self
                .workspaces
                .iter()
                .filter(|w| w.parent.as_deref() == parent)
            {
                let assigned: Vec<_> = other.paths.iter().map(|p| p.to_lowercase()).collect();
                ensure!(
                    !crate::collaboration::graph::overlap(&keys, &assigned),
                    "overlap with open workspace {}. Integrate it before starting this assignment",
                    other.name
                );
            }
            if let Some(owner) = parent.and_then(|n| self.find(n)) {
                owner.check_paths(&paths)?;
            }
        }
        let base = if let Some(base) = common_base {
            base.to_owned()
        } else {
            snapshot(&source).context("writable helpers require a Git repository with a commit")?
        };
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                root.1.to_str().context("non-UTF8 workspace path")?,
                &base,
            ],
        )?;
        self.workspaces.push(Workspace {
            id: Some(uuid::Uuid::new_v4()),
            parent_id: parent.and_then(|name| self.find(name)).and_then(|w| w.id),
            name: root.0,
            root: root.1.join(relative),
            base,
            title: title.trim().chars().take(80).collect(),
            parent: parent.map(str::to_owned),
            paths,
        });
        self.save()?;
        Ok(root.1.join(relative))
    }
    pub fn git_common(&self) -> Result<PathBuf> {
        Ok(PathBuf::from(git(
            &self.source,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?))
    }
    pub fn names(&self) -> Vec<String> {
        self.workspaces.iter().map(|w| w.name.clone()).collect()
    }
    /// The top of the tree a workspace merges into: its parent's worktree, else the user's.
    fn merge_top(&self, index: usize) -> Result<PathBuf> {
        match &self.workspaces[index].parent {
            Some(parent) => {
                let parent = self
                    .find(parent)
                    .with_context(|| format!("the workspace `{parent}` it was cut from is gone"))?;
                Ok(self.worktree(parent))
            }
            None => Ok(PathBuf::from(git(
                &self.source,
                &["rev-parse", "--show-toplevel"],
            )?)),
        }
    }
    /// Levels below the user's tree: 0 for a report of the lead there.
    pub fn depth(&self, name: &str) -> usize {
        let mut depth = 0;
        let mut at = self.find(name).and_then(|w| w.parent.as_deref());
        while let Some(parent) = at {
            depth += 1;
            at = self.find(parent).and_then(|w| w.parent.as_deref());
            if depth > self.workspaces.len() {
                break;
            }
        }
        depth
    }
    /// Every workspace under `name`, at any depth.
    pub fn descendants(&self, name: &str) -> Vec<String> {
        let mut found = vec![];
        let mut queue = vec![name.to_owned()];
        while let Some(parent) = queue.pop() {
            for child in self
                .workspaces
                .iter()
                .filter(|w| w.parent.as_deref() == Some(parent.as_str()))
            {
                if !found.contains(&child.name) {
                    found.push(child.name.clone());
                    queue.push(child.name.clone());
                }
            }
        }
        found
    }
    /// The worktree itself (`root` is the directory inside it the session works in).
    fn worktree(&self, workspace: &Workspace) -> PathBuf {
        self.directory.join(&workspace.name)
    }

    /// Closes one worktree: what it changed goes where `how` says, and the worktree stays
    /// open if a fallback patch cannot be saved. `title` names the commit and the pull request.
    pub fn close(&mut self, name: &str, how: Finish, tools: &Tools, title: &str) -> Result<Closed> {
        self.close_inner(name, how, tools, title, false)
    }

    pub(crate) fn close_reviewed(&mut self, name: &str, tools: &Tools) -> Result<Closed> {
        self.close_inner(name, Finish::Merge, tools, "", true)
    }

    fn close_inner(
        &mut self,
        name: &str,
        how: Finish,
        tools: &Tools,
        title: &str,
        report_cleanup_errors: bool,
    ) -> Result<Closed> {
        let index = self
            .workspaces
            .iter()
            .position(|w| w.name == name)
            .with_context(|| format!("no workspace named `{name}` in this conversation"))?;
        let worktree = self.worktree(&self.workspaces[index]);
        let base = self.workspaces[index].base.clone();
        let mut closed = Closed {
            name: name.to_owned(),
            how: how.word().to_owned(),
            ..Default::default()
        };
        if !worktree.join(".git").exists() {
            closed.error = Some("the worktree was already gone".into());
            self.remove(name)?;
            return Ok(closed);
        }
        let title = [title, self.workspaces[index].title.as_str()]
            .into_iter()
            .map(str::trim)
            .find(|t| !t.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Orochi workspace {name}"));
        let head = committed(&worktree, &title)?;
        if head == base {
            self.remove(name)?;
            return Ok(closed);
        };
        closed.changed = changed(&worktree, &base, &head)?
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        if closed.changed.is_empty() {
            self.remove(name)?;
            return Ok(closed);
        }
        let keep = |closed: &mut Closed, this: &Self| match this
            .write_patch(&worktree, &base, &head, name)
        {
            Ok(path) => closed.patch = Some(path),
            Err(error) => closed.error = Some(format!("{error:#}")),
        };
        match how {
            Finish::Discard => keep(&mut closed, self),
            _ if let Err(error) = self.workspaces[index].check_paths(&closed.changed) => {
                closed.error = Some(error.to_string());
                keep(&mut closed, self);
            }
            Finish::Merge => {
                match self.merge(&worktree, &base, &head, name, &self.merge_top(index)?) {
                    Ok((merged, conflicts)) if conflicts.is_empty() => closed.merged = merged,
                    Ok((_, conflicts)) => {
                        closed.conflicts = conflicts;
                        keep(&mut closed, self);
                    }
                    Err(error) => {
                        closed.error = Some(format!("{error:#}"));
                        keep(&mut closed, self);
                    }
                }
            }
            Finish::Pr if self.workspaces[index].parent.is_some() => {
                closed.error = Some(
                    "only a report of the lead in the user's tree can open a pull request; a sub-lead's work reaches it through its manager's merge".into(),
                );
                keep(&mut closed, self);
            }
            Finish::Pr => {
                if let Err(error) =
                    self.pull_request(&worktree, &base, &head, name, &title, tools, &mut closed)
                {
                    closed.error = Some(format!("{error:#}"));
                }
                if closed.branch.is_none() {
                    keep(&mut closed, self);
                }
            }
        }
        if closed.branch.is_none()
            && closed.patch.is_none()
            && (closed.error.is_some() || !closed.conflicts.is_empty())
        {
            if !report_cleanup_errors {
                bail!(
                    "could not save patch for `{name}`; worktree kept open: {}",
                    closed.error.as_deref().unwrap_or("unresolved conflicts")
                );
            }
            closed.how = "retained".into();
            return Ok(closed);
        }
        if let Err(error) = self.remove(name) {
            if !report_cleanup_errors {
                return Err(error);
            }
            // Keep the merge and patch details even if workspace cleanup fails.
            closed.error = Some(format!("workspace cleanup failed: {error:#}"));
        }
        Ok(closed)
    }

    /// Takes the worktree away and forgets it. The directory is removed whatever is in it;
    /// `close` has already kept what should be kept.
    pub fn remove(&mut self, name: &str) -> Result<()> {
        let Some(index) = self.workspaces.iter().position(|w| w.name == name) else {
            return Ok(());
        };
        let worktree = self.worktree(&self.workspaces[index]);
        if worktree.exists() {
            let path = worktree.to_str().context("non-UTF8 workspace path")?;
            if !git_ok(&self.source, &["worktree", "remove", "--force", path])? {
                // Not registered as a worktree any more: take the directory itself.
                std::fs::remove_dir_all(&worktree)?;
            }
        }
        let _ = git_ok(&self.source, &["worktree", "prune"]);
        self.workspaces.remove(index);
        self.save()
    }

    /// The sweep: every worktree still open is closed, its changes kept as a patch. Nothing
    /// is merged unasked, and nothing is lost.
    pub fn close_all(&mut self, tools: &Tools) -> Result<Vec<Closed>> {
        let mut closed = vec![];
        // A report is closed before the lead whose worktree it was cut from.
        let mut names = self.names();
        names.sort_by_key(|name| std::cmp::Reverse(self.depth(name)));
        for name in names {
            match self.close_inner(&name, Finish::Discard, tools, "", true) {
                Ok(mut result) => {
                    result.how = if self.find(&name).is_some() {
                        "retained"
                    } else {
                        "closed"
                    }
                    .into();
                    closed.push(result);
                }
                Err(error) => {
                    // Keep going: one worktree that cannot be closed must not leave the rest.
                    closed.push(Closed {
                        how: if self.find(&name).is_some() {
                            "retained"
                        } else {
                            "closed"
                        }
                        .into(),
                        name,
                        error: Some(format!("{error:#}")),
                        ..Default::default()
                    });
                }
            }
        }
        Ok(closed)
    }

    /// The change from the starting snapshot, as a patch file beside the manifest.
    fn write_patch(&self, worktree: &Path, base: &str, head: &str, name: &str) -> Result<PathBuf> {
        let bytes = git_bytes(worktree, &["diff", "--binary", base, head])?;
        let mut path = self.directory.join(format!("{name}.patch"));
        let mut ordinal = 2;
        while path.exists() {
            path = self.directory.join(format!("{name}-{ordinal}.patch"));
            ordinal += 1;
        }
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    /// Three-way, file by file: each path the worktree changed, against what it started from
    /// and what the user's tree has now. All or nothing: a single conflict writes nothing.
    fn merge(
        &self,
        worktree: &Path,
        base: &str,
        head: &str,
        name: &str,
        top: &Path,
    ) -> Result<(Vec<String>, Vec<String>)> {
        use crate::collaboration::{Change, Content, Entry, commit, entry, merge_text};
        let mut changes = vec![];
        let mut conflicts = vec![];
        for (status, path) in changed(worktree, base, head)? {
            let target = top.join(&path);
            let theirs = match status.as_str() {
                "D" => None,
                _ => match entry(&worktree.join(&path))? {
                    Some(Entry::File { executable, .. }) => {
                        Some((std::fs::read(worktree.join(&path))?, executable))
                    }
                    _ => {
                        conflicts.push(path);
                        continue;
                    }
                },
            };
            let before = match status.as_str() {
                "A" => None,
                _ => Some(git_bytes(worktree, &["show", &format!("{base}:{path}")])?),
            };
            let expected = entry(&target)?;
            let ours = match expected {
                None => None,
                Some(Entry::File { .. }) => Some(std::fs::read(&target)?),
                Some(Entry::Unsupported) => {
                    conflicts.push(path);
                    continue;
                }
            };
            if ours.as_deref() == theirs.as_ref().map(|(bytes, _)| bytes.as_slice()) {
                continue;
            }
            let content = |theirs: Option<(Vec<u8>, bool)>| match theirs {
                Some((bytes, executable)) => Content::Bytes(bytes, executable),
                None => Content::Delete,
            };
            if ours == before {
                changes.push(Change {
                    path: PathBuf::from(&path),
                    content: content(theirs),
                    expected,
                });
                continue;
            }
            let (Some(ours), Some(before), Some((theirs, executable))) = (ours, before, theirs)
            else {
                conflicts.push(path);
                continue;
            };
            let texts = (
                String::from_utf8(ours),
                String::from_utf8(before),
                String::from_utf8(theirs),
            );
            let (Ok(ours), Ok(before), Ok(theirs)) = texts else {
                conflicts.push(path);
                continue;
            };
            let (merged, count) = merge_text(&ours, &before, &theirs, ["yours", "base", name])?;
            if count > 0 {
                conflicts.push(path);
                continue;
            }
            changes.push(Change {
                path: PathBuf::from(&path),
                content: Content::Bytes(merged.into_bytes(), executable),
                expected,
            });
        }
        if !conflicts.is_empty() {
            return Ok((vec![], conflicts));
        }
        let written = commit(top, &changes.iter().collect::<Vec<_>>())?;
        Ok((
            written.iter().map(|p| p.display().to_string()).collect(),
            vec![],
        ))
    }

    /// The change replayed onto the user's current HEAD on a branch of its own, pushed, and
    /// opened as a pull request. A branch that could not be pushed or opened stays local and
    /// is named in the result; the worktree goes either way.
    #[allow(clippy::too_many_arguments)]
    fn pull_request(
        &self,
        worktree: &Path,
        base: &str,
        head: &str,
        name: &str,
        title: &str,
        tools: &Tools,
        closed: &mut Closed,
    ) -> Result<()> {
        let user_head = git(&self.source, &["rev-parse", "HEAD"])?;
        let user_branch = git(&self.source, &["branch", "--show-current"]).unwrap_or_default();
        git(worktree, &["checkout", "-q", "--detach", &user_head])?;
        let patch = self.directory.join(format!(".{name}.replay.patch"));
        std::fs::write(
            &patch,
            git_bytes(worktree, &["diff", "--binary", base, head])?,
        )?;
        let replayed = git_ok(
            worktree,
            &[
                "apply",
                "--3way",
                "--index",
                patch.to_str().context("non-UTF8 path")?,
            ],
        )?;
        let _ = std::fs::remove_file(&patch);
        if !replayed {
            git(worktree, &["reset", "-q", "--hard", head])?;
            bail!("its changes do not replay onto the current HEAD");
        }
        if git_ok(worktree, &["diff", "--cached", "--quiet"])? {
            bail!("the current HEAD already has its changes");
        }
        // The user's own identity signs the commit where the repository has one; Orochi's
        // only where it has none.
        if !git_ok(worktree, &["commit", "-q", "-m", title])? {
            let mut args = IDENTITY.to_vec();
            args.extend(["commit", "-q", "-m", title]);
            git(worktree, &args)?;
        }
        let branch = {
            let wanted = format!("{}{name}", tools.branch_prefix);
            let mut branch = wanted.clone();
            let mut ordinal = 2;
            while git_ok(
                &self.source,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )? {
                branch = format!("{wanted}-{ordinal}");
                ordinal += 1;
            }
            branch
        };
        git(worktree, &["checkout", "-q", "-b", &branch])?;
        closed.branch = Some(branch.clone());
        let remote = git(&self.source, &["remote"])?
            .lines()
            .next()
            .map(str::to_owned)
            .context("the repository has no remote to push to")?;
        git(worktree, &["push", "-q", "-u", &remote, &branch])?;
        let gh = tools.gh.as_ref().context(
            "`gh` is not installed (`orochi setup` puts it in), so no pull request was opened",
        )?;
        let body = format!(
            "Opened by Orochi from the worktree of helper `{name}`.\n\nChanged: {}",
            closed.changed.join(", ")
        );
        let mut command = Command::new(gh);
        command
            .current_dir(worktree)
            .args([
                "pr", "create", "--head", &branch, "--title", title, "--body", &body,
            ])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(std::process::Stdio::null());
        if !user_branch.is_empty() {
            command.args(["--base", &user_branch]);
        }
        let output = command.output().context("running gh")?;
        ensure!(
            output.status.success(),
            "gh pr create: {}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .last()
                .unwrap_or("")
                .trim()
        );
        let url = String::from_utf8_lossy(&output.stdout)
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned();
        closed.pr = Some(url);
        Ok(())
    }
}

/// Commits everything the worktree holds against what it started from, as Orochi, and
/// returns HEAD when the work is already committed.
fn committed(worktree: &Path, title: &str) -> Result<String> {
    let mut add = vec!["add", "-A", "--", "."];
    add.extend(SNAPSHOT_EXCLUDES);
    git(worktree, &add)?;
    if git_ok(worktree, &["diff", "--cached", "--quiet"])? {
        // The agent may already have committed its work (including a clean HEAD).
        return git(worktree, &["rev-parse", "HEAD"]);
    }
    let mut args = IDENTITY.to_vec();
    args.extend(["commit", "-q", "--no-verify", "-m", title]);
    git(worktree, &args)?;
    git(worktree, &["rev-parse", "HEAD"])
}

/// `(status, path)` for each path `head` differs from `base` in, relative to the repository.
fn changed(worktree: &Path, base: &str, head: &str) -> Result<Vec<(String, String)>> {
    // -z keeps spaces, Japanese names and tabs intact, with no Git quoting.
    let bytes = git_bytes(
        worktree,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            base,
            head,
            "--",
        ],
    )?;
    let text = std::str::from_utf8(&bytes).context("non-UTF8 file in workspace")?;
    let mut fields = text.split_terminator('\0');
    let mut changes = vec![];
    while let Some(status) = fields.next() {
        let path = fields.next().context("incomplete Git path")?;
        changes.push((status.to_owned(), path.to_owned()));
    }
    Ok(changes)
}

/// What one worktree has changed so far, for the report that hands it to the lead.
pub fn summary(root: &Path) -> Option<String> {
    let mut args = vec!["status", "--porcelain", "--untracked-files=all", "--", "."];
    args.extend(SNAPSHOT_EXCLUDES);
    let count = git(root, &args).ok()?.lines().count();
    Some(match count {
        0 => "no changes".to_owned(),
        n => format!("{} changed", files(n)),
    })
}

/// Closes every worktree of every session of the repository at `root` that no process holds,
/// wherever its session directories are (`sessions_dirs`), and removes a session directory
/// left with nothing in it. What was closed is reported per session.
pub fn prune(
    config: &crate::config::WorkspacesConfig,
    root: &Path,
    tools: &Tools,
) -> Result<Vec<(PathBuf, Vec<Closed>)>> {
    let mut report = vec![];
    let entries: Vec<_> = sessions_dirs(config, root)
        .iter()
        .filter_map(|sessions| std::fs::read_dir(sessions).ok())
        .flat_map(|entries| entries.filter_map(|e| e.ok()))
        .collect();
    for entry in entries {
        let directory = entry.path();
        let manifest = directory.join("workspaces.json");
        if !manifest.is_file() {
            continue;
        }
        // Held means a conversation is using it right now; its own end sweeps it.
        let Some(_live) = hold(&directory)? else {
            continue;
        };
        let state: Workspaces = match serde_json::from_slice(&std::fs::read(&manifest)?) {
            Ok(state) => state,
            Err(_) => continue,
        };
        let mut state = match Workspaces::open(&state.source, &directory) {
            Ok(state) => state,
            Err(error) => {
                report.push((
                    directory,
                    vec![Closed {
                        how: "skipped".into(),
                        error: Some(format!("{error:#}")),
                        ..Default::default()
                    }],
                ));
                continue;
            }
        };
        let closed = state.close_all(tools)?;
        let leftovers = std::fs::read_dir(&directory)?
            .filter_map(|e| e.ok())
            .filter(|e| !matches!(e.file_name().to_str(), Some("workspaces.json" | "live")))
            .count();
        let removed = leftovers == 0;
        if removed {
            drop(_live);
            let _ = std::fs::remove_dir_all(&directory);
        }
        if !closed.is_empty() || removed {
            report.push((directory, closed));
        }
    }
    Ok(report)
}
