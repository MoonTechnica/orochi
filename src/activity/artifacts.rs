//! Project documents live independently of threads and Git worktrees.
//! A share grants read access to one project.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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

// Deduplicate decisions found in multiple old plans during the migration.
pub(super) const PLAN_IMPORTS: &str = r#"
CREATE TABLE IF NOT EXISTS artifact_plan_imports (
 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
 digest BLOB NOT NULL,
 PRIMARY KEY(project_id,digest)
);
"#;

fn save_decisions(db: &Connection, project: &str, decisions: &[Value], updated: i64) -> Result<()> {
    for body in decisions.iter().filter_map(Value::as_str).map(str::trim) {
        if body.is_empty() || body.len() > 1024 * 1024 {
            continue;
        }
        let digest = Sha256::digest(body.as_bytes());
        let inserted = db.execute(
            "INSERT OR IGNORE INTO artifact_plan_imports(project_id,digest) VALUES(?1,?2)",
            params![project, &digest[..]],
        )?;
        if inserted == 1 {
            let title: String = body
                .lines()
                .next()
                .unwrap_or(body)
                .trim()
                .chars()
                .take(180)
                .collect();
            insert(db, project, "Orochi", &title, "text", body, updated)?;
        }
    }
    Ok(())
}

/// One-time import of decisions already saved by a previous version.
pub(super) fn import_old_plans(db: &Connection) -> Result<()> {
    fn import(db: &Connection, sql: &str, full_plan: bool) -> Result<()> {
        let mut stmt = db.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let project: String = row.get(0)?;
            let source: String = row.get(1)?;
            let Ok(parsed) = serde_json::from_str::<Value>(&source) else {
                continue;
            };
            let list = if full_plan {
                &parsed["decisions"]
            } else {
                &parsed
            };
            if let Some(decisions) = list.as_array() {
                save_decisions(db, &project, decisions, row.get(2)?)?;
            }
        }
        Ok(())
    }

    import(
        db,
        "SELECT project_id,management,updated_at FROM threads WHERE management IS NOT NULL ORDER BY updated_at DESC",
        true,
    )?;
    let archived: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='artifact_decisions')",
        [], |row| row.get(0),
    )?;
    if archived {
        import(
            db,
            "SELECT project_id,decisions,updated FROM artifact_decisions ORDER BY updated DESC",
            false,
        )?;
    }
    Ok(())
}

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
    #[serde(skip_deserializing)]
    Append {
        id: String,
        revision: i64,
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

/// The author of what Orochi keeps itself.
const KEEPER: &str = "Orochi";
/// The document that says how a project's team works.
pub const PLAYBOOK: &str = "How this team works";
/// The document that says how Orochi Brain hands work to projects.
pub const HANDING: &str = "How Orochi Brain hands work over";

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

fn insert(
    db: &Connection,
    project: &str,
    author: &str,
    title: &str,
    format: &str,
    body: &str,
    updated: i64,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO artifacts(id,project_id,title,format,body,author,updated) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![id,project,title,format,body,author,updated],
    )?;
    Ok(id)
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
            matches!(action, List | Read { .. } | Create { .. } | Append { .. }),
            "Only the user can replace, share or delete saved documents"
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
            let id = insert(
                db,
                project,
                agent.unwrap_or("You"),
                title.trim(),
                &format,
                &body,
                super::millis(),
            )?;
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
        Append { id, revision, body } => {
            let body = body.trim();
            ensure!(
                !body.is_empty() && body.len() <= 1024 * 1024,
                "Provide content up to 1 MiB"
            );
            let addition = format!("\n\n{body}");
            let count = db.execute(
                "UPDATE artifacts SET body=body || ?4, updated=?5, revision=revision+1
                 WHERE id=?1 AND project_id=?2 AND revision=?3
                   AND length(CAST(body AS BLOB)) + length(CAST(?4 AS BLOB)) <= 1048576",
                params![id, project, revision, addition, super::millis()],
            )?;
            ensure!(
                count == 1,
                "Document unavailable, changed, or would exceed 1 MiB. Read it again."
            );
            Ok(json!({"id":id,"revision":revision+1}))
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

    /// A document Orochi itself keeps for a project, known by its title: made where there is
    /// none, written again where what it should say changed. Returns whether it was written.
    pub fn keep_document(&self, project: &str, title: &str, body: &str) -> Result<bool> {
        validate(title, "markdown", body)?;
        let db = self.connection();
        let kept: Option<(String, String)> = db
            .query_row(
                "SELECT id,body FROM artifacts WHERE project_id=?1 AND author=?2 AND title=?3
                 ORDER BY updated DESC LIMIT 1",
                params![project, KEEPER, title],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        match kept {
            Some((_, old)) if old == body => Ok(false),
            Some((id, _)) => {
                db.execute(
                    "UPDATE artifacts SET body=?2,format='markdown',updated=?3,revision=revision+1 WHERE id=?1",
                    params![id, body, super::millis()],
                )?;
                Ok(true)
            }
            None => {
                insert(
                    db,
                    project,
                    KEEPER,
                    title,
                    "markdown",
                    body,
                    super::millis(),
                )?;
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{Activity, Origin},
        types::Overrides,
    };

    #[test]
    fn a_peer_can_add_to_a_project_document_without_replacing_it() {
        use Action::*;
        let dir = tempfile::tempdir().unwrap();
        let db = Activity::open(dir.path(), 0).unwrap();
        db.project("owner", dir.path()).unwrap();
        db.project("reader", &dir.path().join("reader")).unwrap();
        let saved = db
            .artifact(
                "owner",
                Create {
                    title: "Parser decisions".into(),
                    format: "markdown".into(),
                    body: "Keep the lexer.".into(),
                },
            )
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_owned();
        db.artifact(
            "owner",
            Share {
                id: id.clone(),
                revision: 1,
                project: "reader".into(),
                enabled: true,
            },
        )
        .unwrap();
        let append = |revision| Append {
            id: id.clone(),
            revision,
            body: "Add fixtures.".into(),
        };
        assert!(run(db.connection(), "reader", Some("lead"), append(2)).is_err());
        assert!(run(db.connection(), "owner", Some("lead"), append(1)).is_err());
        let updated = run(db.connection(), "owner", Some("lead"), append(2)).unwrap();
        assert_eq!(updated["revision"], 3);
        assert!(run(db.connection(), "owner", Some("lead"), append(2)).is_err());
        let doc = db.artifact("reader", Read { id }).unwrap();
        assert_eq!(doc["body"], "Keep the lexer.\n\nAdd fixtures.");
        assert_eq!(doc["title"], "Parser decisions");
        assert_eq!(doc["author"], "You");
    }

    #[test]
    fn old_decisions_are_imported_once_and_new_plans_do_not_create_documents() {
        use Action::*;
        let dir = tempfile::tempdir().unwrap();
        let db = Activity::open(dir.path(), 30).unwrap();
        db.project("project", dir.path()).unwrap();
        let thread = db
            .create_thread(
                "project",
                dir.path(),
                None,
                "repo",
                Origin::Console,
                &Overrides::default(),
                "ask",
            )
            .unwrap();
        let plan = r#"{"decisions":["Keep the old lexer"]}"#;
        db.connection()
            .execute(
                "UPDATE threads SET management=?2 WHERE id=?1",
                params![thread, plan],
            )
            .unwrap();
        db.connection()
            .execute_batch(
                r#"DROP TABLE artifact_plan_imports;
             CREATE TABLE artifact_decisions(project_id TEXT,decisions TEXT,updated INTEGER);
             INSERT INTO artifact_decisions VALUES ('project','["Add fixtures"]',0);"#,
            )
            .unwrap();
        drop(db);

        let db = Activity::open(dir.path(), 30).unwrap();
        let list = db.artifact("project", List).unwrap();
        let items = list.as_array().unwrap();
        assert_eq!(items.len(), 2);
        let legacy = items
            .iter()
            .find(|doc| doc["title"] == "Keep the old lexer")
            .unwrap();
        assert!(items.iter().any(|doc| doc["title"] == "Add fixtures"));
        let id = legacy["id"].as_str().unwrap().to_owned();
        db.artifact(
            "project",
            Update {
                id: id.clone(),
                revision: 1,
                title: "Lexer compatibility".into(),
                format: "markdown".into(),
                body: "Keep it until the next release.".into(),
            },
        )
        .unwrap();
        db.clear_management(&thread).unwrap();
        db.set_management(&thread, plan).unwrap();
        let doc = db.artifact("project", Read { id: id.clone() }).unwrap();
        assert_eq!(doc["title"], "Lexer compatibility");
        assert_eq!(doc["body"], "Keep it until the next release.");
        db.artifact("project", Delete { id, revision: 2 }).unwrap();

        db.set_management(
            &thread,
            r#"{"decisions":["Keep the old lexer","Add fixtures","Preserve test output"]}"#,
        )
        .unwrap();
        db.delete_thread(&thread).unwrap();
        let list = db.artifact("project", List).unwrap();
        let items = list.as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["title"], "Add fixtures");
    }
}
