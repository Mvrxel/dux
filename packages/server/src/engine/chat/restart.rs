//! Picks up the work a stopped server left unfinished.

use super::{
    Generation, Progress,
    control::{Cause, MAX_ATTEMPTS, attempts, refresh_live, replace},
    history::generation,
};
use crate::engine::{
    Engine, Fault, Result, code, events, live, reports, save, spaces, tasks, transcript,
};
use dux_protocol::{ActivityKind, Run, RunId, Status, workflow};
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;

/// Restarts one run continues after by itself. Work that keeps stopping the server ends here.
const MAX_RESTARTS: i64 = 10;

/// Reports whether a run waits to continue after a restart.
pub(super) fn waiting(db: &Connection, run: RunId) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM restarts WHERE run=?1 AND waiting=1")?
        .exists([run.0])?)
}

/// Reports whether the saved steps of a run are enough to continue it. A script, an external
/// agent or code that ran before steps were saved could repeat an effect. An unsent report is
/// published as filed instead. Today a run that talks to the user never owns a task, so one
/// that does is from an older server.
fn continues(db: &Connection, run: &Run) -> Result<bool> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let task = tasks::membership(db, run.id)?;
    Ok(run.workflow != workflow::SCRIPT
        && !(run.workflow == workflow::CHAT && task.is_some())
        && chat.model != "external:codex"
        && !reports::announces(db, run.id)?
        && (transcript::steps(db, run.id)? > 0
            || !db
                .prepare("SELECT 1 FROM code_calls WHERE run_id=?1")?
                .exists([run.id.0])?)
        && attempts(db, run.id)? < MAX_ATTEMPTS - 1)
}

/// Stops the attempt the server lost and queues the run for a new one.
fn suspend(db: &Connection, run: &mut Run) -> Result<()> {
    code::abandon(db, run.chat.as_ref().ok_or(Fault::Missing)?.attempt_id)?;
    db.execute(
        "UPDATE proposals SET state='revoked' WHERE run=?1 AND progress='waiting' AND state IN ('pending','approved')",
        [run.id.0],
    )?;
    live::remove(db, run.id)?;
    db.execute(
        "INSERT INTO restarts VALUES(?1,1,1) ON CONFLICT(run) DO UPDATE SET count=count+1,waiting=1",
        [run.id.0],
    )?;
    run.status = Status::Queued;
    run.draft.clear();
    let label = "Server stopped during the response";
    run.history.push(label.into());
    spaces::record(db, run, ActivityKind::Interrupted, "dux", label, None)?;
    save(db, run)
}

impl Engine {
    /// Queues what a stopped server left running. The rest is marked as interrupted, and an
    /// effect with an unknown outcome is never repeated.
    pub(in crate::engine) fn recover_chat(&mut self) -> Result<()> {
        self.db.execute(
            "UPDATE proposals SET progress='uncertain' WHERE progress='running'",
            [],
        )?;
        let pending = self
            .db
            .prepare(
                "SELECT snapshot FROM runs WHERE state='generating' OR
                 (state='awaiting_approval' AND json_extract(snapshot,'$.chat') IS
                 NOT NULL AND NOT EXISTS(SELECT 1 FROM proposals p WHERE p.run=runs.id AND p.state='pending'))",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for json in pending {
            let mut run: Run = serde_json::from_str(&json)?;
            let restarts: i64 = self
                .db
                .query_row("SELECT count FROM restarts WHERE run=?1", [run.id.0], |r| {
                    r.get(0)
                })
                .optional()?
                .unwrap_or(0);
            if restarts < MAX_RESTARTS && continues(&self.db, &run)? {
                let tx = self.db.transaction()?;
                suspend(&tx, &mut run)?;
                tx.commit()?;
                continue;
            }
            if restarts >= MAX_RESTARTS {
                let label = "Interrupted repeatedly, so dux does not continue it by itself";
                spaces::record(
                    &self.db,
                    &run,
                    ActivityKind::Interrupted,
                    "dux",
                    label,
                    None,
                )?;
            }
            let chat = run.chat.ok_or(Fault::Missing)?;
            self.progress(run.id, chat.attempt_id, Progress::Interrupted)?;
        }
        Ok(())
    }

    /// Starts the next attempt of a run that was waiting after a restart.
    pub(super) fn restart(&mut self, space: i64, id: RunId) -> Result<Generation> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let tx = self.db.transaction()?;
        tx.execute("UPDATE restarts SET waiting=0 WHERE run=?1", [id.0])?;
        replace(&tx, &mut run, Cause::Restart)?;
        save(&tx, &run)?;
        let job = generation(&tx, space, &run)?;
        if let Some(task) = tasks::membership(&tx, id)? {
            events::emit(&tx, task, "run.resumed", "server", Some(id), json!({}))?;
        }
        if run.workflow == workflow::CHAT {
            refresh_live(&tx, space, &run, true)?;
        }
        tx.commit()?;
        Ok(job)
    }

    /// The oldest run that waits to continue after a restart.
    pub(in crate::engine) fn stopped_run(&self) -> Result<Option<(i64, RunId)>> {
        Ok(self
            .db
            .query_row(
                "SELECT s.space_id,w.run FROM restarts w JOIN runs r ON r.id=w.run
                 JOIN space_runs s ON s.run_id=w.run
                 WHERE w.waiting=1 AND r.state='queued' ORDER BY w.run LIMIT 1",
                [],
                |r| Ok((r.get(0)?, RunId(r.get(1)?))),
            )
            .optional()?)
    }
}
