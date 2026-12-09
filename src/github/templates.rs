use super::{Repo, gh};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::process::Command;

#[derive(Deserialize, Serialize)]
pub struct Template {
    pub full_name: String,
    pub description: Option<String>,
    pub private: bool,
    #[serde(skip_serializing)]
    is_template: bool,
    #[serde(skip_serializing)]
    archived: bool,
}

#[derive(Deserialize)]
struct SearchPage {
    items: Vec<Template>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AccountTemplates {
    NoCli,
    SignedOut,
    Ready {
        owned: Vec<Template>,
        shared: Vec<Template>,
    },
}

#[derive(Deserialize)]
struct Viewer {
    login: String,
}

fn usable_templates(items: impl IntoIterator<Item = Template>) -> Vec<Template> {
    items
        .into_iter()
        .filter(|item| item.is_template && !item.archived && template_repo(&item.full_name).is_ok())
        .collect()
}

fn templates_in(body: &[u8]) -> Result<Vec<Template>> {
    let items = serde_json::from_slice::<SearchPage>(body)?.items;
    Ok(usable_templates(
        items.into_iter().filter(|item| !item.private),
    ))
}

async fn run(command: &mut Command, timeout: Duration) -> Result<Output> {
    tokio::time::timeout(
        timeout,
        command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output(),
    )
    .await
    .context("The command timed out")?
    .context("Could not start the command")
}

fn checked(output: Output) -> Result<Vec<u8>> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{}", stderr.lines().last().unwrap_or("The command failed."));
    }
    Ok(output.stdout)
}

fn signed_out(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);
    !output.status.success() && (stderr.contains("gh auth login") || stderr.contains("HTTP 401"))
}

/// Keep personal repositories first, independent of how recently shared repositories changed.
pub async fn for_account(data: &Path) -> Result<AccountTemplates> {
    let Ok(gh) = gh(data) else {
        return Ok(AccountTemplates::NoCli);
    };
    let mut viewer = Command::new(&gh);
    viewer.args(["api", "--hostname", "github.com", "user"]);
    let mut repos = Command::new(&gh);
    repos.args([
        "api",
        "--hostname",
        "github.com",
        "--paginate",
        "--slurp",
        "user/repos?sort=updated&per_page=100",
    ]);
    let (viewer, repos) = tokio::try_join!(
        run(&mut viewer, Duration::from_secs(30)),
        run(&mut repos, Duration::from_secs(30)),
    )?;
    if signed_out(&viewer) || signed_out(&repos) {
        return Ok(AccountTemplates::SignedOut);
    }
    let viewer: Viewer = serde_json::from_slice(&checked(viewer)?)?;
    let pages: Vec<Vec<Template>> = serde_json::from_slice(&checked(repos)?)?;
    let (owned, shared) = usable_templates(pages.into_iter().flatten())
        .into_iter()
        .partition(|item| {
            item.full_name
                .split_once('/')
                .is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(&viewer.login))
        });
    Ok(AccountTemplates::Ready { owned, shared })
}

/// Searches public GitHub templates. The account view loads its own repository catalog.
pub async fn search(data: &Path, query: &str) -> Result<Vec<Template>> {
    let query = query.trim();
    ensure!(query.chars().count() <= 200, "The search is too long.");
    let repo = Repo::parse(query)
        .filter(|repo| repo.host == "github.com")
        .or_else(|| template_repo(query).ok());
    let terms = repo.map_or_else(|| query.to_owned(), |repo| format!("repo:{}", repo.slug()));
    let q = format!("{terms} is:public template:true archived:false");
    let sort = if query.is_empty() { "stars" } else { "" };
    if let Ok(gh) = gh(data) {
        let mut command = Command::new(gh);
        command.args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "search/repositories",
            "-f",
            &format!("q={q}"),
            "-f",
            &format!("sort={sort}"),
            "-f",
            "per_page=30",
        ]);
        let output = run(&mut command, Duration::from_secs(20)).await?;
        if !signed_out(&output) {
            return templates_in(&checked(output)?);
        }
    }
    let response = reqwest::Client::builder()
        .user_agent("Orochi")
        .timeout(Duration::from_secs(20))
        .build()?
        .get("https://api.github.com/search/repositories")
        .query(&[("q", q.as_str()), ("sort", sort), ("per_page", "30")])
        .send()
        .await
        .context("Could not reach GitHub")?;
    if matches!(response.status().as_u16(), 403 | 429) {
        bail!(
            "GitHub is limiting template searches. Try again later or sign in with gh auth login."
        );
    }
    let body = response.error_for_status()?.bytes().await?;
    templates_in(&body)
}

pub(crate) fn template_repo(slug: &str) -> Result<Repo> {
    Repo::parse(&format!("https://github.com/{slug}"))
        .filter(|repo| repo.slug() == slug)
        .context("Choose a GitHub template.")
}

/// Makes a separate local Git checkout with no remote pointing back to the template.
pub async fn clone_local(
    data: &Path,
    slug: &str,
    private: bool,
    parent: &Path,
    name: &str,
) -> Result<PathBuf> {
    let repo = template_repo(slug)?;
    cloned_checkout(data, &repo, private, parent, name, true).await
}

pub(crate) fn valid_project_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 100
            && !name.starts_with('.')
            && !name.ends_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)),
        "Use letters, digits, dots, underscores or hyphens for the project folder name."
    );
    Ok(())
}

async fn cloned_checkout(
    data: &Path,
    repo: &Repo,
    private: bool,
    parent: &Path,
    name: &str,
    detach: bool,
) -> Result<PathBuf> {
    valid_project_name(name)?;
    let parent = parent
        .canonicalize()
        .context("Could not open the destination folder")?;
    let root = parent.join(name);
    let taken = || format!("A file or folder already exists at {}", root.display());
    ensure!(root.symlink_metadata().is_err(), "{}", taken());
    let stage = tempfile::Builder::new()
        .prefix(".orochi-template-")
        .tempdir_in(&parent)
        .context("Could not prepare the template checkout")?;
    let checkout = stage.path().join("checkout");
    let url = repo.url();
    let mut command = if private {
        let mut command = Command::new(gh(data)?);
        command
            .args(["repo", "clone", "--no-upstream", &url])
            .arg(&checkout)
            .arg("--");
        command
    } else {
        let mut command = Command::new("git");
        command.arg("clone");
        command
    };
    command.args([
        "--quiet",
        "--single-branch",
        "--no-tags",
        "--no-recurse-submodules",
    ]);
    if !private {
        command.args(["--", &url]).arg(&checkout);
    }
    run(&mut command, Duration::from_secs(300))
        .await
        .and_then(checked)
        .context("Could not clone the template")?;
    if detach {
        let mut git = Command::new("git");
        git.current_dir(&checkout)
            .args(["remote", "remove", "origin"]);
        run(&mut git, Duration::from_secs(20))
            .await
            .and_then(checked)
            .context("Could not remove the template remote")?;
    }
    install_checkout(&checkout, &root)?;
    Ok(root)
}

/// Creates a private GitHub repository under the signed-in account and clones it with its
/// own origin. The template is optional; a new repository gets an initial commit either way.
pub(crate) async fn create_private(
    data: &Path,
    template: Option<&str>,
    parent: &Path,
    name: &str,
) -> Result<(PathBuf, String)> {
    valid_project_name(name)?;
    let root = parent.join(name);
    ensure!(
        root.symlink_metadata().is_err(),
        "{} already exists",
        root.display()
    );
    let gh = gh(data)?;
    let mut viewer = Command::new(&gh);
    viewer.args(["api", "--hostname", "github.com", "user"]);
    let viewer: Viewer =
        serde_json::from_slice(&checked(run(&mut viewer, Duration::from_secs(20)).await?)?)?;
    let expected = template_repo(&format!("{}/{name}", viewer.login))?;
    let mut command = Command::new(&gh);
    command.args(["api", "--hostname", "github.com", "--method", "POST"]);
    if let Some(template) = template {
        let template = template_repo(template)?;
        command.arg(format!("repos/{}/generate", template.slug()));
        command.args([
            "-f",
            &format!("owner={}", viewer.login),
            "-F",
            "include_all_branches=false",
        ]);
    } else {
        command.args(["user/repos", "-F", "auto_init=true"]);
    }
    command.args(["-f", &format!("name={name}"), "-F", "private=true"]);
    #[derive(Deserialize)]
    struct CreatedRepository {
        full_name: String,
        private: bool,
    }
    let created: CreatedRepository =
        serde_json::from_slice(&checked(run(&mut command, Duration::from_secs(30)).await?)?)?;
    ensure!(
        created.private && created.full_name.eq_ignore_ascii_case(&expected.slug()),
        "GitHub returned an unexpected repository for {}",
        expected.slug()
    );
    let url = expected.url();
    let root = cloned_checkout(data, &expected, true, parent, name, false)
        .await
        .with_context(|| {
            format!(
                "GitHub created {url}, but cloning it to {} failed",
                root.display()
            )
        })?;
    Ok((root, url))
}

pub(crate) async fn init_local(parent: &Path, name: &str) -> Result<PathBuf> {
    valid_project_name(name)?;
    let root = parent.join(name);
    ensure!(
        root.symlink_metadata().is_err(),
        "{} already exists",
        root.display()
    );
    let checkout = tempfile::Builder::new()
        .prefix(".orochi-project-")
        .tempdir_in(parent)?;
    checked(
        run(
            Command::new("git").current_dir(checkout.path()).args([
                "init",
                "--quiet",
                "--template=",
            ]),
            Duration::from_secs(20),
        )
        .await?,
    )?;
    checked(
        run(
            Command::new("git").current_dir(checkout.path()).args([
                "-c",
                "user.name=Orochi",
                "-c",
                "user.email=orochi@localhost",
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Initialize project",
            ]),
            Duration::from_secs(20),
        )
        .await?,
    )?;
    install_checkout(checkout.path(), &root)?;
    Ok(root)
}

fn install_checkout(checkout: &Path, root: &Path) -> Result<()> {
    let entries = checkout.read_dir()?.collect::<std::io::Result<Vec<_>>>()?;
    // Claim the destination only after the checkout is ready. Reserving with create_dir
    // prevents replacing even an empty folder someone created while git was running.
    fs::create_dir(root).with_context(|| format!("Could not create {}", root.display()))?;
    for (index, entry) in entries.iter().enumerate() {
        if let Err(error) = fs::rename(entry.path(), root.join(entry.file_name())) {
            for moved in &entries[..index] {
                let _ = fs::rename(root.join(moved.file_name()), moved.path());
            }
            let _ = fs::remove_dir(root);
            return Err(error)
                .with_context(|| format!("Could not finish writing {}", root.display()));
        }
    }
    Ok(())
}
