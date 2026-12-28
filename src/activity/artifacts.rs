//! Project documents live independently of threads and Git worktrees.
//! A share grants read access to one project. Only the desktop manages grants.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS artifacts (
 id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
 title TEXT NOT NULL, format TEXT NOT NULL, body TEXT NOT NULL, author TEXT NOT NULL,
 updated INTEGER NOT NULL, revision INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS artifact_project ON artifacts(project_id,updated);
CREATE TABLE IF NOT EXISTS artifact_shares (
 artifact TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
 project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
 PRIMARY KEY(artifact,project)
);
CREATE INDEX IF NOT EXISTS artifact_reader ON artifact_shares(project);
"#;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    List,
    Read {
        id: String,
    },
    Create {
        title: String,
        format: String,
        body: String,
    },
    Update {
        id: String,
        revision: i64,
        title: String,
        format: String,
        body: String,
    },
    Share {
        id: String,
        revision: i64,
        project: String,
        enabled: bool,
    },
    Delete {
        id: String,
        revision: i64,
    },
}

fn validate(title: &str, format: &str, body: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.chars().count() <= 180,
        "Use a title of 1–180 characters"
    );
    ensure!(
        matches!(format, "markdown" | "html" | "text"),
        "Unsupported format"
    );
    ensure!(
        !body.trim().is_empty() && body.len() <= 1024 * 1024,
        "Provide content up to 1 MiB"
    );
    Ok(())
}

pub(crate) fn run(
    db: &Connection,
    project: &str,
    agent: Option<&str>,
    action: Action,
) -> Result<Value> {
    use Action::*;
    if agent.is_some() {
        ensure!(
            matches!(action, List | Read { .. } | Create { .. }),
            "Authors manage documents in the desktop app"
        );
    }
    let current = |count| {
        ensure!(
            count == 1,
            "Document unavailable or changed. Reload before editing."
        );
        Ok::<_, anyhow::Error>(())
    };
    match action {
        List | Read { .. } => {
            let id = if let Read { id } = action {
                Some(id)
            } else {
                None
            };
            let mut stmt = db.prepare(
                "SELECT a.id,a.title,a.format,a.author,a.updated,a.revision,p.name,a.project_id=?1,
             CASE WHEN ?2 IS NOT NULL THEN a.body END
             FROM artifacts a JOIN projects p ON p.id=a.project_id
             WHERE (?2 IS NULL OR a.id=?2) AND (a.project_id=?1 OR EXISTS
             (SELECT 1 FROM artifact_shares s WHERE s.artifact=a.id AND s.project=?1))
             ORDER BY a.updated DESC,a.id",
            )?;
            let rows=stmt.query_map(params![project,id],|r|{
                Ok(json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"format":r.get::<_,String>(2)?,
                    "author":r.get::<_,String>(3)?,"updated":r.get::<_,i64>(4)?,"revision":r.get::<_,i64>(5)?,
                    "project":r.get::<_,String>(6)?,"owned":r.get::<_,bool>(7)?,"body":r.get::<_,Option<String>>(8)?}))
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            if let Some(id) = id {
                current(rows.len())?;
                let mut doc = rows.into_iter().next().unwrap();
                if doc["owned"] == true && agent.is_none() {
                    doc["targets"]=db.prepare("SELECT id,name,EXISTS(SELECT 1 FROM artifact_shares s WHERE s.project=p.id AND s.artifact=?2) FROM projects p WHERE id<>?1 AND (hidden_at IS NULL OR EXISTS(SELECT 1 FROM artifact_shares s WHERE s.project=p.id AND s.artifact=?2)) ORDER BY name")?
                        .query_map(params![project,id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"enabled":r.get::<_,bool>(2)?})))?
                        .collect::<rusqlite::Result<Vec<_>>>()?.into();
                }
                Ok(doc)
            } else {
                Ok(rows.into())
            }
        }
        Create {
            title,
            format,
            body,
        } => {
            validate(&title, &format, &body)?;
            let id = uuid::Uuid::new_v4().to_string();
            db.execute("INSERT INTO artifacts(id,project_id,title,format,body,author,updated) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![id,project,title.trim(),format,body,agent.unwrap_or("You"),super::millis()])?;
            Ok(json!({"id":id}))
        }
        Update {
            id,
            revision,
            title,
            format,
            body,
        } => {
            validate(&title, &format, &body)?;
            current(db.execute("UPDATE artifacts SET title=?4,format=?5,body=?6,updated=?7,revision=revision+1 WHERE id=?1 AND project_id=?2 AND revision=?3",
                params![id,project,revision,title.trim(),format,body,super::millis()])?)?;
            Ok(json!({"id":id}))
        }
        Share {
            id,
            revision,
            project: target,
            enabled,
        } => {
            ensure!(target != project, "Already visible in this project");
            let tx = db.unchecked_transaction()?;
            current(tx.execute("UPDATE artifacts SET revision=revision+1 WHERE id=?1 AND project_id=?2 AND revision=?3",params![id,project,revision])?)?;
            if enabled {
                current(tx.execute("INSERT INTO artifact_shares SELECT ?1,id FROM projects WHERE id=?2 AND hidden_at IS NULL",params![id,target])?)?;
            } else {
                current(tx.execute(
                    "DELETE FROM artifact_shares WHERE artifact=?1 AND project=?2",
                    params![id, target],
                )?)?;
            }
            tx.commit()?;
            Ok(json!({"id":id}))
        }
        Delete { id, revision } => {
            current(db.execute(
                "DELETE FROM artifacts WHERE id=?1 AND project_id=?2 AND revision=?3",
                params![id, project, revision],
            )?)?;
            Ok(Value::Null)
        }
    }
}

impl super::Activity {
    pub fn artifact(&self, project: &str, action: Action) -> Result<Value> {
        run(self.connection(), project, None, action)
    }
}
