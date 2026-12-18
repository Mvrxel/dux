//! Loads prior conversation and assembles the generation job a provider runs.

use super::Generation;
use crate::engine::{Fault, Result, code, spaces, topics};
use dux_protocol::{Message, Role, Run, RunId};
use rusqlite::{Connection, params};

/// Caps the bytes of earlier completed messages a chat response sees.
const MAX_PRIOR: usize = 24 * 1024;

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement = db.prepare(
        "SELECT message FROM parts p JOIN runs r ON r.id=p.run WHERE
                 p.space=?1 AND p.run<?2 AND r.state='completed' ORDER BY p.rowid
                 DESC LIMIT 32",
    )?;
    let mut history = Vec::new();
    let mut size = 0;
    for row in statement.query_map(params![space, id.0], |r| r.get::<_, String>(0))? {
        let prior: Message = serde_json::from_str(&row?)?;
        size += prior.text.len();
        if size > MAX_PRIOR {
            break;
        }
        history.push(vec![prior]);
    }
    history.reverse();
    Ok(history)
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
        directory: spaces::directory(db, space)?.into(),
        skills: chat.skills.clone(),
        history,
        current,
    })
}
