//! A conversation whose folder was removed, and a host that fails: a message is run or the
//! person is told why, never left waiting with nothing said (2026-12-24).
use super::{Workspace, success};
use orochi::activity::Activity;
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn git(root: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    success(&done);
}

fn new_thread(w: &Workspace, cwd: Option<&Path>) -> String {
    let mut command = w.command();
    if let Some(cwd) = cwd {
        let args: Vec<_> = command.get_args().map(|a| a.to_owned()).collect();
        command = std::process::Command::new(command.get_program());
        command.args(&args[..args.len() - 1]).arg(cwd);
    }
    let new = command.args(["threads", "new", "--json"]).output().unwrap();
    success(&new);
    serde_json::from_slice::<serde_json::Value>(&new.stdout).unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn notes(data: &Path, thread: &str, mark: &str) -> Vec<String> {
    let db = Activity::attach(data, 0).unwrap();
    let mut found = db
        .connection()
        .prepare("SELECT text FROM items WHERE thread_id=?1 AND kind='note' AND data LIKE ?2")
        .unwrap();
    found
        .query_map([thread, &format!("%{mark}%")], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn cwd(data: &Path, thread: &str) -> String {
    let db = Activity::attach(data, 0).unwrap();
    db.thread_settings(thread).unwrap().unwrap().0
}

fn until(what: &str, mut held: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !held() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_conversation_whose_worktree_was_removed_goes_on_in_the_projects_folder() {
    let w = Workspace::new();
    let data = w.dir.path().join("data");
    let repo = w.dir.path().join("repo").canonicalize().unwrap();
    let tree = repo.parent().unwrap().join("tree");
    git(&repo, &["init", "-q", "-b", "trunk"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
    git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
    let thread = new_thread(&w, Some(&tree));
    let states = || -> Vec<String> {
        Activity::attach(&data, 0)
            .unwrap()
            .connection()
            .prepare("SELECT state FROM turns WHERE thread_id=?1")
            .unwrap()
            .query_map([&thread], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let turn = |text: &str| {
        success(&w.run(&["threads", "send", "--no-host", &thread, text]));
        let mut host = w
            .command()
            .args(["host", "--thread", &thread])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        until("the message is run", || {
            states().iter().all(|s| s != "queued" && s != "running")
        });
        success(&w.run(&["threads", "stop", &thread]));
        until("the host leaves", || host.try_wait().unwrap().is_some());
    };
    turn("rename the first thing");
    assert_eq!(Path::new(&cwd(&data, &thread)), tree);
    git(
        &repo,
        &["worktree", "remove", "--force", tree.to_str().unwrap()],
    );
    let before = w.log().len();

    turn("can the worktree be deleted?");
    assert_eq!(Path::new(&cwd(&data, &thread)), repo);
    let log = w.log()[before..].to_owned();
    assert!(log.contains("no longer exists"), "the agent is told: {log}");
    assert!(log.contains("(branch trunk)"), "{log}");
    assert!(
        log.contains("rename the first thing"),
        "what was said goes with the conversation: {log}"
    );
    assert!(!log.contains("\"session/load\""), "{log}");
    assert_eq!(notes(&data, &thread, "moved").len(), 1);
    assert!(notes(&data, &thread, "host_failed").is_empty());
    assert_eq!(states(), ["completed", "completed"]);

    // What the message waited for is a row each, for a client to draw while it lasts.
    let stages: Vec<String> = Activity::attach(&data, 0)
        .unwrap()
        .connection()
        .prepare("SELECT text FROM items WHERE thread_id=?1 AND kind='stage' ORDER BY id LIMIT 2")
        .unwrap()
        .query_map([&thread], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stages, ["reading", "agents"]);

    // Told once, and it stays where it moved.
    let before = w.log().len();
    turn("rename the second thing");
    assert!(!w.log()[before..].contains("You are now in the project's main folder"));
    assert_eq!(notes(&data, &thread, "moved").len(), 1);
}

#[test]
fn a_conversation_with_no_folder_to_go_on_in_says_so_under_the_message() {
    let w = Workspace::new();
    let data = w.dir.path().join("data");
    let thread = new_thread(&w, None);
    success(&w.run(&["threads", "send", "--no-host", &thread, "rename a"]));
    // On a disk that is not connected: nothing was removed, so nothing moves.
    let away = if cfg!(target_os = "macos") {
        "/Volumes/orochi-no-such-disk/project"
    } else {
        "/mnt/orochi-no-such-disk/project"
    };
    let place = |to: &str| {
        Activity::attach(&data, 0)
            .unwrap()
            .connection()
            .execute("UPDATE threads SET cwd=?2 WHERE id=?1", [&thread, to])
            .unwrap();
    };
    place(away);
    assert!(!w.run(&["host", "--thread", &thread]).status.success());
    let said = notes(&data, &thread, "host_failed");
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("is not connected"), "{said:?}");
    assert_eq!(cwd(&data, &thread), away);

    // The project's own folder is gone too.
    let gone = w.dir.path().join("gone");
    place(gone.to_str().unwrap());
    let db = Activity::attach(&data, 0).unwrap();
    db.connection()
        .execute("UPDATE projects SET root=?1", [gone.to_str().unwrap()])
        .unwrap();
    assert!(!w.run(&["host", "--thread", &thread]).status.success());
    let said = notes(&data, &thread, "host_failed");
    assert_eq!(said.len(), 1, "the same note is rewritten");
    assert!(said[0].contains("so is its project's"), "{said:?}");
}

/// A large store alone takes longer to open than the caller looks at its host for.
#[cfg(unix)]
#[test]
fn a_host_that_fails_after_its_caller_looked_away_is_still_reported() {
    use std::os::unix::fs::PermissionsExt;
    let w = Workspace::new();
    let data = w.dir.path().join("data");
    let thread = new_thread(&w, None);
    success(&w.run(&["threads", "send", "--no-host", &thread, "rename a"]));
    let slow = w.dir.path().join("slow-host");
    std::fs::write(
        &slow,
        "#!/bin/sh\nsleep 1\necho 'orochi: no luck' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    let updated = || -> (i64, i64) {
        Activity::attach(&data, 0)
            .unwrap()
            .connection()
            .query_row(
                "SELECT t.updated_at, i.updated_at FROM threads t JOIN items i
                 ON i.thread_id=t.id AND i.kind='note' WHERE t.id=?1",
                [&thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    orochi::chat::host::spawn(&slow, &[], &data, &thread).unwrap();
    until("the failure is said", || {
        !notes(&data, &thread, "host_failed").is_empty()
    });
    assert!(notes(&data, &thread, "host_failed")[0].ends_with(": no luck"));

    // Said again for the same reason it changes nothing, or the clients that follow the store
    // would start it again for ever.
    let before = updated();
    orochi::chat::host::spawn(&slow, &[], &data, &thread).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(updated(), before);
}
