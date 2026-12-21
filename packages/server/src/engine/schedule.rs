use super::{Engine, Fault, Result, automations, chat, spaces, topics};
use croner::Cron;
use dux_protocol::{Execute, Message, Notify, Program, Role, Run, Schedule, Scheduled, Status};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

fn next(schedule: &Schedule, now: Timestamp) -> Result<i64> {
    if schedule.cron.len() > 128 || schedule.cron.split_whitespace().count() != 5 {
        return Err(Fault::Invalid("Supply a five-field cron expression"));
    }
    let local = now
        .in_tz(&schedule.timezone)
        .map_err(|_invalid| Fault::Invalid("Unknown timezone"))?;
    let cron = schedule
        .cron
        .parse::<Cron>()
        .map_err(|_invalid| Fault::Invalid("Invalid cron expression"))?;
    Ok(cron
        .find_next_occurrence(&local, false)
        .map_err(|_invalid| Fault::Invalid("No next occurrence"))?
        .timestamp()
        .as_second())
}

pub(super) fn settle(db: &Connection, run: &Run) -> Result<()> {
    if run.workflow != dux_protocol::workflow::SCRIPT {
        return Ok(());
    }
    let row: Option<(i64, String, Option<String>)> = db
        .query_row(
            "SELECT s.id,s.spec,s.last_result FROM schedules s
         JOIN code_runs r ON r.schedule_id=s.id WHERE r.run_id=?1",
            [run.id.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((id, spec, prior)) = row {
        let config: Schedule = serde_json::from_str(&spec)?;
        let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
        let result = serde_json::to_string(&(run.status, chat.answer(), &chat.error))?;
        let visible = match config.notify {
            Notify::Always => true,
            Notify::Never => false,
            Notify::OnFailure => run.status != Status::Completed,
            Notify::OnChange => prior.as_ref() != Some(&result),
        };
        db.execute(
            "UPDATE schedules SET last_result=?2 WHERE id=?1",
            params![id, result],
        )?;
        db.execute(
            "UPDATE code_runs SET visible=?2 WHERE run_id=?1",
            params![run.id.0, visible],
        )?;
        if visible {
            announce(db, run)?;
        }
    }
    Ok(())
}

/// Writes a result that should be seen into a conversation. A project lists the run itself.
fn announce(db: &Connection, run: &Run) -> Result<()> {
    let space = spaces::owner(db, run.id)?.ok_or(Fault::Missing)?;
    if spaces::project(db, space)?.is_some() {
        return Ok(());
    }
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let request = chat.messages.first().ok_or(Fault::Missing)?;
    topics::quiet(db, space, request)?;
    let name = run.task.strip_prefix("Run ").unwrap_or(&run.task);
    let text = if run.status == Status::Completed {
        format!("Scheduled script `{name}` returned:\n\n{}", chat.answer())
    } else {
        format!(
            "Scheduled script `{name}` did not finish. {}",
            chat.error.as_deref().unwrap_or("It was interrupted.")
        )
    };
    let id = uuid::Uuid::new_v4();
    topics::part(
        db,
        space,
        &Message {
            id,
            run_id: run.id,
            reply_to: Some(request.id),
            role: Role::Assistant,
            text,
        },
        id,
    )
}

impl Engine {
    pub(crate) fn schedule(&mut self, space: i64, spec: Schedule) -> Result<Scheduled> {
        match (&spec.script, &spec.workflow) {
            (Some(script), None) => {
                self.source(space, script)?;
            }
            (None, Some(workflow)) => {
                self.workflow(space, workflow)?;
                automations::notification(spec.notify)?;
            }
            _ => return Err(Fault::Invalid("Schedule one script or one workflow")),
        }
        if spec.input.to_string().len() > dux_codemode::RESULT_LIMIT {
            return Err(Fault::Invalid("Script input exceeds 16 KiB"));
        }
        let at = next(&spec, Timestamp::now())?;
        let data = serde_json::to_string(&spec)?;
        let key = spec.request_id.to_string();
        let prior = self
            .db
            .query_row(
                "SELECT id,next_at FROM schedules
             WHERE request_id=?1 AND space=?2 AND spec=?3 AND enabled",
                params![key, space, data],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, next_at)) = prior {
            return Ok(Scheduled {
                id,
                schedule: spec,
                next_at,
            });
        }
        let created = self.db.execute(
            "INSERT OR IGNORE INTO schedules(space,spec,request_id,next_at,enabled)
             SELECT ?1,?2,?3,?4,1 WHERE (SELECT COUNT(*) FROM schedules WHERE space=?1 AND enabled)<64",
            params![space,data,key,at],
        )?;
        if created != 1 {
            return Err(Fault::Conflict("Schedule limit or request ID already used"));
        }
        Ok(Scheduled {
            id: self.db.last_insert_rowid(),
            schedule: spec,
            next_at: at,
        })
    }

    pub(crate) fn schedules(&self, space: i64) -> Result<Vec<Scheduled>> {
        spaces::project(&self.db, space)?;
        let mut stmt = self.db.prepare(
            "SELECT id,spec,next_at FROM schedules WHERE space=?1 AND enabled ORDER BY id",
        )?;
        let mut rows = stmt.query([space])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(Scheduled {
                id: row.get(0)?,
                schedule: serde_json::from_str(&row.get::<_, String>(1)?)?,
                next_at: row.get(2)?,
            });
        }
        Ok(items)
    }

    pub(crate) fn unschedule(&mut self, space: i64, id: i64) -> Result<()> {
        if self.db.execute(
            "UPDATE schedules SET enabled=0 WHERE space=?1 AND id=?2",
            params![space, id],
        )? == 0
        {
            return Err(Fault::Missing);
        }
        automations::unschedule(&self.db, id)
    }

    pub(crate) fn due(
        &mut self,
        now: Timestamp,
    ) -> Result<Option<(Run, Option<chat::Generation>)>> {
        let row: Option<(i64, i64, String)> = self
            .db
            .query_row(
                "SELECT s.id,space,spec FROM schedules s WHERE enabled AND next_at<=?1
             AND NOT EXISTS (
                 SELECT 1 FROM code_runs c JOIN runs r ON r.id=c.run_id
                 WHERE c.schedule_id=s.id AND state IN ('generating','awaiting_approval')
             ) AND NOT EXISTS (
                 SELECT 1 FROM launches l LEFT JOIN tasks t ON t.id=l.task
                 WHERE l.source='schedule:'||s.id AND l.failure IS NULL
                 AND (l.task IS NULL OR t.state IN ('active','waiting'))
             ) ORDER BY next_at,id LIMIT 1",
                [now.as_second()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, space, spec)) = row else {
            return Ok(None);
        };
        let spec: Schedule = serde_json::from_str(&spec)?;
        let at = next(&spec, now)?;
        let Some(script) = spec.script else {
            let tx = self.db.transaction()?;
            automations::occurrence(&tx, space, id, at, &spec)?;
            tx.execute(
                "UPDATE schedules SET next_at=?2 WHERE id=?1",
                params![id, at],
            )?;
            tx.commit()?;
            return Ok(None);
        };
        self.execute(
            space,
            Execute::new(Program::Run { script }, spec.input),
            Some((id, at)),
        )
        .map(Some)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::engine::code::Scope;
    use dux_protocol::{OpenSpace, Save};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn one_run_per_occurrence_and_only_changed_results_in_chat() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = engine
            .open_space(OpenSpace {
                directory: "/work".into(),
                name: "qa".into(),
            })
            .expect("space")
            .id;
        let (initial, job) = engine
            .execute(
                space,
                Execute::new(
                    Program::Eval {
                        source: "return 1".into(),
                    },
                    json!({}),
                ),
                None,
            )
            .expect("initial");
        let attempt = job.expect("job").attempt;
        let scope = Scope {
            space,
            run: initial.id,
            attempt,
        };
        let call = engine
            .begin_call(scope, "return 1".into(), None, None)
            .expect("begin");
        engine
            .end_call(scope, call, json!(1), true, 1)
            .expect("end");
        engine
            .progress(scope.run, attempt, chat::Progress::Completed(None))
            .expect("finish");
        let script = engine
            .save_script(
                space,
                Save {
                    name: "report".into(),
                    from: call,
                },
            )
            .expect("version");
        let mut spec = Schedule {
            request_id: Uuid::new_v4(),
            script: Some(script),
            workflow: None,
            cron: "* * * * *".into(),
            timezone: "UTC".into(),
            notify: Notify::OnChange,
            input: json!({}),
        };
        let first = engine.schedule(space, spec.clone()).expect("create");
        let mut at = first.next_at;
        let mut visible = 1;
        for (text, changed) in [("1", true), ("1", false), ("2", true)] {
            let now = Timestamp::from_second(at).expect("timestamp");
            let (run, job) = engine.due(now).expect("tick").expect("one occurrence");
            assert!(engine.due(now).expect("retry").is_none());
            let job = job.expect("scheduled job");
            assert!(job.execute.is_some());
            engine
                .progress(run.id, job.attempt, chat::Progress::Text(text.into()))
                .expect("result");
            engine
                .progress(run.id, job.attempt, chat::Progress::Completed(None))
                .expect("done");
            assert!(engine.due(now).expect("same minute").is_none());
            visible += usize::from(changed);
            assert_eq!(
                engine.space(space, None).expect("timeline").entries.len(),
                visible
            );
            assert_eq!(
                engine
                    .space(space, Some(run.id))
                    .expect("history")
                    .entries
                    .last()
                    .map(|e| e.run.id),
                Some(run.id)
            );
            at += 60;
        }
        spec.cron = "0 9 * * 1-5".into();
        spec.timezone = "Europe/Warsaw".into();
        let friday: Timestamp = "2026-03-27T09:00:00Z".parse().expect("date");
        assert_eq!(
            next(&spec, friday).expect("next weekday"),
            "2026-03-30T07:00:00Z"
                .parse::<Timestamp>()
                .expect("summer time")
                .as_second()
        );
    }
}
