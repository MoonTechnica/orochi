//! Source control from the window (`scm.rs`), against a real repository and a real remote.
use orochi_desktop::scm;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repository with one commit, following a bare remote beside it.
fn repository() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let remote = dir.path().join("remote.git");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(dir.path(), &["init", "-q", "--bare", "remote.git"]);
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@t"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", key, value]);
    }
    write(&repo.join("a.txt"), "one\n");
    write(&repo.join("src/b.txt"), "two\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    (dir, repo)
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn changes_are_staged_unstaged_and_committed() {
    let (_dir, repo) = repository();
    write(&repo.join("a.txt"), "one changed\n");
    write(&repo.join("new file.txt"), "new\n");
    std::fs::remove_file(repo.join("src/b.txt")).unwrap();

    let seen = scm::changes(&repo).unwrap();
    let of = |path: &str| seen.iter().find(|c| c.path == path).unwrap().clone();
    assert_eq!(
        (of("a.txt").staged, of("a.txt").unstaged),
        (None, Some('M'))
    );
    assert_eq!(
        of("new file.txt").unstaged,
        Some('?'),
        "a name with a space is one path"
    );
    assert_eq!(of("src/b.txt").unstaged, Some('D'));

    scm::stage(&repo, &paths(&["a.txt", "src/b.txt"])).unwrap();
    let seen = scm::changes(&repo).unwrap();
    let of = |path: &str| seen.iter().find(|c| c.path == path).unwrap().clone();
    assert_eq!(
        (of("a.txt").staged, of("a.txt").unstaged),
        (Some('M'), None)
    );
    assert_eq!(
        of("src/b.txt").staged,
        Some('D'),
        "a deleted file is staged by its name"
    );

    scm::unstage(&repo, &paths(&["src/b.txt"])).unwrap();
    let state = scm::sync(&repo).unwrap();
    assert_eq!((state.staged, state.unstaged, state.untracked), (1, 1, 1));
    assert_eq!(state.branch, "main");

    assert!(
        scm::commit(&repo, "  ", false).is_err(),
        "a commit needs a message"
    );
    let done = scm::commit(&repo, "Change a\n\nbody", false).unwrap();
    assert_eq!(done.subject, "Change a");
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "Change a");
    assert_eq!(
        git(&repo, &["show", "--stat", "--format=", "HEAD"])
            .lines()
            .count(),
        2,
        "only what was staged"
    );

    assert!(scm::commit(&repo, "nothing staged", false).is_err());
    let all = scm::commit(&repo, "The rest", true).unwrap();
    assert!(!all.hash.is_empty());
    assert!(
        scm::changes(&repo).unwrap().is_empty(),
        "committing all leaves the tree clean"
    );
}

#[test]
fn discarding_puts_a_file_back_and_removes_one_git_never_saw() {
    let (_dir, repo) = repository();
    write(&repo.join("a.txt"), "scribble\n");
    write(&repo.join("junk/new.txt"), "new\n");
    scm::discard(&repo, &paths(&["a.txt", "junk/new.txt"])).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!repo.join("junk/new.txt").exists());
    assert_eq!(
        std::fs::read_to_string(repo.join("src/b.txt")).unwrap(),
        "two\n",
        "nothing else is touched"
    );
}

#[test]
fn a_path_is_never_an_option_and_never_leaves_the_folder() {
    let (_dir, repo) = repository();
    for bad in [
        "../outside",
        "/etc/passwd",
        ".git/config",
        "src/../../x",
        "",
    ] {
        assert!(
            scm::stage(&repo, &paths(&[bad])).is_err(),
            "{bad:?} is refused"
        );
        assert!(
            scm::discard(&repo, &paths(&[bad])).is_err(),
            "{bad:?} is refused"
        );
    }
    // A file really named like a flag is a file.
    write(&repo.join("--force"), "x\n");
    scm::stage(&repo, &paths(&["--force"])).unwrap();
    assert_eq!(scm::changes(&repo).unwrap()[0].path, "--force");
    assert!(
        scm::switch(&repo, "--orphan", true).is_err(),
        "nor is a branch name"
    );
}

#[test]
fn a_branch_is_published_then_pushed_and_branches_are_switched() {
    let (dir, repo) = repository();
    let before = scm::sync(&repo).unwrap();
    assert!(before.remote);
    assert_eq!(before.upstream, None);
    scm::push(&repo).unwrap();
    let after = scm::sync(&repo).unwrap();
    assert_eq!(
        after.upstream.as_deref(),
        Some("origin/main"),
        "the first push publishes the branch"
    );

    write(&repo.join("a.txt"), "again\n");
    scm::commit(&repo, "Again", true).unwrap();
    assert_eq!(scm::sync(&repo).unwrap().ahead, 1);
    scm::push(&repo).unwrap();
    assert_eq!(scm::sync(&repo).unwrap().ahead, 0);
    assert_eq!(
        git(
            &dir.path().join("remote.git"),
            &["log", "-1", "--format=%s", "main"]
        ),
        "Again"
    );

    scm::switch(&repo, "feature/x", true).unwrap();
    assert_eq!(scm::sync(&repo).unwrap().branch, "feature/x");
    let mut listed = scm::branches(&repo).unwrap();
    listed.sort();
    assert_eq!(listed, ["feature/x", "main"]);
    scm::switch(&repo, "main", false).unwrap();
    assert_eq!(scm::sync(&repo).unwrap().branch, "main");
    assert!(scm::switch(&repo, "no-such-branch", false).is_err());
}

#[test]
fn outside_a_repository_it_says_so() {
    let dir = tempfile::tempdir().unwrap();
    assert!(scm::changes(dir.path()).is_err());
    assert!(scm::commit(dir.path(), "x", true).is_err());
}
