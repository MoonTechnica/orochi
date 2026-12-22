//! A small, deterministic index for the current turn. No embeddings, no model
//! calls and no upload of a project's skill headers.
use super::{ExtensionsConfig, Kind, Skill, excluded, mention, read, valid_name};
use crate::types::TaskDescriptor;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Only one level, no symlinked directories/files, no command files. Installed
/// names (including disabled ones) win. Paths can be used in a copied worktree.
pub(crate) fn add_project(catalog: &mut Vec<Skill>, root: &Path, config: &ExtensionsConfig) {
    let mut seen: BTreeSet<_> = catalog
        .iter()
        .map(|s| s.name.to_ascii_lowercase())
        .collect();
    for parent in [".agents", ".claude", ".codex"] {
        let base = root.join(parent);
        let dir = base.join("skills");
        if base.is_symlink() || dir.is_symlink() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.take(512).flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = entry.path();
            let header = path.join("SKILL.md");
            if !valid_name(&name)
                || seen.contains(&name.to_ascii_lowercase())
                || !entry.file_type().is_ok_and(|t| t.is_dir())
                || !header.symlink_metadata().is_ok_and(|m| m.is_file())
            {
                continue;
            }
            let Some(mut skill) = read(&path, "project", Kind::Skill, None) else {
                continue;
            };
            if skill.name != name || !config.enabled(&skill.id) {
                continue;
            }
            skill.path = Path::new(parent).join("skills").join(name).join("SKILL.md");
            seen.insert(skill.name.to_ascii_lowercase());
            catalog.push(skill);
        }
    }
}

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| {
            w.len() >= 2
                && !matches!(
                    *w,
                    "the"
                        | "of"
                        | "it"
                        | "or"
                        | "to"
                        | "in"
                        | "and"
                        | "for"
                        | "with"
                        | "from"
                        | "this"
                        | "use"
                        | "when"
                        | "you"
                        | "an"
                        | "on"
                        | "as"
                        | "add"
                        | "make"
                        | "please"
                        | "that"
                        | "should"
                        | "run"
                        | "new"
                        | "file"
                        | "using"
                        | "write"
                        | "into"
                        | "can"
                        | "is"
                )
        })
}

/// Match Japanese requests even when the installed skill is described in
/// English. Expansion is local to a subject, not a set of per-product bundles.
fn concepts(request: &str, task: &TaskDescriptor) -> BTreeSet<&'static str> {
    let mut found = BTreeSet::new();
    let mut add = |keys: &'static str| found.extend(keys.split_whitespace());
    add(match task.task_type.as_str() {
        "implementation" => "architecture",
        "architecture" | "refactor" | "migration" => "architecture patterns",
        "review" => "review audit",
        "bug_fix" | "investigation" => "debug debugging testing",
        "test" => "test testing",
        "documentation" => "documentation docs",
        "planning" => "planning design",
        _ => "",
    });
    if task.requires_browser {
        add("browser");
    }
    for (terms, words) in [
        ("テスト|検査|検証|デバッグ|tests|debug", "test testing"),
        (
            "操作|入力|ボタン|キーボード|タッチ|コントローラ|controls|button",
            "input",
        ),
        (
            "可読性|読みやす|スマホ|画面サイズ|モバイル|mobile",
            "readability mobile",
        ),
        (
            "画面|表示|レイアウト|メニュー|ダイアログ|バナー|hud",
            "ui interfaces",
        ),
        (
            "翻訳|多言語|日本語化|英語化|言語対応|i18n",
            "localization translation",
        ),
        ("不正|安全|脆弱性|改ざん|権限", "security safety"),
        ("認証|ログイン|oauth", "auth authentication"),
        (
            "負荷|高速|遅い|速度|効率|最適化|メモリ",
            "performance profiling",
        ),
        (
            "通信|同期|切断|再接続|対戦|サーバー|remoteevent",
            "networking",
        ),
        ("保存先|データベース|永続化", "storage datastores"),
        ("設計|構成|依存", "architecture patterns"),
        ("プレイテスト|studio|スタジオ", "studio workflow"),
        ("課金|商品|決済|購入", "monetization"),
        ("遊び方|ルール|難易度|ゲームデザイン", "game design"),
        ("マップ|ステージ|地形|ワールド", "level world"),
        ("立体|造形|モデリング", "3d models"),
        ("アニメーション|モーション", "animation motion"),
        ("配色|美術|見た目|アート", "art direction"),
        ("音声|音楽|効果音", "audio"),
        ("生成ai|生成 ai|言語モデル", "ai generation"),
        (
            "デプロイ|リリース|配布|公開",
            "deployment release publishing",
        ),
        ("手順書|ドキュメント|説明書|readme", "docs documentation"),
    ] {
        if terms.split('|').any(|term| request.contains(term)) {
            add(words);
        }
    }
    found
}

// Match subject vocabulary on both sides so descriptive skill names and
// Japanese headers can supply evidence independently of the framework prefix.
const SUBJECTS: &[(&str, &str)] = &[
    (
        "文章フィルタ|テキストフィルタ|チャットフィルタ|チャットのフィルタ|発言をフィルタ|メッセージをフィルタ|不適切な発言|text filter|text filtering|text filters|chat filter|chat filtering|filter chat|filter messages|content moderation|profanity",
        "文章フィルタ|テキストフィルタ|チャットフィルタ|text filter|text filtering|text filters|chat filter|chat filtering|content moderation|profanity|textfilter|textservice",
    ),
    (
        "llm|llms|言語モデル|生成ai|生成 ai|構造化生成|構造化出力|structured generation|structured output|structured outputs|language model|language models",
        "ai|llm|llms|言語モデル|構造化生成|構造化出力|structured generation|structured output|structured outputs|language model|language models",
    ),
    (
        "npc|npcs|ノンプレイヤー|非プレイヤー",
        "npc|npcs|ノンプレイヤー|非プレイヤー",
    ),
    (
        "翻訳|多言語|言語切替|言語切り替え|言語を切り替|日本語と英語|英語と日本語|日英切替|日英切り替え|localization|localisation|i18n|translation|language switch|switch languages",
        "翻訳|多言語|言語切替|言語切り替え|localization|localisation|i18n|translation|language switch",
    ),
    (
        "イベント計測|イベントを計測|イベントの計測|イベント追跡|行動計測|アナリティクス|analytics|telemetry|event tracking|track events|instrument events",
        "イベント計測|イベントを計測|イベントの計測|イベント追跡|行動計測|アナリティクス|analytics|telemetry|event tracking|observability|イベント分析",
    ),
    (
        "当たり判定|当り判定|衝突判定|ヒットボックス|hitbox|hitboxes|hit detection|collision|collisions",
        "当たり判定|当り判定|衝突判定|ヒットボックス|hitbox|hitboxes|hit detection|collision|collisions|physics|物理",
    ),
    (
        "セーブ|保存|永続化|save|saving|persistence|datastore|datastores",
        "セーブ|進捗保存|データ保存|永続化|save|saving|persistence|storage|datastore|datastores",
    ),
    (
        "再参加|再入室|再接続|入り直|戻ったとき|rejoin|rejoining|join again|return to the session|reconnect|reconnection",
        "再参加|再入室|再接続|rejoin|rejoining|join again|reconnect|reconnection|session recovery|player lifecycle|切断復帰|セッション復帰",
    ),
    (
        "単体テスト|単体試験|ユニットテスト|unit test|unit tests|unit testing|testez",
        "単体テスト|単体試験|ユニットテスト|unit test|unit tests|unit testing|testez",
    ),
];

fn has_term(text: &str, terms: &str) -> bool {
    terms.split('|').any(|term| {
        if !term.is_ascii() {
            return text.contains(term);
        }
        text.match_indices(term).any(|(at, _)| {
            let word = |c: char| c.is_ascii_alphanumeric();
            !text[..at].ends_with(word) && !text[at + term.len()..].starts_with(word)
        })
    })
}

pub(crate) fn focus(skills: &mut Vec<&Skill>, request: &str, task: &TaskDescriptor, limit: usize) {
    let original = request.to_lowercase();
    skills.retain(|skill| !excluded(&skill.name.to_lowercase(), &original));
    let request = crate::router::profiler::tool_request(request);
    let subjects: Vec<_> = SUBJECTS
        .iter()
        .filter_map(|&(query, header)| has_term(&request, query).then_some(header))
        .collect();
    let input: BTreeSet<_> = tokens(&request).take(512).collect();
    let concepts = concepts(&request, task);
    let framework = task.framework.as_deref().unwrap_or("");
    let mut prefixes = BTreeMap::new();
    for skill in skills.iter() {
        let name = skill.name.to_lowercase();
        if let Some((prefix, _)) = name.split_once(['-', ':'])
            && input.contains(prefix)
        {
            *prefixes.entry(prefix.to_owned()).or_insert(0) += 1;
        }
    }
    let background = |term: &str| term == framework || prefixes.get(term).is_some_and(|&n| n > 1);
    let small = skills.len() <= limit && framework.is_empty() && !prefixes.values().any(|&n| n > 1);
    let specialized = !framework.is_empty()
        && skills
            .iter()
            .any(|s| s.origin == "project" && s.name.split('-').next() == Some(framework));
    let mut ranked: Vec<_> = skills
        .drain(..)
        .filter_map(|skill| {
            let name = skill.name.to_lowercase();
            let named = mention(&name, &original);
            let parts: BTreeSet<_> = tokens(&name).collect();
            let matches_framework = !framework.is_empty() && parts.contains(framework);
            let project = skill.origin == "project";
            let exact = parts
                .intersection(&input)
                .filter(|&&part| !background(part))
                .count();
            let concepts = parts.intersection(&concepts).count();
            let description = skill.description.to_lowercase();
            let keywords: BTreeSet<_> = tokens(&description).take(128).collect();
            let shared = keywords
                .intersection(&input)
                .filter(|&&part| !background(part))
                .count();
            let subject_matches = subjects
                .iter()
                .filter(|terms| has_term(&name, terms) || has_term(&description, terms))
                .count();
            if named == 0
                && specialized
                && project
                && !matches_framework
                && exact + subject_matches == 0
            {
                return None;
            }
            if named == 0 && !small {
                if task.task_type == "small_edit" && exact + subject_matches == 0 {
                    return None;
                }
                // A product's "testing" or "UI" guide does not apply to
                // every other product that also has tests and a UI.
                if let Some(plugin) = skill.origin.strip_prefix("plugin:") {
                    let family = plugin.split(['-', '@', ':']).next().unwrap_or_default();
                    if !input.contains(family)
                        && family != framework
                        && !matches_framework
                        && !tokens(&name).next().is_some_and(|p| input.contains(p))
                        && shared < 2
                        && subject_matches == 0
                    {
                        return None;
                    }
                }
                if name == "openai-docs"
                    && !["openai", "codex", "chatgpt", "gpt"]
                        .iter()
                        .any(|word| input.contains(word))
                {
                    return None;
                }
                if exact + concepts + subject_matches == 0 && shared < 2 {
                    return None;
                }
            }
            let score = 12 * exact
                + 9 * concepts
                + 18 * subject_matches
                + shared.min(5)
                + 9 * usize::from(matches_framework)
                + 4 * usize::from(project)
                + 3 * usize::from(parts.contains(task.language.as_str()));
            Some(((named, score), skill))
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    for ((named, _), skill) in ranked {
        if skills.len() >= limit && named < 2 {
            break;
        }
        skills.push(skill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{skills::for_task, types::Complexity};

    fn skill(name: &str, description: &str) -> Skill {
        Skill {
            id: format!("skill:project/{name}"),
            name: name.into(),
            description: description.into(),
            path: Path::new(".agents/skills").join(name).join("SKILL.md"),
            origin: "project".into(),
            kind: Kind::Skill,
            enabled: true,
        }
    }

    #[test]
    fn explicit_exclusions_apply_to_ranked_fixed_and_resumed_catalogs() {
        let catalog = [
            skill("web-debug", "Browser UI debugging"),
            skill("web-debugger", "Inspect errors"),
            skill("ui-controls", "Browser UI controls"),
        ];
        let descriptor = TaskDescriptor::synthetic("bug_fix", Complexity::Simple);
        for request in [
            "Do not use `$web-debug`, but use $ui-controls and $web-debugger. Debug the browser UI and inspect web-debug documentation.",
            "Use $ui-controls and $web-debugger. Don’t use $web-debug. Debug the browser UI.",
            "`$web-debug`のスキルを利用しない。ブラウザUIを修正し、$ui-controls と $web-debugger を使う。",
            "$web-debugは使用せず、$ui-controlsと$web-debuggerを使う。Browser UI debug.",
        ] {
            let mut ranked: Vec<_> = catalog.iter().collect();
            focus(&mut ranked, request, &descriptor, 1);
            for (offered, fresh, ranked) in [
                (ranked, true, true),
                (catalog.iter().collect(), true, false),
                (catalog.iter().collect(), false, false),
            ] {
                let note = for_task(offered.into_iter(), 4096, request, fresh, ranked).unwrap();
                assert!(
                    !note.names.iter().any(|name| name == "web-debug"),
                    "{request}"
                );
                assert!(
                    note.names.iter().any(|name| name == "ui-controls"),
                    "{request}"
                );
                assert!(
                    note.names.iter().any(|name| name == "web-debugger"),
                    "{request}"
                );
            }
        }
    }

    #[test]
    fn specialist_headers_match_japanese_and_english_requests() {
        let catalog = [
            skill("engine-moderation", "Content moderation and text filtering"),
            skill("engine-generation", "NPC dialogue with structured outputs"),
            skill("engine-language", "Localization and translation"),
            skill("engine-events", "Telemetry and event tracking"),
            skill("engine-contact", "Collision layers and hitboxes"),
            skill("engine-progress", "Datastores and persistence"),
            skill("engine-sessions", "切断復帰、再参加"),
            skill("engine-billing", "Payments and subscriptions"),
            skill("engine-art", "Art direction"),
        ];
        let mut descriptor = TaskDescriptor::synthetic("small_edit", Complexity::Simple);
        for framework in [None, Some("engine".into())] {
            descriptor.framework = framework;
            for request in [
                "Engine の文章フィルタ、LLMの構造化生成とNPC、日本語と英語の切り替え、イベント計測、当たり判定、保存と再参加を改善。",
                "Engine chat filtering, structured outputs for NPCs, localisation, track events, hit detection, saving and rejoining.",
            ] {
                let mut selected: Vec<_> = catalog.iter().collect();
                focus(&mut selected, request, &descriptor, 7);
                assert_eq!(selected.len(), 7, "{request}");
                assert!(
                    selected
                        .iter()
                        .all(|skill| !["engine-billing", "engine-art"]
                            .contains(&skill.name.as_str()))
                );
            }
            let mut selected: Vec<_> = catalog.iter().collect();
            focus(&mut selected, "Engine", &descriptor, 12);
            assert!(selected.is_empty());
        }
    }

    #[test]
    fn requests_select_filter_session_and_unit_test_skills() {
        let catalog = [
            skill("engine-moderation", "Content moderation and text filtering"),
            skill("engine-sessions", "Player lifecycle and session recovery"),
            skill("engine-testing", "TestEZ unit tests for Luau"),
            skill("engine-studio", "Studio setup and editing"),
        ];
        let mut task = TaskDescriptor::synthetic("implementation", Complexity::Normal);
        task.framework = Some("engine".into());
        for request in [
            "Luauでチャットのフィルタリングと退出して入り直した場合の復帰を単体試験してください。Studioにはつながない。",
            "Filter chat messages, handle players who leave and join again, and write Luau unit tests. Do not connect to Studio.",
        ] {
            let mut selected = catalog.iter().collect();
            focus(&mut selected, request, &task, 3);
            assert_eq!(selected.len(), 3, "{request}");
            assert!(
                selected.iter().all(|skill| skill.name != "engine-studio"),
                "{request}"
            );
        }
    }
}
