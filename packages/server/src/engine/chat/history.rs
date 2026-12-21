//! Loads prior conversation and assembles the generation job a provider runs.

use super::{Generation, Part};
use crate::engine::{Fault, Result, code, personal, reports, spaces, tasks, topics, transcript};
use dux_agent::sources;
use dux_protocol::{Approvals, Message, Role, Run, RunId};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use uuid::Uuid;

/// Reads the exchanges before a run. Their beginning moves only when the history outgrows its
/// limit, because the model reads everything after a change again.
fn history(db: &Connection, space: i64, id: RunId) -> Result<Vec<Vec<Message>>> {
    let boundary: i64 = db.query_row(
        "SELECT COALESCE((SELECT boundary FROM turns WHERE run=?2),
            (SELECT MIN(rowid)-1 FROM parts WHERE run=?2),
            (SELECT MAX(rowid) FROM parts WHERE space=?1
                AND EXISTS(SELECT 1 FROM reports WHERE run=?2)), 0)",
        params![space, id.0],
        |r| r.get(0),
    )?;
    let start: i64 = db
        .query_row(
            "SELECT start FROM windows WHERE space=?1 AND since<=?2",
            [space, boundary],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let mut statement = db.prepare(
        "SELECT p.rowid,p.message FROM parts p JOIN runs r ON r.id=p.run WHERE p.space=?1
           AND p.rowid BETWEEN ?3 AND ?4
           AND p.run!=?2 AND (r.state='completed' OR p.message->>'role'='user'
                OR EXISTS(SELECT 1 FROM reports WHERE run=p.run))
           AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.opening=p.id)
           AND (p.id NOT IN (SELECT part FROM quiet) OR EXISTS(
                SELECT 1 FROM parts a WHERE a.space=?1 AND a.message->>'reply_to'=p.id))
           ORDER BY p.rowid DESC LIMIT ?5",
    )?;
    // Answers to a question before the window are read but not used, so there is room for them.
    let limit = i64::try_from(sources::MOST.0)
        .map_err(|error| Fault::Storage(error.into()))?
        .saturating_mul(2);
    let mut found = statement
        .query_map(params![space, id.0, start, boundary, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (row, message) = row?;
            Ok((row, serde_json::from_str::<Message>(&message)?))
        })
        .collect::<Result<Vec<_>>>()?;
    found.reverse();
    let rows: HashMap<Uuid, i64> = found.iter().map(|(row, m)| (m.id, *row)).collect();
    let mut exchanges = sources::exchanges(found.into_iter().map(|(_, message)| message));
    let extra = sources::surplus(&exchanges);
    if extra > 0 {
        exchanges.drain(..extra);
        let first = exchanges
            .first()
            .and_then(|turn| rows.get(&turn.first()?.id))
            .ok_or(Fault::Missing)?;
        db.execute(
            "INSERT INTO windows VALUES(?1,?2,?3) ON CONFLICT(space) DO UPDATE
             SET start=excluded.start,since=excluded.since WHERE excluded.since>since",
            params![space, first, boundary],
        )?;
    }
    Ok(exchanges)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, chat::Progress};
    use dux_protocol::{AccountState, Turn};

    fn start(engine: &mut Engine, space: i64, text: String) -> Generation {
        engine
            .turn(space, Turn::new(text), AccountState::Ready)
            .expect("send");
        engine.ready().expect("ready").expect("a turn to answer")
    }

    fn answer(engine: &mut Engine, job: &Generation) {
        for update in [Progress::Text("Done".into()), Progress::Completed(None)] {
            engine
                .progress(job.id, job.attempt, update)
                .expect("progress");
        }
    }

    #[test]
    fn a_long_conversation_changes_its_beginning_rarely_and_an_older_run_keeps_its_own() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = engine
            .profile(AccountState::Ready)
            .expect("profile")
            .main_space_id;
        let waiting = start(&mut engine, space, "Wait for this".into());
        let mut last: Vec<Vec<Message>> = Vec::new();
        let mut cuts = 0;
        for n in 0..150 {
            let job = start(&mut engine, space, format!("Message {n}"));
            let count = job.history.iter().flatten().count();
            assert!(count <= sources::MOST.0, "{count}");
            if n >= 64 {
                assert!(count >= 62, "enough of the conversation stays: {count}");
            }
            if !job.history.starts_with(&last) {
                cuts += 1;
            }
            let again = history(&engine.db, space, job.id).expect("same run later");
            assert_eq!(again, job.history);
            last.clone_from(&job.history);
            answer(&mut engine, &job);
        }
        assert!((2..=6).contains(&cuts), "{cuts} new beginnings");
        assert!(
            history(&engine.db, space, waiting.id)
                .expect("older run")
                .is_empty(),
            "nothing came before the first message"
        );
        let middle: i64 = engine
            .db
            .query_row(
                "SELECT run FROM parts WHERE message->>'text'='Message 40'",
                [],
                |r| r.get(0),
            )
            .expect("an older run");
        let older = history(&engine.db, space, RunId(middle)).expect("its history");
        let text = |m: Option<&Message>| m.map(|m| m.text.clone());
        assert_eq!(
            text(older.last().and_then(|turn| turn.first())).as_deref(),
            Some("Message 39")
        );
        assert!(older.iter().flatten().count() >= 64);
    }
}
