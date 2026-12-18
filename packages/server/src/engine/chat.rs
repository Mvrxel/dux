use super::{Engine, Fault, Result, code, spaces};
use dux_protocol::{
    ActivityKind, Chat, Control, Message, Prompt, Role, Run, RunId, Status, Steer, Usage,
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

pub(crate) const MAX_ANSWER: usize = 32 * 1024;
const MAX_STREAMS: usize = 8;
const MAX_ATTEMPTS: i64 = 32;

pub(super) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_commands (
            request_id TEXT PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
            command TEXT NOT NULL CHECK (json_valid(command))
        ) STRICT;
        CREATE TABLE IF NOT EXISTS past_attempts (
            id TEXT PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
            state TEXT NOT NULL, reply TEXT NOT NULL CHECK (json_valid(reply))
        ) STRICT;
        CREATE INDEX IF NOT EXISTS attempts_by_run ON past_attempts(run_id);",
    )
}

#[derive(serde::Serialize)]
pub(crate) enum Command {
    Steer(Steer),
    Cancel(Control),
    Resume(Control),
}

impl Command {
    fn request_id(&self) -> Uuid {
        match self {
            Self::Steer(input) => input.request_id,
            Self::Cancel(input) | Self::Resume(input) => input.request_id,
        }
    }
}

pub(crate) struct Generation {
    pub space: i64,
    pub execute: Option<dux_protocol::Execute>,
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
    Completed(Option<Usage>),
    Failed(&'static str),
    Interrupted,
}

pub(super) fn save(db: &Connection, run: &Run) -> Result<()> {
    db.execute(
        "UPDATE runs SET snapshot=?1 WHERE id=?2",
        params![serde_json::to_string(run)?, run.id.0],
    )?;
    Ok(())
}

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement = db.prepare(
        "SELECT snapshot FROM runs JOIN space_runs ON runs.id=space_runs.run_id
         WHERE space_id=?1 AND runs.id<?2 AND state='completed' AND workflow='chat'
         ORDER BY runs.id DESC LIMIT 16",
    )?;
    let mut history = Vec::new();
    let mut size = 0;
    for row in statement.query_map(params![space, id.0], |row| row.get::<_, String>(0))? {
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
    Ok(history)
}

fn generation(db: &Connection, space: i64, run: &Run) -> Result<Generation> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let history = if run.workflow == "chat" {
        history(db, space, run.id)?
    } else {
        Vec::new()
    };
    let current = chat
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .cloned()
        .collect();
    Ok(Generation {
        space,
        execute: code::program(db, run.id)?,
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
        self.admit(space, input, None)
    }

    pub(crate) fn admit(
        &mut self,
        space: i64,
        input: Prompt,
        origin: Option<code::Admission>,
    ) -> Result<(Run, Option<Generation>)> {
        let script = origin.as_ref().and_then(|o| o.execute.as_ref());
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
        if (input.model == "external:codex" && origin.is_none())
            || (input.model.is_empty() && script.is_none())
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
            if code::program(&self.db, run.id)?.as_ref() != script
                || spaces::owner(&self.db, run.id)? != Some(space)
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
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_commands WHERE request_id=?1)",
            [&key],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict("Request ID already used for a command"));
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
            workflow: if script.is_some() {
                "script"
            } else if origin.is_some() {
                "agent"
            } else {
                "chat"
            }
            .into(),
            task: input.text,
            draft: String::new(),
            status: Status::Generating,
            history: vec![
                "Task accepted".into(),
                if script.is_some() {
                    "Running script".into()
                } else {
                    format!("Using {}", input.model)
                },
            ],
            chat: Some(Chat {
                attempt_id: Uuid::new_v4(),
                model: input.model,
                skills: input.skills,
                messages: vec![user, reply],
                error: None,
                usage: None,
            }),
        };

        tx.execute(
            "INSERT INTO runs(id,request_id,snapshot,active) VALUES(?1,?2,?3,0)",
            params![id.0, key, serde_json::to_string(&run)?],
        )?;
        tx.execute(
            "INSERT INTO space_runs(run_id,space_id) VALUES(?1,?2)",
            params![id.0, space],
        )?;
        if let Some(origin) = &origin {
            code::install(&tx, &run, origin)?;
        }
        let job = generation(&tx, space, &run)?;
        spaces::record(&tx, &run, ActivityKind::Started, "You", &run.task, None)?;
        spaces::record(
            &tx,
            &run,
            ActivityKind::Generating,
            "dux",
            run.history.last().ok_or(Fault::Missing)?,
            None,
        )?;
        tx.commit()?;
        Ok((run, Some(job)))
    }

    pub(crate) fn progress(&mut self, id: RunId, attempt: Uuid, update: Progress) -> Result<()> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
        if (run.status != Status::Generating
            && !(matches!(run.status, Status::AwaitingApproval { .. })
                && matches!(update, Progress::Interrupted | Progress::Failed(_))))
            || chat.attempt_id != attempt
        {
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
            Progress::Completed(usage) => {
                chat.usage = usage;
                let label = match usage {
                    Some(counts) => format!(
                        "Response complete · {} input tokens · {} output tokens",
                        counts.input_tokens, counts.output_tokens
                    ),
                    None => "Response complete".to_owned(),
                };
                Some((Status::Completed, ActivityKind::Completed, label))
            }
            Progress::Failed(reason) => {
                chat.error = Some(reason.into());
                Some((Status::Failed, ActivityKind::Failed, reason.to_owned()))
            }
            Progress::Interrupted => Some((
                Status::Interrupted,
                ActivityKind::Interrupted,
                "Server stopped during the response".to_owned(),
            )),
        };
        if let Some((status, kind, label)) = transition {
            code::abandon(&tx, attempt)?;
            run.draft.clear();
            run.status = status;
            super::schedule::settle(&tx, &run)?;
            spaces::record(&tx, &run, kind, "dux", &label, None)?;
            run.history.push(label);
        }
        save(&tx, &run)?;
        tx.commit()?;
        if run.status != Status::Generating {
            self.approvals.remove(&id);
            self.streams.remove(&id);
        }
        Ok(())
    }

    pub(super) fn interrupt_chat(&mut self) -> Result<()> {
        let pending = self
            .db
            .prepare("SELECT snapshot FROM runs WHERE state='generating' OR (state='awaiting_approval' AND json_extract(snapshot,'$.chat') IS NOT NULL)")?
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

impl Engine {
    pub(crate) fn control(
        &mut self,
        space: i64,
        id: RunId,
        command: Command,
    ) -> Result<(Run, Option<Generation>)> {
        if spaces::owner(&self.db, id)? != Some(space) {
            return Err(Fault::Missing);
        }
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let key = command.request_id().to_string();
        let data = serde_json::to_string(&command)?;
        let prior: Option<(i64, String)> = self
            .db
            .query_row(
                "SELECT run_id,command FROM chat_commands WHERE request_id=?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((target, original)) = prior {
            if target == id.0 && original == data {
                return Ok((run, None));
            }
            return Err(Fault::Conflict(
                "Request ID already used for another command",
            ));
        }
        if run.chat.is_none() {
            if let Command::Steer(input) = command {
                return Ok((self.steer_offline(run, input)?, None));
            }
            return Err(Fault::Conflict("Select a model response first"));
        }
        let used: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE request_id=?1
             UNION ALL SELECT 1 FROM activity WHERE request_id=?1)",
            [&key],
            |r| r.get(0),
        )?;
        if used {
            return Err(Fault::Conflict(
                "Request ID already used for another operation",
            ));
        }
        let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
        let waiting = matches!(run.status, Status::AwaitingApproval { .. });
        if run.workflow == "script" && !matches!(command, Command::Cancel(_)) {
            return Err(Fault::Conflict("Run the script again with new input"));
        }
        match &command {
            Command::Steer(input) => {
                super::validate_task(&input.text)?;
                if run.status != Status::Generating && !waiting {
                    return Err(Fault::Conflict("This task is no longer generating"));
                }
            }
            Command::Cancel(input) | Command::Resume(input)
                if input.attempt_id != chat.attempt_id =>
            {
                return Err(Fault::Conflict("This attempt has already been replaced"));
            }
            Command::Cancel(_) if run.status != Status::Generating && !waiting => {
                return Err(Fault::Conflict("This response is not active"));
            }
            Command::Resume(_) if !run.status.can_resume() => {
                return Err(Fault::Conflict("This response cannot be resumed"));
            }
            Command::Resume(_) if self.streams.len() >= MAX_STREAMS => return Err(Fault::Busy),
            _ => (),
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO chat_commands (request_id,run_id,command) VALUES(?1,?2,?3)",
            params![key, id.0, data],
        )?;
        code::abandon(&tx, chat.attempt_id)?;
        run.draft.clear();
        if waiting {
            run.status = Status::Generating;
        }
        let next = if matches!(command, Command::Cancel(_)) {
            run.status = Status::Cancelled;
            run.history.push("Response cancelled".into());
            spaces::record(
                &tx,
                &run,
                ActivityKind::Cancelled,
                "You",
                "Response cancelled",
                None,
            )?;
            None
        } else {
            replace(&tx, &mut run, command)?;
            Some(generation(&tx, space, &run)?)
        };
        save(&tx, &run)?;
        tx.commit()?;
        self.approvals.remove(&id);
        if run.status == Status::Cancelled
            && let Some(old) = self.streams.remove(&run.id)
        {
            old.abort();
        }
        Ok((run, next))
    }
}

fn replace(db: &Connection, run: &mut Run, command: Command) -> Result<()> {
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM past_attempts WHERE run_id=?1",
        [run.id.0],
        |r| r.get(0),
    )?;
    if count >= MAX_ATTEMPTS - 1 {
        return Err(Fault::Conflict("Start a new task after 32 attempts"));
    }
    let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
    let previous = chat.messages.pop().ok_or(Fault::Missing)?;
    let prior = match run.status {
        Status::Generating => "superseded",
        Status::Cancelled => "cancelled",
        Status::Failed => "failed",
        Status::Interrupted => "interrupted",
        _ => return Err(Fault::Conflict("This response cannot be replaced")),
    };
    db.execute(
        "INSERT INTO past_attempts(id,run_id,state,reply) VALUES(?1,?2,?3,?4)",
        params![
            chat.attempt_id.to_string(),
            run.id.0,
            prior,
            serde_json::to_string(&previous)?
        ],
    )?;
    if let Command::Steer(input) = &command {
        chat.messages.push(Message {
            id: Uuid::new_v4(),
            run_id: run.id,
            reply_to: previous.reply_to,
            role: Role::User,
            text: input.text.clone(),
        });
    }
    let target = chat.messages.last().ok_or(Fault::Missing)?.id;
    chat.messages.push(Message {
        id: Uuid::new_v4(),
        run_id: run.id,
        reply_to: Some(target),
        role: Role::Assistant,
        text: String::new(),
    });
    chat.attempt_id = Uuid::new_v4();
    chat.error = None;
    chat.usage = None;
    run.status = Status::Generating;
    if let Command::Steer(input) = command {
        spaces::record(db, run, ActivityKind::Steered, "You", &input.text, None)?;
        run.history.push("Instruction received".into());
        let label = format!("Attempt {} replaced", count + 1);
        spaces::record(db, run, ActivityKind::Superseded, "dux", &label, None)?;
        run.history.push(label);
    } else {
        spaces::record(
            db,
            run,
            ActivityKind::Resumed,
            "You",
            "Response resumed",
            None,
        )?;
        run.history.push("Response resumed".into());
    }
    let label = format!("Started attempt {}", count + 2);
    spaces::record(db, run, ActivityKind::Generating, "dux", &label, None)?;
    run.history.push(label);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dux_protocol::OpenSpace;

    #[test]
    fn late_writes_cannot_replace_the_latest_answer() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = engine
            .open_space(OpenSpace {
                directory: "/project".into(),
                name: "dev".into(),
            })
            .expect("space");
        let (run, old) = engine
            .prompt(space.id, Prompt::new("test", "Check login"))
            .expect("task admitted");
        let original = old.expect("first job");
        engine
            .progress(run.id, original.attempt, Progress::Text("early".into()))
            .expect("early text");
        let (_, next) = engine
            .control(
                space.id,
                run.id,
                Command::Steer(Steer::new("No API changes")),
            )
            .expect("replace");
        let next = next.expect("second job");
        for update in [
            Progress::Text("late".into()),
            Progress::Completed(None),
            Progress::Failed("late error"),
        ] {
            assert!(matches!(
                engine.progress(run.id, original.attempt, update),
                Err(Fault::Conflict(_))
            ));
        }
        let archived: String = engine
            .db
            .query_row(
                "SELECT reply FROM past_attempts WHERE id=?1",
                [original.attempt.to_string()],
                |r| r.get(0),
            )
            .expect("prior attempt");
        assert_eq!(
            serde_json::from_str::<Message>(&archived)
                .expect("archived text")
                .text,
            "early"
        );
        engine
            .progress(run.id, next.attempt, Progress::Text("current".into()))
            .expect("current partial");
        let latest = engine
            .get(Some(run.id))
            .expect("lookup")
            .expect("task exists");
        assert_eq!(latest.chat.expect("reply").answer(), "current");
    }
}
