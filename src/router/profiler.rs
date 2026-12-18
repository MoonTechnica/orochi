use crate::{
    context::{changed_files, git},
    types::{Complexity, TaskDescriptor},
};
use std::{collections::BTreeMap, path::Path};

/// Smallest scope a complexity implies, with no candidate files to go on.
pub fn scope_floor(complexity: Complexity) -> usize {
    match complexity {
        Complexity::Simple => 1,
        Complexity::Normal => 4,
        Complexity::Complex => 12,
        Complexity::Extreme => 30,
    }
}

/// Whether the opening asks for software to be built. A verb governing a noun a few words
/// later, rather than a list of exact phrasings: an allowlist of pairs like "create a web"
/// read "Create a ToDo web application" as a request for documentation, because the only
/// word of it that matched anything was the "README" further along the line (2026-09-22).
/// Whichever kind of noun the verb reaches first decides, so "write a README for the web app"
/// is still a request for a README.
fn builds(opening: &str) -> bool {
    const VERBS: &[&str] = &[
        "build",
        "create",
        "implement",
        "write",
        "make",
        "develop",
        "scaffold",
        "add",
        "port",
    ];
    const SOFTWARE: &[&str] = &[
        "app",
        "apps",
        "application",
        "web",
        "website",
        "site",
        "service",
        "api",
        "cli",
        "tool",
        "page",
        "component",
        "feature",
        "server",
        "dashboard",
        "game",
        "bot",
        "extension",
        "endpoint",
        "library",
        "script",
    ];
    // The deliverables a request can ask for *about* software rather than as software.
    const ABOUT: &[&str] = &[
        "readme",
        "doc",
        "docs",
        "documentation",
        "guide",
        "changelog",
        "comment",
        "comments",
        "test",
        "tests",
        "review",
        "summary",
        "report",
    ];
    const REACH: usize = 5;
    let words: Vec<&str> = opening
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let is = |set: &[&str], word: &str| set.contains(&word);
    for (at, word) in words.iter().enumerate() {
        if !is(VERBS, word) {
            continue;
        }
        for next in words.iter().skip(at + 1).take(REACH) {
            if is(ABOUT, next) {
                break;
            }
            if is(SOFTWARE, next) {
                return true;
            }
        }
    }
    false
}

pub fn profile(task: &str, root: &Path) -> TaskDescriptor {
    let lower = task.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    // Supporting deliverables (for example "also write a README and run tests")
    // must not turn an implementation request into a cheap documentation task.
    // Use the opening request for these narrower categories and conservatively
    // retain implementation when it also explicitly asks to build software.
    let opening = lower
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let opening_has = |words: &[&str]| words.iter().any(|w| opening.contains(w));
    // A verb that can only mean software, at the head of the request, settles it on its own:
    // "Implement is_balanced in src/lib.rs. Add unit tests." is not a request for tests.
    // "write", "create" and "make" are not in that set -- they head a request for a README
    // just as readily -- so they go through `builds`, which looks at what they govern.
    let leads = ["build ", "implement ", "develop ", "scaffold ", "port "]
        .iter()
        .any(|v| opening.trim_start().starts_with(v));
    let builds_software = leads
        || builds(opening)
        || opening_has(&["機能を実装", "機能を追加"])
        || (opening_has(&["アプリ", "ウェブ", "サイト", "ツール"])
            && opening_has(&["実装", "作成", "作って", "つくって", "開発"]));
    // Asking for the agents themselves to work together is a request for more than one seat.
    let together = has(&[
        "会話",
        "話し合",
        "ディスカッション",
        "議論",
        "相談",
        "協力",
        "雑談",
        "ブレスト",
        "座談",
        "discussion",
        "discuss",
        "brainstorm",
        "talk to each other",
        "talk with each other",
        "collaborate",
        "debate",
    ]);
    let collaborative = has(&[
        "エージェント同士",
        "エージェントどうし",
        "エージェント間",
        "agent to agent",
        "agents talk",
        "between agents",
        "with another agent",
    ]) || (has(&[
        "エージェント",
        "agent",
        "モデル",
        "みんな",
        "皆で",
        "全員",
        "チームで",
        "メンバー",
        "everyone",
        "all of you",
        "as a team",
        "the team",
    ]) && together);
    // Talking it through is the whole request when nothing is asked to be built.
    let builds = has(&[
        "実装",
        "修正",
        "直し",
        "作っ",
        "書いて",
        "リファクタ",
        "移行",
        "追加",
        "implement",
        "fix",
        "build",
        "write",
        "refactor",
        "migrate",
        "add ",
    ]);
    let task_type = if collaborative && !builds {
        "discussion"
    } else if has(&["migration", "migrate", "移行"]) {
        "migration"
    } else if has(&["architecture", "アーキテクチャ", "設計変更"]) {
        "architecture"
    } else if has(&["refactor", "リファクタ"]) {
        "refactor"
    } else if !builds_software && has(&["review", "レビュー"]) {
        "review"
    } else if has(&["bug", "fix", "不具合", "バグ", "修正"]) {
        "bug_fix"
    } else if !builds_software
        && opening_has(&[
            "readme",
            "documentation",
            "document",
            "report",
            "ドキュメント",
            "説明文",
            "レポート",
            "報告書",
            "資料",
            "記事",
            "文章",
        ])
    {
        "documentation"
    } else if !builds_software && opening_has(&["test", "テスト"]) {
        "test"
    } else if !builds_software && has(&["investigate", "research", "調査", "原因"]) {
        "investigation"
    } else if !builds_software
        && opening_has(&[
            "analyze", "analysis", "compare", "分析", "比較", "評価", "検討",
        ])
    {
        "analysis"
    } else if !builds_software
        && opening_has(&[
            "plan ", "planning", "strategy", "計画", "企画", "立案", "戦略",
        ])
    {
        "planning"
    } else if !builds_software
        && opening_has(&["story", "poem", "fiction", "物語", "小説", "詩", "創作"])
    {
        "creative"
    } else if !builds_software && opening_has(&["typo", "rename", "誤字", "名称変更"]) {
        // The opening, and only when nothing is being built: a request to build an app that
        // mentions renaming a task in passing is not a rename (2026-09-22).
        "small_edit"
    } else {
        "implementation"
    };
    let files: Vec<String> = if let Some(value) = git(
        root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    ) {
        value
            .split('\0')
            .filter(|s| !s.is_empty())
            .take(20_000)
            .map(String::from)
            .collect()
    } else {
        walkdir::WalkDir::new(root)
            .follow_links(false)
            .max_depth(12)
            .into_iter()
            .filter_entry(|e| {
                !e.file_type().is_dir()
                    || !matches!(
                        e.file_name().to_str(),
                        Some(
                            ".git"
                                | "node_modules"
                                | "target"
                                | "vendor"
                                | "dist"
                                | ".venv"
                                | ".orochi"
                        )
                    )
            })
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
            .take(20_000)
            .filter_map(|e| {
                e.path()
                    .strip_prefix(root)
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .collect()
    };
    let mut counts = BTreeMap::<&str, usize>::new();
    for file in &files {
        let language = match Path::new(file).extension().and_then(|x| x.to_str()) {
            Some("rs") => "rust",
            Some("ts" | "tsx") => "typescript",
            Some("js" | "jsx" | "mjs") => "javascript",
            Some("py") => "python",
            Some("go") => "go",
            Some("rb") => "ruby",
            Some("java" | "kt") => "jvm",
            Some("swift") => "swift",
            Some("lua" | "luau") => "lua",
            Some("c" | "h" | "cc" | "cpp" | "hpp") => "c",
            Some("cs") => "csharp",
            Some("php") => "php",
            Some("dart") => "dart",
            _ => continue,
        };
        *counts.entry(language).or_default() += 1;
    }
    let language = counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(l, _)| l)
        .unwrap_or("unknown")
        .to_string();
    let package: serde_json::Value = std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let framework = ["next", "react", "vue", "svelte", "express"]
        .iter()
        .find(|name| {
            package["dependencies"][**name].is_object()
                || package["dependencies"][**name].is_string()
                || package["devDependencies"][**name].is_string()
        })
        .map(|s| s.to_string());
    let mut candidates: Vec<String> = files
        .iter()
        .filter(|f| {
            lower.contains(&f.to_lowercase())
                || Path::new(f)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.len() > 4 && lower.contains(&n.to_lowercase()))
        })
        .cloned()
        .collect();
    candidates.extend(changed_files(root));
    candidates.sort();
    candidates.dedup();
    candidates.truncate(30);
    let cross_cutting = matches!(task_type, "architecture" | "migration")
        || has(&["across the", "全体", "全面", "刷新"]);
    let long_horizon = lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| word == "entire")
        || has(&["end-to-end", "from scratch", "全面", "新規構築", "大規模"])
        || task.chars().count() > 3000;
    let simple =
        matches!(task_type, "small_edit" | "documentation") && !cross_cutting && !long_horizon;
    let complexity = if cross_cutting && long_horizon {
        Complexity::Extreme
    } else if cross_cutting || long_horizon || task_type == "refactor" {
        Complexity::Complex
    } else if simple {
        Complexity::Simple
    } else {
        Complexity::Normal
    };
    let scope = candidates.len().max(scope_floor(complexity));
    let tests_available = root.join("Cargo.toml").exists()
        || root.join("go.mod").exists()
        || package["scripts"]["test"].is_string()
        || files
            .iter()
            .any(|f| f.contains("test_") || f.contains(".test.") || f.contains("/tests/"));
    TaskDescriptor {
        handover: None,
        pace: None,
        effort: None,
        level: None,
        task_type: task_type.into(),
        language,
        framework,
        repo_size: files.len(),
        candidate_files: candidates,
        estimated_scope: scope,
        estimated_context: (scope as u64 * 1500).min(120_000) + task.len() as u64 / 3,
        complexity,
        requires_architecture_change: cross_cutting
            && matches!(
                task_type,
                "implementation"
                    | "architecture"
                    | "migration"
                    | "refactor"
                    | "bug_fix"
                    | "test"
                    | "small_edit"
            ),
        requires_browser: has(&[
            "browser",
            "ブラウザ",
            "playwright",
            "screenshot",
            "スクリーンショット",
        ]),
        requires_simulator: has(&[
            "simulator",
            "シミュレータ",
            "シミュレーター",
            "xcrun simctl",
        ]),
        requires_web: has(&["web search", "search the web", "ウェブ検索", "ネットで調べ"]),
        requires_image: has(&[
            "generate an image",
            "generate images",
            "create an image",
            "draw an image",
            "画像を生成",
            "画像生成",
            "イラストを作",
            "画像を作",
            "図を生成",
        ]),
        collaborative,
        seats: seats_asked_for(task),
        tests_available,
        ambiguity: if task.chars().count() < 12 {
            0.9
        } else if task.chars().count() < 40 {
            0.55
        } else {
            0.2
        },
        long_horizon,
        preferred: None,
        suited: None,
        avoided: None,
    }
}

/// How many agents the user asked for ("5人くらいのエージェントで…", "with 3 agents").
fn seats_asked_for(task: &str) -> Option<usize> {
    let chars: Vec<char> = task.chars().collect();
    let mut found = None;
    for (index, c) in chars.iter().enumerate() {
        if !c.is_ascii_digit()
            || chars
                .get(index.wrapping_sub(1))
                .is_some_and(char::is_ascii_digit)
        {
            continue;
        }
        let digits: String = chars[index..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let rest: String = chars[index + digits.len()..].iter().take(12).collect();
        let counts = ["人", "体", "名", "つ", "個"]
            .iter()
            .any(|unit| rest.starts_with(unit))
            || rest.trim_start().starts_with("agent");
        if counts && let Ok(count) = digits.parse::<usize>() {
            found = Some(found.map_or(count, |seen: usize| seen.max(count)));
        }
    }
    found
}
