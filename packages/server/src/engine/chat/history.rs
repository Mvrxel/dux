//! Loads prior conversation and assembles the generation job a provider runs.

use super::{Generation, Part};
use crate::engine::{Fault, Result, code, personal, reports, spaces, tasks, topics, transcript};
use dux_protocol::{Approvals, Message, Role, Run, RunId};
use rusqlite::{Connection, params};

fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let mut statement = db.prepare(
        "SELECT p.message FROM parts p JOIN runs r ON r.id=p.run WHERE p.space=?1
           AND p.rowid <= COALESCE((SELECT boundary FROM turns WHERE run=?2),
                (SELECT MIN(rowid)-1 FROM parts WHERE run=?2),
                (SELECT MAX(rowid) FROM parts WHERE EXISTS(SELECT 1 FROM reports WHERE run=?2)), 0)
           AND p.run!=?2 AND (r.state='completed' OR p.message->>'role'='user'
                OR EXISTS(SELECT 1 FROM reports WHERE run=p.run))
           AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.opening=p.id)
           AND (p.id NOT IN (SELECT part FROM quiet) OR EXISTS(
                SELECT 1 FROM parts a WHERE a.space=?1 AND a.message->>'reply_to'=p.id))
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
    let report = reports::announces(db, run.id)?;
    let talks = report
        || (run.workflow == dux_protocol::workflow::CHAT
            && tasks::membership(db, run.id)?.is_none());
    let (transcript, read) = transcript::load(db, run)?;
    let current: Vec<Message> = if report {
        vec![reports::message(db, run.id)?]
    } else {
        chat.messages
            .iter()
            .filter(|m| m.role == Role::User && !read.contains(&m.id))
            .cloned()
            .collect()
    };
    let history = if talks {
        history(db, space, run.id)?
    } else {
        Vec::new()
    };
    Ok(Generation {
        part: if talks { Part::Responder } else { Part::Worker },
        report,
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
        directory: spaces::run_folder(db, space, run.id)?.map(Into::into),
        personal: spaces::project(db, space)?.is_none(),
        auto: personal::approvals(db)? != Approvals::Ask,
        skills: chat.skills.clone(),
        history,
        current,
        transcript,
    })
}
