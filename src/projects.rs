//! Projects started from a direct request to a resident assistant. The launch is recorded in
//! the assistant's conversation before any filesystem or GitHub work happens. The host reads
//! it from the same store that feeds desktop and phone conversations.
use crate::{
    activity::{Activity, ItemKind, Origin, Shared},
    github::templates::{self, AccountTemplates},
    storage::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) const APPROVAL_SECONDS: i64 = 30 * 60;

pub fn clone_parent(data: &Path) -> Option<PathBuf> {
    let settings: Value =
        serde_json::from_slice(&std::fs::read(data.join("remote/projects.json")).ok()?).ok()?;
    PathBuf::from(settings["clone_dir"].as_str()?)
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir())
}

fn default_parent(data: &Path) -> Option<PathBuf> {
    clone_parent(data).or_else(|| {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join("Projects"))
            .filter(|path| path.is_absolute())
    })
}

/// Owned templates first, then shared templates and public matches. The assistant uses the
/// descriptions as catalog data, and may move on without a template.
pub async fn catalog(data: &Path, query: &str) -> Value {
    let (account, public) =
        tokio::join!(templates::for_account(data), templates::search(data, query),);
    let (account_status, owned, shared, account_error) = match account {
        Ok(AccountTemplates::Ready { owned, shared }) => {
            let query = query.trim().to_ascii_lowercase();
            let ranked = |mut items: Vec<templates::Template>| {
                if !query.is_empty() {
                    // Keep personal choices visible even when their name or description
                    // uses different words from the request.
                    items.sort_by_cached_key(|template| {
                        let text = format!(
                            "{} {}",
                            template.full_name,
                            template.description.as_deref().unwrap_or("")
                        )
                        .to_ascii_lowercase();
                        std::cmp::Reverse(
                            query
                                .split_whitespace()
                                .filter(|word| text.contains(word))
                                .count(),
                        )
                    });
                }
                items.truncate(12);
                items
            };
            ("ready", ranked(owned), ranked(shared), None)
        }
        Ok(AccountTemplates::NoCli) => ("no_cli", vec![], vec![], None),
        Ok(AccountTemplates::SignedOut) => ("signed_out", vec![], vec![], None),
        Err(error) => ("unavailable", vec![], vec![], Some(error.to_string())),
    };
    let (public, public_error) = match public {
        Ok(items) => (items.into_iter().take(12).collect::<Vec<_>>(), None),
        Err(error) => (vec![], Some(error.to_string())),
    };
    json!({
        "default_directory": default_parent(data),
        "github_account": account_status,
        "owned": owned, "shared": shared, "public": public,
        "account_error": account_error, "public_error": public_error,
    })
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Launch {
    name: String,
    brief: String,
    directory: Option<PathBuf>,
    template: Option<String>,
    #[serde(default)]
    template_private: bool,
    github: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct Job {
    launch: Launch,
    approval: Option<String>,
    root: PathBuf,
    repository: Option<String>,
    project: Option<String>,
    thread: Option<String>,
}

fn update(db: &Activity, id: i64, status: &str, job: &Job, message: &str) -> Result<()> {
    db.connection().execute(
        "UPDATE items SET status=?2, text=?3, data=CASE WHEN EXISTS (SELECT 1 FROM assignments WHERE id=?1) THEN json_set(?4,'$.outcome',(SELECT COALESCE(outcome,'working') FROM assignments WHERE id=?1)) ELSE ?4 END, updated_at=?5
         WHERE id=?1 AND kind='project_launch'",
        rusqlite::params![
            id,
            status,
            message,
            serde_json::to_string(job)?,
            crate::activity::millis()
        ],
    )?;
    Ok(())
}

/// Presents an exact destination and GitHub action when the user's permission mode calls for
/// approval. Creating a GitHub repository is a separate remote write, approved on the same card.
pub fn request(
    db: &Activity,
    data: &Path,
    source: &str,
    turn: &str,
    launch: Launch,
    ask: bool,
) -> Result<Value> {
    templates::valid_project_name(&launch.name)?;
    ensure!(
        !launch.brief.trim().is_empty() && launch.brief.len() <= 8_192,
        "Give the development team a brief of 1–8192 bytes."
    );
    if let Some(template) = &launch.template {
        templates::template_repo(template)?;
    }
    let parent = launch
        .directory
        .clone()
        .or_else(|| default_parent(data))
        .context("Ask the user where the project should be saved.")?;
    ensure!(
        parent.is_absolute(),
        "Use an absolute directory on the computer running Orochi."
    );
    let parent = if parent.is_dir() || launch.directory.is_some() {
        parent
            .canonicalize()
            .context("Could not open the project directory")?
    } else {
        parent
    };
    let root = parent.join(&launch.name);
    ensure!(
        root.symlink_metadata().is_err(),
        "{} already exists",
        root.display()
    );
    let pending: bool = db.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM items WHERE thread_id=?1 AND kind='project_launch'
          AND (status IN ('awaiting_approval','queued','preparing') OR turn_id=?2))",
        [source, turn],
        |row| row.get(0),
    )?;
    ensure!(
        !pending,
        "A project launch is already recorded for this request. Check its card in the conversation."
    );
    let ask = ask || launch.github;
    let mut job = Job {
        launch,
        approval: None,
        root,
        repository: None,
        project: None,
        thread: None,
    };
    let tx = db.connection().unchecked_transaction()?;
    let id = db.item(
        source,
        turn,
        None,
        ItemKind::ProjectLaunch,
        Some(if ask { "awaiting_approval" } else { "queued" }),
        None,
        "",
        Some(&serde_json::to_string(&job)?),
    )?;
    if ask {
        let kind = if job.launch.github {
            "New private GitHub repository under the signed-in account"
        } else {
            "New local Git repository"
        };
        let template = job.launch.template.as_deref().unwrap_or("No template");
        let question = json!({
            "toolCall": {
                "title": format!("Create {} and start development?", job.launch.name),
                "rawInput": { "command": format!("{kind}\nTemplate: {template}\nFolder: {}", job.root.display()) },
            },
            "options": [{"optionId":"create","name":"Create and start","kind":"allow_once"}],
        });
        let prompt = db.open_prompt(
            source,
            turn,
            None,
            Some(id),
            "permission",
            &question.to_string(),
        )?;
        db.expire_prompt_after(&prompt, APPROVAL_SECONDS)?;
        job.approval = Some(prompt);
        update(db, id, "awaiting_approval", &job, "")?;
    }
    tx.commit()?;
    Ok(json!({
        "project": job.launch.name, "directory": job.root, "launch": id,
        "status": if ask { "awaiting_approval" } else { "queued" },
        "note": "The assistant conversation shows a status card with the development conversation when it opens. Do not report it as started yet.",
    }))
}

/// A previous host may have stopped in the middle of a checkout. Keep any repository it
/// already created and show that the operation was interrupted.
pub fn recover(db: &Activity, source: &str) -> Result<()> {
    db.connection().execute(
        "UPDATE items SET status='failed', text='The project launch was interrupted. Check the destination before trying again.', updated_at=?2
         WHERE thread_id=?1 AND kind='project_launch' AND status='preparing'",
        rusqlite::params![source, crate::activity::millis()],
    )?;
    Ok(())
}

/// Only the assistant's own host processes its queued launches. Wait for an answered prompt
/// before claiming one, then let the network and Git work run outside the activity mutex.
pub fn advance(
    workers: &mut tokio::task::JoinSet<()>,
    db: &Shared,
    source: &str,
    data: &Path,
    config: &Path,
) -> Result<()> {
    while let Some(done) = workers.try_join_next() {
        done.context("project launch worker failed")?;
    }
    if !workers.is_empty() {
        return Ok(());
    }
    let claimed = {
        let db = db.lock().expect("activity store");
        use rusqlite::OptionalExtension;
        let pending = db
            .connection()
            .query_row(
                "SELECT id, data FROM items INDEXED BY items_launches
             WHERE thread_id=?1 AND kind='project_launch' AND status IN ('queued','awaiting_approval') ORDER BY id LIMIT 1",
                [source],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((id, payload)) = pending else {
            return Ok(());
        };
        let job: Job = serde_json::from_str(&payload)?;
        if let Some(prompt) = &job.approval {
            db.expire_prompt(prompt)?;
            match db.prompt_answer(prompt)? {
                None => return Ok(()),
                Some(Some(answer)) if answer == "create" => {}
                _ => return update(&db, id, "declined", &job, ""),
            }
        }
        update(&db, id, "preparing", &job, "")?;
        (id, job)
    };
    let (id, mut job) = claimed;
    let (db, data, config) = (db.clone(), data.to_owned(), config.to_owned());
    workers.spawn(async move {
        let outcome = launch(&db, &data, &config, id, &mut job).await;
        let db = db.lock().expect("activity store");
        let written = match outcome {
            Ok(()) => update(&db, id, "started", &job, ""),
            Err(error) => update(&db, id, "failed", &job, &format!("{error:#}")),
        };
        if let Err(error) = written {
            tracing::warn!(%error, "could not record project launch");
        }
    });
    Ok(())
}

async fn launch(db: &Shared, data: &Path, config: &Path, id: i64, job: &mut Job) -> Result<()> {
    let parent = job
        .root
        .parent()
        .context("The project needs a parent directory")?;
    if job.launch.directory.is_none() {
        std::fs::create_dir_all(parent)?;
    }
    let parent = parent
        .canonicalize()
        .context("Could not open the project directory")?;
    let source = job.launch.template.as_deref();
    let root = if job.launch.github {
        let (root, url) =
            templates::create_private(data, source, &parent, &job.launch.name).await?;
        job.repository = Some(url);
        root
    } else if let Some(source) = source {
        templates::clone_local(
            data,
            source,
            job.launch.template_private,
            &parent,
            &job.launch.name,
        )
        .await?
    } else {
        templates::init_local(&parent, &job.launch.name).await?
    };
    job.root = root;
    let store = Store::open(data)?;
    let permission = crate::config::Config::load(config)?
        .scheduler
        .conversation_permission();
    let branch = crate::context::git(&job.root, &["branch", "--show-current"]);
    let thread = {
        let db = db.lock().expect("activity store");
        let tx = db.connection().unchecked_transaction()?;
        let project = db.project_for(&job.root, &store.salt()?)?;
        let thread = db.create_thread(
            &project,
            &job.root,
            branch.as_deref().map(str::trim),
            &store.repository_id(&job.root)?,
            Origin::Desktop,
            &Default::default(),
            permission.key(),
        )?;
        db.title(&thread, &format!("Develop {}", job.launch.name), false)?;
        let turn =
            db.queue_turn_in_transaction(&thread, job.launch.brief.trim(), &[], "auto", "acp")?;
        db.turn_origin(&turn, "project_launch")?;
        let source: String =
            db.connection()
                .query_row("SELECT thread_id FROM items WHERE id=?1", [id], |row| {
                    row.get(0)
                })?;
        db.open_assignment(id, &source, &thread, &turn, job.launch.brief.trim())?;
        job.project = Some(project);
        job.thread = Some(thread.clone());
        update(&db, id, "preparing", job, "")?;
        tx.commit()?;
        thread
    };
    let (data, config) = (data.to_owned(), config.to_owned());
    tokio::task::spawn_blocking(move || start_thread_host(&data, &config, &thread)).await?
}

pub(crate) fn start_thread_host(data: &Path, config: &Path, thread: &str) -> Result<()> {
    let binary = std::env::current_exe()?;
    let global = [
        "--config".into(),
        config.as_os_str().to_owned(),
        "--data-dir".into(),
        data.as_os_str().to_owned(),
    ];
    let result = crate::chat::host::spawn(&binary, &global, data, thread);
    // A desktop or phone may have opened this conversation while Brain started its host.
    if result.is_err()
        && let Ok(db) = Activity::attach(data, 30)
        && crate::chat::host::running(&db, thread).unwrap_or(false)
    {
        return Ok(());
    }
    result
}
