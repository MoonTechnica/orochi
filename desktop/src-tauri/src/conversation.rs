//! One conversation as a phone reads it (`/rpc/conversation`): only what it draws, and after the
//! first time only what changed. The window reads the store on the same machine and does not
//! need this; a phone fetched up to ten megabytes, uncompressed, on every change.
use crate::view::Client;
use anyhow::Result;
use orochi::activity::Span;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

/// What a folded row shows of a call. The rest is `item`, asked for when the row is opened.
const OUTPUT_CHARS: usize = 2_000;
const LABEL_CHARS: usize = 400;
/// Versions remembered over every conversation and phone. One forgotten is answered whole.
const VERSIONS: usize = 32;
/// A conversation is first given at its newest turns, as few as hold this many rows, and the
/// turns before are asked for as they are scrolled to. Given whole, one of forty-five thousand
/// rows was 40 MB and a phone that could not take it in fifteen seconds showed it offline.
const TAIL_ROWS: usize = 400;

struct Version {
    cursor: i64,
    thread: String,
    id: String,
    /// The first turn this version was told from, and the row it was cut at; what changed is
    /// read from there on.
    from: Option<i64>,
    from_seq: Option<i64>,
    items: Arc<BTreeMap<i64, u64>>,
    item_digest: u64,
    said: Vec<u64>,
    seats: u64,
    files: u64,
    members: u64,
}

/// What phones were last told, as hashes: enough to say what changed, and no content.
#[derive(Default)]
pub struct Told(VecDeque<Version>);

fn clip(text: &mut String, limit: usize) -> bool {
    match text.char_indices().nth(limit) {
        Some((at, _)) => {
            text.truncate(at);
            true
        }
        None => false,
    }
}

/// Takes out of an item's data what neither the window nor a phone draws: a call's raw input
/// (but for the file it names) and output, and the list of an agent's own commands.
pub fn undrawn(kind: &str, data: &mut Value) {
    if kind == "commands" {
        *data = Value::Null;
    }
    let Some(data) = data
        .as_object_mut()
        .filter(|_| matches!(kind, "tool_call" | "thought"))
    else {
        return;
    };
    data.remove("raw_output");
    if let Some(input) = data.remove("raw_input") {
        let named: serde_json::Map<String, Value> = ["file_path", "path"]
            .into_iter()
            .filter_map(|key| Some((key.to_owned(), json!(input.get(key)?.as_str()?))))
            .collect();
        if !named.is_empty() {
            data.insert("raw_input".into(), Value::Object(named));
        }
    }
}

/// Clip before serialization for both the phone and the window. A long
/// conversation can hold 30 MB of tool output nobody has unfolded.
pub fn beginning(item: &mut orochi::activity::ItemRow) {
    if let Some(data) = &mut item.data {
        undrawn(&item.kind, data);
    }
    if !matches!(item.kind.as_str(), "tool_call" | "thought") {
        return;
    }
    let lines = item.text.split('\n').count();
    let mut clipped = clip(&mut item.text, OUTPUT_CHARS);
    if let Some(Value::Object(data)) = &mut item.data {
        for key in ["title", "detail"] {
            if let Some(Value::String(text)) = data.get_mut(key) {
                clipped |= clip(text, LABEL_CHARS);
            }
        }
    }
    item.clipped = clipped.then_some(lines);
}

/// A step far back in what is read whole, without what it printed: one turn of nine thousand
/// rows was all steps, each with the beginning of its output, and none of them unfolded. The
/// row is marked as cut, so opening it reads the words (`item`).
pub fn without_output(item: &mut orochi::activity::ItemRow) {
    if matches!(item.kind.as_str(), "tool_call" | "thought") && !item.text.is_empty() {
        let lines = item
            .clipped
            .unwrap_or_else(|| item.text.split('\n').count());
        item.text.clear();
        item.clipped = Some(lines);
    }
}

fn hash(value: &impl Serialize) -> Result<u64> {
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(value)?.hash(&mut hasher);
    Ok(hasher.finish())
}

fn drawn(item: orochi::activity::ItemRow) -> Result<Value> {
    let clipped = item.clipped.is_some();
    let mut value = serde_json::to_value(item)?;
    if clipped {
        value["clipped"] = json!(true);
    }
    Ok(value)
}

/// The turns before the turn with ordinal `before` (and that turn's rows ahead of
/// `before_seq`, where it was cut there), as few of the newest as hold `TAIL_ROWS` rows: what
/// a phone asks for when the top of what it holds is reached.
pub fn earlier(client: &Client, id: &str, before: i64, before_seq: Option<i64>) -> Result<Value> {
    let span = Span {
        before: Some(before),
        before_seq,
        tail: Some(TAIL_ROWS),
        ..Span::default()
    };
    let Some(update) = client.thread_span(id, None, span)? else {
        return Ok(Value::Null);
    };
    let items = update
        .thread
        .items
        .into_iter()
        .map(drawn)
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "items": items,
        "from": update.from,
        "from_seq": update.from_seq,
        "earlier": update.earlier,
    }))
}

/// The conversation, or what changed in it since `have`. `base` names the version the answer
/// builds on; without one it is the newest turns (`from` and `earlier` say where they begin
/// and whether anything lies before). A part that did not change is null.
pub fn read(client: &Client, told: &mut Told, id: &str, have: Option<&str>) -> Result<Value> {
    let base = have.and_then(|have| told.0.iter().find(|v| v.thread == id && v.id == have));
    let span = match base {
        Some(base) => Span {
            from: base.from,
            from_seq: base.from_seq,
            ..Span::default()
        },
        None => Span {
            tail: Some(TAIL_ROWS),
            ..Span::default()
        },
    };
    // Use the same transactional change feed as the window. A missing row has
    // no payload in that feed, so reconcile counts before reusing any hashes.
    let Some(mut update) = client.thread_span(id, base.map(|b| b.cursor), span)? else {
        return Ok(Value::Null);
    };
    if let Some(prior) = base.filter(|_| update.base.is_some()) {
        let added = update
            .thread
            .items
            .iter()
            .filter(|i| !prior.items.contains_key(&i.seq))
            .count();
        if prior.items.len() + added != update.count as usize {
            let Some(all) = client.thread_span(id, None, span)? else {
                return Ok(Value::Null);
            };
            update = all;
        }
    }
    // An unchanged poll shares both the index and its digest with the previous read.
    let delta = base.filter(|_| update.base.is_some());
    let mut hashes = delta.map(|v| Arc::clone(&v.items)).unwrap_or_default();
    let (from, from_seq, earlier) = (update.from, update.from_seq, update.earlier);
    let thread = update.thread;
    let said = client.room(id)?;
    let members = client.members(id)?;
    let mut changed = Vec::new();
    for item in thread.items {
        let seq = item.seq;
        let value = drawn(item)?;
        let digest = hash(&value)?;
        if hashes.get(&seq) != Some(&digest) {
            Arc::make_mut(&mut hashes).insert(seq, digest);
        }
        if base.is_none_or(|b| b.items.get(&seq) != Some(&digest)) {
            changed.push(value);
        }
    }
    let item_digest = if let Some(v) = delta.filter(|v| Arc::ptr_eq(&v.items, &hashes)) {
        v.item_digest
    } else {
        let mut hasher = DefaultHasher::new();
        hashes.hash(&mut hasher);
        hasher.finish()
    };
    let mut now = Version {
        item_digest,
        cursor: update.cursor,
        thread: id.to_owned(),
        id: String::new(),
        from,
        from_seq,
        items: hashes,
        said: said.iter().map(hash).collect::<Result<_>>()?,
        seats: hash(&thread.seats)?,
        files: hash(&thread.files)?,
        members: hash(&members)?,
    };
    let mut hasher = DefaultHasher::new();
    now.item_digest.hash(&mut hasher);
    (&now.said, now.seats, now.files, now.members).hash(&mut hasher);
    now.id = format!("{:016x}", hasher.finish());

    let gone: Vec<i64> = base
        .filter(|_| delta.is_none())
        .iter()
        .flat_map(|b| b.items.keys())
        .filter(|seq| !now.items.contains_key(seq))
        .copied()
        .collect();
    let kept = base.map_or(0, |b| {
        b.said
            .iter()
            .zip(&now.said)
            .take_while(|(a, b)| a == b)
            .count()
    });
    let answer = json!({
        "version": now.id,
        "base": base.map(|b| &b.id),
        "thread": thread.thread,
        "running_turn": thread.running_turn,
        "level": thread.level,
        "from": from,
        "from_seq": from_seq,
        "earlier": earlier,
        "items": changed,
        "gone": gone,
        "said_kept": kept,
        "said": said[kept..],
        "seats": base.is_none_or(|b| b.seats != now.seats).then_some(&thread.seats),
        "files": base.is_none_or(|b| b.files != now.files).then_some(&thread.files),
        "members": base.is_none_or(|b| b.members != now.members).then_some(&members),
    });
    told.0.retain(|v| v.thread != id || v.id != now.id);
    told.0.push_front(now);
    told.0.truncate(VERSIONS);
    Ok(answer)
}
