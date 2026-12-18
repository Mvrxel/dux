//! Loads prior conversation and assembles the generation job a provider runs.

use super::Generation;
use crate::engine::{Fault, Result, code, spaces, topics};
use dux_protocol::{Message, Role, Run, RunId};
use rusqlite::{Connection, params};

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement = db.prepare(
        "SELECT p.message FROM parts p JOIN runs r ON r.id=p.run WHERE p.space=?1
           AND p.rowid <= COALESCE((SELECT boundary FROM turns WHERE run=?2),
                (SELECT MIN(rowid)-1 FROM parts WHERE run=?2), 0)
           AND p.run!=?2 AND (r.state='completed' OR p.message->>'role'='user')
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
