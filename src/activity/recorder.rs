//! Turns the one event stream Orochi already has into rows.
//!
//! It is a **tee**, not a replacement: every event is forwarded to whoever asked for it (the
//! console's screen, the gateway, a collaboration turn) exactly as before, and a copy is
//! written down on the way past. A failure to write never fails a turn — the work is what
//! matters, and a store that cannot be written degrades to the behavior Orochi had before one
//! existed.
use super::{Activity, ItemKind, SeatState, Shared};
use crate::acp::{EventSink, ExecutionEvent, Progress, ToolUpdate};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Streamed text is flushed no more often than this. A token at a time would be one
/// transaction per token; a reader polling at 100 ms cannot see the difference.
const FLUSH: Duration = Duration::from_millis(80);

/// Where a recorder is writing: one seat of one turn, and the attempt currently filling it.
pub struct Seat {
    pub thread: String,
    pub turn: String,
    pub seat: String,
    pub attempt: Option<String>,
}

impl From<&super::SeatRef> for Seat {
    fn from(seat: &super::SeatRef) -> Self {
        Self {
            thread: seat.thread.clone(),
            turn: seat.turn.clone(),
            seat: seat.seat.clone(),
            attempt: None,
        }
    }
}

/// The open `agent_message` row and what has not been written to it yet.
#[derive(Default)]
struct Stream {
    item: Option<i64>,
    /// The `messageId` the open row belongs to, when the agent sends one.
    message_id: Option<String>,
    buffer: String,
    since: Option<Instant>,
}

/// Which attempt the rows being written belong to. It is shared rather than sent down the
/// event channel because the scheduler only ever changes it at a quiet point — the previous
/// attempt's client has been stopped and the next one has not been prompted — so there is no
/// event in flight to attribute to the wrong attempt.
type Current = Arc<Mutex<Option<String>>>;

pub struct Recorder {
    store: Shared,
    place: Seat,
    current: Current,
    thinking: bool,
    /// The scheduler closes a managed seat after all checks and handoffs.
    managed: bool,
    message: Stream,
    thought: Stream,
    /// The tail of what the agent said this stretch, read for the pictures and recordings it
    /// names when the stretch ends.
    reply: String,
}

impl Recorder {
    pub fn new(store: Shared, place: Seat, thinking: bool) -> Self {
        let current = Arc::new(Mutex::new(place.attempt.clone()));
        Self {
            store,
            place,
            current,
            thinking,
            managed: false,
            message: Stream::default(),
            thought: Stream::default(),
            reply: String::new(),
        }
    }

    pub fn seat(&self) -> &str {
        &self.place.seat
    }

    /// Records one event. The connection is locked **once** here and handed down: taking the
    /// guard again inside would deadlock a plain mutex, and a deadlock here hangs every agent
    /// this recorder is writing for. Errors are swallowed on purpose: see the module note.
    pub fn record(&mut self, event: &ExecutionEvent) {
        let shared = self.store.clone();
        let db = shared.lock().expect("activity store");
        let current = self.current.lock().expect("recorder attempt").clone();
        if current != self.place.attempt {
            // A failover: whatever the previous attempt was streaming ends with it.
            self.finish_streams(&db);
            self.place.attempt = current;
        }
        if let Err(error) = self.write(&db, event) {
            tracing::debug!(%error, "activity not recorded");
        }
    }

    fn write(&mut self, db: &Activity, event: &ExecutionEvent) -> anyhow::Result<()> {
        match event {
            ExecutionEvent::Text(chunk, id) => {
                // A different `messageId` is a different message, even mid-stream; without
                // one, a contiguous run of chunks is one message.
                if self.message.item.is_some()
                    && id.is_some()
                    && self.message.message_id.as_deref() != id.as_deref()
                {
                    self.close(db, true)?;
                }
                self.message.message_id.clone_from(id);
                if self.reply.len() < 16 * 1024 {
                    self.reply.push_str(chunk);
                }
                self.stream(db, true, chunk)?;
            }
            ExecutionEvent::Finished => {
                self.finish_streams(db);
                if !self.managed {
                    self.seat_state(db, SeatState::Done)?;
                }
            }
            ExecutionEvent::Permission(..) => self.seat_state(db, SeatState::Asking)?,
            ExecutionEvent::Progress(progress) => self.progress(db, progress)?,
        }
        Ok(())
    }

    fn progress(&mut self, db: &Activity, progress: &Progress) -> anyhow::Result<()> {
        match progress {
            Progress::Media(reference) => {
                self.finish_streams(db);
                self.media(db, std::slice::from_ref(reference))?;
            }
            Progress::Named(uri) => {
                self.finish_streams(db);
                let references = self.named_files(db, uri);
                self.media(db, &references)?;
            }
            Progress::Thinking(text) => {
                if self.thinking {
                    self.close(db, true)?;
                    self.stream(db, false, text)?;
                }
            }
            Progress::Tool(update) => {
                self.finish_streams(db);
                self.tool(db, update)?;
            }
            Progress::Plan(entries) => {
                let entries: Vec<_> = entries
                    .iter()
                    .map(|(status, content)| json!({"status": status, "content": content}))
                    .collect();
                self.item(db, ItemKind::Plan, None, None, "", Some(&json!(entries)))?;
            }
            Progress::Route {
                agent,
                provider,
                model,
                reasoning,
                resumed,
            } => {
                self.item(
                    db,
                    ItemKind::Route,
                    None,
                    None,
                    "",
                    Some(&json!({"agent": agent, "provider": provider.to_string(),
                        "model": model, "reasoning": reasoning, "resumed": resumed})),
                )?;
                self.seat_state(db, SeatState::Working)?;
            }
            Progress::Unavailable { agent, error } => {
                self.item(
                    db,
                    ItemKind::Unavailable,
                    None,
                    None,
                    error,
                    Some(&json!({ "agent": agent })),
                )?;
            }
            Progress::Note(text) | Progress::Again(text) => {
                self.item(db, ItemKind::Note, None, None, text, None)?;
            }
            // The person's words, said into the turn that was running: theirs, where they
            // landed. Another agent's are its own thread's, so only that they came is kept.
            Progress::Steered {
                from: None, text, ..
            } => {
                self.finish_streams(db);
                self.item(
                    db,
                    ItemKind::UserMessage,
                    None,
                    None,
                    text,
                    Some(&serde_json::json!({"steered": true})),
                )?;
            }
            Progress::Steered {
                from: Some(from), ..
            } => {
                self.item(
                    db,
                    ItemKind::Note,
                    None,
                    None,
                    &format!("handed a message from {from} while working"),
                    None,
                )?;
            }
            Progress::Stage(stage) => {
                self.item(db, ItemKind::Stage, None, None, stage.key(), None)?;
            }
            Progress::Checking {
                name,
                index,
                total,
                timeout_secs,
            } => {
                self.item(
                    db,
                    ItemKind::Stage,
                    None,
                    None,
                    "checking",
                    Some(&json!({"name": name, "index": index, "total": total, "timeout_secs": timeout_secs})),
                )?;
                self.seat_state(db, SeatState::Checking)?;
            }
            Progress::Attempt {
                outcome,
                checks,
                owed,
                error,
                usage,
                output,
            } => {
                self.finish_streams(db);
                // A failed check's last lines, beside its result: the first thing a reviewer
                // wants, and the one place check output is kept.
                let checks: Vec<_> = checks
                    .iter()
                    .map(|check| {
                        let mut value = json!(check);
                        if let Some(tail) = output.get(&check.name) {
                            value["tail"] = json!(tail);
                        }
                        value
                    })
                    .collect();
                self.item(
                    db,
                    ItemKind::Checks,
                    None,
                    None,
                    "",
                    Some(&json!({"outcome": outcome, "checks": checks, "owed": owed,
                        "error": error, "usage": usage})),
                )?;
            }
            Progress::Mode(mode) => {
                self.item(
                    db,
                    ItemKind::Mode,
                    None,
                    None,
                    "",
                    Some(&json!({"mode": mode})),
                )?;
            }
            Progress::Context { used, size } => {
                self.item(
                    db,
                    ItemKind::Context,
                    None,
                    None,
                    "",
                    Some(&json!({"used": used, "size": size})),
                )?;
            }
            Progress::Commands(commands) => {
                let commands: Vec<_> = commands
                    .iter()
                    .map(|(name, description)| json!({"name": name, "description": description}))
                    .collect();
                self.item(
                    db,
                    ItemKind::Commands,
                    None,
                    None,
                    "",
                    Some(&json!(commands)),
                )?;
            }
            // A title the agent offered, which the user's own name for the thread outranks.
            Progress::Info(title) => db.title(&self.place.thread, title, false)?,
            // A member's seat is a row of its own already; this is for whoever draws seats.
            Progress::Member { .. } => {}
            Progress::Other(value) => {
                self.item(db, ItemKind::Acp, None, None, "", Some(value))?;
            }
        }
        Ok(())
    }

    /// One row per tool call, found again by its ACP id so an update merges into the call it
    /// belongs to. Diffs become patches under it.
    fn tool(&mut self, db: &Activity, update: &ToolUpdate) -> anyhow::Result<()> {
        let Some(attempt) = self.place.attempt.clone() else {
            return Ok(());
        };
        let raw = |value: &Option<serde_json::Value>| {
            value.as_ref().map(|v| {
                let text = v.to_string();
                if text.len() > super::MAX_RAW {
                    json!({"truncated": true})
                } else {
                    v.clone()
                }
            })
        };
        // Only what this update carried: a field it left out keeps the value the call already
        // had, which is the protocol's rule and what `Activity::update_tool` merges by.
        let mut data = serde_json::Map::new();
        let mut set = |key: &str, value: Option<serde_json::Value>| {
            if let Some(value) = value {
                data.insert(key.into(), value);
            }
        };
        set("title", update.title.clone().map(Into::into));
        set("tool_kind", update.kind.clone().map(Into::into));
        set("detail", update.detail.clone().map(Into::into));
        set(
            "locations",
            (!update.locations.is_empty()).then(|| {
                update
                    .locations
                    .iter()
                    .map(|(path, line)| json!({"path": path, "line": line}))
                    .collect::<Vec<_>>()
                    .into()
            }),
        );
        set("raw_input", raw(&update.raw_input));
        set("raw_output", raw(&update.raw_output));
        set("parent", update.parent.clone().map(Into::into));
        set("tool_name", update.tool_name.clone().map(Into::into));
        set("subagent", update.subagent.then_some(true.into()));
        let data = serde_json::Value::Object(data);
        // Bound first: a guard in a `match` scrutinee lives for the whole match, and the
        // arms below lock again.
        let existing = db.tool_item(&attempt, &update.id)?;
        let item = match existing {
            Some(item) => {
                db.update_tool(
                    item,
                    update.status.as_deref(),
                    update.output.as_deref(),
                    Some(&data.to_string()),
                )?;
                item
            }
            None => db.item(
                &self.place.thread,
                &self.place.turn,
                Some(&attempt),
                ItemKind::ToolCall,
                update.status.as_deref(),
                Some(&update.id),
                update.output.as_deref().unwrap_or_default(),
                Some(&data.to_string()),
            )?,
        };
        for diff in &update.diffs {
            db.patch(
                item,
                &self.place.turn,
                &diff.path,
                diff.old.as_deref(),
                &diff.new,
            )?;
        }
        // What the call returned as pictures, and the media files it touched or named.
        let mut references = update.media.clone();
        let ended = matches!(update.status.as_deref(), Some("completed" | "failed"));
        let ran = if ended { db.command_of(item)? } else { None };
        if let Some((command, cwd, began)) = ran {
            // A call that both began and ended here says nothing of when it began.
            let since = if existing.is_some() {
                began
            } else {
                began - 60_000
            };
            let output = update.output.as_deref().unwrap_or_default();
            #[cfg(unix)]
            if let Some(home) = db.thread_cwd(&self.place.thread) {
                let cwd = cwd.as_deref().unwrap_or(&home);
                crate::leftovers::opened(&command, output, Path::new(cwd), since);
            }
            references.extend(self.made_files(db, &command, output, cwd.as_deref(), since));
        } else if update.status.as_deref() == Some("completed") {
            let mut words = update.output.clone().unwrap_or_default();
            for (path, _) in &update.locations {
                words.push(' ');
                words.push_str(path);
            }
            references.extend(self.named_files(db, &words));
        }
        self.media(db, &references)?;
        if update.status.as_deref() == Some("completed") {
            self.surface(db, &attempt, update)?;
        }
        Ok(())
    }

    /// An interface the call showed (`surface.rs`) is a row of its own, where it was shown;
    /// shown again under the same name in this attempt, it is that row.
    fn surface(&self, db: &Activity, attempt: &str, update: &ToolUpdate) -> anyhow::Result<()> {
        let messages =
            crate::surface::in_result(update.output.as_deref(), update.raw_output.as_ref());
        for message in messages {
            // A media path becomes what was kept of the file, which is what the clients load;
            // a file that is gone, or outside where an agent's words may point, shows nothing.
            let mut files = |named: &str| -> Option<Value> {
                let cwd = db.thread_cwd(&self.place.thread)?;
                let mut roots = crate::media::temp_roots();
                roots.push(db.data_dir().to_path_buf());
                let kept = crate::media::find_paths(named, Path::new(&cwd), &roots)
                    .into_iter()
                    .next()
                    .and_then(|path| {
                        let reference = crate::media::MediaRef {
                            name: path.file_name().map_or_else(
                                || "file".into(),
                                |n| n.to_string_lossy().into_owned(),
                            ),
                            source: crate::media::Source::Path(path),
                        };
                        crate::media::keep(db.data_dir(), &self.place.thread, &reference)
                            .ok()
                            .flatten()
                    })
                    .filter(|kept| db.keep_media(&self.place.thread, kept).is_ok());
                Some(kept.map_or(Value::Null, |kept| json!({ "media": kept })))
            };
            let Ok(shown) = crate::surface::settle(&message, &mut files) else {
                continue;
            };
            let key = format!(
                "surface:{}",
                shown["surfaceId"].as_str().unwrap_or_default()
            );
            let text = crate::surface::plain(&shown);
            let data = shown.to_string();
            match db.tool_item(attempt, &key)? {
                Some(item) => db.replace_item(item, &text, &data)?,
                None => {
                    db.item(
                        &self.place.thread,
                        &self.place.turn,
                        Some(attempt),
                        ItemKind::Surface,
                        Some("completed"),
                        Some(&key),
                        &text,
                        Some(&data),
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Pictures and recordings a command made (`media::made_by`), in the same places.
    fn made_files(
        &self,
        db: &Activity,
        command: &str,
        output: &str,
        cwd: Option<&str>,
        since: i64,
    ) -> Vec<crate::media::MediaRef> {
        let Some(home) = db.thread_cwd(&self.place.thread) else {
            return Vec::new();
        };
        let mut roots = crate::media::temp_roots();
        roots.push(db.data_dir().to_path_buf());
        roots.push(PathBuf::from(&home));
        let cwd = Path::new(cwd.unwrap_or(&home));
        as_references(crate::media::made_by(command, output, cwd, &roots, since))
    }

    /// Media files a piece of text names, inside the places an agent's words may point.
    fn named_files(&self, db: &Activity, text: &str) -> Vec<crate::media::MediaRef> {
        let Some(cwd) = db.thread_cwd(&self.place.thread) else {
            return Vec::new();
        };
        let mut roots = crate::media::temp_roots();
        roots.push(db.data_dir().to_path_buf());
        as_references(crate::media::find_paths(text, Path::new(&cwd), &roots))
    }

    /// Keeps each reference that is media and writes one `media` row for it under the turn.
    /// The same picture twice in one attempt is one row: the key is its hash.
    fn media(
        &mut self,
        db: &Activity,
        references: &[crate::media::MediaRef],
    ) -> anyhow::Result<()> {
        for reference in references {
            let Some(kept) = crate::media::keep(db.data_dir(), &self.place.thread, reference)?
            else {
                continue;
            };
            db.keep_media(&self.place.thread, &kept)?;
            let key = format!("media:{}", kept.sha);
            let data = json!(kept);
            if let Err(error) = db.item(
                &self.place.thread,
                &self.place.turn,
                self.place.attempt.as_deref(),
                ItemKind::Media,
                Some("completed"),
                Some(&key),
                &kept.name,
                Some(&data.to_string()),
            ) {
                tracing::debug!(%error, "media row not written (shown already?)");
            }
        }
        Ok(())
    }

    fn item(
        &self,
        db: &Activity,
        kind: ItemKind,
        status: Option<&str>,
        key: Option<&str>,
        text: &str,
        data: Option<&serde_json::Value>,
    ) -> anyhow::Result<i64> {
        let attempt = self.place.attempt.as_deref();
        let id = db.item(
            &self.place.thread,
            &self.place.turn,
            attempt,
            kind,
            status,
            key,
            text,
            data.map(|d| d.to_string()).as_deref(),
        )?;
        if attempt.is_none() {
            db.item_seat(id, &self.place.seat)?;
        }
        Ok(id)
    }

    fn seat_state(&self, db: &Activity, state: SeatState) -> anyhow::Result<()> {
        db.seat_state(&self.place.seat, state)
    }

    fn stream_of(&mut self, message: bool) -> &mut Stream {
        if message {
            &mut self.message
        } else {
            &mut self.thought
        }
    }

    /// Opens the row if it is not open, buffers the chunk, and writes when the buffer has
    /// been waiting long enough.
    fn stream(&mut self, db: &Activity, message: bool, chunk: &str) -> anyhow::Result<()> {
        if self.stream_of(message).item.is_none() {
            let kind = if message {
                ItemKind::AgentMessage
            } else {
                ItemKind::Thought
            };
            let item = self.item(db, kind, Some("streaming"), None, "", None)?;
            self.stream_of(message).item = Some(item);
            self.stream_of(message).since = Some(Instant::now());
        }
        let stream = self.stream_of(message);
        stream.buffer.push_str(chunk);
        let due = stream.since.is_none_or(|since| since.elapsed() >= FLUSH);
        if due {
            self.flush(db, message)?;
        }
        Ok(())
    }

    fn flush(&mut self, db: &Activity, message: bool) -> anyhow::Result<()> {
        let stream = self.stream_of(message);
        let (Some(item), false) = (stream.item, stream.buffer.is_empty()) else {
            return Ok(());
        };
        let chunk = std::mem::take(&mut stream.buffer);
        stream.since = Some(Instant::now());
        db.append(item, &chunk)
    }

    /// Writes what is buffered and marks the row finished.
    fn close(&mut self, db: &Activity, message: bool) -> anyhow::Result<()> {
        self.flush(db, message)?;
        let stream = self.stream_of(message);
        let item = stream.item.take();
        stream.message_id = None;
        stream.since = None;
        if let Some(item) = item {
            db.item_status(item, "completed")?;
        }
        Ok(())
    }

    fn finish_streams(&mut self, db: &Activity) {
        for message in [true, false] {
            if let Err(error) = self.close(db, message) {
                tracing::debug!(%error, "activity stream not closed");
            }
        }
        if !self.reply.is_empty() {
            let reply = std::mem::take(&mut self.reply);
            let references = self.named_files(db, &reply);
            if let Err(error) = self.media(db, &references) {
                tracing::debug!(%error, "media named in a reply not kept");
            }
        }
    }
}

fn as_references(paths: Vec<PathBuf>) -> Vec<crate::media::MediaRef> {
    paths
        .into_iter()
        .map(|path| crate::media::MediaRef {
            name: path
                .file_name()
                .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned()),
            source: crate::media::Source::Path(path),
        })
        .collect()
}

impl Drop for Recorder {
    /// A turn that ends without `Finished` — interrupted, or its agent gone — still leaves
    /// what was streamed before it stopped.
    fn drop(&mut self) {
        let shared = self.store.clone();
        let db = shared.lock().expect("activity store");
        self.finish_streams(&db);
    }
}

/// Puts the store in the path of an event stream without changing what the stream delivers.
///
/// Everything the scheduler and `acp.rs` already send goes to whoever asked for it exactly as
/// before; a copy is written down on the way past, on a task of its own so that no agent ever
/// waits for a disk write. Dropping the tee ends that task once what is queued has been
/// written.
pub struct Tee {
    sink: EventSink,
    current: Current,
    close: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Tee {
    /// `echo` takes over what `acp.rs` does when nothing is listening: a one-shot run prints
    /// the agent's reply to stdout. Without it, putting the store in the path would silence
    /// the very output the run exists to produce.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        store: Shared,
        place: Seat,
        thinking: bool,
        downstream: Option<EventSink>,
        echo: bool,
        answerer: Answerer,
    ) -> Self {
        let (sink, mut events) = tokio::sync::mpsc::unbounded_channel();
        let asking = Asking {
            store: store.clone(),
            thread: place.thread.clone(),
            turn: place.turn.clone(),
            answerer,
        };
        let mut recorder = Recorder::new(store, place, thinking);
        recorder.managed = true;
        let current = recorder.current.clone();
        let (close, mut closed) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    event = events.recv() => event,
                    // Asked to stop: write what is already queued, then leave. The agents'
                    // senders may outlive this, so waiting for the channel to close is not
                    // an option.
                    _ = &mut closed => {
                        while let Ok(event) = events.try_recv() {
                            recorder.record(&event);
                            if echo && let ExecutionEvent::Text(text, _) = &event {
                                use std::io::Write;
                                print!("{}", text.replace('\u{1b}', "\\x1b"));
                                let _ = std::io::stdout().flush();
                            }
                            if let Some(downstream) = &downstream {
                                let _ = downstream.send(event);
                            }
                        }
                        return;
                    }
                };
                let Some(event) = event else { return };
                recorder.record(&event);
                if echo && let ExecutionEvent::Text(text, _) = &event {
                    use std::io::Write;
                    print!("{}", text.replace('\u{1b}', "\\x1b"));
                    let _ = std::io::stdout().flush();
                }
                // A question is a row as well as an event, so a client can see it and answer
                // it. Whoever answers first wins; the agent waits for exactly one answer.
                if let ExecutionEvent::Permission(request, reply) = event {
                    asking.open(recorder.place.attempt.clone(), request, reply, &downstream);
                    continue;
                }
                if let Some(downstream) = &downstream {
                    let _ = downstream.send(event);
                }
            }
        });
        Self {
            sink,
            current,
            close: Some(close),
            task: Some(task),
        }
    }

    /// The sink to hand to `acp` and to report progress through, in place of the caller's.
    pub fn sink(&self) -> EventSink {
        self.sink.clone()
    }

    /// Names the attempt the rows that follow belong to.
    pub fn attempt(&self, attempt: Option<String>) {
        *self.current.lock().expect("recorder attempt") = attempt;
    }

    /// Waits for what has been sent to be written. A turn is not finished until its last row
    /// is in the store, or a client reading it would see a truncated conversation.
    pub async fn finish(mut self) {
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Tee {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
    }
}

/// Who settles a permission question when nobody is listening on the event stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answerer {
    /// This run decides for itself, as it did before a store sat in the path: the terminal is
    /// asked, or the configured mode answers.
    Local(crate::config::PermissionMode),
    /// A headless host: the question stays open until a client answers it. Nobody here can,
    /// so guessing would be worse than waiting.
    Store,
}

/// How long a routine's unanswered question stands before it is declined, in seconds. The
/// host sets it from `routines.ask_secs`; nobody is at the keyboard to wait for.
pub static ASK_SECS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1800);

/// How a routine's permission questions are answered with nobody at the keyboard, and the
/// folder `smart` trusts: set by the host from `routines.approval` and the resident's home.
/// `ask` leaves the question open until `ASK_SECS`; `off` allows it at once (OpenClaw's
/// `security=full`, Hermes' `off`); `smart` allows a change that stays inside the folder and
/// asks about everything else (Hermes' `smart`, judged by a rule here, not by a model).
pub static ROUTINE_APPROVAL: std::sync::Mutex<(String, String)> =
    std::sync::Mutex::new((String::new(), String::new()));

/// Whether the routine policy allows this request outright.
fn routine_allows(request: &serde_json::Value) -> bool {
    let (mode, home) = ROUTINE_APPROVAL
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    match mode.as_str() {
        "off" => true,
        "smart" => {
            let call = &request["toolCall"];
            let places: Vec<&str> = call["locations"]
                .as_array()
                .map(|all| all.iter().filter_map(|l| l["path"].as_str()).collect())
                .unwrap_or_default();
            let edit = matches!(call["kind"].as_str(), Some("edit" | "delete" | "move"));
            let home = std::path::Path::new(&home);
            edit && !home.as_os_str().is_empty()
                && !places.is_empty()
                && places.iter().all(|p| {
                    let p = std::path::Path::new(p);
                    p.starts_with(home)
                        && !p
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                })
        }
        _ => false,
    }
}

/// Opens permission questions as rows and settles them.
struct Asking {
    store: Shared,
    thread: String,
    turn: String,
    answerer: Answerer,
}

impl Asking {
    fn open(
        &self,
        attempt: Option<String>,
        request: serde_json::Value,
        reply: tokio::sync::oneshot::Sender<Option<String>>,
        downstream: &Option<EventSink>,
    ) {
        let row = self
            .store
            .lock()
            .expect("activity store")
            .open_prompt(
                &self.thread,
                &self.turn,
                attempt.as_deref(),
                None,
                "permission",
                &request.to_string(),
            )
            .map_err(|error| tracing::debug!(%error, "permission not recorded"))
            .ok();
        // A question on a routine's turn has nobody to be asked: it is declined if it is not
        // answered in time, and the turn goes on with the refusal.
        if let Some(row) = &row {
            let store = self.store.lock().expect("activity store");
            if store.turn_is_routine(&self.turn).unwrap_or(false) {
                if routine_allows(&request)
                    && let Some(id) = crate::acp::allow_once_option(&request)
                {
                    let _ = store.answer_prompt(row, Some(id.as_str()), "policy");
                    drop(store);
                    let _ = reply.send(Some(id));
                    return;
                }
                let _ = store
                    .expire_prompt_after(row, ASK_SECS.load(std::sync::atomic::Ordering::Relaxed));
            }
        }
        let downstream = match (downstream, self.answerer) {
            // The row is the only answerer, whether or not anything is watching this run: a
            // watcher with no terminal cannot answer, and holding a channel it never answers
            // on would read as a refusal the moment the sender dropped.
            (_, Answerer::Store) => None,
            (Some(downstream), _) => Some(downstream),
            (None, Answerer::Local(permission)) => {
                let store = self.store.clone();
                tokio::spawn(async move {
                    let answer = crate::acp::choose_permission(&request, permission).await;
                    if let Some(row) = row {
                        let _ = store.lock().expect("activity store").answer_prompt(
                            &row,
                            answer.as_deref(),
                            "policy",
                        );
                    }
                    let _ = reply.send(answer);
                });
                return;
            }
        };
        // With someone listening, they and the store race, and the loser's dialog closes when
        // it sees the row answered. With nobody, the row is the only answerer — and then there
        // must be no terminal channel at all, or dropping its unused sender would read as an
        // instant refusal.
        let mut terminal = None;
        if let Some(downstream) = downstream {
            let (tx, rx) = tokio::sync::oneshot::channel();
            if downstream
                .send(ExecutionEvent::Permission(request, tx))
                .is_err()
            {
                let _ = reply.send(None);
                return;
            }
            terminal = Some(rx);
        }
        let Some(row) = row else {
            tokio::spawn(async move {
                let answer = match terminal {
                    Some(rx) => rx.await.ok().flatten(),
                    None => None,
                };
                let _ = reply.send(answer);
            });
            return;
        };
        let store = self.store.clone();
        tokio::spawn(async move {
            let mut poll = tokio::time::interval(std::time::Duration::from_millis(150));
            poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let answer = loop {
                tokio::select! {
                    answered = async {
                        match &mut terminal {
                            Some(rx) => rx.await.ok().flatten(),
                            // Nobody to hear from: wait for the row instead of resolving.
                            None => std::future::pending().await,
                        }
                    } => {
                        let _ = store.lock().expect("activity store").answer_prompt(
                            &row,
                            answered.as_deref(),
                            "terminal",
                        );
                        break answered;
                    }
                    _ = poll.tick() => {
                        let stored = {
                            let db = store.lock().expect("activity store");
                            let _ = db.expire_prompt(&row);
                            db.prompt_answer(&row).ok().flatten()
                        };
                        if let Some(answer) = stored {
                            break answer;
                        }
                    }
                }
            };
            let _ = reply.send(answer);
        });
    }
}
