mod approvals;
mod automations;
pub(crate) mod chat;
pub(crate) mod code;
pub(crate) mod connectors;
pub(crate) mod devices;
mod events;
mod hooks;
pub(crate) mod live;
mod personal;
mod readiness;
mod receipts;
pub(crate) mod reports;
pub(crate) mod review;
mod schedule;
mod spaces;
pub(crate) mod steps;
pub(crate) mod tasks;
mod topics;
mod transcript;
pub(crate) mod work;
pub(crate) mod workflows;

use dux_protocol::{ActivityKind, Decision, Run, RunId, Start, Status};
use dux_workflows::Action;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

#[derive(Debug)]
pub enum Fault {
    Invalid(&'static str),
    Missing,
    Provider(&'static str),
    Conflict(&'static str),
    Busy,
    Storage(Box<dyn std::error::Error + Send + Sync>),
}

impl From<rusqlite::Error> for Fault {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.into())
    }
}

impl From<serde_json::Error> for Fault {
    fn from(error: serde_json::Error) -> Self {
        Self::Storage(error.into())
    }
}

type Result<T> = std::result::Result<T, Fault>;

/// Caps concurrent model and script streams; admissions past the cap fail as busy.
use dux_workflows::queue::{Rotation, STREAMS as MAX_STREAMS};

pub struct Engine {
    db: Connection,
    rotation: Rotation,
    approvals: std::collections::HashMap<RunId, tokio::sync::oneshot::Sender<bool>>,
    pub(crate) streams: std::collections::HashMap<RunId, tokio::task::AbortHandle>,
}

/// Replaces a run's stored snapshot without changing whether the engine advances it.
fn save(db: &Connection, run: &Run) -> Result<()> {
    db.execute(
        "UPDATE runs SET snapshot=?1 WHERE id=?2",
        params![serde_json::to_string(run)?, run.id.0],
    )?;
    Ok(())
}

/// Parses a UUID that the server wrote to storage, so a bad value is a storage fault.
pub(crate) fn parse_uuid(text: &str) -> Result<Uuid> {
    Uuid::parse_str(text).map_err(|e| Fault::Storage(e.into()))
}

fn validate_task(task: &str) -> Result<()> {
    if task.len() > 512
        || task.chars().any(char::is_control)
        || task
            .trim_matches(|c: char| c.is_whitespace() || c == ';')
            .is_empty()
    {
        return Err(Fault::Invalid(
            "Supply a single-line task of up to 512 bytes",
        ));
    }
    Ok(())
}

impl Engine {
    pub fn open(db: Connection) -> Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
            PRAGMA synchronous = FULL;
            PRAGMA busy_timeout = 5000;
            CREATE TABLE IF NOT EXISTS runs (
                id INTEGER PRIMARY KEY,
                request_id TEXT UNIQUE NOT NULL,
                snapshot TEXT NOT NULL CHECK (json_valid(snapshot)),
                task TEXT AS (snapshot ->> 'task') NOT NULL,
                workflow TEXT AS (snapshot ->> 'workflow') NOT NULL,
                state TEXT AS (snapshot ->> 'state') NOT NULL,
                active INTEGER NOT NULL
            ) STRICT;
            CREATE INDEX IF NOT EXISTS pending ON runs(id) WHERE active = 1;
            CREATE INDEX IF NOT EXISTS runs_by_state ON runs(state, id);
            CREATE VIEW IF NOT EXISTS history AS
                SELECT runs.id AS run_id, entry.key + 1 AS step, entry.value AS message
                FROM runs, json_each(snapshot, '$.history') AS entry;",
        )?;
        spaces::schema(&db)?;
        chat::schema(&db)?;
        code::schema(&db)?;
        transcript::schema(&db)?;
        db.execute_batch(include_str!("engine/orchestration.sql"))?;
        topics::schema(&db)?;
        personal::schema(&db)?;
        db.execute_batch(include_str!("engine/live.sql"))?;
        let mut engine = Self {
            db,
            approvals: Default::default(),
            streams: Default::default(),
            rotation: Default::default(),
        };
        engine.recover_chat()?;
        Ok(engine)
    }

    /// Reports whether every stream slot is taken.
    fn at_capacity(&self) -> bool {
        self.streams.len().saturating_sub(self.approvals.len()) >= MAX_STREAMS
            || self.streams.len() >= MAX_STREAMS * 2
    }

    fn automation_full(&self) -> Result<bool> {
        let active:i64=self.db.query_row("SELECT count(*) FROM runs INDEXED BY runs_by_state JOIN code_runs c ON c.run_id=id
            WHERE state='generating' AND (c.parent IS NOT NULL OR c.schedule_id IS NOT NULL OR workflow='agent' OR
              EXISTS(SELECT 1 FROM deliveries d WHERE d.run=c.run_id) OR EXISTS(SELECT 1 FROM members m WHERE m.run=c.run_id))",
            [],|r|r.get(0))?;
        Ok(!dux_workflows::queue::can_start_automation(
            usize::try_from(active).map_err(|e| Fault::Storage(e.into()))?,
        ))
    }

    pub fn get(&self, id: Option<RunId>) -> Result<Option<Run>> {
        let snapshot: Option<String> = match id {
            Some(id) => Some(
                self.db
                    .query_row("SELECT snapshot FROM runs WHERE id = ?1", [id.0], |row| {
                        row.get(0)
                    })
                    .optional()?
                    .ok_or(Fault::Missing)?,
            ),
            None => self
                .db
                .query_row(
                    "SELECT snapshot FROM runs ORDER BY id DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?,
        };
        Ok(snapshot
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    }

    pub fn start(&mut self, start: Start) -> Result<Run> {
        self.start_in(None, start)
    }

    pub fn start_in(&mut self, space: Option<i64>, start: Start) -> Result<Run> {
        validate_task(&start.task)?;
        if let Some(id) = space {
            spaces::directory(&self.db, id)?;
        }
        if dux_workflows::find(&start.workflow).is_none() {
            return Err(Fault::Invalid("Unknown workflow"));
        }
        let tx = self.db.transaction()?;
        let key = start.request_id.to_string();
        let existing: Option<String> = tx
            .query_row(
                "SELECT snapshot FROM runs WHERE request_id = ?1",
                [&key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(snapshot) = existing {
            let run: Run = serde_json::from_str(&snapshot)?;
            if run.task != start.task
                || run.workflow != start.workflow
                || spaces::owner(&tx, run.id)? != space
            {
                return Err(Fault::Conflict(
                    "Request ID already used for a different task",
                ));
            }
            return Ok(run);
        }
        if tx
            .prepare("SELECT 1 FROM receipts WHERE id=?1")?
            .exists([&key])?
        {
            return Err(Fault::Conflict("Request ID reused with different input"));
        }
        let id = tx.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM runs", [], |r| {
            r.get(0)
        })?;
        let run = Run {
            id: RunId(id),
            workflow: start.workflow,
            task: start.task,
            status: Status::Queued,
            history: vec!["Task accepted".into()],
            draft: String::new(),
            chat: None,
        };
        tx.execute(
            "INSERT INTO runs (id, request_id, snapshot, active) VALUES (?1, ?2, ?3, 1)",
            params![id, key, serde_json::to_string(&run)?],
        )?;
        if let Some(space) = space {
            tx.execute(
                "INSERT INTO space_runs(run_id,space_id) VALUES(?1,?2)",
                params![run.id.0, space],
            )?;
            spaces::record(&tx, &run, ActivityKind::Started, "You", &run.task, None)?;
        }
        tx.commit()?;
        Ok(run)
    }

    pub fn tick(&mut self) -> Result<bool> {
        let mut query = self
            .db
            .prepare("SELECT snapshot FROM runs WHERE active = 1 ORDER BY id LIMIT 64")?;
        let pending = query
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        if pending.is_empty() {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        for snapshot in pending {
            let mut run: Run = serde_json::from_str(&snapshot)?;
            let instructions = if run.status == Status::Queued {
                spaces::instructions(&tx, run.id)?
            } else {
                Vec::new()
            };
            let action = dux_workflows::find(&run.workflow)
                .and_then(|plugin| (plugin.next)(&run, &instructions))
                .ok_or_else(|| Fault::Storage("Invalid workflow state".into()))?;
            let (kind, actor, message) = advance(&mut run, action)?;
            spaces::record(&tx, &run, kind, actor, message, None)?;
            let active = !matches!(run.status, Status::AwaitingApproval { .. });
            tx.execute(
                "UPDATE runs SET snapshot = ?1, active = ?2 WHERE id = ?3",
                params![serde_json::to_string(&run)?, active, run.id.0],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn decide(&mut self, id: RunId, decision: Decision) -> Result<Run> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let Status::AwaitingApproval { approval } = run.status else {
            return Err(Fault::Conflict("This run has no pending approval"));
        };
        if decision.approval != approval {
            return Err(Fault::Conflict("Stale approval"));
        }
        if run.chat.is_some() {
            return self.decide_code(run, decision);
        }
        let (status, event) = if decision.allow {
            (Status::Approved, "Handoff approved for export")
        } else {
            (Status::Rejected, "Handoff rejected")
        };
        run.status = status;
        run.history.push(event.into());
        let tx = self.db.transaction()?;
        let kind = if decision.allow {
            ActivityKind::Approved
        } else {
            ActivityKind::Rejected
        };
        spaces::record(&tx, &run, kind, "You", event, None)?;
        save(&tx, &run)?;
        tx.commit()?;
        Ok(run)
    }
}

fn advance(run: &mut Run, action: Action) -> Result<(ActivityKind, &'static str, &'static str)> {
    let (status, kind, actor, event) = match (run.status, action) {
        (Status::Queued, Action::Draft(text)) => {
            run.draft = text;
            (
                Status::Drafted,
                ActivityKind::Drafted,
                "Author",
                "Author drafted the handoff",
            )
        }
        (Status::Drafted, Action::RequestRevision) => (
            Status::Revising,
            ActivityKind::RevisionRequested,
            "Reviewer",
            "Reviewer requested a verification step",
        ),
        (Status::Revising, Action::Revise(text)) => {
            run.draft = text;
            (
                Status::Revised,
                ActivityKind::Revised,
                "Author",
                "Author added a verification step",
            )
        }
        (Status::Drafted | Status::Revised, Action::RequestApproval(message)) => (
            Status::AwaitingApproval {
                approval: Uuid::new_v4(),
            },
            ActivityKind::ApprovalRequested,
            "dux",
            message,
        ),
        _ => return Err(Fault::Storage("Invalid workflow transition".into())),
    };
    run.status = status;
    run.history.push(event.into());
    Ok((kind, actor, event))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(task: &str, workflow: &str) -> Start {
        Start {
            task: task.into(),
            workflow: workflow.into(),
            request_id: Uuid::new_v4(),
        }
    }

    fn engine() -> Engine {
        Engine::open(Connection::open_in_memory().expect("SQLite must open"))
            .expect("the schema must initialize")
    }

    #[test]
    fn rejects_invalid_goals_and_unknown_plugins_without_admitting_a_run() {
        let mut engine = engine();
        for input in [
            start("  ; ; ", "reviewed"),
            start("bad\x1b[2J", "solo"),
            start(&"é".repeat(257), "reviewed"),
            start("Goal", "missing"),
        ] {
            assert!(matches!(engine.start(input), Err(Fault::Invalid(_))));
        }
        assert_eq!(engine.get(None).expect("latest lookup must succeed"), None);
        engine
            .start(start(&"é".repeat(256), "solo"))
            .expect("512 bytes are permitted");
    }

    #[test]
    fn retry_returns_the_same_run_and_conflicting_reuse_fails() {
        let mut engine = engine();
        let request = start("One", "reviewed");
        let id = request.request_id;
        let run = engine.start(request).expect("a new request must succeed");
        let mut retry = start("One", "reviewed");
        retry.request_id = id;
        assert_eq!(
            engine.start(retry).expect("an exact retry must succeed"),
            run
        );
        let mut conflict = start("Two", "reviewed");
        conflict.request_id = id;
        assert!(matches!(engine.start(conflict), Err(Fault::Conflict(_))));
    }

    #[test]
    fn review_only_requests_missing_verification_and_solo_never_rewrites() {
        let mut engine = engine();
        for (workflow, task) in [
            ("solo", "One"),
            ("reviewed", "Two; Test retry"),
            ("reviewed", "Three; Save"),
        ] {
            engine
                .start(start(task, workflow))
                .expect("the plugin must load");
        }
        for _ in 0..4 {
            assert!(engine.tick().expect("a stage must finish"));
        }
        assert!(
            !engine
                .tick()
                .expect("every run should be paused for approval")
        );
        let read = |id| {
            engine
                .get(Some(RunId(id)))
                .expect("a run must be readable")
                .expect("the run was started")
        };
        assert_eq!(read(1).draft.trim(), "# One");
        assert_eq!(read(2).draft, "# Two\n\n- [ ] Test retry");
        assert_eq!(
            read(3).draft,
            "# Three\n\n- [ ] Save\n- [ ] Verify the result and record the evidence."
        );
        assert_eq!(read(2).history.len(), 3);
        assert_eq!(read(3).history.len(), 5);
    }
}

#[cfg(test)]
mod orchestration_tests;
#[cfg(test)]
mod recovery_tests;
