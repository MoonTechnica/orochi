use super::{Workspace, chat, success};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    success(&result);
    String::from_utf8(result.stdout).unwrap()
}

fn project() -> Workspace {
    let mut w = Workspace::new();
    let repo = w.dir.path().join("repo");
    git(&repo, &["init", "-b", "test"]);
    git(&repo, &["config", "user.email", "fixture@localhost"]);
    git(&repo, &["config", "user.name", "Fixture"]);
    fs::write(repo.join("baseline"), "baseline").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    fs::write(repo.join("staged"), "staged user data").unwrap();
    git(&repo, &["add", "staged"]);
    fs::write(repo.join("baseline"), "uncommitted update").unwrap();
    fs::write(repo.join("new.txt"), "not yet tracked").unwrap();
    w.config.mailbox.enabled = true;
    w.config.manager.enabled = true;
    w.config.scheduler.prompt_timeout_secs = 90;
    let out = w.dir.path().join("proof");
    fs::create_dir_all(&out).unwrap();
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BEHAVIOR".into(), "delegate".into());
    env.insert("MOCK_BATCH_OUT".into(), out.display().to_string());
    // Suppress the generic completed.txt every fixture would otherwise write.
    env.insert("MOCK_READ_ONLY".into(), "1".into());
    env.insert("MOCK_BATCH_COUNT".into(), "8".into());
    w
}

fn batch(w: &Workspace, expected: usize, stray: Option<usize>) {
    let repo = w.dir.path().join("repo");
    let dir = w.dir.path().join("proof");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let index = git(&repo, &["ls-files", "--stage"]);
    let assigned = w.config.agents[0].env["MOCK_BATCH_COUNT"]
        .parse::<usize>()
        .unwrap();
    let output = chat(
        w,
        &format!(
            "{}人の開発チームで独立したモジュールを分担して実装してください。 PRIVATE_ROOT_MESSAGE\n",
            assigned + 2
        ),
    );
    success(&output);
    let failure = fs::read_to_string(w.dir.path().join("agent.jsonl.err")).unwrap_or_default();
    assert!(
        failure.is_empty(),
        "{failure}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = |name: &str| -> Value {
        let content = fs::read(dir.join(name)).unwrap_or_else(|_| {
            panic!("missing {name} {}", String::from_utf8_lossy(&output.stderr))
        });
        serde_json::from_slice(&content).unwrap()
    };
    let result = json("started.json");
    let started = result["started"].as_array().unwrap();
    assert_eq!(started.len(), expected, "{result}");
    assert_eq!(
        result["deferred"].as_array().unwrap().len(),
        assigned - expected
    );
    let answers = json("answers.json");
    assert_eq!(answers.as_object().unwrap().len(), expected);
    let batch_finish = w.config.agents[0].env.contains_key("MOCK_BATCH_FINISH");
    eprintln!(
        "finish {} workspace(s), batch={batch_finish}: {}s",
        expected,
        fs::read_to_string(dir.join("finish-seconds.txt")).unwrap()
    );
    if w.config.agents[0].env.contains_key("MOCK_INVALID_FINISH") {
        let invalid = fs::read_to_string(dir.join("invalid-finish.txt")).unwrap();
        assert!(!invalid.trim().is_empty());
    }
    let mut snapshots = std::collections::BTreeSet::new();
    let mut roots = std::collections::BTreeSet::new();
    for (i, row) in started.iter().enumerate() {
        let workspace = Path::new(row["workspace"].as_str().unwrap());
        assert!(roots.insert(workspace));
        assert!(!workspace.exists(), "left open: {}", workspace.display());
        let name = format!("unit-{i}");
        assert_eq!(row["name"], name);
        snapshots.insert(fs::read_to_string(dir.join(format!("writer-{name}"))).unwrap());
        let file = repo.join(format!("helper-{name}.txt"));
        let result = if batch_finish {
            &answers[&name]
        } else {
            &answers[&name]["result"]
        };
        if batch_finish {
            let id = row["workspace_id"].as_str().unwrap();
            uuid::Uuid::parse_str(id).unwrap();
            assert_eq!(result["workspace_id"], id);
            assert_eq!(result["name"], name);
        }
        if Some(i) == stray {
            assert!(
                result["error"]
                    .as_str()
                    .unwrap()
                    .contains("outside its assignment")
            );
            assert!(Path::new(result["patch"].as_str().unwrap()).is_file());
            assert!(!file.exists());
            if batch_finish {
                assert_eq!(result["status"], "failed");
                assert!(
                    result["report"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("Wrote {name}"))
                );
            } else {
                assert!(result["report"].is_null());
            }
        } else {
            if batch_finish {
                assert_eq!(result["status"], "merged");
            }
            assert!(
                result["report"]
                    .as_str()
                    .is_some_and(|report| report.contains(&format!("Wrote {name}"))),
                "{answers}"
            );
            assert_eq!(
                fs::read_to_string(file).unwrap_or_else(|_| panic!("{answers}")),
                format!("verified {name}")
            );
        }
    }
    assert_eq!(snapshots.len(), usize::from(expected > 0));
    assert_eq!(
        git(&repo, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&repo, &["ls-files", "--stage"]), index);
    assert_eq!(
        fs::read_to_string(repo.join("baseline")).unwrap(),
        "uncommitted update"
    );
    let db = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let n: i64 = db
        .connection()
        .query_row(
            "SELECT count(*) FROM seats WHERE background=1 AND read_only=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, expected as i64);
    let thread = db.all_threads().unwrap().pop().unwrap();
    let wakeups: i64 = db
        .connection()
        .query_row(
            "SELECT count(*) FROM turns WHERE thread_id=?1 AND origin='background'",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        wakeups,
        i64::from(stray.is_some() && !batch_finish),
        "{answers}"
    );
    let team = db.development_team(&thread).unwrap().unwrap();
    let delivered = team
        .routes
        .iter()
        .filter(|r| r.background && !r.prior && r.workspace.as_deref() == Some("merged"))
        .count();
    assert_eq!(
        delivered,
        expected - usize::from(stray.is_some()),
        "{team:?}"
    );
    assert_eq!(
        team.routes.iter().filter(|r| !r.prior).count(),
        expected + 2
    );
    assert_eq!(team.state, "completed");
    assert!(team.routes.iter().all(|r| r.state == "done"), "{team:?}");
    if let Ok(dir) = std::env::var("OROCHI_STAFFING_REPORT") {
        let path = std::path::Path::new(&dir);
        fs::write(
            path.join(format!("team-{}.json", expected + 2)),
            serde_json::to_vec_pretty(&team).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn ten_live_sessions_share_one_dirty_base_and_merge_eight_isolated_implementations() {
    batch(&project(), 8, None)
}

#[test]
fn active_members_count_toward_the_limit_and_out_of_scope_work_stays_in_a_patch() {
    let mut w = project();
    w.config.org.max_members = 5;
    w.config.agents[0]
        .env
        .insert("MOCK_STRAY".into(), "unit-1".into());
    batch(&w, 3, Some(1))
}

#[test]
fn finish_team_integrates_multiple_workspaces_without_a_background_wakeup() {
    let mut w = project();
    w.config.org.max_members = 5;
    w.config.agents[0]
        .env
        .insert("MOCK_BATCH_FINISH".into(), "1".into());
    batch(&w, 3, None);
}

#[test]
fn finish_team_rejects_duplicate_requests_and_preserves_successes_after_a_failure() {
    let mut w = project();
    w.config.org.max_members = 5;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BATCH_FINISH".into(), "1".into());
    env.insert("MOCK_INVALID_FINISH".into(), "1".into());
    env.insert("MOCK_STRAY".into(), "unit-1".into());
    batch(&w, 3, Some(1));
}

#[test]
fn finish_team_keeps_competing_edits_and_merges_the_remaining_report() {
    let mut w = project();
    w.config.org.max_members = 4;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BATCH_FINISH".into(), "1".into());
    env.insert("MOCK_FINISH_CONFLICT".into(), "unit-1".into());
    env.insert("MOCK_BATCH_COUNT".into(), "2".into());
    let output = chat(
        &w,
        "4人の開発チームで独立したモジュールを分担して実装してください。 PRIVATE_ROOT_MESSAGE\n",
    );
    success(&output);
    let root = w.dir.path();
    let answers: Value =
        serde_json::from_slice(&fs::read(root.join("proof/answers.json")).unwrap()).unwrap();
    assert_eq!(answers["unit-1"]["status"], "conflict", "{answers}");
    assert_eq!(
        answers["unit-1"]["conflicts"],
        serde_json::json!(["helper-unit-1.txt"])
    );
    let patch = Path::new(answers["unit-1"]["patch"].as_str().unwrap());
    assert!(
        fs::read_to_string(patch)
            .unwrap()
            .contains("verified unit-1")
    );
    assert_eq!(
        fs::read_to_string(root.join("repo/helper-unit-1.txt")).unwrap(),
        "concurrent user edit"
    );
    assert_eq!(answers["unit-0"]["status"], "merged", "{answers}");
    assert_eq!(
        fs::read_to_string(root.join("repo/helper-unit-0.txt")).unwrap(),
        "verified unit-0"
    );
}

#[test]
fn finish_team_returns_undelivered_outcomes_through_the_conversation() {
    let mut w = project();
    w.config.org.max_members = 5;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_BATCH_FINISH".into(), "1".into());
    env.insert("MOCK_DROP_FINISH_REPLY".into(), "1".into());
    env.insert("MOCK_BATCH_COUNT".into(), "3".into());
    let output = chat(
        &w,
        "5人の開発チームで独立したモジュールを分担して実装してください。 PRIVATE_ROOT_MESSAGE\n",
    );
    success(&output);
    let prompt = fs::read_to_string(w.dir.path().join("proof/undelivered-prompt.txt"))
        .unwrap_or_else(|error| panic!("{error} {}", String::from_utf8_lossy(&output.stdout)));
    for i in 0..3 {
        let name = format!("unit-{i}");
        assert!(prompt.contains(&format!("Wrote {name}")), "{prompt}");
        assert_eq!(
            fs::read_to_string(w.dir.path().join(format!("repo/helper-{name}.txt"))).unwrap(),
            format!("verified {name}")
        );
    }
    assert!(prompt.contains(r#""status":"merged""#), "{prompt}");
}

#[test]
fn a_completion_report_exposes_the_workspace_uuid_on_its_own_line() {
    let mut w = project();
    let env = &mut w.config.agents[0].env;
    env.remove("MOCK_BATCH_COUNT");
    env.insert("MOCK_HELPERS".into(), "alice:Implement component A".into());
    env.insert("MOCK_WRITERS".into(), "alice".into());
    env.insert("MOCK_LEAD_DELAY".into(), "4".into());
    env.insert("MOCK_FINISH".into(), "alice:merge".into());
    success(&chat(&w, "Implement component A and add verification\n"));
    let completions = fs::read_to_string(w.dir.path().join("repo/completions.txt")).unwrap();
    let id = completions
        .lines()
        .find_map(|line| line.strip_prefix("workspace_id: "))
        .unwrap_or_else(|| panic!("missing workspace ID in {completions}"));
    uuid::Uuid::parse_str(id).unwrap();
}

/// The lead may hand every part the person's message instead of copying it out, and says how
/// hard each part is, which is what its model is chosen by.
#[test]
fn a_lead_attaches_the_request_and_rates_each_part() {
    let mut w = project();
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_ATTACH".into(), "1".into());
    env.insert("MOCK_BATCH_COUNT".into(), "2".into());
    batch(&w, 2, None);
    let db = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let rated = |member: &str| {
        let run: String = db
            .connection()
            .query_row(
                "SELECT a.run_id FROM attempts a JOIN seats s ON s.id=a.seat_id WHERE s.member=?1",
                [member],
                |row| row.get(0),
            )
            .unwrap();
        w.store()
            .recent_runs(1_000)
            .unwrap()
            .into_iter()
            .find(|r| r.id == run)
            .unwrap()
            .complexity
            .unwrap()
    };
    use orochi::types::Complexity;
    assert!(rated("unit-0") <= Complexity::Normal);
    assert!(rated("unit-1") >= Complexity::Complex);
}

#[test]
fn a_direct_report_limit_applies_to_preview_and_batch_admission() {
    let mut w = project();
    w.config.org.max_reports = 1;
    let request = "10人でゲーム進行、サーバー射撃、HUD、単体テスト、翻訳を実装してください。";
    let root = w.dir.path().join("repo");
    let descriptor = orochi::router::profiler::profile(request, &root);
    let preview = orochi::router::staffing::Staffing::assess(
        &w.config,
        &w.store(),
        &root,
        &descriptor,
        request,
        false,
    );
    assert_eq!(preview.writers, 1, "{preview:?}");
    batch(&w, 1, None);
}

#[test]
fn thirty_two_concurrent_sessions_use_a_configured_larger_team() {
    let mut w = project();
    w.config.org.max_members = 32;
    w.config.org.max_reports = 31;
    w.config.scheduler.prompt_timeout_secs = 180;
    w.config.agents[0]
        .env
        .insert("MOCK_BATCH_COUNT".into(), "30".into());
    batch(&w, 30, None)
}

#[test]
fn size_follows_requested_work_and_capacity_not_ambient_files() {
    use orochi::{
        router::{profiler, staffing::Staffing},
        types::{RuntimeState, RuntimeStatus, now},
    };
    let mut w = project();
    let repo = w.dir.path().join("repo");
    let store = w.store();
    for i in 0..24 {
        fs::write(repo.join(format!("dirty{i}.rs")), "").unwrap();
    }
    let preview = |config: &orochi::config::Config, text: &str| {
        let descriptor = profiler::profile(text, &repo);
        Staffing::assess(config, &store, &repo, &descriptor, text, false)
    };
    let work = "10人の開発チームでサーバー、画面、ルール、翻訳、マップ、対戦同期、単体テスト、ドキュメントを並行実装して";
    let team = preview(&w.config, work);
    assert_eq!(
        (team.suggested, team.writers, team.readers),
        (10, 8, 1),
        "{team:?}"
    );
    assert_eq!(profiler::profile(work, &repo).task_type, "implementation");
    let narrow = "10人の開発チームでこのボタンを実装して";
    assert_eq!(preview(&w.config, narrow).suggested, 2);
    assert_eq!(
        preview(
            &w.config,
            "ゲームのルールとステージと画面を並行して実装して"
        )
        .suggested,
        5
    );
    assert_eq!(
        preview(&w.config, "3名体制で色鬼のルールとステージを実装して").writers,
        1
    );
    for request in [
        "10人規模のチームで実装して",
        "１０人の開発チームで実装して",
        "with 10 developers, implement a feature",
        "use a 10-person team to implement the game",
    ] {
        assert_eq!(preview(&w.config, request).requested, Some(10), "{request}");
    }
    for request in [
        "プレイヤー32人で遊ぶ色鬼を実装して",
        "このラベルにある誤字を修正",
        "チームの進捗は？",
        "一人で実装して",
        "3つのファイルを作成してください",
    ] {
        let one = preview(&w.config, request);
        assert_eq!(one.suggested, 1, "{request}: {one:?}");
        assert!(one.requested.is_none());
    }
    for request in [
        "1人で作ってください。サーバー、マップ、モバイル、翻訳とテストも実装してください。",
        "サーバー、画面、ルール、翻訳を分担して実装してください。トークンを節約してください。",
    ] {
        let plan = preview(&w.config, request);
        assert_eq!(
            (plan.limit, plan.writers, plan.readers),
            (1, 0, 0),
            "{request}: {plan:?}"
        );
    }
    w.config.org.max_members = 5;
    assert_eq!(preview(&w.config, work).suggested, 5);
    w.config.workspaces.enabled = false;
    assert_eq!(preview(&w.config, work).writers, 0);
    w.config.workspaces.enabled = true;
    let mut account = RuntimeState::new(&w.config.agents[0].id, "*");
    account.status = RuntimeStatus::SoftLimit;
    account.quota_estimate = Some(0.04);
    account.reset_at = Some(now() + 600);
    store.save_runtime(&account).unwrap();
    assert_eq!(preview(&w.config, work).suggested, 2);
    account.status = RuntimeStatus::Cooldown;
    account.cooldown_until = Some(now() + 600);
    store.save_runtime(&account).unwrap();
    assert_eq!(preview(&w.config, work).suggested, 1);
    account.status = RuntimeStatus::Available;
    account.cooldown_until = None;
    account.quota_estimate = None;
    store.save_runtime(&account).unwrap();
    let blank = tempfile::tempdir().unwrap();
    git(blank.path(), &["init"]);
    let task = profiler::profile(work, blank.path());
    let missing = Staffing::assess(&w.config, &store, blank.path(), &task, work, false);
    assert!(missing.base.is_none());
    assert_eq!(missing.writers, 0);
    let json = w.run(&["--dry-run", "--json", work]);
    success(&json);
    let preview: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(preview["staffing"]["suggested"], 5);
    assert_eq!(preview["staffing"]["writers"], 3);
    assert_eq!(
        preview["staffing"]["base"],
        git(&repo, &["rev-parse", "HEAD"]).trim()
    );
    assert!(!w.dir.path().join("proof/started.json").exists());
}

#[cfg(unix)]
#[test]
fn stopping_a_four_seat_lead_keeps_two_reports_without_an_automatic_wake() {
    use std::io::Write;
    let mut w = project();
    let proof = w.dir.path().join("proof");
    w.config.org.max_members = 4;
    w.config.agents[0].env.extend([
        ("MOCK_BATCH_COUNT".into(), "2".into()),
        ("MOCK_STOP_AFTER_REPORTS".into(), "1".into()),
    ]);
    let out = super::handoff::run_steering_regression(&w, &[], |child, input| {
        writeln!(
            input,
            "4人の開発チームで独立したモジュールを分担して実装してください。"
        )
        .unwrap();
        super::handoff::wait_for_steering_file(&proof.join("reports-ready"), child);
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        assert!(super::wait_until(10, || {
            let Ok(db) = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30) else {
                return false;
            };
            db.connection()
                .query_row(
                    "SELECT count(*) FROM turns WHERE state='interrupted'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .is_ok_and(|count| count == 1)
        }));
        writeln!(input, "/team 保全された成果を調べてください。").unwrap();
    });
    success(&out);
    let activity = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let (interrupted, wakes): (i64, i64) = activity
        .connection()
        .query_row(
            "SELECT sum(state='interrupted'), sum(origin='background') FROM turns",
            [],
            |row| Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?.unwrap_or(0))),
        )
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert_eq!(interrupted, 1, "{log}");
    assert_eq!(wakes, 0, "{log}");
    let prompts = fs::read_to_string(w.dir.path().join("agent.jsonl")).unwrap();
    let handbacks: Vec<_> = prompts
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["method"] == "session/prompt")
        .filter_map(|entry| {
            entry["params"]["prompt"][0]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .filter(|text| text.contains("Results held after the user stopped work"))
        .collect();
    assert_eq!(handbacks.len(), 1, "{log}");
    assert!(
        handbacks[0].contains("Wrote unit-0") && handbacks[0].contains("Wrote unit-1"),
        "{handbacks:?}"
    );
    assert_eq!(
        fs::read_dir(&proof)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("writer-"))
            .count(),
        2
    );
    let worktrees: i64 = activity
        .connection()
        .query_row(
            "SELECT count(*) FROM workspaces WHERE state='patch'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(worktrees, 2, "{log}");
}

#[test]
fn timed_out_lead_hands_live_reports_to_a_fresh_model_in_the_same_seat() {
    check_silent_lead("live");
}

#[test]
fn timed_out_lead_prefers_a_healthy_other_agent_with_the_same_live_reports() {
    check_silent_lead("other");
}

#[test]
fn timed_out_lead_retrieves_early_direct_report_and_merges_without_a_report_wake() {
    check_silent_lead("early");
}

#[test]
fn timed_out_lead_keeps_work_without_replaying_a_pin_or_spending_more_attempts() {
    for case in ["single", "pinned", "budget"] {
        check_silent_lead(case);
    }
}

fn check_silent_lead(case: &str) {
    use std::io::Write;
    let mut w = project();
    let proof = w.dir.path().join("proof");
    let repo = w.dir.path().join("repo");
    let index = git(&repo, &["ls-files", "--stage"]);
    w.config.org.max_members = 4;
    w.config.scheduler.max_attempts = if case == "budget" { 1 } else { 3 };
    w.config.scheduler.retry_wait_secs = 0;
    w.config.scheduler.prompt_timeout_secs = 4;
    let first = &mut w.config.agents[0];
    first.env.extend([
        ("MOCK_BEHAVIOR".into(), "silent_lead".into()),
        ("MOCK_LEAD_TIMEOUT".into(), case.into()),
        ("MOCK_STEERING".into(), "1".into()),
    ]);
    if case == "single" {
        first.env.insert("MOCK_MODELS".into(), "sol-test".into());
    }
    if case == "other" {
        let mut other = first.clone();
        other.id = "zz-alternative".into();
        other.env.insert(
            "MOCK_LOG".into(),
            w.dir.path().join("alternative.jsonl").display().to_string(),
        );
        w.config.agents.push(other);
    }
    let args: &[&str] = if case == "pinned" {
        &["--agent", "test", "--model", "sol-test"]
    } else {
        &[]
    };
    let output = super::handoff::run_steering_regression(&w, args, |child, input| {
        writeln!(
            input,
            "4人の開発チームで独立したモジュールを分担して実装してください。TRANSFER_ROOT"
        )
        .unwrap();
        super::handoff::wait_for_steering_file(&proof.join("leader-ready"), child);
        writeln!(
            input,
            "訂正。両方のモジュールに BETA-29 を適用してください。"
        )
        .unwrap();
        super::handoff::wait_for_steering_file(&proof.join("accepted"), child);
    });
    success(&output);
    let log = String::from_utf8_lossy(&output.stderr);
    for file in fs::read_dir(&proof).unwrap().flatten() {
        if file.file_name().to_string_lossy().starts_with("failure-") {
            panic!(
                "{case}: {}\nintegrated: {}\n{log}",
                fs::read_to_string(file.path()).unwrap(),
                fs::read_to_string(proof.join("integrated.json")).unwrap_or_default(),
            );
        }
    }
    let db = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30).unwrap();
    let leads = db
        .connection()
        .prepare(
            "SELECT a.seat_id,a.agent,a.model,coalesce(a.error_kind,''),a.resumed
         FROM attempts a JOIN seats s ON s.id=a.seat_id WHERE s.lead=1 ORDER BY a.rowid",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let prompts: Vec<Value> = fs::read_to_string(proof.join("leaders.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let no_route = matches!(case, "single" | "pinned" | "budget");
    assert_eq!(
        leads.len(),
        if no_route { 1 } else { 2 },
        "{case}: {leads:?}\n{log}"
    );
    assert_eq!(prompts.len(), leads.len(), "{case}: {log}");
    assert_eq!(leads[0].3, "timeout", "{case}: {log}");
    assert_eq!(
        fs::read_to_string(repo.join("already-done.txt")).unwrap(),
        "preserve me"
    );
    assert_eq!(git(&repo, &["ls-files", "--stage"]), index);
    assert_eq!(
        fs::read_to_string(repo.join("baseline")).unwrap(),
        "uncommitted update"
    );
    assert_eq!(
        fs::read_to_string(repo.join("new.txt")).unwrap(),
        "not yet tracked"
    );
    let count = |sql| {
        db.connection()
            .query_row(sql, [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(
        count("SELECT count(*) FROM turns WHERE origin='background'"),
        0,
        "{case}: {log}"
    );
    assert_eq!(
        count("SELECT count(*) FROM seats WHERE background=1 AND read_only=0"),
        2
    );
    if no_route {
        assert!(
            log.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains("worktree and reports preserved"),
            "{case}: {log}"
        );
        assert_eq!(
            count("SELECT count(*) FROM workspaces WHERE state='patch'"),
            2,
            "{case}: {log}"
        );
        assert!(!proof.join("integrated.json").exists());
        return;
    }
    assert_eq!(leads[0].0, leads[1].0, "{leads:?}");
    assert!(leads[1].3.is_empty() && !leads[1].4, "{leads:?}");
    assert_ne!(prompts[0]["session"], prompts[1]["session"]);
    if case == "other" {
        assert_ne!(leads[0].1, leads[1].1, "{leads:?}");
    } else {
        assert_eq!(leads[0].1, leads[1].1);
        assert_ne!(leads[0].2, leads[1].2);
        assert_ne!(prompts[0]["model"], prompts[1]["model"]);
    }
    let text = prompts[1]["text"].as_str().unwrap();
    for required in ["TRANSFER_ROOT", "BETA-29", "PROGRESS_UNDERSTOOD"] {
        assert_eq!(text.matches(required).count(), 1, "{case}: {required}");
    }
    assert!(!text.contains("REPORT-early"));
    let read = |path| {
        serde_json::from_str::<Value>(&fs::read_to_string(proof.join(path)).unwrap()).unwrap()
    };
    // A lead that took its members' reports inside its own turn has its team's way kept and
    // that work counted: the reports it took are not work still to come.
    let growth = fs::read_to_string(w.dir.path().join("data/memory/growth.jsonl")).unwrap();
    let team: Vec<&str> = growth
        .lines()
        .filter(|line| line.contains("\"role\":\"team\""))
        .collect();
    assert!(
        team.iter().any(|line| line.contains("Skill Two modules"))
            && team
                .iter()
                .any(|line| line.contains("\"ended\":\"finished\"")),
        "{growth}"
    );
    let reviews = read("reviews.json");
    let merged = read("integrated.json");
    let merged = merged["results"].as_array().unwrap();
    assert_eq!(merged.len(), 2);
    assert_eq!(
        count("SELECT count(*) FROM agent_requests WHERE kind='finish_team'"),
        1
    );
    for name in ["early", "late"] {
        let reviewed = reviews
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap();
        let result = merged.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(result["workspace_id"], reviewed["workspace_id"]);
        assert_eq!(result["status"], "merged", "{result}");
        let revised = case != "early" || name == "late";
        let path = proof.join(format!("steered-{name}"));
        assert_eq!(path.exists(), revised);
        if revised {
            assert!(fs::read_to_string(path).unwrap().ends_with("Apply BETA-29"));
        }
        assert_eq!(
            fs::read_to_string(repo.join(format!("{name}.txt"))).unwrap(),
            "BETA-29"
        );
    }
}

#[test]
fn direct_user_corrections_reach_the_worker_without_the_mail_delay() {
    use std::io::Write;
    let mut w = project();
    let proof = w.dir.path().join("proof");
    w.config.org.max_members = 4;
    w.config.agents[0].env.extend([
        ("MOCK_BATCH_COUNT".into(), "2".into()),
        ("MOCK_DIRECT_CORRECTIONS".into(), "1".into()),
        ("MOCK_STEERING".into(), "1.75".into()),
    ]);
    let out = super::handoff::run_steering_regression(&w, &[], |child, input| {
        writeln!(
            input,
            "4人の開発チームで独立したモジュールを分担して実装してください。"
        )
        .unwrap();
        super::handoff::wait_for_steering_file(&proof.join("writer-unit-0"), child);
        success(&w.run(&["peers", "--to", "unit-0", "--say", "adopt BETA"]));
        super::handoff::wait_for_steering_file(&proof.join("direct-1"), child);
        success(&w.run(&["peers", "--say", "ordinary chat for everyone"]));
        success(&w.run(&["peers", "--to", "unit-0", "--say", "prefer GAMMA"]));
        super::handoff::wait_for_steering_file(&proof.join("direct-2"), child);
    });
    success(&out);
    assert!(
        fs::read_to_string(proof.join("direct-1"))
            .unwrap()
            .ends_with("adopt BETA")
    );
    assert!(
        fs::read_to_string(proof.join("direct-2"))
            .unwrap()
            .ends_with("prefer GAMMA")
    );
}

#[test]
fn supervision_takes_the_released_review_seat_and_respects_light_mode() {
    for light in [false, true] {
        let mut w = project();
        w.config.org.max_members = 2;
        w.config.scheduler.check_secs = 1;
        w.config.scheduler.prompt_timeout_secs = 12;
        let proof = w.dir.path().join("watch-proof");
        w.config.agents[0].env.extend([
            ("MOCK_BEHAVIOR".into(), "supervision".into()),
            ("MOCK_WATCH_PROOF".into(), proof.display().to_string()),
        ]);
        let args = if light {
            w.config.agents[0]
                .env
                .insert("MOCK_NO_CHECK".into(), "1".into());
            &["--level", "light"][..]
        } else {
            &[][..]
        };
        let out = super::chat_with(
            &w,
            args,
            "2人の開発チームで機能を分担して実装してください。読取点検役もつけてください。\n",
        );
        success(&out);
        let log = String::from_utf8_lossy(&out.stderr);
        if light {
            assert!(!proof.exists(), "{log}");
        } else {
            assert_eq!(
                fs::read_to_string(&proof).unwrap_or_default(),
                "check\n",
                "{log}"
            );
            assert!(log.contains("partner") && log.contains("failed"), "{log}");
        }
    }
}

#[test]
fn a_review_seat_with_no_eligible_route_is_failed_with_zero_attempts() {
    let mut w = project();
    w.config.org.max_members = 2;
    w.config.scheduler.check_secs = 0;
    w.config.profiles.push(orochi::profiles::Profile {
        name: "Require a server for read-only seats".into(),
        read_only: Some(true),
        require_mcp: vec!["fixture-missing-server".into()],
        ..Default::default()
    });
    w.config.agents[0].env.extend([
        ("MOCK_BEHAVIOR".into(), "supervision".into()),
        ("MOCK_NO_CHECK".into(), "1".into()),
        (
            "MOCK_WATCH_PROOF".into(),
            w.dir.path().join("watch-proof").display().to_string(),
        ),
    ]);
    let out = chat(
        &w,
        "2人の開発チームで機能を分担して実装してください。読取点検役もつけてください。\n",
    );
    success(&out);
    let activity = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let (state, attempts): (String, i64) = activity
        .connection()
        .query_row(
            "SELECT s.state, (SELECT count(*) FROM attempts a WHERE a.seat_id=s.id)
         FROM seats s WHERE s.role='partner'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((state.as_str(), attempts), ("failed", 0));
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        log.lines()
            .any(|line| line.contains("partner") && line.contains("failed")),
        "{log}"
    );
}

#[test]
fn a_team_interrupt_cancels_only_the_named_running_request_and_keeps_work() {
    use std::io::Write;
    let mut w = project();
    let proof = w.dir.path().join("proof");
    w.config.org.max_members = 4;
    w.config.agents[0].env.extend([
        ("MOCK_BATCH_COUNT".into(), "5".into()),
        ("MOCK_PLAN_DISPATCH".into(), "1".into()),
        ("MOCK_HOLD_TEAM".into(), "1".into()),
    ]);
    let out = super::handoff::run_steering_regression(&w, &[], |child, input| {
        writeln!(
            input,
            "4人の開発チームで独立したモジュールを分担して実装してください。"
        )
        .unwrap();
        super::handoff::wait_for_steering_file(&proof.join("team-ready"), child);
        let activity = orochi::activity::Activity::attach(&w.dir.path().join("data"), 30).unwrap();
        let db = activity.connection();
        let (thread, turn): (String, String) = db
            .query_row(
                "SELECT thread_id, id FROM turns WHERE state='running'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let stop = |target: &str| {
            let answer = w.run(&["--json", "threads", "interrupt", &thread, "--team", target]);
            success(&answer);
            serde_json::from_slice::<Value>(&answer.stdout).unwrap()["stopped"]
                .as_bool()
                .unwrap()
        };
        let board = activity.team(&thread).unwrap().board;
        let steps: Vec<_> = board
            .tickets
            .iter()
            .filter(|t| t.title.starts_with("Implement module"))
            .collect();
        assert_eq!(steps.len(), 5, "{steps:?}");
        assert_eq!(
            steps
                .iter()
                .filter(|t| t.live && t.status == "doing" && t.owner.is_some())
                .count(),
            2,
            "{steps:?}"
        );
        assert_eq!(
            steps
                .iter()
                .filter(|t| !t.live && t.status == "todo" && t.owner.is_none())
                .count(),
            3
        );
        assert!(!stop("expired-turn"));
        assert!(stop(&turn));
        assert!(!stop(&turn));
        assert!(super::wait_until(10, || db
            .query_row(
                "SELECT count(*) FROM seats WHERE background=1 AND state='cancelled'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap()
            == 2));
        let started: Value =
            serde_json::from_slice(&fs::read(proof.join("started.json")).unwrap()).unwrap();
        for assigned in started["started"].as_array().unwrap() {
            let root = Path::new(assigned["workspace"].as_str().unwrap());
            let name = assigned["name"].as_str().unwrap();
            assert_eq!(
                fs::read_to_string(root.join(format!("helper-{name}.txt"))).unwrap(),
                "work before stop"
            );
        }
        // The two child cancellations commit independently of the foreground
        // recorder. Wait for this specific parent turn before sending new work.
        let parent_state = || {
            db.query_row("SELECT state FROM turns WHERE id=?1", [&turn], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert!(super::wait_until(10, || parent_state() != "running"));
        assert_eq!(parent_state(), "interrupted");
        assert!(super::wait_until(10, || db
            .query_row(
                "SELECT count(*) FROM waiting WHERE thread_id=?1",
                [&thread],
                |r| r.get::<_, i64>(0)
            )
            .unwrap()
            == 0));
        assert!(!proof.join("writer-unit-2").exists());
        writeln!(input, "別件です。単独でNEWを実装してください。").unwrap();
    });
    success(&out);
    let activity = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let turns: Vec<(String, String)> = activity
        .connection()
        .prepare("SELECT coalesce(origin,'user'), state FROM turns ORDER BY ordinal")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert_eq!(turns[1].1, "completed");
    assert!(
        turns
            .iter()
            .all(|(origin, _)| origin != "background" && origin != "persist")
    );
    assert!(!w.dir.path().join("repo/helper-unit-0.txt").exists());
}

#[test]
fn a_plan_dispatch_refills_free_writers_without_reissuing_assignments() {
    let mut w = project();
    // The conversation still has spare seats. Its lead can only supervise two.
    w.config.org.max_members = 7;
    w.config.org.max_reports = 2;
    let env = &mut w.config.agents[0].env;
    env.insert("MOCK_PLAN_DISPATCH".into(), "1".into());
    env.insert("MOCK_BATCH_COUNT".into(), "5".into());
    env.insert("MOCK_BATCH_FINISH".into(), "1".into());
    let output = chat(
        &w,
        "7人の開発チームで独立したモジュールを分担して実装してください。\n",
    );
    success(&output);
    let proof = w.dir.path().join("proof");
    let read = |name: &str| {
        fs::read_to_string(proof.join(name)).unwrap_or_else(|_| {
            panic!(
                "missing {name}: {} {}",
                String::from_utf8_lossy(&output.stderr),
                fs::read_to_string(w.dir.path().join("agent.jsonl.err")).unwrap_or_default()
            )
        })
    };
    let first: Value = serde_json::from_str(&read("started.json")).unwrap();
    assert_eq!(first["started"].as_array().unwrap().len(), 2, "{first}");
    assert_eq!(first["queued"].as_array().unwrap().len(), 3, "{first}");
    assert_eq!(first["deferred"], serde_json::json!([]));
    let answers: Value = serde_json::from_str(&read("answers.json")).unwrap();
    assert_eq!(answers.as_object().unwrap().len(), 5);
    for i in 0..5 {
        assert_eq!(read(&format!("writer-unit-{i}")), read("writer-unit-0"));
        assert_eq!(
            fs::read_to_string(w.dir.path().join(format!("repo/helper-unit-{i}.txt"))).unwrap(),
            format!("verified unit-{i}")
        );
    }
    assert_eq!(
        fs::read_to_string(w.dir.path().join("repo/after-snapshot")).unwrap(),
        "lead edit"
    );
}

#[test]
fn protected_test_file_allows_two_writers_and_a_declared_failure_exits_incomplete() {
    let mut w = project();
    let root = w.dir.path().join("repo");
    let prompt = "Pythonの独立した2モジュールを並列実装してください。bounds.py と chunks.py を作成。test_math.py は変更禁止。\n";
    fs::write(root.join("test_math.py"), "unchanged").unwrap();
    let task = orochi::router::profiler::profile(prompt, &root);
    assert_eq!(task.task_type, "implementation");
    w.config.org.max_members = 4;
    w.config.agents[0]
        .env
        .insert("MOCK_BATCH_COUNT".into(), "2".into());
    let preview = orochi::router::staffing::Staffing::assess(
        &w.config,
        &w.store(),
        &root,
        &task,
        prompt,
        false,
    );
    assert_eq!(preview.writers, 2, "{preview:?}");
    let out = chat(&w, prompt);
    success(&out);
    let proof = w.dir.path().join("proof");
    assert!(
        proof.join("writer-unit-0").exists() && proof.join("writer-unit-1").exists(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("test_math.py")).unwrap(),
        "unchanged"
    );

    let mut w = Workspace::new();
    super::committed_repository(&w);
    w.config.agents[0].env.extend([
        ("MOCK_READ_ONLY".into(), "1".into()),
        (
            "MOCK_REPLY".into(),
            "並列実装は実行できませんでした。追加の実装者を起動できないためです。".into(),
        ),
    ]);
    let out = chat(&w, prompt);
    assert_eq!(
        out.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = orochi::activity::Activity::open(&w.dir.path().join("data"), 30).unwrap();
    let row:(String,String,String)=store.connection().query_row("SELECT t.state,a.outcome,a.error_kind FROM attempts a JOIN seats s ON a.seat_id=s.id JOIN turns t ON s.turn_id=t.id WHERE s.lead=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(
        row,
        ("failed".into(), "failure".into(), "incomplete".into())
    );
}
