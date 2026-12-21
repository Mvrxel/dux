//! Admits a prompt as a new run, or releases a queued run, and returns its generation job.

use super::{Generation, history::generation, restart};
use crate::engine::{
    Engine, Fault, Result, code, events, live, save, spaces, tasks, topics, validate_task,
    workflows::{self, Link},
};
use dux_protocol::{ActivityKind, Chat, Message, Prompt, Role, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

/// Caps prompts in one space that wait for a busy delivery target.
const MAX_DEFERRED: i64 = 64;

impl Engine {
    pub(crate) fn folder(&self, space: i64) -> Result<std::path::PathBuf> {
        spaces::folder(&self.db, space)?
            .map(Into::into)
            .ok_or(Fault::Conflict("Choose a folder for this space first"))
    }

    pub(crate) fn current_folder(&self, space: i64) -> Result<Option<std::path::PathBuf>> {
        Ok(spaces::folder(&self.db, space)?.map(Into::into))
    }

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
        let project = spaces::project(&self.db, space)?;
        if origin.is_none() && project.is_none() {
            return Err(Fault::Conflict("Send a turn to this conversation"));
        }
        validate_prompt(&input, origin.is_some(), script.is_some())?;
        let key = input.request_id.to_string();
        let request = serde_json::to_string(&input)?;
        if let Some(run) = replay(&self.db, space, &input, &key, &request, script)? {
            return Ok((run, None));
        }
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_commands WHERE request_id=?1 UNION ALL SELECT 1 FROM receipts WHERE id=?1)",
            [&key],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict("Request ID already used for a command"));
        }
        let background = origin
            .as_ref()
            .is_some_and(|o| o.schedule.is_some() || o.parent.is_some() || o.link.is_some());
        if self.at_capacity() || (background && self.automation_full()?) {
            return Err(Fault::Busy);
        }
        let workflow = if script.is_some() {
            dux_protocol::workflow::SCRIPT
        } else if origin.is_some() {
            dux_protocol::workflow::AGENT
        } else {
            dux_protocol::workflow::CHAT
        };
        let tx = self.db.transaction()?;
        topics::validate(&tx, space, &input)?;
        let deferred = deferral(&tx, space, &input, defer)?;
        let id = RunId(tx.query_row("SELECT COALESCE(MAX(id),0)+1 FROM runs", [], |r| r.get(0))?);
        let run = new_run(id, input, workflow, deferred.is_some());
        insert(&tx, space, &run, &key, origin.as_ref(), &request, deferred)?;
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

    /// Starts a queued run: a worker whose question was answered, a deferred prompt or work that
    /// continues after a restart.
    pub(in crate::engine) fn release(&mut self, space: i64, id: RunId) -> Result<Generation> {
        if restart::waiting(&self.db, id)? {
            return self.restart(space, id);
        }
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let tx = self.db.transaction()?;
        run.status = Status::Generating;
        save(&tx, &run)?;
        if let Some(task) = tasks::membership(&tx, id)?
            && (spaces::project(&tx, space)?.is_some() || tasks::is_worker(&tx, id)?)
        {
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
            save(&tx, &run)?;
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
            live::start(&tx, space, &run)?;
        }
        let job = generation(&tx, space, &run)?;
        tx.commit()?;
        Ok(job)
    }
}

/// Checks the prompt text, skill names and model slug before any storage access.
fn validate_prompt(input: &Prompt, delegated: bool, scripted: bool) -> Result<()> {
    if delegated && !scripted {
        let turn = dux_protocol::Turn::new(input.text.as_str());
        if !turn.valid() {
            return Err(Fault::Invalid("Describe the work in up to 16 KiB"));
        }
    } else {
        validate_task(&input.text)?;
    }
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
    if (input.model == "external:codex" && !delegated)
        || (input.model.is_empty() && !scripted)
        || input.model.len() > 128
        || !input
            .model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_:./".contains(&c))
    {
        return Err(Fault::Invalid("Supply a model slug from /models"));
    }
    Ok(())
}

/// Returns the run an earlier identical prompt admitted, or rejects a reused request ID.
fn replay(
    db: &Connection,
    space: i64,
    input: &Prompt,
    key: &str,
    request: &str,
    script: Option<&dux_protocol::Execute>,
) -> Result<Option<Run>> {
    let prior: Option<String> = db
        .query_row(
            "SELECT snapshot FROM runs WHERE request_id=?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json) = prior else {
        return Ok(None);
    };
    let run: Run = serde_json::from_str(&json)?;
    let previous: Option<String> = db
        .query_row(
            "SELECT request FROM anchors WHERE run=?1",
            [run.id.0],
            |r| r.get(0),
        )
        .optional()?;
    if previous.is_some_and(|p| p != request)
        || code::program(db, run.id)?.as_ref() != script
        || spaces::owner(db, run.id)? != Some(space)
        || run.task != title(&input.text)
        || !run
            .chat
            .as_ref()
            .is_some_and(|c| c.model == input.model && c.skills == input.skills)
    {
        return Err(Fault::Conflict(
            "Request ID already used for a different message",
        ));
    }
    Ok(Some(run))
}

/// Returns the target run a delivery waits for when `defer` allows queueing behind it.
fn deferral(db: &Connection, space: i64, input: &Prompt, defer: bool) -> Result<Option<i64>> {
    let Some(d) = &input.delivery else {
        return Ok(None);
    };
    let target = db
        .query_row(
            "SELECT state FROM runs JOIN space_runs ON run_id=id WHERE
                 space_id=?1 AND id=?2 AND snapshot->>'$.chat.attempt_id'=?3",
            params![space, d.target_run_id.0, d.expected_attempt_id.to_string()],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or(Fault::Conflict("Delivery target changed"))?;
    let deferred = (defer && matches!(target.as_str(), "generating" | "awaiting_approval"))
        .then_some(d.target_run_id.0);
    if deferred.is_some()
        && db.query_row(
            "SELECT count(*) FROM anchors JOIN space_runs ON run_id=run WHERE
                 space_id=?1 AND deferred IS NOT NULL",
            [space],
            |r| r.get::<_, i64>(0),
        )? >= MAX_DEFERRED
    {
        return Err(Fault::Busy);
    }
    Ok(deferred)
}

/// The first line names a run in lists. The message keeps the full text.
fn title(text: &str) -> String {
    let first = text.trim().lines().next().unwrap_or_default();
    let mut line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    line.truncate(line.floor_char_boundary(512));
    line
}

pub(super) fn new_run(id: RunId, input: Prompt, workflow: &str, queued: bool) -> Run {
    let scripted = workflow == dux_protocol::workflow::SCRIPT;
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
    Run {
        id,
        workflow: workflow.into(),
        task: title(&input.text),
        draft: String::new(),
        status: if queued {
            Status::Queued
        } else {
            Status::Generating
        },
        history: vec![
            "Task accepted".into(),
            if scripted {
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
    }
}

/// Stores a new run and links it to its origin: a task or script, or the space timeline.
pub(super) fn insert(
    db: &Connection,
    space: i64,
    run: &Run,
    key: &str,
    origin: Option<&code::Admission>,
    request: &str,
    deferred: Option<i64>,
) -> Result<()> {
    db.execute(
        "INSERT INTO runs(id,request_id,snapshot,active) VALUES(?1,?2,?3,0)",
        params![run.id.0, key, serde_json::to_string(run)?],
    )?;
    db.execute(
        "INSERT INTO space_runs(run_id,space_id) VALUES(?1,?2)",
        params![run.id.0, space],
    )?;
    let within = match origin {
        None => None,
        Some(origin) => match (&origin.link, origin.parent) {
            (_, Some(parent)) => Some(parent),
            (Some(Link::Owner(task) | Link::Step(task, _)), _) => Some(tasks::asked_by(db, *task)?),
            (Some(Link::Followup(delivery)), _) => {
                let task = db.query_row(
                    "SELECT task FROM deliveries d JOIN task_events e ON d.event=e.id WHERE d.rowid=?1",
                    [delivery],
                    |r| r.get(0),
                )?;
                Some(tasks::asked_by(db, task)?)
            }
            _ => None,
        },
    };
    spaces::pin_folder(db, space, run.id, within)?;
    if let Some(origin) = origin {
        code::install(db, run, origin)?;
        workflows::attach(db, run, origin)?;
        return Ok(());
    }
    db.execute(
        "INSERT INTO anchors VALUES(?1,?2,?3)",
        params![run.id.0, request, deferred],
    )?;
    let first = run
        .chat
        .as_ref()
        .and_then(|c| c.messages.first())
        .ok_or(Fault::Missing)?;
    topics::part(db, space, first, first.id)?;
    if run.status == Status::Generating {
        live::start(db, space, run)?;
    }
    Ok(())
}
