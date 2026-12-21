use crate::{Fault, Result, engine::parse_uuid};
use dux_protocol::{
    Message, Space,
    live::{
        Change, Cursor, Delta, Frame, MAX_APPEND, MAX_FRAME, MAX_PENDING, MAX_SNAPSHOT, Page, Part,
        Preview, View, WINDOW,
    },
};
use rusqlite::{Connection, OptionalExtension, params};

fn head(db: &Connection, space: i64) -> Result<Cursor> {
    let (epoch, seq): (String, i64) = db
        .query_row(
            "SELECT epoch,seq FROM live_heads WHERE space=?1",
            [space],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Fault::Missing)?;
    Ok(Cursor {
        epoch: parse_uuid(&epoch)?,
        seq,
    })
}

fn window() -> Result<i64> {
    i64::try_from(WINDOW).map_err(|e| Fault::Storage(e.into()))
}

fn shorten(message: &mut Message, limit: usize) -> usize {
    let offset = message
        .text
        .ceil_char_boundary(message.text.len().saturating_sub(limit));
    message.text.drain(..offset);
    offset
}

pub(super) fn page(db: &Connection, space: i64, before: i64, compact: bool) -> Result<Page> {
    let mut stmt = db.prepare(
        "SELECT rowid,group_id,message FROM parts WHERE space=?1 AND rowid<?2
         AND id NOT IN (SELECT part FROM quiet) ORDER BY rowid DESC LIMIT ?3",
    )?;
    let mut rows = stmt.query(params![space, before, window()? + 1])?;
    let mut history = Vec::new();
    let mut older = false;
    let mut remaining = if compact { 8192 } else { MAX_FRAME };
    while let Some(row) = rows.next()? {
        let data: String = row.get(2)?;
        if history.len() == WINDOW || (!history.is_empty() && data.len() > remaining) {
            older = true;
            break;
        }
        remaining = remaining.saturating_sub(data.len());
        let mut message: Message = serde_json::from_str(&data)?;
        let offset = if compact {
            shorten(&mut message, 4096)
        } else {
            0
        };
        history.push(Part {
            position: row.get(0)?,
            group_id: parse_uuid(&row.get::<_, String>(1)?)?,
            request_id: crate::engine::live::request_id(db, &message)?,
            message,
            offset,
        });
    }
    history.reverse();
    Ok(Page { history, older })
}

fn previews(db: &Connection, space: i64) -> Result<Vec<Preview>> {
    let mut stmt = db.prepare(
        "SELECT p.key, r.snapshot->>'$.chat.attempt_id', r.snapshot->'$.chat.messages[#-1]'
        FROM live_previews p JOIN runs r ON r.id=p.run
        WHERE p.space=?1 AND r.workflow='chat' AND r.snapshot->>'$.chat.messages[#-1].id'=p.message
          AND (EXISTS(SELECT 1 FROM turns WHERE run=r.id) OR NOT EXISTS(SELECT 1 FROM members WHERE run=r.id))
        ORDER BY p.key LIMIT ?2",
    )?;
    let mut rows = stmt.query(params![space, window()?])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut message: Message = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let offset = shorten(&mut message, 512);
        out.push(Preview {
            key: row.get(0)?,
            attempt_id: parse_uuid(&row.get::<_, String>(1)?)?,
            message,
            offset,
        });
    }
    Ok(out)
}

fn snapshot(db: &Connection, focus: i64, cursor: Cursor) -> Result<View> {
    let mut stmt = db.prepare(
        "SELECT id,name FROM spaces WHERE directory IS (SELECT directory FROM spaces WHERE id=?1)
         ORDER BY name",
    )?;
    let spaces = stmt
        .query_map([focus], |r| {
            Ok(Space {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let needs_input = db.query_row(
        "SELECT count(*) FROM runs r INDEXED BY runs_by_state CROSS JOIN space_runs s
        WHERE r.state='awaiting_approval' AND r.id=s.run_id AND s.space_id=?1",
        [focus],
        |r| r.get(0),
    )?;
    let Page { history, older } = page(db, focus, i64::MAX, true)?;
    let mut view = View {
        focus,
        cursor,
        spaces,
        history,
        older,
        active: previews(db, focus)?,
        needs_input,
    };
    while serde_json::to_vec(&view)?.len() > MAX_SNAPSHOT - 128 {
        if view.history.len() > 1 {
            view.history.remove(0);
            view.older = true;
        } else if let Some(part) = view
            .history
            .first_mut()
            .filter(|p| p.message.text.len() > 256)
        {
            part.offset += shorten(&mut part.message, 256);
        } else if view.active.iter().any(|a| a.message.text.len() > 64) {
            for preview in &mut view.active {
                preview.offset += shorten(&mut preview.message, 64);
            }
        } else {
            return Err(Fault::Invalid("Oversized live view"));
        }
    }
    Ok(view)
}

fn push(changes: &mut Vec<Change>, change: Change) {
    if let Change::Append(key, offset, ref text) = change
        && let Some(Change::Append(previous, base, value)) = changes.last_mut()
        && *previous == key
        && base.checked_add(value.len()) == Some(offset)
        && value.len() + text.len() <= MAX_APPEND
    {
        value.push_str(text);
    } else {
        changes.push(change);
    }
}

fn replay(db: &Connection, space: i64, prev: i64, seq: i64) -> Result<Option<Delta>> {
    if prev < 0
        || prev > seq
        || seq - prev > i64::try_from(MAX_PENDING).map_err(|e| Fault::Storage(e.into()))?
    {
        return Ok(None);
    }
    let mut stmt =
        db.prepare("SELECT seq,body FROM live_changes WHERE space=?1 AND seq>?2 ORDER BY seq")?;
    let mut rows = stmt.query(params![space, prev])?;
    let mut through = prev;
    let mut changes = Vec::new();
    let mut remaining = MAX_FRAME - 128;
    while let Some(row) = rows.next()? {
        let body = row
            .get_ref(1)?
            .as_str()
            .map_err(|e| Fault::Storage(e.into()))?;
        if row.get::<_, i64>(0)? != through + 1 || body.len() + 1 > remaining {
            return Ok(None);
        }
        remaining -= body.len() + 1;
        push(&mut changes, serde_json::from_str(body)?);
        through += 1;
    }
    Ok((through == seq).then_some(Delta { prev, seq, changes }))
}

pub(super) fn read(
    db: &mut Connection,
    space: i64,
    after: Option<Cursor>,
) -> Result<(Cursor, Frame)> {
    let (cursor, frame, _) = subscribe(db, space, after, false)?;
    Ok((cursor, frame))
}

pub(super) fn subscribe(
    db: &mut Connection,
    space: i64,
    after: Option<Cursor>,
    work: bool,
) -> Result<(Cursor, Frame, Option<i64>)> {
    let tx = db.transaction()?;
    let cursor = head(&tx, space)?;
    let revision = work
        .then(|| {
            tx.query_row(
                "SELECT revision FROM work_heads WHERE space=?1",
                [space],
                |row| row.get(0),
            )
        })
        .transpose()?;
    let frame = if after == Some(cursor) {
        Frame::Ready(cursor)
    } else if let Some(prev) = after
        && prev.epoch == cursor.epoch
        && let Some(delta) = replay(&tx, space, prev.seq, cursor.seq)?
    {
        Frame::changes(delta)
    } else {
        Frame::Snapshot(snapshot(&tx, space, cursor)?)
    };
    tx.commit()?;
    Ok((cursor, frame, revision))
}

pub(super) fn history(db: &Connection, space: i64, before: i64) -> Result<Page> {
    head(db, space)?;
    page(db, space, before, false)
}
