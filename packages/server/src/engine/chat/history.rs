//! Loads prior conversation and assembles the generation job a provider runs.

use super::{Generation, Part};
use crate::engine::{Fault, Result, code, personal, reports, spaces, tasks, topics, transcript};
use dux_protocol::{Approvals, Message, Role, Run, RunId};
use rusqlite::{Connection, params};

fn part(db: &Connection, space: i64, run: &Run) -> Result<Part> {
    let chat = run.workflow == dux_protocol::workflow::CHAT;
    Ok(if reports::announces(db, run.id)? {
        Part::Announcer
    } else if spaces::project(db, space)?.is_none() {
        let speaks = chat
            || (code::program(db, run.id)?.is_none()
                && tasks::membership(db, run.id)?.is_some()
                && !tasks::is_worker(db, run.id)?);
        if speaks {
            Part::Conversation
        } else {
            Part::Worker
        }
    } else if chat && tasks::membership(db, run.id)?.is_none() {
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

/// The message that opened a task and what dux already told the user about it.
fn asked(db: &Connection, space: i64, task: i64) -> Result<Vec<Message>> {
    let origin = tasks::view(db, space, task, false)?.origin.to_string();
    let mut stmt = db.prepare(
        "SELECT message FROM parts WHERE space=?1 AND (id=?2 OR message->>'reply_to'=?2)
         AND run IN (SELECT run FROM members WHERE task=?3 AND role='owner') ORDER BY rowid LIMIT 8",
    )?;
    let mut messages = Vec::new();
    for row in stmt.query_map(params![space, origin, task], |r| r.get::<_, String>(0))? {
        let mut message: Message = serde_json::from_str(&row?)?;
        dux_agent::sources::excerpt(&mut message);
        messages.push(message);
    }
    Ok(messages)
}

pub(super) fn generation(db: &Connection, space: i64, run: &Run) -> Result<Generation> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let part = part(db, space, run)?;
    let (transcript, read) = transcript::load(db, run)?;
    let mut current: Vec<Message> = chat
        .messages
        .iter()
        .filter(|m| m.role == Role::User && !read.contains(&m.id))
        .cloned()
        .collect();
    let history = if part == Part::Announcer {
        current = vec![reports::origin(db, run.id)?];
        history(db, space, run.id)?
    } else if run.workflow == dux_protocol::workflow::CHAT {
        history(db, space, run.id)?
    } else if part == Part::Conversation {
        // This run picks up the request that opened the task, after helpers or the user spoke.
        let task = tasks::membership(db, run.id)?.ok_or(Fault::Missing)?;
        let mut request = asked(db, space, task)?;
        let first = request.first().ok_or(Fault::Missing)?.run_id;
        for message in &mut current {
            message.text = format!(
                "Continue this work with the latest helper results and instructions: {}",
                message.text
            );
        }
        request.append(&mut current);
        current = request;
        history(db, space, first)?
    } else {
        Vec::new()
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
        directory: spaces::run_folder(db, space, run.id)?.map(Into::into),
        personal: spaces::project(db, space)?.is_none(),
        auto: personal::approvals(db)? != Approvals::Ask,
        skills: chat.skills.clone(),
        history,
        current,
        transcript,
    })
}
