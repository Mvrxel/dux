use super::{Engine, Fault, Result};
use dux_protocol::{
    Activity, ActivityKind, Entry, Listed, OpenSpace, Run, RunId, SPACE_PAGE, Space, SpaceSnapshot,
    Status, Steer,
};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) const MAX_SPACES: i64 = 64;
const MAX_STEERS: usize = 8;

pub(super) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS spaces (
             id INTEGER PRIMARY KEY,
             directory TEXT,
             name TEXT NOT NULL,
             UNIQUE(directory, name)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS space_runs (
             run_id INTEGER PRIMARY KEY REFERENCES runs(id),
             space_id INTEGER NOT NULL REFERENCES spaces(id)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS conversation ON space_runs(space_id, run_id);
         CREATE TABLE IF NOT EXISTS activity (
             id INTEGER PRIMARY KEY,
             run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
             at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
             kind TEXT NOT NULL,
             actor TEXT NOT NULL,
             message TEXT NOT NULL,
             request_id TEXT UNIQUE
         ) STRICT;
         CREATE INDEX IF NOT EXISTS timeline ON activity(run_id, id);",
    )
}

pub(super) fn directory(db: &Connection, space: i64) -> Result<String> {
    project(db, space)?.ok_or(Fault::Conflict("This space has no project"))
}

pub(super) fn project(db: &Connection, space: i64) -> Result<Option<String>> {
    db.query_row("SELECT directory FROM spaces WHERE id=?1", [space], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or(Fault::Missing)
}

/// The folder a conversation gives to its next request.
pub(super) fn folder(db: &Connection, space: i64) -> Result<Option<String>> {
    if let Some(directory) = project(db, space)? {
        return Ok(Some(directory));
    }
    Ok(db
        .query_row(
            "SELECT directory FROM folders WHERE space=?1",
            [space],
            |r| r.get(0),
        )
        .optional()?)
}

/// The spaces a client can switch to from this one, each with the folder it works in.
pub(super) fn listed(db: &Connection, space: i64) -> Result<Vec<Listed>> {
    let mut statement = db.prepare(
        "SELECT s.id,s.name,f.directory,r.avatar FROM spaces s LEFT JOIN folders f ON f.space=s.id
         LEFT JOIN robots r ON r.space=s.id
         WHERE s.directory IS (SELECT directory FROM spaces WHERE id=?1) ORDER BY s.name",
    )?;
    Ok(statement
        .query_map([space], |row| {
            Ok(Listed {
                id: row.get(0)?,
                name: row.get(1)?,
                folder: row.get(2)?,
                robot: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Refuses a name that another space in the same project uses. Main keeps its name everywhere.
pub(super) fn unique_name(
    db: &Connection,
    name: &str,
    folder: Option<&str>,
    except: Option<i64>,
) -> Result<()> {
    let taken = db
        .prepare(
            "SELECT 1 FROM spaces s LEFT JOIN folders f ON f.space=s.id
             WHERE s.directory IS NULL AND lower(s.name)=lower(?1) AND s.id IS NOT ?3
             AND (f.directory IS ?2 OR s.id=(SELECT main FROM profile))",
        )?
        .exists(params![name, folder, except])?;
    if taken {
        return Err(Fault::Conflict(
            "A space with this name already exists here",
        ));
    }
    Ok(())
}

/// The folder this run started in. A later change to its space leaves the run alone.
pub(super) fn run_folder(db: &Connection, space: i64, run: RunId) -> Result<Option<String>> {
    if let Some(directory) = project(db, space)? {
        return Ok(Some(directory));
    }
    Ok(db
        .query_row(
            "SELECT directory FROM run_folders WHERE run=?1",
            [run.0],
            |r| r.get(0),
        )
        .optional()?)
}

/// Pins the folder for a new run. Work inside a task stays where the task began.
pub(super) fn pin_folder(
    db: &Connection,
    space: i64,
    run: RunId,
    within: Option<RunId>,
) -> Result<()> {
    if let Some(prior) = within {
        db.execute(
            "INSERT INTO run_folders SELECT ?1,directory FROM run_folders WHERE run=?2",
            params![run.0, prior.0],
        )?;
    } else {
        db.execute(
            "INSERT INTO run_folders SELECT ?1,directory FROM folders WHERE space=?2",
            params![run.0, space],
        )?;
    }
    Ok(())
}

pub(super) fn owner(db: &Connection, run: RunId) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT space_id FROM space_runs WHERE run_id=?1",
            [run.0],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn record(
    db: &Connection,
    run: &Run,
    kind: ActivityKind,
    actor: &str,
    message: &str,
    key: Option<&str>,
) -> Result<()> {
    db.execute(
        "INSERT INTO activity(run_id,kind,actor,message,request_id)
         SELECT run_id,json_extract(?2,'$'),?3,?4,?5 FROM space_runs WHERE run_id=?1",
        params![run.id.0, serde_json::to_string(&kind)?, actor, message, key],
    )?;
    if run.workflow == dux_protocol::workflow::AGENT
        && matches!(
            kind,
            ActivityKind::Steered
                | ActivityKind::Cancelled
                | ActivityKind::Failed
                | ActivityKind::Completed
                | ActivityKind::Interrupted
        )
    {
        db.execute(
            "INSERT INTO activity(run_id,kind,actor,message)
            SELECT parent,'delegated',?2,?3 FROM code_runs WHERE run_id=?1 AND parent IS NOT NULL",
            params![run.id.0, format!("Agent #{}", run.id), message],
        )?;
    }
    Ok(())
}

pub(super) fn instructions(db: &Connection, run: RunId) -> Result<Vec<String>> {
    let mut statement =
        db.prepare("SELECT message FROM activity WHERE run_id=?1 AND kind='steered' ORDER BY id")?;
    Ok(statement
        .query_map([run.0], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Engine {
    pub fn open_space(&mut self, input: OpenSpace) -> Result<Space> {
        let directory = input
            .directory
            .to_str()
            .ok_or(Fault::Invalid("Invalid directory"))?;
        let name = input.name;
        if name.is_empty()
            || name.len() > 64
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(Fault::Invalid(
                "Use up to 64 bytes of letters, digits, dots, - or _ for the space name",
            ));
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO spaces(directory,name) VALUES(?1,'default')",
            [directory],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO spaces(directory,name) SELECT ?1,?2
             WHERE (SELECT COUNT(*) FROM spaces WHERE directory=?1) < ?3",
            params![directory, name, MAX_SPACES],
        )?;
        let id = tx
            .query_row(
                "SELECT id FROM spaces WHERE directory=?1 AND name=?2",
                params![directory, name],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Fault::Conflict("This directory already has 64 spaces"))?;
        tx.commit()?;
        Ok(Space { id, name })
    }

    pub(crate) fn set_folder(&mut self, space: i64, directory: Option<String>) -> Result<()> {
        if project(&self.db, space)?.is_some() {
            return Err(Fault::Conflict("This space already belongs to a project"));
        }
        let tx = self.db.transaction()?;
        let name: String =
            tx.query_row("SELECT name FROM spaces WHERE id=?1", [space], |r| r.get(0))?;
        unique_name(&tx, &name, directory.as_deref(), Some(space))?;
        tx.execute("DELETE FROM folders WHERE space=?1", [space])?;
        if let Some(directory) = directory {
            tx.execute(
                "INSERT INTO folders VALUES(?1,?2)",
                params![space, directory],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// One run with its recent activity, including work kept out of the conversation.
    pub(crate) fn entry(&self, space: i64, id: RunId) -> Result<Entry> {
        if owner(&self.db, id)? != Some(space) {
            return Err(Fault::Missing);
        }
        window(&self.db, space, Some(id), &[])?
            .entries
            .pop()
            .ok_or(Fault::Missing)
    }

    pub fn space(&self, id: i64, focus: Option<RunId>) -> Result<SpaceSnapshot> {
        let db = &self.db;
        let spaces = listed(db, id)?;
        let space = Space {
            id,
            name: spaces
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.name.clone())
                .ok_or(Fault::Missing)?,
        };
        let Window {
            entries,
            previous,
            next,
            ..
        } = window(db, id, focus, &[])?;
        Ok(SpaceSnapshot {
            sequence: super::topics::sequence(db, id)?,
            messages: super::topics::recent(db, id, 0)?,
            tasks: self.tasks(id)?,
            folder: folder(db, id)?,
            needs_you: super::automations::needs_you(db, id)?,
            space,
            names: spaces.iter().map(|s| s.name.clone()).collect(),
            spaces,
            entries,
            focus,
            previous,
            next,
        })
    }

    pub(super) fn steer_offline(&mut self, mut run: Run, input: Steer) -> Result<Run> {
        let id = run.id;
        let key = input.request_id.to_string();
        let tx = self.db.transaction()?;
        let prior = tx
            .query_row(
                "SELECT run_id,message FROM activity WHERE request_id=?1",
                [&key],
                |r| Ok((RunId(r.get(0)?), r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((target, text)) = prior {
            if target == id && input.text == text {
                return Ok(run);
            }
            return Err(Fault::Conflict(
                "Request ID already used for a different instruction",
            ));
        }
        super::validate_task(&input.text)?;
        if matches!(run.status, Status::Approved | Status::Rejected) {
            return Err(Fault::Conflict("That task has already finished"));
        }
        if instructions(&tx, id)?.len() >= MAX_STEERS {
            return Err(Fault::Conflict(
                "An offline handoff takes at most eight follow-ups",
            ));
        }
        record(
            &tx,
            &run,
            ActivityKind::Steered,
            "You",
            &input.text,
            Some(&key),
        )?;
        run.status = Status::Queued;
        run.history.push("Follow-up received".into());
        run.draft.clear();
        tx.execute(
            "UPDATE runs SET snapshot=?1,active=1 WHERE id=?2",
            params![serde_json::to_string(&run)?, id.0],
        )?;
        tx.commit()?;
        Ok(run)
    }
}

pub(super) struct Window {
    pub order: Vec<RunId>,
    pub entries: Vec<Entry>,
    pub previous: Option<RunId>,
    pub next: Option<RunId>,
}

pub(super) fn window(
    db: &Connection,
    id: i64,
    focus: Option<RunId>,
    known: &[(RunId, i64, Status)],
) -> Result<Window> {
    let end = focus.map_or(i64::MAX, |r| r.0);
    let mut page = db.prepare(
            "SELECT r.id, (SELECT max(id) FROM activity WHERE run_id=r.id), r.snapshot
             FROM space_runs s JOIN runs r ON r.id=s.run_id
             LEFT JOIN code_runs c ON c.run_id=r.id
             WHERE s.space_id=?1 AND s.run_id<=?2 AND (COALESCE(c.visible,1)=1 OR s.run_id=?2 OR r.state='awaiting_approval') ORDER BY s.run_id DESC LIMIT ?3",
        )?;
    let limit = i64::try_from(SPACE_PAGE + 1).map_err(|e| Fault::Storage(e.into()))?;
    let mut rows = page.query(params![id, end, limit])?;
    let mut events = db.prepare(
            "SELECT id,at,json_quote(kind),actor,message FROM (SELECT * FROM activity WHERE run_id=?1 AND id>?2 ORDER BY id DESC LIMIT 96) ORDER BY id",
        )?;
    let mut entries = Vec::new();
    let mut order = Vec::new();
    let mut previous = None;
    while let Some(row) = rows.next()? {
        let run_id = RunId(row.get(0)?);
        if order.len() == SPACE_PAGE {
            previous = Some(run_id);
            break;
        }
        order.push(run_id);
        let run: Run = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let last = row.get::<_, Option<i64>>(1)?.unwrap_or(0);
        let prior = known.iter().find(|(id, ..)| *id == run_id);
        if prior.is_some_and(|(_, event, status)| *event == last && *status == run.status) {
            continue;
        }
        let mut activity = Vec::new();
        let mut log = events.query([run.id.0, prior.map_or(0, |(_, event, _)| *event)])?;
        while let Some(item) = log.next()? {
            activity.push(Activity {
                id: item.get(0)?,
                at: item.get(1)?,
                kind: serde_json::from_str(&item.get::<_, String>(2)?)?,
                actor: item.get(3)?,
                text: item.get(4)?,
            });
        }
        entries.push(Entry { run, activity });
    }
    if focus.is_some() && order.first().copied() != focus {
        return Err(Fault::Missing);
    }
    order.reverse();
    entries.reverse();
    let next = db.query_row(
            "SELECT run_id FROM space_runs JOIN runs ON runs.id=run_id LEFT JOIN code_runs USING(run_id)
             WHERE space_id=?1 AND run_id>?2 AND (COALESCE(visible,1)=1 OR state='awaiting_approval') ORDER BY run_id LIMIT 1",
            params![id,end], |row| Ok(RunId(row.get(0)?))
        ).optional()?;
    Ok(Window {
        order,
        entries,
        previous,
        next,
    })
}
