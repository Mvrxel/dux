use super::{Engine, Fault, Result, code, personal, receipts, spaces, validate_task};
use dux_protocol::{
    Message, Space,
    approval::{Approval, ProjectLink, StepRequest},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) enum Work {
    Read {
        root: String,
        path: String,
    },
    Helper {
        role: String,
        task: String,
        sources: Vec<Message>,
    },
}

fn link(db: &Connection, space: i64, project: i64) -> Result<(String, String)> {
    db.query_row(
        "SELECT s.directory,l.grant_id FROM project_links l JOIN spaces s ON s.id=l.project
        WHERE l.space=?1 AND l.project=?2 AND s.directory IS NOT NULL",
        params![space, project],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or(Fault::Conflict("This project is not connected"))
}

fn sources(db: &Connection, space: i64, ids: &[Uuid]) -> Result<Vec<Message>> {
    if !(1..=4).contains(&ids.len()) {
        return Err(Fault::Invalid("Choose one to four public sources"));
    }
    let mut messages = Vec::new();
    let mut size = 0;
    for id in ids {
        let data: String = db
            .query_row(
                "SELECT message FROM parts WHERE id=?1 AND space=?2",
                params![id.to_string(), space],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
        let message: Message = serde_json::from_str(&data)?;
        size += message.text.len();
        if size > 32 * 1024 {
            return Err(Fault::Invalid("Helper sources exceed 32 KiB"));
        }
        messages.push(message);
    }
    Ok(messages)
}

pub(super) fn authorize(
    db: &Connection,
    space: i64,
    step: &StepRequest,
) -> Result<(String, Vec<String>, Option<String>)> {
    match step {
        StepRequest::Read { project_id, path } => {
            validate_task(path)?;
            if !std::path::Path::new(path)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                return Err(Fault::Invalid("Choose a relative file inside this project"));
            }
            let (root, grant) = link(db, space, *project_id)?;
            if root.chars().chain(path.chars()).any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            }) {
                return Err(Fault::Invalid("Unsafe display name"));
            }
            Ok((
                root,
                vec!["Read this file once and send its text to the model".into()],
                Some(grant),
            ))
        }
        StepRequest::Helper {
            helper,
            task,
            sources: ids,
        } => {
            validate_task(task)?;
            if task
                .chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            {
                return Err(Fault::Invalid("Unsafe display name"));
            }
            if !matches!(helper.as_str(), "analyst@1" | "editor@1") {
                return Err(Fault::Invalid("Unknown helper"));
            }
            let messages = sources(db, space, ids)?;
            Ok((
                helper.clone(),
                vec![format!(
                    "One model call with {} selected messages, no tools",
                    messages.len()
                )],
                None,
            ))
        }
    }
}

pub(super) fn validate(db: &Connection, approval: &Approval) -> Result<Work> {
    let id = approval.approval_id.to_string();
    let grant: Option<String> = db
        .query_row(
            "SELECT grant_id FROM proposals WHERE id=?1 AND expires>unixepoch()",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Fault::Conflict("Approval expired"))?;
    let step: StepRequest = serde_json::from_str(&approval.action)?;
    let (target, _, current) = authorize(db, approval.space_id, &step)?;
    if grant != current || target != approval.target {
        return Err(Fault::Conflict("The project changed"));
    }
    Ok(match step {
        StepRequest::Read { path, .. } => Work::Read { root: target, path },
        StepRequest::Helper {
            helper,
            task,
            sources: ids,
        } => Work::Helper {
            role: helper,
            task,
            sources: sources(db, approval.space_id, &ids)?,
        },
    })
}

impl Engine {
    pub(crate) fn projects(&self, space: i64) -> Result<Vec<Space>> {
        projects_in(&self.db, space)
    }

    pub(crate) fn link_project(&mut self, space: i64, input: ProjectLink) -> Result<Vec<Space>> {
        if spaces::project(&self.db, space)?.is_some() {
            return Err(Fault::Invalid("Choose a personal space"));
        }
        spaces::directory(&self.db, input.project_id)?;
        let intent = serde_json::to_string(&("link", space, &input))?;
        let tx = self.db.transaction()?;
        if let Some(result) = receipts::prior(&tx, input.request_id, &intent)? {
            return Ok(result);
        }
        personal::unused(&tx, input.request_id)?;
        if input.attached {
            tx.execute("INSERT OR IGNORE INTO project_links SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM project_links WHERE space=?1)<16",
                params![space,input.project_id,Uuid::new_v4().to_string()])?;
            link(&tx, space, input.project_id)?;
        } else {
            tx.execute("UPDATE proposals SET state='revoked',result=NULL WHERE grant_id IN (SELECT grant_id FROM project_links WHERE space=?1 AND project=?2)",params![space,input.project_id])?;
            super::approvals::wake_revoked(&tx)?;
            tx.execute(
                "DELETE FROM project_links WHERE space=?1 AND project=?2",
                params![space, input.project_id],
            )?;
        }
        let result = projects_in(&tx, space)?;
        receipts::receipt(&tx, input.request_id, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn step_result(&mut self, scope: code::Scope, data: Value) -> Result<()> {
        self.active(scope)?;
        if self.db.execute("UPDATE proposals SET progress='finished',result=?1 WHERE run=?2 AND progress='running' AND state='approved'
            AND detail->>'$.attempt_id'=?3", params![data.to_string(),scope.run.0,scope.attempt.to_string()])?!=1{
            return Err(Fault::Conflict("Operation no longer current"));
        }
        Ok(())
    }

    pub(crate) fn evidence(&self, scope: code::Scope) -> Result<Vec<Value>> {
        self.active(scope)?;
        let mut stmt=self.db.prepare("SELECT detail->>'$.action',state,progress,result FROM proposals WHERE run=?1 ORDER BY rowid")?;
        let mut records = Vec::new();
        for row in stmt.query_map([scope.run.0],|r|Ok(json!({"step":r.get::<_,String>(0)?,"decision":r.get::<_,String>(1)?,"progress":r.get::<_,String>(2)?,"result":r.get::<_,Option<String>>(3)?})))?{
            records.push(row?);
        }
        Ok(records)
    }
}

fn projects_in(db: &Connection, space: i64) -> Result<Vec<Space>> {
    let mut stmt=db.prepare("SELECT s.id,s.name,s.directory FROM project_links l JOIN spaces s ON s.id=l.project WHERE l.space=?1 ORDER BY s.name")?;
    Ok(stmt
        .query_map([space], |r| {
            let name: String = r.get(1)?;
            let dir: String = r.get(2)?;
            Ok(Space {
                id: r.get(0)?,
                name: if name == "default" { dir } else { name },
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
