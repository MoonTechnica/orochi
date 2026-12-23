//! Dispatch for interactive work. This worker runs independently of the routine keeper.
use crate::{
    activity::{
        Activity, millis,
        work_notices::{WorkDetail, WorkNotice},
    },
    config::Config,
    routines::{Zone, now},
};
use anyhow::{Context, Result};
use futures::StreamExt;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::OpenOptions,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

pub const FLAG: &str = "--internal-work-notifications";
pub const PRESENCE_MS: i64 = 8_000;
pub const APP_ID: &str = "241c3c10-6d61-4894-80b0-89621970c2b5";
const TICK: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Subscription {
    pub app_id: uuid::Uuid,
    pub id: uuid::Uuid,
}

pub fn subscribed_phones(data: &Path, app_id: &str) -> Vec<(String, Subscription)> {
    #[derive(Deserialize)]
    struct Device {
        #[serde(default)]
        name: String,
        push_subscription: Option<Subscription>,
    }
    #[derive(Deserialize)]
    struct Devices {
        devices: Vec<Device>,
    }
    let Ok(app_id) = uuid::Uuid::parse_str(app_id) else {
        return Vec::new();
    };
    std::fs::read(data.join("remote/devices.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Devices>(&bytes).ok())
        .into_iter()
        .flat_map(|file| file.devices)
        .filter_map(|device| Some((device.name, device.push_subscription?)))
        .filter(|(_, subscription)| subscription.app_id == app_id)
        .collect()
}

pub fn subscriptions(data: &Path, app_id: &str) -> Vec<Subscription> {
    let mut ids: Vec<_> = subscribed_phones(data, app_id)
        .into_iter()
        .map(|(_, subscription)| subscription)
        .collect();
    ids.sort_by_key(|subscription| subscription.id);
    ids.dedup_by_key(|subscription| subscription.id);
    ids
}

type WorkerLaunch = (PathBuf, PathBuf, PathBuf, Option<std::process::Child>);
static LAUNCH: OnceLock<Mutex<WorkerLaunch>> = OnceLock::new();

/// Called by the CLI which owns the prompt and turn write paths.
pub fn configure(config: &Path, data: &Path) {
    if let Ok(binary) = std::env::current_exe() {
        let _ = LAUNCH.set(Mutex::new((binary, config.into(), data.into(), None)));
    }
}

pub fn wake_remembered(data: &Path) {
    let Some(mut launch) = LAUNCH.get().and_then(|launch| launch.lock().ok()) else {
        return;
    };
    let (binary, config, expected, child) = &mut *launch;
    if data != expected
        || child
            .as_mut()
            .is_some_and(|p| matches!(p.try_wait(), Ok(None)))
    {
        return;
    }
    *child = spawn(binary, config, data).ok();
}

pub fn start(binary: &Path, config: &Path, data: &Path) -> Result<()> {
    spawn(binary, config, data)?;
    Ok(())
}

fn spawn(binary: &Path, config: &Path, data: &Path) -> Result<std::process::Child> {
    let mut command = Command::new(binary);
    command
        .args([Path::new(FLAG), config, data])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    Ok(command.spawn()?)
}

pub fn serve(args: &[OsString]) -> ExitCode {
    let [config, data] = args else {
        return ExitCode::FAILURE;
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|runtime| runtime.block_on(run(Path::new(config), Path::new(data))));
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn run(config: &Path, data: &Path) -> Result<()> {
    let path = data.join("notify");
    std::fs::create_dir_all(&path)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.join("work.lock"))?;
    if lock.try_lock().is_err() {
        // A producer can commit just as an idle worker is unlocking.
        tokio::time::sleep(TICK).await;
        if lock.try_lock().is_err() {
            return Ok(());
        }
    }
    let settings = Config::load(config)?;
    if !settings.activity.enabled {
        return Ok(());
    }
    let activity = Activity::open(data, settings.activity.retention_days)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut last_work = Instant::now();
    loop {
        let settings = Config::load(config)?;
        if !settings.activity.enabled {
            return Ok(());
        }
        let phone = activity.pending_work_notices(true)?;
        let desktop = if cfg!(target_os = "macos") {
            activity.pending_work_notices(false)?
        } else {
            Vec::new()
        };
        let mut outcomes = futures::stream::iter(
            phone
                .iter()
                .map(|notice| deliver_phone(&client, &activity, data, &settings, notice)),
        )
        .buffer_unordered(4);
        let mut waiting = false;
        while let Some(sent) = outcomes.next().await {
            waiting |= sent?;
        }
        let present = millis() - activity.desktop_presence_at()?.abs() < PRESENCE_MS;
        for notice in desktop {
            if !settings.notify.mac || !enabled(&settings, &notice) || !notice.current(millis()) {
                activity.claim_work_desktop(notice.id, "dismissed")?;
            } else if present
                || quiet(&settings, &notice)
                || millis() - notice.created_at < PRESENCE_MS
            {
                waiting = true;
            } else if activity.claim_work_desktop(notice.id, "attempted")? {
                let detail = activity.work_detail(&notice)?;
                let (title, body) = presentation(&notice, Some(&detail), false);
                let status = if super::mac(&title, &body).is_ok() {
                    "sent"
                } else {
                    "failed"
                };
                activity.notice_delivery(notice.id, Some(status), None)?;
            }
        }
        if waiting {
            last_work = Instant::now();
        } else if last_work.elapsed() >= IDLE {
            return Ok(());
        }
        tokio::time::sleep(TICK).await;
    }
}

pub fn quiet(config: &Config, notice: &WorkNotice) -> bool {
    super::in_quiet_hours(&config.notify, now(), Zone::Local)
        && !(notice.action() && config.notify.wake_for_approvals)
}

pub fn enabled(config: &Config, notice: &WorkNotice) -> bool {
    if notice.action() {
        config.notify.kinds.iter().any(|value| value == "ask")
    } else if notice.brain() {
        config.notify.brain_reports
    } else {
        config.notify.work_completed
    }
}

pub fn heading(notice: &WorkNotice, japanese: bool) -> &'static str {
    match (notice.kind.as_str(), japanese) {
        ("action", false) => "Action required",
        ("action", true) => "対応が必要です",
        ("brain", false) => "Message from Orochi Brain",
        ("brain", true) => "Orochi Brain からの連絡",
        (_, false) => "Work completed",
        (_, true) => "作業が完了しました",
    }
}

/// At most this much of a reply or a question: a push is 4 KiB in all, and Japanese takes
/// three bytes a character.
const DETAIL_CHARS: usize = 500;

/// `text` as a notification can show it: no Markdown marks, no empty lines, bounded.
fn plain(text: &str, limit: usize) -> String {
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .map(|line| {
            let line = line.trim().trim_start_matches('#').trim_start();
            let line = line.replace("**", "").replace('`', "");
            line.chars().filter(|c| !c.is_control()).collect::<String>()
        })
        .filter(|line| !line.is_empty())
        .collect();
    let text = lines.join("\n");
    if text.chars().count() <= limit {
        return text;
    }
    let cut: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

fn took(ms: i64, japanese: bool) -> Option<String> {
    let minutes = ms / 60_000;
    Some(match (minutes, japanese) {
        (..1, _) => return None,
        (1..60, true) => format!("{minutes}分"),
        (1..60, false) => format!("{minutes} min"),
        (_, true) => format!("{}時間{}分", minutes / 60, minutes % 60),
        (_, false) => format!("{} h {} min", minutes / 60, minutes % 60),
    })
}

/// A notification's title and body. Without `detail` it says only what kind of thing happened.
/// The first lines carry the most: a phone shows about four until the notice is opened up.
pub fn presentation(
    notice: &WorkNotice,
    detail: Option<&WorkDetail>,
    japanese: bool,
) -> (String, String) {
    let title = heading(notice, japanese).to_owned();
    let Some(detail) = detail else {
        let body = if japanese {
            "Orochi で会話を開けます。"
        } else {
            "Open Orochi to view the conversation."
        };
        return (title, body.into());
    };
    let mut title = vec![title];
    if !notice.brain() && !detail.project.is_empty() {
        title.push(plain(&detail.project, 40));
    }
    title.extend(detail.took_ms.and_then(|ms| took(ms, japanese)));

    let conversation = plain(&notice.title.replace('\n', " "), 60);
    let mut body = Vec::new();
    if !notice.brain() {
        // The first request names the conversation, so it is not said twice.
        let request = detail
            .request
            .as_deref()
            .map(|r| plain(&r.replace('\n', " "), 80));
        let same = conversation.trim_end_matches('…');
        let repeated = request.as_deref().is_none_or(|r| r.starts_with(same));
        body.push(conversation);
        if !repeated {
            body.extend(request.map(|r| format!("› {r}")));
        }
    }
    let text = plain(crate::chat::persist::spoken(&detail.text), DETAIL_CHARS);
    if !text.is_empty() {
        body.push(match &detail.who {
            Some(who) => format!("{}: {text}", plain(who, 40)),
            None => text,
        });
    }
    (title.join(" · "), body.join("\n"))
}

async fn deliver_phone(
    client: &reqwest::Client,
    activity: &Activity,
    data: &Path,
    config: &Config,
    notice: &WorkNotice,
) -> Result<bool> {
    let at = millis();
    let notify = &config.notify;
    if !enabled(config, notice) || !notify.onesignal.enabled || !notice.current(at) {
        activity.notice_delivery(notice.id, None, Some("dismissed"))?;
        return Ok(false);
    }
    // Some routine policies and local clients answer a newly written prompt straight away.
    if notice.action() && at - notice.created_at < 750 {
        return Ok(true);
    }
    let presence = activity.desktop_presence_at()?;
    if quiet(config, notice)
        || (notice.kind == "completed"
            && presence > 0
            && at - presence < PRESENCE_MS
            && at
                < notice
                    .created_at
                    .saturating_add(notify.away_secs.saturating_mul(1000)))
    {
        return Ok(true);
    }
    let Some(secret) = super::key::get(data, notify) else {
        activity.notice_delivery(notice.id, None, Some("no_key"))?;
        return Ok(false);
    };
    let subscriptions = subscriptions(data, &notify.onesignal.app_id);
    let db = activity.connection();
    for target in &subscriptions {
        db.execute(
            "INSERT OR IGNORE INTO work_pushes(notice_id,subscription_id,request_id)
             VALUES (?1,?2,?3)",
            params![
                notice.id,
                target.id.to_string(),
                uuid::Uuid::new_v4().to_string()
            ],
        )?;
    }
    let detail = notify
        .work_preview
        .then(|| activity.work_detail(notice))
        .transpose()?;
    let (title, text) = presentation(notice, detail.as_ref(), false);
    let (title_ja, text_ja) = presentation(notice, detail.as_ref(), true);
    let mut waiting = false;
    for target in &subscriptions {
        let id = target.id.to_string();
        let (request, attempts, next, status): (String, i64, i64, Option<String>) = db.query_row(
            "SELECT request_id,attempts,next_at,status FROM work_pushes
             WHERE notice_id=?1 AND subscription_id=?2",
            params![notice.id, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        if status.is_some() {
            continue;
        }
        if next > millis() {
            waiting = true;
            continue;
        }
        if !self::subscriptions(data, &notify.onesignal.app_id).contains(target)
            || !activity
                .work_notice(notice.id)?
                .is_some_and(|n| n.current(millis()))
        {
            continue;
        }
        let machine = super::machine_id(data);
        let body = serde_json::json!({
            "app_id": target.app_id,
            "include_subscription_ids": [target.id],
            "headings": { "en": title, "ja": title_ja },
            "contents": { "en": text, "ja": text_ja },
            // One stack for each conversation. The id is random and names nothing.
            "thread_id": notice.thread,
            "android_group": notice.thread,
            "data": { "v": 1, "machine": machine, "notice": notice.id },
            "ttl": ((notice.expires_at - millis()) / 1000).clamp(1, 86_400),
            "idempotency_key": request,
        });
        let outcome = send(client, &notify.onesignal.url, &secret, body).await;
        let (status, next_at) = match outcome {
            SendResult::Done(status) => (Some(status), 0),
            SendResult::Retry(after) => {
                waiting = true;
                (
                    None,
                    millis() + after.max(2_i64.pow((attempts + 1).clamp(1, 8) as u32)) * 1000,
                )
            }
        };
        db.execute(
            "UPDATE work_pushes SET attempts=attempts+1, next_at=?3, status=?4
             WHERE notice_id=?1 AND subscription_id=?2",
            params![notice.id, id, next_at, status],
        )?;
    }
    if !waiting {
        let sent: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_pushes WHERE notice_id=?1 AND status='accepted')",
            [notice.id],
            |r| r.get(0),
        )?;
        let status = if sent {
            "accepted"
        } else if subscriptions.is_empty() {
            "no_phones"
        } else {
            "failed"
        };
        activity.notice_delivery(notice.id, None, Some(status))?;
    }
    Ok(waiting)
}

pub(super) enum SendResult {
    Done(&'static str),
    Retry(i64),
}

pub(super) async fn send(
    client: &reqwest::Client,
    url: &str,
    secret: &str,
    body: serde_json::Value,
) -> SendResult {
    let Ok(url) = reqwest::Url::parse(url) else {
        return SendResult::Done("configuration_error");
    };
    if url.scheme() != "https"
        && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    {
        return SendResult::Done("configuration_error");
    }
    let Ok(response) = client
        .post(url)
        .header("Authorization", format!("Key {secret}"))
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
    else {
        return SendResult::Retry(0);
    };
    let status = response.status();
    if status.is_server_error() || status.as_u16() == 429 {
        let after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
            .clamp(0, 86400);
        return SendResult::Retry(after);
    }
    if !status.is_success() {
        return SendResult::Done("configuration_error");
    }
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(_) => return SendResult::Retry(0),
    };
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(value) if value["id"].as_str().is_some_and(|id| !id.is_empty()) => {
            SendResult::Done("accepted")
        }
        Ok(_) => SendResult::Done("not_registered"),
        Err(_) => SendResult::Retry(0),
    }
}

pub fn require_app(config: &Config, app_id: uuid::Uuid) -> Result<()> {
    let push = &config.notify.onesignal;
    anyhow::ensure!(push.enabled, "mobile push is off on this host");
    let expected =
        uuid::Uuid::parse_str(&push.app_id).context("OneSignal app is not configured")?;
    anyhow::ensure!(expected == app_id, "OneSignal app does not match this host");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Origin, TurnState};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn a_preview_says_what_is_asked_and_what_was_done() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let activity = Activity::open(dir.path(), 60)?;
        activity.project("p", dir.path())?;
        let thread = activity.create_thread(
            "p",
            dir.path(),
            None,
            "repo",
            Origin::Desktop,
            &Default::default(),
            "ask",
        )?;
        let turn = activity.queue_turn(&thread, "Fix the login page", &[], "solo", "desktop")?;
        activity.turn_state(&turn, TurnState::Running)?;
        let shown = |request: serde_json::Value| -> Result<String> {
            activity.open_prompt(
                &thread,
                &turn,
                None,
                None,
                "permission",
                &request.to_string(),
            )?;
            let notice = activity.work_notices()?.remove(0);
            let detail = activity.work_detail(&notice)?;
            Ok(presentation(&notice, Some(&detail), true).1)
        };
        let command = shown(json!({"toolCall": {
            "title": "Run the tests", "rawInput": {"command": "npm test"}}}))?;
        assert!(command.ends_with("Run the tests\nnpm test"), "{command}");
        let question = shown(json!({
            "toolCall": {"title": "Which database?"},
            "options": [{"name": "Postgres"}, {"name": "SQLite"}],
            "orochi": {"question": true}}))?;
        assert!(
            question.ends_with("Which database?\nPostgres\nSQLite"),
            "{question}"
        );

        activity.turn_state(&turn, TurnState::Completed)?;
        let notice = activity.work_notices()?.remove(0);
        let mut detail = activity.work_detail(&notice)?;
        assert_eq!(detail.request.as_deref(), Some("Fix the login page"));
        detail.project = "shop".into();
        detail.took_ms = Some(12 * 60_000);
        detail.text = format!("## Done\n\n**Login** works.\n```\n{}", "長".repeat(2000));
        let (title, body) = presentation(&notice, Some(&detail), true);
        assert_eq!(title, "作業が完了しました · shop · 12分");
        assert!(body.contains("Done\nLogin works.\n長"), "{body}");
        assert!(body.len() < 2_500, "{}", body.len());
        let (title, body) = presentation(&notice, None, true);
        assert_eq!(title, "作業が完了しました");
        assert!(!body.contains("Login"), "{body}");
        Ok(())
    }

    #[tokio::test]
    async fn work_push_retries_with_the_same_key_and_only_opaque_ids() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let data = dir.path();
        let activity = Activity::open(data, 60)?;
        activity.project("p", data)?;
        let thread = activity.create_thread(
            "p",
            data,
            None,
            "repo",
            Origin::Desktop,
            &Default::default(),
            "ask",
        )?;
        let turn = activity.queue_turn(&thread, "private task", &[], "solo", "desktop")?;
        activity.turn_state(&turn, TurnState::Completed)?;
        let notice = activity.work_notices()?.remove(0);
        let app = uuid::Uuid::new_v4();
        let subscription = uuid::Uuid::new_v4();
        std::fs::create_dir_all(data.join("remote"))?;
        std::fs::write(data.join("remote/machine.json"), r#"{"id":"test-machine"}"#)?;
        std::fs::write(
            data.join("remote/devices.json"),
            json!({
                "devices": [{"push_subscription": {"app_id": app, "id": subscription}}]
            })
            .to_string(),
        )?;
        let mut config = Config::default();
        config.notify.keychain = false;
        config.notify.onesignal.enabled = true;
        config.notify.onesignal.app_id = app.to_string();
        super::super::key::put(data, &config.notify, "mock-key")?;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        config.notify.onesignal.url = format!("http://{}/notifications", listener.local_addr()?);
        let mock = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in [
                ("429 Too Many Requests", "{}"),
                ("200 OK", r#"{"id":"accepted"}"#),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let boundary = loop {
                    let mut b = [0; 2048];
                    let len = socket.read(&mut b).await.unwrap();
                    assert_ne!(len, 0);
                    request.extend_from_slice(&b[..len]);
                    if let Some(boundary) =
                        request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                    {
                        break boundary;
                    }
                };
                let headers = std::str::from_utf8(&request[..boundary]).unwrap();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    })
                    .unwrap();
                let start = boundary + 4;
                if request.len() < start + length {
                    let got = request.len();
                    request.resize(start + length, 0);
                    socket.read_exact(&mut request[got..]).await.unwrap();
                }
                requests
                    .push(serde_json::from_slice::<serde_json::Value>(&request[start..]).unwrap());
                socket.write_all(format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 10\r\n\r\n{body}", body.len(),
                ).as_bytes()).await.unwrap();
            }
            requests
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?;
        assert!(deliver_phone(&client, &activity, data, &config, &notice).await?);
        let retry: i64 = activity.connection().query_row(
            "SELECT next_at FROM work_pushes WHERE notice_id=?1",
            [notice.id],
            |r| r.get(0),
        )?;
        assert!(retry >= millis() + 9000);
        activity
            .connection()
            .execute("UPDATE work_pushes SET next_at=0", [])?;
        assert!(!deliver_phone(&client, &activity, data, &config, &notice).await?);
        assert_eq!(
            activity.work_notice(notice.id)?.unwrap().phone_status,
            "accepted"
        );
        let requests = mock.await?;
        assert_eq!(
            requests[0]["idempotency_key"],
            requests[1]["idempotency_key"]
        );
        assert_eq!(
            requests[1]["include_subscription_ids"],
            json!([subscription])
        );
        assert_eq!(
            requests[1]["data"],
            json!({"v":1,"machine":"test-machine","notice":notice.id})
        );
        assert!(!requests[1].to_string().contains("private task"));
        Ok(())
    }
}
