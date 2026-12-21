//! Holds what a coordinator wants the user to know until the responder has said it.
//!
//! A coordinator never writes to the chat. It files a report, and the server starts the responder
//! with it, the same agent that answers the user's messages. If that run ends without an answer,
//! the report is published as filed, so a question or failure always reaches the user.

use super::{Engine, Fault, Result, code::Scope, events, parse_uuid, tasks, topics};
use dux_protocol::{Message, Notification, Role, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

/// Caps the reports of one task that wait for the responder.
const MAX_PENDING: i64 = 8;

/// Opens the message that hands a report to the responder. The prompt refers to it.
pub(crate) const HEADING: &str = "Coordinator report (from dux, not the user):";

/// Caps the user's messages about one task that the responder sees with a report.
const MAX_THREAD: usize = 8;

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
pub(super) fn stopped(db: &Connection, task: i64, text: &str) -> Result<()> {
    let run = tasks::asked_by(db, task)?;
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

/// The task whose reports this run passes on.
pub(super) fn task(db: &Connection, run: RunId) -> Result<Option<i64>> {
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

/// What the user said about a task, oldest first: the request and every later note passed on to
/// its coordinator. A side question that only quotes the task is not one of them.
fn thread(db: &Connection, task: i64) -> Result<Vec<Message>> {
    db.prepare(
        "SELECT p.message FROM tasks t JOIN parts p ON p.space=t.space
         WHERE t.id=?1 AND p.message->>'role'='user' AND (p.id=t.origin OR p.run IN (
            SELECT payload->>'$.run_id' FROM task_events WHERE task=t.id AND kind='task.told'))
         ORDER BY p.rowid",
    )?
    .query_map([task], |r| r.get::<_, String>(0))?
    .map(|row| Ok(serde_json::from_str(&row?)?))
    .collect()
}

/// Hands the claimed reports to the responder, with the user's messages they can answer.
pub(super) fn message(db: &Connection, run: RunId) -> Result<Message> {
    let id = task(db, run)?.ok_or(Fault::Missing)?;
    let goal: String = db.query_row("SELECT goal FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
    let reports = claimed(db, run)?
        .into_iter()
        .map(|(kind, text)| json!({"kind":kind,"text":text}))
        .collect::<Vec<_>>();
    let mut said = thread(db, id)?;
    // Work that started by itself answers a message nobody wrote.
    let mut quiet = db.prepare("SELECT 1 FROM quiet WHERE part=?1")?;
    if let Some(first) = said.first()
        && quiet.exists([first.id.to_string()])?
    {
        said.remove(0);
    }
    let recent = said.iter().skip(said.len().saturating_sub(MAX_THREAD));
    let messages = recent
        .map(|m| json!({"id":m.id,"text":m.text.chars().take(512).collect::<String>()}))
        .collect::<Vec<_>>();
    let report = json!({"task":{"id":id,"goal":goal},"messages":messages,"reports":reports});
    Ok(Message {
        id: Uuid::new_v4(),
        run_id: run,
        reply_to: None,
        role: Role::User,
        text: format!("{HEADING} {report}"),
    })
}

/// Publishes the responder's words as an answer to one of the user's messages about the task.
/// Without a known message they answer the latest, so a wrong ID never loses a report.
pub(super) fn reply(
    db: &Connection,
    run: RunId,
    parts: Vec<String>,
    to: Option<Uuid>,
) -> Result<Vec<Message>> {
    let id = task(db, run)?.ok_or(Fault::Missing)?;
    let said = thread(db, id)?;
    let target = said
        .iter()
        .find(|m| Some(m.id) == to)
        .or(said.last())
        .ok_or(Fault::Missing)?
        .id;
    let space = db.query_row("SELECT space FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
    let messages = tasks::publish(db, space, run, target, parts)?;
    topics::link(db, id, run)?;
    db.execute("UPDATE reports SET sent=1 WHERE run=?1", [run.0])?;
    Ok(messages)
}

/// Publishes the finished announcement, or the reports as filed when the run gave no answer.
pub(super) fn settle(db: &Connection, run: &Run) -> Result<()> {
    let reports = claimed(db, run.id)?;
    if reports.is_empty() {
        return Ok(());
    }
    let answer = run.chat.as_ref().map_or("", |c| c.answer());
    let texts = if run.status == Status::Completed && !answer.trim().is_empty() {
        vec![answer.to_owned()]
    } else {
        reports.into_iter().flat_map(|(_, parts)| parts).collect()
    };
    reply(db, run.id, texts, None)?;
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
