use super::{Fault, Result, parse_uuid};
use dux_protocol::{
    Message, Role, Run, RunId,
    live::{Change, MAX_APPEND, Part, Preview},
    workflow,
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

fn emit(db: &Connection, space: i64, change: Change) -> Result<()> {
    db.execute("UPDATE live_heads SET seq=seq+1 WHERE space=?1", [space])?;
    if db.execute(
        "INSERT INTO live_changes SELECT space,seq,?2 FROM live_heads WHERE space=?1",
        params![space, serde_json::to_string(&change)?],
    )? != 1
    {
        return Err(Fault::Missing);
    }
    Ok(())
}

pub(crate) fn request_id(db: &Connection, message: &Message) -> Result<Option<Uuid>> {
    if message.role != Role::User {
        return Ok(None);
    }
    let id: Option<String> = db
        .query_row(
            "SELECT request_id FROM runs WHERE id=?1 AND snapshot->>'$.chat.messages[0].id'=?2",
            params![message.run_id.0, message.id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    id.as_deref().map(parse_uuid).transpose()
}

pub(super) fn part(
    db: &Connection,
    space: i64,
    message: &Message,
    group_id: Uuid,
    position: i64,
) -> Result<()> {
    let sealed: Option<i64> = db
        .query_row(
            "DELETE FROM live_previews WHERE run=?1 AND message=?2 RETURNING key",
            params![message.run_id.0, message.id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let change = if let Some(key) = sealed {
        Change::Finish {
            key,
            position,
            bytes: message.text.len(),
        }
    } else {
        Change::Part(Part {
            position,
            group_id,
            request_id: request_id(db, message)?,
            message: message.clone(),
            offset: 0,
        })
    };
    emit(db, space, change)
}

pub(super) fn start(db: &Connection, space: i64, run: &Run) -> Result<()> {
    if run.workflow != workflow::CHAT
        || (super::tasks::membership(db, run.id)?.is_some()
            && super::spaces::project(db, space)?.is_some())
    {
        return Ok(());
    }
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let message = chat
        .messages
        .last()
        .filter(|m| m.role == Role::Assistant)
        .ok_or(Fault::Missing)?;
    let key = db.query_row(
        "INSERT INTO live_previews SELECT ?1,space,seq+1,?3 FROM live_heads WHERE space=?2 RETURNING key",
        params![run.id.0, space, message.id.to_string()],
        |r| r.get(0),
    )?;
    emit(
        db,
        space,
        Change::Start(Preview {
            key,
            attempt_id: chat.attempt_id,
            message: message.clone(),
            offset: 0,
        }),
    )
}

pub(super) fn remove(db: &Connection, id: RunId) -> Result<()> {
    let item: Option<(i64, i64)> = db
        .query_row(
            "DELETE FROM live_previews WHERE run=?1 RETURNING space,key",
            [id.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((space, key)) = item {
        emit(db, space, Change::Remove(key))?;
    }
    Ok(())
}

pub(super) fn append(db: &Connection, id: RunId, mut offset: usize, mut text: &str) -> Result<()> {
    let stream: Option<(i64, i64)> = db
        .query_row(
            "SELECT space,key FROM live_previews WHERE run=?1",
            [id.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((space, key)) = stream else {
        return Ok(());
    };
    while !text.is_empty() {
        let (chunk, rest) = text.split_at(text.floor_char_boundary(MAX_APPEND));
        emit(db, space, Change::Append(key, offset, chunk.to_owned()))?;
        offset += chunk.len();
        text = rest;
    }
    Ok(())
}
