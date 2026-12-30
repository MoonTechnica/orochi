//! A conversation with no terminal at either end.
//!
//! `orochi host --thread <id>` is the console's turn loop with the keyboard replaced by the
//! store: it claims the turns a client queued, runs them the way a chat turn runs, and leaves
//! the questions they raise open for that client to answer. It exists so that closing the app
//! does not stop the work, and so that a thread has exactly one owner whether that owner is a
//! terminal or not.
//!
//! There is no second turn loop here. A loop of its own would drift from the console's the
//! moment either changed — it did, and a message that seated two agents in a terminal ran
//! alone in the window. This reads rows and types them; everything that happens next is
//! `chat::Session`.
use crate::{
    activity::{Activity, Shared, StopSeats, share},
    chat::{Options, term::Key},
    config::{Config, PermissionMode},
    resources::Program,
    storage::Store,
    types::Overrides,
};
use anyhow::{Context, Result};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How often the queue and the control rows are looked at. A client's message should start
/// within a blink; nothing else here is time-critical.
const POLL: Duration = Duration::from_millis(100);

/// Runs the thread, and says in the conversation why it could not. The process that started
/// this one may have looked away or gone by the time it fails, so it is said from here.
pub async fn run(
    config: &Config,
    config_path: &Path,
    data: &Path,
    thread: &str,
    peer_name: Option<&str>,
) -> Result<u8> {
    let ended = serve(config, config_path, data, thread, peer_name).await;
    if let Err(error) = &ended {
        tell(data, thread, first_line(&format!("{error:#}")));
    }
    ended
}

async fn serve(
    config: &Config,
    config_path: &Path,
    data: &Path,
    thread: &str,
    peer_name: Option<&str>,
) -> Result<u8> {
    crate::keeper::remember_config(config_path);
    let program = Program::running();
    let store = Store::open(data)?;
    crate::activity::recorder::ASK_SECS.store(
        config.routines.ask_secs,
        std::sync::atomic::Ordering::Relaxed,
    );
    let activity = share(Activity::open(data, config.activity.retention_days)?);
    // Known before anything else here opens a store: one deleted in between is made anew at
    // the same path, and a host that only looked for a file there stayed, serving nobody.
    let opened = activity
        .lock()
        .expect("activity store")
        .connection()
        .path()
        .filter(|path| !path.is_empty())
        .and_then(|path| Some((PathBuf::from(path), same_file(Path::new(path)).ok()?)));
    {
        let home = {
            let db = activity.lock().expect("activity store");
            db.resident_for(thread)
                .ok()
                .flatten()
                .map(|r| r.home)
                .unwrap_or_default()
        };
        if let Ok(mut policy) = crate::activity::recorder::ROUTINE_APPROVAL.lock() {
            *policy = (config.routines.approval.clone(), home);
        }
    }
    let (cwd, overrides, permission) = {
        let db = activity.lock().expect("activity store");
        let (cwd, overrides, permission) = db
            .thread_settings(thread)?
            .with_context(|| format!("no thread {thread}"))?;
        (
            PathBuf::from(cwd),
            serde_json::from_str::<Overrides>(&overrides).unwrap_or_default(),
            permission,
        )
    };
    let gone = (!cwd.is_dir()).then(|| cwd.clone());
    let cwd = match &gone {
        Some(gone) => {
            let main = activity
                .lock()
                .expect("activity store")
                .thread_project_root(thread)?;
            instead_of(gone, Path::new(&main))?
        }
        None => cwd,
    };
    let permission = match permission.as_str() {
        "deny" => PermissionMode::Deny,
        "allow" => PermissionMode::Allow,
        // A headless host cannot ask a terminal, so `ask` means the client is asked instead.
        _ => PermissionMode::Ask,
    };

    // One owner per thread: the unique index refuses a second host, and a host whose process
    // is gone has already released it. Registered here rather than inside the session, because
    // being second is a reason not to start at all.
    let host = activity
        .lock()
        .expect("activity store")
        .register_host(Some(thread), "headless")
        .context("this thread is already running in another process")?;
    let guard = Release {
        activity: activity.clone(),
        host: host.clone(),
    };
    let opening = match &gone {
        Some(gone) => {
            let branch = crate::context::git(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"])
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty() && b != "HEAD");
            activity.lock().expect("activity store").move_thread(
                thread,
                &cwd,
                branch.as_deref(),
                &store.repository_id(&cwd)?,
                &format!(
                    "{} was removed, so this conversation continues in {}",
                    gone.display(),
                    cwd.display()
                ),
            )?;
            Some(format!(
                "Note from Orochi: the folder this conversation worked in, {}, no longer exists. You are now in the project's main folder, {}{}. Changes that were only in the removed folder are not here: check what is before you rely on earlier work, and tell the user in one sentence that the conversation moved.",
                gone.display(),
                cwd.display(),
                branch.map(|b| format!(" (branch {b})")).unwrap_or_default(),
            ))
        }
        None => None,
    };
    // A desktop launches the host in its own directory. Use the conversation's room for
    // member notes and replies, even when the host starts outside that project.
    let _membership = if config.mailbox.enabled {
        let channel = activity
            .lock()
            .expect("activity store")
            .thread_project(thread)?;
        Some(crate::mailbox::join_channel(
            std::env::current_exe()?,
            data,
            &config.mailbox,
            &cwd,
            channel,
            peer_name,
        )?)
    } else {
        None
    };

    let project_launches = {
        let db = activity.lock().expect("activity store");
        if db.resident_for(thread)?.is_some() {
            crate::projects::recover(&db, thread)?;
            crate::brain::recover(&db, thread)?;
            Some((data.to_owned(), config_path.to_owned()))
        } else {
            None
        }
    };
    // The level a client chose for the thread is where its session starts; a later choice is
    // read by `feed` and typed as `/level`.
    let level = activity
        .lock()
        .expect("activity store")
        .level(thread)
        .ok()
        .flatten();
    let (keys, keyboard) = crate::chat::term::Keyboard::channel();
    let typist = tokio::spawn(feed(
        level.clone(),
        activity.clone(),
        thread.to_owned(),
        host.clone(),
        keys,
        Stay {
            idle: Duration::from_secs(config.activity.host_idle_secs),
            program: program.clone(),
            opened,
        },
        project_launches,
    ));
    let code = crate::chat::run_with(
        config,
        data,
        &store,
        &cwd,
        Options {
            overrides,
            host: Some(host),
            resume: None,
            permission,
            config_path: Some(config_path.to_path_buf()),
            thread: Some(thread.to_owned()),
            level: level.as_deref().and_then(crate::types::Level::parse),
            request: None,
            opening,
        },
        Some(keyboard),
    )
    .await;
    typist.abort();
    drop(guard);
    // Sent while this host was leaving for a newer program: whoever sent it saw a host.
    if let Some(program) = program.filter(Program::replaced) {
        let waiting = activity
            .lock()
            .expect("activity store")
            .next_queued(thread)?
            .is_some();
        if waiting {
            let global = [
                "--config".into(),
                config_path.into(),
                "--data-dir".into(),
                data.into(),
            ];
            spawn(&program.path, &global, data, thread)?;
        }
    }
    code
}

/// Where a conversation goes on when its folder is gone: the project's main folder, since a
/// worktree is removed once its work is merged and the conversation outlives it. A folder on
/// a disk that is only disconnected was not removed, and its conversation stays with it.
fn instead_of(gone: &Path, main: &Path) -> Result<PathBuf> {
    let there = gone.ancestors().skip(1).find(|p| p.is_dir());
    let mounts = ["/Volumes", "/mnt", "/media", "/run/media"].map(Path::new);
    let disconnected = there.is_some_and(|p| {
        mounts.contains(&p)
            || p.parent()
                .is_some_and(|up| mounts[2..].contains(&up) && gone.starts_with(up))
    });
    anyhow::ensure!(
        !disconnected,
        "the disk this conversation's folder is on is not connected: {}",
        gone.display()
    );
    anyhow::ensure!(
        main.is_dir(),
        "this conversation's folder is gone, and so is its project's: {}",
        gone.display()
    );
    Ok(main.to_path_buf())
}

/// How long a host with nothing to do stays: `idle`, or until its program is replaced.
struct Stay {
    idle: Duration,
    program: Option<Program>,
    /// The store this host has open: where it is, and which file that was.
    opened: Option<(PathBuf, (u64, u64))>,
}

/// What tells a file from another made later at its path.
#[cfg(unix)]
fn same_file(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| (m.dev(), m.ino()))
}
#[cfg(not(unix))]
fn same_file(path: &Path) -> std::io::Result<(u64, u64)> {
    let made = std::fs::metadata(path)?.created()?;
    let since = made.duration_since(std::time::UNIX_EPOCH);
    Ok((0, since.map_or(0, |d| d.as_millis() as u64)))
}

/// Types what the client wrote. A queued turn is a message; a control is the key or the
/// command the same request is at a terminal, so both ends reach the one implementation of
/// what each means. Letting the sender drop ends the session, which is how a host leaves.
async fn feed(
    mut level: Option<String>,
    activity: Shared,
    thread: String,
    host: String,
    keys: tokio::sync::mpsc::UnboundedSender<Key>,
    stay: Stay,
    project_launches: Option<(PathBuf, PathBuf)>,
) {
    let Stay {
        idle,
        program,
        opened,
    } = stay;
    let mut launches = tokio::task::JoinSet::new();
    let mut actions = tokio::task::JoinSet::new();
    let mut last = Instant::now();
    let (mut looked, mut still, mut lost) = (Instant::now(), 0, 0);
    let line = |keys: &tokio::sync::mpsc::UnboundedSender<Key>, text: &str| {
        keys.send(Key::Paste(text.to_owned())).is_ok() && keys.send(Key::Enter).is_ok()
    };
    let (mut seen, mut whole, mut beat) = ((-1, 0), None::<Instant>, None::<Instant>);
    loop {
        // Every open conversation has one of these. Nothing below can have changed while the
        // store has not, but for what falls due with time, looked at once a second.
        let moved = activity.lock().expect("activity store").moved(&mut seen);
        if !moved && whole.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            tokio::time::sleep(POLL).await;
            continue;
        }
        whole = Some(Instant::now());
        let stop = activity
            .lock()
            .expect("activity store")
            .take_request_stop(&thread, &host);
        if let Ok(Some(turn)) = stop {
            if keys.send(Key::StopRequest(turn)).is_err() {
                return;
            }
            last = Instant::now();
        }
        let chosen = activity
            .lock()
            .expect("activity store")
            .level(&thread)
            .ok()
            .flatten();
        if chosen.is_some() && chosen != level {
            level = chosen;
            if !line(
                &keys,
                &format!("/level {}", level.as_deref().unwrap_or_default()),
            ) {
                return;
            }
        }
        let control = activity
            .lock()
            .expect("activity store")
            .take_host_control(&thread);
        if let Ok(Some((kind, payload, turn))) = control {
            if kind == "stop"
                && let Some(payload) = &payload
            {
                let key = match StopSeats::parse(payload) {
                    Some(StopSeats::One(seat)) => Key::StopSeat {
                        thread: thread.clone(),
                        seat,
                    },
                    Some(StopSeats::AllBackground) => Key::Stop(None),
                    None => continue,
                };
                if keys.send(key).is_err() {
                    return;
                }
                last = Instant::now();
                continue;
            }
            let sent = match kind.as_str() {
                "interrupt" => keys
                    .send(turn.map_or(Key::InterruptIdle, Key::InterruptTurn))
                    .is_ok(),
                "stop" => keys.send(Key::Interrupt).is_ok(),
                "new" => line(&keys, "/new"),
                // With a route, `reroute` pins it (`/model`); without one Orochi chooses again.
                "reroute" => match payload.as_deref().filter(|p| !p.trim().is_empty()) {
                    Some(route) => line(&keys, &format!("/model {route}")),
                    None => line(&keys, "/reroute"),
                },
                "set_permission" => {
                    line(&keys, &format!("/confirm {}", payload.unwrap_or_default()))
                }
                // The agent's own session modes are cycled, not named, so the request is the
                // same key a person presses.
                "set_mode" => keys.send(Key::ShiftTab).is_ok(),
                _ => true,
            };
            if !sent || kind == "stop" {
                return;
            }
            last = Instant::now();
        }
        if let Some((data, config)) = &project_launches
            && let Err(error) =
                crate::projects::advance(&mut launches, &activity, &thread, data, config)
        {
            tracing::warn!(%error, "could not process project launches");
        }
        if let Some((data, config)) = &project_launches
            && let Err(error) =
                crate::brain::advance(&mut actions, &activity, &thread, data, config)
        {
            tracing::warn!(%error, "could not process Orochi Brain actions");
        }
        // Between two turns of one request nothing runs for a moment, so it is looked at twice.
        if looked.elapsed() >= Duration::from_secs(1) {
            looked = Instant::now();
            // The store was deleted, or its folder was: nothing said or done here is kept any
            // more and nobody can reach it, so it does not go on spending.
            let gone = opened
                .as_ref()
                .is_some_and(|(path, was)| match same_file(path) {
                    Ok(now) => now != *was,
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                });
            lost = if gone { lost + 1 } else { 0 };
            if lost >= 2 {
                return;
            }
            let leaving = program.as_ref().is_some_and(Program::replaced)
                && actions.is_empty()
                && launches.is_empty()
                && !crate::chat::holding()
                && !crate::chat::carrying()
                && !activity
                    .lock()
                    .expect("activity store")
                    .occupied(&thread)
                    .unwrap_or(true);
            still = if leaving { still + 1 } else { 0 };
            if still >= 2 {
                return;
            }
        }
        let queued = activity
            .lock()
            .expect("activity store")
            .next_queued(&thread);
        match queued {
            Ok(Some((turn, text, files))) => {
                let claimed = activity
                    .lock()
                    .expect("activity store")
                    .claim_turn(&turn, &host);
                if !matches!(claimed, Ok(true)) {
                    continue;
                }
                let origin = activity
                    .lock()
                    .expect("activity store")
                    .queued_origin(&turn)
                    .ok()
                    .flatten();
                let origin = self::origin(origin.as_deref());
                if keys
                    .send(Key::Queued {
                        turn,
                        text,
                        files,
                        origin,
                    })
                    .is_err()
                {
                    return;
                }
                last = Instant::now();
            }
            _ => {
                // Helpers still working keep the host: their results are a turn it has to run.
                // A request held in the store resumes here, so this host stays up for it.
                let held = activity
                    .lock()
                    .expect("activity store")
                    .hold_since(&thread)
                    .ok()
                    .flatten()
                    .is_some();
                let working = !actions.is_empty() || !launches.is_empty() || activity
                    .lock()
                    .expect("activity store")
                    .live_seats()
                    .map(|seats| seats.iter().any(|s| s.thread_id == thread && s.background))
                    .unwrap_or(false)
                    // A request held for an agent's limit resumes here, so the host stays up.
                    || crate::chat::holding()
                    || crate::chat::carrying()
                    || held
                    // A question nobody has answered is a turn waiting on a person: ending the
                    // host would end the turn the answer was for.
                    || activity
                        .lock()
                        .expect("activity store")
                        .has_open_prompt(&thread)
                        .unwrap_or(false);
                if working {
                    last = Instant::now();
                }
                if last.elapsed() >= idle {
                    return;
                }
                // The conversation was deleted under an idle host: nothing can reach it again,
                // so it does not wait out its idle time holding what the deletion takes back.
                let exists = activity
                    .lock()
                    .expect("activity store")
                    .connection()
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
                        [&thread],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap_or(true);
                if !exists {
                    return;
                }
                // A write, so not at every look: a host is told alive by its process.
                if beat.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
                    beat = Some(Instant::now());
                    let _ = activity.lock().expect("activity store").heartbeat(&host);
                }
                tokio::time::sleep(POLL).await;
            }
        }
    }
}

/// Where a host's own stderr goes. A pipe nobody reads would stop it — or kill it, once the
/// reader went away — so it is a file, which lives as long as the host does.
pub fn log_path(data: &Path, thread: &str) -> PathBuf {
    data.join("hosts").join(format!("{thread}.log"))
}

fn first_line(text: &str) -> &str {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// Says in the conversation why nothing is running it, where whoever sent the message is
/// looking: the caller's error reaches a toast at best and a log at worst. False where another
/// host has the thread, which is the host the message wanted.
fn tell(data: &Path, thread: &str, reason: &str) -> bool {
    let Ok(activity) = Activity::attach(data, 0) else {
        return true;
    };
    if running(&activity, thread).unwrap_or(false) {
        return false;
    }
    let _ = activity.host_failed(thread, reason);
    true
}

/// Why a host stopped, from its log. Its own last word is the reason as it is, so that what
/// is told from here is what the host told from there; anything else names the program.
fn reason(binary: &Path, log: &Path, status: std::process::ExitStatus) -> String {
    let log = std::fs::read_to_string(log).unwrap_or_default();
    if let Some(said) = log.lines().rev().find_map(|l| l.strip_prefix("orochi: ")) {
        return said.trim().to_owned();
    }
    let said = first_line(&log);
    format!(
        "{} could not host this thread ({status}){}{said}",
        binary.display(),
        if said.is_empty() { "" } else { ": " }
    )
}

/// Starts `orochi host` for a thread and makes sure it took. Spawning succeeds whatever the
/// binary then does, and one too old to know the subcommand rejects it and exits at once, so
/// the caller would report a host while the turn sat queued for ever with nothing said. One
/// that has stopped within a moment is an error here; one that stops later is still watched
/// for as long as this process lives, since opening a large store alone outlasts the moment
/// (measured 2026-12-24: four failed starts in a row, none reported). `global` are the
/// arguments that name this Orochi's config and data (`--config`, `--data-dir`), which the
/// host needs to find the same store its caller wrote.
pub fn spawn(
    binary: &Path,
    global: &[std::ffi::OsString],
    data: &Path,
    thread: &str,
) -> Result<()> {
    let log = log_path(data, thread);
    std::fs::create_dir_all(log.parent().expect("a log has a folder"))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log)
        .with_context(|| format!("could not open {}", log.display()))?;
    let mut command = std::process::Command::new(binary);
    command
        .args(global)
        .args(["host", "--thread", thread])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(file);
    // Its own process group, so an interrupt aimed at whoever started it does not reach it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .spawn()
        .with_context(|| format!("could not start {}", binary.display()))?;
    std::thread::sleep(Duration::from_millis(400));
    let Some(status) = child.try_wait()? else {
        let (binary, data, thread) = (binary.to_owned(), data.to_owned(), thread.to_owned());
        std::thread::spawn(move || {
            if let Ok(status) = child.wait()
                && !status.success()
            {
                tell(&data, &thread, &reason(&binary, &log, status));
            }
        });
        return Ok(());
    };
    let reason = reason(binary, &log, status);
    if !tell(data, thread, &reason) {
        return Ok(());
    }
    anyhow::bail!(reason)
}

/// Whether a host is running the thread now. A host whose process is gone has released it.
pub fn running(activity: &Activity, thread: &str) -> Result<bool> {
    activity.reap_hosts()?;
    Ok(activity.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM hosts WHERE thread_id=?1)",
        [thread],
        |r| r.get(0),
    )?)
}

/// A host that ends releases its thread, so the next message can start another.
struct Release {
    activity: Shared,
    host: String,
}
impl Drop for Release {
    fn drop(&mut self) {
        let _ = self
            .activity
            .lock()
            .expect("activity store")
            .unregister_host(&self.host);
    }
}

/// Queued and restored requests use the same set of host-issued origins.
pub(super) fn origin(source: Option<&str>) -> Option<&'static str> {
    [
        "message_reply",
        "routine",
        "project_launch",
        "brain_dispatch",
        "brain_team",
        super::follow::ORIGIN,
        super::follow::ANSWER,
        crate::activity::assignments::ORIGIN,
        crate::activity::assignments::EVENT,
        crate::activity::assignments::ESCALATION,
        "greeting",
    ]
    .into_iter()
    .find(|s| Some(*s) == source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::Origin;

    #[tokio::test]
    async fn the_headless_feed_preserves_stop_targets_and_leaves_malformed_controls_inert() {
        let root = tempfile::tempdir().unwrap();
        let db = Activity::open(root.path(), 30).unwrap();
        let (thread, turn, host) = db
            .start_thread(
                root.path(),
                "salt",
                "repo",
                Origin::Console,
                "check",
                &[],
                &Overrides::default(),
                "ask",
                "solo",
            )
            .unwrap();
        // A previous version could have queued either of these before this host started.
        for payload in ["broken", r#"{"seat":"gone"}"#] {
            db.connection()
                .execute(
                    "INSERT INTO controls (thread_id,kind,payload,created_at) VALUES (?1,'stop',?2,1)",
                    rusqlite::params![&thread, payload],
                )
                .unwrap();
        }
        assert!(db.stop_request(&thread, &turn).unwrap());
        db.control(&thread, "interrupt", None).unwrap();
        db.control(&thread, "stop", Some(r#"{"background":"all"}"#))
            .unwrap();
        db.control(&thread, "stop", None).unwrap();

        let (keys, mut keyboard) = crate::chat::term::Keyboard::channel();
        let activity = share(db);
        tokio::time::timeout(
            Duration::from_secs(2),
            feed(
                None,
                activity.clone(),
                thread.clone(),
                host,
                keys,
                Stay {
                    idle: Duration::from_secs(1),
                    program: None,
                    opened: None,
                },
                None,
            ),
        )
        .await
        .unwrap();

        assert_eq!(keyboard.next().await, Some(Key::StopRequest(turn.clone())));
        assert_eq!(
            keyboard.next().await,
            Some(Key::StopSeat {
                thread: thread.clone(),
                seat: "gone".into()
            })
        );
        assert_eq!(
            keyboard.next().await,
            Some(Key::InterruptTurn(turn.clone()))
        );
        assert_eq!(keyboard.next().await, Some(Key::Stop(None)));
        assert_eq!(keyboard.next().await, Some(Key::Interrupt));
        assert_eq!(keyboard.next().await, None);
        let db = activity.lock().unwrap();
        assert!(db.request_stop_pending(&thread, &turn).unwrap());
        assert!(db.interrupt_pending(&thread, &turn).unwrap());
    }
}
