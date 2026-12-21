//! Keeps every step of a run, so a later attempt continues it instead of starting over.
//!
//! A row holds the items a model returned, or a note it was given. The result of a call is
//! read from `code_calls`, which also knows whether the call started and finished.

use super::{Fault, Result, parse_uuid};
use dux_agent::transcript::{self, Operation, TAKEN_OVER, note};
use dux_protocol::{Run, RunId};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

/// Days a stopped run keeps its steps. After that, continuing starts over.
const KEPT_DAYS: i64 = 14;
/// Newest rows read back, which covers several full attempts.
const ROWS: i64 = 512;

pub(super) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(include_str!("transcript.sql"))
}

/// Saves what the model said or was told. `message` names the user message a note came from.
pub(super) fn append(
    db: &Connection,
    run: RunId,
    attempt: Uuid,
    items: &[Value],
    message: Option<Uuid>,
) -> Result<()> {
    let seq: i64 = db.query_row(
        "INSERT INTO transcript(run,seq,attempt,items,message)
         SELECT ?1,coalesce(max(seq),0)+1,?2,?3,?4 FROM transcript WHERE run=?1 RETURNING seq",
        params![
            run.0,
            attempt.to_string(),
            serde_json::to_string(items)?,
            message.map(|id| id.to_string())
        ],
        |r| r.get(0),
    )?;
    if seq == 1 {
        db.execute(
            "DELETE FROM transcript WHERE run IN (SELECT run FROM transcript
             GROUP BY run HAVING max(at)<unixepoch()-?1*86400)",
            [KEPT_DAYS],
        )?;
    }
    Ok(())
}

/// Hands over the steps of a coordinator that stopped early to the run that takes its place. One
/// that ended its turn has none left, because it leaves its results in the task.
pub(super) fn hand_over(db: &Connection, from: RunId, run: &Run) -> Result<()> {
    let attempt = run.chat.as_ref().ok_or(Fault::Missing)?.attempt_id;
    db.execute(
        "UPDATE steers SET run=?2 WHERE run=?1",
        params![from.0, run.id.0],
    )?;
    db.execute(
        "UPDATE transcript SET run=?2 WHERE run=?1",
        params![from.0, run.id.0],
    )?;
    let (kept, _) = load(db, run)?;
    if kept.iter().any(|item| !transcript::is_context(item)) {
        append(db, run.id, attempt, &[note(TAKEN_OVER)], None)?;
    }
    Ok(())
}

/// Counts the model steps saved for a run.
pub(super) fn steps(db: &Connection, run: RunId) -> Result<i64> {
    Ok(db.query_row(
        "SELECT count(*) FROM transcript WHERE run=?1 AND items->>'$[0].type' IS NOT NULL",
        [run.0],
        |r| r.get(0),
    )?)
}

/// Reads the steps back with the outcome of every call, and the user messages among them.
pub(super) fn load(db: &Connection, run: &Run) -> Result<(Vec<Value>, Vec<Uuid>)> {
    let rows = db
        .prepare(
            "SELECT attempt,items,message FROM (SELECT * FROM transcript WHERE run=?1
             ORDER BY seq DESC LIMIT ?2) ORDER BY seq",
        )?
        .query_map(params![run.id.0, ROWS], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let (mut context, mut messages) = (Vec::new(), Vec::new());
    for (attempt, items, message) in rows {
        let items: Vec<Value> = serde_json::from_str(&items)?;
        let called = transcript::calls(&items)
            .map(|call| Ok(transcript::output(call, &outcome(db, &attempt, call)?)))
            .collect::<Result<Vec<_>>>()?;
        context.extend(items);
        context.extend(called);
        messages.extend(message.as_deref().map(parse_uuid).transpose()?);
    }
    Ok((context, messages))
}

/// Tells how a call ended. Nothing here runs a call again.
fn outcome(db: &Connection, attempt: &str, call: &str) -> Result<Value> {
    let saved: Option<(String, String, Option<String>)> = db
        .query_row(
            "SELECT id,state,result FROM code_calls WHERE attempt=?1 AND provider_id=?2",
            [attempt, call],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((id, state, result)) = saved else {
        return Ok(transcript::not_started());
    };
    let result: Option<Value> = result.map(|r| serde_json::from_str(&r)).transpose()?;
    Ok(match (state.as_str(), result) {
        ("completed", Some(value)) => json!({"call":id,"value":value}),
        ("failed", Some(value)) => json!({"call":id,"error":value.get("error")}),
        _ => transcript::interrupted(&id, operations(db, &id)?),
    })
}

/// Lists what a call did, including the scripts it ran.
fn operations(db: &Connection, call: &str) -> Result<Vec<Operation>> {
    Ok(db
        .prepare(
            "WITH RECURSIVE tree(id) AS (VALUES(?1)
                UNION SELECT c.id FROM code_calls c JOIN tree ON c.parent=tree.id)
             SELECT coalesce(label,name),state,result FROM code_ops
             WHERE call_id IN tree ORDER BY id LIMIT 64",
        )?
        .query_map([call], |r| {
            Ok(Operation {
                label: r.get(0)?,
                state: r.get(1)?,
                result: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
