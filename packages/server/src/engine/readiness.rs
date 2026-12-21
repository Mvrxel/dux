//! Selects work in priority order while stream slots remain.

use super::{
    Engine, Fault, Result,
    chat::Generation,
    code::Admission,
    events, reports, save, spaces,
    workflows::{self, Link},
};
use dux_protocol::{ActivityKind, Execute, Program, Prompt, RunId, Status, Step};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

impl Engine {
    pub(crate) fn ready(&mut self) -> Result<Option<Generation>> {
        if self.at_capacity() {
            return Ok(None);
        }
        let queued = self.queued_turn()?;
        let automation_full = self.automation_full()?;
        if queued.is_some()
            && self.rotation.prefer_pending_work()
            && !automation_full
            && let Some(work) = self.pending_work()?
        {
            self.rotation.dispatched(false);
            return Ok(Some(work));
        }
        if let Some((space, id)) = queued {
            self.rotation.dispatched(true);
            return self.release(space, id).map(Some);
        }
        if automation_full {
            return Ok(None);
        }
        self.rotation.dispatched(false);
        self.pending_work()
    }

    fn pending_work(&mut self) -> Result<Option<Generation>> {
        if let Some((space, id)) = self.stopped_run()? {
            return self.release(space, id).map(Some);
        }
        if let Some(report) = reports::next(&self.db)? {
            return self.admit_link(
                report.space,
                Prompt::new(report.model, report.goal),
                Link::Announce(report.task),
                None,
            );
        }
        let answered: Option<(i64, i64)> = self
            .db
            .query_row(
                "SELECT m.run,t.space FROM members m JOIN inbox i ON
                 i.id=m.question JOIN runs r ON r.id=m.run JOIN tasks t ON
                 t.id=m.task WHERE i.answer IS NOT NULL AND r.state='queued' AND
                 t.state IN ('active','waiting') ORDER BY m.run LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, space)) = answered {
            return self.release(space, RunId(id)).map(Some);
        }
        let deferred: Option<(i64, i64, bool)> = self
            .db
            .query_row(
                "SELECT
                 a.run, space_id, a.request->>'$.delivery.expected_attempt_id' =
                 r.snapshot->>'$.chat.attempt_id'
                 FROM anchors a JOIN space_runs s ON s.run_id=a.run JOIN runs r ON
                 r.id=a.deferred JOIN runs d ON d.id=a.run WHERE d.state='queued'
                 AND r.state IN ('completed','failed','cancelled','interrupted')
                 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, space, current)) = deferred {
            if current {
                return self.release(space, RunId(id)).map(Some);
            }
            self.cancel_deferred(RunId(id))?;
            return Ok(None);
        }
        let owner: Option<(i64, i64, String, String)> = self
            .db
            .query_row(
                "SELECT id,space,goal,model FROM tasks WHERE state='waiting' AND
                 wake=1 AND turns>0 ORDER BY id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((task, space, goal, model)) = owner {
            return self.admit_link(space, Prompt::new(model, goal), Link::Owner(task), None);
        }
        let followup: Option<(i64, i64, String, String)> = self
            .db
            .query_row(
                "SELECT d.rowid,t.space,d.followup,e.payload FROM deliveries d
                 JOIN task_events e ON d.event=e.id JOIN tasks t ON e.task=t.id
                 WHERE d.followup IS NOT NULL AND d.run IS NULL AND
                 t.state!='cancelled' ORDER BY d.rowid LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((delivery, space, script, payload)) = followup {
            let execute = Execute::new(
                Program::Run {
                    script: script.clone(),
                },
                json!({"event":serde_json::from_str::<Value>(&payload)?}),
            );
            return self.admit_link(
                space,
                Prompt::new("", format!("Run {script}")),
                Link::Followup(delivery),
                Some(execute),
            );
        }
        self.launch_queued()?;
        self.ready_step()
    }

    fn cancel_deferred(&mut self, id: RunId) -> Result<()> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        run.status = Status::Cancelled;
        let tx = self.db.transaction()?;
        tx.execute("UPDATE anchors SET deferred=NULL WHERE run=?1", [id.0])?;
        spaces::record(
            &tx,
            &run,
            ActivityKind::Cancelled,
            "dux",
            "Deferred target was replaced",
            None,
        )?;
        save(&tx, &run)?;
        tx.commit()?;
        Ok(())
    }

    fn ready_step(&mut self) -> Result<Option<Generation>> {
        let next: Option<(i64, i64, String, String)> = self
            .db
            .query_row(
                "SELECT t.id,space,model,spec FROM steps s JOIN tasks t ON
                 s.task=t.id WHERE t.state IN ('active','waiting') AND
                 s.state='pending' AND NOT EXISTS( SELECT 1 FROM
                 json_each(s.spec,'$.needs') n JOIN steps p ON p.task=s.task AND
                 p.name=n.value WHERE p.state!='completed') ORDER BY s.rowid LIMIT
                 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((task, space, model, spec)) = next else {
            return Ok(None);
        };
        let step: Step = serde_json::from_str(&spec)?;
        let input = match workflows::arguments(&self.db, task, &step) {
            Ok(input) => input,
            Err(Fault::Invalid(reason)) => {
                let tx = self.db.transaction()?;
                tx.execute(
                    "UPDATE steps SET state='failed' WHERE task=?1 AND name=?2",
                    params![task, step.id],
                )?;
                events::emit(
                    &tx,
                    task,
                    "step.failed",
                    "server",
                    None,
                    json!({"step":step.id,"reason":reason}),
                )?;
                workflows::skip(&tx, task)?;
                events::evaluate(&tx, task)?;
                tx.commit()?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let (prompt, execute) = if let Some(script) = step.script {
            (
                Prompt::new("", format!("Run {script}")),
                Some(Execute::new(Program::Run { script }, input)),
            )
        } else {
            let agent = step.agent.ok_or(Fault::Missing)?;
            let model = if agent.harness.as_deref() == Some("codex") {
                "external:codex".into()
            } else {
                model
            };
            (Prompt::new(model, agent.task), None)
        };
        self.admit_link(space, prompt, Link::Step(task, step.id), execute)
    }

    fn admit_link(
        &mut self,
        space: i64,
        prompt: Prompt,
        link: Link,
        execute: Option<Execute>,
    ) -> Result<Option<Generation>> {
        self.admit(
            space,
            prompt,
            Some(Admission {
                execute,
                link: Some(link),
                parent: None,
                schedule: None,
            }),
        )
        .map(|(_, job)| job)
    }
}
