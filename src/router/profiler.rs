use crate::{
    context::{changed_files, git},
    types::{Complexity, TaskDescriptor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Smallest scope a complexity implies, with no candidate files to go on.
pub fn scope_floor(complexity: Complexity) -> usize {
    match complexity {
        Complexity::Simple => 1,
        Complexity::Normal => 4,
        Complexity::Complex => 12,
        Complexity::Extreme => 30,
    }
}

/// Find the deliverable governed by an English action. Words before the head
/// noun can describe another component (for example, "server integration tests").
fn english_deliverable(request: &str) -> Option<&'static str> {
    let mut supporting = None;
    for clause in request
        .split([';', '!', '?', '\n'])
        .flat_map(|sentence| sentence.split(". "))
        .flat_map(|sentence| sentence.split(", "))
        .flat_map(|sentence| sentence.split(" and "))
        .flat_map(|sentence| sentence.split(" then "))
    {
        let words: Vec<_> = clause.split_whitespace().collect();
        let Some(at) = words.iter().position(|word| {
            matches!(
                *word,
                "build"
                    | "create"
                    | "implement"
                    | "write"
                    | "make"
                    | "develop"
                    | "scaffold"
                    | "add"
                    | "port"
                    | "update"
                    | "fix"
                    | "revise"
                    | "modify"
                    | "repair"
                    | "edit"
                    | "correct"
                    | "rename"
                    | "replace"
                    | "change"
                    | "adjust"
            )
        }) else {
            continue;
        };
        let prefix = &words[..at];
        let staffing_prefix = prefix
            .iter()
            .any(|word| matches!(*word, "team" | "agents" | "developers" | "engineers"))
            && prefix
                .iter()
                .any(|word| matches!(*word, "use" | "work" | "assemble" | "with"));
        if prefix.iter().any(|word| {
            matches!(
                *word,
                "not" | "don't" | "never" | "without" | "avoid" | "no"
            ) || *word == "to" && !staffing_prefix
        }) {
            continue;
        }
        let object: Vec<_> = words[at + 1..]
            .iter()
            .skip_while(|word| matches!(**word, "only" | "just"))
            .take_while(|word| {
                !matches!(
                    **word,
                    "for"
                        | "of"
                        | "with"
                        | "using"
                        | "in"
                        | "to"
                        | "about"
                        | "across"
                        | "from"
                        | "only"
                        | "alone"
                        | "without"
                        | "so"
                        | "after"
                        | "before"
                )
            })
            .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/'))
            .collect();
        let kind = if object
            .iter()
            .rev()
            .take(2)
            .any(|word| matches!(*word, "test" | "tests" | "specs") || test_path(word))
        {
            Some("test")
        } else if object.iter().rev().take(2).any(|word| {
            matches!(
                *word,
                "readme"
                    | "docs"
                    | "documentation"
                    | "guide"
                    | "manual"
                    | "manuals"
                    | "runbook"
                    | "runbooks"
                    | "procedure"
                    | "procedures"
                    | "specification"
                    | "specifications"
                    | "instructions"
                    | "changelog"
                    | "report"
                    | "summary"
            ) || documentation_path(word)
        }) {
            Some("documentation")
        } else {
            None
        };
        if let Some(kind) = kind {
            supporting = supporting.or(Some(kind));
        } else if object
            .iter()
            .rev()
            .take(2)
            .any(|word| matches!(*word, "label" | "caption" | "wording" | "typo" | "copy"))
            && matches!(
                words[at],
                "edit" | "correct" | "rename" | "replace" | "change" | "adjust" | "update" | "fix"
            )
        {
            supporting = supporting.or(Some("small_edit"));
        } else if matches!(
            words[at],
            "build" | "implement" | "develop" | "scaffold" | "port"
        ) || object.iter().any(|word| {
            matches!(
                *word,
                "app"
                    | "apps"
                    | "application"
                    | "web"
                    | "website"
                    | "site"
                    | "service"
                    | "api"
                    | "cli"
                    | "tool"
                    | "page"
                    | "component"
                    | "feature"
                    | "server"
                    | "dashboard"
                    | "game"
                    | "bot"
                    | "extension"
                    | "endpoint"
                    | "library"
                    | "script"
                    | "module"
                    | "button"
                    | "screen"
            )
        }) && matches!(
            words[at],
            "create" | "write" | "make" | "add" | "change" | "update" | "modify"
        ) {
            return Some("implementation");
        } else if matches!(words[at], "fix" | "repair")
            && !object.is_empty()
            && !object.iter().any(|word| TYPO_TERMS.contains(word))
        {
            return Some("bug_fix");
        }
    }
    supporting
}

fn test_path(text: &str) -> bool {
    (text.contains('/')
        && text
            .split('/')
            .any(|part| matches!(part, "tests" | "test" | "__tests__")))
        || [".test.", ".spec.", "_test.", "_spec."]
            .iter()
            .any(|marker| text.contains(marker))
}

fn documentation_path(text: &str) -> bool {
    [".md", ".mdx", ".rst", ".adoc"]
        .iter()
        .any(|ext| text.ends_with(ext))
}

const TYPO_TERMS: &[&str] = &["typo", "誤字", "脱字", "誤植", "誤記", "表記ゆれ"];

/// In Japanese the object precedes its verb. A correction can target software,
/// documentation or a test. Keep looking for software work after a supporting deliverable.
fn japanese_deliverable(request: &str) -> Option<&'static str> {
    let mut supporting = None;
    let mut boundaries = BTreeSet::new();
    for verb in ["直し", "修正し", "開発し", "実装し", "変更し"] {
        for (at, _) in request.match_indices(verb) {
            let rest = &request[at + verb.len()..];
            let target = rest.strip_prefix('て').unwrap_or(rest).trim_start();
            if [
                "テスト",
                "単体テスト",
                "回帰テスト",
                "試験",
                "仕様書",
                "readme",
            ]
            .iter()
            .any(|noun| target.starts_with(noun))
            {
                boundaries.insert(request.len() - target.len());
            }
        }
    }
    let mut start = 0;
    for clause in boundaries
        .into_iter()
        .chain([request.len()])
        .map(|end| {
            let segment = &request[start..end];
            start = end;
            segment
        })
        .flat_map(|segment| {
            segment
                .split(['。', '\n', ';', '；', '！', '？'])
                .flat_map(|sentence| sentence.split_inclusive("してください"))
                .flat_map(|sentence| sentence.split("、その後"))
                .flat_map(|sentence| sentence.split("してから"))
                .flat_map(|sentence| sentence.split("したうえで"))
                .flat_map(|sentence| sentence.split("した上で"))
                .flat_map(|sentence| sentence.split("し、"))
                .flat_map(|sentence| sentence.split("て、"))
        })
    {
        let Some((object, action)) = clause
            .rsplit_once('を')
            .or_else(|| clause.rsplit_once('も'))
        else {
            continue;
        };
        let object = ["前に", "を対象に"].iter().fold(object, |text, marker| {
            text.rsplit_once(marker)
                .map_or(text, |(_, deliverable)| deliverable)
        });
        let action = action.trim_start();
        // The number of people doing the work can come between the object and verb.
        let after_count = action.trim_start_matches(|c: char| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    '０'
                        ..='９'
                            | '一'
                            | '二'
                            | '三'
                            | '四'
                            | '五'
                            | '六'
                            | '七'
                            | '八'
                            | '九'
                            | '十'
                )
        });
        let action = if after_count.len() < action.len() {
            after_count
                .strip_prefix(['人', '名'])
                .and_then(|tail| {
                    let tail = tail.trim_start();
                    tail.strip_prefix("の開発チームで")
                        .or_else(|| tail.strip_prefix("のチームで"))
                        .or_else(|| tail.strip_prefix('で'))
                })
                .unwrap_or(action)
                .trim_start_matches(['、', ' '])
        } else {
            action
        };
        let action = [
            "並行して",
            "並列で",
            "分担して",
            "独立に",
            "独立して",
            "まとめて",
            "並行",
        ]
        .iter()
        .find_map(|prefix| action.strip_prefix(prefix))
        .unwrap_or(action)
        .trim_start();
        let (object, action) = if action.starts_with("お願い") {
            object
                .trim_end()
                .rsplit_once('の')
                .filter(|(_, verb)| {
                    matches!(
                        *verb,
                        "修正" | "更新" | "追加" | "作成" | "実装" | "改訂" | "変更" | "編集"
                    )
                })
                .unwrap_or((object, action))
        } else {
            (object, action)
        };
        if object.trim_end().ends_with("実装") && action.starts_with("お願い") {
            return Some("implementation");
        }
        let Some(verb) = [
            "実装",
            "追加",
            "新設",
            "作成",
            "構築",
            "作っ",
            "つくっ",
            "書い",
            "開発",
            "組み込",
            "完成",
            "更新",
            "修正",
            "改訂",
            "編集",
            "変更",
            "差し替え",
            "直し",
            "直す",
        ]
        .iter()
        .find(|verb| action.starts_with(**verb)) else {
            continue;
        };
        let ending = action[verb.len()..].trim_start();
        if ending.starts_with(['の', 'は', '案', '方', '計', '例', '状', '済'])
            || [
                "しない",
                "しません",
                "せず",
                "せぬ",
                "不要",
                "必要はありませ",
                "しなくて",
            ]
            .iter()
            .any(|neg| ending.contains(neg))
        {
            continue;
        }

        let has_software_object = object.split(['、', ',', 'と', '・']).any(|item| {
            [
                "アプリ",
                "サイト",
                "サービス",
                "サーバー",
                "ツール",
                "システム",
                "ゲーム",
                "ステージ",
                "コマンド",
                "機能",
                "ボタン",
                "画面",
                "コンポーネント",
                "api",
                "cli",
                "ui",
                "ページ",
                "入力",
                "操作",
                "ダッシュボード",
                "モデル",
                "モジュール",
                "エンドポイント",
                "モード",
                "スクリプト",
                "ライブラリ",
                "ルール",
                "処理",
                "オプション",
                "機構",
            ]
            .iter()
            .any(|noun| item.trim_end().ends_with(noun))
        });
        let supporting_deliverable = |item: &str| {
            let item = item.trim().trim_matches('`');
            let item = item.strip_suffix("の誤記").unwrap_or(item);
            let item = ["だけ", "のみ", "も"]
                .iter()
                .find_map(|suffix| item.strip_suffix(suffix))
                .unwrap_or(item);
            if test_path(item)
                || ["テスト", "テストコード", "検証", "試験", "テストファイル"]
                    .iter()
                    .any(|noun| item.ends_with(noun))
            {
                return Some("test");
            }
            if item.ends_with("計画") {
                return Some("planning");
            }
            (documentation_path(item)
                || [
                    "ドキュメント",
                    "説明",
                    "手順",
                    "手順書",
                    "マニュアル",
                    "手引き",
                    "仕様書",
                    "readme",
                    "readme.md",
                    "サンプル文",
                    "レビュー",
                    "記事",
                    "資料",
                    "ケース",
                    "設計書",
                    "チェックリスト",
                    "レポート",
                    "ガイド",
                    "報告書",
                ]
                .iter()
                .any(|noun| item.ends_with(noun)))
            .then_some("documentation")
        };
        let explicit_list = object
            .rsplit_once(['と', '・'])
            .is_some_and(|(earlier, last)| {
                !earlier.trim().is_empty()
                    && [
                        "テスト",
                        "単体テスト",
                        "結合テスト",
                        "回帰テスト",
                        "ドキュメント",
                        "仕様書",
                    ]
                    .iter()
                    .any(|term| last.trim() == *term)
                    && has_software_object
            });
        let mut kinds = object.split(['、', ',', '・']).map(supporting_deliverable);
        let target = object.trim_end_matches(['`', ' ']);
        if ["ラベル", "表記", "キャプション", "ボタン文言", "文言"]
            .iter()
            .any(|noun| target.ends_with(noun))
            && matches!(
                *verb,
                "修正" | "直し" | "直す" | "更新" | "変更" | "差し替え"
            )
        {
            supporting = supporting.or(Some("small_edit"));
            continue;
        }
        if matches!(*verb, "修正" | "直し" | "直す") {
            if !has_software_object {
                let kind = if TYPO_TERMS.iter().any(|term| object.contains(term))
                    && !object.contains("誤記")
                {
                    Some("small_edit")
                } else {
                    kinds.next_back().flatten()
                };
                if let Some(kind) = kind {
                    supporting = supporting.or(Some(kind));
                    continue;
                }
            }
            return Some("bug_fix");
        }
        if (explicit_list || kinds.clone().any(|kind| kind.is_none()))
            && (has_software_object || matches!(*verb, "実装" | "開発" | "完成"))
        {
            return Some("implementation");
        }
        supporting = supporting.or_else(|| kinds.flatten().next());
    }
    supporting
}

/// Ignore examples and command snippets when reading the user's intent.
pub(crate) fn request_prose(request: &str) -> String {
    let mut prose = String::new();
    let mut fence = None;
    for line in request.lines() {
        let line = line.trim();
        if let Some(marker) = ["```", "~~~"]
            .iter()
            .find(|marker| line.starts_with(**marker))
        {
            if fence == Some(*marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(*marker);
            }
            continue;
        }
        let line = line.strip_prefix("- ").unwrap_or(line);
        if fence.is_some()
            || line.starts_with(['>', '＞'])
            || [
                "例:",
                "例：",
                "例文:",
                "例文：",
                "入力例:",
                "入力例：",
                "$ ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
            || [
                "cargo test",
                "cargo check",
                "cargo fmt",
                "cargo clippy",
                "git diff",
                "npm test",
                "npm run ",
                "pnpm test",
                "yarn test",
                "go test",
                "pytest",
            ]
            .iter()
            .any(|command| line.starts_with(command))
        {
            continue;
        }

        let mut rest = line;
        while let Some(at) = rest.find(['「', '『', '“', '"', '`']) {
            prose.push_str(&rest[..at]);
            let quote = rest[at..].chars().next().unwrap();
            let end = match quote {
                '「' => '」',
                '『' => '』',
                '“' => '”',
                quote => quote,
            };
            let after = &rest[at + quote.len_utf8()..];
            let Some((content, tail)) = after.split_once(end) else {
                prose.push(quote);
                rest = after;
                continue;
            };
            let next = tail.trim_start();
            let before = rest[..at].trim_end().to_ascii_lowercase();
            let tool_object = [
                "use only",
                "only use",
                "do not use",
                "don't use",
                "connect to",
            ]
            .iter()
            .any(|ending| before.ends_with(ending))
                && (next.is_empty()
                    || next.starts_with("MCP")
                    || next.starts_with("mcp")
                    || next.starts_with('.'));
            if !content.contains(char::is_whitespace)
                && !content.contains(['を', 'で', '。', '、'])
                && (quote == '`' || next.starts_with(['を', 'に']) || tool_object)
            {
                prose.push_str(content);
            } else {
                prose.push(' ');
            }
            rest = tail;
        }
        prose.push_str(rest);
        prose.push('\n');
    }
    prose
}

fn project_file(file: &str) -> bool {
    !file.split('/').any(|part| {
        matches!(
            part,
            ".agents"
                | ".claude"
                | ".codex"
                | ".orochi"
                | ".venv"
                | "node_modules"
                | "vendor"
                | "ThirdParty"
                | "target"
                | "dist"
        )
    })
}

/// Positive evidence for optional tools only. The actual prompt, including
/// every negative constraint, is always delivered to the executing agent.
pub(crate) fn tool_request(request: &str) -> String {
    let lower = request_prose(&request.to_lowercase());
    let mut words = String::new();
    for sentence in lower
        .split(['。', '\n', ';', '；', '！', '？'])
        .flat_map(|s| s.split(". "))
    {
        for clause in sentence.split("し、") {
            let mut active = clause;
            for boundary in [
                "do not use ",
                "don't use ",
                "without using ",
                "no need for ",
                "avoid using ",
                "do not connect to ",
                "don't connect to ",
                "avoid connecting to ",
            ] {
                if let Some((before, _)) = active.split_once(boundary) {
                    active = before;
                }
            }
            if let Some((_, rest)) = active.split_once("使わず") {
                active = rest;
            }
            if [
                "不要",
                "を使わない",
                "は使わない",
                "禁止",
                "実行しない",
                "はしない",
                "を行わない",
                "に接続しない",
                "につながない",
                "にはつながない",
                "には繋がない",
            ]
            .iter()
            .any(|constraint| active.contains(constraint))
            {
                continue;
            }
            words.push_str(active);
            words.push(' ');
        }
    }
    words
}

pub fn profile(task: &str, root: &Path) -> TaskDescriptor {
    let prose = request_prose(&task.to_lowercase());
    let mut descriptor = describe(task, &prose);
    let has = |words: &[&str]| words.iter().any(|word| prose.contains(word));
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
    let language = project_language(&files);
    let package: serde_json::Value = std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let framework = if language == "lua" && files.iter().any(|f| f == "default.project.json") {
        Some("roblox".to_owned())
    } else {
        ["next", "react", "vue", "svelte", "express"]
            .iter()
            .find(|name| {
                package["dependencies"][**name].is_object()
                    || package["dependencies"][**name].is_string()
                    || package["devDependencies"][**name].is_string()
            })
            .map(|s| s.to_string())
    };
    let mut candidates: Vec<String> = files
        .iter()
        .filter(|f| {
            prose.contains(&f.to_lowercase())
                || Path::new(f)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.len() > 4 && prose.contains(&n.to_lowercase()))
        })
        .cloned()
        .collect();
    // A basename such as README.md often occurs in many subtrees. An
    // unqualified match of the root file counts only once.
    let requested = candidates
        .iter()
        .filter(|f| {
            let path = Path::new(f);
            !f.contains('/')
                || prose.contains(&f.to_lowercase())
                || !path
                    .file_name()
                    .is_some_and(|name| root.join(name).is_file())
        })
        .count();
    // Unrelated dirty files are not automatic assignments. They matter when
    // the request is actually about those edits, such as a diff review.
    if descriptor.task_type == "review"
        || has(&[
            "変更分",
            "差分",
            "未コミット",
            "staged changes",
            "working tree",
            "this diff",
            "pending changes",
            "these changes",
            "my changes",
        ])
    {
        candidates.extend(changed_files(root));
    }
    let tests_available = root.join("Cargo.toml").exists()
        || root.join("go.mod").exists()
        || package["scripts"]["test"].is_string()
        || files.iter().any(|f| {
            project_file(f)
                && (f.contains("test_")
                    || f.contains(".test.")
                    || f.starts_with("tests/")
                    || f.contains("/tests/"))
        });
    descriptor.language = language;
    descriptor.framework = framework;
    descriptor.repo_size = files.len();
    descriptor.tests_available = tests_available;
    set_scope(&mut descriptor, task, candidates, requested);
    descriptor
}

/// Profile an assignment using the files already allocated by the caller.
pub fn profile_assignment(task: &str, paths: &[String], parent: &TaskDescriptor) -> TaskDescriptor {
    let prose = request_prose(&task.to_lowercase());
    let mut descriptor = describe(task, &prose);
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    descriptor.language = if paths.is_empty() {
        parent.language.clone()
    } else {
        project_language(&paths)
    };
    if descriptor.language == parent.language {
        descriptor.framework.clone_from(&parent.framework);
    }
    descriptor.repo_size = parent.repo_size;
    descriptor.tests_available = parent.tests_available;
    descriptor.preferred.clone_from(&parent.preferred);
    descriptor.avoided.clone_from(&parent.avoided);
    let requested = paths.len();
    set_scope(&mut descriptor, task, paths, requested);
    descriptor
}

fn project_language(files: &[String]) -> String {
    let mut counts = BTreeMap::<&str, usize>::new();
    for file in files.iter().filter(|file| project_file(file)) {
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
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(l, _)| l)
        .unwrap_or("unknown")
        .to_string()
}

fn set_scope(
    descriptor: &mut TaskDescriptor,
    task: &str,
    mut candidates: Vec<String>,
    requested: usize,
) {
    candidates.sort();
    candidates.dedup();
    candidates.truncate(30);
    // Dirty files help a diff review but need not increase the size of a specific edit.
    let scope = if matches!(descriptor.complexity, Complexity::Simple) || requested > 0 {
        requested
    } else {
        candidates.len()
    }
    .max(scope_floor(descriptor.complexity));
    descriptor.candidate_files = candidates;
    descriptor.estimated_scope = scope;
    descriptor.estimated_context = (scope as u64 * 1500).min(120_000) + task.len() as u64 / 3;
}

/// Explicit requests to implement in parallel survive references to a test
/// filename or the command used to verify the finished work.
pub(crate) fn parallel_implementation(prose: &str) -> bool {
    [
        "並列実装",
        "並列で実装",
        "並列に実装",
        "並列して実装",
        "並行実装",
        "並行して実装",
        "分担して実装",
        "implement in parallel",
        "parallel implementation",
    ]
    .iter()
    .any(|s| {
        prose.contains(s)
            && !["しない", "せず", "は禁止", "は不要", "の調査", "のレビュー"]
                .iter()
                .any(|end| prose.contains(&format!("{s}{end}")))
    })
}

fn task_intent(lower: &str) -> (&str, bool, Option<usize>) {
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
    let japanese = japanese_deliverable(lower);
    let english = english_deliverable(lower);
    let builds_software = [japanese, english].contains(&Some("implementation"))
        || parallel_implementation(lower) && !read_only_prose(lower);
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
    let seats = seats_asked_for(lower);
    let crew = crew_intent(lower);
    let collaborative = !solo_intent(lower)
        && !status_intent(lower)
        && (crew
            || seats.is_some_and(|n| n >= 2)
            || has(&[
                "エージェント同士",
                "エージェントどうし",
                "エージェント間",
                "agent to agent",
                "agents talk",
                "between agents",
                "with another agent",
            ])
            || (has(&[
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
            ]) && together));
    // Talking it through is the whole request when nothing is asked to be built.
    let builds = builds_software
        || (crew && !together)
        || has(&[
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
    let investigation = has(&["investigate", "research", "調査", "原因", "切り分け"]);
    let investigate_only = opening_has(&["調査して", "調査し、", "切り分け", "investigate "])
        && (!builds
            || has(&[
                "変更しない",
                "変更はしない",
                "修正しない",
                "修正は不要",
                "調査のみ",
                "read-only",
                "do not change",
            ]));
    let task_type = if [japanese, english].contains(&Some("bug_fix")) && !read_only_request(lower) {
        "bug_fix"
    } else if builds_software {
        "implementation"
    } else if let Some(kind @ ("test" | "planning" | "documentation" | "small_edit")) =
        japanese.or(english)
    {
        kind
    } else if collaborative && !builds {
        "discussion"
    } else if !builds_software && has(&["review", "レビュー"]) {
        "review"
    } else if !builds_software && investigate_only {
        "investigation"
    } else if !builds_software && opening_has(TYPO_TERMS) {
        "small_edit"
    } else if has(&["migration", "migrate", "移行"]) {
        "migration"
    } else if has(&["architecture", "アーキテクチャ", "設計変更"]) {
        "architecture"
    } else if has(&["refactor", "リファクタ"]) {
        "refactor"
    } else if has(&["bug", "不具合", "バグ"])
        || lower
            .split_whitespace()
            .filter(|word| !word.starts_with("--"))
            .flat_map(|word| word.split(|c: char| !c.is_ascii_alphabetic()))
            .any(|word| matches!(word, "fix" | "fixes" | "fixing"))
    {
        "bug_fix"
    } else if !builds_software
        && opening_has(&[
            "readme",
            "documentation",
            "document",
            "report",
            "ドキュメント",
            "説明文",
            "設計書",
            "仕様書",
            "レポート",
            "報告書",
            "資料",
            "記事",
            "文章",
        ])
    {
        "documentation"
    } else if has(&["修正", "直して", "直す"]) && !has(&["修正しない", "修正は不要"])
    {
        "bug_fix"
    } else if !builds_software && opening_has(&["test", "テスト"]) {
        "test"
    } else if !builds_software && investigation {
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
    } else if !builds_software
        && opening_has(&[
            "rename",
            "名称変更",
            "リネーム",
            "一括置換",
            "bulk replace",
            "global replace",
            "search and replace",
        ])
    {
        // The opening, and only when nothing is being built: a request to build an app that
        // mentions renaming a task in passing is not a rename (2026-09-22).
        "small_edit"
    } else {
        "implementation"
    };
    (task_type, collaborative, seats)
}

fn describe(task: &str, lower: &str) -> TaskDescriptor {
    let (task_type, collaborative, seats) = task_intent(lower);
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    // Running the entire suite is verification scope, not a cross-cutting edit.
    let scope = lower
        .replace("全体検査", "")
        .replace("全体テスト", "")
        .replace("全体のテスト", "")
        .replace("entire test suite", "")
        .replace("entire suite", "");
    let cross_cutting = matches!(task_type, "architecture" | "migration")
        || ["across the", "全体", "全面", "刷新"]
            .iter()
            .any(|s| scope.contains(s));
    let long_horizon = scope
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| word == "entire")
        || has(&["end-to-end", "from scratch", "全面", "新規構築", "大規模"])
        || lower.chars().count() > 3000;
    let simple =
        matches!(task_type, "small_edit" | "documentation") && !cross_cutting && !long_horizon;
    let complexity = if task_type == "small_edit" && mechanical_edit(task) {
        Complexity::Simple
    } else if cross_cutting && long_horizon {
        Complexity::Extreme
    } else if cross_cutting || long_horizon || task_type == "refactor" {
        Complexity::Complex
    } else if simple {
        Complexity::Simple
    } else {
        Complexity::Normal
    };
    let positive = tool_request(task);
    let needs = |terms: &[&str]| terms.iter().any(|w| positive.contains(w));
    TaskDescriptor {
        handover: None,
        pace: None,
        effort: None,
        level: None,
        whole: false,
        task_type: task_type.into(),
        language: "unknown".into(),
        framework: None,
        repo_size: 0,
        candidate_files: Vec::new(),
        estimated_scope: 0,
        estimated_context: 0,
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
        requires_browser: needs(&[
            "browser",
            "ブラウザ",
            "playwright",
            "screenshot",
            "スクリーンショット",
        ]),
        requires_simulator: needs(&[
            "simulator",
            "シミュレータ",
            "シミュレーター",
            "xcrun simctl",
        ]),
        requires_web: needs(&["web search", "search the web", "ウェブ検索", "ネットで調べ"]),
        requires_image: needs(&[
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
        seats,
        tests_available: false,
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

/// Keep short questions cheap even when they name earlier work. A mixed
/// request ("show progress and fix ...") still receives a development turn.
pub(crate) fn status_only(text: &str) -> bool {
    status_intent(&request_prose(&text.to_lowercase()))
}

fn status_intent(text: &str) -> bool {
    let text = text
        .trim()
        .trim_end_matches(['?', '？', '。', '.', '!', '！']);
    if text.contains(['\n', '。', '！', '？']) || text.chars().count() > 110 {
        return false;
    }
    let has = |words: &[&str]| words.iter().any(|s| text.contains(s));
    let question = [
        "状況は",
        "進捗は",
        "状況を教えて",
        "進捗を教えて",
        "進んだ",
        "進んでる",
        "できてる",
        "できた",
        "できましたか",
        "できてますか",
        "できていますか",
        "終わった",
        "済んだ",
        "終わりましたか",
        "どうなった",
        "どうなってる",
        "どうなっていますか",
        "どうなってますか",
        "はどう",
        "はどこまで",
    ]
    .iter()
    .any(|ending| text.ends_with(ending));
    if question {
        return true;
    }
    !has(&[
        " and ",
        " then ",
        "修正して",
        "実装して",
        "続けて",
        "追加して",
        "直して",
        "作って",
    ]) && (matches!(
        text,
        "進捗"
            | "状況"
            | "今どう"
            | "どんな感じ"
            | "スクショ"
            | "status"
            | "progress"
            | "any updates"
            | "how is it going"
    ) || [
        "what is the status",
        "what's the status",
        "how is the ",
        "how far ",
        "did you finish ",
        "are you done ",
        "show me the status",
        "show me a screenshot",
    ]
    .iter()
    .any(|s| text.starts_with(s))
        || has(&[
            "スクショを見せて",
            "スクショみたい",
            "スクショ見せて",
            "スクリーンショットを見せて",
        ]))
}

/// An explicit ban on editing the shared checkout, even when edits are discussed.
pub(crate) fn read_only_request(request: &str) -> bool {
    let prose = request_prose(&request.to_lowercase());
    read_only_prose(&prose)
}

fn protected_file(target: &str) -> bool {
    !target.starts_with('/')
        && !target.contains("..")
        && target
            .chars()
            .all(|c| c.is_alphanumeric() || "/_.-".contains(c))
        && Path::new(target)
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn read_only_prose(prose: &str) -> bool {
    edit_constraints(prose, &mut Vec::new())
}

/// Reject a writer scope containing a file explicitly excluded from this request.
pub(crate) fn conflicts_with_protected_file(request: &str, paths: &[String]) -> bool {
    let mut excluded = vec![];
    edit_constraints(&request_prose(&request.to_lowercase()), &mut excluded);
    !excluded.is_empty()
        && crate::collaboration::graph::overlap(
            &excluded,
            &paths.iter().map(|p| p.to_lowercase()).collect::<Vec<_>>(),
        )
}

fn edit_constraints(prose: &str, excluded: &mut Vec<String>) -> bool {
    prose
        .split(['。', '！', '？', '!', '?', '\n'])
        .flat_map(|sentence| sentence.split(". "))
        .any(|part| {
            let part = part.trim().trim_end_matches('.');
            [
                "変更禁止",
                "編集禁止",
                "変更しないで",
                "変更しないでください",
                "変更はしないでください",
                "編集しないでください",
                "変更しないこと",
                "調査のみ",
                "レビューのみ",
                "レビューだけ",
                "レビューだけしてください",
                "読み取りのみ",
                "読取のみ",
                "読み取り専用",
                "閲覧のみ",
                "変更は不要",
                "変更不要",
                "do not make changes",
                "make no changes",
                "do not edit any files",
                "no changes needed",
                "no changes are needed",
                "read only",
                "review only",
                "read-only only",
            ]
            .iter()
            .any(|ending| {
                part.strip_suffix(ending).is_some_and(|target| {
                    let target = target
                        .trim_end()
                        .trim_end_matches(['の', 'を', 'は'])
                        .trim_end();
                    // Keep the original constraint in the agent prompt. Only
                    // a concrete file, never a directory, glob or global ban,
                    // can qualify a separate implementation request.
                    if (prose.contains("実装") || prose.contains("作成") || prose.contains("修正"))
                        && (ending.starts_with("変更") || ending.starts_with("編集"))
                        && protected_file(target)
                    {
                        excluded.push(target.trim_start_matches("./").to_owned());
                        return false;
                    }
                    !["本体", "製品コード", "実装コード", "プロダクションコード"]
                        .iter()
                        .any(|scope| target.ends_with(scope))
                })
            }) || part == "read-only"
        })
}

pub(crate) fn mechanical_edit(request: &str) -> bool {
    let prose = request_prose(&request.to_lowercase());
    let opening = prose
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    [
        "一括リネーム",
        "一括置換",
        "一括で名前を変更",
        "bulk rename",
        "batch rename",
        "bulk replace",
        "global replace",
        "search and replace",
    ]
    .iter()
    .any(|phrase| opening.contains(phrase))
        && ![
            " and implement",
            " and refactor",
            "を実装",
            "を開発",
            "リファクタリング",
        ]
        .iter()
        .any(|phrase| prose.contains(phrase))
}

pub(crate) fn explicit_team(request: &str) -> bool {
    let prose = request_prose(&request.to_lowercase());
    crew_intent(&prose) || seats_asked_for(&prose).is_some_and(|seats| seats > 1)
}

pub(crate) fn solo_request(task: &str) -> bool {
    solo_intent(&request_prose(&task.to_lowercase()))
}

fn solo_intent(lower: &str) -> bool {
    [
        "チーム不要",
        "チームは不要",
        "チームは使わ",
        "チームを使わず",
        "チームを作らず",
        "チームを組まず",
        "チームを組まない",
        "チームを作らない",
        "自分だけで",
        "no development team",
        "do not form a team",
        "do not form a development team",
        "don't form a team",
        "don't form a development team",
        "do not start a team",
        "no teammates",
        "on your own",
        "no team",
        "work alone",
        "solo only",
        "without a team",
        "do this solo",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || [
            "1人で",
            "１人で",
            "1名で",
            "１名で",
            "一人で",
            "ひとりで",
            "単独で",
        ]
        .iter()
        .any(|prefix| {
            lower.match_indices(prefix).any(|(at, matched)| {
                if lower[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '０'..='９' | '十'))
                {
                    return false;
                }
                let action = &lower[at + matched.len()..];
                [
                    "作業",
                    "作っ",
                    "作る",
                    "実装",
                    "修正",
                    "対応",
                    "進め",
                    "お願い",
                    "開発",
                ]
                .iter()
                .any(|verb| action.starts_with(verb))
                    || action
                        .split(['。', '、', '\n', '！', '？'])
                        .next()
                        .is_some_and(|clause| {
                            !["遊", "プレイ", "参加", "操作", "ではなく", "はなく"]
                                .iter()
                                .any(|word| clause.contains(word))
                                && ["を実装", "を開発", "を修正", "を作成"]
                                    .iter()
                                    .any(|verb| clause.contains(verb))
                        })
            })
        })
}

fn crew_intent(lower: &str) -> bool {
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if solo_intent(lower) || status_intent(lower) {
        return false;
    }
    has(&[
        "人で分担",
        "名で分担",
        "人で協力して",
        "人の開発チーム",
        "人のエージェントで",
        "開発チームで",
        "チームで実装",
        "チームに分かれて",
        "チームに分けて",
        "分担して実装",
        "並列で実装",
        "並行して実装",
        "並行開発",
        "in parallel teams",
        "チームで開発",
        "チームで分担",
        "チームを組成",
        "チームを編成",
        "チームを蘇生",
        "チームを復帰",
        "チームを再開",
        "チーム組成して",
        "チーム蘇生して",
        "チームを組んで",
        "チームで進め",
        "チームに引き継",
        "開発チーム組成",
        "開発チーム蘇生",
        "開発チームを組ん",
        "assemble a development team",
        "reassemble the team",
        "restore the team",
        "resume with the team",
    ])
}

/// How many agents the user asked for ("5人くらいのエージェントで…", "with 3 agents").
fn seats_asked_for(task: &str) -> Option<usize> {
    let chars: Vec<char> = task
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            _ => c,
        })
        .collect();
    let mut found = None;
    let kanji = |c: char| "一二三四五六七八九十".contains(c);
    let number = |c: char| c.is_ascii_digit() || kanji(c);
    for (index, c) in chars.iter().enumerate() {
        if !number(*c) || index > 0 && number(chars[index - 1]) {
            continue;
        }
        let length = chars[index..].iter().take_while(|&&c| number(c)).count();
        let digits: String = chars[index..index + length].iter().collect();
        let kanji_digit = |digit: &str| {
            ["一", "二", "三", "四", "五", "六", "七", "八", "九"]
                .iter()
                .position(|&s| s == digit)
                .map(|i| i + 1)
        };
        let count = digits
            .parse::<usize>()
            .ok()
            .or_else(|| kanji_digit(&digits))
            .or_else(|| {
                let (tens, ones) = digits.split_once('十')?;
                let tens = if tens.is_empty() {
                    1
                } else {
                    kanji_digit(tens)?
                };
                let ones = if ones.is_empty() {
                    0
                } else {
                    kanji_digit(ones)?
                };
                Some(tens * 10 + ones)
            });
        let Some(count) = count.filter(|&n| n > 0 && digits != "一") else {
            continue;
        };
        let before: String = chars[index.saturating_sub(14)..index].iter().collect();
        let after: String = chars[index + length..]
            .iter()
            .take_while(|&&c| !matches!(c, '。' | '\n' | '！' | '？' | ';' | '；'))
            .collect();
        // The number of players in a game, edits, rounds or tests is not
        // the size of the development team. Require a nearby agent unit.
        let rest = after.trim_start();
        let unit = rest.strip_prefix(['人', '体', '名', 'つ', '個', '席']);
        let counts = [
            "agent",
            "-agent team",
            "-person team",
            "-member team",
            "member team",
            "person team",
            " engineers",
            " developers",
        ]
        .iter()
        .any(|s| rest.starts_with(s.trim_start()) && !rest.starts_with("agentic"))
            || before.trim_end().ends_with("team of")
            || unit.is_some_and(|tail| {
                let tail = tail.trim_start();
                let actor = before.trim_end().trim_end_matches(['が', 'を', 'は', '約']);
                if ["プレイヤー", "プレーヤー", "参加者", "利用者", "ユーザー"]
                    .iter()
                    .any(|noun| actor.ends_with(noun))
                {
                    return false;
                }
                let object = tail
                    .trim_start_matches("くらい")
                    .trim_start_matches("程度")
                    .trim_start_matches("規模")
                    .trim_start_matches("ほど")
                    .trim_start_matches('の');
                [
                    "エージェント",
                    "開発チーム",
                    "開発者",
                    "チーム",
                    "担当者",
                    "メンバー",
                    "モデル",
                ]
                .iter()
                .any(|s| object.starts_with(s))
                    || [
                        "で分担",
                        "で相談",
                        "で議論",
                        "で実装",
                        "で協力",
                        "で作業",
                        "で開発",
                        "で作っ",
                        "で進め",
                        "でお願い",
                        "編成",
                        "体制",
                    ]
                    .iter()
                    .any(|s| tail.starts_with(s))
                    || (rest.starts_with(['人', '名'])
                        && tail.strip_prefix('で').is_some_and(|target| {
                            let target = target.trim_start();
                            !["遊", "プレイ", "使", "利用", "参加", "対戦", "同時"]
                                .iter()
                                .any(|verb| target.starts_with(verb))
                                && ["実装して", "実装を", "開発して", "作って", "作成して"]
                                    .iter()
                                    .any(|verb| target.contains(verb))
                        }))
                    || ["エージェント", "チーム", "メンバー", "モデル"]
                        .iter()
                        .any(|s| actor.ends_with(s))
            });
        if counts {
            found = Some(found.map_or(count, |seen: usize| seen.max(count)));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documentation_across_collection_remains_documentation() {
        let root = tempfile::tempdir().unwrap();
        let task = profile(
            "Write documentation across the entire collection from scratch",
            root.path(),
        );
        assert_eq!(task.task_type, "documentation");
        assert_eq!(task.complexity, Complexity::Extreme);
    }

    #[test]
    fn classifies_the_requested_deliverable_in_both_languages() {
        for (request, kind) in [
            (
                "通知機能を4人の開発チームで実装してください。試験を追加",
                "implementation",
            ),
            (
                "検索を分担して実装し、最後にREADMEも更新してください。",
                "implementation",
            ),
            ("認証機能のテストコードを修正してください。", "test"),
            (
                "サーバーの配備手順書の修正をお願いします。",
                "documentation",
            ),
            ("サーバーの配備手順書を修正してください。", "documentation"),
            (
                "Update the README. Then implement the notifications feature.",
                "implementation",
            ),
            (
                "Add the server integration tests. Update the deployment guide.",
                "test",
            ),
            ("Fix the API test code.", "test"),
            (
                "Update the server deployment instructions.",
                "documentation",
            ),
            (
                "Do not implement the new feature. Review the design only.",
                "review",
            ),
            (
                "“Implement the feature” is an example. Fix the tests.",
                "test",
            ),
            ("Edit only README.md to clarify setup.", "documentation"),
            ("Revise the operations manual only.", "documentation"),
            (
                "Fix only tests/parser.test.ts. Leave production code alone.",
                "test",
            ),
            ("Fix the startup crash and add regression tests.", "bug_fix"),
            (
                "Develop a search feature and update the specification.",
                "implementation",
            ),
            ("Change the submit button label to Send.", "small_edit"),
            ("README.mdを改訂してください。", "documentation"),
            ("運用マニュアルの改訂をお願いします。", "documentation"),
            ("tests/parser.rsだけを修正してください。", "test"),
            ("起動エラーを直し回帰テストを追加してください。", "bug_fix"),
            (
                "検索を開発して試験を追加してください。仕様書も更新してください。",
                "implementation",
            ),
            ("送信ボタンのラベルを変更してください。", "small_edit"),
        ] {
            let prose = request_prose(&request.to_lowercase());
            assert_eq!(task_intent(&prose).0, kind, "{request}");
        }
    }

    #[test]
    fn a_label_assignment_does_not_inherit_parent_reasoning() {
        let mut parent = TaskDescriptor::synthetic("architecture", Complexity::Extreme);
        parent.effort = Some(Complexity::Extreme);
        parent.suited = Some("parent-model".into());
        let task = profile_assignment(
            "Change the submit button label to Send.",
            &["src/form.rs".into()],
            &parent,
        );
        assert_eq!(task.task_type, "small_edit");
        assert_eq!(task.complexity, Complexity::Simple);
        assert!(task.effort.is_none());
        assert!(task.suited.is_none());
    }

    #[test]
    fn japanese_mixed_requests_preserve_implementation() {
        let root = tempfile::tempdir().unwrap();
        for request in [
            "READMEを更新し、管理画面を追加してください。",
            "単体テストを追加してください。\nログイン機能を実装してください。",
            "設計をレビューしてから、検索機能を実装してください。",
            "現状を調査してください。\n動作確認用のコマンドを追加してください。",
            "UI、API、単体テスト、ドキュメントを並行実装してください。",
            "開発チームで未完成のゲーム進行、サーバー射撃、HUD/多言語、単体テストを実装してください。統合とレビューも。",
            "既存のゲーム進行、サーバー射撃、HUD/多言語、単体テストを並列で実装してください。",
            "HUDを実装してください。最後に scripts/check.sh --fix",
            "UIとAPIとテストを実装して。レビューも忘れずに。",
            "管理画面・バックエンド・多言語とテストを実装してほしい。",
            "大規模な実装をお願いします。試験を追加してREADMEを更新してください。",
            "【色鬼の続き・実装依頼】4人の開発チームで未完成のゲーム進行、サーバー射撃、HUD/多言語、単体テストを完成してください。統合とレビューも。",
            "ベースブランチがあるので10人でフロントエンド、バックエンド、ゲーム進行、対戦同期、データベース、言語の翻訳、ドキュメント、単体テストを独立に実装して。",
            "開発チームで射撃機能、鬼のHUD、残弾の同期、ベル、ルール、テストをまとめて実装してください。",
        ] {
            assert_eq!(
                profile(request, root.path()).task_type,
                "implementation",
                "{request}"
            );
        }
    }

    #[test]
    fn japanese_review_and_examples_do_not_request_implementation() {
        let root = tempfile::tempdir().unwrap();
        for (request, kind) in [
            ("現状の実装をレビューしてください。", "review"),
            (
                "画面を修正しないでください。レビューだけしてください。",
                "review",
            ),
            ("画面を修正済みです。レビューしてください。", "review"),
            (
                "鬼の色指定画面とAPIを対象に単体テストを追加してください。",
                "test",
            ),
            (
                "新機能を実装する前にサーバーと画面の分担計画だけを作成してください。変更しないで。",
                "planning",
            ),
            (
                "ステージと銃の仕様書を作成してください。コードの実装は不要です。",
                "documentation",
            ),
            (
                "新機能を実装せず、設計だけをレビューしてください。",
                "review",
            ),
            (
                "「８人の開発チームでAPIを実装する」は入力例です。差分のレビューをお願いします。",
                "review",
            ),
            (
                "READMEを更新してください。\n> ５人で分担して機能を実装\n~~~text\n１０人で分担して実装\n~~~",
                "documentation",
            ),
            (
                "READMEを修正。『１１人で分担して機能を実装』は入力例です。機能は実装しません。",
                "documentation",
            ),
            (
                "READMEを更新してください。\ncargo test review_all -- --skip fix",
                "documentation",
            ),
            (
                "READMEを更新して、最後に `cargo test review_all` を実行してください。",
                "documentation",
            ),
        ] {
            let descriptor = profile(request, root.path());
            assert_eq!(descriptor.task_type, kind, "{request}");
            assert_eq!(descriptor.seats, None, "{request}");
            assert!(!descriptor.collaborative, "{request}");
        }
    }

    #[test]
    fn a_ban_on_editing_production_code_allows_test_changes() {
        for constraint in ["本体は変更しないでください。", "本体の変更は禁止です。"]
        {
            let request = format!("失敗しているテストを直す。{constraint}");
            assert!(!read_only_request(&request), "{request}");
        }
        assert!(read_only_request(
            "原因を調査してください。変更しないでください。"
        ));
    }

    #[test]
    fn japanese_fix_with_a_final_review_preserves_the_fix() {
        let root = tempfile::tempdir().unwrap();
        let request = "色鬼のかくれんぼとペイント銃のカメラを修正してください。開発チームでサーバー、クライアントの視点、HUD・翻訳と回帰テストを分担し、レビューし統合まで実施。";
        let task = profile(request, root.path());
        assert_eq!(task.task_type, "bug_fix");
        assert!(task.collaborative);
    }

    #[test]
    fn japanese_staffing_distinguishes_people_doing_the_work() {
        let root = tempfile::tempdir().unwrap();
        for (request, expected) in [
            (
                "１０名でサーバー、画面、モバイル、ゲーム進行、ステージ、翻訳、単体テストと運用手順を分担して実装してください。",
                Some(10),
            ),
            (
                "三人の開発チームで、32人で遊べるゲームとテストを実装してください。",
                Some(3),
            ),
            ("十二名体制でサーバーを実装してください。", Some(12)),
            ("11人で実装してください。", Some(11)),
            (
                "10人でゲーム進行、サーバー射撃、HUD、単体テスト、多言語、マップ、ドキュメントを実装してください。",
                Some(10),
            ),
            ("32人で遊べるゲームとテスト8件を実装してください。", None),
        ] {
            let descriptor = profile(request, root.path());
            assert_eq!(descriptor.task_type, "implementation", "{request}");
            assert_eq!(descriptor.seats, expected, "{request}");
            assert_eq!(descriptor.collaborative, expected.is_some(), "{request}");
        }
        let solo =
            "1人で作ってください。サーバー、マップ、モバイル、翻訳とテストも実装してください。";
        assert!(solo_request(solo));
        let descriptor = profile(solo, root.path());
        assert_eq!(descriptor.task_type, "implementation");
        assert!(!descriptor.collaborative);
        assert_eq!(descriptor.seats, Some(1));
    }

    #[test]
    fn assignment_inherits_repository_and_preferences_with_local_intent_and_scope() {
        let mut parent = TaskDescriptor::synthetic("implementation", Complexity::Extreme);
        parent.language = "lua".into();
        parent.framework = Some("roblox".into());
        parent.repo_size = 100;
        parent.tests_available = true;
        parent.preferred = Some("preferred".into());
        parent.avoided = Some("avoided".into());
        parent.suited = Some("parent-model".into());
        parent.seats = Some(10);
        parent.collaborative = true;

        let task = "ゲームのテストを追加してください。";
        let paths = vec!["tests/game.luau".to_owned()];
        let assignment = profile_assignment(task, &paths, &parent);
        assert_eq!(assignment.task_type, "test");
        assert_eq!(assignment.complexity, Complexity::Normal);
        assert_eq!(assignment.estimated_scope, scope_floor(Complexity::Normal));
        assert_eq!(assignment.candidate_files, paths);
        assert_eq!(assignment.language, "lua");
        assert_eq!(assignment.framework, parent.framework);
        assert_eq!(assignment.repo_size, parent.repo_size);
        assert!(assignment.tests_available);
        assert_eq!(assignment.preferred, parent.preferred);
        assert_eq!(assignment.avoided, parent.avoided);
        assert_eq!(assignment.suited, None);
        assert_eq!(assignment.seats, None);
        assert!(!assignment.collaborative);

        let rust = profile_assignment(
            "ログイン機能を実装してください。",
            &["src/login.rs".into()],
            &parent,
        );
        assert_eq!(rust.task_type, "implementation");
        assert_eq!(rust.language, "rust");
        assert_eq!(rust.framework, None);
    }
}
