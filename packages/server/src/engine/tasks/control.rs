//! Creates tasks and applies user or coordinator control: cancel, resume and steer.

use super::view;
use crate::engine::{
    Engine, Fault, Result, chat, code, events, live,
    receipts::{prior, receipt},
    reports, save, spaces, topics, validate_task,
};
use dux_protocol::{ActivityKind, Notification, Run, RunId, Status, Task, TaskControl, TaskState};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    goal: String,
    #[serde(default)]
    notify: Notification,
}

pub(in crate::engine) fn insert(
    db: &Connection,
    space: i64,
    origin: Uuid,
    goal: &str,
    model: &str,
    notify: Notification,
    run: Option<RunId>,
) -> Result<i64> {
    validate_task(goal)?;
    if db.execute(
        "INSERT INTO tasks(space,origin,goal,model,notify,owner,direct)
                 SELECT ?1,?2,?3,?4,json_extract(?5,'$'),?6,?6 IS NULL WHERE
                 (SELECT COUNT(*) FROM tasks WHERE space=?1 AND state IN
                 ('active','waiting','blocked'))<64",
        params![
            space,
            origin.to_string(),
            goal,
            model,
            serde_json::to_string(&notify)?,
            run.map(|r| r.0)
        ],
    )? == 0
    {
        return Err(Fault::Busy);
    }
    let task = db.last_insert_rowid();
    db.execute(
        "INSERT INTO topics(space,title,brief) VALUES(?1,?2,?2)",
        params![space, goal],
    )?;
    let topic = db.last_insert_rowid();
    db.execute(
        "INSERT INTO links VALUES(?1,?2,?3)",
        params![topic, origin.to_string(), task],
    )?;
    if let Some(run) = run {
        db.execute(
            "INSERT INTO members(run,task,role) VALUES(?1,?2,'owner')",
            params![run.0, task],
        )?;
    }
    events::emit(
        db,
        task,
        "task.created",
        "server",
        run,
        json!({"goal":goal}),
    )?;
    Ok(task)
}

impl Engine {
    pub(crate) fn create_task(&mut self, scope: code::Scope, input: Create) -> Result<Task> {
        let mut run = self.active(scope)?;
        if reports::announces(&self.db, run.id)? {
            return Err(Fault::Conflict("Only the user can start work"));
        }
        if let Some(task) = self.current(scope)? {
            if task.coordinator == Some(run.id)
                && task.goal == input.goal
                && task.notify == input.notify
            {
                return Ok(task);
            }
            return Err(Fault::Conflict("This run already belongs to a task"));
        }
        if run.workflow == dux_protocol::workflow::CHAT {
            return self.delegate_task(&run, scope.space, &input);
        }
        let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
        if let Some(last) = chat.messages.last_mut() {
            last.text.clear();
        }
        let tx = self.db.transaction()?;
        save(&tx, &run)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM code_runs WHERE parent=?1)",
            [scope.run.0],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict("Create the task before delegating"));
        }
        let chat = run.chat.ok_or(Fault::Missing)?;
        let message = chat.messages.first().ok_or(Fault::Missing)?;
        tx.query_row(
            "SELECT 1 FROM code_runs WHERE run_id=?1 AND parent IS NULL AND
             schedule_id IS NULL AND NOT EXISTS(SELECT 1 FROM deliveries WHERE
             run=?1)",
            [scope.run.0],
            |_| Ok(()),
        )
        .optional()?
        .ok_or(Fault::Conflict("Only an interactive run can create a task"))?;
        topics::part(&tx, scope.space, message, message.id)?;
        let id = insert(
            &tx,
            scope.space,
            message.id,
            &input.goal,
            &chat.model,
            input.notify,
            Some(run.id),
        )?;
        let task = view(&tx, scope.space, id, true)?;
        tx.commit()?;
        Ok(task)
    }

    /// Creates a task for a separate coordinator, so the responder stays free to answer.
    /// Repeating the goal for the same message returns the task it already started.
    fn delegate_task(&mut self, run: &Run, space: i64, input: &Create) -> Result<Task> {
        let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
        let origin = chat.messages.first().ok_or(Fault::Missing)?.id;
        let tx = self.db.transaction()?;
        let prior = tx
            .query_row(
                "SELECT id FROM tasks WHERE space=?1 AND origin=?2 AND goal=?3",
                params![space, origin.to_string(), input.goal],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = prior {
            return view(&tx, space, id, true);
        }
        let id = insert(
            &tx,
            space,
            origin,
            &input.goal,
            &chat.model,
            input.notify,
            None,
        )?;
        wake(&tx, id)?;
        let task = view(&tx, space, id, true)?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn task_control(
        &mut self,
        space: i64,
        id: i64,
        action: &str,
        command: TaskControl,
    ) -> Result<Task> {
        let intent = serde_json::to_string(&(space, id, action, &command))?;
        let tx = self.db.transaction()?;
        if action == "steer" && spaces::project(&tx, space)?.is_none() {
            return Err(Fault::Conflict(
                "Send a message to change what this work should do",
            ));
        }
        let task = view(&tx, space, id, false)?;
        if let Some(previous) = prior(&tx, command.request_id, &intent)? {
            return Ok(previous);
        }
        if task.revision != command.expected_revision || task.state.terminal() {
            return Err(Fault::Conflict("Task changed or finished"));
        }
        if (action == "steer") != command.text.is_some() {
            return Err(Fault::Invalid("Supply text only for steer"));
        }
        if let Some(text) = &command.text {
            validate_task(text)?
        }
        let stopped = match action {
            "cancel" => cancel(&tx, id)?,
            "resume" | "steer" => redirect(&tx, &task, action, &command)?,
            _ => return Err(Fault::Missing),
        };
        let result = view(&tx, space, id, true)?;
        receipt(&tx, command.request_id, &intent, &result)?;
        tx.commit()?;
        for run in stopped {
            self.approvals.remove(&run);
            if let Some(handle) = self.streams.remove(&run) {
                handle.abort()
            }
        }
        Ok(result)
    }
}

/// Stops every live member and delivery run, then finishes the task as cancelled.
pub(in crate::engine) fn cancel(db: &Connection, id: i64) -> Result<Vec<RunId>> {
    let mut stopped = Vec::new();
    let runs = db
        .prepare(
            "SELECT run FROM members JOIN runs ON runs.id=run WHERE
                 members.task=?1 AND state IN
                 ('generating','awaiting_approval','queued') UNION SELECT d.run
                 FROM deliveries d JOIN task_events e ON d.event=e.id JOIN runs r
                 ON d.run=r.id WHERE e.task=?1 AND r.state IN
                 ('generating','awaiting_approval')",
        )?
        .query_map([id], |r| Ok(RunId(r.get(0)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for run in runs {
        stop(db, run)?;
        stopped.push(run)
    }
    db.execute(
        "UPDATE steps SET state='cancelled' WHERE task=?1 AND state IN
                 ('pending','running')",
        [id],
    )?;
    db.execute(
        "UPDATE deliveries SET followup=NULL WHERE run IS NULL AND event
                 IN (SELECT id FROM task_events WHERE task=?1)",
        [id],
    )?;
    db.execute(
        "UPDATE inbox SET answer='Cancelled',delivered=1 WHERE task=?1 AND
                 answer IS NULL",
        [id],
    )?;
    terminal(db, id, "cancelled", "Cancelled by user")?;
    Ok(stopped)
}

/// Hands an instruction to a working coordinator. Otherwise stops it and wakes the task for a
/// new turn, which continues from the saved steps.
fn redirect(
    db: &Connection,
    task: &Task,
    action: &str,
    command: &TaskControl,
) -> Result<Vec<RunId>> {
    let id = task.id;
    let mut stopped = Vec::new();
    if action == "resume" && task.state != TaskState::Blocked {
        return Err(Fault::Conflict("Resume a blocked task"));
    }
    ensure_steerable(db, id)?;
    if let Some(text) = &command.text
        && let Some(owner) = task.coordinator
        && chat::instruct(db, owner, text)?
    {
        db.execute("UPDATE tasks SET revision=revision+1 WHERE id=?1", [id])?;
        events::emit(db, id, "task.steered", "user", None, json!({"text":text}))?;
        return Ok(stopped);
    }
    if let Some(owner) = task.coordinator
        && stop(db, owner)?
    {
        stopped.push(owner)
    }
    wake(db, id)?;
    events::emit(
        db,
        id,
        if action == "steer" {
            "task.steered"
        } else {
            "task.resumed"
        },
        "user",
        None,
        json!({"text":command.text}),
    )?;
    Ok(stopped)
}

/// Schedules one coordinator turn, whatever the task was waiting for.
pub(in crate::engine) fn wake(db: &Connection, id: i64) -> Result<()> {
    db.execute(
        "UPDATE tasks SET
                 state='waiting',direct=0,revision=revision+1,wake=1,turns=max(1,turns),waiting=NULL
                 WHERE id=?1",
        [id],
    )?;
    Ok(())
}

/// Rejects instructions for work that no coordinator turn could act on.
pub(in crate::engine) fn ensure_steerable(db: &Connection, id: i64) -> Result<()> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM members m JOIN runs r ON r.id=m.run
                 WHERE m.task=?1 AND m.role='worker' AND r.state='interrupted')",
        [id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Fault::Conflict(
            "Resolve the interrupted worker before resuming the task",
        ));
    }
    let model: String = db.query_row("SELECT model FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
    if model.is_empty() {
        return Err(Fault::Conflict(
            "This script workflow has no coordinator model",
        ));
    }
    Ok(())
}

fn stop(db: &Connection, id: RunId) -> Result<bool> {
    let data: String = db.query_row("SELECT snapshot FROM runs WHERE id=?1", [id.0], |r| {
        r.get(0)
    })?;
    let mut run: Run = serde_json::from_str(&data)?;
    if !matches!(
        run.status,
        Status::Generating | Status::AwaitingApproval { .. } | Status::Queued
    ) {
        return Ok(false);
    }
    code::abandon(db, run.chat.as_ref().ok_or(Fault::Missing)?.attempt_id)?;
    db.execute(
        "UPDATE proposals SET state='revoked' WHERE run=?1 AND progress='waiting' AND state IN ('pending','approved')",
        [id.0],
    )?;
    live::remove(db, id)?;
    run.status = Status::Cancelled;
    run.draft.clear();
    save(db, &run)?;
    spaces::record(
        db,
        &run,
        ActivityKind::Cancelled,
        "You",
        "Stopped by task control",
        None,
    )?;
    db.execute(
        "UPDATE members SET outcome='cancelled' WHERE run=?1",
        [id.0],
    )?;
    Ok(true)
}

pub(in crate::engine) fn terminal(
    db: &Connection,
    id: i64,
    state: &str,
    summary: &str,
) -> Result<()> {
    db.execute(
        "UPDATE tasks SET state=?2,summary=?3,revision=revision+1,wake=0
                 WHERE id=?1",
        params![id, state, summary],
    )?;
    db.execute(
        "UPDATE topics SET brief=?2 WHERE id IN (SELECT topic FROM links
                 WHERE task=?1) AND brief=(SELECT goal FROM tasks WHERE id=?1)",
        params![id, summary],
    )?;
    events::emit(
        db,
        id,
        &format!("task.{state}"),
        "server",
        None,
        json!({"summary":summary}),
    )?;
    db.execute("DELETE FROM hooks WHERE task=?1", [id])?;
    db.execute("DELETE FROM triggers WHERE task=?1", [id])?;
    Ok(())
}
