//! Loads prior conversation and assembles the generation job a provider runs.

use super::{Generation, Part};
use crate::engine::{Fault, Result, code, reports, spaces, tasks, topics};
use dux_protocol::{Message, Role, Run, RunId};
use rusqlite::{Connection, params};

fn part(db: &Connection, run: &Run) -> Result<Part> {
    Ok(if reports::announces(db, run.id)? {
        Part::Announcer
    } else if run.workflow == dux_protocol::workflow::CHAT
        && tasks::membership(db, run.id)?.is_none()
    {
        Part::Responder
    } else {
        Part::Worker
    })
}

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement = db.prepare(
        "SELECT p.message FROM parts p JOIN runs r ON r.id=p.run WHERE p.space=?1
           AND p.rowid <= COALESCE((SELECT boundary FROM turns WHERE run=?2),
                (SELECT MIN(rowid)-1 FROM parts WHERE run=?2),
                (SELECT MAX(rowid) FROM parts WHERE EXISTS(SELECT 1 FROM reports WHERE run=?2)), 0)
           AND p.run!=?2 AND (r.state='completed' OR p.message->>'role'='user'
                OR EXISTS(SELECT 1 FROM reports WHERE run=p.run))
           AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.opening=p.id)
           ORDER BY p.rowid DESC LIMIT 64",
    )?;
    let mut messages = Vec::new();
    for row in statement.query_map(params![space, id.0], |r| r.get::<_, String>(0))? {
        messages.push(serde_json::from_str::<Message>(&row?)?);
    }
    Ok(dux_agent::sources::exchanges(messages.into_iter().rev()))
}

pub(super) fn generation(db: &Connection, space: i64, run: &Run) -> Result<Generation> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let part = part(db, run)?;
    let history = if run.workflow == dux_protocol::workflow::CHAT || part == Part::Announcer {
        history(db, space, run.id)?
    } else {
        Vec::new()
    };
    let current = if part == Part::Announcer {
        vec![reports::origin(db, run.id)?]
    } else {
        chat.messages
            .iter()
            .filter(|m| m.role == Role::User)
            .cloned()
            .collect()
    };
    Ok(Generation {
        part,
        board: topics::board(db, space, run)?,
        space,
        execute: code::program(db, run.id)?,
        id: run.id,
        attempt: chat.attempt_id,
        model: chat.model.clone(),
        usage: chat.usage,
        opened: db
            .prepare("SELECT 1 FROM turns WHERE run=?1 AND opening IS NOT NULL")?
            .exists([run.id.0])?,
        directory: spaces::project(db, space)?.map(Into::into),
        skills: chat.skills.clone(),
        history,
        current,
    })
}
