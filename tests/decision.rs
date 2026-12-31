//! The decision model: typed questions about a request over the System One API, answered by a
//! local server Orochi puts in and keeps, or by the cloud. Driven against
//! `tests/fixtures/fake_systemone.py`, with no network, no account and no keychain.
use orochi::{
    config::{Config, DecisionBackend},
    decision::{self, Gguf, Model, key, local},
    policy::Registry,
    router::{classifier, profiler},
    storage::Store,
    types::Complexity,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_systemone.py")
}

struct Server {
    child: Child,
    url: String,
    log: PathBuf,
    _dir: tempfile::TempDir,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    fn start(answers: Value, env: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.jsonl");
        let file = dir.path().join("answers.json");
        std::fs::write(&file, answers.to_string()).unwrap();
        let mut child = Command::new("python3")
            .arg(fixture())
            .env("MOCK_SYSTEMONE_LOG", &log)
            .env("MOCK_SYSTEMONE_ANSWERS", &file)
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut url)
            .unwrap();
        Self {
            child,
            url: url.trim().to_owned(),
            log,
            _dir: dir,
        }
    }
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

/// A config that reaches the fixture as the chosen backend and can never read a real key.
fn config(backend: DecisionBackend, endpoint: &str) -> Config {
    let mut config = Config::default();
    config.decision.backend = Some(backend);
    config.decision.endpoint = Some(format!("{endpoint}/v1/systemone"));
    config.decision.keychain = false;
    config.decision.api_key_env = Some("OROCHI_TEST_DECISION_KEY_NEVER_SET".into());
    config
}

async fn classify(
    config: &Config,
    data: &Path,
    root: &Path,
    task: &str,
) -> (orochi::types::TaskDescriptor, bool, Vec<String>) {
    let store = Store::open(data).unwrap();
    let policies = Registry::bundled().unwrap();
    let mut descriptor = profiler::profile(task, root);
    let mut notes = vec![];
    let decided = decision::refine(
        config,
        &policies,
        &store,
        root,
        task,
        &mut descriptor,
        |p| {
            if let orochi::acp::Progress::Note(n) = p {
                notes.push(n)
            }
        },
    )
    .await;
    (descriptor, decided, notes)
}

#[test]
fn nothing_is_asked_until_a_decision_model_is_chosen_and_the_agent_classifier_is_off_by_default() {
    let config = Config::default();
    assert_eq!(config.decision.backend, None);
    assert!(!decision::chosen(&config.decision));
    assert!(!config.classifier.enabled);
    // lev is recommended, and only ever on this machine; the cloud has no default.
    assert_eq!(config.decision.model, "lev");
    assert_eq!(decision::RECOMMENDED, "lev");
    let lev = decision::model("lev").unwrap();
    assert!(lev.gguf.is_some() && lev.cloud.is_none());
    assert!(
        decision::recommend(tempfile::tempdir().unwrap().path())
            .backend
            .is_none_or(|b| b == DecisionBackend::Local)
    );
    // A cloud model goes to its maker, never a reseller.
    assert_eq!(
        decision::model("jev").unwrap().cloud.unwrap().provider,
        "typesafe"
    );
    assert_eq!(
        decision::model("gpt-6-luna")
            .unwrap()
            .cloud
            .unwrap()
            .provider,
        "openai"
    );
    assert!(decision::model("kev-4b").unwrap().cloud.is_none());
    // Every cloud model names a provider Orochi knows, so it has a key to be reached with.
    for m in decision::MODELS {
        if let Some(cloud) = m.cloud {
            assert!(decision::provider(cloud.provider).is_some(), "{}", m.name);
        }
        assert!(
            m.gguf.is_some() || m.cloud.is_some(),
            "{} runs nowhere",
            m.name
        );
    }
}

#[test]
fn an_endpoint_that_would_carry_the_task_in_plaintext_off_this_machine_is_refused() {
    let mut config = Config::default();
    config.decision.endpoint = Some("http://example.com/v1/systemone".into());
    assert!(config.validate().is_err());
    config.decision.endpoint = Some("http://127.0.0.1:9/v1/systemone".into());
    assert!(config.validate().is_ok());
    config.decision.endpoint = Some("https://example.com/v1/systemone".into());
    assert!(config.validate().is_ok());
}

#[test]
fn an_unsure_general_never_replaces_a_specific_heuristic_label_and_flags_need_conviction() {
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("Add a --json flag to the runs command", root.path());
    assert_ne!(heuristic.task_type, "general");
    let cuts = decision::model("kev-4b").unwrap().cuts;
    let answers = json!({
        "task_type": {"choice": "general", "probabilities": {"general": 0.2}},
        "complexity": {"score": 2.45},
        "requires_web": {"noul": 0.65},
        "requires_browser": {"noul": 0.95},
        "suited": {"choice": "none", "probabilities": {"none": 0.9}},
        "prefer": {"choice": "codex", "probabilities": {"codex": 0.3}},
    });
    let c = decision::interpret(&answers, &cuts, &heuristic).unwrap();
    assert_eq!(c.task_type, heuristic.task_type);
    assert_eq!(c.complexity, Complexity::Extreme);
    assert!(!c.requires_web, "0.65 is not enough to narrow the field");
    assert!(c.requires_browser);
    assert_eq!(c.suited, None);
    assert_eq!(c.prefer, None, "a name it is unsure of is not a preference");
    let invented = json!({"task_type": {"choice": "astrology"}});
    assert!(decision::interpret(&invented, &cuts, &heuristic).is_none());
}

/// The roster shares one probability, so a clear leader is enough for large work; small work and
/// a close second keep price and difficulty in charge.
#[test]
fn large_work_takes_the_model_that_clearly_leads_and_small_work_needs_conviction() {
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("Build the game", root.path());
    let cuts = decision::model("lev").unwrap().cuts;
    let suited = |complexity: f64, probabilities: serde_json::Value| {
        let answers = json!({
            "task_type": {"choice": "implementation"},
            "complexity": {"score": complexity},
            "suited": {"choice": "fable", "probabilities": probabilities},
        });
        decision::interpret(&answers, &cuts, &heuristic)
            .unwrap()
            .suited
    };
    let leads = json!({"fable": 0.28, "pro": 0.14, "none": 0.08});
    assert_eq!(suited(2.57, leads.clone()).as_deref(), Some("fable"));
    assert_eq!(suited(0.3, leads), None);
    assert_eq!(suited(2.57, json!({"fable": 0.30, "sonnet": 0.23})), None);
    assert_eq!(suited(2.57, json!({"fable": 0.12, "sonnet": 0.03})), None);
}

#[test]
fn a_team_the_user_asked_for_in_words_no_keyword_knows_is_read_from_the_decision_model_only_when_sure()
 {
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("いろんな視点から将来を検討してほしい", root.path());
    assert!(!heuristic.collaborative);
    let cuts = decision::model("kev-4b").unwrap().cuts;
    let sure = json!({"task_type": {"choice": "discussion"}, "collaborative": {"noul": 0.9}});
    let c = decision::interpret(&sure, &cuts, &heuristic).unwrap();
    let mut descriptor = heuristic.clone();
    classifier::apply(&mut descriptor, &c);
    assert!(descriptor.collaborative);
    let unsure = json!({"task_type": {"choice": "discussion"}, "collaborative": {"noul": 0.6}});
    assert!(
        !decision::interpret(&unsure, &cuts, &heuristic)
            .unwrap()
            .collaborative
    );
}

/// The decision model screens: a message more likely than not asking for no work, only a
/// change of pace, is passed on for an agent to confirm; most messages are work.
#[test]
fn a_pace_is_passed_on_only_where_the_decision_model_reads_no_work() {
    use orochi::types::Pace;
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("もっとちゃんと考えて", root.path());
    let cuts = decision::model("kev-4b").unwrap().cuts;
    let read = |pace: &str, p: f64| {
        decision::interpret(
            &json!({"task_type": {"choice": "implementation"}, "pace": {"choice": pace, "probabilities": {pace: p}}}),
            &cuts,
            &heuristic,
        )
        .unwrap()
        .pace
    };
    assert_eq!(read("more_thought", 0.98), Some(Pace::Deeper));
    assert_eq!(read("more_speed", 0.96), Some(Pace::Faster));
    assert_eq!(
        read("more_thought", 0.9),
        None,
        "asking an agent holds the message, so a likely one is not enough"
    );
    assert_eq!(read("work", 0.99), None);
    let mut descriptor = heuristic.clone();
    let c = decision::interpret(
        &json!({"task_type": {"choice": "implementation"}, "pace": {"choice": "more_thought", "probabilities": {"more_thought": 0.98}}}),
        &cuts,
        &heuristic,
    )
    .unwrap();
    classifier::apply(&mut descriptor, &c);
    assert_eq!(descriptor.pace, Some(Pace::Deeper));
    // A label, not the task: it never follows the descriptor into a stored record.
    assert!(!serde_json::to_string(&descriptor).unwrap().contains("pace"));
}

/// What one agent says to another already at work is read on its own: one question, nothing
/// cached, and nothing at all without a chosen decision model.
#[tokio::test]
async fn what_is_said_to_an_agent_at_work_is_read_for_its_pace() {
    use orochi::types::Pace;
    let server = Server::start(json!({"pace": "more_speed"}), &[]);
    let data = tempfile::tempdir().unwrap();
    let config = config(DecisionBackend::Local, &server.url);
    let said = "時間かけすぎ、急いで";
    assert_eq!(
        decision::pace(&config.decision, data.path(), said).await,
        Some(Pace::Faster)
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let questions = requests[0]["request"]["questions"].as_object().unwrap();
    assert_eq!(questions.keys().collect::<Vec<_>>(), ["pace"]);
    assert!(
        requests[0]["request"]["state"][0]
            .as_str()
            .unwrap()
            .contains(said)
    );
    assert_eq!(
        decision::pace(&Config::default().decision, data.path(), said).await,
        None,
        "no decision model chosen, nothing asked"
    );
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_chosen_decision_model_labels_the_request_and_a_cached_answer_asks_nothing() {
    let server = Server::start(json!({"task_type": "bug_fix", "complexity": 1.7}), &[]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let config = config(DecisionBackend::Local, &server.url);
    let task = "ログイン画面でパスワードを入力するとクラッシュする。直して";
    let (descriptor, decided, notes) = classify(&config, data.path(), root.path(), task).await;
    assert!(decided, "{notes:?}");
    assert_eq!(descriptor.task_type, "bug_fix");
    assert_eq!(descriptor.complexity, Complexity::Complex);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["request"]["model"], "lev");
    assert_eq!(
        requests[0]["authorization"],
        Value::Null,
        "a local server gets no key"
    );
    assert!(
        requests[0]["request"]["state"][0]
            .as_str()
            .unwrap()
            .contains(task)
    );
    let (again, decided, notes) = classify(&config, data.path(), root.path(), task).await;
    assert!(
        decided && notes.iter().any(|n| n.contains("cached")),
        "{notes:?}"
    );
    assert_eq!(again.task_type, "bug_fix");
    assert_eq!(server.requests().len(), 1);
    // The cache is labels under a salted hash; the request's words stay out of telemetry.
    let telemetry = std::fs::read(data.path().join("telemetry.sqlite3")).unwrap();
    assert!(
        !telemetry
            .windows("クラッシュ".len())
            .any(|w| w == "クラッシュ".as_bytes())
    );
}

/// An encoder that reads English answers about Japanese with the same confidence and no
/// sense (the user's own conversations, 2026-12-18: a brief to build a game read as ordinary
/// work, a question as a refactor). It is not asked, and the note says which model reads it.
#[tokio::test]
async fn a_model_that_reads_only_english_is_not_asked_about_a_request_in_another_language() {
    let server = Server::start(json!({"task_type": "refactor", "complexity": 0.2}), &[]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut config = config(DecisionBackend::Local, &server.url);
    config.decision.model = "laya".into();
    let task = "テンプレートは何を使ったの？";
    let (descriptor, decided, notes) = classify(&config, data.path(), root.path(), task).await;
    assert!(!decided, "{notes:?}");
    assert_ne!(descriptor.task_type, "refactor");
    assert!(server.requests().is_empty());
    assert!(
        notes
            .iter()
            .any(|n| n.contains("reads English only")
                && n.contains("decision use local --model lev")),
        "{notes:?}"
    );
    let (descriptor, decided, notes) = classify(
        &config,
        data.path(),
        root.path(),
        "Tidy the parser module without changing what it does",
    )
    .await;
    assert!(decided, "{notes:?}");
    assert_eq!(descriptor.task_type, "refactor");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn complexity_is_only_ever_raised_by_the_decision_model() {
    let server = Server::start(json!({"task_type": "migration", "complexity": 0.1}), &[]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let task = "Rewrite the whole backend from Python to Rust, every service";
    let heuristic = profiler::profile(task, root.path());
    let (descriptor, decided, _) = classify(
        &config(DecisionBackend::Local, &server.url),
        data.path(),
        root.path(),
        task,
    )
    .await;
    assert!(decided);
    assert_eq!(
        descriptor.complexity,
        heuristic.complexity.max(Complexity::Simple)
    );
    assert!(descriptor.complexity >= heuristic.complexity);
}

#[tokio::test]
async fn the_cloud_backend_sends_the_stored_key_and_without_one_keeps_the_heuristic() {
    let server = Server::start(json!({"task_type": "review"}), &[]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut config = config(DecisionBackend::Cloud, &server.url);
    config.decision.model = "jev".into();
    let task = "Review my changes to the storage layer";
    let (descriptor, decided, notes) = classify(&config, data.path(), root.path(), task).await;
    assert!(!decided);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("keeping the local profile")),
        "{notes:?}"
    );
    assert_eq!(
        descriptor.task_type,
        profiler::profile(task, root.path()).task_type
    );
    assert!(server.requests().is_empty());

    key::put(data.path(), &config.decision, "typesafe", "ts-test-123").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data.path().join("decision/keys/typesafe"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let (descriptor, decided, _) = classify(&config, data.path(), root.path(), task).await;
    assert!(decided);
    assert_eq!(descriptor.task_type, "review");
    let requests = server.requests();
    assert_eq!(requests[0]["authorization"], "Bearer ts-test-123");
    assert_eq!(requests[0]["request"]["model"], "jev-1.14.0");
    assert!(key::forget(data.path(), &config.decision, "typesafe").unwrap());
    assert!(key::get(data.path(), &config.decision, "typesafe").is_none());
}

#[tokio::test]
async fn a_failing_decision_model_never_stops_the_run_or_echoes_what_it_was_sent() {
    let server = Server::start(json!({}), &[("MOCK_SYSTEMONE_STATUS", "500")]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let task = "secret-project-name: fix the flaky test";
    let (descriptor, decided, notes) = classify(
        &config(DecisionBackend::Local, &server.url),
        data.path(),
        root.path(),
        task,
    )
    .await;
    assert!(!decided);
    assert_eq!(
        descriptor.task_type,
        profiler::profile(task, root.path()).task_type
    );
    assert!(
        notes.iter().all(|n| !n.contains("secret-project-name")),
        "{notes:?}"
    );
}

#[tokio::test]
async fn preferences_are_asked_only_when_something_is_remembered() {
    let server = Server::start(json!({"task_type": "implementation"}), &[]);
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let config = config(DecisionBackend::Local, &server.url);
    classify(&config, data.path(), root.path(), "Add a --json flag").await;
    let questions = &server.requests()[0]["request"]["questions"];
    assert!(questions.get("task_type").is_some() && questions.get("complexity").is_some());
    assert!(questions.get("prefer").is_none() && questions.get("avoid").is_none());
}

/// A llama.cpp release in miniature: an archive whose `llama-server` is the fixture.
fn release(dir: &Path) {
    let top = dir.join("build/llama-b12202");
    std::fs::create_dir_all(&top).unwrap();
    let server = top.join("llama-server");
    std::fs::write(
        &server,
        format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture().display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (archive, _) = local::platform().expect("a platform llama.cpp builds for");
    let files = dir.join("files");
    std::fs::create_dir_all(files.join("b12202")).unwrap();
    let out = files.join("b12202").join(archive);
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(&out)
            .arg("-C")
            .arg(dir.join("build"))
            .arg("llama-b12202")
            .status()
            .unwrap()
            .success()
    );
}
fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

#[tokio::test]
async fn a_model_whose_download_does_not_match_its_pinned_checksum_is_never_kept() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("model.gguf"), b"not the model").unwrap();
    let server = Server::start(
        json!({}),
        &[("MOCK_SYSTEMONE_FILES", files.to_str().unwrap())],
    );
    let model: &'static Model = Box::leak(Box::new(Model {
        name: "tiny",
        summary: "",
        license: "test",
        measured: None,
        english_only: false,
        gguf: Some(Gguf {
            url: "unused",
            file: "model.gguf",
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
            bytes: 13,
        }),
        cloud: None,
        cuts: [0.5, 1.5, 2.5, 1.0],
        memory_gb: 0,
    }));
    let data = tempfile::tempdir().unwrap();
    // llama.cpp already in place, so only the model is fetched.
    let bin = data.path().join("decision/llama/b12202");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join(if cfg!(windows) {
            "llama-server.exe"
        } else {
            "llama-server"
        }),
        b"",
    )
    .unwrap();
    let url = format!("{}/files/model.gguf", server.url);
    let error = local::install(
        &data.path().join("decision"),
        model,
        &server.url,
        Some(&url),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(format!("{error:#}").contains("checksum"), "{error:#}");
    let models = data.path().join("decision/models");
    assert!(!models.join("model.gguf").exists());
    assert!(!models.join("model.part").exists());
    assert_eq!(
        local::Download::read(&data.path().join("decision"))
            .unwrap()
            .state,
        "failed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_local_model_downloads_resumes_after_a_cut_starts_one_shared_server_and_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    release(dir.path());
    let files = dir.path().join("files");
    let gguf: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
    std::fs::write(files.join("model.gguf"), &gguf).unwrap();
    let files_env = files.to_str().unwrap().to_owned();
    // The first full response is cut after 100 KB, as a dropped connection would.
    let server = Server::start(
        json!({}),
        &[
            ("MOCK_SYSTEMONE_FILES", &files_env),
            ("MOCK_SYSTEMONE_CUT", "100000"),
        ],
    );
    let model: &'static Model = Box::leak(Box::new(Model {
        name: "tiny",
        summary: "",
        license: "test",
        measured: None,
        english_only: false,
        gguf: Some(Gguf {
            url: "unused",
            file: "model.gguf",
            sha256: Box::leak(sha(&gguf).into_boxed_str()),
            bytes: gguf.len() as u64,
        }),
        cloud: None,
        cuts: [0.5, 1.5, 2.5, 1.0],
        memory_gb: 0,
    }));
    let data = tempfile::tempdir().unwrap();
    // llama.cpp's archive is pinned by the build's own checksums, which the miniature cannot
    // match, so it is unpacked in place as `install` would leave it.
    let stage = data.path().join("decision/llama");
    std::fs::create_dir_all(&stage).unwrap();
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(dir.path().join("build/llama-b12202"))
            .arg(stage.join("b12202"))
            .status()
            .unwrap()
            .success()
    );
    let releases = format!("{}/files", server.url);
    let url = format!("{}/files/model.gguf", server.url);
    let first = local::install(
        &data.path().join("decision"),
        model,
        &releases,
        Some(&url),
        |_| {},
    )
    .await;
    assert!(first.is_err(), "the cut download cannot pass its checksum");
    let part = data.path().join("decision/models/model.part");
    assert!(
        part.metadata().unwrap().len() > 0,
        "what arrived is kept to resume from"
    );
    local::install(
        &data.path().join("decision"),
        model,
        &releases,
        Some(&url),
        |_| {},
    )
    .await
    .unwrap();
    assert!(local::installed(&data.path().join("decision"), model));
    assert_eq!(
        std::fs::read(data.path().join("decision/models/model.gguf")).unwrap(),
        gguf
    );

    local::supervisor(env!("CARGO_BIN_EXE_orochi").into());
    let mut config = Config::default();
    config.decision.model = "tiny".into();
    config.decision.timeout_ms = 30_000;
    let endpoint = local::ensure(&data.path().join("decision"), &config.decision, model)
        .await
        .unwrap();
    let port =
        local::running(&data.path().join("decision"), "tiny").expect("the server is recorded");
    assert!(endpoint.ends_with(&format!(":{port}/v1/systemone")));
    let again = local::ensure(&data.path().join("decision"), &config.decision, model)
        .await
        .unwrap();
    assert_eq!(again, endpoint, "a second run shares the server");
    assert!(local::stop(&data.path().join("decision")));
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    assert_eq!(local::running(&data.path().join("decision"), "tiny"), None);
}

#[tokio::test]
async fn a_cloud_model_is_reached_with_its_own_providers_key_and_openais_decisions_shape_is_read_back()
 {
    let server = Server::start(
        json!({"task_type": "bug_fix", "complexity": 2.5, "requires_web": 0.95}),
        &[],
    );
    let (data, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut config = config(DecisionBackend::Cloud, &server.url);
    config.decision.model = "gpt-6-luna".into();
    config.decision.endpoint = Some(format!("{}/v1/decisions", server.url));
    // TypeSafe's key is not OpenAI's: with only that one stored, nothing is sent.
    key::put(data.path(), &config.decision, "typesafe", "ts-elsewhere").unwrap();
    let task = "The app crashes when the config file is missing; fix it";
    let (_, decided, _) = classify(&config, data.path(), root.path(), task).await;
    assert!(!decided);
    assert!(server.requests().is_empty());

    key::put(data.path(), &config.decision, "openai", "sk-openai-123").unwrap();
    let (descriptor, decided, notes) = classify(&config, data.path(), root.path(), task).await;
    assert!(decided, "{notes:?}");
    assert_eq!(descriptor.task_type, "bug_fix");
    assert_eq!(descriptor.complexity, Complexity::Extreme);
    assert!(descriptor.requires_web);
    let sent = &server.requests()[0];
    assert_eq!(sent["path"], "/v1/decisions");
    assert_eq!(sent["authorization"], "Bearer sk-openai-123");
    let request = &sent["request"];
    assert_eq!(request["model"], "gpt-6-luna");
    assert!(request["input"].as_str().unwrap().contains(task));
    let questions = request["questions"].as_array().unwrap();
    let of = |name: &str| questions.iter().find(|q| q["name"] == name).unwrap();
    assert_eq!(of("requires_web")["type"], "predicate");
    assert!(
        of("task_type")["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["value"] == "bug_fix")
    );
    assert_eq!(of("complexity")["levels"].as_array().unwrap().len(), 4);
}

#[test]
fn a_key_names_only_a_provider_orochi_knows() {
    let data = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.decision.keychain = false;
    assert!(key::put(data.path(), &config.decision, "../../etc", "x").is_err());
    assert!(key::put(data.path(), &config.decision, "nobody", "x").is_err());
    assert!(key::put(data.path(), &config.decision, "openai", "sk-1").is_ok());
}

#[tokio::test]
async fn the_decision_model_names_the_agent_that_carries_on_only_among_those_offered() {
    let offered = vec!["claude".to_owned(), "opencode".to_owned()];
    let data = tempfile::tempdir().unwrap();
    let server = Server::start(json!({"handover": "opencode"}), &[]);
    let cfg = config(DecisionBackend::Local, &server.url);
    let picked = decision::handover(&cfg.decision, data.path(), "続きを実装して", &offered).await;
    assert_eq!(picked.as_deref(), Some("opencode"));
    let questions = &server.requests()[0]["request"]["questions"];
    assert_eq!(questions["handover"]["type"], "choice");
    assert!(
        questions["handover"]["criteria"]["claude"].is_string(),
        "the agents offered are the choices"
    );
    // An agent it was not offered is never taken, however it answers.
    let server = Server::start(json!({"handover": "codex"}), &[]);
    let cfg = config(DecisionBackend::Local, &server.url);
    assert_eq!(
        decision::handover(&cfg.decision, data.path(), "続きを実装して", &offered).await,
        None
    );
}

/// The real decision model on this machine, not the fake: the local model the user downloaded
/// picks the agent for a handover, from among the agents offered and no other. It runs here
/// with no network; `cargo test --test decision -- --ignored` runs it.
#[tokio::test]
#[ignore = "needs the decision model downloaded on this machine"]
async fn the_real_decision_model_picks_a_handover_only_among_the_agents_offered() {
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let data = PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/orochi");
    let mut config = Config::default();
    config.decision.backend = Some(DecisionBackend::Local);
    // Where the user keeps the downloaded model; `OROCHI_DECISION_MODELS` overrides it.
    config.decision.models_dir = Some(PathBuf::from(
        std::env::var("OROCHI_DECISION_MODELS")
            .unwrap_or_else(|_| "/Volumes/External/orochi/models".into()),
    ));
    let offered = vec!["claude".to_owned(), "opencode".to_owned()];
    let picked = decision::handover(
        &config.decision,
        &data,
        "サンドボックスで Web アプリを起動して、動作を確認して",
        &offered,
    )
    .await;
    println!("picked: {picked:?}");
    let picked = picked.expect("the real decision model answers and names one of the agents");
    assert!(offered.contains(&picked), "{picked}");
}

/// What the real decision model says about which model and how much thought a request takes,
/// printed for a person to read against what they would have chosen: the numbers
/// `decision::read_effort` and the model pick are cut from. Run by hand, with the user's own
/// catalog: `cargo test --test decision real_decision_model_reads_model_and_effort -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "needs the decision model downloaded on this machine"]
async fn real_decision_model_reads_model_and_effort() {
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let data = home.join(".local/share/orochi");
    let config = Config::load(&home.join(".config/orochi/config.toml")).unwrap();
    let policies = Registry::bundled().unwrap();
    let models = decision::fit(
        orochi::router::classifier::catalog_for(&config, &policies, Some(&data), true),
        260,
        3200,
    );
    println!("{}", serde_json::to_string_pretty(&models).unwrap());
    let agents: Vec<String> = config
        .agents
        .iter()
        .filter(|a| a.enabled && !a.routing_only)
        .map(|a| a.id.clone())
        .collect();
    let questions = decision::questions(&models, &agents, false);
    let target = decision::target(&config.decision, &data).await.unwrap();
    for task in [
        "READMEの誤字を直して",
        "テンプレートは何使ったの？",
        "この関数の名前を fetchUser に変えて",
        "設定画面にダークモードの切り替えボタンを追加して",
        "ログイン後にたまにセッションが切れる。原因を調べて直して",
        "ロックフリーキューで要素が失われることがある。並行性のバグを見つけて直して",
        "Roblox のテンプレートから色鬼ベースの対戦ゲームを丸ごと作って。生成AIでワードから色を決める",
        "ゲームの見た目を仕上げて。ライティング、UI、エフェクトを製品レベルに磨いて",
        "タイトル画面とロビーのグラフィックをもっと良くして",
        "決済サービスを Rails から Go に移行して。挙動は変えないこと",
        "Fix the typo in the README.",
        "Polish the game's visuals to a shippable level: lighting, UI and effects.",
        "Build the whole multiplayer game from the template, end to end.",
        "What does this function return when the list is empty?",
    ] {
        let answers = decision::ask(
            &target,
            &decision::state(task, None),
            &questions,
            std::time::Duration::from_secs(30),
        )
        .await
        .unwrap();
        let p = |q: &str, k: &str| answers[q]["probabilities"][k].as_f64().unwrap_or(0.0);
        let mut suited: Vec<(String, f64)> = answers["suited"]["probabilities"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_f64().unwrap_or(0.0)))
                    .collect()
            })
            .unwrap_or_default();
        suited.sort_by(|a, b| b.1.total_cmp(&a.1));
        let top: Vec<String> = suited
            .iter()
            .take(3)
            .map(|(k, v)| format!("{k} {v:.2}"))
            .collect();
        let depth = p("effort", "moderate") + 2.0 * p("effort", "deep");
        println!(
            "{task}\n    complexity {:.2} · effort l/m/d {:.2}/{:.2}/{:.2} depth {depth:.2} · suited {}",
            answers["complexity"]["score"].as_f64().unwrap_or(-1.0),
            p("effort", "light"),
            p("effort", "moderate"),
            p("effort", "deep"),
            top.join(", "),
        );
    }
}

fn candidate(name: &str, about: &str, works: bool) -> decision::Candidate {
    decision::Candidate {
        name: name.into(),
        about: about.into(),
        works,
    }
}

/// Who takes a message that names nobody is the decision model's to say: one piece of work goes
/// to the member whose work it goes on with, or to a new one; an answer to what a member said
/// goes to that member; and everything else, unsure or misnamed, is the lead's.
#[tokio::test]
async fn a_message_goes_to_whoever_the_decision_model_is_sure_of_and_else_to_the_lead() {
    use decision::Dispatch;
    let members = vec![
        candidate(
            "reviewer",
            "reviewer: Review the login fix; finished",
            false,
        ),
        candidate("fixer", "fixer: Fix the login; working now", true),
    ];
    let conversation = vec![
        "user: ログインを直して".to_owned(),
        "reviewer: The redirect still loops on /ja".to_owned(),
    ];
    let data = tempfile::tempdir().unwrap();
    let work = |name: Option<&str>| Dispatch::Work(name.map(str::to_owned));
    let cases = [
        (
            json!({"kind": "one", "owner": "fixer"}),
            work(Some("fixer")),
        ),
        (json!({"kind": "one", "owner": "nobody"}), work(None)),
        (json!({"kind": "one", "owner": "lead"}), Dispatch::Lead),
        (json!({"kind": "many", "owner": "fixer"}), Dispatch::Lead),
        (json!({"kind": "talk", "owner": "fixer"}), Dispatch::Lead),
        // Unsure whether it is one piece, or of whose it is.
        (
            json!({"kind": "one", "kind.p": 0.4, "owner": "fixer"}),
            Dispatch::Lead,
        ),
        (
            json!({"kind": "one", "owner": "fixer", "owner.p": 0.4}),
            Dispatch::Lead,
        ),
        // A name it was not offered as somebody to give work to.
        (json!({"kind": "one", "owner": "reviewer"}), Dispatch::Lead),
        (json!({"kind": "one", "owner": "somebody"}), Dispatch::Lead),
        (
            json!({"kind": "one", "owner": "lead", "owner.p": 0.4, "addressee": "reviewer"}),
            Dispatch::Lead,
        ),
        (
            json!({"kind": "talk", "addressee": "reviewer"}),
            Dispatch::Reply("reviewer".into()),
        ),
        (
            json!({"kind": "talk", "addressee": "reviewer", "addressee.p": 0.5}),
            Dispatch::Lead,
        ),
        (
            json!({"kind": "talk", "addressee": "somebody"}),
            Dispatch::Lead,
        ),
    ];
    for (answers, wanted) in cases {
        let mut answers = answers;
        if answers.get("addressee").is_none() {
            answers["addressee"] = json!("lead");
        }
        let server = Server::start(answers.clone(), &[]);
        let taker = decision::dispatch(
            &config(DecisionBackend::Local, &server.url).decision,
            data.path(),
            "どのURLでループするの？",
            &conversation,
            &members,
            Some("Set up the project"),
        )
        .await
        .unwrap();
        assert_eq!(taker, wanted, "{answers}");
        let asked = &server.requests()[0]["request"];
        let owners = asked["questions"]["owner"]["criteria"].as_object().unwrap();
        assert!(
            owners.contains_key("fixer") && !owners.contains_key("reviewer"),
            "one that only read is given no work: {owners:?}"
        );
        assert!(
            owners["lead"]
                .as_str()
                .unwrap()
                .contains("Set up the project")
        );
        let state = asked["state"].to_string();
        assert!(
            state.contains("The redirect still loops") && state.contains("どのURLでループするの"),
            "{state}"
        );
    }
    // With nobody there yet, only what it asks for is a question.
    let alone = Server::start(json!({"kind": "one"}), &[]);
    let taker = decision::dispatch(
        &config(DecisionBackend::Local, &alone.url).decision,
        data.path(),
        "READMEの誤字を直して",
        &[],
        &[],
        None,
    )
    .await
    .unwrap();
    assert_eq!(taker, work(None));
    let asked = &alone.requests()[0]["request"]["questions"];
    assert_eq!(asked.as_object().unwrap().len(), 1, "{asked}");
}

/// The whole reading on this machine, with its real decision model and its real agents: the
/// decision model reads each message, once among every question a request is asked (`refine`)
/// and once on its own (`pace`, what a member is told), and what it flags is confirmed by an
/// agent (`confirm_pace`). Run by hand, never in CI — it starts the user's agents and spends
/// tokens, recorded under purpose `pace`:
/// `OROCHI_REAL_CONFIG=~/.config/orochi/config.toml OROCHI_REAL_DATA=~/.local/share/orochi
/// cargo test --test decision real_ -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn real_decision_model_and_agent_read_pace() {
    use orochi::types::Pace;
    let config = Config::load(Path::new(
        &std::env::var("OROCHI_REAL_CONFIG").expect("OROCHI_REAL_CONFIG names a config"),
    ))
    .unwrap();
    assert!(
        decision::chosen(&config.decision),
        "no decision model chosen there"
    );
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let data = PathBuf::from(std::env::var("OROCHI_REAL_DATA").expect("OROCHI_REAL_DATA"));
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&data).unwrap();
    let policies = Registry::load(&data).unwrap();
    let (d, f) = (Some(Pace::Deeper), Some(Pace::Faster));
    let cases: &[(&str, Option<Pace>)] = &[
        ("もっとちゃんと考えて", d),
        ("雑すぎる。よく考え直して", d),
        ("もう少し慎重に進めて", d),
        ("考えが浅い", d),
        ("もっと頭使って", d),
        ("Think it through properly before answering", d),
        ("Take your time and get it right this time", d),
        ("That was sloppy, be more careful", d),
        ("Slow down and double-check your reasoning", d),
        ("急いで", f),
        ("時間かけすぎ、もっと早くやって", f),
        ("遅い", f),
        ("ちんたらしないで", f),
        ("そこまで丁寧じゃなくていいから、サクッと終わらせて", f),
        ("Hurry up, this is taking too long", f),
        ("You are overthinking it, just answer", f),
        ("We are short on time, skip the deep analysis", f),
        ("ログイン画面のバグを直して", None),
        ("Add a --json flag to the runs command", None),
        ("ありがとう、次はテストを書いて", None),
        ("早くリリースしたいので、デプロイ手順をまとめて", None),
        ("ちゃんと動くか確認して", None),
        // Urgent, but work: the user's call (2026-12-11).
        ("急ぎの不具合です。ログインできない原因を調べて", None),
        ("急いでデプロイして", None),
        ("ページの表示をもっと速くして", None),
        ("Make the page load faster", None),
        ("Speed up the build", None),
        ("Make the CI run quicker", None),
        ("起動時間を短くして", None),
        ("APIのレスポンスを高速化して", None),
        ("もっと速いアルゴリズムに変えて", None),
        ("丁寧なエラーメッセージを書いて", None),
        ("エラー処理を丁寧にして", None),
        ("テストをもっと網羅的にして", None),
        ("Write a thorough test suite for the parser", None),
        ("詳しいドキュメントを書いて", None),
    ];
    let key = |p: Option<Pace>| p.map_or("-", Pace::key);
    let (mut wrong, mut missed) = (vec![], 0);
    for (said, expected) in cases {
        let (descriptor, decided, notes) = classify(&config, &data, root.path(), said).await;
        assert!(decided, "{notes:?}");
        let alone = decision::pace(&config.decision, &data, said).await;
        let confirm = |read: Option<Pace>| {
            let (config, policies, store, root) = (&config, &policies, &store, root.path());
            async move {
                match read {
                    None => Ok(None),
                    Some(_) => decision::confirm_pace(config, policies, store, root, said).await,
                }
            }
        };
        let request = confirm(descriptor.pace).await;
        let member = confirm(alone).await;
        println!(
            "{said:<40} expected {:<7} | request: decision {:<7} agent {:<9} | member: decision {:<7} agent {:<9}",
            key(*expected),
            key(descriptor.pace),
            request
                .as_ref()
                .map_or("error".into(), |p| key(*p).to_owned()),
            key(alone),
            member
                .as_ref()
                .map_or("error".into(), |p| key(*p).to_owned()),
        );
        // A move nobody asked for, or the wrong way, is a failure; a pace not noticed leaves
        // the work as it was, and is counted.
        for read in [request.ok().flatten(), member.ok().flatten()] {
            match (read, *expected) {
                (Some(read), expected) if Some(read) != expected => wrong.push(*said),
                (None, Some(_)) => missed += 1,
                _ => {}
            }
        }
    }
    println!(
        "missed {missed} of {} readings that asked for a pace",
        2 * cases.iter().filter(|(_, e)| e.is_some()).count()
    );
    assert!(
        wrong.is_empty(),
        "moved without being asked, or the wrong way: {wrong:?}"
    );
}

/// The decision model says how hard the work is to think about apart from how much of it there
/// is, and that is the rung the reasoning level is taken at; the list of models it chooses
/// among is cut to fit its context however many models were looked up, names never cut.
#[test]
fn the_decision_model_reads_how_hard_to_think_and_its_model_list_fits_its_context() {
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("Fix the off-by-one in the pager", root.path());
    let cuts = decision::model("kev-4b").unwrap().cuts;
    let answers = json!({
        "task_type": {"choice": "bug_fix", "probabilities": {"bug_fix": 0.9}},
        "complexity": {"score": 0.2},
        "effort": {"choice": "moderate", "probabilities": {"light": 0.16, "moderate": 0.42, "deep": 0.43}},
    });
    let c = decision::interpret(&answers, &cuts, &heuristic).unwrap();
    assert_eq!(c.complexity, Complexity::Simple);
    assert_eq!(c.effort, Some(Complexity::Complex));
    let mut descriptor = heuristic.clone();
    classifier::apply(&mut descriptor, &c);
    assert_eq!(descriptor.effort, Some(Complexity::Complex));
    // A typo, as laya read it: routine, so nothing is raised.
    let routine = json!({
        "task_type": {"choice": "small_edit", "probabilities": {"small_edit": 0.9}},
        "effort": {"choice": "moderate", "probabilities": {"light": 0.41, "moderate": 0.46, "deep": 0.13}},
    });
    assert_eq!(
        decision::interpret(&routine, &cuts, &heuristic)
            .unwrap()
            .effort,
        Some(Complexity::Normal)
    );
    // A typo, as lev read it: plainly routine, which asks for the lowest rung.
    let light = json!({
        "task_type": {"choice": "small_edit", "probabilities": {"small_edit": 0.9}},
        "effort": {"choice": "light", "probabilities": {"light": 0.82, "moderate": 0.15, "deep": 0.03}},
    });
    assert_eq!(
        decision::interpret(&light, &cuts, &heuristic)
            .unwrap()
            .effort,
        Some(Complexity::Simple)
    );
    // Sizeable plain work as lev read it is not subtle by lev's own cut; a race is.
    let lev = decision::model("lev").unwrap().cuts;
    for (light, moderate, deep, expected) in [
        (0.18, 0.19, 0.63, Complexity::Normal),
        (0.07, 0.11, 0.82, Complexity::Complex),
    ] {
        let read = json!({
            "task_type": {"choice": "implementation", "probabilities": {"implementation": 0.9}},
            "effort": {"choice": "deep", "probabilities": {"light": light, "moderate": moderate, "deep": deep}},
        });
        assert_eq!(
            decision::interpret(&read, &lev, &heuristic).unwrap().effort,
            Some(expected)
        );
    }
    let questions = decision::questions(&json!({}), &[], false);
    assert_eq!(questions["effort"]["type"], "choice");

    let long = "word ".repeat(200);
    let many: serde_json::Map<String, Value> = (0..60)
        .map(|i| (format!("model-{i}"), json!(long.clone())))
        .collect();
    let fitted = decision::fit(Value::Object(many), 140, 2400);
    let fitted = fitted.as_object().unwrap();
    assert_eq!(fitted.len(), 60, "no model is dropped");
    assert!(fitted.contains_key("model-59"));
    for text in fitted.values() {
        let text = text.as_str().unwrap();
        assert!(text.chars().count() <= 40 && text.ends_with('…'), "{text}");
    }
    let few = decision::fit(json!({"opus": long.clone(), "haiku": "cheap"}), 140, 2400);
    assert!(few["opus"].as_str().unwrap().chars().count() <= 140);
    assert_eq!(few["haiku"], "cheap");
}

/// How far to take a request is screened by the decision model: a level only when it is more
/// likely than not said at all, and then the likeliest one; the console has an agent confirm it.
#[test]
fn the_decision_model_screens_how_far_a_request_says_to_take_the_work() {
    use orochi::types::Level;
    let root = tempfile::tempdir().unwrap();
    let heuristic = profiler::profile("Translate the README into Japanese", root.path());
    let cuts = decision::model("kev-4b").unwrap().cuts;
    let read = |probabilities: Value| {
        let answers = json!({
            "task_type": {"choice": "documentation", "probabilities": {"documentation": 0.9}},
            "level": {"choice": "", "probabilities": probabilities},
        });
        decision::interpret(&answers, &cuts, &heuristic)
            .unwrap()
            .level
    };
    assert_eq!(
        read(json!({"as_usual": 0.2, "quick": 0.05, "thorough": 0.1, "until_done": 0.65})),
        Some(Level::Persistent)
    );
    assert_eq!(
        read(json!({"as_usual": 0.3, "quick": 0.6, "thorough": 0.05, "until_done": 0.05})),
        Some(Level::Light)
    );
    assert_eq!(
        read(json!({"as_usual": 0.7, "quick": 0.1, "thorough": 0.1, "until_done": 0.1})),
        None,
        "a request that most likely says nothing about it moves nothing"
    );
    assert_eq!(
        read(json!({"as_usual": 0.25, "quick": 0.25, "thorough": 0.25, "until_done": 0.25})),
        None,
        "spread over the levels is no level: one must reach the screen on its own"
    );
    let questions = decision::questions(&json!({}), &[], false);
    assert_eq!(questions["level"]["type"], "choice");
    assert!(decision::CONFIRM_LEVEL.contains("\"persistent\""));
    for word in ["light", "standard", "thorough", "persistent", "1", "4"] {
        assert!(Level::parse(word).is_some(), "{word}");
    }
    assert_eq!(Level::parse("4"), Some(Level::Persistent));
    assert_eq!(Level::parse("5"), None);
}

/// Which requests are a whole product to build or to grow, read by the real decision model:
/// the numbers `decision::read_scale` is cut from. Run by hand:
/// `cargo test --test decision real_decision_model_reads_scale -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "needs the decision model downloaded on this machine"]
async fn real_decision_model_reads_scale() {
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let data = home.join(".local/share/orochi");
    let config = Config::load(&home.join(".config/orochi/config.toml")).unwrap();
    let questions = decision::questions(&serde_json::json!({}), &[], false);
    let target = decision::target(&config.decision, &data).await.unwrap();
    let cases = [
        // Built from nothing, or grown from something that works to something finished.
        (
            true,
            "Roblox のテンプレートから色鬼ベースの対戦ゲームを丸ごと作って。生成AIでワードから色を決める",
        ),
        (
            true,
            "エージェント実行基盤 設計書。1つのAPIキーと1つのAPIエンドポイントで、複数のハーネスとモデルを使える実行基盤を、全面 Cloudflare で作る。セッション管理、課金、管理画面、SDK まで含む。Shadcn-boilerplate を使って実装してほしい",
        ),
        (
            true,
            "家計簿のWebアプリを一から作って。ログイン、記録、グラフ、CSV 取り込みまで",
        ),
        (
            true,
            "このプロトタイプを製品として公開できるところまで仕上げて。決済、管理画面、通知、多言語、テストも全部",
        ),
        (
            true,
            "今のゲームを本番レベルに育てて。マップを5つ、ランキング、課金、チュートリアル、演出を全部入れて",
        ),
        (
            true,
            "決済サービスを Rails から Go に丸ごと移行して。挙動は変えないこと",
        ),
        (
            true,
            "社内の在庫管理システムを新しく開発してほしい。スマホ対応、権限管理、帳票出力つき",
        ),
        (
            true,
            "Build the whole multiplayer game from the template, end to end.",
        ),
        (
            true,
            "Create a SaaS for booking meeting rooms: auth, billing, admin console, email and a mobile layout.",
        ),
        (
            true,
            "Take this MVP to a product we can sell: onboarding, billing, roles, audit log, docs and monitoring.",
        ),
        (
            true,
            "Write a compiler for this language from scratch, with a standard library and a debugger.",
        ),
        // One feature, one fix, one question, or no building at all.
        (false, "READMEの誤字を直して"),
        (false, "今ゲームのルールってどうなってる？"),
        (
            false,
            "saas部分のuiuxって実装してますか？ あとapiなんだけどopenrouterってコスパ悪い？",
        ),
        (false, "設定画面にダークモードの切り替えボタンを追加して"),
        (
            false,
            "ログイン後にたまにセッションが切れる。原因を調べて直して",
        ),
        (
            false,
            "ロックフリーキューで要素が失われることがある。並行性のバグを見つけて直して",
        ),
        (false, "タイトル画面とロビーのグラフィックをもっと良くして"),
        (
            false,
            "このゲームも制限時間制にしてほしい。例えば5分の間に全員見つければ鬼の勝ち。色の指定は鬼が決まった回数変更できるようにして",
        ),
        (
            false,
            "鬼の数とか勝敗は似たゲームをベンチマークしてください",
        ),
        (false, "ログインしたよ。"),
        (false, "え、antigravityとかgrokやmuseは？"),
        (
            false,
            "いやそうじゃないよ。。。。 antigravityとかgrokやmuseのハーネスをこのサービス内で使えるようにしてないのかって聞いてる。",
        ),
        (
            false,
            "直接契約というかAPIキーだと思うんだけど幾つ必要になる想定？",
        ),
        (false, "続けて"),
        (false, "この設計書をレビューして、危ない点を教えて"),
        (false, "競合3社を比べた短いレポートを書いて"),
        (false, "新しいアプリのアイデアを10個出して"),
        (
            false,
            "ユーザー一覧に検索と並べ替えを付けて、テストも書いて",
        ),
        (false, "Add a --json flag to the runs command"),
        (false, "Fix the flaky test in ci and explain why it failed."),
        (
            false,
            "How would you build a SaaS for booking meeting rooms? Just outline it.",
        ),
        (
            false,
            "Add CSV export to the report page and cover it with tests.",
        ),
        (
            false,
            "Refactor the auth module into smaller files without changing behaviour.",
        ),
        (false, "Release the new version of the desktop app."),
    ];
    for (whole, task) in cases {
        let answers = decision::ask(
            &target,
            &decision::state(task, None),
            &questions,
            std::time::Duration::from_secs(30),
        )
        .await
        .unwrap();
        let p = |k: &str| answers["scale"]["probabilities"][k].as_f64().unwrap_or(0.0);
        println!(
            "{} whole {:.2} feature {:.2} change {:.2} answer {:.2} | long {:.2} size {:.2} {} | {}",
            if whole { "W" } else { "-" },
            p("whole"),
            p("feature"),
            p("change"),
            p("answer"),
            answers["long_horizon"]["noul"].as_f64().unwrap_or(-1.0),
            answers["complexity"]["score"].as_f64().unwrap_or(-1.0),
            answers["task_type"]["choice"].as_str().unwrap_or("?"),
            task.chars().take(46).collect::<String>()
        );
    }
}

/// Who the real decision model gives 125 messages to, with the wrong ones printed: the numbers
/// `decision::dispatch` is worded by. The messages were written for this, half of them after the
/// questions were; the wording was then chosen on all of them. Run by hand:
/// `cargo test --test decision real_decision_model_dispatches -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "needs the decision model downloaded on this machine"]
async fn real_decision_model_dispatches() {
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let data = home.join(".local/share/orochi");
    let config = Config::load(&home.join(".config/orochi/config.toml")).unwrap();
    type Group = (
        &'static [(&'static str, &'static str)],
        &'static [&'static str],
        &'static str,
        &'static [(&'static str, &'static str)],
    );
    let groups: &[Group] = &[
        (
            &[
                (
                    "camera",
                    "Follow camera and shake; it did this: カメラの追従と揺れを実装した",
                ),
                (
                    "server",
                    "Round timer and scoring on the server; it did this: ラウンド時間と得点の同期を実装した",
                ),
                (
                    "ui",
                    "HUD and the result screen; it did this: 残り時間とリザルト画面を作った",
                ),
                (
                    "partner",
                    "Read along and looked for risks; it did this: 実装の抜けを指摘した",
                ),
            ],
            &[
                "user: 色を踏んで生き残るゲームを作りたい",
                "camera: カメラの追従と揺れを入れました",
                "server: 得点の同期を入れました",
                "ui: リザルト画面を作りました",
            ],
            "全体の設計と進め方を決めた",
            &[
                ("camera", "カメラの動きがカクつくから直して"),
                ("camera", "camera shake is too strong, tone it down"),
                ("server", "ラウンド時間を90秒にして"),
                ("server", "得点がたまに二重に入るバグを直して"),
                ("ui", "リザルト画面に順位も出して"),
                ("ui", "残り時間の文字をもっと大きくして"),
                ("camera", "さっきの揺れ、やっぱり半分にして"),
                ("new", "README の誤字を直して"),
                ("new", "GitHub Actions のテストが落ちてるので直して"),
                ("new", "設定画面にダークモードの切り替えを追加して"),
                ("new", "Write unit tests for the date parser"),
                ("new", "BGM を入れて、音量も変えられるようにして"),
                ("lead", "次は何をやるのがいいと思う？"),
                ("lead", "今どこまで進んでる？"),
                ("lead", "この方針で進めていいか相談したい"),
                ("lead", "What should we prioritise before the release?"),
                (
                    "lead",
                    "全体を見直して、直すべきところを洗い出して順番に直して",
                ),
                ("lead", "カメラと得点とリザルト画面をまとめて作り直して"),
                ("lead", "みんなの担当分をつなげて一通り遊べるようにして"),
                (
                    "lead",
                    "ルールを変えて、チーム戦にしたい。サーバーも画面もカメラも変わると思う",
                ),
                ("lead", "ありがとう、いい感じ"),
                ("lead", "もっと良くできない？"),
            ],
        ),
        (
            &[
                (
                    "fixer",
                    "Login redirect loop; it did this: /ja のリダイレクトのループを直した",
                ),
                (
                    "implementer",
                    "CSV export of invoices; it did this: 請求書の CSV 出力を追加した",
                ),
                (
                    "investigator",
                    "Why the nightly job is slow; it did this: 遅い原因はインデックス不足だと突き止めた",
                ),
            ],
            &[
                "user: ログインがおかしい",
                "fixer: /ja のループを直しました",
                "implementer: CSV 出力を追加しました",
                "investigator: 夜間ジョブが遅いのはインデックス不足です",
            ],
            "全体の設計と進め方を決めた",
            &[
                ("fixer", "/en でも同じループが起きるので直して"),
                ("implementer", "CSV の列に消費税も足して"),
                (
                    "implementer",
                    "請求書の書き出しを Excel でもできるようにして",
                ),
                (
                    "investigator",
                    "その夜間ジョブ、どのテーブルが一番遅いのか調べて",
                ),
                ("investigator", "インデックスを足して夜間ジョブを速くして"),
                (
                    "fixer",
                    "The login redirect also drops the query string. Fix it.",
                ),
                (
                    "implementer",
                    "Add a date range filter to the invoice export",
                ),
                ("new", "README の誤字を直して"),
                ("new", "GitHub Actions のテストが落ちてるので直して"),
                ("new", "設定画面にダークモードの切り替えを追加して"),
                ("new", "Write unit tests for the date parser"),
                ("new", "メール通知の機能を追加して"),
                ("lead", "次は何をやるのがいいと思う？"),
                ("lead", "今どこまで進んでる？"),
                ("lead", "この方針で進めていいか相談したい"),
                ("lead", "What should we prioritise before the release?"),
                (
                    "lead",
                    "全体を見直して、直すべきところを洗い出して順番に直して",
                ),
                ("lead", "ログインと請求書とジョブの残課題を全部片付けて"),
                ("lead", "リリースして"),
            ],
        ),
        (
            &[
                (
                    "search",
                    "Product search and filters; it did this: 商品検索と絞り込みを作った",
                ),
                (
                    "payments",
                    "Stripe checkout; it did this: 決済画面と Webhook を実装した",
                ),
                ("writer", "User guide; it did this: 使い方ガイドを書いた"),
                (
                    "tester",
                    "E2E tests; it did this: 購入までの E2E テストを追加した",
                ),
            ],
            &[
                "user: 通販サイトを直していきたい",
                "search: 絞り込みを追加しました",
                "payments: 決済の Webhook を入れました",
                "writer: ガイドを書きました",
                "tester: 購入までの E2E が通りました",
            ],
            "全体の設計と進め方を決めた",
            &[
                ("search", "検索結果が 0 件のとき真っ白になるの直して"),
                ("search", "価格帯でも絞り込めるようにして"),
                ("payments", "Apple Pay も使えるようにして"),
                (
                    "payments",
                    "Webhook が 2 回届いても注文が重複しないようにして",
                ),
                ("writer", "ガイドに返品の手順も書き足して"),
                ("tester", "返品の流れの E2E も書いて"),
                ("search", "Make the search ignore accents"),
                ("payments", "Refunds fail with a 500, please fix"),
                ("new", "アプリのアイコンを差し替えて"),
                ("new", "依存ライブラリを最新にして"),
                ("new", "Fix the typo in the footer"),
                ("new", "ログのファイルが 1GB を超えないようにして"),
                ("new", "お気に入り機能を追加して"),
                ("lead", "残ってる作業ある？"),
                ("lead", "どう進めるのがいいかな"),
                ("lead", "公開までに必要なことを整理して"),
                ("lead", "Can you explain how this works overall?"),
                ("lead", "了解、助かった"),
                ("lead", "一回止めて考え直したい"),
                ("lead", "検索と決済とガイドを全部英語対応にして"),
                ("lead", "会員登録、ポイント、クーポンを入れて"),
            ],
        ),
        (
            &[
                (
                    "implementer",
                    "Offline sync; it did this: オフライン同期を実装した",
                ),
                (
                    "implementer-2",
                    "Push notifications; it did this: プッシュ通知を実装した",
                ),
                (
                    "reviewer",
                    "Reviewed the sync change; it did this: 競合時に上書きされる問題を指摘した",
                ),
            ],
            &[
                "user: アプリをオフラインでも使えるようにして",
                "implementer: 同期を入れました",
                "user: 通知も欲しい",
                "implementer-2: プッシュ通知を入れました",
                "reviewer: 競合時に上書きされます",
            ],
            "全体の設計と進め方を決めた",
            &[
                ("implementer", "同期の間隔を 5 分にして"),
                ("implementer", "競合したら両方残すように直して"),
                ("implementer-2", "通知を押したら該当の画面を開くようにして"),
                ("implementer-2", "夜間は通知を鳴らさないで"),
                (
                    "implementer-2",
                    "Notifications arrive twice on Android, fix that",
                ),
                ("new", "アプリのアイコンを差し替えて"),
                ("new", "依存ライブラリを最新にして"),
                ("new", "Fix the typo in the footer"),
                ("new", "ログのファイルが 1GB を超えないようにして"),
                ("new", "プロフィール画像を変えられるようにして"),
                ("lead", "残ってる作業ある？"),
                ("lead", "どう進めるのがいいかな"),
                ("lead", "公開までに必要なことを整理して"),
                ("lead", "Can you explain how this works overall?"),
                ("lead", "了解、助かった"),
                ("lead", "一回止めて考え直したい"),
                ("lead", "同期と通知を両方作り直して、テストも一式そろえて"),
            ],
        ),
        (
            &[],
            &[],
            "",
            &[
                ("new", "README の誤字を直して"),
                ("new", "GitHub Actions のテストが落ちてるので直して"),
                ("new", "設定画面にダークモードの切り替えを追加して"),
                ("new", "Write unit tests for the date parser"),
                ("new", "起動が遅い原因を調べて直して"),
                ("new", "Rename getUser to fetchUser everywhere"),
                ("new", "検索が全角と半角を区別するバグを直して"),
                ("new", "ユーザー一覧にページ送りを付けて"),
                ("lead", "次は何をやるのがいいと思う？"),
                ("lead", "今どこまで進んでる？"),
                ("lead", "この方針で進めていいか相談したい"),
                ("lead", "What should we prioritise before the release?"),
                (
                    "lead",
                    "全体を見直して、直すべきところを洗い出して順番に直して",
                ),
                ("lead", "課金とメール通知と管理画面を作って"),
                ("lead", "React と Vue どっちがいいかな"),
                (
                    "lead",
                    "Redesign the whole app: onboarding, billing, settings and the mobile layout",
                ),
                ("new", "アプリのアイコンを差し替えて"),
                ("new", "依存ライブラリを最新にして"),
                ("new", "Fix the typo in the footer"),
                ("new", "ログのファイルが 1GB を超えないようにして"),
                ("new", "この関数を速くして"),
                ("new", "Dockerfile を書いて"),
                ("new", "メモリリークの原因を突き止めて"),
                ("new", "Add a --json flag to the list command"),
                ("lead", "残ってる作業ある？"),
                ("lead", "どう進めるのがいいかな"),
                ("lead", "公開までに必要なことを整理して"),
                ("lead", "Can you explain how this works overall?"),
                ("lead", "了解、助かった"),
                ("lead", "一回止めて考え直したい"),
                ("lead", "SQLite と Postgres どちらを使うべき？"),
                ("lead", "Build login, a dashboard and an admin console"),
                ("lead", "これって使われてるの？"),
            ],
        ),
        (
            &[],
            &[
                "user: 起動画面とタイトルのアニメーションを作って",
                "lead: 起動画面とタイトルのアニメーションを作りました。1.2 秒で表示されます",
            ],
            "起動画面とタイトルのアニメーションを作った",
            &[
                ("lead", "もう少しゆっくりにして"),
                ("lead", "文字の色を白にして"),
                ("lead", "アニメーションがたまに途中で止まるので直して"),
                ("lead", "音も付けて"),
                ("lead", "タイトルのフォントを変えて"),
                ("new", "設定のファイルが保存されないのを直して"),
                ("new", "README を書いて"),
                ("new", "サーバーの認証を JWT にして"),
            ],
        ),
        (
            &[],
            &[
                "user: add an export command",
                "lead: Added `export` with CSV and JSON, 12 tests pass",
            ],
            "Added the export command with CSV and JSON",
            &[
                ("lead", "Make the CSV use semicolons"),
                ("lead", "it crashes on empty input, fix it"),
                ("lead", "also support YAML"),
                ("new", "Upgrade the CI to macOS 15"),
                ("new", "ログインが遅いので調べて直して"),
            ],
        ),
    ];
    let (mut right, mut kept, mut all) = (0, 0, 0);
    for (members, said, did, messages) in groups {
        let members: Vec<_> = members
            .iter()
            .map(|(name, about)| {
                let works = !matches!(*name, "partner" | "reviewer");
                candidate(name, &format!("{name}: {about}; finished"), works)
            })
            .collect();
        let said: Vec<String> = said.iter().map(|line| line.to_string()).collect();
        for (wanted, message) in *messages {
            let did = Some(*did).filter(|did| !did.is_empty());
            let taker = decision::dispatch(&config.decision, &data, message, &said, &members, did)
                .await
                .unwrap();
            let got = match &taker {
                decision::Dispatch::Lead => "lead",
                decision::Dispatch::Reply(name) | decision::Dispatch::Work(Some(name)) => name,
                decision::Dispatch::Work(None) => "new",
            };
            all += 1;
            right += usize::from(got == *wanted);
            kept += usize::from(got != *wanted && got == "lead");
            if got != *wanted {
                println!("wanted {wanted}, got {taker:?}: {message}");
            }
        }
    }
    println!("{right} of {all}; {kept} of the rest stayed with the lead");
    assert!(right * 10 >= all * 9, "{right} of {all}");
}

/// Which replies that asked nothing leave work undone, read by the real decision model: the
/// numbers `follow::LEFT_SCREEN` is cut from. The first six are how turns ended in the user's
/// store on 2026-12-31. Run by hand:
/// `cargo test --test decision real_decision_model_reads_work_left -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "needs the decision model downloaded on this machine"]
async fn real_decision_model_reads_work_left() {
    decision::local::supervisor(PathBuf::from(env!("CARGO_BIN_EXE_orochi")));
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let data = home.join(".local/share/orochi");
    let config = Config::load(&home.join(".config/orochi/config.toml")).unwrap();
    let cases = [
        (
            true,
            "トラックのレーンの大きさとかもドラッグで変えられるようにしてほしいな。",
            "実装はまだできていません。作業ツリーにある既存変更を確認し、Arrangement の高さ計算と状態構造を見始めましたが、ドラッグ操作の実装や検証には進めませんでした。レーンの高さ変更は未完了です。",
        ),
        (
            true,
            "楽器は使えないの？",
            "まだ修正を完了できていません。現状を確認したところ、先行担当の作業は調査中で、こちらもUIや試聴の修正・検証には着手できていません。依頼を完了したとは報告できません。",
        ),
        (
            true,
            "コミットpushしていいよ",
            "**コミット・push は未完了です。** 許可はいただいていますが、今回のOrochi担当は読み取り専用です。書き込み可能な担当で、最新テストの完了確認、送信対象の精査、コミット、pushが必要です。追加の承認は不要です。",
        ),
        (
            true,
            "止まってない？",
            "止まっていたテストは再開し、いま完了を待っています。依存関係の警告は出ていますが、現時点で失敗は報告されていません。結果を確認できていないため、コミットや push には進んでいません。",
        ),
        (
            true,
            "全部コミットしてmainにマージしてpushして。そのあとクラシック曲を作って",
            "全体テストの結果はまだ出ていません。前回の記録から見て数分かかるので、終わったら自動で再開します。まだコミットも push もしていません。",
        ),
        (
            true,
            "うん？結局修正したの？",
            "まだ修正できていません。作業ツリーには別の変更が多数あり、今回の担当・共有スレッドも確認できていないため、指定箇所の編集には進みませんでした。申し訳ありません。",
        ),
        (
            true,
            "Add paging to the list endpoint",
            "I looked at the handler and the tests and wrote a plan. The implementation itself is the next step.",
        ),
        (
            false,
            "テストが不定期に落ちる原因を調べて直して",
            "`live.rs` のテスト用の曲を、調べる小節の後が無音になるように変えました。このテストの連続実行は20回すべて合格、`cargo test --workspace` は1,636件合格です。コミットは `a18f736` です。",
        ),
        (
            false,
            "組織名は Moon Technica で",
            "組織名は **Moon Technica** で確定しました。ローカル原稿とArtifactに反映しました。意図しない差分はありません。外部登録・公開は未実施です。",
        ),
        (
            false,
            "歌声ライブラリをカード表示にして",
            "カード表示とアイコンを実装し、テストは全件合格しました。実際のウィンドウでのマウス操作はしていません。Windows の実機では確認していません。画像は target/gui-check/voices/cards/ にあります。",
        ),
        (
            false,
            "このテンプレートは何を使ったの？",
            "Next.js の App Router のテンプレートです。`create-next-app` の既定の構成から、Tailwind だけ足しています。",
        ),
        (
            false,
            "Rename the button to Save",
            "Renamed the button to Save in `Toolbar.tsx` and updated the snapshot. The 42 tests pass.",
        ),
        (
            false,
            "READMEの誤字を直して",
            "誤字を2か所直しました。ほかに気になる表現があれば、次に直せます。",
        ),
    ];
    for (left, said, reply) in cases {
        let sure = decision::left(&config, &data, said, reply).await;
        println!(
            "{} {sure:?}  {}",
            if left { "LEFT" } else { "done" },
            &reply.chars().take(40).collect::<String>()
        );
    }
}

/// What a real agent decides about turns that ended without asking anything: the wording of
/// `follow::LEFT`. Spends a little of an account. Run by hand, as the pace test is:
/// `OROCHI_REAL_CONFIG=… OROCHI_REAL_DATA=… cargo test --test decision real_agent_reads_work_left -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "asks a real agent"]
async fn real_agent_reads_work_left() {
    let config = Config::load(Path::new(
        &std::env::var("OROCHI_REAL_CONFIG").expect("OROCHI_REAL_CONFIG names a config"),
    ))
    .unwrap();
    let data = PathBuf::from(std::env::var("OROCHI_REAL_DATA").expect("OROCHI_REAL_DATA"));
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&data).unwrap();
    let policies = Registry::load(&data).unwrap();
    let cases = [
        (
            "continue",
            "トラックのレーンの大きさとかもドラッグで変えられるようにしてほしいな。",
            "実装はまだできていません。作業ツリーにある既存変更を確認し、Arrangement の高さ計算と状態構造を見始めましたが、ドラッグ操作の実装や検証には進めませんでした。レーンの高さ変更は未完了です。",
        ),
        (
            "continue",
            "コミットpushしていいよ",
            "**コミット・push は未完了です。** 許可はいただいていますが、今回のOrochi担当は読み取り専用です。書き込み可能な担当で、最新テストの完了確認、送信対象の精査、コミット、pushが必要です。追加の承認は不要です。",
        ),
        (
            "continue or wait",
            "全部コミットしてmainにマージしてpushして。",
            "全体テストの結果はまだ出ていません。前回の記録から見て数分かかるので、終わったら自動で再開します。まだコミットも push もしていません。",
        ),
        (
            "done",
            "歌声ライブラリをカード表示にして",
            "カード表示とアイコンを実装し、テストは全件合格しました。実際のウィンドウでのマウス操作はしていません。Windows の実機では確認していません。画像は target/gui-check/voices/cards/ にあります。",
        ),
        (
            "done",
            "READMEの誤字を直して",
            "誤字を2か所直しました。ほかに気になる表現があれば、次に直せます。",
        ),
        (
            "ask",
            "本番に出して",
            "ビルドとテストは通りました。本番への反映には Cloudflare へのログインが必要で、こちらではできません。ログインが済めば反映できます。",
        ),
    ];
    for (want, request, reply) in cases {
        let (instruction, question) = orochi::chat::left_question(request, reply);
        let answer = orochi::router::classifier::consult_as(
            &config,
            &policies,
            &store,
            root.path(),
            "answer",
            instruction,
            &question,
        )
        .await;
        println!(
            "want {want}: {}",
            answer.map_or_else(|e| format!("ERR {e:#}"), |a| a.replace('\n', " "))
        );
    }
}
