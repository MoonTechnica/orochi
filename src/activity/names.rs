//! What the person calls each agent of a conversation: a short given name, picked when the agent
//! joins and never changed by Orochi afterwards. The agent's own key (`server`, or `lead`) stays
//! what the mailbox and the agents use, and says the role beside the name.
use super::{Activity, millis};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, HashSet};

/// The key of the agent that leads a conversation.
pub const LEAD: &str = "lead";

// None of them is a model's name (`luna`, `terra`, `sora`…), which would read as a route.
const KANA: &[&str] = &[
    "ミナ",
    "レン",
    "ハル",
    "ユイ",
    "リク",
    "アオイ",
    "ナギ",
    "ヒナ",
    "カイ",
    "メイ",
    "トワ",
    "サラ",
    "ルイ",
    "ノア",
    "リン",
    "イツキ",
    "ツムギ",
    "スズ",
    "ハク",
    "アキ",
    "ユズ",
    "コハク",
    "マオ",
    "シオン",
    "ヒビキ",
    "ミオ",
    "ラン",
    "タマキ",
    "カナデ",
    "セナ",
    "ホタル",
    "ヨウ",
    "ナツ",
    "フウ",
    "イブキ",
    "アカリ",
    "リオ",
    "ミツキ",
    "ジン",
    "ルカ",
    "ヒロ",
    "チハル",
    "モモ",
    "レイ",
    "シズク",
    "ツバサ",
];
const LATIN: &[&str] = &[
    "Mina", "Ren", "Haru", "Theo", "Iris", "Otis", "Juno", "Nico", "Ada", "Milo", "Wren", "Ezra",
    "Cleo", "Hugo", "Esme", "Arlo", "Maya", "Finn", "Nora", "Jude", "Tess", "Remy", "Ivy", "Kai",
    "Lena", "Owen", "Zoe", "Rhys", "Faye", "Joel", "Mabel", "Silas", "Greta", "Amos", "Thea",
    "Enzo", "Basil", "Della", "Rufus", "Marlo", "Hazel", "Linus", "Petra", "Cyrus", "Odin",
    "Tilda",
];

fn japanese(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}'))
}

// Keep the original pools in order for recognizing names assigned by older clients.
fn hash(seed: &str) -> usize {
    seed.bytes()
        .fold(7usize, |n, b| n.wrapping_mul(31).wrapping_add(b.into()))
}

// Combine compatible readings, then use family names for very large conversations.
// No model calls, and no collision counter in a person's name.
fn pick(kana: bool, seed: &str, taken: &HashSet<String>) -> String {
    let (base, groups, family): (_, &[(&str, &str)], &str) = if kana {
        (
            KANA,
            &[
                ("アヤ ユイ ユウ ハル サヤ レイ ワカ", "カ ナ"),
                ("ア ユ ナ サ マ リ エ ル カ フ ク ス キ チ", "ミ"),
                ("ヒナ リン ホノ アス アイ モエ フウ シズ フミ マナ", "カ"),
                (
                    "ハル ユウ アキ ヒロ カズ タカ マサ ナオ トモ ケン シン",
                    "ト キ ヤ",
                ),
                (
                    "アサ カナ サツ ミズ ユズ ハヅ イツ シズ ヒビ ハル フユ イブ サ タマ",
                    "キ",
                ),
                (
                    "アカ カオ サユ チヨ ヒカ ヒヨ ミノ ユカ シオ スミ イオ",
                    "リ",
                ),
                (
                    "リョウ ケン シン コウ ショウ ユウ ソウ エイ リュウ シュン",
                    "タ スケ ヘイ",
                ),
                ("ハル ミ アキ モモ カ ユキ サチ トモ リ", "ノ コ"),
            ],
            "モリ サトウ カトウ コバヤシ タナカ イシイ キムラ アベ ミウラ オノ サカイ フジタ",
        )
    } else {
        (
            LATIN,
            &[
                (
                    "Ad Am Em Ev Is Mar Mir Ros Ann El Lil Luc Nor Dor Clar Stell",
                    "a",
                ),
                ("Ar Bry D I J Le Morg Ry Row Se Sus Vivi", "an"),
                (
                    "Ash Brad Fin Had Har Hen Ken Oak Rid West Wes Stan Les Bent Char Hay",
                    "ley",
                ),
                (
                    "Ash Ben Car Clay Col Dal Day East El Mar Mil Pres Wes Win",
                    "ton",
                ),
                ("Al Bel Car Del El Hel Jul Mel Sel Viv", "ina"),
                ("Jack Ander Emer Harri Hud Jame Mad Nel Sam Wil Ed", "son"),
                ("Ar Dev Le Sim", "on"),
                ("Adri Bri Christi Dami Juli Luc Mari", "an ana"),
            ],
            "Reed Park Hill Lane Brooks Hart West Wood Shaw Hayes Blake Cole",
        )
    };
    let mut given: Vec<String> = base.iter().map(|n| n.to_string()).collect();
    for (roots, tails) in groups {
        for root in roots.split_whitespace() {
            for tail in tails.split_whitespace() {
                given.push(format!("{root}{tail}"));
            }
        }
    }
    let offset = hash(seed) % given.len();
    given.rotate_left(offset);
    let mut families: Vec<_> = family.split_whitespace().collect();
    let start = hash(seed) / given.len() % families.len();
    families.rotate_left(start);
    for mut round in 0usize.. {
        let mut surname = String::new();
        while round > 0 {
            round -= 1;
            surname.push_str(families[round % families.len()]);
            round /= families.len();
        }
        for first in &given {
            let candidate = if surname.is_empty() {
                first.clone()
            } else if kana {
                format!("{surname}{first}")
            } else {
                format!("{first}-{surname}")
            };
            if !taken.contains(&candidate.to_lowercase()) {
                return candidate;
            }
        }
    }
    unreachable!()
}

/// The names of `names` that `text` uses, as whole words where they are written in letters that
/// also make up other words.
pub fn used<'a>(text: &str, names: &'a BTreeMap<String, String>) -> Vec<(&'a str, &'a str)> {
    names
        .iter()
        .filter(|(_, name)| {
            text.match_indices(name.as_str()).any(|(at, found)| {
                let same = |c: Option<char>| {
                    c.is_some_and(|c| {
                        if name.is_ascii() {
                            c.is_ascii_alphanumeric()
                        } else {
                            matches!(c, '\u{30a0}'..='\u{30ff}')
                        }
                    })
                };
                !same(text[..at].chars().next_back())
                    && !same(text[at + found.len()..].chars().next())
            })
        })
        .map(|(key, name)| (key.as_str(), name.as_str()))
        .collect()
}

impl Activity {
    /// The given names of a conversation's agents, by key.
    pub fn given_names(&self, thread: &str) -> Result<BTreeMap<String, String>> {
        let mut names = self.stored_names(thread)?;
        names.retain(|_, name| !name.is_empty());
        Ok(names)
    }

    /// As stored: an empty one is a name the person took away, which is not given again.
    fn stored_names(&self, thread: &str) -> Result<BTreeMap<String, String>> {
        let stored: Option<String> = self
            .connection
            .query_row(
                "SELECT member_names FROM ui_state WHERE thread_id=?1",
                [thread],
                |r| r.get(0),
            )
            .optional()?;
        Ok(stored
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }

    /// Every conversation's, for a list of them.
    pub(super) fn names_by_thread(&self) -> Result<BTreeMap<String, BTreeMap<String, String>>> {
        let mut statement = self
            .connection
            .prepare("SELECT thread_id, member_names FROM ui_state WHERE member_names<>'{}'")?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (thread, text) = row?;
            let mut names: BTreeMap<String, String> =
                serde_json::from_str(&text).unwrap_or_default();
            names.retain(|_, name| !name.is_empty());
            Ok((thread, names))
        })
        .collect()
    }

    fn taken_names(
        &self,
        thread: &str,
        names: &BTreeMap<String, String>,
    ) -> Result<HashSet<String>> {
        let mut taken = self
            .connection
            .prepare(
                "SELECT DISTINCT s.member FROM seats s JOIN turns t ON t.id=s.turn_id
             WHERE t.thread_id=?1 AND s.member IS NOT NULL",
            )?
            .query_map([thread], |r| r.get::<_, String>(0))?
            .map(|name| name.map(|n| n.to_lowercase()))
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        taken.extend(names.values().chain(names.keys()).map(|n| n.to_lowercase()));
        Ok(taken)
    }

    // Older clients prepended each new key. Replay in join order, changing only a
    // numbered name that was the old allocator's exact next choice at that point.
    fn upgrade_numbered_names(&self) -> Result<()> {
        let threads = self
            .connection
            .prepare("SELECT thread_id FROM ui_state WHERE name_version=0 AND member_names<>'{}'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for thread in threads {
            let tx = rusqlite::Transaction::new_unchecked(
                &self.connection,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            if tx.execute(
                "UPDATE ui_state SET name_version=1 WHERE thread_id=?1 AND name_version=0",
                [&thread],
            )? == 0
            {
                continue;
            }
            let mut names = self.stored_names(&thread)?;
            if names
                .values()
                .any(|n| n.ends_with(|c: char| c.is_ascii_digit()))
            {
                let mut used = self.taken_names(&thread, &BTreeMap::new())?;
                let mut taken = self.taken_names(&thread, &names)?;
                let mut changed = false;
                let mut stmt = tx.prepare("SELECT a.key,a.value FROM ui_state u,json_each(u.member_names) a WHERE u.thread_id=?1 ORDER BY a.id DESC")?;
                for row in stmt.query_map([&thread], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })? {
                    let (key, name) = row?;
                    let seed = format!("{thread}{key}");
                    let kana = japanese(&name);
                    let pool = if kana { KANA } else { LATIN };
                    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
                    if base.len() < name.len()
                        && pool.contains(&base)
                        && pool.iter().all(|n| used.contains(&n.to_lowercase()))
                    {
                        let start = hash(&seed) % pool.len();
                        let expected = (2..)
                            .flat_map(|n| {
                                (0..pool.len())
                                    .map(move |i| format!("{}{n}", pool[(start + i) % pool.len()]))
                            })
                            .find(|n| !used.contains(&n.to_lowercase()));
                        if expected.as_ref() == Some(&name) {
                            let fresh = pick(kana, &seed, &taken);
                            taken.insert(fresh.to_lowercase());
                            names.insert(key, fresh);
                            changed = true;
                        }
                    }
                    used.insert(name.to_lowercase());
                }
                drop(stmt);
                if changed {
                    tx.execute(
                        "UPDATE ui_state SET member_names=?2 WHERE thread_id=?1",
                        params![thread, serde_json::to_string(&names)?],
                    )?;
                    tx.execute(
                        "INSERT INTO changes(tbl,row,thread_id,at) VALUES ('ui_state',?1,?1,?2)",
                        params![thread, millis()],
                    )?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Gives the agent `key` its name, once, and says what it is called. An assistant's own
    /// conversation is led by the assistant, which has a name already.
    pub fn christen(&self, thread: &str, key: &str) -> Result<Option<String>> {
        let key = key.to_lowercase();
        // Serialize the choice too: concurrent helpers can land on the same candidate.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let names = self.stored_names(thread)?;
        if let Some(name) = names.get(&key) {
            return Ok(Some(name.clone()).filter(|name| !name.is_empty()));
        }
        let assistant = key == LEAD
            && self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM residents WHERE thread_id=?1)",
                [thread],
                |r| r.get(0),
            )?;
        if assistant {
            return Ok(None);
        }
        let words: String = self.connection.query_row(
            "SELECT COALESCE((SELECT title FROM threads WHERE id=?1),'') ||
                COALESCE((SELECT group_concat(text) FROM (SELECT text FROM items
                          WHERE thread_id=?1 AND kind='user_message' ORDER BY id DESC LIMIT 20)),'')",
            [thread],
            |r| r.get(0),
        )?;
        let taken = self.taken_names(thread, &names)?;
        let name = pick(japanese(&words), &format!("{thread}{key}"), &taken);
        self.connection.execute(
            "INSERT INTO ui_state (thread_id, member_names, name_version) VALUES (?1,json_object(?2,?3),1)
             ON CONFLICT(thread_id) DO UPDATE SET
                 name_version=1, member_names=json_patch(json_object(?2,?3),ui_state.member_names)",
            params![thread, key, name],
        )?;
        self.connection.execute(
            "INSERT INTO changes(tbl,row,thread_id,at) VALUES ('ui_state',?1,?1,?2)",
            params![thread, millis()],
        )?;
        tx.commit()?;
        Ok(Some(name))
    }

    pub(super) fn christen_seat(&self, seat: &str) -> Result<()> {
        let found: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT t.thread_id, COALESCE(s.member, CASE WHEN s.lead THEN 'lead' END, '')
                 FROM seats s JOIN turns t ON t.id=s.turn_id WHERE s.id=?1",
                [seat],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((thread, key)) = found.filter(|(_, key)| !key.is_empty()) {
            self.christen(&thread, &key)?;
        }
        Ok(())
    }

    /// Names whoever joined before there were names, or under an older Orochi.
    pub(super) fn christen_all(&self) -> Result<()> {
        self.upgrade_numbered_names()?;
        let nameless: Vec<(String, String)> = self
            .connection
            .prepare(
                "SELECT thread_id, key FROM (
                    SELECT t.thread_id, COALESCE(lower(s.member), CASE WHEN s.lead THEN 'lead' END) AS key,
                           min(s.started_at) AS joined
                    FROM seats s JOIN turns t ON t.id=s.turn_id GROUP BY 1,2) k
                 WHERE key IS NOT NULL
                   AND NOT (key='lead' AND EXISTS (SELECT 1 FROM residents r WHERE r.thread_id=k.thread_id))
                   AND NOT EXISTS (SELECT 1 FROM ui_state u, json_each(u.member_names) a
                                   WHERE u.thread_id=k.thread_id AND a.key=k.key)
                 ORDER BY joined",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (thread, key) in nameless {
            self.christen(&thread, &key)?;
        }
        Ok(())
    }
}

/// `ミナ · server`: a name never stands without the role it goes with.
pub fn label(name: Option<&str>, key: &str) -> String {
    match name.filter(|name| !name.is_empty()) {
        Some(name) => format!("{name} · {key}"),
        None => key.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_teams_have_distinct_unnumbered_names_in_both_languages() {
        for kana in [true, false] {
            let mut taken = HashSet::new();
            for n in 0..512 {
                let name = pick(kana, &format!("helper-{n}"), &taken);
                assert_eq!(japanese(&name), kana);
                assert!(!name.chars().any(char::is_numeric), "{name}");
                assert!(taken.insert(name.to_lowercase()));
            }
        }
    }

    #[test]
    fn upgrade_replays_old_allocations_and_leaves_custom_names_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Activity::open(dir.path(), 30).unwrap();
        store.project("proj", dir.path()).unwrap();
        let id = store
            .create_thread(
                "proj",
                dir.path(),
                None,
                "repo",
                crate::activity::Origin::Desktop,
                &Default::default(),
                "ask",
            )
            .unwrap();
        let mut entries = vec![r#""custom":"ミナ2""#.to_string()];
        for (i, name) in KANA.iter().enumerate() {
            entries.push(format!(r#""key{i}":"{name}""#));
        }
        let first = KANA[hash(&format!("{id}editor")) % KANA.len()];
        let first = if first == "ミナ" { KANA[1] } else { first };
        entries.push(format!(r#""editor":"{first}2""#));
        entries.push(r#""custom2":"ラン87""#.to_string());
        entries.reverse();
        store
            .connection
            .execute(
                "INSERT INTO ui_state(thread_id,member_names) VALUES (?1,?2)
          ON CONFLICT(thread_id) DO UPDATE SET member_names=excluded.member_names,name_version=0",
                params![id, format!("{{{}}}", entries.join(","))],
            )
            .unwrap();
        store.upgrade_numbered_names().unwrap();
        let names = store.given_names(&id).unwrap();
        assert!(!names["editor"].chars().any(char::is_numeric));
        assert_eq!(names["custom"], "ミナ2");
        assert_eq!(names["custom2"], "ラン87");
        assert_eq!(names["key0"], "ミナ");
        store.upgrade_numbered_names().unwrap();
        assert_eq!(store.given_names(&id).unwrap(), names);
    }
}
