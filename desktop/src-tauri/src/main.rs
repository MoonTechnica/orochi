#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The shell. It owns a window and a connection, and does nothing else: every command below
//! is one call into `view`, which is where the app's behavior lives and where it is tested.
use orochi::activity::ProjectRow;
use orochi_desktop::view::{
    AgentRow, Client, Folder, PendingLogin, Prompt, Remembered, RouteStats, Said,
};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

#[cfg(any(test, not(target_os = "macos")))]
mod login_terminal;

/// The one connection this window reads through. `Client` is not `Sync` (a SQLite connection
/// is not), so the window holds it behind a mutex and never across an await.
struct Open(Arc<Mutex<Client>>);

/// The shells in the window's terminal tabs.
struct Shells(orochi_desktop::term::Terminals);

/// The person's browser tabs: one connection to the broker per conversation, set up once.
#[derive(Default)]
struct Views {
    ready: Mutex<bool>,
    #[cfg(unix)]
    clients:
        Mutex<std::collections::HashMap<String, std::sync::Arc<Mutex<orochi::browser::Client>>>>,
}

fn fail(error: anyhow::Error) -> String {
    format!("{error:#}")
}

/// The folders a thread can be started in, and starting one. Choosing where the work happens
/// is the one thing a window must ask before anything else can be done.
#[tauri::command(async)]
fn folders(open: State<'_, Open>) -> Result<Vec<Folder>, String> {
    open.0.lock().unwrap().folders().map_err(fail)
}

/// Adds a folder as a project, with no thread in it yet.
#[tauri::command(async)]
fn add_project(open: State<'_, Open>, root: String) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .add_project(std::path::Path::new(&root))
        .map_err(fail)
}

#[tauri::command]
async fn github_templates(
    open: State<'_, Open>,
    query: String,
) -> Result<Vec<orochi::github::templates::Template>, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::github::templates::search(&data, &query)
        .await
        .map_err(fail)
}

#[tauri::command]
async fn github_account_templates(
    open: State<'_, Open>,
) -> Result<orochi::github::templates::AccountTemplates, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::github::templates::for_account(&data)
        .await
        .map_err(fail)
}

#[tauri::command]
async fn clone_project_template(
    open: State<'_, Open>,
    template: String,
    private: bool,
    parent: String,
    name: String,
) -> Result<String, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    let root = orochi::github::templates::clone_local(
        &data,
        &template,
        private,
        std::path::Path::new(&parent),
        &name,
    )
    .await
    .map_err(fail)?;
    Ok(root.to_string_lossy().into_owned())
}

/// A worktree takes seconds to check out in a large repository, so it is made off the window's
/// thread and without holding its connection: the window goes on drawing what is being done.
#[tauri::command]
async fn new_thread(
    open: State<'_, Open>,
    root: String,
    worktree: Option<bool>,
    sandbox: Option<String>,
) -> Result<String, String> {
    let mut root = std::path::PathBuf::from(root);
    if worktree.unwrap_or(false) {
        let (config, _) = open.0.lock().unwrap().paths();
        root = tauri::async_runtime::spawn_blocking(move || {
            orochi_desktop::view::make_worktree(&config, &root)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    }
    open.0
        .lock()
        .unwrap()
        .new_thread(&root, false, sandbox.as_deref())
        .map_err(fail)
}

#[cfg(windows)]
const OROCHI_SIDECAR: &str = "orochi.exe";
#[cfg(not(windows))]
const OROCHI_SIDECAR: &str = "orochi";

/// The `orochi` this window starts: `OROCHI_BIN`, then the one shipped beside this window,
/// then the one the user would run. A window opened from Finder has no shell `PATH`, so a
/// sibling is what makes a packaged app work at all.
fn orochi() -> std::path::PathBuf {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(OROCHI_SIDECAR)))
        .filter(|path| path.is_file());
    std::env::var_os("OROCHI_BIN")
        .map(std::path::PathBuf::from)
        .or(beside)
        .unwrap_or_else(|| OROCHI_SIDECAR.into())
}

/// The Sandboxes screen. It asks Incus through the VM, so it is read off the connection.
#[tauri::command]
async fn sandboxes(
    open: State<'_, Open>,
    project: Option<String>,
) -> Result<orochi_desktop::view::Sandboxes, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::sandboxes(&config, &data, project.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

// Settings → MCP servers, Skills, Plugins: what every agent Orochi starts is given.
use orochi_desktop::extensions as ext;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)
}

/// Every server, asking each remote one whether it is signed in, so off the connection.
#[tauri::command]
async fn mcp_list(open: State<'_, Open>, root: Option<String>) -> Result<ext::McpList, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    ext::mcp_list(&config, &data, root.as_deref().map(std::path::Path::new))
        .await
        .map_err(fail)
}

#[tauri::command(async)]
fn mcp_get(open: State<'_, Open>, name: String) -> Result<ext::McpForm, String> {
    let (config, _) = open.0.lock().unwrap().paths();
    ext::mcp_get(&config, &name).map_err(fail)
}

#[tauri::command(async)]
fn mcp_save(
    open: State<'_, Open>,
    original: Option<String>,
    server: ext::McpForm,
) -> Result<(), String> {
    let (config, _) = open.0.lock().unwrap().paths();
    ext::mcp_save(&config, original.as_deref(), server).map_err(fail)
}

#[tauri::command(async)]
fn mcp_remove(open: State<'_, Open>, name: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    ext::mcp_remove(&config, &data, &name).map_err(fail)?;
    orochi::extend::forget(&data, orochi::extend::Kind::McpServer, &name);
    Ok(())
}

/// Opens the browser and waits for it to come back: minutes, so never on the connection.
#[tauri::command]
async fn mcp_login(open: State<'_, Open>, name: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    ext::mcp_login(&config, &data, &name).await.map_err(fail)
}

#[tauri::command(async)]
fn mcp_logout(open: State<'_, Open>, name: String) -> Result<bool, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    ext::mcp_logout(&config, &data, &name).map_err(fail)
}

#[tauri::command(async)]
fn mcp_decide(
    open: State<'_, Open>,
    root: String,
    name: String,
    digest: String,
    allow: bool,
) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    ext::mcp_decide(&data, std::path::Path::new(&root), &name, &digest, allow).map_err(fail)
}

#[tauri::command(async)]
fn execution_profiles(open: State<'_, Open>) -> Result<Vec<orochi::profiles::Profile>, String> {
    let (config, _) = open.0.lock().unwrap().paths();
    ext::profiles(&config).map_err(fail)
}

#[tauri::command]
async fn save_execution_profiles(
    open: State<'_, Open>,
    expected: Vec<orochi::profiles::Profile>,
    profiles: Vec<orochi::profiles::Profile>,
) -> Result<(), String> {
    let (config, _) = open.0.lock().unwrap().paths();
    blocking(move || ext::save_profiles(&config, &expected, profiles)).await
}

#[tauri::command]
async fn preview_profile(
    open: State<'_, Open>,
    request: ext::PreviewRequest,
) -> Result<serde_json::Value, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    blocking(move || ext::preview_profile(&orochi(), &config, &data, &request)).await
}

#[tauri::command]
async fn extensions(open: State<'_, Open>) -> Result<ext::Extensions, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    blocking(move || Ok(ext::extensions(&config, &data))).await
}

#[tauri::command(async)]
fn extension_toggle(open: State<'_, Open>, id: String, on: bool) -> Result<(), String> {
    let (config, _) = open.0.lock().unwrap().paths();
    ext::toggle(&config, &id, on).map_err(fail)
}

#[tauri::command(async)]
fn extensions_machine(open: State<'_, Open>, on: bool) -> Result<(), String> {
    let (config, _) = open.0.lock().unwrap().paths();
    ext::set_machine(&config, on).map_err(fail)
}

#[tauri::command(async)]
fn skill_add(open: State<'_, Open>, path: String) -> Result<orochi::skills::Skill, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::skills::add(&data, std::path::Path::new(&path)).map_err(fail)
}

#[tauri::command(async)]
fn skill_create(
    open: State<'_, Open>,
    name: String,
    description: String,
    body: String,
) -> Result<orochi::skills::Skill, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::skills::create(&data, &name, &description, &body).map_err(fail)
}

#[tauri::command(async)]
fn skill_remove(open: State<'_, Open>, name: String) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::skills::remove(&data, &name).map_err(fail)?;
    orochi::extend::forget(&data, orochi::extend::Kind::Skill, &name);
    Ok(())
}

/// Fetches from Git when given an address: off the connection.
#[tauri::command]
async fn plugin_install(
    open: State<'_, Open>,
    source: String,
    plugin: Option<String>,
) -> Result<orochi::plugins::Outcome, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    blocking(move || orochi::plugins::install(&data, &source, plugin.as_deref())).await
}

#[tauri::command(async)]
fn plugin_remove(open: State<'_, Open>, name: String) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::plugins::remove(&data, &name).map_err(fail)?;
    orochi::extend::forget(&data, orochi::extend::Kind::Plugin, &name);
    Ok(())
}

/// The Setup screen: what is installed and signed in, and what a window should offer first.
#[tauri::command]
async fn setup_status(open: State<'_, Open>) -> Result<orochi_desktop::view::Setup, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || orochi_desktop::view::setup(&config, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)
}

/// Stores the key a cloud decision model is reached with.
#[tauri::command(async)]
fn decision_key(open: State<'_, Open>, provider: String, key: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    orochi_desktop::view::decision_key(&config, &data, &provider, &key).map_err(fail)
}

#[tauri::command(async)]
fn pending_logins(open: State<'_, Open>) -> Result<Vec<PendingLogin>, String> {
    open.0.lock().unwrap().pending_logins().map_err(fail)
}

/// Open one Terminal for pending sign-ins or an explicitly selected agent.
#[tauri::command(async)]
fn setup_login(open: State<'_, Open>, agent: Option<String>) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    let login = orochi_desktop::view::login_invocation(&orochi(), &config, &data, agent.as_deref())
        .map_err(fail)?;
    open_login(login)
}

#[tauri::command(async)]
fn login_from_message(open: State<'_, Open>, thread: String, seq: i64) -> Result<bool, String> {
    let login = open
        .0
        .lock()
        .unwrap()
        .login_from_message(&orochi(), &thread, seq)
        .map_err(fail)?;
    let Some(login) = login else { return Ok(false) };
    open_login(login)?;
    Ok(true)
}

fn open_login(login: std::process::Command) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let command = orochi_desktop::view::terminal_words(&login).map_err(fail)?;
        in_terminal(&command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        login_terminal::open(login).map_err(|error| error.to_string())
    }
}

/// Stops a setup job: the whole process group, so nothing it started is left downloading.
#[tauri::command(async)]
fn cancel_job(open: State<'_, Open>, id: String) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi_desktop::view::cancel_job(&data, &id).map_err(fail)
}

/// Opens an agent's install instructions in the browser, from the Setup screen.
#[tauri::command(async)]
fn open_docs(open: State<'_, Open>, url: String) -> Result<(), String> {
    let (config, _) = open.0.lock().unwrap().paths();
    orochi_desktop::view::open_docs(&config, &url).map_err(fail)
}

/// The project's GitHub issues. `gh` asks GitHub, so none of these hold the connection, and a
/// failure says which kind it is so the page can offer the way out.
async fn off_connection<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, orochi_desktop::view::IssueError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| anyhow::anyhow!(e))
        .and_then(|done| done)
        .map_err(Into::into)
}

#[tauri::command]
async fn board_issues(
    open: State<'_, Open>,
    thread: String,
    link: Option<String>,
) -> Result<orochi::github::BoardIssues, orochi_desktop::view::IssueError> {
    let (data, root) = {
        let client = open.0.lock().unwrap();
        (client.paths().1, client.cwd(&thread)?)
    };
    off_connection(move || orochi_desktop::view::board_issues(&data, &root, link.as_deref())).await
}

#[tauri::command]
async fn issues(
    open: State<'_, Open>,
    root: String,
    state: String,
) -> Result<orochi::github::Listing, orochi_desktop::view::IssueError> {
    let (_, data) = open.0.lock().unwrap().paths();
    off_connection(move || orochi_desktop::view::issues(&data, std::path::Path::new(&root), &state))
        .await
}

#[tauri::command]
async fn issue(
    open: State<'_, Open>,
    root: String,
    number: u64,
) -> Result<orochi::github::Issue, orochi_desktop::view::IssueError> {
    let (_, data) = open.0.lock().unwrap().paths();
    off_connection(move || orochi_desktop::view::issue(&data, std::path::Path::new(&root), number))
        .await
}

#[tauri::command]
async fn issue_draft(
    open: State<'_, Open>,
    root: String,
    number: u64,
) -> Result<orochi_desktop::view::IssueDraft, orochi_desktop::view::IssueError> {
    let (_, data) = open.0.lock().unwrap().paths();
    off_connection(move || {
        orochi_desktop::view::issue_draft(&data, std::path::Path::new(&root), number)
    })
    .await
}

#[tauri::command]
async fn issue_comment(
    open: State<'_, Open>,
    root: String,
    number: u64,
    body: String,
) -> Result<orochi::github::Comment, orochi_desktop::view::IssueError> {
    let (_, data) = open.0.lock().unwrap().paths();
    off_connection(move || {
        orochi_desktop::view::issue_comment(&data, std::path::Path::new(&root), number, &body)
    })
    .await
}

/// Opens Terminal on `gh auth login`, for a project's host or for GitHub.com.
#[tauri::command(async)]
fn github_login(open: State<'_, Open>, root: Option<String>) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    let command = match root {
        Some(root) => {
            orochi_desktop::view::github_login_command(&data, std::path::Path::new(&root))
                .map_err(fail)?
        }
        None => {
            let gh = orochi::github::gh(&data).map_err(fail)?;
            orochi::github::public_login_command(&gh)
        }
    };
    in_terminal(&command)
}

/// Puts the GitHub CLI in, as `orochi setup` does: the pinned release, checked, under the
/// data directory.
#[tauri::command]
async fn github_install(open: State<'_, Open>) -> Result<(), String> {
    let (_, data) = open.0.lock().unwrap().paths();
    orochi::setup::install_gh(&data, orochi::setup::GH_RELEASES)
        .await
        .map_err(fail)
}

#[tauri::command(async)]
fn open_issue(root: String, number: Option<u64>) -> Result<(), String> {
    orochi_desktop::view::open_issue(std::path::Path::new(&root), number).map_err(fail)
}

/// Stores an API key for agents in sandboxes; the value goes straight to the keychain.
#[tauri::command(async)]
fn sandbox_secret(open: State<'_, Open>, name: String, value: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    orochi_desktop::view::sandbox_secret(&config, &data, &name, &value).map_err(fail)
}

/// Opens Terminal on `orochi sandbox login <agent>`: a browser sign-in and a token pasted
/// back, which only a terminal can take.
#[tauri::command(async)]
fn sandbox_login(open: State<'_, Open>, agent: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    let command = orochi_desktop::view::sandbox_login_command(&orochi(), &config, &data, &agent)
        .map_err(fail)?;
    in_terminal(&command)
}

/// Runs one command in a new Terminal window.
fn in_terminal(command: &str) -> Result<(), String> {
    let script = format!(
        "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
        command.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let status = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Terminal could not be opened".into())
    }
}

// The sidebar's context menus: a thread or a project renamed, pinned, archived, hidden or
// deleted is a row changed, and the window redraws from the view like anyone else.

#[tauri::command(async)]
fn rename_thread(open: State<'_, Open>, thread: String, title: String) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .rename_thread(&thread, &title)
        .map_err(fail)
}

#[tauri::command(async)]
fn pin_thread(open: State<'_, Open>, thread: String, pinned: bool) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .pin_thread(&thread, pinned)
        .map_err(fail)
}

#[tauri::command(async)]
fn archive_thread(open: State<'_, Open>, thread: String, archived: bool) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .archive_thread(&thread, archived)
        .map_err(fail)
}

/// Deletes one conversation. The window asks first; this does it.
#[tauri::command(async)]
fn delete_thread(open: State<'_, Open>, thread: String) -> Result<(), String> {
    open.0.lock().unwrap().delete_thread(&thread).map_err(fail)
}

/// Deletes a thread worktree with the conversations in it, and says which those were.
#[tauri::command(async)]
fn delete_worktree(open: State<'_, Open>, cwd: String) -> Result<Vec<String>, String> {
    open.0.lock().unwrap().delete_worktree(&cwd).map_err(fail)
}

#[tauri::command(async)]
fn rename_project(open: State<'_, Open>, project: String, name: String) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .rename_project(&project, &name)
        .map_err(fail)
}

#[tauri::command(async)]
fn pin_project(open: State<'_, Open>, project: String, pinned: bool) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .pin_project(&project, pinned)
        .map_err(fail)
}

#[tauri::command(async)]
fn hide_project(open: State<'_, Open>, project: String, hidden: bool) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .hide_project(&project, hidden)
        .map_err(fail)
}

/// Deletes a project and every conversation in it. The window asks first; this does it.
#[tauri::command(async)]
fn delete_project(open: State<'_, Open>, project: String) -> Result<usize, String> {
    open.0
        .lock()
        .unwrap()
        .delete_project(&project)
        .map_err(fail)
}

/// Shows a folder in the Finder.
#[tauri::command(async)]
fn open_folder(open: State<'_, Open>, root: String) -> Result<(), String> {
    open.0.lock().unwrap().open_folder(&root).map_err(fail)
}

/// Opens Terminal on `orochi chat --thread <id>` in the thread's folder: the conversation
/// carries on there, as `/desktop` hands one the other way in Claude Code.
#[tauri::command(async)]
fn open_terminal(open: State<'_, Open>, thread: String) -> Result<(), String> {
    let command = open
        .0
        .lock()
        .unwrap()
        .terminal_command(&orochi(), &thread)
        .map_err(fail)?;
    in_terminal(&command)
}

/// One sandbox operation, started in the background; the screen follows its output.
#[tauri::command(async)]
fn sandbox_job(
    open: State<'_, Open>,
    request: orochi::sandbox::jobs::Request,
) -> Result<String, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    orochi_desktop::view::sandbox_job(&orochi(), &config, &data, request).map_err(fail)
}

/// Where a folder's agents run, and whether a new project should be asked.
#[tauri::command(async)]
fn placement(
    open: State<'_, Open>,
    root: String,
) -> Result<orochi_desktop::view::Placement, String> {
    open.0
        .lock()
        .unwrap()
        .placement(std::path::Path::new(&root))
        .map_err(fail)
}

/// Decides where a folder's agents run. Making a sandbox takes a while, so it runs off the
/// window's connection and the window stays responsive.
#[tauri::command]
async fn place(
    open: State<'_, Open>,
    root: String,
    mode: String,
    docker: bool,
) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    orochi_desktop::view::prepare_place(&config, &data, &mode)
        .await
        .map_err(fail)?;
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::place(&config, &data, std::path::Path::new(&root), &mode, docker)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// One look at a thread: has the agent running it gone, and is anything waiting to be run.
#[tauri::command(async)]
fn watch(open: State<'_, Open>, thread: String) -> Result<orochi_desktop::view::Watch, String> {
    open.0.lock().unwrap().watch(&thread).map_err(fail)
}

/// Starts the thread's host if it has none, so a message sent here actually runs. A thread a
/// terminal is holding keeps its owner; this never takes one over.
#[tauri::command]
async fn ensure_host(open: State<'_, Open>, thread: String) -> Result<bool, String> {
    let (needed, (config, data)) = {
        let client = open.0.lock().unwrap();
        (client.needs_host(&thread).map_err(fail)?, client.paths())
    };
    if !needed {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::start_host(&orochi(), &config, &data, &thread)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)?;
    Ok(true)
}

#[tauri::command(async)]
fn room(open: State<'_, Open>, thread: String) -> Result<Vec<Said>, String> {
    open.0.lock().unwrap().room(&thread).map_err(fail)
}

/// What agents said to each other lately across every conversation, for the office.
#[tauri::command(async)]
fn chatter(open: State<'_, Open>, since: i64) -> Result<Vec<orochi_desktop::view::Talk>, String> {
    open.0.lock().unwrap().chatter(since, 60).map_err(fail)
}

/// Leaves a note in the room. It reaches the agents when they next read their messages; with
/// a `member` it is a reply in that member's thread, and a mention reaches whoever it names.
#[tauri::command(async)]
fn reply(
    open: State<'_, Open>,
    thread: String,
    root: String,
    text: String,
    files: Option<Vec<std::path::PathBuf>>,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .reply_with(&thread, &root, &text, &files.unwrap_or_default())
        .map_err(fail)
}

#[tauri::command(async)]
fn say(
    open: State<'_, Open>,
    thread: String,
    to: Option<String>,
    text: String,
    member: Option<String>,
    also_channel: Option<bool>,
    files: Option<Vec<std::path::PathBuf>>,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .say_with(
            &thread,
            to.as_deref(),
            &text,
            member.as_deref(),
            &files.unwrap_or_default(),
            also_channel.unwrap_or(false),
        )
        .map_err(fail)
}

/// The agents the lead works with in one conversation: a thread each in the channel.
#[tauri::command(async)]
fn members(open: State<'_, Open>, thread: String) -> Result<Vec<orochi::activity::Member>, String> {
    open.0.lock().unwrap().members(&thread).map_err(fail)
}

#[tauri::command(async)]
fn rename_member(
    open: State<'_, Open>,
    thread: String,
    member: String,
    name: String,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .rename_member(&thread, &member, &name)
        .map_err(fail)
}

/// What the agents have said to the user that they have not seen yet.
#[tauri::command(async)]
fn mentions(open: State<'_, Open>) -> Result<Vec<orochi::activity::Mention>, String> {
    open.0.lock().unwrap().mentions().map_err(fail)
}

#[tauri::command(async)]
fn see_mentions(open: State<'_, Open>, thread: String) -> Result<(), String> {
    open.0.lock().unwrap().see_mentions(&thread).map_err(fail)
}

#[tauri::command(async)]
fn agents(open: State<'_, Open>) -> Result<Vec<AgentRow>, String> {
    open.0.lock().unwrap().agents().map_err(fail)
}

/// Reads again the quota of each account whose last reading has expired, so the status bar keeps
/// what each account has left (the console does the same before each run). A probe only reads what
/// the CLI shows; an account whose reading is still fresh is not asked again.
#[tauri::command]
async fn refresh_quota(open: State<'_, Open>) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    // The store is not `Send`, so the probes run on a blocking thread that owns it.
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<()> {
        let config = orochi::config::Config::load(&config)?;
        let store = orochi::storage::Store::open(&data)?;
        tauri::async_runtime::block_on(orochi::quota_sources::refresh_stale(&config, &store))?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

// Residents, routines, notices and the keeper (`docs/resident-agent-design.md` §14).
#[tauri::command(async)]
fn residents(open: State<'_, Open>) -> Result<Vec<serde_json::Value>, String> {
    open.0.lock().unwrap().residents().map_err(fail)
}

#[tauri::command(async)]
fn routines(open: State<'_, Open>) -> Result<Vec<serde_json::Value>, String> {
    open.0.lock().unwrap().routines().map_err(fail)
}

#[tauri::command(async)]
fn routine_firings(
    open: State<'_, Open>,
    id: String,
) -> Result<Vec<orochi::activity::routines::Firing>, String> {
    open.0.lock().unwrap().routine_firings(&id).map_err(fail)
}

#[tauri::command(async)]
fn routine_preview(
    open: State<'_, Open>,
    when: String,
    count: Option<usize>,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .routine_preview(&when, count.unwrap_or(3))
        .map_err(fail)
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn routine_add(
    open: State<'_, Open>,
    thread: String,
    when: String,
    name: String,
    instruction: String,
    notify: String,
    catchup: String,
    watch: Option<String>,
    every: Option<String>,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .routine_add(
            &orochi(),
            &thread,
            &when,
            &name,
            &instruction,
            &notify,
            &catchup,
            watch.as_deref().unwrap_or(""),
            every.as_deref().unwrap_or(""),
        )
        .map_err(fail)
}

/// Runs a watch's command once, as the keeper would, so it can be tried before it is made.
#[tauri::command]
async fn routine_try(
    open: State<'_, Open>,
    thread: String,
    command: String,
) -> Result<serde_json::Value, String> {
    let (config_path, data) = open.0.lock().unwrap().paths();
    let config = orochi::config::Config::load(&config_path).map_err(fail)?;
    let (ok, output) = tauri::async_runtime::spawn_blocking(move || {
        let activity = orochi::activity::Activity::open(&data, config.activity.retention_days)?;
        let thread = activity
            .resolve_thread(&thread)?
            .ok_or_else(|| anyhow::anyhow!("no thread {thread}"))?;
        tauri::async_runtime::block_on(orochi::routines::api::try_watch(
            &config, &data, &thread, &activity, &command,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)?;
    Ok(serde_json::json!({ "ok": ok, "output": output }))
}

#[tauri::command(async)]
fn routine_action(
    open: State<'_, Open>,
    id: String,
    action: String,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .routine_action(&orochi(), &id, &action)
        .map_err(fail)
}

/// A page the assistant read for an answer, opened in the browser.
#[tauri::command(async)]
fn open_source(open: State<'_, Open>, thread: String, url: String) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .open_source(&thread, &url)
        .map_err(fail)
}

#[tauri::command(async)]
fn resident_add(
    open: State<'_, Open>,
    name: String,
    instruction: String,
    language: Option<String>,
) -> Result<serde_json::Value, String> {
    let client = open.0.lock().unwrap();
    let made = client
        .resident_add(&name, &instruction, language.as_deref())
        .map_err(fail)?;
    client.ensure_keeper(&orochi());
    Ok(made)
}

#[tauri::command(async)]
fn resident_action(
    open: State<'_, Open>,
    name: String,
    action: String,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .resident_action(&name, &action)
        .map_err(fail)
}

#[tauri::command(async)]
fn resident_notes(open: State<'_, Open>, name: String) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().resident_notes(&name).map_err(fail)
}

#[tauri::command(async)]
fn save_resident(
    open: State<'_, Open>,
    name: String,
    notes: String,
    instruction: String,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .save_resident(&name, &notes, &instruction)
        .map_err(fail)
}

#[tauri::command(async)]
fn resident_policy(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().resident_policy().map_err(fail)
}

#[tauri::command(async)]
fn set_resident_reach(
    open: State<'_, Open>,
    name: String,
    reach: String,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .set_resident_reach(&name, &reach)
        .map_err(fail)
}

#[tauri::command(async)]
fn save_resident_policy(
    open: State<'_, Open>,
    name: String,
    policy: String,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .save_resident_policy(&name, &policy)
        .map_err(fail)
}

#[tauri::command(async)]
fn notices(
    open: State<'_, Open>,
    unread: Option<bool>,
) -> Result<Vec<orochi::activity::residents::Notice>, String> {
    open.0
        .lock()
        .unwrap()
        .notices(unread.unwrap_or(false))
        .map_err(fail)
}

#[tauri::command(async)]
fn read_notices(open: State<'_, Open>, id: Option<i64>) -> Result<(), String> {
    open.0.lock().unwrap().read_notices(id).map_err(fail)
}

#[tauri::command(async)]
fn keeper(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().keeper().map_err(fail)
}

#[tauri::command(async)]
fn keeper_login(open: State<'_, Open>, on: bool) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .keeper_login(&orochi(), on)
        .map_err(fail)
}

#[tauri::command(async)]
fn notify_settings(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().notify_settings().map_err(fail)
}

#[tauri::command(async)]
fn save_section(
    open: State<'_, Open>,
    section: String,
    value: serde_json::Value,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .save_section(&section, &value)
        .map_err(fail)
}

#[tauri::command(async)]
fn notify_key(
    open: State<'_, Open>,
    action: String,
    key: Option<String>,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .notify_key(&action, key.as_deref())
        .map_err(fail)
}

#[tauri::command(async)]
fn phone_forget(open: State<'_, Open>, id: String) -> Result<bool, String> {
    open.0.lock().unwrap().phone_forget(&id).map_err(fail)
}

#[tauri::command]
async fn notify_test(
    app: tauri::AppHandle,
    open: State<'_, Open>,
) -> Result<serde_json::Value, String> {
    let (config_path, data) = open.0.lock().unwrap().paths();
    let mut config = orochi::config::Config::load(&config_path).map_err(fail)?;
    let desktop_status = if config.notify.mac {
        use tauri_plugin_notification::NotificationExt;
        let result = app
            .notification()
            .builder()
            .title("Test from Orochi")
            .body("Notifications are enabled on this device.")
            .show();
        if result.is_ok() { "sent" } else { "failed" }
    } else {
        "off"
    };
    config.notify.mac = false;
    // The test holds the conversation store across its network call, which a task shared
    // between threads may not; it runs to the end on a thread of its own.
    let (id, sent) = tauri::async_runtime::spawn_blocking(move || {
        tauri::async_runtime::block_on(orochi::notify::send_test(&config, &data))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)?;
    Ok(serde_json::json!({ "notice": id, "mac": desktop_status, "phone": sent.phone }))
}

#[tauri::command(async)]
fn work_notices(
    open: State<'_, Open>,
) -> Result<Vec<orochi::activity::work_notices::WorkNotice>, String> {
    open.0.lock().unwrap().work_notices().map_err(fail)
}

#[tauri::command(async)]
fn work_notice(
    open: State<'_, Open>,
    id: i64,
) -> Result<Option<orochi::activity::work_notices::WorkNotice>, String> {
    open.0.lock().unwrap().work_notice(id).map_err(fail)
}

#[tauri::command(async)]
fn see_work_notice(open: State<'_, Open>, id: i64) -> Result<(), String> {
    open.0.lock().unwrap().see_work_notice(id).map_err(fail)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopWorkNotificationView {
    focused: bool,
    viewing: Option<String>,
    targets: Vec<String>,
    viewed_through: i64,
    sound: bool,
    japanese: bool,
}

#[tauri::command(async)]
fn desktop_work_notifications(
    app: tauri::AppHandle,
    open: State<'_, Open>,
    view: DesktopWorkNotificationView,
) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;
    let client = open.0.lock().unwrap();
    let notices = client
        .desktop_work_notifications(
            view.focused,
            view.viewing.as_deref(),
            &view.targets,
            view.viewed_through,
        )
        .map_err(fail)?;
    for notice in notices {
        let (title, body) = client
            .work_presentation(&notice, view.japanese)
            .map_err(fail)?;
        let mut builder = app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .extra("orochiWorkNotice", notice.id);
        if view.sound {
            builder = builder.sound("default");
        }
        client
            .work_desktop_result(notice.id, builder.show().is_ok())
            .map_err(fail)?;
    }
    Ok(())
}

#[tauri::command(async)]
fn touch_active(open: State<'_, Open>) -> Result<(), String> {
    open.0.lock().unwrap().touch_active().map_err(fail)
}

#[tauri::command(async)]
fn insights(open: State<'_, Open>) -> Result<Vec<RouteStats>, String> {
    open.0.lock().unwrap().insights().map_err(fail)
}

#[tauri::command(async)]
fn board(open: State<'_, Open>, thread: String) -> Result<Vec<serde_json::Value>, String> {
    open.0.lock().unwrap().board(&thread).map_err(fail)
}

#[tauri::command(async)]
fn artifact(
    open: State<'_, Open>,
    thread: String,
    request: orochi::activity::artifacts::Action,
) -> Result<serde_json::Value, String> {
    open.0
        .lock()
        .unwrap()
        .artifact(&thread, request)
        .map_err(fail)
}

#[tauri::command(async)]
fn task_add(open: State<'_, Open>, thread: String, title: String) -> Result<i64, String> {
    open.0
        .lock()
        .unwrap()
        .task_add(&thread, &title)
        .map_err(fail)
}

#[tauri::command(async)]
fn task_set(
    open: State<'_, Open>,
    thread: String,
    n: i64,
    title: Option<String>,
    status: Option<String>,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .task_set(&thread, n, title.as_deref(), status.as_deref())
        .map_err(fail)
}

#[tauri::command(async)]
fn task_delete(open: State<'_, Open>, thread: String, n: i64) -> Result<(), String> {
    open.0.lock().unwrap().task_delete(&thread, n).map_err(fail)
}

#[tauri::command(async)]
fn task_ask(open: State<'_, Open>, thread: String, n: i64, text: String) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .task_ask(&thread, n, &text)
        .map_err(fail)
}

#[tauri::command(async)]
fn team(open: State<'_, Open>, thread: String) -> Result<orochi::activity::Team, String> {
    open.0.lock().unwrap().team(&thread).map_err(fail)
}

#[tauri::command(async)]
fn tree_files(
    open: State<'_, Open>,
    thread: String,
    scope: String,
) -> Result<Vec<orochi::activity::FileRow>, String> {
    open.0
        .lock()
        .unwrap()
        .tree_files(&thread, &scope)
        .map_err(fail)
}

#[tauri::command(async)]
fn git_overview(
    open: State<'_, Open>,
    thread: String,
) -> Result<orochi_desktop::view::GitOverview, String> {
    open.0.lock().unwrap().git_overview(&thread).map_err(fail)
}

#[tauri::command(async)]
fn git_show(open: State<'_, Open>, thread: String, hash: String) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .git_show(&thread, &hash)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_patch(
    open: State<'_, Open>,
    thread: String,
    scope: String,
    path: String,
) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .tree_patch(&thread, &scope, &path)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_refresh(
    open: State<'_, Open>,
    thread: String,
) -> Result<orochi_desktop::files::TreeState, String> {
    open.0.lock().unwrap().tree_refresh(&thread).map_err(fail)
}

#[tauri::command(async)]
fn tree_list(
    open: State<'_, Open>,
    thread: String,
    dir: String,
) -> Result<Vec<orochi_desktop::files::Entry>, String> {
    open.0
        .lock()
        .unwrap()
        .tree_list(&thread, &dir)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_read(
    open: State<'_, Open>,
    thread: String,
    path: String,
) -> Result<orochi_desktop::files::FileText, String> {
    open.0
        .lock()
        .unwrap()
        .tree_read(&thread, &path)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_write(
    open: State<'_, Open>,
    thread: String,
    path: String,
    text: String,
    expect: Option<i64>,
) -> Result<orochi_desktop::files::Saved, String> {
    open.0
        .lock()
        .unwrap()
        .tree_write(&thread, &path, &text, expect)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_create(
    open: State<'_, Open>,
    thread: String,
    path: String,
    folder: bool,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .tree_create(&thread, &path, folder)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_rename(
    open: State<'_, Open>,
    thread: String,
    from: String,
    to: String,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .tree_rename(&thread, &from, &to)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_original(
    open: State<'_, Open>,
    thread: String,
    path: String,
    staged: bool,
) -> Result<Option<String>, String> {
    open.0
        .lock()
        .unwrap()
        .tree_original(&thread, &path, staged)
        .map_err(fail)
}

/// Source control (`scm.rs`). git may take a while (a hook, the network), so none of these hold
/// the connection: the folder is read under it and the command runs off it.
async fn scm<T: Send + 'static>(
    open: &State<'_, Open>,
    thread: &str,
    work: impl FnOnce(&std::path::Path, &std::path::Path) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    let (cwd, data) = {
        let mut client = open.0.lock().unwrap();
        let cwd = client.cwd(thread).map_err(fail)?;
        client.tree_forget(thread);
        (cwd, client.paths().1)
    };
    tauri::async_runtime::spawn_blocking(move || work(&cwd, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)
}

#[tauri::command]
async fn scm_changes(
    open: State<'_, Open>,
    thread: String,
) -> Result<(orochi_desktop::scm::Sync, Vec<orochi_desktop::scm::Change>), String> {
    scm(&open, &thread, |cwd, _| {
        Ok((
            orochi_desktop::scm::sync(cwd)?,
            orochi_desktop::scm::changes(cwd)?,
        ))
    })
    .await
}

#[tauri::command]
async fn scm_stage(
    open: State<'_, Open>,
    thread: String,
    paths: Vec<String>,
) -> Result<(), String> {
    scm(&open, &thread, move |cwd, _| {
        if paths.is_empty() {
            orochi_desktop::scm::stage_all(cwd)
        } else {
            orochi_desktop::scm::stage(cwd, &paths)
        }
    })
    .await
}

#[tauri::command]
async fn scm_unstage(
    open: State<'_, Open>,
    thread: String,
    paths: Vec<String>,
) -> Result<(), String> {
    scm(&open, &thread, move |cwd, _| {
        if paths.is_empty() {
            orochi_desktop::scm::unstage_all(cwd)
        } else {
            orochi_desktop::scm::unstage(cwd, &paths)
        }
    })
    .await
}

#[tauri::command]
async fn scm_discard(
    open: State<'_, Open>,
    thread: String,
    paths: Vec<String>,
) -> Result<(), String> {
    scm(&open, &thread, move |cwd, _| {
        orochi_desktop::scm::discard(cwd, &paths)
    })
    .await
}

#[tauri::command]
async fn scm_commit(
    open: State<'_, Open>,
    thread: String,
    message: String,
    all: bool,
) -> Result<orochi_desktop::scm::Committed, String> {
    scm(&open, &thread, move |cwd, _| {
        orochi_desktop::scm::commit(cwd, &message, all)
    })
    .await
}

#[tauri::command]
async fn scm_push(open: State<'_, Open>, thread: String) -> Result<String, String> {
    scm(&open, &thread, |cwd, _| orochi_desktop::scm::push(cwd)).await
}

#[tauri::command]
async fn scm_pull(open: State<'_, Open>, thread: String) -> Result<String, String> {
    scm(&open, &thread, |cwd, _| orochi_desktop::scm::pull(cwd)).await
}

#[tauri::command]
async fn scm_branches(open: State<'_, Open>, thread: String) -> Result<Vec<String>, String> {
    scm(&open, &thread, |cwd, _| orochi_desktop::scm::branches(cwd)).await
}

#[tauri::command]
async fn scm_switch(
    open: State<'_, Open>,
    thread: String,
    branch: String,
    create: bool,
) -> Result<(), String> {
    scm(&open, &thread, move |cwd, _| {
        orochi_desktop::scm::switch(cwd, &branch, create)
    })
    .await
}

#[tauri::command]
async fn scm_pull_request(
    open: State<'_, Open>,
    thread: String,
    title: String,
    body: String,
    draft: bool,
) -> Result<String, String> {
    scm(&open, &thread, move |cwd, data| {
        orochi_desktop::scm::pull_request(cwd, &orochi::github::gh(data)?, &title, &body, draft)
    })
    .await
}

#[tauri::command(async)]
fn tree_media(
    open: State<'_, Open>,
    thread: String,
    path: String,
) -> Result<orochi_desktop::files::Media, String> {
    open.0
        .lock()
        .unwrap()
        .tree_media(&thread, &path)
        .map_err(fail)
}

#[tauri::command(async)]
fn tree_find(
    open: State<'_, Open>,
    thread: String,
    query: String,
    by: String,
    limit: usize,
) -> Result<Option<Vec<orochi_desktop::files::Hit>>, String> {
    open.0
        .lock()
        .unwrap()
        .tree_find(&thread, &query, &by, limit)
        .map_err(fail)
}

#[tauri::command(async)]
fn open_path(
    open: State<'_, Open>,
    thread: String,
    path: String,
    reveal: bool,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .open_path(&thread, &path, reveal)
        .map_err(fail)
}

/// Which of the paths written in a message are there, in the order asked.
#[tauri::command(async)]
fn locate_paths(
    open: State<'_, Open>,
    thread: String,
    paths: Vec<orochi_desktop::files::Written>,
) -> Result<Vec<Option<orochi_desktop::files::Located>>, String> {
    let cwd = open.0.lock().unwrap().cwd(&thread).map_err(fail)?;
    Ok(orochi_desktop::files::locate_all(&cwd, &paths))
}

#[tauri::command(async)]
fn reveal_path(path: String) -> Result<(), String> {
    orochi_desktop::files::reveal(&path).map_err(fail)
}

#[tauri::command(async)]
fn open_web(url: String) -> Result<(), String> {
    orochi_desktop::view::open_web(&url).map_err(fail)
}

/// Comments left on a diff, sent as the next message.
#[tauri::command(async)]
fn comment(
    open: State<'_, Open>,
    thread: String,
    comments: Vec<(String, u64, String)>,
) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .comment(&thread, &comments)
        .map_err(fail)
}

#[tauri::command(async)]
fn settings(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().settings().map_err(fail)
}

#[tauri::command(async)]
fn org_roles(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    open.0.lock().unwrap().org_roles().map_err(fail)
}

#[tauri::command(async)]
fn save_org_role(
    open: State<'_, Open>,
    operation: String,
    role: orochi::org::Role,
    expected: Option<orochi::org::Role>,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .save_org_role(&operation, &role, expected.as_ref())
        .map_err(fail)
}

#[tauri::command(async)]
fn remove_org_role(open: State<'_, Open>, expected: orochi::org::Role) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .remove_org_role(&expected)
        .map_err(fail)
}

#[tauri::command(async)]
fn save_org_team(
    open: State<'_, Open>,
    enabled: bool,
    max_depth: usize,
    max_members: Option<usize>,
    max_reports: Option<usize>,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .save_org_team(enabled, max_depth, max_members, max_reports)
        .map_err(fail)
}

#[tauri::command(async)]
fn save_settings(open: State<'_, Open>, settings: serde_json::Value) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .save_settings(&settings)
        .map_err(fail)
}

#[tauri::command(async)]
fn roster(open: State<'_, Open>) -> Result<orochi::roster::Listing, String> {
    open.0.lock().unwrap().roster().map_err(fail)
}

#[tauri::command]
async fn detect_installed(
    open: State<'_, Open>,
) -> Result<orochi::harness::detect::Changes, String> {
    let (_, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || orochi_desktop::view::detect_installed(&data))
        .await
        .map_err(|error| error.to_string())?
        .map_err(fail)
}

/// The simulators on this Mac, for the Simulator tab.
#[tauri::command]
async fn simulator_devices(
    open: State<'_, Open>,
    thread: Option<String>,
    driven: Option<bool>,
) -> Result<serde_json::Value, String> {
    let (config, data, root) = {
        let client = open.0.lock().unwrap();
        let (config, data) = client.paths();
        (config, data, thread.and_then(|t| client.cwd(&t).ok()))
    };
    tauri::async_runtime::spawn_blocking(move || {
        // Listing them starts three programs of the SDKs. Asked only which ones agents drive,
        // the locks say when there is none.
        #[cfg(unix)]
        if driven == Some(true) && !orochi::simulator::lease::any(&data) {
            return Ok(serde_json::json!([]));
        }
        #[cfg(not(unix))]
        let _ = driven;
        orochi_desktop::view::simulators_for(&config, &data, root.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// A touch, a swipe, typed words or Home from the person at the window. It is their own
/// computer, so any booted simulator is theirs to use; the agents' tools hold off meanwhile,
/// as they do for a phone.
#[tauri::command]
async fn simulator_input(
    open: State<'_, Open>,
    device: String,
    input: serde_json::Value,
) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        let loaded = orochi::config::Config::load(&config)?;
        let input = serde_json::from_value(input)
            .map_err(|_| anyhow::anyhow!("invalid simulator input"))?;
        orochi_desktop::view::simulator_input(&loaded, &data, &device, input)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// The stream of a booted simulator, to look at.
#[tauri::command]
async fn simulator_watch(
    open: State<'_, Open>,
    device: Option<String>,
) -> Result<serde_json::Value, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::simulator_watch(&config, &data, device.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command]
async fn simulator_screenshot(open: State<'_, Open>, device: String) -> Result<String, String> {
    let (config, _) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::simulator_screenshot(&config, &device)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command]
async fn simulator_install_helper(open: State<'_, Open>) -> Result<(), String> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("serve-sim installation requires an Apple Silicon Mac".into());
    }
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _install = INSTALL.lock().await;
    let (config, data) = open.0.lock().unwrap().paths();
    let loaded = orochi::config::Config::load(&config).map_err(fail)?;
    #[cfg(unix)]
    if orochi::simulator::find_serve_sim(&loaded.simulator, &data).is_some() {
        return Ok(());
    }
    let _ = loaded;
    orochi::setup::install_serve_sim(&data).await.map_err(fail)
}

/// Where worktrees, a local decision model and the sandbox VM are kept. Reading the VM's
/// state runs `limactl`, so it is off the window's connection.
#[tauri::command]
async fn places(open: State<'_, Open>) -> Result<Vec<orochi::places::Place>, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || orochi_desktop::view::places(&config, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)
}

#[tauri::command(async)]
fn set_place(
    open: State<'_, Open>,
    which: String,
    path: Option<String>,
    force: bool,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .set_place(&which, path.as_deref(), force)
        .map_err(fail)
}

#[tauri::command(async)]
fn set_roster(
    open: State<'_, Open>,
    agent: String,
    models: Vec<String>,
    off: bool,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .set_roster(&agent, &models, off)
        .map_err(fail)
}

#[tauri::command(async)]
fn set_roster_note(
    open: State<'_, Open>,
    agent: String,
    model: String,
    text: String,
) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .set_roster_note(&agent, &model, &text)
        .map_err(fail)
}

/// Asks an agent for a roster and writes it down; a few seconds, off the window's connection.
#[tauri::command]
async fn suggest_roster(open: State<'_, Open>) -> Result<orochi::roster::Suggestion, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::suggest_roster(&orochi(), &config, &data)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command(async)]
fn harnesses(open: State<'_, Open>) -> Result<Vec<orochi_desktop::view::HarnessRow>, String> {
    open.0.lock().unwrap().harnesses().map_err(fail)
}

/// Opens one agent and reads what it advertises; no prompt is sent, so no quota is spent.
#[tauri::command]
async fn check_agent(
    open: State<'_, Open>,
    agent: String,
) -> Result<orochi::harness::check::Report, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::check_agent(&orochi(), &config, &data, &agent)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// Recheck the agent after its Terminal sign-in. A successful check also
/// clears the exact pending observation that prompted the login.
#[tauri::command]
async fn reconcile_login(
    open: State<'_, Open>,
    agent: String,
) -> Result<orochi::harness::check::Report, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::reconcile_login(&orochi(), &config, &data, &agent)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command]
async fn register_agent(
    open: State<'_, Open>,
    request: orochi::harness::Registration,
) -> Result<orochi::harness::check::Report, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::register_agent(&orochi(), &config, &data, &request)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command(async)]
fn agent_catalog() -> Vec<orochi::harness::detect::CatalogEntry> {
    orochi::harness::detect::catalog()
}

#[tauri::command]
async fn agent_registry(open: State<'_, Open>) -> Result<serde_json::Value, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::agent_registry(&orochi(), &config, &data)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// Adds an agent from the ACP registry or removes one that was added; a download, so off the
/// window's connection.
#[tauri::command]
async fn change_agent(open: State<'_, Open>, id: String, add: bool) -> Result<String, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::change_agent(&orochi(), &config, &data, &id, add)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

/// Starts every agent once so the roster has their models; tens of seconds, off the connection.
#[tauri::command]
async fn refresh_models(open: State<'_, Open>) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        orochi_desktop::view::refresh_models(&orochi(), &config, &data)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}

#[tauri::command(async)]
fn memory(open: State<'_, Open>) -> Result<Remembered, String> {
    open.0.lock().unwrap().memory().map_err(fail)
}

#[tauri::command(async)]
fn save_memory(open: State<'_, Open>, text: String) -> Result<(), String> {
    open.0.lock().unwrap().save_memory(&text).map_err(fail)
}

/// Deletes every conversation. The window asks first; this does it.
#[tauri::command(async)]
fn forget_all(open: State<'_, Open>) -> Result<usize, String> {
    open.0.lock().unwrap().forget_all().map_err(fail)
}

#[tauri::command(async)]
fn sidebar(open: State<'_, Open>, limit: usize, archived: bool) -> Result<Vec<ProjectRow>, String> {
    open.0
        .lock()
        .unwrap()
        .sidebar(limit, archived)
        .map_err(fail)
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn thread(
    open: State<'_, Open>,
    id: String,
    since: Option<i64>,
    from: Option<i64>,
    before: Option<i64>,
    tail: Option<usize>,
    from_seq: Option<i64>,
    before_seq: Option<i64>,
) -> Result<Option<orochi::activity::Update>, String> {
    let open = open.0.lock().unwrap();
    let span = orochi::activity::Span {
        from,
        before,
        tail,
        from_seq,
        before_seq,
    };
    open.thread_span(&id, since, span).map_err(fail)
}

/// One call's words in full, when the person asks for the rest of it.
#[tauri::command(async)]
fn item(
    open: State<'_, Open>,
    thread: String,
    seq: i64,
) -> Result<Option<serde_json::Value>, String> {
    open.0.lock().unwrap().item(&thread, seq).map_err(fail)
}

/// What Orochi and its agents hold of this machine, and ending one of them. Reading it starts
/// programs and measures for a moment, so it is off the window's connection.
#[tauri::command]
async fn resources(open: State<'_, Open>) -> Result<orochi::resources::Resources, String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        let config = orochi::config::Config::load(&config).unwrap_or_default();
        orochi::resources::read(&config, &data)
    })
    .await
    .map_err(|e| e.to_string())
}
#[tauri::command]
async fn stop_resource(open: State<'_, Open>, id: String) -> Result<(), String> {
    let (config, data) = open.0.lock().unwrap().paths();
    tauri::async_runtime::spawn_blocking(move || {
        let config = orochi::config::Config::load(&config).unwrap_or_default();
        orochi::resources::stop(&config, &data, &id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(fail)
}
/// `plenty`, `tight` or `short`: how long a page nobody looks at may stay loaded.
#[tauri::command(async)]
fn memory_room() -> orochi::resources::Room {
    orochi::resources::room()
}

#[tauri::command(async)]
fn patch(open: State<'_, Open>, id: i64) -> Result<Option<String>, String> {
    open.0.lock().unwrap().patch(id).map_err(fail)
}

#[tauri::command(async)]
fn open_prompts(open: State<'_, Open>) -> Result<Vec<Prompt>, String> {
    open.0.lock().unwrap().open_prompts().map_err(fail)
}

#[tauri::command(async)]
fn answer(open: State<'_, Open>, prompt: String, option: Option<String>) -> Result<bool, String> {
    open.0
        .lock()
        .unwrap()
        .answer(&prompt, option.as_deref())
        .map_err(fail)
}

#[tauri::command(async)]
fn send(
    open: State<'_, Open>,
    thread: String,
    text: String,
    files: Option<Vec<std::path::PathBuf>>,
) -> Result<String, String> {
    open.0
        .lock()
        .unwrap()
        .send_with(&thread, &text, &files.unwrap_or_default())
        .map_err(fail)
}

/// Bytes pasted into the composer (a screenshot), kept as a file the message can carry.
#[tauri::command(async)]
fn keep_upload(
    open: State<'_, Open>,
    thread: String,
    name: String,
    data: String,
) -> Result<std::path::PathBuf, String> {
    let bytes = orochi::media::decode_base64(&data).ok_or("the pasted data could not be read")?;
    open.0
        .lock()
        .unwrap()
        .keep_upload(&thread, &name, &bytes)
        .map_err(fail)
}

#[tauri::command(async)]
fn set_level(open: State<'_, Open>, thread: String, level: String) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .set_level(&thread, &level)
        .map_err(fail)
}

#[tauri::command(async)]
fn interrupt(open: State<'_, Open>, thread: String) -> Result<(), String> {
    open.0.lock().unwrap().interrupt(&thread).map_err(fail)
}

#[tauri::command(async)]
fn cancel_wait(open: State<'_, Open>, thread: String, since: i64) -> Result<bool, String> {
    open.0
        .lock()
        .unwrap()
        .cancel_wait(&thread, since)
        .map_err(fail)
}

#[tauri::command(async)]
fn seen(open: State<'_, Open>, thread: String, notifications: Option<bool>) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .seen(&thread, notifications.unwrap_or_default())
        .map_err(fail)
}

/// The threads something has happened in since the window last asked. The window polls this
/// and re-reads only what it names, rather than the whole conversation.
#[tauri::command(async)]
fn changed(open: State<'_, Open>) -> Result<Vec<String>, String> {
    open.0
        .lock()
        .unwrap()
        .changed()
        .map(|threads| threads.into_iter().collect())
        .map_err(fail)
}

/// A notification from the system, the window's way of saying something while it is not in
/// front. Sent from here rather than from the page, so the page needs no permission of its own.
#[tauri::command]
fn notify(app: tauri::AppHandle, title: String, body: String, sound: bool) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;
    let mut builder = app.notification().builder().title(title).body(body);
    if sound {
        builder = builder.sound("default");
    }
    builder.show().map_err(|error| error.to_string())
}

/// A newer version, offered as soon as it is found and downloaded behind the offer: the 57 MB
/// archive took GitHub five minutes here (2026-12-11), and a card that waited for it was a card
/// nobody saw. Its signature is checked by the download, before anything is installed.
/// The server is asked again even while a version waits, so a newer release replaces it and the
/// window goes to the newest in one step rather than through every version in between; the
/// second field is when it was last asked.
#[derive(Default, Clone)]
struct Waiting(
    Arc<tokio::sync::Mutex<Option<Pending>>>,
    Arc<std::sync::Mutex<Option<std::time::Instant>>>,
);

/// How often the server is asked while a version is already waiting: the window looks every
/// two seconds while a download runs, and that must not become a request every two seconds.
const RECHECK: std::time::Duration = std::time::Duration::from_secs(60);

struct Pending {
    update: tauri_plugin_updater::Update,
    /// Which download this is, so one that was given up on cannot fill in a later one.
    generation: u64,
    bytes: Option<Vec<u8>>,
    failed: bool,
    got: Arc<std::sync::atomic::AtomicU64>,
    total: Arc<std::sync::atomic::AtomicU64>,
}

const RELEASES: &str = "https://github.com/MoonTechnica/orochi/releases/tag/v";

#[derive(serde::Serialize)]
struct Ready {
    version: String,
    /// Whether "Update" can swap at once; until then it waits for the download.
    downloaded: bool,
    /// How much of the download has arrived, 0 to 1, where its size is known.
    progress: Option<f64>,
    /// The download failed; the next look starts it again.
    failed: bool,
    /// Terminal tabs end with the window; conversations do not, their hosts are processes of
    /// their own.
    terminals: usize,
    /// On macOS the bundle is swapped under hosts that keep running from the old one; elsewhere
    /// the installer replaces files a running host holds, which has not been tried.
    conversations_keep: bool,
}

/// Whether a newer version is available, starting its download the first time it is seen and
/// again after a failed one. A failed check is returned as an error so the window can look
/// again soon rather than at the next long interval.
#[tauri::command]
async fn update_check(
    app: tauri::AppHandle,
    waiting: State<'_, Waiting>,
    shells: State<'_, Shells>,
) -> Result<Option<Ready>, String> {
    use std::sync::atomic::Ordering;
    // A development build would replace itself with the release.
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let held = look(&app, &waiting, false).await?;
    Ok(held.as_ref().map(|pending| {
        let (got, total) = (
            pending.got.load(Ordering::Relaxed),
            pending.total.load(Ordering::Relaxed),
        );
        Ready {
            version: pending.update.version.clone(),
            downloaded: pending.bytes.is_some(),
            progress: (total > 0).then(|| (got as f64 / total as f64).min(1.0)),
            failed: pending.failed,
            terminals: shells.0.count(),
            conversations_keep: cfg!(target_os = "macos"),
        }
    }))
}

/// Asks the server for the newest version and starts its download, unless one is already held
/// that is that version, or was asked about less than `RECHECK` ago (`force` asks regardless).
/// A held version the server no longer names as newest is dropped for the one it does name.
/// A failed check with a good version held keeps that version rather than failing the window.
async fn look<'a>(
    app: &tauri::AppHandle,
    waiting: &'a Waiting,
    force: bool,
) -> Result<tokio::sync::MutexGuard<'a, Option<Pending>>, String> {
    use std::sync::atomic::Ordering;
    use tauri_plugin_updater::UpdaterExt;
    let mut held = waiting.0.lock().await;
    let usable = held.as_ref().is_some_and(|pending| !pending.failed);
    let recent = waiting
        .1
        .lock()
        .ok()
        .and_then(|at| *at)
        .is_some_and(|at| at.elapsed() < RECHECK);
    if usable && recent && !force {
        return Ok(held);
    }
    let found = match async { app.updater()?.check().await }.await {
        Ok(found) => found,
        Err(error) => {
            eprintln!("update check failed: {error}");
            return if usable {
                Ok(held)
            } else {
                Err(error.to_string())
            };
        }
    };
    if let Ok(mut at) = waiting.1.lock() {
        *at = Some(std::time::Instant::now());
    }
    let Some(update) = found else {
        *held = None;
        return Ok(held);
    };
    if usable
        && held
            .as_ref()
            .is_some_and(|p| p.update.version == update.version)
    {
        return Ok(held);
    }
    let generation = held.as_ref().map_or(0, |pending| pending.generation + 1);
    let pending = Pending {
        update: update.clone(),
        generation,
        bytes: None,
        failed: false,
        got: Arc::default(),
        total: Arc::default(),
    };
    let (got, total, shared) = (
        pending.got.clone(),
        pending.total.clone(),
        waiting.0.clone(),
    );
    *held = Some(pending);
    tauri::async_runtime::spawn(async move {
        let result = update
            .download(
                |chunk, length| {
                    got.fetch_add(chunk as u64, Ordering::Relaxed);
                    if let Some(length) = length {
                        total.store(length, Ordering::Relaxed);
                    }
                },
                || {},
            )
            .await;
        let mut held = shared.lock().await;
        let Some(pending) = held.as_mut().filter(|p| p.generation == generation) else {
            return;
        };
        match result {
            Ok(bytes) => pending.bytes = Some(bytes),
            Err(error) => {
                eprintln!("update download failed: {error}");
                pending.failed = true;
            }
        }
    });
    Ok(held)
}

/// Puts the newest version in place and starts it, first waiting for its download to end: the
/// server is asked once more, so a release that came out after the card appeared is the one
/// installed, not the one the card first named.
#[tauri::command]
async fn update_install(app: tauri::AppHandle, waiting: State<'_, Waiting>) -> Result<(), String> {
    drop(look(&app, &waiting, true).await);
    let (update, bytes) = loop {
        {
            let mut held = waiting.0.lock().await;
            match held.as_mut() {
                None => return Err("no update is waiting".into()),
                Some(pending) if pending.failed => {
                    return Err("the update could not be downloaded; it will be tried again".into());
                }
                Some(pending) => {
                    if let Some(bytes) = pending.bytes.take() {
                        break (pending.update.clone(), bytes);
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    };
    *waiting.0.lock().await = None;
    update.install(&bytes).map_err(|error| error.to_string())?;
    app.state::<Shells>().0.close_all();
    app.restart();
}

/// The waiting version's release page, in the browser: that page and no other.
#[tauri::command]
async fn update_notes(waiting: State<'_, Waiting>) -> Result<(), String> {
    let Some(version) = waiting
        .0
        .lock()
        .await
        .as_ref()
        .map(|pending| pending.update.version.clone())
    else {
        return Err("no update is waiting".into());
    };
    let url = format!("{RELEASES}{version}");
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/open")
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not open the browser: {error}"))
}

/// The open questions, on the dock.
#[tauri::command]
fn badge(app: tauri::AppHandle, count: i64) -> Result<(), String> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    window
        .set_badge_count((count > 0).then_some(count))
        .map_err(|error| error.to_string())
}

/// The installed vendors' own icons, read once per window.
#[tauri::command(async)]
fn agent_icons() -> std::collections::BTreeMap<String, String> {
    let scratch = std::env::temp_dir().join("orochi-desktop");
    let _ = std::fs::create_dir_all(&scratch);
    orochi_desktop::view::agent_icons(&scratch)
}

#[tauri::command(async)]
fn set_route(open: State<'_, Open>, thread: String, route: Option<String>) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .set_route(&thread, route.as_deref())
        .map_err(fail)
}

#[tauri::command(async)]
fn search(
    open: State<'_, Open>,
    query: String,
) -> Result<Vec<orochi::activity::SearchHit>, String> {
    open.0.lock().unwrap().search(&query).map_err(fail)
}

#[tauri::command(async)]
fn stop_request(open: State<'_, Open>, thread: String, turn: String) -> Result<bool, String> {
    open.0
        .lock()
        .unwrap()
        .stop_request(&thread, &turn)
        .map_err(fail)
}

#[tauri::command(async)]
fn stop_seat(open: State<'_, Open>, thread: String, seat: Option<String>) -> Result<(), String> {
    open.0
        .lock()
        .unwrap()
        .stop_seat(&thread, seat.as_deref())
        .map_err(fail)
}

#[tauri::command(async)]
fn live_seats(open: State<'_, Open>) -> Result<Vec<orochi::activity::LiveSeat>, String> {
    open.0.lock().unwrap().live_seats().map_err(fail)
}

/// Every agent a seat's own CLI runs inside a `Task` right now, drawn under that seat.
#[tauri::command(async)]
fn live_tasks(open: State<'_, Open>) -> Result<Vec<orochi::activity::LiveTask>, String> {
    open.0.lock().unwrap().live_tasks().map_err(fail)
}

// Settings → Smartphone (`docs/mobile-remote-design.md`). These are the window's own commands: the
// phone's `/rpc` whitelist does not include any of them.

use orochi_desktop::remote_login::{self, Command as MobileCommand};

struct Mobile {
    remote: orochi_desktop::remote::Remote,
    lifecycle: tokio::sync::Mutex<()>,
}

impl Mobile {
    async fn command(&self, command: MobileCommand) -> Result<serde_json::Value, String> {
        let _lifecycle = self.lifecycle.lock().await;
        remote_login::command(&self.remote, command)
            .await
            .map_err(fail)
    }
}

#[tauri::command]
async fn remote_status(mobile: State<'_, Mobile>) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Status).await
}

#[tauri::command]
async fn remote_enable(mobile: State<'_, Mobile>) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Enable).await
}

#[tauri::command]
async fn remote_disable(mobile: State<'_, Mobile>) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Disable).await
}

#[tauri::command]
async fn remote_set_login(
    mobile: State<'_, Mobile>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    {
        let _lifecycle = mobile.lifecycle.lock().await;
        let binary = std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name("orochi-remote");
        remote_login::configure(&mobile.remote, &binary, enabled)
            .await
            .map_err(fail)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (mobile, enabled);
        Err("Starting the mobile server at login is only supported on macOS".into())
    }
}

#[tauri::command]
async fn remote_set_terminal(
    mobile: State<'_, Mobile>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    let status = mobile.remote.set_terminal(enabled).map_err(fail)?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

/// The person's other computers may find this one and ask to be let in. Turning it on opens the
/// door itself too, which a phone uses as well.
#[tauri::command]
async fn remote_set_findable(
    mobile: State<'_, Mobile>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    if enabled {
        mobile.command(MobileCommand::Enable).await?;
    }
    mobile.remote.set_findable(enabled).map_err(fail)?;
    mobile.command(MobileCommand::Status).await
}

/// Another computer waiting to be let in, or nothing. Polled, so it costs two file checks where
/// nobody can be asking.
#[tauri::command]
async fn remote_asking(mobile: State<'_, Mobile>) -> Result<serde_json::Value, String> {
    if !mobile.remote.may_be_asked() {
        return Ok(serde_json::Value::Null);
    }
    mobile.command(MobileCommand::Asking).await
}

#[tauri::command]
async fn remote_decide(
    mobile: State<'_, Mobile>,
    id: String,
    allow: bool,
) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Decide(id, allow)).await
}

#[tauri::command]
async fn remote_pair(
    mobile: State<'_, Mobile>,
    secure: Option<bool>,
) -> Result<serde_json::Value, String> {
    mobile
        .command(if secure.unwrap_or(false) {
            MobileCommand::PairSecurely
        } else {
            MobileCommand::Pair
        })
        .await
}

#[tauri::command]
async fn remote_set_name(
    mobile: State<'_, Mobile>,
    name: String,
) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Name(name)).await
}

#[tauri::command]
async fn remote_set_clone_dir(
    mobile: State<'_, Mobile>,
    path: String,
) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::CloneDir(path)).await
}

#[tauri::command]
async fn remote_devices(mobile: State<'_, Mobile>) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Devices).await
}

#[tauri::command]
async fn remote_revoke(mobile: State<'_, Mobile>, id: String) -> Result<serde_json::Value, String> {
    mobile.command(MobileCommand::Revoke(id)).await
}

// Other computers (`docs/desktop-remote-design.md`): each opens in a window of its own, whose
// page asks everything through `peer_call`. This computer's window keeps its terminals, its
// unsaved edits and its notifications while another one is being looked at.

struct Computers(Arc<orochi_desktop::peers::Peers>);

const PEER_WINDOW: &str = "peer-";

#[tauri::command(async)]
fn peers(computers: State<'_, Computers>) -> Result<Vec<orochi_desktop::peers::PeerView>, String> {
    computers.0.list().map_err(fail)
}

#[tauri::command]
async fn peers_nearby(
    computers: State<'_, Computers>,
) -> Result<Vec<orochi_desktop::peers::Nearby>, String> {
    computers.0.nearby().await.map_err(fail)
}

/// The number both screens show while the other one is asked.
#[tauri::command]
async fn peer_ask(
    computers: State<'_, Computers>,
    host: std::net::IpAddr,
) -> Result<String, String> {
    computers.0.ask(host).await.map_err(fail)
}

#[tauri::command]
async fn peer_answered(
    computers: State<'_, Computers>,
) -> Result<Option<orochi_desktop::peers::PeerView>, String> {
    computers.0.answered().await.map_err(fail)
}

#[tauri::command]
async fn peer_give_up(computers: State<'_, Computers>) -> Result<(), String> {
    computers.0.give_up().await;
    Ok(())
}

#[tauri::command]
async fn peer_add(
    computers: State<'_, Computers>,
    link: String,
) -> Result<orochi_desktop::peers::PeerView, String> {
    computers.0.add(&link).await.map_err(fail)
}

#[tauri::command]
async fn peer_remove(
    app: tauri::AppHandle,
    computers: State<'_, Computers>,
    key: String,
) -> Result<bool, String> {
    let told = computers.0.remove(&key).await.map_err(fail)?;
    if let Some(window) = app.get_webview_window(&format!("{PEER_WINDOW}{key}")) {
        let _ = window.close();
    }
    Ok(told)
}

/// Brings a computer's window to the front, opening it if it is not there; no key is this one.
/// Async, because building a window inside a synchronous command deadlocks on Windows.
#[tauri::command]
async fn peer_open(
    app: tauri::AppHandle,
    computers: State<'_, Computers>,
    key: Option<String>,
    thread: Option<String>,
) -> Result<(), String> {
    let label = key
        .as_ref()
        .map_or("main".to_owned(), |key| format!("{PEER_WINDOW}{key}"));
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        if let Some(thread) = thread {
            let _ = app.emit_to(window.label(), "orochi-open-thread", thread);
        }
        return window.set_focus().map_err(|error| error.to_string());
    }
    let mut config = app
        .config()
        .app
        .windows
        .first()
        .cloned()
        .ok_or("the window has no configuration")?;
    config.label = label;
    let mut script = None;
    if let Some(key) = key {
        let peer = computers.0.get(&key).map_err(fail)?;
        config.title = format!("{} — Orochi", peer.name);
        config.maximized = false;
        // Before the page's own script runs, so it never asks this computer by mistake.
        let told = serde_json::json!({ "key": peer.key, "name": peer.name, "thread": thread });
        script = Some(format!("window.OROCHI_PEER = {told};"));
    }
    let mut window = tauri::WebviewWindowBuilder::from_config(&app, &config)
        .map_err(|error| error.to_string())?;
    if let Some(script) = script {
        window = window.initialization_script(script);
    }
    window
        .build()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn peer_call(
    computers: State<'_, Computers>,
    key: String,
    command: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    computers.0.call(&key, &command, &args).await.map_err(fail)
}

#[tauri::command]
async fn peer_changed(
    window: tauri::WebviewWindow,
    computers: State<'_, Computers>,
    key: String,
) -> Result<orochi_desktop::peers::Changes, String> {
    computers.0.changed(window.label(), &key).map_err(fail)
}

#[tauri::command]
async fn peer_upload(
    computers: State<'_, Computers>,
    key: String,
    thread: String,
    path: std::path::PathBuf,
) -> Result<serde_json::Value, String> {
    computers.0.upload(&key, &thread, &path).await.map_err(fail)
}

/// A picture that pasted words link to, as bytes the page keeps like any pasted picture.
#[tauri::command]
async fn fetch_picture(url: String) -> Result<serde_json::Value, String> {
    let picture = orochi_desktop::pasted::picture(&url).await.map_err(fail)?;
    Ok(serde_json::json!({
        "mime": picture.mime,
        "data": orochi_desktop::view::base64(&picture.bytes),
    }))
}

/// `scripts/dev-mobile.sh` pairs the simulator with this window without anyone at it:
/// `OROCHI_DEV_PAIRING` names a file the first pairing link is written to (0600, as the
/// data directory is), once the phone server is up. Unset, nothing happens.
fn dev_pairing(remote: &orochi_desktop::remote::Remote) {
    let Some(path) = std::env::var_os("OROCHI_DEV_PAIRING") else {
        return;
    };
    let written = remote.pair().and_then(|pairing| {
        let mut file = std::fs::OpenOptions::new();
        file.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
        std::io::Write::write_all(
            &mut file.open(&path)?,
            serde_json::json!({ "url": pairing.url, "expires_at": pairing.expires_at })
                .to_string()
                .as_bytes(),
        )?;
        Ok(())
    });
    if let Err(error) = written {
        eprintln!("orochi: OROCHI_DEV_PAIRING: {error:#}");
    }
}

/// Where the core keeps its data, by the same rule the CLI uses, so the window and the
/// terminal are looking at one store.
fn data_dir() -> anyhow::Result<std::path::PathBuf> {
    // The same rule the CLI uses, `OROCHI_DATA_DIR` included, so the window and the terminal
    // are always looking at one store.
    let chosen = std::env::var_os("OROCHI_DATA_DIR").map(std::path::PathBuf::from);
    Ok(orochi::config::Paths::resolve(None, chosen)?.data)
}

/// Whether the browser is on and which Chrome and `orochi-servo` it would use. The window
/// draws a tab when either exists: a machine with only Servo has a browser too.
#[tauri::command(async)]
fn browser_status(open: State<'_, Open>) -> serde_json::Value {
    let (config, data) = open.0.lock().unwrap().paths();
    let config = orochi::config::Config::load(&config).unwrap_or_default();
    orochi::browser::chrome::spawn_if_due(&config.browser, &data);
    #[cfg(unix)]
    let (chrome, servo) = (
        // Chrome is not run unless the settings ask for it, so it is not offered either.
        (config.browser.engine != orochi::config::BrowserEngine::Servo)
            .then(|| orochi::browser::find_chrome(&config.browser, &data).ok())
            .flatten()
            .map(|p| p.display().to_string()),
        orochi::browser::engine::find_servo(&config.browser, &data)
            .map(|p| p.display().to_string()),
    );
    #[cfg(not(unix))]
    let (chrome, servo): (Option<String>, Option<String>) = {
        let _ = &data;
        (None, None)
    };
    serde_json::json!({ "enabled": config.browser.enabled, "chrome": chrome, "servo": servo })
}

/// The connection to the broker for one key (a conversation, or the settings page's own),
/// opened on first use after the browser has been registered with the current settings.
#[cfg(unix)]
fn broker_client(
    open: &State<'_, Open>,
    views: &State<'_, Views>,
    key: &str,
    refresh: bool,
) -> Result<std::sync::Arc<Mutex<orochi::browser::Client>>, String> {
    let (config_path, data) = open.0.lock().unwrap().paths();
    // The broker reads its settings from a file `register` writes; the settings page changes
    // them while the window runs, so it asks for the file to be brought up to date.
    if refresh || !*views.ready.lock().unwrap() {
        let config = orochi::config::Config::load(&config_path).map_err(fail)?;
        if !config.browser.enabled {
            return Err("the browser is off: set `enabled = true` under [browser]".into());
        }
        orochi::browser::register(&data, orochi(), &config.browser).map_err(fail)?;
        *views.ready.lock().unwrap() = true;
    }
    let mut clients = views.clients.lock().unwrap();
    if !clients.contains_key(key) {
        let opened = orochi::browser::Client::open(&orochi(), &data).map_err(fail)?;
        clients.insert(key.to_owned(), std::sync::Arc::new(Mutex::new(opened)));
    }
    Ok(clients[key].clone())
}

/// What the broker answered, as JSON, or its error text.
#[cfg(unix)]
fn broker_answer(reply: serde_json::Value) -> Result<serde_json::Value, String> {
    let said = reply["content"][0]["text"].as_str().unwrap_or("");
    if reply["isError"] == true {
        return Err(said.to_owned());
    }
    serde_json::from_str(said).map_err(|e| e.to_string())
}

/// The broker's own administration (`remote_*`: the phone listener), which has no tab and no
/// conversation. Anything but a `remote_` tool is refused here, so the window cannot be made
/// to speak an agent's tools.
#[tauri::command]
async fn browser_admin(
    open: State<'_, Open>,
    views: State<'_, Views>,
    tool: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    #[cfg(not(unix))]
    {
        let _ = (&open, &views, &tool, &args);
        Err("the browser is not available on this platform yet".to_owned())
    }
    #[cfg(unix)]
    {
        if !tool.starts_with("remote_") {
            return Err(format!("{tool} is not an administration call"));
        }
        const KEY: &str = "\u{0}admin";
        let client = broker_client(&open, &views, KEY, true)?;
        let request = orochi::browser::broker::Request {
            scope: "admin".into(),
            tool,
            args,
            read_only: false,
            cwd: None,
        };
        let reply =
            tauri::async_runtime::spawn_blocking(move || client.lock().unwrap().call(&request))
                .await
                .map_err(|e| e.to_string())?;
        let reply = reply.map_err(|error| {
            views.clients.lock().unwrap().remove(KEY);
            fail(error)
        })?;
        broker_answer(reply)
    }
}

/// One call of the person's browser tab (`view_*`): the answer is the broker's JSON.
#[tauri::command]
async fn browser_call(
    open: State<'_, Open>,
    views: State<'_, Views>,
    thread: String,
    tab: String,
    tool: String,
    mut args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    #[cfg(not(unix))]
    {
        let _ = (&open, &views, &thread, &tab, &tool, &args);
        Err("the browser tab is not available on this platform yet".to_owned())
    }
    #[cfg(unix)]
    {
        let client = broker_client(&open, &views, &thread, false)?;
        // A preview serves a file of this conversation's folder, and only that: the folder is
        // the window's to say, never the page's.
        if tool == "view_preview" {
            let cwd = open.0.lock().unwrap().cwd(&thread).map_err(fail)?;
            args["root"] = serde_json::json!(cwd);
        }
        let scope = format!("user:{thread}:{tab}");
        let request = orochi::browser::broker::Request {
            scope,
            tool,
            args,
            read_only: false,
            cwd: None,
        };
        let closing = request.tool == "view_close";
        let listing = request.tool == "view_agents";
        let reply =
            tauri::async_runtime::spawn_blocking(move || client.lock().unwrap().call(&request))
                .await
                .map_err(|e| e.to_string())?;
        if closing {
            views.clients.lock().unwrap().remove(&thread);
        }
        let reply = reply.map_err(|error| {
            // The connection is broken (the broker stopped); the next call starts afresh.
            views.clients.lock().unwrap().remove(&thread);
            fail(error)
        })?;
        let mut answer = broker_answer(reply)?;
        if listing && let Some(agents) = answer["agents"].as_array_mut() {
            let client = open.0.lock().unwrap();
            client.own_agents(&thread, agents).map_err(fail)?;
        }
        Ok(answer)
    }
}

#[tauri::command]
fn term_open(
    app: tauri::AppHandle,
    open: State<'_, Open>,
    shells: State<'_, Shells>,
    thread: String,
    cols: u16,
    rows: u16,
    on_data: tauri::ipc::Channel<Vec<u8>>,
) -> Result<orochi_desktop::term::Opened, String> {
    use tauri::Emitter;
    let cwd = open.0.lock().unwrap().cwd(&thread).map_err(fail)?;
    shells
        .0
        .open(
            &cwd,
            None,
            (cols, rows),
            move |bytes| {
                let _ = on_data.send(bytes);
            },
            move |id, code| {
                let _ = app.emit("term-exit", serde_json::json!({ "id": id, "code": code }));
            },
        )
        .map_err(fail)
}

#[tauri::command]
fn term_write(shells: State<'_, Shells>, id: String, data: String) -> Result<(), String> {
    shells.0.write(&id, data.as_bytes()).map_err(fail)
}

#[tauri::command]
fn term_resize(shells: State<'_, Shells>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    shells.0.resize(&id, cols, rows).map_err(fail)
}

#[tauri::command]
fn term_close(shells: State<'_, Shells>, id: String) -> Result<(), String> {
    shells.0.close(&id).map_err(fail)
}

/// Run one sweep at a time, off the UI thread, with a fresh connection for each pass.
fn schedule_worktree_recovery((settings, store): (std::path::PathBuf, std::path::PathBuf)) {
    tauri::async_runtime::spawn(async move {
        loop {
            let config_path = settings.clone();
            let path = store.clone();
            let result = tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<_> {
                let config = orochi::config::Config::load(&config_path)?;
                let activity =
                    orochi::activity::Activity::attach(&path, config.activity.retention_days)?;
                orochi::reclaim::recover_helpers(&config, &activity)
            })
            .await;
            match result {
                Ok(Ok(errors)) => {
                    for error in errors {
                        eprintln!("worktree recovery: {error}");
                    }
                }
                Ok(Err(error)) => eprintln!("worktree recovery: {error:#}"),
                Err(error) => eprintln!("worktree recovery: {error}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(15 * 60)).await;
        }
    });
}

fn main() {
    #[cfg(unix)]
    orochi::process::open_files();
    tauri::Builder::default()
        // Asynchronous: another computer's picture comes over the network, and the thread this is
        // called on is the one that draws every window.
        .register_asynchronous_uri_scheme_protocol("orochi-media", |context, request, responder| {
            let path = request.uri().path().to_owned();
            let range = request
                .headers()
                .get("range")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let computers = context
                .app_handle()
                .try_state::<Computers>()
                .map(|computers| computers.0.clone());
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let reply = match computers {
                    Some(computers) if path.starts_with("/peer/") => {
                        computers.media(&path, range.as_deref()).await
                    }
                    _ => tokio::task::spawn_blocking(move || {
                        // `/tree/<thread>/<path, percent-encoded as one part>`: a file of the
                        // thread's folder.
                        let tree = path.strip_prefix("/tree/").and_then(|rest| {
                            let (thread, file) = rest.split_once('/')?;
                            let cwd = app
                                .try_state::<Open>()?
                                .0
                                .lock()
                                .unwrap()
                                .cwd(&orochi_desktop::media::decode(thread)?)
                                .ok()?;
                            Some((cwd, orochi_desktop::media::decode(file)?))
                        });
                        if let Some((cwd, file)) = tree {
                            return orochi_desktop::media::serve_tree(
                                &cwd,
                                &file,
                                range.as_deref(),
                            );
                        }
                        let data = data_dir().unwrap_or_default();
                        orochi_desktop::media::serve(&data, &path, range.as_deref())
                    })
                    .await
                    .unwrap_or_else(|_| orochi_desktop::media::plain_reply(500, "failed")),
                };
                let mut response = tauri::http::Response::builder().status(reply.status);
                for (name, value) in &reply.headers {
                    response = response.header(*name, value);
                }
                responder.respond(response.body(reply.body).unwrap_or_default());
            });
        })
        .setup(|app| {
            use tauri_plugin_notification::NotificationExt;
            let notification_window = app.handle().clone();
            app.notification().on_action(move |action| {
                if action.action_id() != "tap" {
                    return;
                }
                let Some(id) = action
                    .notification()
                    .and_then(|n| n.extra().get("orochiWorkNotice"))
                    .and_then(serde_json::Value::as_i64)
                else {
                    return;
                };
                let app = notification_window.clone();
                let _ = notification_window.run_on_main_thread(move || {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                        let _ = window.emit("orochi-work-notice", id);
                    }
                });
            })?;
            let data = data_dir()?;
            let client = Arc::new(Mutex::new(Client::open(&data)?));
            {
                let client = client.lock().unwrap();
                client.reclaim_at_start();
                schedule_worktree_recovery(client.paths());
                client.ensure_keeper(&orochi());
                // The daily look for ACP agents already on this machine: the command does
                // nothing unless it is due, and what it finds is listed turned off.
                let (config, data) = client.paths();
                let _ = std::process::Command::new(orochi())
                    .arg("--config")
                    .arg(config)
                    .arg("--data-dir")
                    .arg(data)
                    .args(["agents", "detect", "--background"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            app.manage(Open(client.clone()));
            app.manage(Computers(Arc::new(orochi_desktop::peers::Peers::new(
                &data,
            ))));
            app.manage(Mobile {
                remote: orochi_desktop::remote::Remote::new(&data, client, orochi()),
                lifecycle: tokio::sync::Mutex::new(()),
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mobile = handle.state::<Mobile>();
                let _lifecycle = mobile.lifecycle.lock().await;
                if !remote_login::installed(&data) {
                    mobile.remote.resume().await;
                }
                dev_pairing(&mobile.remote);
                drop(_lifecycle);
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    let _lifecycle = mobile.lifecycle.lock().await;
                    if !remote_login::installed(&data) {
                        mobile.remote.keep(true).await;
                    }
                }
            });
            app.manage(Shells(orochi_desktop::term::Terminals::default()));
            app.manage(Views::default());
            app.manage(Waiting::default());
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            add_project,
            members,
            rename_member,
            mentions,
            see_mentions,
            folders,
            new_thread,
            github_templates,
            github_account_templates,
            clone_project_template,
            placement,
            place,
            sandboxes,
            board_issues,
            issues,
            issue,
            issue_draft,
            issue_comment,
            open_issue,
            github_login,
            github_install,
            sandbox_job,
            setup_status,
            decision_key,
            places,
            resources,
            stop_resource,
            memory_room,
            set_place,
            setup_login,
            login_from_message,
            pending_logins,
            open_docs,
            cancel_job,
            sandbox_secret,
            sandbox_login,
            rename_thread,
            pin_thread,
            archive_thread,
            delete_thread,
            delete_worktree,
            rename_project,
            pin_project,
            hide_project,
            delete_project,
            open_folder,
            open_terminal,
            ensure_host,
            watch,
            room,
            chatter,
            reply,
            say,
            agents,
            refresh_quota,
            insights,
            residents,
            routines,
            routine_firings,
            routine_preview,
            routine_add,
            routine_try,
            routine_action,
            open_source,
            resident_add,
            resident_action,
            resident_notes,
            save_resident,
            resident_policy,
            save_resident_policy,
            set_resident_reach,
            notices,
            read_notices,
            keeper,
            keeper_login,
            notify_settings,
            save_section,
            notify_key,
            phone_forget,
            notify_test,
            touch_active,
            work_notices,
            work_notice,
            see_work_notice,
            desktop_work_notifications,
            board,
            team,
            artifact,
            task_add,
            task_set,
            task_delete,
            task_ask,
            tree_files,
            git_overview,
            git_show,
            tree_patch,
            tree_refresh,
            tree_list,
            tree_read,
            tree_write,
            tree_create,
            tree_rename,
            tree_original,
            scm_changes,
            scm_stage,
            scm_unstage,
            scm_discard,
            scm_commit,
            scm_push,
            scm_pull,
            scm_branches,
            scm_switch,
            scm_pull_request,
            tree_media,
            tree_find,
            open_path,
            locate_paths,
            reveal_path,
            open_web,
            comment,
            settings,
            org_roles,
            save_org_role,
            remove_org_role,
            save_org_team,
            save_settings,
            roster,
            detect_installed,
            set_roster,
            set_roster_note,
            suggest_roster,
            harnesses,
            check_agent,
            reconcile_login,
            agent_catalog,
            register_agent,
            agent_registry,
            change_agent,
            refresh_models,
            memory,
            save_memory,
            forget_all,
            sidebar,
            thread,
            item,
            patch,
            open_prompts,
            answer,
            send,
            keep_upload,
            mcp_list,
            mcp_get,
            mcp_save,
            mcp_remove,
            mcp_login,
            mcp_logout,
            mcp_decide,
            extensions,
            execution_profiles,
            save_execution_profiles,
            preview_profile,
            extension_toggle,
            extensions_machine,
            skill_add,
            skill_create,
            skill_remove,
            plugin_install,
            plugin_remove,
            interrupt,
            cancel_wait,
            set_level,
            seen,
            changed,
            live_seats,
            live_tasks,
            stop_seat,
            stop_request,
            search,
            set_route,
            notify,
            badge,
            agent_icons,
            term_open,
            term_write,
            term_resize,
            term_close,
            browser_status,
            browser_call,
            simulator_devices,
            simulator_watch,
            simulator_input,
            simulator_screenshot,
            simulator_install_helper,
            remote_status,
            remote_enable,
            remote_disable,
            remote_set_login,
            remote_set_terminal,
            remote_set_findable,
            remote_asking,
            remote_decide,
            remote_pair,
            remote_set_name,
            remote_set_clone_dir,
            remote_devices,
            remote_revoke,
            peers,
            peer_add,
            peers_nearby,
            peer_ask,
            peer_answered,
            peer_give_up,
            peer_remove,
            peer_open,
            peer_call,
            peer_changed,
            peer_upload,
            fetch_picture,
            browser_admin,
            update_check,
            update_install,
            update_notes
        ])
        .build(tauri::generate_context!())
        .expect("orochi desktop failed to start")
        // Nothing a terminal started outlives the window.
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<Shells>().0.close_all();
            }
        });
}
