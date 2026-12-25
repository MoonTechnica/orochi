//! One conversation as a phone reads it (`/rpc/conversation`): only what it draws, and after the
//! first time only what changed. The window reads the store on the same machine and does not
//! need this; a phone fetched up to ten megabytes, uncompressed, on every change.
use crate::view::Client;
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

/// What a folded row shows of a call. The rest is `item`, asked for when the row is opened.
const OUTPUT_CHARS: usize = 2_000;
const LABEL_CHARS: usize = 400;
/// Versions remembered over every conversation and phone. One forgotten is answered whole.
const VERSIONS: usize = 32;

struct Version {
    thread: String,
    id: String,
    items: HashMap<i64, u64>,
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

/// An item without what no phone draws: a call's raw input and output (its text and detail are
/// drawn), and the list of an agent's own commands.
fn slim(item: &mut Value) {
    let kind = item["kind"].as_str().unwrap_or_default().to_owned();
    undrawn(&kind, &mut item["data"]);
    if !matches!(kind.as_str(), "tool_call" | "thought") {
        return;
    }
    let mut clipped = false;
    if let Some(Value::String(text)) = item.get_mut("text") {
        clipped |= clip(text, OUTPUT_CHARS);
    }
    if let Some(Value::Object(data)) = item.get_mut("data") {
        for key in ["title", "detail"] {
            if let Some(Value::String(text)) = data.get_mut(key) {
                clipped |= clip(text, LABEL_CHARS);
            }
        }
    }
    if clipped {
        item["clipped"] = json!(true);
    }
}

/// The same for the window, which keeps every row of the conversations it has open: a long one
/// was 30 MB of tool output nobody had unfolded, and the page held it more than once.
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

fn hash(value: &impl Serialize) -> Result<u64> {
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(value)?.hash(&mut hasher);
    Ok(hasher.finish())
}

/// The conversation, or what changed in it since `have`. `base` names the version the answer
/// builds on; without one it is the whole. A part that did not change is null.
pub fn read(client: &Client, told: &mut Told, id: &str, have: Option<&str>) -> Result<Value> {
    let Some(thread) = client.thread(id)? else {
        return Ok(Value::Null);
    };
    let said = client.room(id)?;
    let members = client.members(id)?;
    let mut items = Vec::with_capacity(thread.items.len());
    for item in &thread.items {
        let mut value = serde_json::to_value(item)?;
        slim(&mut value);
        items.push((item.seq, hash(&value)?, value));
    }
    let mut now = Version {
        thread: id.to_owned(),
        id: String::new(),
        items: items.iter().map(|(seq, hash, _)| (*seq, *hash)).collect(),
        said: said.iter().map(hash).collect::<Result<_>>()?,
        seats: hash(&thread.seats)?,
        files: hash(&thread.files)?,
        members: hash(&members)?,
    };
    let mut hasher = DefaultHasher::new();
    items
        .iter()
        .for_each(|(seq, h, _)| (seq, h).hash(&mut hasher));
    (&now.said, now.seats, now.files, now.members).hash(&mut hasher);
    now.id = format!("{:016x}", hasher.finish());

    let base = have.and_then(|have| told.0.iter().find(|v| v.thread == id && v.id == have));
    let gone: Vec<i64> = base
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
    let changed: Vec<Value> = items
        .into_iter()
        .filter(|(seq, hash, _)| base.is_none_or(|b| b.items.get(seq) != Some(hash)))
        .map(|(_, _, value)| value)
        .collect();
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
