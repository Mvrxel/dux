//! Lets an instruction join work between two steps instead of stopping it.

use super::{Generation, history::generation};
use crate::engine::{
    Engine, Fault, Result, code::Scope, live, parse_uuid, save, spaces, tasks, topics, transcript,
};
use dux_agent::transcript::{SET_ASIDE, note};
use dux_protocol::{ActivityKind, Message, Role, Run, RunId, Status, Usage, workflow};
use rusqlite::{Connection, params};
use serde_json::Value;
use uuid::Uuid;

const MAX_WAITING: i64 = 8;
const MAX_MESSAGES: usize = 64;

/// Why a finished step was not recorded as the end of its run.
pub(crate) const UNREAD: &str = "The user wrote before this step was recorded";

/// Reports whether a run reads instructions between its steps. Other work is replaced.
pub(super) fn joins(db: &Connection, run: &Run) -> Result<bool> {
    Ok(run.workflow != workflow::SCRIPT
        && run
            .chat
            .as_ref()
            .is_some_and(|c| c.model != "external:codex")
        && (run.status == Status::Generating
            || (run.status == Status::Queued && super::restart::waiting(db, run.id)?)))
}

pub(super) fn unread(db: &Connection, run: RunId) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM steers WHERE run=?1")?
        .exists([run.0])?)
}

/// Saves an instruction for the next step and shows it to the user at once.
pub(super) fn queue(db: &Connection, space: i64, run: &mut Run, text: &str) -> Result<()> {
    let waiting: i64 = db.query_row(
        "SELECT count(*) FROM steers WHERE run=?1",
        [run.id.0],
        |r| r.get(0),
    )?;
    let said = run.chat.as_ref().map_or(0, |chat| chat.messages.len());
    if waiting >= MAX_WAITING || said >= MAX_MESSAGES {
        return Err(Fault::Conflict(
            "Too many instructions for this work. Wait for it to read them or start a new task",
        ));
    }
    let message = instruction(run.id, text);
    db.execute(
        "INSERT INTO steers(run,message,text) VALUES(?1,?2,?3)",
        params![run.id.0, message.id.to_string(), text],
    )?;
    if run.workflow == workflow::CHAT {
        topics::part(db, space, &message, message.id)?;
    }
    spaces::record(db, run, ActivityKind::Steered, "You", text, None)?;
    run.history.push("Instruction received".into());
    Ok(())
}

/// Hands an instruction to a run that reads them between steps. Returns whether it does.
pub(in crate::engine) fn instruct(db: &Connection, id: RunId, text: &str) -> Result<bool> {
    let snapshot: String = db.query_row("SELECT snapshot FROM runs WHERE id=?1", [id.0], |r| {
        r.get(0)
    })?;
    let mut run: Run = serde_json::from_str(&snapshot)?;
    if !joins(db, &run)? {
        return Ok(false);
    }
    let space = spaces::owner(db, id)?.ok_or(Fault::Missing)?;
    queue(db, space, &mut run, text)?;
    save(db, &run)?;
    Ok(true)
}

pub(super) fn instruction(run: RunId, text: &str) -> Message {
    Message {
        id: Uuid::new_v4(),
        run_id: run,
        reply_to: None,
        role: Role::User,
        text: text.into(),
    }
}

/// Removes the waiting instructions of a run and returns them in order.
pub(super) fn take(db: &Connection, run: RunId) -> Result<Vec<Message>> {
    let waiting = db
        .prepare("SELECT message,text FROM steers WHERE run=?1 ORDER BY id")?
        .query_map([run.0], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    db.execute("DELETE FROM steers WHERE run=?1", [run.0])?;
    waiting
        .into_iter()
        .map(|(id, text)| {
            Ok(Message {
                id: parse_uuid(&id)?,
                ..instruction(run, &text)
            })
        })
        .collect()
}

/// Saves an instruction after the steps so far and returns it for the next request.
pub(super) fn tell(db: &Connection, attempt: Uuid, message: &Message) -> Result<Value> {
    let item = note(message.text.as_str());
    let items = std::slice::from_ref(&item);
    transcript::append(db, message.run_id, attempt, items, Some(message.id))?;
    Ok(item)
}

/// Adds the answer that the model writes next, quoting the latest instruction.
pub(super) fn answer(run: &mut Run) -> Result<()> {
    let id = run.id;
    let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
    let target = chat
        .messages
        .iter()
        .rfind(|m| m.role == Role::User)
        .ok_or(Fault::Missing)?
        .id;
    chat.messages.push(Message {
        id: Uuid::new_v4(),
        run_id: id,
        reply_to: Some(target),
        role: Role::Assistant,
        text: String::new(),
    });
    Ok(())
}

/// Moves waiting instructions into the conversation and returns them for the next request.
/// What the model already said to the user stays a message of its own.
fn deliver(db: &Connection, space: i64, run: &mut Run) -> Result<Vec<Value>> {
    let arrived = take(db, run.id)?;
    if arrived.is_empty() {
        return Ok(vec![]);
    }
    let public = run.workflow == workflow::CHAT && tasks::membership(db, run.id)?.is_none();
    let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
    if let Some(said) = chat.messages.pop_if(|m| m.role == Role::Assistant)
        && !said.text.trim().is_empty()
    {
        if public {
            topics::part(db, space, &said, said.id)?;
        }
        chat.messages.push(said);
    }
    let mut items = Vec::new();
    for message in arrived {
        items.push(tell(db, chat.attempt_id, &message)?);
        chat.messages.push(message);
    }
    answer(run)?;
    save(db, run)?;
    if public {
        live::remove(db, run.id)?;
        live::start(db, space, run)?;
    }
    Ok(items)
}

impl Engine {
    /// Collects what reached a run since its last step: instructions from the user, then notes
    /// from other agents. Each is saved with the steps in the commit that marks it as read.
    pub(crate) fn arrivals(&mut self, scope: Scope) -> Result<Vec<Value>> {
        let mut run = self.active(scope)?;
        let tx = self.db.transaction()?;
        let mut items = deliver(&tx, scope.space, &mut run)?;
        tx.commit()?;
        let notes = self.inbox(scope)?;
        if !notes.is_empty() {
            items.push(crate::engine::events::private(&notes));
        }
        Ok(items)
    }

    /// Continues a run whose last step was refused as `UNREAD`, in the same attempt.
    pub(crate) fn reopen(
        &mut self,
        scope: Scope,
        usage: Option<Usage>,
        decided: bool,
    ) -> Result<Generation> {
        let mut run = self.active(scope)?;
        let tx = self.db.transaction()?;
        if decided {
            transcript::append(&tx, run.id, scope.attempt, &[note(SET_ASIDE)], None)?;
        }
        run.chat.as_mut().ok_or(Fault::Missing)?.usage = usage;
        deliver(&tx, scope.space, &mut run)?;
        let job = generation(&tx, scope.space, &run)?;
        tx.commit()?;
        Ok(job)
    }
}
