use super::{Engine, Fault, Result, code, events, spaces, tasks, topics, workflows};
use dux_protocol::{
    ActivityKind, Chat, Control, Message, Prompt, Role, Run, RunId, Status, Steer, Usage,
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

pub(crate) const MAX_ANSWER: usize = dux_protocol::live::MAX_TEXT;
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
    pub board: serde_json::Value,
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
    Directive(tasks::Directive, Option<Usage>),
    Failed(&'static str),
    Interrupted,
}

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement=db.prepare("SELECT message FROM parts p JOIN runs r ON r.id=p.run WHERE p.space=?1 AND p.run<?2 AND r.state='completed' ORDER BY p.rowid DESC LIMIT 32")?;
    let mut history = Vec::new();
    let mut size = 0;
    for row in statement.query_map(params![space, id.0], |r| r.get::<_, String>(0))? {
        let prior: Message = serde_json::from_str(&row?)?;
        size += prior.text.len();
        if size > 24 * 1024 {
            break;
        }
        history.push(vec![prior]);
    }
    history.reverse();
    Ok(history)
}

fn generation(db: &Connection, space: i64, run: &Run) -> Result<Generation> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let history = if run.workflow == dux_protocol::workflow::CHAT {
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
        board: topics::board(db, space, run)?,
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
        self.admit_inner(space, input, origin, false)
    }
    pub(crate) fn admit_inner(
        &mut self,
        space: i64,
        input: Prompt,
        origin: Option<code::Admission>,
        defer: bool,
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
        let request = serde_json::to_string(&input)?;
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
            let previous: Option<String> = self
                .db
                .query_row(
                    "SELECT request FROM anchors WHERE run=?1",
                    [run.id.0],
                    |r| r.get(0),
                )
                .optional()?;
            if previous.is_some_and(|p| p != request)
                || code::program(&self.db, run.id)?.as_ref() != script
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
        topics::validate(&tx, space, &input)?;
        let deferred = if let Some(d) = &input.delivery {
            let target=tx.query_row("SELECT state FROM runs JOIN space_runs ON run_id=id WHERE space_id=?1 AND id=?2 AND snapshot->>'$.chat.attempt_id'=?3",params![space,d.target_run_id.0,d.expected_attempt_id.to_string()],|r|r.get::<_,String>(0)).optional()?.ok_or(Fault::Conflict("Delivery target changed"))?;
            (defer && matches!(target.as_str(), "generating" | "awaiting_approval"))
                .then_some(d.target_run_id.0)
        } else {
            None
        };
        if deferred.is_some() && tx.query_row("SELECT count(*) FROM anchors JOIN space_runs ON run_id=run WHERE space_id=?1 AND deferred IS NOT NULL",[space],|r|r.get::<_,i64>(0))?>=64{
            return Err(Fault::Busy)
        }
        let id = RunId(tx.query_row("SELECT COALESCE(MAX(id),0)+1 FROM runs", [], |r| r.get(0))?);
        let user = Message {
            id: Uuid::new_v4(),
            run_id: id,
            reply_to: input.reply_to,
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
                dux_protocol::workflow::SCRIPT
            } else if origin.is_some() {
                dux_protocol::workflow::AGENT
            } else {
                dux_protocol::workflow::CHAT
            }
            .into(),
            task: input.text,
            draft: String::new(),
            status: if deferred.is_some() {
                Status::Queued
            } else {
                Status::Generating
            },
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
            workflows::attach(&tx, &run, origin)?;
        } else {
            tx.execute(
                "INSERT INTO anchors VALUES(?1,?2,?3)",
                params![run.id.0, request, deferred],
            )?;
            let first = run
                .chat
                .as_ref()
                .and_then(|c| c.messages.first())
                .ok_or(Fault::Missing)?;
            topics::part(&tx, space, first, first.id)?;
            if deferred.is_none() {
                super::live::start(&tx, space, &run)?;
            }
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
        Ok((run, deferred.is_none().then_some(job)))
    }
    pub(super) fn release(&mut self, space: i64, id: RunId) -> Result<Generation> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let tx = self.db.transaction()?;
        run.status = Status::Generating;
        super::save(&tx, &run)?;
        if let Some(task) = tasks::membership(&tx, id)? {
            let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
            let previous = chat.attempt_id;
            chat.attempt_id = Uuid::new_v4();
            chat.messages.push(Message {
                id: Uuid::new_v4(),
                run_id: id,
                reply_to: chat.messages.last().map(|m| m.id),
                role: Role::Assistant,
                text: String::new(),
            });
            tx.execute("UPDATE members SET question=NULL WHERE run=?1", [id.0])?;
            super::save(&tx, &run)?;
            events::emit(
                &tx,
                task,
                "agent.resumed",
                "server",
                Some(id),
                serde_json::json!({"previous":previous}),
            )?;
        } else {
            tx.execute("UPDATE anchors SET deferred=NULL WHERE run=?1", [id.0])?;
            super::live::start(&tx, space, &run)?;
        }
        let job = generation(&tx, space, &run)?;
        tx.commit()?;
        Ok(job)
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
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1)",
                    [id.0],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Ok(());
                }
                let message = chat.messages.last_mut().ok_or(Fault::Missing)?;
                if message.text.len().saturating_add(text.len()) > MAX_ANSWER {
                    return Err(Fault::Provider("The reply exceeded the local size limit."));
                }
                super::live::append(&tx, id, message.text.len(), &text)?;
                message.text.push_str(&text);
                None
            }
            Progress::Directive(action, usage) => {
                chat.usage = usage;
                tasks::directive(&tx, &mut run, action)?;
                Some((
                    if run.status == Status::Queued {
                        Status::Queued
                    } else {
                        Status::Completed
                    },
                    ActivityKind::Completed,
                    "Decision recorded".to_owned(),
                ))
            }
            Progress::Completed(usage) => {
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1 AND state='active')",
                    [id.0],
                    |r| r.get::<_, bool>(0),
                )? {
                    chat.messages.retain(|m| m.role == Role::User);
                }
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
        super::save(&tx, &run)?;
        if run.status != Status::Generating {
            if run.workflow == dux_protocol::workflow::CHAT
                && run.status == Status::Completed
                && tasks::membership(&tx, id)?.is_none()
            {
                let space = spaces::owner(&tx, id)?.ok_or(Fault::Missing)?;
                for m in &run.chat.as_ref().ok_or(Fault::Missing)?.messages {
                    if !m.text.is_empty() {
                        topics::part(&tx, space, m, m.id)?
                    }
                }
            }
            super::live::remove(&tx, id)?;
            if run.status != Status::Queued {
                events::finished(&tx, &run)?;
            }
        }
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
        self.control_from(space, id, command, None)
    }
    pub(crate) fn control_from(
        &mut self,
        space: i64,
        id: RunId,
        command: Command,
        actor: Option<code::Scope>,
    ) -> Result<(Run, Option<Generation>)> {
        if let Some(scope) = actor {
            self.active(scope)?;
            self.child(scope.run, id)?;
        }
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
        if let Some(task) = tasks::membership(&self.db, id)? {
            let view = tasks::view(&self.db, space, task, false)?;
            if view.state.terminal()
                || (matches!(command, Command::Resume(_)) && view.coordinator == Some(id))
            {
                return Err(Fault::Conflict(
                    "Use task controls to resume the coordinator",
                ));
            }
        }
        let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
        let waiting = matches!(run.status, Status::AwaitingApproval { .. });
        if run.workflow == dux_protocol::workflow::SCRIPT && !matches!(command, Command::Cancel(_))
        {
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
            Command::Cancel(_)
                if run.status != Status::Generating && run.status != Status::Queued && !waiting =>
            {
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
        let update = match &command {
            Command::Steer(s) => Some(("run.steered", serde_json::json!({"text":s.text}))),
            Command::Resume(_) => Some(("run.resumed", serde_json::json!({}))),
            _ => None,
        };
        let next = if matches!(command, Command::Cancel(_)) {
            run.status = Status::Cancelled;
            tx.execute("UPDATE anchors SET deferred=NULL WHERE run=?1", [id.0])?;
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
        super::save(&tx, &run)?;
        if let Some(task) = tasks::membership(&tx, id)? {
            if let Some((kind, data)) = update {
                tx.execute("UPDATE members SET outcome=NULL WHERE run=?1", [id.0])?;
                if kind == "run.resumed" {
                    tx.execute(
                        "UPDATE steps SET state='running',output=NULL WHERE run=?1",
                        [id.0],
                    )?;
                    tx.execute("UPDATE tasks SET state='waiting',summary=NULL WHERE id=?1 AND direct=1 AND state='blocked'",[task])?;
                }
                tx.execute("UPDATE tasks SET revision=revision+1 WHERE id=?1", [task])?;
                let (source, data) = if let Some(scope) = actor {
                    let source = if tx.query_row(
                        "SELECT owner IS ?1 FROM tasks WHERE id=?2",
                        params![scope.run.0, task],
                        |r| r.get::<_, bool>(0),
                    )? {
                        "coordinator"
                    } else {
                        "worker"
                    };
                    (
                        source,
                        serde_json::json!({"by":scope.run,"text":data.get("text")}),
                    )
                } else {
                    ("user", data)
                };
                events::emit(&tx, task, kind, source, Some(id), data)?;
            } else {
                events::finished(&tx, &run)?
            }
        }
        if run.workflow == dux_protocol::workflow::CHAT {
            super::live::remove(&tx, id)?;
            for m in &run.chat.as_ref().ok_or(Fault::Missing)?.messages {
                if m.role == Role::User {
                    topics::part(&tx, space, m, m.id)?
                }
            }
            if next.is_some() {
                super::live::start(&tx, space, &run)?;
            }
        }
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
