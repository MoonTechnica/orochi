use orochi::workspaces::{Finish, Tools, Workspaces, directory};
use std::{path::Path, process::Command};
fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@localhost"]);
    std::fs::write(dir.path().join("tracked"), "original").unwrap();
    std::fs::write(dir.path().join(".gitignore"), ".orochi/\nignored\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "initial"]);
    dir
}
#[test]
fn workers_snapshot_dirty_files_without_changing_the_source_index_and_keep_results() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    std::fs::write(root.join("tracked"), "staged").unwrap();
    git(&root, &["add", "tracked"]);
    std::fs::write(root.join("tracked"), "unstaged").unwrap();
    std::fs::write(root.join("new"), "new").unwrap();
    std::fs::write(root.join("ignored"), "ignore").unwrap();
    let index = std::fs::read(root.join(".git/index")).unwrap();
    let head = git(&root, &["rev-parse", "HEAD"]);
    let directory = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &directory).unwrap();
    let a = state.create("worker").unwrap();
    let b = state.create("worker").unwrap();
    assert_ne!(a, b);
    assert_eq!(
        std::fs::read_to_string(a.join("tracked")).unwrap(),
        "unstaged"
    );
    assert_eq!(std::fs::read_to_string(b.join("new")).unwrap(), "new");
    assert!(!a.join("ignored").exists());
    assert!(!a.join(".orochi").exists());
    std::fs::write(a.join("tracked"), "worker a").unwrap();
    assert_eq!(
        std::fs::read_to_string(b.join("tracked")).unwrap(),
        "unstaged"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("tracked")).unwrap(),
        "unstaged"
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
    let resumed = Workspaces::open(&root, &directory).unwrap();
    assert_eq!(resumed.workspaces.len(), 2);
    assert_eq!(
        std::fs::read_to_string(resumed.workspaces[0].root.join("tracked")).unwrap(),
        "worker a"
    );
    let other = Workspaces::open(
        &root,
        &orochi::workspaces::directory(&Default::default(), &root, "two"),
    )
    .unwrap();
    assert_ne!(resumed.directory, other.directory);
    assert!(other.workspaces.is_empty());
}
/// What running the work leaves behind is no edit: in a repository with no `.gitignore` for it,
/// a helper's `__pycache__` was refused as outside its assignment, and its result with it.
#[test]
fn caches_left_by_running_the_work_are_neither_merged_nor_held_against_a_helper() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    let directory = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &directory).unwrap();
    let work = state.create("worker").unwrap();
    state.workspaces[0].paths = vec!["kit/a.py".to_owned()];
    std::fs::create_dir_all(work.join("kit/__pycache__")).unwrap();
    std::fs::write(work.join("kit/a.py"), "a = 1\n").unwrap();
    std::fs::write(work.join("kit/__pycache__/a.cpython-313.pyc"), "x").unwrap();
    let closed = state
        .close("worker", Finish::Merge, &Tools::default(), "part")
        .unwrap();
    assert_eq!(closed.error, None);
    assert_eq!(closed.merged, ["kit/a.py"]);
    assert!(root.join("kit/a.py").exists());
    assert!(!root.join("kit/__pycache__").exists());
}
#[test]
fn invalid_names_and_non_git_sources_fail_without_modifying_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Workspaces::open(
        dir.path(),
        &directory(&Default::default(), dir.path(), "one"),
    )
    .unwrap();
    for name in ["../escape", "/tmp/escape", "", "has space"] {
        assert!(state.create(name).is_err());
    }
    assert!(state.create("worker").is_err());
    assert!(state.workspaces.is_empty());
}
#[test]
fn a_session_started_inside_a_subdirectory_runs_workers_in_that_subdirectory() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("package")).unwrap();
    std::fs::write(root.join("package/new"), "package").unwrap();
    let source = root.join("package");
    let mut state =
        Workspaces::open(&source, &directory(&Default::default(), &source, "one")).unwrap();
    let worker = state.create("writer").unwrap();
    assert!(worker.ends_with("writer/package"));
    assert_eq!(
        std::fs::read_to_string(worker.join("new")).unwrap(),
        "package"
    );
}

#[test]
fn a_session_can_start_from_a_linked_worktree_with_external_git_metadata() {
    let repo = repository();
    let linked_parent = tempfile::tempdir().unwrap();
    let linked = linked_parent.path().join("linked");
    git(
        repo.path(),
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    let linked = linked.canonicalize().unwrap();
    let mut state =
        Workspaces::open(&linked, &directory(&Default::default(), &linked, "session")).unwrap();
    assert_eq!(
        state.git_common().unwrap(),
        repo.path().canonicalize().unwrap().join(".git")
    );
    let worker = state.create("implementer").unwrap();
    assert_eq!(
        git(
            &worker,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"]
        ),
        state.git_common().unwrap().display().to_string()
    );
    assert_eq!(
        std::fs::read_to_string(worker.join("tracked")).unwrap(),
        "original"
    );
}

fn worktrees(root: &Path) -> usize {
    git(root, &["worktree", "list", "--porcelain"])
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .count()
}

#[test]
fn closing_a_worktree_merges_its_changes_three_way_into_the_tree_and_removes_it() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    std::fs::write(root.join("lines"), "one\ntwo\nthree\n").unwrap();
    git(&root, &["add", "lines"]);
    git(&root, &["commit", "-m", "lines"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let index = std::fs::read(root.join(".git/index")).unwrap();
    let directory = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &directory).unwrap();
    let worker = state.create("worker").unwrap();
    // The helper changes the last line and adds a file; meanwhile the user changes the first
    // line, and what the helper did lands on top of that without touching the user's edit.
    std::fs::write(worker.join("lines"), "one\ntwo\nTHREE\n").unwrap();
    std::fs::write(worker.join("added.txt"), "from the helper").unwrap();
    std::fs::write(root.join("lines"), "ONE\ntwo\nthree\n").unwrap();
    let closed = state
        .close(
            "worker",
            Finish::Merge,
            &Tools::default(),
            "Implement the thing",
        )
        .unwrap();
    assert_eq!(closed.how, "merge");
    assert_eq!(closed.changed, ["added.txt", "lines"]);
    assert_eq!(closed.merged, ["added.txt", "lines"]);
    assert!(closed.conflicts.is_empty() && closed.patch.is_none() && closed.error.is_none());
    assert_eq!(
        std::fs::read_to_string(root.join("lines")).unwrap(),
        "ONE\ntwo\nTHREE\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("added.txt")).unwrap(),
        "from the helper"
    );
    // The worktree is gone, the manifest forgot it, and the user's HEAD and index are as
    // they were: the change arrived as uncommitted edits, for the user to commit.
    assert!(!worker.exists());
    assert_eq!(worktrees(&root), 1);
    assert!(
        Workspaces::open(&root, &directory)
            .unwrap()
            .workspaces
            .is_empty()
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
    assert!(
        closed.describe().contains("2 files merged"),
        "{}",
        closed.describe()
    );

    // A worktree that changed nothing just goes.
    let idle = state.create("idle").unwrap();
    let closed = state
        .close("idle", Finish::Merge, &Tools::default(), "")
        .unwrap();
    assert!(closed.changed.is_empty() && closed.patch.is_none());
    assert!(!idle.exists());
    assert_eq!(worktrees(&root), 1);
}

#[test]
fn a_conflicting_or_discarded_worktree_is_kept_as_a_patch_and_removed() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    std::fs::write(root.join("lines"), "one\ntwo\nthree\n").unwrap();
    git(&root, &["add", "lines"]);
    git(&root, &["commit", "-m", "lines"]);
    let directory = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &directory).unwrap();
    let worker = state.create("worker").unwrap();
    std::fs::write(worker.join("lines"), "one\ntwo\nTHREE\n").unwrap();
    std::fs::write(worker.join("added.txt"), "from the helper").unwrap();
    std::fs::write(root.join("lines"), "one\ntwo\nthree!\n").unwrap();
    let closed = state
        .close("worker", Finish::Merge, &Tools::default(), "")
        .unwrap();
    // The same line changed on both sides: nothing is written, not even the file that would
    // have merged cleanly, and the whole change waits as a patch.
    assert_eq!(closed.conflicts, ["lines"]);
    assert!(closed.merged.is_empty());
    assert!(!root.join("added.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("lines")).unwrap(),
        "one\ntwo\nthree!\n"
    );
    let patch = closed.patch.clone().unwrap();
    assert_eq!(patch, directory.join("worker.patch"));
    let text = std::fs::read_to_string(&patch).unwrap();
    assert!(
        text.contains("+THREE") && text.contains("added.txt"),
        "{text}"
    );
    assert!(!worker.exists());
    assert_eq!(worktrees(&root), 1);
    assert!(closed.describe().contains("conflicts in lines"));

    // Discarding keeps a patch too, under the next free name.
    let again = state.create("worker").unwrap();
    std::fs::write(again.join("other.txt"), "x").unwrap();
    let closed = state
        .close("worker", Finish::Discard, &Tools::default(), "")
        .unwrap();
    assert_eq!(
        closed.patch.as_deref(),
        Some(directory.join("worker-2.patch").as_path())
    );
    assert!(!again.exists());
    assert_eq!(worktrees(&root), 1);
}

#[test]
fn a_worktree_closed_as_a_pull_request_is_replayed_onto_head_pushed_and_opened_with_gh() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-q"]);
    git(
        &root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    let branch = git(&root, &["branch", "--show-current"]);
    git(&root, &["push", "-q", "-u", "origin", &branch]);
    let log = root.join(".orochi/gh.log");
    std::fs::create_dir_all(root.join(".orochi")).unwrap();
    let gh = root.join(".orochi/gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\necho https://example.test/pull/1\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The user's uncommitted edit is in the helper's snapshot but must not reach the pull
    // request: only what the helper changed is replayed onto the current HEAD.
    std::fs::write(root.join("tracked"), "user's unfinished edit").unwrap();
    let directory = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &directory).unwrap();
    let worker = state.create("feature").unwrap();
    std::fs::write(worker.join("feature.txt"), "implemented").unwrap();
    let tools = Tools {
        gh: Some(gh.clone()),
        branch_prefix: "orochi/".into(),
    };
    let closed = state
        .close("feature", Finish::Pr, &tools, "Add the feature")
        .unwrap();
    assert_eq!(closed.error, None);
    assert_eq!(closed.branch.as_deref(), Some("orochi/feature"));
    assert_eq!(closed.pr.as_deref(), Some("https://example.test/pull/1"));
    assert!(closed.patch.is_none());
    let pushed = git(remote.path(), &["rev-parse", "orochi/feature"]);
    assert_eq!(
        git(remote.path(), &["show", "orochi/feature:feature.txt"]),
        "implemented"
    );
    assert_eq!(
        git(remote.path(), &["show", "orochi/feature:tracked"]),
        "original"
    );
    assert_eq!(
        git(remote.path(), &["rev-parse", "orochi/feature^"]),
        git(&root, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(remote.path(), &["log", "-1", "--format=%s", &pushed]),
        "Add the feature"
    );
    let asked = std::fs::read_to_string(&log).unwrap();
    assert!(
        asked.contains("pr create --head orochi/feature --title Add the feature")
            && asked.contains(&format!("--base {branch}")),
        "{asked}"
    );
    assert!(!worker.exists());
    assert_eq!(worktrees(&root), 1);
    assert_eq!(
        std::fs::read_to_string(root.join("tracked")).unwrap(),
        "user's unfinished edit"
    );
    assert!(!root.join("feature.txt").exists());

    // Without `gh` the branch is still pushed, and the result says what is missing.
    let again = state.create("feature").unwrap();
    std::fs::write(again.join("second.txt"), "more").unwrap();
    let closed = state
        .close(
            "feature",
            Finish::Pr,
            &Tools {
                gh: None,
                branch_prefix: "orochi/".into(),
            },
            "",
        )
        .unwrap();
    assert_eq!(closed.branch.as_deref(), Some("orochi/feature-2"));
    assert!(closed.pr.is_none());
    assert!(
        closed.error.as_deref().unwrap().contains("gh"),
        "{closed:?}"
    );
    assert_eq!(
        git(remote.path(), &["show", "orochi/feature-2:second.txt"]),
        "more"
    );
    assert_eq!(worktrees(&root), 1);
}

#[test]
fn a_conversations_leftover_worktrees_are_closed_and_dead_sessions_are_pruned_but_live_ones_kept() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    let one = directory(&Default::default(), &root, "one");
    let mut first = Workspaces::open(&root, &one).unwrap();
    let a = first.create("a").unwrap();
    std::fs::write(a.join("a.txt"), "a").unwrap();
    first.create("b").unwrap();
    let closed = first.close_all(&Tools::default()).unwrap();
    assert_eq!(closed.len(), 2);
    assert_eq!(closed[0].how, "closed");
    assert_eq!(
        closed[0].patch.as_deref(),
        Some(one.join("a.patch").as_path())
    );
    assert!(closed[1].patch.is_none());
    assert_eq!(worktrees(&root), 1);
    assert!(!root.join("a.txt").exists(), "nothing is merged unasked");

    // Two more sessions: one held by a live process, one whose process is gone.
    let two = directory(&Default::default(), &root, "two");
    let live = orochi::workspaces::hold(&two).unwrap().unwrap();
    let mut second = Workspaces::open(&root, &two).unwrap();
    let kept = second.create("kept").unwrap();
    let three = directory(&Default::default(), &root, "three");
    let mut third = Workspaces::open(&root, &three).unwrap();
    let gone = third.create("gone").unwrap();
    std::fs::write(gone.join("g.txt"), "g").unwrap();
    assert_eq!(worktrees(&root), 3);
    let report = orochi::workspaces::prune(&Default::default(), &root, &Tools::default()).unwrap();
    let pruned: Vec<_> = report.iter().map(|(d, _)| d.clone()).collect();
    assert!(pruned.contains(&three), "{pruned:?}");
    assert!(
        !pruned.contains(&one),
        "a session with nothing to close is not news: {pruned:?}"
    );
    assert!(
        !pruned.contains(&two),
        "a held session is left alone: {pruned:?}"
    );
    assert!(kept.exists());
    assert!(!gone.exists());
    assert!(three.join("gone.patch").is_file());
    assert!(
        one.join("a.patch").is_file(),
        "a patch keeps its session directory"
    );
    assert_eq!(worktrees(&root), 2);
    drop(live);
    // A `git` another test is starting at this moment holds a copy of the lock between its
    // fork and its exec, so the session reads as held for an instant after its holder let go.
    for _ in 0..100 {
        orochi::workspaces::prune(&Default::default(), &root, &Tools::default()).unwrap();
        if !kept.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!kept.exists());
    assert!(
        !two.exists(),
        "a dead session directory with nothing left in it goes too"
    );
    assert_eq!(worktrees(&root), 1);
}

mod thread_worktrees {
    use super::{git, repository};
    use orochi::{
        activity::{Activity, Origin},
        config::Config,
        reclaim::{reclaim, reclaim_in},
        types::Overrides,
        workspaces::{Workspaces, directory, hold},
        worktrees,
    };
    use std::path::Path;

    fn thread(activity: &Activity, cwd: &Path) -> String {
        let project = activity.project_for(cwd, "salt").unwrap();
        activity
            .create_thread(
                &project,
                cwd,
                None,
                "repo",
                Origin::Desktop,
                &Overrides::default(),
                "ask",
            )
            .unwrap()
    }
    fn listed(root: &Path) -> String {
        git(root, &["worktree", "list", "--porcelain"])
    }

    #[test]
    fn interrupted_helpers_are_recovered_only_when_unlocked_and_owned() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        let id = thread(&activity, &root);
        let dir = directory(&Default::default(), &root, &id);
        let mut state = Workspaces::open(&root, &dir).unwrap();
        let worker = state.create("worker").unwrap();
        let file = worker.join("report.txt");
        std::fs::write(&file, "keep me").unwrap();
        let recover = || {
            assert!(
                orochi::reclaim::recover_helpers(&Config::default(), &activity)
                    .unwrap()
                    .is_empty()
            )
        };
        recover();
        assert!(file.exists());
        let held = hold(&dir).unwrap().unwrap();
        activity
            .open_workspace(&id, state.find("worker").unwrap(), None)
            .unwrap();
        recover();
        assert!(file.exists());
        let trial = orochi::merge::trial(&root, state.find("worker").unwrap(), &dir, 1).unwrap();
        activity.record_merge(&id, &trial).unwrap();
        let unrelated = dir.join("trials/unrelated");
        std::fs::create_dir(&unrelated).unwrap();
        drop(held);
        // Parallel git processes can briefly inherit an open lock across fork.
        for _ in 0..50 {
            recover();
            if !worker.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!worker.exists());
        assert!(!trial.worktree.exists());
        assert!(unrelated.exists());
        assert!(
            std::fs::read_to_string(dir.join("worker.patch"))
                .unwrap()
                .contains("keep me")
        );
        assert_eq!(activity.team(&id).unwrap().workspaces[0].state, "patch");
        recover();
        assert!(!dir.join("worker-2.patch").exists());
    }

    #[test]
    fn a_deleted_project_leaves_no_thread_worktree_behind() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let activity = Activity::open(data.path(), 0).unwrap();
        let tree = worktrees::create(&root, "feature", "orochi/").unwrap();
        let project = activity.project_for(&root, "salt").unwrap();
        activity
            .create_thread(
                &project,
                &tree,
                None,
                "repo",
                Origin::Desktop,
                &Overrides::default(),
                "ask",
            )
            .unwrap();
        std::fs::write(tree.join("tracked"), "unfinished").unwrap();
        // What its host wrote, and another conversation's, which is not this one's to take.
        let other = thread(&activity, data.path());
        let logs = data.path().join("hosts");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("gone-thread.log"), "said").unwrap();
        std::fs::write(logs.join(format!("{other}.log")), "said").unwrap();
        // A team's copies the deleted conversation asked for, and one the other still owns.
        let teams = data.path().join("collaborations");
        for (name, owner) in [("a", "gone-thread"), ("b", other.as_str())] {
            std::fs::create_dir_all(teams.join(name).join("baseline")).unwrap();
            std::fs::write(teams.join(format!("{name}.owner")), owner).unwrap();
        }
        assert!(activity.delete_project(&project).unwrap());
        // The store names the repository nowhere now, so a plain reclaim cannot find it.
        let taken = reclaim(&config, data.path(), &activity, true).unwrap();
        assert!(taken.worktrees.is_empty(), "{:?}", taken.lines());
        assert!(tree.exists());
        let gone = [root.to_string_lossy().into_owned()];
        let taken = reclaim_in(&config, data.path(), &activity, true, &gone).unwrap();
        assert_eq!(taken.worktrees.len(), 1, "{:?}", taken.lines());
        assert!(!tree.exists());
        assert!(
            taken.worktrees[0].kept.is_some(),
            "uncommitted work is a ref"
        );
        assert!(
            !root.join(".orochi").exists(),
            "the folders it was in are not left empty behind it"
        );
        assert!(!logs.join("gone-thread.log").exists());
        assert!(logs.join(format!("{other}.log")).exists());
        assert!(!teams.join("a").exists() && !teams.join("a.owner").exists());
        assert!(teams.join("b/baseline").exists() && teams.join("b.owner").exists());
    }

    #[test]
    fn what_a_project_deleted_long_ago_left_is_found_through_the_place_orochi_remembers() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let activity = Activity::open(data.path(), 0).unwrap();
        let tree = worktrees::create(&root, "feature", "orochi/").unwrap();
        // No project and no thread names the repository; only the memory's list of places does.
        let memory = data.path().join("memory");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(
            memory.join("places.json"),
            serde_json::json!({ "id": {
                "name": "repo", "root": root, "remote": null, "owner": null,
                "inferred": null, "joined": null, "sealed": false,
            }})
            .to_string(),
        )
        .unwrap();
        // Copies no conversation is named beside: one from long ago, one still being
        // continued by some process, one from today.
        let teams = data.path().join("collaborations");
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(90 * 86400);
        for name in ["old", "held", "fresh"] {
            std::fs::create_dir_all(teams.join(name).join("baseline")).unwrap();
            let report = std::fs::File::create(teams.join(name).join("report.json")).unwrap();
            if name != "fresh" {
                report.set_modified(long_ago).unwrap();
            }
        }
        let held = std::fs::File::create(teams.join("held/.run.lock")).unwrap();
        held.try_lock().unwrap();

        let taken = reclaim(&config, data.path(), &activity, true).unwrap();
        assert_eq!(taken.worktrees.len(), 1, "{:?}", taken.lines());
        assert!(!tree.exists());
        assert!(!teams.join("old").exists());
        assert!(
            teams.join("held/baseline").exists(),
            "a run under way is nobody's garbage"
        );
        assert!(teams.join("fresh/baseline").exists());
    }

    #[test]
    fn what_a_removed_worktree_left_expires_and_a_deleted_project_takes_it_all_at_once() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let activity = Activity::open(data.path(), 0).unwrap();
        let project = activity.project_for(&root, "salt").unwrap();
        // A worktree with a commit of its own and something uncommitted, and its conversation.
        let tree = worktrees::create(&root, "feature", "orochi/").unwrap();
        let only = thread(&activity, &tree);
        std::fs::write(tree.join("tracked"), "committed there").unwrap();
        git(
            &tree,
            &[
                "-c",
                "user.email=t@e",
                "-c",
                "user.name=t",
                "commit",
                "-qam",
                "there",
            ],
        );
        std::fs::write(tree.join("tracked"), "unfinished").unwrap();
        assert!(activity.delete_thread(&only).unwrap());
        let taken = reclaim(&config, data.path(), &activity, true).unwrap();
        assert_eq!(taken.worktrees.len(), 1, "{:?}", taken.lines());
        let refs = || git(&root, &["for-each-ref", "--format=%(refname)"]);
        assert!(refs().contains("refs/orochi/kept/feature"));
        assert!(
            refs().contains("refs/heads/orochi/feature"),
            "unmerged, so left"
        );
        // Within the time a conversation would last, both are still there to come back for.
        assert!(worktrees::expire(&root, orochi::types::now() - 60).is_empty());
        assert!(refs().contains("refs/orochi/kept/feature"));
        // Past it they go, and what dated the branch goes with it.
        let gone = worktrees::expire(&root, orochi::types::now() + 60);
        assert_eq!(gone.len(), 2, "{gone:?}");
        assert!(!refs().contains("orochi"), "{}", refs());
        assert!(
            !std::fs::read_to_string(root.join(".git/config"))
                .unwrap()
                .contains("orochi-left")
        );

        // The project itself deleted: a branch Orochi made, a kept ref, the notes about the
        // place and the line in info/exclude all go, with no waiting.
        let tree = worktrees::create(&root, "second", "orochi/").unwrap();
        thread(&activity, &tree);
        std::fs::write(tree.join("tracked"), "committed there").unwrap();
        git(
            &tree,
            &[
                "-c",
                "user.email=t@e",
                "-c",
                "user.name=t",
                "commit",
                "-qam",
                "there",
            ],
        );
        std::fs::write(tree.join("tracked"), "unfinished").unwrap();
        let memory = data.path().join("memory");
        std::fs::create_dir_all(memory.join("repos/id")).unwrap();
        std::fs::create_dir_all(memory.join("repos/other")).unwrap();
        std::fs::create_dir_all(memory.join("members/reviewer/repos/id")).unwrap();
        std::fs::create_dir_all(memory.join("history/abc")).unwrap();
        std::fs::write(memory.join("history/abc/path"), "repos/id/MEMORY.md").unwrap();
        std::fs::write(memory.join("repos/id/MEMORY.md"), "- a note").unwrap();
        let place = |root: &std::path::Path| {
            serde_json::json!({
                "name": "repo", "root": root, "remote": null, "owner": null,
                "inferred": null, "joined": null, "sealed": false,
            })
        };
        std::fs::write(
            memory.join("places.json"),
            serde_json::json!({ "id": place(&root), "other": place(std::path::Path::new("/elsewhere")) })
                .to_string(),
        )
        .unwrap();
        let places = [
            root.to_string_lossy().into_owned(),
            tree.to_string_lossy().into_owned(),
        ];
        assert!(activity.delete_project(&project).unwrap());
        let taken = orochi::reclaim::forget_project(
            &config,
            data.path(),
            &activity,
            &places[0],
            &places,
            true,
        )
        .unwrap();
        assert!(taken.errors.is_empty(), "{:?}", taken.lines());
        assert!(!tree.exists());
        assert!(!refs().contains("orochi"), "{}", refs());
        assert!(!root.join(".orochi").exists());
        assert!(
            !std::fs::read_to_string(root.join(".git/info/exclude"))
                .unwrap()
                .contains(".orochi"),
            "the repository is as it was before Orochi worked in it"
        );
        assert!(!memory.join("repos/id").exists());
        assert!(!memory.join("members/reviewer/repos/id").exists());
        assert!(!memory.join("history/abc").exists());
        assert!(
            memory.join("repos/other").exists(),
            "another place's notes are not this one's"
        );
        let left = std::fs::read_to_string(memory.join("places.json")).unwrap();
        assert!(left.contains("other") && !left.contains("\"id\""), "{left}");
        assert!(
            root.join("tracked").exists(),
            "the folder is the person's and stays"
        );
    }

    #[test]
    fn what_telemetry_recorded_of_a_deleted_conversation_or_project_goes_and_nothing_else() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let store = orochi::storage::Store::open(data.path()).unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        let here = store.repository_id(&root).unwrap();
        let run = |id: &str, repository: &str| {
            store
                .connection()
                .execute(
                    "INSERT INTO runs (id, task_id, repository_id, task_type, agent, model, started_at, record)
                     VALUES (?1, ?1, ?2, 'implementation', 'a', 'm', 1, '{}')",
                    [id, repository],
                )
                .unwrap();
        };
        let attempt = |thread: &str, run: &str| {
            activity
                .connection()
                .execute_batch(&format!(
                    "INSERT INTO turns (id, thread_id, ordinal, state, source, created_at)
                       VALUES ('t-{run}', '{thread}', 1, 'completed', 'desktop', 1);
                     INSERT INTO seats (id, turn_id, ordinal, role, state, started_at)
                       VALUES ('s-{run}', 't-{run}', 1, 'lead', 'done', 1);
                     INSERT INTO attempts (id, seat_id, n, agent, provider, model, run_id, started_at)
                       VALUES ('a-{run}', 's-{run}', 1, 'a', 'p', 'm', '{run}', 1);"
                ))
                .unwrap();
        };
        let (gone, kept) = (thread(&activity, &root), thread(&activity, &root));
        run("of-gone", &here);
        run("of-kept", &here);
        run("elsewhere", "another-repository");
        attempt(&gone, "of-gone");
        attempt(&kept, "of-kept");
        let recorded = || -> Vec<String> {
            let mut statement = store
                .connection()
                .prepare("SELECT id FROM runs ORDER BY id")
                .unwrap();
            statement
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };

        assert!(activity.delete_thread(&gone).unwrap());
        reclaim(&config, data.path(), &activity, true).unwrap();
        assert_eq!(recorded(), ["elsewhere", "of-kept"]);
        assert!(activity.gone_runs().unwrap().is_empty(), "taken once");

        // The project deleted: what was recorded in its folder goes, a conversation or not.
        run("one-shot-here", &here);
        let project = activity.project_for(&root, "salt").unwrap();
        let places = [root.to_string_lossy().into_owned()];
        assert!(activity.delete_project(&project).unwrap());
        orochi::reclaim::forget_project(&config, data.path(), &activity, &places[0], &places, true)
            .unwrap();
        assert_eq!(
            recorded(),
            ["elsewhere"],
            "another repository's record is not this one's"
        );
    }

    #[test]
    fn a_deleted_resident_leaves_no_folder_no_project_and_no_record_of_its_runs() {
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let store = orochi::storage::Store::open(data.path()).unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        let (thread, home) = orochi::resident::create(
            &config,
            &store,
            &activity,
            data.path(),
            "scout",
            "watch",
            "home",
        )
        .unwrap();
        assert!(home.join("NOTES.md").exists() || std::fs::read_dir(&home).unwrap().count() > 0);
        let home_text = home.display().to_string();
        assert!(orochi::resident::forget(&activity, &thread, &home_text).unwrap());
        let taken =
            orochi::resident::clear(&config, data.path(), &activity, &home_text, true).unwrap();
        assert!(taken.errors.is_empty(), "{:?}", taken.lines());
        assert!(
            !home.exists(),
            "Orochi made the folder for the resident, and it goes with it"
        );
        let places = activity.places().unwrap();
        assert!(
            places.roots.is_empty() && places.threads.is_empty(),
            "no project row is left for it"
        );
    }

    #[test]
    fn a_thread_worktree_lasts_until_the_last_thread_working_in_it_is_deleted() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = Config::default();
        let activity = Activity::open(data.path(), 0).unwrap();
        let tree = worktrees::create(&root, "feature", "orochi/").unwrap();
        assert_eq!(tree, root.join(".orochi/worktrees/feature"));
        assert!(
            !tree.to_string_lossy().ends_with('/'),
            "the thread's cwd is the worktree itself, with no trailing separator"
        );
        assert_eq!(git(&tree, &["branch", "--show-current"]), "orochi/feature");
        assert!(
            std::fs::read_to_string(root.join(".git/info/exclude"))
                .unwrap()
                .lines()
                .any(|l| l == ".orochi/"),
            "the checkouts under .orochi/ stay out of git status"
        );
        // Two conversations in one worktree: the first one's deletion leaves it for the second.
        let first = thread(&activity, &tree);
        let second = thread(&activity, &tree);
        std::fs::write(tree.join("tracked"), "unfinished").unwrap();
        assert!(activity.delete_thread(&first).unwrap());
        let taken = reclaim(&config, data.path(), &activity, true).unwrap();
        assert!(taken.worktrees.is_empty(), "{:?}", taken.lines());
        assert!(tree.exists());
        assert!(activity.delete_thread(&second).unwrap());
        let taken = reclaim(&config, data.path(), &activity, true).unwrap();
        assert_eq!(taken.worktrees.len(), 1, "{:?}", taken.lines());
        assert!(!tree.exists());
        assert!(!listed(&root).contains("feature"));
        // Nothing was lost: what it had not committed is a ref, and an unmerged-nothing branch
        // (no commits of its own) is gone with it.
        let kept = taken.worktrees[0].kept.clone().unwrap();
        assert_eq!(
            git(&root, &["show", &format!("{kept}:tracked")]),
            "unfinished"
        );
        assert!(taken.worktrees[0].branch_deleted);
        assert_eq!(
            std::fs::read_to_string(root.join("tracked")).unwrap(),
            "original"
        );
    }

    #[test]
    fn a_thread_worktree_with_commits_of_its_own_keeps_its_branch() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        let tree = worktrees::create(&root, "work", "orochi/").unwrap();
        std::fs::write(tree.join("tracked"), "committed").unwrap();
        git(&tree, &["commit", "-am", "work"]);
        let id = thread(&activity, &tree);
        activity.delete_thread(&id).unwrap();
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert_eq!(taken.worktrees.len(), 1);
        assert!(!taken.worktrees[0].branch_deleted);
        assert!(taken.worktrees[0].kept.is_none());
        assert_eq!(git(&root, &["show", "orochi/work:tracked"]), "committed");
        // Asked for by name again, the worktree comes back on that branch.
        let again = worktrees::create(&root, "work", "orochi/").unwrap();
        assert_eq!(
            std::fs::read_to_string(again.join("tracked")).unwrap(),
            "committed"
        );
    }

    #[test]
    fn a_held_thread_worktree_is_not_taken_even_before_a_thread_records_it() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        // The project is known, as it is once anything ran there.
        let id = thread(&activity, &root);
        let tree = worktrees::create(&root, "starting", "orochi/").unwrap();
        let held = worktrees::hold(&tree).unwrap();
        let also = worktrees::hold(&tree).unwrap();
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert!(taken.worktrees.is_empty());
        drop(held);
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert!(
            taken.worktrees.is_empty(),
            "a second holder still works there"
        );
        drop(also);
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert_eq!(taken.worktrees.len(), 1);
        assert!(!tree.exists());
        assert!(root.exists(), "the project itself is never one of them");
        assert!(activity.delete_thread(&id).unwrap());
    }

    #[test]
    fn a_deleted_threads_session_directory_goes_whole_and_a_live_ones_stays() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let activity = Activity::open(data.path(), 0).unwrap();
        let gone = thread(&activity, &root);
        let kept = thread(&activity, &root);
        let running = thread(&activity, &root);
        let mut sessions = vec![];
        for id in [&gone, &kept, &running] {
            let dir = directory(&Default::default(), &root, id);
            let mut work = Workspaces::open(&root, &dir).unwrap();
            work.create("helper").unwrap();
            std::fs::write(dir.join("helper.patch"), "x").unwrap();
            sessions.push(dir.canonicalize().unwrap());
        }
        let live = hold(&sessions[2]).unwrap().unwrap();
        for id in [&gone, &running] {
            activity.delete_thread(id).unwrap();
        }
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert_eq!(
            taken.sessions,
            vec![sessions[0].clone()],
            "{:?}",
            taken.lines()
        );
        assert!(!sessions[0].exists());
        assert!(sessions[1].join("helper").exists());
        assert!(
            sessions[2].join("helper").exists(),
            "a process still holds it"
        );
        let worktrees = listed(&root);
        assert!(!worktrees.contains(sessions[0].to_str().unwrap()));
        assert!(worktrees.contains(sessions[1].to_str().unwrap()));
        drop(live);
        let taken = reclaim(&Config::default(), data.path(), &activity, true).unwrap();
        assert_eq!(taken.sessions, vec![sessions[2].clone()]);
        assert!(sessions[1].exists());
    }

    #[test]
    fn a_thread_started_with_worktree_works_there_and_deleting_it_removes_the_worktree() {
        let repo = repository();
        let root = repo.path().canonicalize().unwrap();
        let data = tempfile::tempdir().unwrap();
        let config = data.path().join("config.toml");
        std::fs::write(&config, "").unwrap();
        let orochi = |args: &[&str]| {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_orochi"))
                .args(["--config", config.to_str().unwrap()])
                .args(["--data-dir", data.path().join("data").to_str().unwrap()])
                .args(["-C", root.to_str().unwrap()])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        let id = orochi(&["--worktree=fix", "threads", "new"]);
        let tree = root.join(".orochi/worktrees/fix");
        let shown = orochi(&["threads", "--json"]);
        assert!(shown.contains(tree.to_str().unwrap()), "{shown}");
        orochi(&["threads", "delete", &id]);
        assert!(!tree.exists());
        assert!(!listed(&root).contains("fix"));
    }
}

#[cfg(unix)]
#[test]
fn an_individual_close_can_retry_after_a_patch_write_fails() {
    let repo = repository();
    let root = repo.path().canonicalize().unwrap();
    let dir = directory(&Default::default(), &root, "one");
    let mut state = Workspaces::open(&root, &dir).unwrap();
    let worker = state.create("worker").unwrap();
    std::fs::write(worker.join("draft.txt"), "unsaved draft").unwrap();
    let patch = dir.join("worker.patch");
    std::os::unix::fs::symlink(dir.join("missing/file"), &patch).unwrap();
    assert!(
        state
            .close("worker", Finish::Discard, &Tools::default(), "")
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(worker.join("draft.txt")).unwrap(),
        "unsaved draft"
    );
    std::fs::remove_file(&patch).unwrap();
    let mut reopened = Workspaces::open(&root, &dir).unwrap();
    let result = reopened
        .close("worker", Finish::Discard, &Tools::default(), "")
        .unwrap();
    assert_eq!(result.patch.as_ref(), Some(&patch));
    assert!(
        std::fs::read_to_string(patch)
            .unwrap()
            .contains("unsaved draft")
    );
    assert!(!worker.exists());
}
