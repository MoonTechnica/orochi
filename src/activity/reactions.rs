//! Reactions on the person's messages and on the team's posts, as in a chat (the user's request 2026-12-26: after
//! sending there was a stretch with nothing to say the message had been taken). Kept in the
//! message's own item (`data.reactions`), so every client that reads items has them and an
//! update travels as the item's. Orochi marks a message seen itself; an agent adds its own with
//! the mailbox's `react`.
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// What Orochi puts on a message the moment its host takes it, and whoever answers it after.
pub const SEEN: &str = "👀";
/// Who reacted when it was Orochi and no agent.
pub const OROCHI: &str = "orochi";
const MOST: usize = 12;

/// A short run of symbols and nothing that reads as words: this is shown under the person's
/// message, and an agent's sentence does not belong there.
pub fn valid(emoji: &str) -> bool {
    let count = emoji.chars().count();
    (1..=8).contains(&count)
        && emoji
            .chars()
            .all(|c| !c.is_ascii() && !c.is_alphabetic() && !c.is_control() && !c.is_whitespace())
}

/// The person's message that began `turn`.
pub fn said_in(connection: &Connection, turn: &str) -> Result<Option<i64>> {
    Ok(connection
        .query_row(
            "SELECT id FROM items INDEXED BY items_said
             WHERE turn_id=?1 AND kind='user_message' ORDER BY id LIMIT 1",
            [turn],
            |r| r.get(0),
        )
        .optional()?)
}

/// Adds one reaction to a message. The same one from the same hand is kept once, and Orochi's
/// own mark gives way to the same mark from whoever took the message. `Ok(false)` where nothing
/// changed.
pub fn add(connection: &Connection, item: i64, emoji: &str, by: &str) -> Result<bool> {
    if !valid(emoji) {
        bail!("a reaction is one emoji, such as 👀 👍 ✅ 🙏 🎉");
    }
    let Some(data) = connection
        .query_row(
            "SELECT data FROM items WHERE id=?1 AND kind='user_message'",
            [item],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let mut data = data
        .and_then(|d| serde_json::from_str::<Value>(&d).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let mut all = data["reactions"].as_array().cloned().unwrap_or_default();
    if all.iter().any(|r| r["emoji"] == emoji && r["by"] == by) {
        return Ok(false);
    }
    if by == OROCHI && all.iter().any(|r| r["emoji"] == emoji) {
        return Ok(false);
    }
    all.retain(|r| !(r["emoji"] == emoji && r["by"] == OROCHI));
    if all.len() >= MOST {
        return Ok(false);
    }
    let at = super::millis();
    all.push(json!({"emoji": emoji, "by": by, "at": at}));
    data["reactions"] = Value::Array(all);
    connection.execute(
        "UPDATE items SET data=?2, updated_at=?3 WHERE id=?1",
        params![item, data.to_string(), at],
    )?;
    Ok(true)
}

/// An agent's reaction to the person's newest message in the conversation it works in, under
/// the name the conversation knows it by. `Ok(None)` where it works in no recorded conversation
/// or the person has said nothing there.
pub fn by_peer(
    connection: &Connection,
    peer: &str,
    emoji: &str,
    post: Option<i64>,
) -> Result<Option<String>> {
    if !valid(emoji) {
        bail!("a reaction is one emoji, such as 👀 👍 ✅ 🙏 🎉");
    }
    let Some((thread, by)) = connection
        .query_row(
            "SELECT t.thread_id, CASE WHEN COALESCE(s.member,'')<>'' THEN s.member
                      WHEN s.lead=1 THEN 'lead' ELSE s.role END
             FROM attempts a JOIN seats s ON s.id=a.seat_id JOIN turns t ON t.id=s.turn_id
             WHERE a.peer_id=?1 ORDER BY a.started_at DESC LIMIT 1",
            [peer],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    if let Some(post) = post {
        return Ok(on_post(connection, &thread, post, emoji, &by)?.then_some(by));
    }
    let Some(item) = connection
        .query_row(
            "SELECT i.id FROM items i JOIN turns t ON t.id=i.turn_id
             WHERE i.thread_id=?1 AND i.kind='user_message' AND t.origin IS NULL
             ORDER BY i.id DESC LIMIT 1",
            [&thread],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    add(connection, item, emoji, &by)?;
    Ok(Some(by))
}

/// One reaction on a post of this conversation's room, never on another
/// conversation's. `Ok(false)` where there is no such post.
fn on_post(
    connection: &Connection,
    thread: &str,
    post: i64,
    emoji: &str,
    by: &str,
) -> Result<bool> {
    let Some(kept) = connection
        .query_row(
            "SELECT reactions FROM messages WHERE id=?1 AND thread_id=?2",
            params![post, thread],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let mut all = kept
        .and_then(|k| serde_json::from_str::<Vec<Value>>(&k).ok())
        .unwrap_or_default();
    if all.len() >= MOST || all.iter().any(|r| r["emoji"] == emoji && r["by"] == by) {
        return Ok(true);
    }
    all.push(json!({"emoji": emoji, "by": by, "at": super::millis()}));
    connection.execute(
        "UPDATE messages SET reactions=?2 WHERE id=?1",
        params![post, Value::Array(all).to_string()],
    )?;
    Ok(true)
}

impl super::Activity {
    /// Marks the person's message of `turn` as seen by `by`. Never an error worth stopping for.
    pub fn seen(&self, turn: &str, by: &str) {
        let done = said_in(&self.connection, turn).and_then(|item| match item {
            Some(item) => add(&self.connection, item, SEEN, by),
            None => Ok(false),
        });
        if let Err(error) = done {
            tracing::debug!(%error, "a message could not be marked as seen");
        }
    }
}
