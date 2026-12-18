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
    pub messages: Vec<Message>,
}

pub(crate) enum Progress {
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
    let mut messages: Vec<_> = history.into_iter().rev().flatten().collect();
    messages.extend(
        chat.messages
            .iter()
            .filter(|m| m.role == Role::User)
            .cloned(),
    );
    Ok(Generation {
        id: run.id,
        attempt: chat.attempt_id,
        model: chat.model.clone(),
        messages,
    })
}

impl Engine {
    pub(crate) fn prompt(
        &mut self,
        space: i64,
        input: Prompt,
    ) -> Result<(Run, Option<Generation>)> {
        spaces::directory(&self.db, space)?;
        super::validate_task(&input.text)?;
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
                || !run.chat.as_ref().is_some_and(|c| c.model == input.model)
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
