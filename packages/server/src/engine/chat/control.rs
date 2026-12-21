//! Applies steer, cancel and resume to a response, archiving the attempt it replaces.

use super::{Command, Generation, history::generation};
use crate::engine::{
    Engine, Fault, Result, code, events, live, reports, save, spaces, tasks, topics,
};
use dux_protocol::{ActivityKind, Message, Role, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

const MAX_ATTEMPTS: i64 = 32;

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
        if matches!(command, Command::Steer(_))
            && spaces::project(&self.db, space)?.is_none()
            && !tasks::is_worker(&self.db, id)?
        {
            return Err(Fault::Conflict(
                "Use a new turn or a versioned task control",
            ));
        }
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let key = command.request_id().to_string();
        let data = serde_json::to_string(&command)?;
        if replayed(&self.db, id, &key, &data)? {
            return Ok((run, None));
        }
        if reports::announces(&self.db, id)? {
            return Err(Fault::Conflict("This run only delivers a report"));
        }
        if run.chat.is_none() {
            if let Command::Steer(input) = command {
                return Ok((self.steer_offline(run, input)?, None));
            }
            return Err(Fault::Conflict("Select a model response first"));
        }
        ensure_unused(&self.db, &key)?;
        guard_task(&self.db, space, id, &command)?;
        check(&run, &command, self.at_capacity())?;
        let attempt = run.chat.as_ref().ok_or(Fault::Missing)?.attempt_id;
        let waiting = matches!(run.status, Status::AwaitingApproval { .. });
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO chat_commands (request_id,run_id,command) VALUES(?1,?2,?3)",
            params![key, id.0, data],
        )?;
        code::abandon(&tx, attempt)?;
        tx.execute("UPDATE proposals SET state='revoked' WHERE run=?1 AND progress='waiting' AND state IN ('pending','approved')",[id.0])?;
        tx.execute(
            "UPDATE proposals SET progress='uncertain' WHERE run=?1 AND progress='running'",
            [id.0],
        )?;
        run.draft.clear();
        if waiting {
            run.status = Status::Generating;
        }
        let update = task_update(&command);
        let next = if matches!(command, Command::Cancel(_)) {
            cancel(&tx, &mut run)?;
            None
        } else {
            replace(&tx, &mut run, command)?;
            Some(generation(&tx, space, &run)?)
        };
        save(&tx, &run)?;
        let stopped = record_task(&tx, &run, update, actor)?;
        if run.workflow == dux_protocol::workflow::CHAT {
            refresh_live(&tx, space, &run, next.is_some())?;
        }
        tx.commit()?;
        self.approvals.remove(&id);
        for helper in stopped {
            self.approvals.remove(&helper);
            if let Some(stream) = self.streams.remove(&helper) {
                stream.abort();
            }
        }
        if run.status == Status::Cancelled
            && let Some(old) = self.streams.remove(&run.id)
        {
            old.abort();
        }
        Ok((run, next))
    }
}

/// Reports whether this exact command already ran, or rejects a reused request ID.
fn replayed(db: &Connection, id: RunId, key: &str, data: &str) -> Result<bool> {
    let prior: Option<(i64, String)> = db
        .query_row(
            "SELECT run_id,command FROM chat_commands WHERE request_id=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((target, original)) = prior else {
        return Ok(false);
    };
    if target == id.0 && original == data {
        return Ok(true);
    }
    Err(Fault::Conflict(
        "Request ID already used for another command",
    ))
}

fn ensure_unused(db: &Connection, key: &str) -> Result<()> {
    let used: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE request_id=?1
         UNION ALL SELECT 1 FROM activity WHERE request_id=?1 UNION ALL SELECT 1 FROM receipts WHERE id=?1)",
        [key],
        |r| r.get(0),
    )?;
    if used {
        return Err(Fault::Conflict(
            "Request ID already used for another operation",
        ));
    }
    Ok(())
}

/// Leaves finished tasks and coordinator resumes to task controls.
fn guard_task(db: &Connection, space: i64, id: RunId, command: &Command) -> Result<()> {
    if let Some(task) = tasks::membership(db, id)? {
        let view = tasks::view(db, space, task, false)?;
        // The turn that opened a task can restart it. Later coordinator runs belong to the task.
        if spaces::project(db, space)?.is_none()
            && view.coordinator == Some(id)
            && tasks::first_owner(db, task)? == Some(id)
        {
            return Ok(());
        }
        if view.state.terminal()
            || (matches!(command, Command::Resume(_)) && view.coordinator == Some(id))
        {
            return Err(Fault::Conflict(
                "Use task controls to resume the coordinator",
            ));
        }
    }
    Ok(())
}

/// Checks that the command fits the run's workflow, state and current attempt.
fn check(run: &Run, command: &Command, busy: bool) -> Result<()> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let waiting = matches!(run.status, Status::AwaitingApproval { .. });
    if run.workflow == dux_protocol::workflow::SCRIPT && !matches!(command, Command::Cancel(_)) {
        return Err(Fault::Conflict("Run the script again with new input"));
    }
    match command {
        Command::Steer(input) => {
            crate::engine::validate_task(&input.text)?;
            if run.status != Status::Generating && !waiting {
                return Err(Fault::Conflict("This task is no longer generating"));
            }
        }
        Command::Cancel(input) | Command::Resume(input) if input.attempt_id != chat.attempt_id => {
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
        Command::Resume(_) if busy => return Err(Fault::Busy),
        _ => (),
    }
    Ok(())
}

/// Names the task event a steer or resume records; a cancel records the run's finish instead.
fn task_update(command: &Command) -> Option<(&'static str, Value)> {
    match command {
        Command::Steer(s) => Some(("run.steered", json!({"text":s.text}))),
        Command::Resume(_) => Some(("run.resumed", json!({}))),
        Command::Cancel(_) => None,
    }
}

fn cancel(db: &Connection, run: &mut Run) -> Result<()> {
    run.status = Status::Cancelled;
    db.execute("UPDATE anchors SET deferred=NULL WHERE run=?1", [run.id.0])?;
    run.history.push("Response cancelled".into());
    spaces::record(
        db,
        run,
        ActivityKind::Cancelled,
        "You",
        "Response cancelled",
        None,
    )
}

/// Records the control on the run's task, reopening its step when a worker resumes.
/// Stopping the turn that opened a task also stops its helpers and returns their runs.
fn record_task(
    db: &Connection,
    run: &Run,
    update: Option<(&'static str, Value)>,
    actor: Option<code::Scope>,
) -> Result<Vec<RunId>> {
    let id = run.id;
    let mut stopped = Vec::new();
    let Some(task) = tasks::membership(db, id)? else {
        return Ok(stopped);
    };
    if db
        .prepare("SELECT 1 FROM turns WHERE run=?1")?
        .exists([id.0])?
    {
        if run.status == Status::Cancelled {
            stopped = tasks::cancel(db, task)?;
        } else {
            db.execute(
                "UPDATE tasks SET state='active',summary=NULL,wake=0 WHERE id=?1",
                [task],
            )?;
        }
    }
    let Some((kind, data)) = update else {
        events::finished(db, run)?;
        return Ok(stopped);
    };
    db.execute("UPDATE members SET outcome=NULL WHERE run=?1", [id.0])?;
    if kind == "run.resumed" {
        db.execute(
            "UPDATE steps SET state='running',output=NULL WHERE run=?1",
            [id.0],
        )?;
        db.execute(
            "UPDATE tasks SET state='waiting',summary=NULL WHERE id=?1 AND
                 direct=1 AND state='blocked'",
            [task],
        )?;
    }
    db.execute("UPDATE tasks SET revision=revision+1 WHERE id=?1", [task])?;
    let (source, data) = if let Some(scope) = actor {
        let source = if db.query_row(
            "SELECT owner IS ?1 FROM tasks WHERE id=?2",
            params![scope.run.0, task],
            |r| r.get::<_, bool>(0),
        )? {
            "coordinator"
        } else {
            "worker"
        };
        (source, json!({"by":scope.run,"text":data.get("text")}))
    } else {
        ("user", data)
    };
    events::emit(db, task, kind, source, Some(id), data)?;
    Ok(stopped)
}

/// Republishes the user messages and restarts the live preview for a new attempt.
fn refresh_live(db: &Connection, space: i64, run: &Run, restarted: bool) -> Result<()> {
    live::remove(db, run.id)?;
    for m in &run.chat.as_ref().ok_or(Fault::Missing)?.messages {
        if m.role == Role::User {
            topics::part(db, space, m, m.id)?
        }
    }
    if restarted {
        live::start(db, space, run)?;
    }
    Ok(())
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
