//! Which advertised models an agent's newer numbering has replaced (the user's rule,
//! 2026-12-17: within a family, use the newest number; families themselves — `opus`, `luna`
//! — differ in kind and are chosen between as before).
//!
//! A model ID's version is its first run of purely numeric parts (`claude-opus-4-8` → 4.8,
//! `gpt-6.3-astra` → 6.3, `deepseek-v4.1-flash` → 4.1); everything else, with that run
//! replaced, is its family. A run opening with four or more digits is a date or a snapshot
//! (`-20251001`, `-2507`), not a version, and is left out of both. An ID with no version
//! (`default`, `gpt-4o`) is never replaced and replaces nothing.
//!
//! The name the agent shows is read first, because Claude advertises its newest models only
//! under aliases (measured 2026-12-17, Claude Code 2.1.348: `fable` shown as `Fable 5.2`,
//! `opus` as `Opus 5.5`, while every numbered ID — `claude-opus-5`, `claude-fable-5-1` — is
//! older). Families read from names and from IDs are never compared with each other.

use std::collections::{BTreeMap, BTreeSet};

/// The family and version a model ID numbers itself with, if it does.
pub fn parse(model: &str) -> Option<(String, Vec<u64>)> {
    let lower = model.to_ascii_lowercase();
    // (separator before, part)
    let mut parts: Vec<(&str, &str)> = Vec::new();
    let mut start = 0;
    for (i, c) in lower.char_indices() {
        if matches!(c, '-' | '/' | '_' | ' ') {
            let before = if parts.is_empty() {
                ""
            } else {
                &lower[start - 1..start]
            };
            parts.push((before, &lower[start..i]));
            start = i + 1;
        }
    }
    let before = if parts.is_empty() {
        ""
    } else {
        &lower[start - 1..start]
    };
    parts.push((before, &lower[start..]));

    let mut family = String::new();
    let mut version: Option<Vec<u64>> = None;
    let mut i = 0;
    while i < parts.len() {
        let (sep, part) = parts[i];
        let Some(first) = numeric(part) else {
            family.push_str(joint(sep));
            family.push_str(part);
            i += 1;
            continue;
        };
        let mut run = first;
        let mut j = i + 1;
        if !dated(part) {
            while let Some(more) = parts
                .get(j)
                .filter(|(_, p)| !dated(p))
                .and_then(|(_, p)| numeric(p))
            {
                run.extend(more);
                j += 1;
            }
            if version.is_none() {
                family.push_str(joint(sep));
                family.push('#');
                version = Some(run);
            } else {
                for (sep, part) in &parts[i..j] {
                    family.push_str(joint(sep));
                    family.push_str(part);
                }
            }
        }
        i = j;
    }
    Some((family, version?))
}

/// A snapshot date (`20251001`, `2507`) rather than a version number.
fn dated(part: &str) -> bool {
    let digits = part.strip_prefix('v').unwrap_or(part);
    digits.len() >= 4 && digits.bytes().all(|b| b.is_ascii_digit())
}

fn numeric(part: &str) -> Option<Vec<u64>> {
    let digits = part.strip_prefix('v').unwrap_or(part);
    if digits.is_empty()
        || !digits
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    digits.split('.').map(|n| n.parse().ok()).collect()
}

/// What a model is numbered as: its shown name where that numbers it (Claude's `fable` is
/// shown as `Fable 5.2`), else its ID.
pub fn numbered(model: &str, name: Option<&str>) -> Option<(String, Vec<u64>)> {
    name.and_then(parse)
        .map(|(family, version)| (format!("name:{family}"), version))
        .or_else(|| parse(model))
}

/// The models, given as (ID, shown name), a newer number of the same family among them has
/// replaced.
pub fn superseded<'a>(
    models: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> BTreeSet<String> {
    let parsed: Vec<(&str, (String, Vec<u64>))> = models
        .into_iter()
        .filter_map(|(m, name)| numbered(m, name).map(|p| (m, p)))
        .collect();
    let mut newest: BTreeMap<&str, &Vec<u64>> = BTreeMap::new();
    for (_, (family, version)) in &parsed {
        let entry = newest.entry(family.as_str()).or_insert(version);
        if *version > **entry {
            *entry = version;
        }
    }
    parsed
        .iter()
        .filter(|(_, (family, version))| version < newest[family.as_str()])
        .map(|(model, _)| (*model).to_owned())
        .collect()
}

/// Names write the same family with spaces, hyphens or underscores (`GPT-6.1 Terra` beside
/// `GPT-5.6-Terra`); only a path's slash is kept apart.
fn joint(sep: &str) -> &'static str {
    match sep {
        "" => "",
        "/" => "/",
        _ => "-",
    }
}
