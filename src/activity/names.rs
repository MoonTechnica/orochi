//! What the person calls each agent of a conversation: a short given name, picked when the agent
//! joins and never changed by Orochi afterwards. The agent's own key (`server`, or `lead`) stays
//! what the mailbox and the agents use, and says the role beside the name.
use super::{Activity, millis};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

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

/// A name from the pool that `taken` does not hold, starting at a place of this agent's own so
/// that conversations do not all open with the same person.
fn pick(pool: &[&str], seed: &str, taken: impl Fn(&str) -> bool) -> String {
    let start = seed
        .bytes()
        .fold(7usize, |n, b| n.wrapping_mul(31).wrapping_add(b.into()))
        % pool.len();
    let order = || (0..pool.len()).map(|n| pool[(start + n) % pool.len()]);
    order()
        .map(str::to_owned)
        .chain((2..).flat_map(|n| order().map(move |name| format!("{name}{n}"))))
        .find(|name| !taken(name))
        .expect("the numbered names do not end")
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

    /// Gives the agent `key` its name, once, and says what it is called. An assistant's own
    /// conversation is led by the assistant, which has a name already.
    pub fn christen(&self, thread: &str, key: &str) -> Result<Option<String>> {
        let key = key.to_lowercase();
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
        let members: Vec<String> = self
            .connection
            .prepare(
                "SELECT DISTINCT lower(s.member) FROM seats s JOIN turns t ON t.id=s.turn_id
                 WHERE t.thread_id=?1 AND s.member IS NOT NULL",
            )?
            .query_map([thread], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let pool = if japanese(&words) { KANA } else { LATIN };
        let name = pick(pool, &format!("{thread}{key}"), |name| {
            let name = name.to_lowercase();
            names.values().any(|n| n.to_lowercase() == name) || members.contains(&name)
        });
        // Another process may have named it meanwhile: the first name stands.
        self.connection.execute(
            "INSERT INTO ui_state (thread_id, member_names) VALUES (?1,json_object(?2,?3))
             ON CONFLICT(thread_id) DO UPDATE SET
                 member_names=json_patch(json_object(?2,?3),ui_state.member_names)",
            params![thread, key, name],
        )?;
        self.connection.execute(
            "INSERT INTO changes(tbl,row,thread_id,at) VALUES ('ui_state',?1,?1,?2)",
            params![thread, millis()],
        )?;
        Ok(self.stored_names(thread)?.remove(&key))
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
