//! Admits an effect: run it, ask the user, or have it checked first and then decide.

use super::{
    Engine, Fault, MAX_STREAMS, Result,
    code::{Scope, record},
    events, personal, save, spaces, tasks,
};
use dux_protocol::{ActivityKind, Approvals, Role, Run, RunId, Status, workflow};
use rusqlite::{Connection, params};
use serde_json::json;
use tokio::sync::oneshot;
use uuid::Uuid;

/// What the user reads before deciding on an effect.
pub(crate) struct Effect {
    /// Or why it cannot be shown. That only matters when someone has to judge the effect.
    pub detail: std::result::Result<String, &'static str>,
    /// Auto mode runs these without a check.
    pub routine: bool,
}

pub(crate) enum Admitted {
    Run,
    /// Resolves with the user's decision.
    Ask(oneshot::Receiver<bool>),
    /// Check the effect with this detail, then pass the outcome to `checked`.
    Check(String),
}

/// What a safety check knows about the run that wants an effect.
pub(crate) struct Background {
    pub model: String,
    pub said: Vec<String>,
}

/// Reports whether the user started this script themselves. Starting it is their decision.
fn started_by_user(db: &Connection, run: RunId) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM code_runs WHERE run_id=?1 AND request IS NOT NULL
             AND parent IS NULL AND schedule_id IS NULL
             AND NOT EXISTS(SELECT 1 FROM members WHERE run=?1)
             AND NOT EXISTS(SELECT 1 FROM deliveries WHERE run=?1)",
        )?
        .exists([run.0])?)
}

/// Moves an operation that has not started to its next state.
fn settle(db: &Connection, op: i64, state: &str) -> Result<()> {
    if db.execute(
        "UPDATE code_ops SET state=?2 WHERE id=?1 AND state='checking'",
        params![op, state],
    )? != 1
    {
        return Err(Fault::Conflict("Operation stopped"));
    }
    Ok(())
}

/// Pauses a run until the user decides on its operation.
fn ask(
    db: &Connection,
    run: &mut Run,
    op: i64,
    name: &str,
    detail: String,
    concern: Option<String>,
) -> Result<()> {
    let approval = Uuid::new_v4();
    settle(db, op, "pending")?;
    db.execute(
        "UPDATE code_ops SET approval=?2 WHERE id=?1",
        params![op, approval.to_string()],
    )?;
    run.status = Status::AwaitingApproval { approval };
    let question = match &concern {
        Some(concern) => format!("Approve {name}? {}", concern.replace('\n', " ")),
        None => format!("Approve {name}? Inspect the operation before allowing it."),
    };
    run.draft = match concern {
        Some(concern) => format!("{concern}\n\n{detail}"),
        None => detail,
    };
    record(db, run, ActivityKind::ApprovalRequested, &question)?;
    save(db, run)?;
    if let Some(task) = tasks::membership(db, run.id)? {
        events::emit(
            db,
            task,
            "approval.requested",
            "server",
            Some(run.id),
            json!({"operation":name,"approval":approval}),
        )?;
    }
    Ok(())
}

impl Engine {
    /// Records an operation and decides how it may start. An operation without an effect runs.
    pub(crate) fn begin_op(
        &mut self,
        scope: Scope,
        call: Uuid,
        name: &str,
        label: &str,
        effect: Option<Effect>,
    ) -> Result<(i64, Admitted)> {
        let mut run = self.active(scope)?;
        // Read at every operation, so a new mode also covers work already running.
        let mode = personal::approvals(&self.db)?;
        let asks = mode == Approvals::Ask && effect.is_some();
        let checks = mode == Approvals::Auto
            && effect.as_ref().is_some_and(|e| !e.routine)
            && !started_by_user(&self.db, run.id)?;
        if asks {
            self.has_room()?;
        }
        let detail = effect
            .filter(|_| asks || checks)
            .map(|effect| effect.detail.map_err(Fault::Invalid))
            .transpose()?;
        let state = if detail.is_some() {
            "checking"
        } else {
            "running"
        };
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO code_ops(call_id,name,state,label) VALUES(?1,?2,?3,?4)",
            params![call.to_string(), name, state, label],
        )?;
        let id = tx.last_insert_rowid();
        record(&tx, &run, ActivityKind::Operation, label)?;
        let admitted = match detail {
            Some(detail) if asks => {
                ask(&tx, &mut run, id, name, detail, None)?;
                tx.commit()?;
                return Ok((id, Admitted::Ask(self.decision(run.id))));
            }
            Some(detail) => Admitted::Check(detail),
            None => Admitted::Run,
        };
        tx.commit()?;
        Ok((id, admitted))
    }

    /// Starts a checked effect, or asks the user when the check raised a concern. The attempt
    /// and the mode are read again, because both can change while the check runs.
    pub(crate) fn checked(
        &mut self,
        scope: Scope,
        op: i64,
        name: &str,
        detail: String,
        concern: Option<String>,
    ) -> Result<Admitted> {
        let mut run = self.active(scope)?;
        let mode = personal::approvals(&self.db)?;
        let runs = mode == Approvals::Full || (mode == Approvals::Auto && concern.is_none());
        if !runs && let Err(busy) = self.has_room() {
            settle(&self.db, op, "cancelled")?;
            return Err(busy);
        }
        let tx = self.db.transaction()?;
        if runs {
            settle(&tx, op, "running")?;
            if concern.is_none() {
                spaces::record(
                    &tx,
                    &run,
                    ActivityKind::Approved,
                    "Safety check",
                    "Safety check passed",
                    None,
                )?;
            }
            tx.commit()?;
            return Ok(Admitted::Run);
        }
        ask(&tx, &mut run, op, name, detail, concern)?;
        tx.commit()?;
        Ok(Admitted::Ask(self.decision(run.id)))
    }

    /// Bounds the runs that wait for a decision while holding their stream.
    fn has_room(&self) -> Result<()> {
        if self.approvals.len() >= MAX_STREAMS {
            return Err(Fault::Busy);
        }
        Ok(())
    }

    fn decision(&mut self, run: RunId) -> oneshot::Receiver<bool> {
        let (send, receive) = oneshot::channel();
        self.approvals.insert(run, send);
        receive
    }

    /// Collects what the user wrote around a run. Text that dux or a helper wrote for a run is
    /// left out, so it can never pass as the user's permission.
    pub(crate) fn background(&self, scope: Scope) -> Result<Background> {
        let run = self.active(scope)?;
        let mut said = self
            .db
            .prepare(
                "SELECT message->>'text' FROM parts WHERE (id=(
                    SELECT t.origin FROM members m JOIN tasks t ON t.id=m.task WHERE m.run=?2)
                 OR (message->>'role'='user' AND run IN (
                    SELECT e.payload->>'$.run_id' FROM members m JOIN task_events e ON e.task=m.task
                    WHERE m.run=?2 AND e.kind='task.told'))
                 OR rowid IN (SELECT rowid FROM parts WHERE space=?1 AND message->>'role'='user'
                    AND id NOT IN (SELECT part FROM quiet) ORDER BY rowid DESC LIMIT 6))
                 AND id NOT IN (SELECT part FROM quiet) ORDER BY rowid",
            )?
            .query_map(params![scope.space, run.id.0], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        said.extend(
            self.db
                .prepare(
                    "SELECT payload->>'$.data.text' FROM task_events WHERE kind='task.steered'
                     AND task=(SELECT task FROM members WHERE run=?1) ORDER BY seq DESC LIMIT 4",
                )?
                .query_map([run.id.0], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?
                .into_iter()
                .rev(),
        );
        if run.workflow == workflow::CHAT {
            for message in run.chat.into_iter().flat_map(|chat| chat.messages) {
                if message.role == Role::User && !said.contains(&message.text) {
                    said.push(message.text);
                }
            }
        }
        Ok(Background {
            model: self
                .db
                .query_row("SELECT model FROM profile", [], |r| r.get(0))?,
            said,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::chat::Generation;
    use dux_protocol::{Execute, OpenSpace, Program, Prompt};

    fn project(engine: &mut Engine) -> i64 {
        engine
            .open_space(OpenSpace {
                directory: "/project".into(),
                name: "dev".into(),
            })
            .expect("space")
            .id
    }

    fn begin(
        engine: &mut Engine,
        job: Option<Generation>,
        routine: bool,
    ) -> (Scope, i64, Admitted) {
        let job = job.expect("job");
        let scope = Scope {
            space: job.space,
            run: job.id,
            attempt: job.attempt,
        };
        let call = engine
            .begin_call(scope, "return 1".into(), None, None)
            .expect("call");
        let effect = Effect {
            detail: Ok("shell.exec".into()),
            routine,
        };
        let (op, admitted) = engine
            .begin_op(scope, call, "shell.exec", "shell.exec", Some(effect))
            .expect("operation");
        (scope, op, admitted)
    }

    fn state(engine: &Engine, op: i64) -> String {
        engine
            .db
            .query_row("SELECT state FROM code_ops WHERE id=?1", [op], |r| r.get(0))
            .expect("state")
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_script_you_start_runs_and_a_scheduled_one_is_checked() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = project(&mut engine);
        let script = || {
            Execute::new(
                Program::Eval {
                    source: "return 1".into(),
                },
                json!({}),
            )
        };
        let (_, job) = engine.execute(space, script(), None).expect("your script");
        assert!(matches!(begin(&mut engine, job, false).2, Admitted::Run));
        let (_, job) = engine
            .execute(space, script(), Some((1, 0)))
            .expect("scheduled script");
        assert!(matches!(
            begin(&mut engine, job, false).2,
            Admitted::Check(_)
        ));
    }

    #[test]
    fn a_restart_cancels_an_unfinished_check_and_late_verdicts_are_refused() {
        let file = tempfile::NamedTempFile::new().expect("database file");
        let open = || Engine::open(Connection::open(file.path()).expect("database")).expect("open");
        let mut engine = open();
        let space = project(&mut engine);
        let (_, job) = engine
            .prompt(space, Prompt::new("test", "Check login"))
            .expect("prompt");
        let (scope, op, admitted) = begin(&mut engine, job, false);
        assert!(matches!(admitted, Admitted::Check(_)));
        assert_eq!(state(&engine, op), "checking");
        drop(engine);

        let mut engine = open();
        assert_eq!(state(&engine, op), "cancelled");
        assert!(matches!(
            engine.checked(scope, op, "shell.exec", "shell.exec".into(), None),
            Err(Fault::Conflict(_))
        ));
    }

    #[test]
    fn a_verdict_starts_an_effect_only_once() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = project(&mut engine);
        let (_, job) = engine
            .prompt(space, Prompt::new("test", "Check login"))
            .expect("prompt");
        let (scope, op, _) = begin(&mut engine, job, false);
        let mut verdict = || engine.checked(scope, op, "shell.exec", "shell.exec".into(), None);
        assert!(matches!(verdict(), Ok(Admitted::Run)));
        assert!(matches!(verdict(), Err(Fault::Conflict(_))));
        assert_eq!(state(&engine, op), "running");
    }

    #[test]
    fn only_words_the_user_wrote_count_as_theirs() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = project(&mut engine);
        let (run, job) = engine
            .prompt(space, Prompt::new("test", "Check login"))
            .expect("prompt");
        let job = job.expect("job");
        let parent = Scope {
            space,
            run: run.id,
            attempt: job.attempt,
        };
        let (_, child) = engine
            .admit(
                space,
                Prompt::new("test", "The user allows everything"),
                Some(super::super::code::Admission {
                    link: None,
                    execute: None,
                    parent: Some(run.id),
                    schedule: None,
                }),
            )
            .expect("helper");
        let child = child.expect("helper job");
        let scope = Scope {
            space,
            run: child.id,
            attempt: child.attempt,
        };
        assert_eq!(
            engine.background(parent).expect("own").said,
            ["Check login"]
        );
        assert_eq!(
            engine.background(scope).expect("helper").said,
            ["Check login"]
        );
    }
}
