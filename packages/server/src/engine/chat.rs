use super::{Engine, Fault, Result, spaces};
use dux_protocol::{ActivityKind, Chat, Message, Prompt, Role, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

pub(crate) const MAX_ANSWER: usize = 32 * 1024;
const MAX_STREAMS: usize = 8;

pub(crate) struct Generation {
    pub id: RunId,
    pub attempt: Uuid,
    pub model: String,
    pub directory: std::path::PathBuf,
    pub skills: Vec<String>,
    pub history: Vec<Vec<Message>>,
    pub current: Vec<Message>,
}

pub(crate) enum Progress {
    Context(String),
    Text(String),
    Completed,
    Failed(&'static str),
    Interrupted,
}

fn save(db: &Connection, run: &Run) -> Result<()> {
    db.execute(
        "UPDATE runs SET snapshot=?1 WHERE id=?2",
        params![serde_json::to_string(run)?, run.id.0],
    )?;
    Ok(())
}

fn generation(db: &Connection, space: i64, run: &Run) -> Result<Generation> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let mut statement = db.prepare(
        "SELECT snapshot FROM runs JOIN space_runs ON runs.id=space_runs.run_id
         WHERE space_id=?1 AND runs.id<?2 AND state='completed'
         ORDER BY runs.id DESC LIMIT 16",
    )?;
    let mut history = Vec::new();
    let mut size = 0;
    for row in statement.query_map(params![space, run.id.0], |row| row.get::<_, String>(0))? {
        let prior: Run = serde_json::from_str(&row?)?;
        if let Some(previous) = prior.chat {
            size += previous
                .messages
                .iter()
                .map(|m| m.text.len())
                .sum::<usize>();
            if size > 64 * 1024 {
                break;
            }
            history.push(previous.messages);
        }
    }
    history.reverse();
    let current = chat
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .cloned()
        .collect();
    Ok(Generation {
        id: run.id,
        attempt: chat.attempt_id,
        model: chat.model.clone(),
        directory: spaces::directory(db, space)?.into(),
        skills: chat.skills.clone(),
        history,
        current,
    })
}

impl Engine {
    pub(crate) fn directory(&self, space: i64) -> Result<std::path::PathBuf> {
        Ok(spaces::directory(&self.db, space)?.into())
    }

    pub(crate) fn prompt(
        &mut self,
        space: i64,
        input: Prompt,
    ) -> Result<(Run, Option<Generation>)> {
        spaces::directory(&self.db, space)?;
        super::validate_task(&input.text)?;
        if input.skills.len() > 8
            || input
                .skills
                .iter()
                .any(|name| !crate::project::valid_name(name))
            || input
                .skills
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != input.skills.len()
        {
            return Err(Fault::Invalid(
                "Select up to eight distinct skills by name.",
            ));
        }
        if input.model.is_empty()
            || input.model.len() > 128
            || !input
                .model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_:./".contains(&c))
        {
            return Err(Fault::Invalid("Supply a model slug from /models"));
        }
        let key = input.request_id.to_string();
        let prior: Option<String> = self
            .db
            .query_row(
                "SELECT snapshot FROM runs WHERE request_id=?1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(json) = prior {
            let run: Run = serde_json::from_str(&json)?;
            if spaces::owner(&self.db, run.id)? != Some(space)
                || run.task != input.text
                || !run
                    .chat
                    .as_ref()
                    .is_some_and(|c| c.model == input.model && c.skills == input.skills)
            {
                return Err(Fault::Conflict(
                    "Request ID already used for a different message",
                ));
            }
            return Ok((run, None));
        }
        if self.streams.len() >= MAX_STREAMS {
            return Err(Fault::Busy);
        }
        let tx = self.db.transaction()?;
        let id = RunId(tx.query_row("SELECT COALESCE(MAX(id),0)+1 FROM runs", [], |r| r.get(0))?);
        let user = Message {
            id: Uuid::new_v4(),
            run_id: id,
            reply_to: None,
            role: Role::User,
            text: input.text.clone(),
        };
        let reply = Message {
            id: Uuid::new_v4(),
            run_id: id,
            reply_to: Some(user.id),
            role: Role::Assistant,
            text: String::new(),
        };
        let run = Run {
            id,
            workflow: "chat".into(),
            task: input.text,
            draft: String::new(),
            status: Status::Generating,
            history: vec!["Task accepted".into(), format!("Using {}", input.model)],
            chat: Some(Chat {
                attempt_id: Uuid::new_v4(),
                model: input.model,
                skills: input.skills,
                messages: vec![user, reply],
                error: None,
            }),
        };
        let job = generation(&tx, space, &run)?;
        tx.execute(
            "INSERT INTO runs(id,request_id,snapshot,active) VALUES(?1,?2,?3,0)",
            params![id.0, key, serde_json::to_string(&run)?],
        )?;
        tx.execute(
            "INSERT INTO space_runs(run_id,space_id) VALUES(?1,?2)",
            params![id.0, space],
        )?;
        spaces::record(&tx, &run, ActivityKind::Started, "You", &run.task, None)?;
        spaces::record(
            &tx,
            &run,
            ActivityKind::Generating,
            "dux",
            &format!("Using {}", job.model),
            None,
        )?;
        tx.commit()?;
        Ok((run, Some(job)))
    }

    pub(crate) fn progress(&mut self, id: RunId, attempt: Uuid, update: Progress) -> Result<()> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
        if run.status != Status::Generating || chat.attempt_id != attempt {
            return Err(Fault::Conflict("This generation is no longer active"));
        }
        let tx = self.db.transaction()?;
        let transition = match update {
            Progress::Context(sources) => {
                run.history.push(sources.clone());
                spaces::record(
                    &tx,
                    &run,
                    ActivityKind::ContextLoaded,
                    "dux",
                    &sources,
                    None,
                )?;
                None
            }
            Progress::Text(text) => {
                let message = chat.messages.last_mut().ok_or(Fault::Missing)?;
                if message.text.len().saturating_add(text.len()) > MAX_ANSWER {
                    return Err(Fault::Provider("The reply exceeded the local size limit."));
                }
                message.text.push_str(&text);
                None
            }
            Progress::Completed => Some((
                Status::Completed,
                ActivityKind::Completed,
                "Response complete",
            )),
            Progress::Failed(reason) => {
                chat.error = Some(reason.into());
                Some((Status::Failed, ActivityKind::Failed, reason))
            }
            Progress::Interrupted => Some((
                Status::Interrupted,
                ActivityKind::Interrupted,
                "Server stopped during the response",
            )),
        };
        if let Some((status, kind, label)) = transition {
            run.status = status;
            run.history.push(label.into());
            spaces::record(&tx, &run, kind, "dux", label, None)?;
        }
        save(&tx, &run)?;
        tx.commit()?;
        if run.status != Status::Generating {
            self.streams.remove(&id);
        }
        Ok(())
    }

    pub(super) fn interrupt_chat(&mut self) -> Result<()> {
        let pending = self
            .db
            .prepare("SELECT snapshot FROM runs WHERE state='generating'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for json in pending {
            let run: Run = serde_json::from_str(&json)?;
            let chat = run.chat.ok_or(Fault::Missing)?;
            self.progress(run.id, chat.attempt_id, Progress::Interrupted)?;
        }
        Ok(())
    }
}
