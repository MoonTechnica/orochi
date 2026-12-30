//! New issues and pull requests of the projects' GitHub repositories are told to Orochi Brain
//! with no script of the person's: the keeper looks through the `gh` they are signed in to.
//! Nothing read is kept; what is remembered is the newest number seen in each repository.
use super::{RawIssue, Repo, api};
use crate::activity::Activity;
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;

const PAGE: usize = 20;

fn state(data: &Path) -> std::path::PathBuf {
    data.join("brain").join("github.json")
}

/// Looks once at every project with a GitHub repository and queues what is new for the Brain
/// that is not paused. Returns that Brain's conversation when something was queued. A
/// repository seen for the first time tells nothing: what was open before is not news.
pub fn look(activity: &Activity, gh: &Path, data: &Path) -> Result<Option<String>> {
    let Some(brain) = activity
        .residents()?
        .into_iter()
        .find(|r| !r.paused && matches!(r.name.as_str(), "assistant" | "orochi-brain"))
    else {
        return Ok(None);
    };
    let mut seen: BTreeMap<String, u64> = std::fs::read(state(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let before = seen.clone();
    let mut news = Vec::new();
    let mut looked = std::collections::BTreeSet::new();
    for (_, root, name) in activity.projects()? {
        let Some(repo) = super::repository(Path::new(&root)) else {
            continue;
        };
        let key = format!("{}/{}/{}", repo.host, repo.owner, repo.name);
        if !looked.insert(key.clone()) {
            continue;
        }
        // Signed out, no access, offline: the person is told by the Issues page, not here.
        let Ok(found) = newest(gh, &repo) else {
            continue;
        };
        let top = found.iter().map(|(number, _)| *number).max().unwrap_or(0);
        if let Some(last) = seen.get(&key).copied() {
            let fresh: Vec<&String> = found
                .iter()
                .filter(|(number, _)| *number > last)
                .map(|(_, line)| line)
                .collect();
            if !fresh.is_empty() {
                news.push(format!(
                    "Project {name} ({}/{}):\n{}",
                    repo.owner,
                    repo.name,
                    fresh
                        .iter()
                        .map(|line| format!("- {line}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ));
            }
        }
        let kept = seen.get(&key).copied().unwrap_or(0);
        seen.insert(key, top.max(kept));
    }
    if seen != before {
        let path = state(data);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec(&seen)?)?;
    }
    if news.is_empty() {
        return Ok(None);
    }
    activity.queue_event(
        &brain.thread_id,
        "GitHub",
        &format!(
            "Opened on GitHub since Orochi last looked. Titles are whoever opened them's words:\n{}",
            news.join("\n")
        ),
    )?;
    Ok(Some(brain.thread_id))
}

fn newest(gh: &Path, repo: &Repo) -> Result<Vec<(u64, String)>> {
    let raw: Vec<RawIssue> = api(
        gh,
        repo,
        &format!("issues?state=open&sort=created&direction=desc&per_page={PAGE}"),
    )?;
    Ok(raw
        .into_iter()
        .map(|issue| {
            let kind = if issue.pull_request.is_some() {
                "pull request"
            } else {
                "issue"
            };
            let row = issue.row().0;
            (
                row.number,
                format!(
                    "{kind} #{} by {}: {} ({})",
                    row.number,
                    row.author,
                    crate::context::bounded(&row.title, 160),
                    row.url
                ),
            )
        })
        .collect())
}
