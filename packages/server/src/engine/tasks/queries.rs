//! Reads task membership, ownership and the views clients and coordinators see.

use crate::engine::{Engine, Fault, Result, code, events, parse_uuid, spaces, workflows};
use dux_protocol::{Helper, RunId, StepStatus, Task, Wait};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(in crate::engine) fn membership(db: &Connection, run: RunId) -> Result<Option<i64>> {
    Ok(db
        .query_row("SELECT task FROM members WHERE run=?1", [run.0], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(in crate::engine) fn owner(db: &Connection, run: RunId) -> Result<i64> {
    db.query_row(
        "SELECT id FROM tasks WHERE owner=?1 AND state='active'",
        [run.0],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Fault::Conflict("Only the active coordinator can do this"))
}

pub(in crate::engine) fn view(db: &Connection, space: i64, id: i64, detail: bool) -> Result<Task> {
    let mut stmt=db.prepare("SELECT
                 revision,origin,goal,json_quote(state),json_quote(notify),owner,turns,workflow,summary
                 FROM tasks WHERE space=?1 AND id=?2")?;
    let mut rows = stmt.query(params![space, id])?;
    let r = rows.next()?.ok_or(Fault::Missing)?;
    let mut task = Task {
        id,
        revision: r.get(0)?,
        origin: parse_uuid(&r.get::<_, String>(1)?)?,
        goal: r.get(2)?,
        state: serde_json::from_str(&r.get::<_, String>(3)?)?,
        notify: serde_json::from_str(&r.get::<_, String>(4)?)?,
        coordinator: r.get::<_, Option<i64>>(5)?.map(RunId),
        remaining_turns: r.get(6)?,
        workflow: r.get(7)?,
        summary: r.get(8)?,
        topics: db
            .prepare("SELECT DISTINCT topic FROM links WHERE task=?1 LIMIT 16")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?,
        workers: vec![],
        helpers: helpers(db, id)?,
        started_at: db.query_row(
            "SELECT (SELECT unixepoch(a.at) FROM activity a JOIN parts p ON p.run=a.run_id
                WHERE p.id=t.origin ORDER BY a.id LIMIT 1) FROM tasks t WHERE t.id=?1",
            [id],
            |r| r.get(0),
        )?,
        steps: steps(db, id)?,
        waits: waits(db, id)?,
        events: vec![],
    };
    task.workers = task.helpers.iter().map(|h| h.run_id).collect();
    if detail {
        task.events = events::latest(db, id, 12)?;
    }
    Ok(task)
}

fn steps(db: &Connection, task: i64) -> Result<Vec<StepStatus>> {
    db.prepare(
        "SELECT name,state,run,coalesce(spec->'$.needs','[]') FROM steps WHERE task=?1 ORDER BY rowid",
    )?
    .query_map([task], |r| {
        Ok((
            StepStatus {
                id: r.get(0)?,
                state: r.get(1)?,
                run_id: r.get::<_, Option<i64>>(2)?.map(RunId),
                needs: vec![],
            },
            r.get::<_, String>(3)?,
        ))
    })?
    .map(|row| {
        let (mut step, needs) = row?;
        step.needs = serde_json::from_str(&needs)?;
        Ok(step)
    })
    .collect()
}

fn waits(db: &Connection, task: i64) -> Result<Vec<Wait>> {
    Ok(db
        .prepare(
            "SELECT repository,build FROM checks WHERE task=?1 AND result IS NULL ORDER BY rowid",
        )?
        .query_map([task], |r| {
            Ok(Wait {
                title: format!("CI for {}", r.get::<_, String>(0)?),
                detail: format!("Waiting for build {}", r.get::<_, String>(1)?),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn helpers(db: &Connection, task: i64) -> Result<Vec<Helper>> {
    let mut stmt = db.prepare(
        "SELECT m.run, m.parent, r.task,
            json_object('state',r.state,'approval',r.snapshot->>'$.approval'),
            (SELECT message FROM activity WHERE run_id=m.run AND kind='operation' ORDER BY id DESC LIMIT 1),
            CASE WHEN r.state='completed' THEN substr(r.snapshot->>'$.chat.messages[#-1].text',1,240) END,
            (SELECT max(id) FROM activity WHERE run_id=m.run),
            (SELECT unixepoch(at) FROM activity WHERE run_id=m.run ORDER BY id LIMIT 1)
         FROM members m JOIN runs r ON r.id=m.run
         WHERE m.task=?1 AND m.role='worker' ORDER BY m.run",
    )?;
    let mut rows = stmt.query([task])?;
    let mut helpers = Vec::new();
    while let Some(r) = rows.next()? {
        helpers.push(Helper {
            run_id: RunId(r.get(0)?),
            parent: r.get::<_, Option<i64>>(1)?.map(RunId),
            goal: r.get(2)?,
            status: serde_json::from_str(&r.get::<_, String>(3)?)?,
            operation: r.get(4)?,
            result: r
                .get::<_, Option<String>>(5)?
                .and_then(|text| text.trim().lines().next().map(str::to_owned)),
            revision: r.get(6)?,
            started_at: r.get(7)?,
        });
    }
    Ok(helpers)
}

/// Reports whether this run helps a coordinator instead of speaking to the user.
pub(in crate::engine) fn is_worker(db: &Connection, run: RunId) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM members WHERE run=?1 AND role='worker'")?
        .exists([run.0])?)
}

/// The run that holds the message this task answers. Its folder is where the task works.
pub(in crate::engine) fn asked_by(db: &Connection, task: i64) -> Result<RunId> {
    Ok(db.query_row(
        "SELECT p.run FROM tasks t JOIN parts p ON p.id=t.origin WHERE t.id=?1",
        [task],
        |r| Ok(RunId(r.get(0)?)),
    )?)
}

/// The first run that coordinated this task.
pub(in crate::engine) fn first_owner(db: &Connection, task: i64) -> Result<Option<RunId>> {
    Ok(db
        .query_row(
            "SELECT run FROM members WHERE task=?1 AND role='owner' ORDER BY run LIMIT 1",
            [task],
            |r| Ok(RunId(r.get(0)?)),
        )
        .optional()?)
}

/// Builds the task board a member run sees; only the coordinator gets events and steering.
pub(in crate::engine) fn context(
    db: &Connection,
    space: i64,
    id: i64,
    run: RunId,
) -> Result<Value> {
    let mut task = view(db, space, id, true)?;
    let peers: String = db.query_row("SELECT peers FROM members WHERE run=?1", [run.0], |r| {
        r.get(0)
    })?;
    let input: Option<String> = db
        .query_row(
            "SELECT input FROM steps JOIN tasks ON tasks.id=steps.task WHERE run=?1",
            [run.0],
            |r| r.get(0),
        )
        .optional()?;
    if task.coordinator != Some(run) {
        task.events.clear();
        task.summary = None;
    }
    let mut board = json!({"task":task,"actor":run,"peers":serde_json::from_str::<Value>(&peers)?});
    if task.coordinator == Some(run) {
        let changes = db
            .prepare(
                "SELECT payload->>'$.data.text' FROM task_events WHERE task=?1 AND
                 kind IN ('task.steered','task.told') ORDER BY seq DESC LIMIT 8",
            )?
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let request: String = db.query_row(
            "SELECT message->>'text' FROM parts JOIN tasks ON tasks.origin=parts.id WHERE tasks.id=?1",
            [id],
            |r| r.get(0),
        )?;
        let fields = board.as_object_mut().ok_or(Fault::Missing)?;
        fields.insert("request".into(), json!(request));
        fields.insert("instructions_newest_first".into(), json!(changes));
    }
    if input.is_some() {
        board
            .as_object_mut()
            .ok_or(Fault::Missing)?
            .insert("step".into(), workflows::step_input(db, id, run)?);
    }
    Ok(board)
}

pub(in crate::engine) fn list(db: &Connection, space: i64, detail: bool) -> Result<Vec<Task>> {
    let mut stmt = db.prepare("SELECT id FROM tasks WHERE space=?1 ORDER BY id DESC LIMIT 32")?;
    stmt.query_map([space], |r| r.get(0))?
        .map(|id| view(db, space, id?, detail))
        .collect()
}

impl Engine {
    pub(crate) fn tasks(&self, space: i64) -> Result<Vec<Task>> {
        self.task_list(space, false)
    }
    pub(crate) fn task_list(&self, space: i64, detail: bool) -> Result<Vec<Task>> {
        spaces::project(&self.db, space)?;
        list(&self.db, space, detail)
    }
    pub(crate) fn task(&self, space: i64, id: i64) -> Result<Task> {
        view(&self.db, space, id, true)
    }
    pub(crate) fn current(&self, scope: code::Scope) -> Result<Option<Task>> {
        membership(&self.db, scope.run)?
            .map(|id| self.task(scope.space, id))
            .transpose()
    }
}
