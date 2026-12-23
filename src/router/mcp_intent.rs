use super::profiler::request_prose;

/// Turn-local restrictions on the tools already eligible for a session.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Restrictions {
    deny_all: bool,
    denied: Vec<String>,
    only: Vec<Vec<String>>,
}

impl Restrictions {
    pub(crate) fn parse(request: &str) -> Self {
        let prose = request_prose(request);
        Self::from_prose(&prose)
    }

    pub(crate) fn from_prose(prose: &str) -> Self {
        let mut restrictions = Self::default();
        let prose = prose.to_lowercase().replace('’', "'");
        for sentence in prose
            .split(['。', '\n', ';', '；', '!', '！', '?', '？'])
            .flat_map(|s| s.split(". "))
            .flat_map(|s| s.split("、ただし"))
            .flat_map(|s| s.split("、その際"))
            .flat_map(|s| s.split("し、"))
            .flat_map(|s| s.split("して、"))
            .flat_map(|s| s.split_inclusive("しないで、"))
        {
            let sentence = sentence.trim().trim_end_matches('.');
            // A conjunction can introduce another directive or join names in one object.
            // Split only at conjunctions followed by a directive.
            let mut clause = sentence;
            while let Some((at, next)) = clause.match_indices([' ', ',']).find_map(|(at, _)| {
                let next = strip_prefix(&clause[at..], &[" and ", " but ", ", "])?;
                let next = next.strip_prefix("please ").unwrap_or(next);
                (english_only(next).is_some() || english_denial(next).is_some())
                    .then_some((at, next))
            }) {
                restrictions.add(&clause[..at]);
                clause = next;
            }
            restrictions.add(clause);
        }
        restrictions
    }

    fn add(&mut self, clause: &str) {
        let clause = clause.trim();
        let clause = clause.strip_prefix("please ").unwrap_or(clause);
        if let Some(object) = english_only(clause).or_else(|| japanese_only(clause)) {
            let names: Vec<_> = targets(object).filter_map(server_name).collect();
            if !names.is_empty() {
                self.only.push(names);
            }
        }
        if let Some(object) = english_denial(clause).or_else(|| japanese_denial(clause)) {
            for target in targets(object) {
                let target = strip_prefix(target, &["any ", "all ", "the ", "一切の", "すべての"])
                    .unwrap_or(target);
                if matches!(
                    target,
                    "mcp"
                        | "mcp server"
                        | "mcp servers"
                        | "mcp tool"
                        | "mcp tools"
                        | "mcp connection"
                        | "mcp connections"
                        | "mcpサーバー"
                        | "mcpツール"
                        | "外部mcp"
                        | "ツール"
                        | "ツールの使用"
                        | "external mcp"
                        | "external mcp servers"
                        | "tools"
                        | "tool use"
                ) {
                    self.deny_all = true;
                } else if let Some(name) = server_name(target) {
                    self.denied.push(name);
                }
            }
        }
    }

    /// Child assignments can narrow the permissions of the originating request.
    pub(crate) fn extend(&mut self, other: Self) {
        self.deny_all |= other.deny_all;
        self.denied.extend(other.denied);
        self.only.extend(other.only);
    }

    pub(crate) fn allows(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        let matches = |target: &String| {
            target == &name
                || (target == "studio"
                    && matches!(
                        name.as_str(),
                        "roblox_studio" | "roblox-studio" | "roblox.studio"
                    ))
        };
        !self.deny_all
            && !self.denied.iter().any(matches)
            && self.only.iter().all(|list| list.iter().any(matches))
    }

    pub(crate) fn has_allowlist(&self) -> bool {
        !self.only.is_empty()
    }
}

fn strip_prefix<'a>(text: &'a str, choices: &[&str]) -> Option<&'a str> {
    choices.iter().find_map(|prefix| text.strip_prefix(*prefix))
}

fn strip_suffix<'a>(text: &'a str, choices: &[&str]) -> Option<&'a str> {
    choices.iter().find_map(|suffix| text.strip_suffix(*suffix))
}

fn targets(object: &str) -> impl Iterator<Item = &str> {
    object
        .split(['、', ',', '・'])
        .flat_map(|item| item.split(" and "))
        .flat_map(|item| item.split(" or "))
        .flat_map(|item| item.split("や"))
        .flat_map(|item| item.split("にも"))
        .flat_map(|item| item.split('も'))
        .map(str::trim)
        .filter(|item| !item.is_empty())
}

fn server_name(object: &str) -> Option<String> {
    let object = object.strip_prefix("the ").unwrap_or(object);
    let name = strip_suffix(
        object,
        &[
            " mcp server",
            " mcp servers",
            " mcp",
            "のmcp",
            " mcpサーバー",
        ],
    )
    .unwrap_or(object)
    .trim()
    .trim_matches(['<', '>']);
    if matches!(name, "roblox studio" | "robloxスタジオ" | "スタジオ") {
        return Some("studio".into());
    }
    (!name.is_empty()
        && !matches!(name, "mcp" | "mcpサーバー" | "mcpツール" | "外部サービス")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')))
    .then(|| name.into())
}

fn english_only(clause: &str) -> Option<&str> {
    let object = strip_prefix(clause, &["use only ", "only use "])
        .or_else(|| clause.strip_prefix("use ")?.strip_suffix(" only"))?;
    let object = object.split(" to ").next()?;
    // "Use only local files" is a separate kind of restriction.
    strip_suffix(object, &[" mcp server", " mcp servers", " mcp"])?;
    Some(object)
}

fn english_denial(clause: &str) -> Option<&str> {
    let object = strip_prefix(clause, &["do not ", "don't ", "never ", "must not "])
        .and_then(|rest| {
            strip_prefix(
                rest,
                &[
                    "use or connect to ",
                    "use ",
                    "start or connect to ",
                    "connect to or start ",
                    "connect to ",
                    "start ",
                    "launch ",
                    "enable ",
                    "invoke ",
                    "call ",
                ],
            )
        })
        .or_else(|| {
            let rest = clause
                .strip_prefix("without ")
                .or_else(|| clause.split_once(" without ").map(|(_, rest)| rest))?;
            strip_prefix(
                rest,
                &["using ", "connecting to ", "starting ", "launching "],
            )
            .or_else(|| rest.starts_with("mcp").then_some(rest))
        })
        .or_else(|| {
            strip_prefix(
                clause,
                &[
                    "no need for ",
                    "no need to use ",
                    "avoid using ",
                    "avoid connecting to ",
                ],
            )
        })
        .or_else(|| {
            let rest = clause.strip_prefix("no ")?;
            strip_suffix(rest, &[" needed", " required"]).or_else(|| {
                (rest.starts_with("mcp") || rest.starts_with("external mcp")).then_some(rest)
            })
        })
        .or_else(|| {
            strip_suffix(
                clause,
                &[
                    " is not needed",
                    " are not needed",
                    " is unnecessary",
                    " is forbidden",
                    " are forbidden",
                ],
            )
        })?;
    // These phrases can end the object and introduce what the user does want.
    object.split(" but ").next()?.split(" to ").next()
}

fn japanese_only(clause: &str) -> Option<&str> {
    let (object, action) = clause
        .split_once("だけ")
        .or_else(|| clause.split_once("のみ"))?;
    let action = action.trim_start_matches(['を', 'に', ' ']);
    (object.trim_end().ends_with("mcp")
        && japanese_denial(clause).is_none()
        && ["使う", "使って", "使用", "利用", "接続", "限定"]
            .iter()
            .any(|verb| action.starts_with(verb)))
    .then_some(object)
}

fn japanese_denial(clause: &str) -> Option<&str> {
    // Scope the prohibition to the name and the tool operation it governs.
    let (object, tail) = [
        "使わない",
        "使わず",
        "使わなくて",
        "使用しない",
        "使用せず",
        "利用しない",
        "利用せず",
        "接続しない",
        "つながない",
        "繋がない",
        "接続せず",
        "接続禁止",
        "使用禁止",
        "利用禁止",
        "起動しない",
        "起動せず",
        "起動禁止",
        "は不要",
        "が不要",
        "不要",
        "は禁止",
        "禁止",
        "は必要ない",
        "は必要ありません",
        "なしで",
    ]
    .iter()
    .filter_map(|marker| clause.split_once(marker))
    .min_by_key(|(object, _)| object.len())?;
    if strip_prefix(
        tail.trim_start(),
        &[
            "と",
            "なら",
            "場合",
            "ではない",
            "ではありませ",
            "わけではない",
            "訳ではない",
        ],
    )
    .is_some()
    {
        return None;
    }
    let object = strip_suffix(object.trim_end(), &["一切", "絶対に"])
        .unwrap_or(object)
        .trim_end();
    let object = strip_suffix(
        object,
        &[
            "には", "にも", "へは", "への", "は", "が", "を", "に", "へ", "も",
        ],
    )
    .unwrap_or(object)
    .trim_end();
    let object = strip_suffix(object, &["だけ", "のみ"]).unwrap_or(object);
    let object = strip_suffix(
        object,
        &[
            "の接続や起動",
            "の起動や接続",
            "の接続と起動",
            "の利用",
            "の使用",
            "の接続",
            "の起動",
            "接続",
        ],
    )
    .unwrap_or(object);
    Some(object)
}

#[cfg(test)]
mod tests {
    use super::Restrictions;

    #[test]
    fn requests_narrow_mcp_by_name_and_ignore_quoted_or_unrelated_denials() {
        for (request, expected) in [
            ("MCPは禁止。コードだけレビュー。", [false, false]),
            ("外部MCP禁止", [false, false]),
            ("ツールの使用は不要", [false, false]),
            ("変更やツールの使用は不要", [false, false]),
            ("Studioにはつながない", [false, true]),
            (
                "Use only cloudflare-docs MCP to find the official guide",
                [false, true],
            ),
            (
                "Use only “cloudflare-docs” MCP to find the official guide",
                [false, true],
            ),
            ("No changes or tool use needed.", [false, false]),
            ("MCPを使わずコードだけレビュー。", [false, false]),
            ("Studioの接続や起動は不要。", [false, true]),
            ("cloudflare-docs MCPだけを使用してください", [false, true]),
            ("cloudflare-docs MCPだけを使用しない", [true, false]),
            ("Please use only `Cloudflare-Docs` MCP.", [false, true]),
            ("Do not use any MCP servers.", [false, false]),
            ("Review the code without testing Studio.", [true, true]),
            ("Do not change the MCP README.", [true, true]),
            ("MCPのREADMEは変更しないでください。", [true, true]),
            ("MCPは不要ではない。", [true, true]),
            ("Review tests that contain “Do not use MCP.”", [true, true]),
            ("例：MCPを使わない\nコードをレビュー。", [true, true]),
        ] {
            let restrictions = Restrictions::parse(request);
            assert_eq!(
                ["Roblox_Studio", "cloudflare-docs"].map(|name| restrictions.allows(name)),
                expected,
                "{request}"
            );
        }
    }
}
