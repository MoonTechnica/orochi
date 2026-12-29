use crate::{
    config::{CheckCommand, EvaluatorConfig},
    types::{CheckResult, Outcome},
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, BufReader};

/// The last lines of a failed check, kept for the one place check output is allowed to live:
/// the conversation store (§10.3 of `docs/desktop-app-design.md`). Telemetry never sees it.
pub const TAIL_LINES: usize = 200;

/// What the checks produced, beside their results: the tail of each **failed** check's output.
/// A check that passed leaves nothing — nobody reads the output of a green test run.
#[derive(Debug, Default, Clone)]
pub struct Output(pub BTreeMap<String, String>);

pub fn checks(config: &EvaluatorConfig, root: &Path) -> Vec<CheckCommand> {
    if !config.checks.is_empty() {
        return config.checks.clone();
    }
    if !config.auto {
        return vec![];
    }
    let mut checks = Vec::new();
    let mut add = |name: &str, command: &str, args: &[&str]| {
        checks.push(CheckCommand {
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        })
    };
    if root.join("Cargo.toml").is_file() {
        add("tests", "cargo", &["test", "--quiet"]);
    } else if root.join("go.mod").is_file() {
        add("tests", "go", &["test", "./..."]);
    } else if let Ok(bytes) = std::fs::read(root.join("package.json"))
        && let Ok(package) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        let runner = if root.join("pnpm-lock.yaml").exists() {
            "pnpm"
        } else if root.join("yarn.lock").exists() {
            "yarn"
        } else if root.join("bun.lock").exists() || root.join("bun.lockb").exists() {
            "bun"
        } else {
            "npm"
        };
        for name in ["test", "typecheck", "lint", "build"] {
            if package["scripts"][name].is_string() {
                add(name, runner, &["run", name]);
            }
        }
    }
    // Tests written for Node's own runner, in a project with no package.json to name them.
    if !["Cargo.toml", "go.mod", "package.json"]
        .iter()
        .any(|file| root.join(file).is_file())
        && std::fs::read_dir(root).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                [".test.js", ".test.mjs", ".test.cjs"]
                    .iter()
                    .any(|end| name.ends_with(end))
            })
        })
    {
        add("tests", "node", &["--test"]);
    }
    if crate::context::git(root, &["rev-parse", "--git-dir"]).is_some() {
        add("git_diff", "git", &["diff", "--check"]);
        add("git_staged_diff", "git", &["diff", "--cached", "--check"]);
    }
    checks
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct ProcessGuard(pub(crate) Option<u32>);
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            // Each check or hook is a new process group. Stop descendants on cancellation too.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

pub async fn evaluate(config: &EvaluatorConfig, root: &Path) -> Vec<CheckResult> {
    evaluate_with(config, root, true).await
}

pub async fn evaluate_with(
    config: &EvaluatorConfig,
    root: &Path,
    announce: bool,
) -> Vec<CheckResult> {
    detailed(config, root, announce).await.0
}

/// The same run, also reporting what the failed checks printed.
pub async fn detailed(
    config: &EvaluatorConfig,
    root: &Path,
    announce: bool,
) -> (Vec<CheckResult>, Output) {
    detailed_in(config, root, announce, None).await
}

/// The same, with the checks run inside the project's sandbox where it has one: the agent
/// built there, so passing means passing there.
pub async fn detailed_in(
    config: &EvaluatorConfig,
    root: &Path,
    announce: bool,
    sandbox: Option<(&crate::config::SandboxConfig, &crate::sandbox::Placement)>,
) -> (Vec<CheckResult>, Output) {
    detailed_with_progress(config, root, announce, sandbox, |_, _, _| {}).await
}

pub(crate) async fn detailed_with_progress(
    config: &EvaluatorConfig,
    root: &Path,
    announce: bool,
    sandbox: Option<(&crate::config::SandboxConfig, &crate::sandbox::Placement)>,
    mut started: impl FnMut(&str, usize, usize),
) -> (Vec<CheckResult>, Output) {
    let mut results = Vec::new();
    let mut output = Output::default();
    let commands = checks(config, root);
    let total = commands.len();
    for (index, check) in commands.into_iter().enumerate() {
        let start = Instant::now();
        if announce {
            eprintln!("  check: {}", check.name);
        }
        let mut command = match sandbox {
            Some((sandbox, placement)) => match placement.command(
                sandbox,
                root,
                &[("CI".into(), "true".into())],
                &check.command,
                &check.args,
            ) {
                Ok(command) => command,
                Err(_) => {
                    results.push(CheckResult {
                        name: check.name,
                        passed: false,
                        exit_code: None,
                        duration_ms: 0,
                        timed_out: false,
                        unavailable: true,
                    });
                    continue;
                }
            },
            None => {
                // A window opened from Finder has no shell `PATH`: looked up on the process's own,
                // `cargo` was not found and every finished turn read as failed (2026-12-25).
                let path = crate::setup::search_path(None);
                let program = if Path::new(&check.command).components().count() > 1 {
                    None
                } else {
                    crate::discovery::find_in(&check.command, &path)
                };
                let mut command = tokio::process::Command::new(
                    program.unwrap_or_else(|| check.command.clone().into()),
                );
                command.args(&check.args).env("PATH", path);
                command
            }
        };
        command
            .current_dir(root)
            .env("CI", "true")
            // Inside a sandbox the stdin is held open for as long as the check runs: its end is
            // how the far side learns this one was killed.
            .stdin(if sandbox.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            // Captured rather than discarded, and echoed line by line below, so a terminal
            // still watches a long check run while its tail is kept for a failure.
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
            crate::process::give_way(command.as_std_mut());
        }
        let mut tail: VecDeque<String> = VecDeque::new();
        let mut unavailable = false;
        let (passed, exit_code, timed_out) = match command.spawn() {
            Ok(mut child) => {
                let _guard = ProcessGuard(child.id());
                started(&check.name, index + 1, total);
                let _held = child.stdin.take();
                let mut out = child.stdout.take().map(|o| BufReader::new(o).lines());
                let mut err = child.stderr.take().map(|e| BufReader::new(e).lines());
                let wait = async {
                    loop {
                        let line = tokio::select! {
                            Ok(Some(line)) = async { match &mut out {
                                Some(reader) => reader.next_line().await,
                                None => std::future::pending().await,
                            } } => line,
                            Ok(Some(line)) = async { match &mut err {
                                Some(reader) => reader.next_line().await,
                                None => std::future::pending().await,
                            } } => line,
                            status = child.wait() => return status,
                        };
                        if announce {
                            eprintln!("{line}");
                        }
                        tail.push_back(line);
                        while tail.len() > TAIL_LINES {
                            tail.pop_front();
                        }
                    }
                };
                match tokio::time::timeout(Duration::from_secs(config.timeout_secs), wait).await {
                    Ok(Ok(status)) => (status.success(), status.code(), false),
                    Ok(Err(_)) => (false, None, false),
                    Err(_) => {
                        let _ = child.kill().await;
                        (false, None, true)
                    }
                }
            }
            Err(error) => {
                unavailable = true;
                tail.push_back(format!("could not start `{}`: {error}", check.command));
                (false, None, false)
            }
        };
        if !passed && !tail.is_empty() {
            output.0.insert(
                check.name.clone(),
                tail.into_iter().collect::<Vec<_>>().join("\n"),
            );
        }
        results.push(CheckResult {
            name: check.name,
            passed,
            exit_code,
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out,
            unavailable,
        });
    }
    (results, output)
}

pub fn outcome(completed: bool, checks: &[CheckResult]) -> Outcome {
    if !completed || checks.iter().any(CheckResult::failed) {
        return Outcome::Failure;
    }
    if checks
        .iter()
        .any(|c| c.passed && !c.name.starts_with("git_"))
    {
        Outcome::Success
    } else {
        Outcome::PartialSuccess
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reports_only_checks_that_start_with_their_position_in_the_suite() {
        let dir = tempfile::tempdir().unwrap();
        let config = EvaluatorConfig {
            checks: vec![
                CheckCommand {
                    name: "missing".into(),
                    command: dir.path().join("missing-program").display().to_string(),
                    args: vec![],
                },
                CheckCommand {
                    name: "tests".into(),
                    command: "sh".into(),
                    args: vec!["-c".into(), "exit 0".into()],
                },
            ],
            ..Default::default()
        };
        let mut progress = Vec::new();
        let (results, _) =
            detailed_with_progress(&config, dir.path(), false, None, |name, index, total| {
                progress.push((name.to_owned(), index, total));
            })
            .await;
        assert!(results[0].unavailable && results[1].passed);
        assert_eq!(progress, vec![("tests".to_owned(), 2, 2)]);
    }
}
