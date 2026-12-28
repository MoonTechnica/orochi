//! What a deleted thread leaves on disk, taken back: its session directory (helpers'
//! worktrees, merge trials, patches), the sandbox it was given, and a thread worktree no thread
//! is left to use.
//!
//! A thread is deleted in more than one place — `orochi threads delete`, the window, and the
//! retention window inside `Activity::open` — so this does not follow deletions. It compares
//! what is on disk with the threads that still exist, and takes only what belongs to none of
//! them and that no running process holds. Calling it again is always safe.
use crate::{activity::Activity, config::Config, sandbox, workspaces, worktrees};
use anyhow::Result;
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Serialize)]
pub struct Reclaimed {
    /// Session directories removed, each with whatever was still in it.
    pub sessions: Vec<PathBuf>,
    pub sandboxes: Vec<String>,
    /// Sandboxes of deleted threads left because the VM was stopped; the next call with
    /// `start_vm` takes them.
    pub sandboxes_waiting: usize,
    pub worktrees: Vec<worktrees::Removed>,
    /// Refs and branches removed worktrees had left, and what else went with a project.
    pub left: Vec<String>,
    pub errors: Vec<String>,
}
impl Reclaimed {
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
            && self.sandboxes.is_empty()
            && self.sandboxes_waiting == 0
            && self.worktrees.is_empty()
            && self.left.is_empty()
            && self.errors.is_empty()
    }
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        for name in &self.sandboxes {
            lines.push(format!("deleted sandbox {name}"));
        }
        if self.sandboxes_waiting > 0 {
            lines.push(format!(
                "{} sandbox{} of deleted conversations wait for the sandbox VM; `orochi workspaces prune` deletes them",
                self.sandboxes_waiting,
                if self.sandboxes_waiting == 1 { "" } else { "es" }
            ));
        }
        for session in &self.sessions {
            lines.push(format!("removed {}", session.display()));
        }
        for worktree in &self.worktrees {
            lines.push(worktree.describe());
        }
        lines.extend(self.left.iter().cloned());
        for error in &self.errors {
            lines.push(format!("could not reclaim: {error}"));
        }
        lines
    }
}

/// Takes back everything no thread in `activity` owns and no process holds. `start_vm` lets it
/// start the sandbox VM to delete sandboxes; without it they wait for the VM's next use.
pub fn reclaim(
    config: &Config,
    data: &Path,
    activity: &Activity,
    start_vm: bool,
) -> Result<Reclaimed> {
    reclaim_in(config, data, activity, start_vm, &[])
}

/// `reclaim`, looking also in `gone`: the folders of a project that was just deleted. The
/// store no longer names them, so nothing else would ever look there again.
pub fn reclaim_in(
    config: &Config,
    data: &Path,
    activity: &Activity,
    start_vm: bool,
    gone: &[String],
) -> Result<Reclaimed> {
    let crate::activity::Places { threads, mut roots } = activity.places()?;
    roots.extend(gone.iter().cloned());
    // Every repository Orochi has worked in is remembered as a place, whether or not a
    // project still names it: that is how what an already deleted project left is found.
    if let Some(memory) = crate::memory::Memory::open(data, &config.memory) {
        roots.extend(
            memory
                .places()
                .into_values()
                .map(|place| place.root)
                .filter(|root| Path::new(root).is_dir()),
        );
    }
    let keys: HashSet<String> = threads
        .iter()
        .map(|(id, _)| crate::context::hash(&[id.as_bytes()]))
        .collect();
    let cwds: Vec<PathBuf> = threads
        .iter()
        .map(|(_, cwd)| canonical(Path::new(cwd)))
        .collect();
    let mut reclaimed = Reclaimed::default();

    // Every checkout a session directory can be in: the projects, the places threads work,
    // and the thread worktrees of each repository.
    let mut mains: Vec<PathBuf> = roots
        .iter()
        .chain(threads.iter().map(|(_, cwd)| cwd))
        .filter_map(|root| worktrees::main_checkout(Path::new(root)).ok())
        .collect();
    mains.sort();
    mains.dedup();
    let thread_worktrees: Vec<PathBuf> = mains.iter().flat_map(|m| worktrees::list(m)).collect();
    let mut checkouts: Vec<PathBuf> = roots
        .iter()
        .map(|r| canonical(Path::new(r)))
        .chain(cwds.iter().cloned())
        .chain(mains.iter().cloned())
        .chain(thread_worktrees.iter().cloned())
        .collect();
    checkouts.sort();
    checkouts.dedup();

    // A session directory nobody's thread names and nobody holds, held here while it goes.
    let mut orphans: Vec<(PathBuf, workspaces::Live)> = vec![];
    let sessions: Vec<PathBuf> = checkouts
        .iter()
        .flat_map(|c| workspaces::sessions_dirs(&config.workspaces, c))
        .collect();
    for dir in &sessions {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let directory = entry.path();
            let named = directory
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| keys.contains(n));
            if named || !directory.is_dir() {
                continue;
            }
            if let Ok(Some(live)) = workspaces::hold(&directory) {
                orphans.push((canonical(&directory), live));
            }
        }
    }

    let orphaned: HashSet<PathBuf> = orphans.iter().map(|(d, _)| d.clone()).collect();
    let gone = |project: &sandbox::Project| {
        let root = canonical(&project.root);
        if orphaned.contains(&root) {
            return true;
        }
        // A sandbox whose directory is already gone: nothing holds what is not there.
        let named = root
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| keys.contains(n));
        !named && !project.root.exists()
    };
    match sandbox::ops::retire(&config.sandbox, data, &gone, start_vm) {
        Ok(retired) => {
            reclaimed.sandboxes = retired.removed;
            reclaimed.sandboxes_waiting = retired.waiting;
        }
        Err(error) => reclaimed.errors.push(format!("{error:#}")),
    }

    for (directory, live) in orphans {
        let taken = take_session(&directory);
        drop(live);
        match taken.and_then(|()| Ok(std::fs::remove_dir_all(&directory)?)) {
            Ok(()) => reclaimed.sessions.push(directory),
            Err(error) => reclaimed
                .errors
                .push(format!("{}: {error:#}", directory.display())),
        }
    }

    for worktree in thread_worktrees {
        if cwds.iter().any(|cwd| cwd.starts_with(&worktree)) {
            continue;
        }
        // Still on disk because a session in it is held: its process holds the worktree too.
        if workspaces::sessions_dirs(&config.workspaces, &worktree)
            .iter()
            .any(|dir| std::fs::read_dir(dir).is_ok_and(|mut e| e.next().is_some()))
        {
            continue;
        }
        match worktrees::remove(&worktree) {
            Ok(Some(removed)) => reclaimed.worktrees.push(removed),
            Ok(None) => {}
            Err(error) => reclaimed
                .errors
                .push(format!("{}: {error:#}", worktree.display())),
        }
    }

    // What removed worktrees left in each repository lasts as long as a conversation does.
    let cutoff = crate::types::now() - kept_secs(config) as i64;
    for main in &mains {
        reclaimed.left.extend(worktrees::expire(main, cutoff));
    }

    // The folders all of that was in, where nothing is left in them: `remove_dir` takes only
    // an empty one, so a folder anything else put something in stays.
    for checkout in &checkouts {
        for dir in workspaces::sessions_dirs(&config.workspaces, checkout) {
            let _ = std::fs::remove_dir(dir);
        }
        let _ = std::fs::remove_dir(worktrees::base(checkout));
        let _ = std::fs::remove_dir(checkout.join(".orochi"));
    }

    // What a deleted thread's host wrote on its way: a log nobody can be shown any more.
    let ids: HashSet<&str> = threads.iter().map(|(id, _)| id.as_str()).collect();
    if let Ok(entries) = std::fs::read_dir(data.join("hosts")) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let orphan = path.extension().is_some_and(|e| e == "log")
                && path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .is_some_and(|id| !ids.contains(id));
            if orphan {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    // A team's copied trees, asked for by a conversation that is gone.
    let teams = data.join("collaborations");
    // Copies with no conversation named beside them (made before the name was written, or
    // with the store off) last as long as a conversation would have.
    let kept = std::time::Duration::from_secs(kept_secs(config));
    if let Ok(entries) = std::fs::read_dir(&teams) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let (copies, owner) = if path.extension().is_some_and(|e| e == "owner") {
                (path.with_extension(""), path)
            } else {
                let owner = path.with_extension("owner");
                (path, owner)
            };
            let orphan = match std::fs::read_to_string(&owner) {
                Ok(thread) => !ids.contains(thread.trim()),
                Err(_) => {
                    copies.is_dir()
                        && std::fs::metadata(copies.join("report.json"))
                            .or_else(|_| std::fs::metadata(&copies))
                            .and_then(|m| m.modified())
                            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > kept))
                }
            };
            // A run still going holds its lock, whoever started it.
            if !orphan || (copies.is_dir() && !crate::collaboration::idle(&copies)) {
                continue;
            }
            match std::fs::remove_dir_all(&copies) {
                Ok(()) => reclaimed.sessions.push(copies),
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    reclaimed
                        .errors
                        .push(format!("{}: {error}", copies.display()));
                    continue;
                }
                Err(_) => {}
            }
            let _ = std::fs::remove_file(owner);
        }
    }
    // What telemetry recorded of conversations that are gone. It names no thread, so the
    // store says which runs those were; a run nobody ever recorded a conversation for stays.
    let runs = activity.gone_runs()?;
    if !runs.is_empty() {
        let taken = if data.join("telemetry.sqlite3").exists() {
            crate::storage::Store::open(data).and_then(|store| store.forget_runs(&runs))
        } else {
            Ok(0)
        };
        match taken {
            Ok(gone) => {
                activity.runs_taken(&runs)?;
                if gone > 0 {
                    reclaimed.left.push(format!(
                        "forgot {gone} recorded runs of deleted conversations"
                    ));
                }
            }
            Err(error) => reclaimed.errors.push(format!("telemetry: {error:#}")),
        }
    }
    Ok(reclaimed)
}

/// How long something nobody owns any more is kept: the conversations' own retention, or
/// thirty days where conversations are kept until deleted.
fn kept_secs(config: &Config) -> u64 {
    let days = match config.activity.retention_days {
        0 => 30,
        days => days as u64,
    };
    days * 24 * 60 * 60
}

/// A deleted project, with everything Orochi made or kept for it: what `reclaim_in` takes in
/// `places` (its root and where its conversations worked), then its own sandbox, and — where
/// no other project or conversation is in the same repository — the refs and branches Orochi
/// left there, what it remembered of the place and what was decided about its MCP servers.
/// The folder is the person's and stays. Call it after the project's rows are gone.
pub fn forget_project(
    config: &Config,
    data: &Path,
    activity: &Activity,
    root: &str,
    places: &[String],
    start_vm: bool,
) -> Result<Reclaimed> {
    let mut reclaimed = reclaim_in(config, data, activity, start_vm, places)?;
    let remaining = activity.places()?;
    let still: Vec<PathBuf> = remaining
        .roots
        .iter()
        .chain(remaining.threads.iter().map(|(_, cwd)| cwd))
        .map(|p| canonical(Path::new(p)))
        .collect();
    let folder = canonical(Path::new(root));
    if still.contains(&folder) {
        return Ok(reclaimed);
    }

    // What is kept under the id of each folder nobody works in any more: the runs and agent
    // sessions telemetry recorded there, the choices about its MCP servers, its lock file.
    let emptied: Vec<PathBuf> = places
        .iter()
        .map(|p| canonical(Path::new(p)))
        .chain([folder.clone(), PathBuf::from(root)])
        .filter(|p| !still.contains(p))
        .collect();
    if data.join("telemetry.sqlite3").exists()
        && let Ok(store) = crate::storage::Store::open(data)
    {
        let mut runs = 0;
        for place in &emptied {
            let Ok(id) = store.repository_id(place) else {
                continue;
            };
            runs += store.forget_repository(&id).unwrap_or(0);
            let _ = crate::mcp::reset(data, &id);
            let lock = data.join("locks").join(format!("{id}.lock"));
            if std::fs::File::open(&lock).is_ok_and(|file| file.try_lock().is_ok()) {
                let _ = std::fs::remove_file(lock);
            }
        }
        if runs > 0 {
            reclaimed
                .left
                .push(format!("forgot {runs} recorded runs of the project"));
        }
    }

    let own = sandbox::State::load(data).ok().and_then(|state| {
        state
            .exact(&folder)
            .or_else(|| state.exact(Path::new(root)))
            .filter(|project| !sandbox::ops::is_session(project))
            .cloned()
    });
    if let Some(project) = own {
        let running = config.sandbox.client != crate::config::SandboxClient::Lima
            || sandbox::ops::vm_status(&config.sandbox)
                .ok()
                .flatten()
                .as_deref()
                == Some("Running");
        if !running && !start_vm {
            reclaimed.sandboxes_waiting += 1;
        } else {
            match sandbox::ops::remove(&config.sandbox, data, &project.root) {
                Ok(project) => reclaimed.sandboxes.push(project.name),
                Err(error) => reclaimed.errors.push(format!("{error:#}")),
            }
        }
    }

    let main = worktrees::main_checkout(&folder).unwrap_or_else(|_| folder.clone());
    let shared = still
        .iter()
        .any(|p| worktrees::main_checkout(p).unwrap_or_else(|_| p.clone()) == main);
    if shared {
        return Ok(reclaimed);
    }
    if main.join(".git").exists() {
        reclaimed
            .left
            .extend(worktrees::purge(&main, &config.workspaces.branch_prefix));
    }
    if !crate::memory::Memory::forget_place(data, &main).is_empty() {
        reclaimed
            .left
            .push(format!("forgot what was remembered of {}", main.display()));
    }
    if data.join("telemetry.sqlite3").exists()
        && let Ok(store) = crate::storage::Store::open(data)
        && let Ok(id) = store.repository_id(&main)
    {
        let _ = store.forget_repository(&id);
        let _ = crate::mcp::reset(data, &id);
    }
    Ok(reclaimed)
}

/// A session directory's helper worktrees and merge trials, removed through git so the
/// repository forgets them; the directory itself goes after.
fn take_session(directory: &Path) -> Result<()> {
    let manifest = directory.join("workspaces.json");
    let Ok(bytes) = std::fs::read(&manifest) else {
        return Ok(());
    };
    let Ok(recorded) = serde_json::from_slice::<workspaces::Workspaces>(&bytes) else {
        return Ok(());
    };
    if !recorded.source.is_dir() {
        return Ok(());
    }
    let mut state = workspaces::Workspaces::open(&recorded.source, directory)?;
    for name in state.names() {
        state.remove(&name)?;
    }
    let _ = crate::merge::sweep_trials(&recorded.source, directory);
    Ok(())
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Recover helper checkouts after an interrupted host, even when its thread still exists.
/// Never enumerate arbitrary folders or take an unlocked manifest alone as proof of ownership.
pub fn recover_helpers(config: &Config, activity: &Activity) -> Result<Vec<String>> {
    let mut query = activity.connection().prepare(
        "SELECT id,cwd FROM threads WHERE id IN
         (SELECT thread_id FROM workspaces WHERE state='open')",
    )?;
    let threads = query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut errors = Vec::new();
    for (thread, cwd) in threads {
        let source = Path::new(&cwd);
        for sessions in workspaces::sessions_dirs(&config.workspaces, source) {
            let dir = sessions.join(crate::context::hash(&[thread.as_bytes()]));
            if !dir.join("workspaces.json").is_file() || dir.is_symlink() {
                continue;
            }
            if let Err(error) = recover_session(activity, &thread, source, &dir) {
                errors.push(format!("{}: {error:#}", dir.display()));
            }
        }
    }
    Ok(errors)
}

fn recover_session(
    activity: &Activity,
    thread: &str,
    source: &Path,
    directory: &Path,
) -> Result<()> {
    let Some(_live) = workspaces::hold(directory)? else {
        return Ok(());
    };
    let mut state = workspaces::Workspaces::open(source, directory)?;
    if state.workspaces.is_empty() {
        return Ok(());
    }
    let mut known = activity.connection().prepare(
        "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id=?1 AND thread_id=?2 AND name=?3
           AND root=?4 AND base=?5 AND state='open')",
    )?;
    for workspace in &state.workspaces {
        let Some(id) = workspace.id else {
            return Ok(());
        };
        let path = state.directory.join(&workspace.name);
        if workspace.name.is_empty()
            || !workspace
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || path.is_symlink()
            || (path.exists() && !path.join(".git").is_file())
            || !workspace.root.starts_with(&path)
            || !known.query_row(
                rusqlite::params![
                    id.to_string(),
                    thread,
                    workspace.name,
                    workspace.root.display().to_string(),
                    workspace.base
                ],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
    }
    // Keep recovery patches and conversation data. Only scratch trials and helpers go.
    let trials = state.directory.join("trials");
    if trials.is_dir() && !trials.is_symlink() {
        for trial in activity.merges(thread)? {
            if state.find(&trial.workspace).is_some()
                && trial.worktree == trials.join(format!("{}-{}", trial.workspace, trial.n))
                && !trial.worktree.is_symlink()
                && trial.worktree.join(".git").is_file()
            {
                crate::merge::discard(source, &trial)?;
            }
        }
    }
    for closed in state.close_all(&workspaces::Tools::default())? {
        if state.find(&closed.name).is_none() {
            activity.close_workspace(thread, &closed)?;
        }
    }
    Ok(())
}
