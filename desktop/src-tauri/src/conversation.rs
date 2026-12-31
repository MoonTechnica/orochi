//! One conversation as a phone reads it (`/rpc/conversation`): only what it draws, and after the
//! first time only what changed. The window reads the store on the same machine and does not
//! need this; a phone fetched up to ten megabytes, uncompressed, on every change.
use crate::view::Client;
use anyhow::Result;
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

struct Version {
    cursor: i64,
    thread: String,
    id: String,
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

/// The conversation, or what changed in it since `have`. `base` names the version the answer
/// builds on; without one it is the whole. A part that did not change is null.
pub fn read(client: &Client, told: &mut Told, id: &str, have: Option<&str>) -> Result<Value> {
    let base = have.and_then(|have| told.0.iter().find(|v| v.thread == id && v.id == have));
    // Use the same transactional change feed as the window. A missing row has
    // no payload in that feed, so reconcile counts before reusing any hashes.
    let Some(mut update) = client.thread_since(id, base.map(|b| b.cursor))? else {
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
            let Some(all) = client.thread_since(id, None)? else {
                return Ok(Value::Null);
            };
            update = all;
        }
    }
    // An unchanged poll shares both the index and its digest with the previous read.
    let delta = base.filter(|_| update.base.is_some());
    let mut hashes = delta.map(|v| Arc::clone(&v.items)).unwrap_or_default();
    let thread = update.thread;
    let said = client.room(id)?;
    let members = client.members(id)?;
    let mut changed = Vec::new();
    for item in thread.items {
        let seq = item.seq;
        let clipped = item.clipped.is_some();
        let mut value = serde_json::to_value(item)?;
        if clipped {
            value["clipped"] = json!(true);
        }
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
