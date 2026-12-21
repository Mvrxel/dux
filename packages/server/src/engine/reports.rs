//! Holds what a coordinator wants the user to know until the responder has said it.
//!
//! A coordinator never writes to the chat. It files a report, and the server starts a responder
//! run that words the message. If that run ends without an answer, the report is published as
//! filed, so a question or failure always reaches the user.

use super::{Engine, Fault, Result, code::Scope, events, parse_uuid, tasks, topics};
use dux_protocol::{Message, Notification, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// Caps the reports of one task that wait for the responder.
const MAX_PENDING: i64 = 8;

/// A task whose reports are ready to be announced.
pub(super) struct Pending {
    pub task: i64,
    pub space: i64,
    pub goal: String,
    pub model: String,
}

/// Queues a report for the responder. A task without a model has no responder, so its text is
/// published as written and returned.
pub(super) fn file(
    db: &Connection,
    task: i64,
    run: RunId,
    kind: &str,
    parts: Vec<String>,
) -> Result<Vec<Message>> {
    let (space, origin, model): (i64, String, String) = db.query_row(
        "SELECT space,origin,model FROM tasks WHERE id=?1",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if model.is_empty() {
        return tasks::publish(db, space, run, parse_uuid(&origin)?, parts);
    }
    let text: String = parts.join("\n").chars().take(512).collect();
    db.execute(
        "INSERT INTO reports(task,kind,parts) VALUES(?1,?2,?3)",
        params![task, kind, serde_json::to_string(&parts)?],
    )?;
    events::emit(
        db,
        task,
        "task.reported",
        "coordinator",
        Some(run),
        json!({"kind":kind,"text":text}),
    )?;
    Ok(vec![])
}

/// Tells the user that a task stopped and needs them, using the run that asked for the work.
/// In a personal Space the stopped turn speaks for itself unless helpers were involved.
pub(super) fn stopped(db: &Connection, task: i64, text: &str) -> Result<()> {
    let run = db
        .query_row(
            "SELECT p.run FROM tasks t JOIN parts p ON p.id=t.origin JOIN spaces s ON s.id=t.space
             WHERE t.id=?1 AND (s.directory IS NOT NULL
                OR EXISTS(SELECT 1 FROM members WHERE task=t.id AND role='worker'))",
            [task],
            |r| Ok(RunId(r.get(0)?)),
        )
        .optional()?;
    let Some(run) = run else {
        return Ok(());
    };
    file(db, task, run, "blocked", vec![text.into()])?;
    Ok(())
}

/// Finds the oldest unannounced report. One announcement runs per space, which keeps the order.
pub(super) fn next(db: &Connection) -> Result<Option<Pending>> {
    Ok(db
        .query_row(
            "SELECT t.id,t.space,t.goal,t.model FROM reports r JOIN tasks t ON t.id=r.task
             WHERE r.sent=0 AND r.run IS NULL AND NOT EXISTS(
                SELECT 1 FROM reports b JOIN tasks u ON u.id=b.task
                WHERE b.sent=0 AND b.run IS NOT NULL AND u.space=t.space)
             ORDER BY r.id LIMIT 1",
            [],
            |r| {
                Ok(Pending {
                    task: r.get(0)?,
                    space: r.get(1)?,
                    goal: r.get(2)?,
                    model: r.get(3)?,
                })
            },
        )
        .optional()?)
}

/// Binds every waiting report of a task to the responder run that will announce them.
pub(super) fn claim(db: &Connection, task: i64, run: RunId) -> Result<()> {
    if db.execute(
        "UPDATE reports SET run=?2 WHERE task=?1 AND run IS NULL AND sent=0",
        params![task, run.0],
    )? == 0
    {
        return Err(Fault::Conflict("Report already announced"));
    }
    Ok(())
}

fn task(db: &Connection, run: RunId) -> Result<Option<i64>> {
    Ok(db
        .query_row("SELECT task FROM reports WHERE run=?1", [run.0], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(super) fn announces(db: &Connection, run: RunId) -> Result<bool> {
    Ok(task(db, run)?.is_some())
}

fn claimed(db: &Connection, run: RunId) -> Result<Vec<(String, Vec<String>)>> {
    db.prepare("SELECT kind,parts FROM reports WHERE run=?1 AND sent=0 ORDER BY id")?
        .query_map([run.0], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (kind, parts) = row?;
            Ok((kind, serde_json::from_str(&parts)?))
        })
        .collect()
}

/// Builds the evidence a responder needs to word the reports it claimed.
pub(super) fn board(db: &Connection, run: RunId) -> Result<Option<Value>> {
    let Some(id) = task(db, run)? else {
        return Ok(None);
    };
    let goal: String = db.query_row("SELECT goal FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
    let reports = claimed(db, run)?
        .into_iter()
        .map(|(kind, text)| json!({"kind":kind,"text":text}))
        .collect::<Vec<_>>();
    Ok(Some(json!({"goal":goal,"reports":reports})))
}

/// Returns the user message that asked for the announced work.
pub(super) fn origin(db: &Connection, run: RunId) -> Result<Message> {
    let id = task(db, run)?.ok_or(Fault::Missing)?;
    let message: String = db.query_row(
        "SELECT p.message FROM tasks t JOIN parts p ON p.id=t.origin WHERE t.id=?1",
        [id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&message)?)
}

/// Publishes the finished announcement, or the reports as filed when the run gave no answer.
pub(super) fn settle(db: &Connection, run: &Run) -> Result<()> {
    let reports = claimed(db, run.id)?;
    if reports.is_empty() {
        return Ok(());
    }
    let id = task(db, run.id)?.ok_or(Fault::Missing)?;
    let (space, origin): (i64, String) =
        db.query_row("SELECT space,origin FROM tasks WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let answer = run.chat.as_ref().map_or("", |c| c.answer());
    let texts = if run.status == Status::Completed && !answer.trim().is_empty() {
        vec![answer.to_owned()]
    } else {
        reports.into_iter().flat_map(|(_, parts)| parts).collect()
    };
    tasks::publish(db, space, run.id, parse_uuid(&origin)?, texts)?;
    db.execute("UPDATE reports SET sent=1 WHERE run=?1", [run.id.0])?;
    Ok(())
}

impl Engine {
    /// Files a progress report while the coordinator keeps working.
    pub(crate) fn report_progress(&mut self, scope: Scope, text: Value) -> Result<()> {
        self.active(scope)?;
        let tx = self.db.transaction()?;
        let id = tasks::owner(&tx, scope.run)?;
        let task = tasks::view(&tx, scope.space, id, false)?;
        if matches!(task.notify, Notification::Never | Notification::OnFailure) {
            return Err(Fault::Conflict("This task does not report progress"));
        }
        let waiting: i64 = tx.query_row(
            "SELECT count(*) FROM reports WHERE task=?1 AND run IS NULL AND sent=0",
            [id],
            |r| r.get(0),
        )?;
        if waiting >= MAX_PENDING {
            return Err(Fault::Busy);
        }
        file(&tx, id, scope.run, "progress", tasks::parts(text)?)?;
        tx.commit()?;
        Ok(())
    }

    /// Passes the user's words to a task's coordinator without stopping its current turn.
    pub(crate) fn tell(&mut self, scope: Scope, id: i64, note: &str) -> Result<()> {
        let run = self.active(scope)?;
        super::validate_task(note)?;
        if run.workflow != dux_protocol::workflow::CHAT
            || tasks::membership(&self.db, scope.run)?.is_some()
        {
            return Err(Fault::Conflict("Only a Space message can address a task"));
        }
        let said = run
            .chat
            .iter()
            .flat_map(|c| &c.messages)
            .filter(|m| m.role == dux_protocol::Role::User)
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let tx = self.db.transaction()?;
        let task = tasks::view(&tx, scope.space, id, false)?;
        if task.state.terminal() {
            return Err(Fault::Conflict("Task finished. Create a new one"));
        }
        tasks::ensure_steerable(&tx, id)?;
        let key = uuid::Uuid::new_v4();
        let text = format!("{note}\nThe user wrote: {said}");
        if tx.execute(
            "INSERT INTO inbox(id,task,sender,target,text) SELECT ?1,?2,?3,0,?4
             WHERE (SELECT count(*) FROM inbox WHERE task=?2)<128",
            params![key.to_string(), id, scope.run.0, text],
        )? == 0
        {
            return Err(Fault::Busy);
        }
        if task.state != dux_protocol::TaskState::Active {
            tasks::wake(&tx, id)?;
        }
        topics::link(&tx, id, scope.run)?;
        events::emit(
            &tx,
            id,
            "task.told",
            "user",
            Some(scope.run),
            json!({"id":key,"text":text}),
        )?;
        tx.commit()?;
        Ok(())
    }
}
