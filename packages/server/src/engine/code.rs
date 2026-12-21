use super::{Engine, Fault, Result, chat, parse_uuid, spaces};
use dux_protocol::{
    ActivityKind, Approvals, Call, Decision, Execute, Program, Run, RunId, Save, Status,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use tokio::sync::oneshot;
use uuid::Uuid;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
    CREATE TABLE IF NOT EXISTS code_runs(
        run_id INTEGER PRIMARY KEY REFERENCES space_runs(run_id),
        request TEXT, parent INTEGER REFERENCES space_runs(run_id), schedule_id INTEGER,
        visible INTEGER NOT NULL DEFAULT 1
    ) STRICT;
    CREATE TABLE IF NOT EXISTS code_calls(
        id TEXT PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
        attempt TEXT NOT NULL, provider_id TEXT, source TEXT NOT NULL, state TEXT NOT NULL,
        message TEXT NOT NULL, parent TEXT REFERENCES code_calls(id),
        result TEXT, elapsed_ms INTEGER, UNIQUE(attempt,provider_id)
    ) STRICT;
    CREATE INDEX IF NOT EXISTS by_run ON code_calls(run_id);
    CREATE TABLE IF NOT EXISTS code_ops(
        id INTEGER PRIMARY KEY, call_id TEXT NOT NULL REFERENCES code_calls(id),
        name TEXT NOT NULL, approval TEXT UNIQUE, state TEXT NOT NULL
    ) STRICT;
    CREATE INDEX IF NOT EXISTS ops_for_call ON code_ops(call_id,id);
    CREATE INDEX IF NOT EXISTS runs_for_schedule ON code_runs(schedule_id);
    CREATE TABLE IF NOT EXISTS scripts(
        space INTEGER NOT NULL REFERENCES spaces(id), name TEXT NOT NULL, version INTEGER NOT NULL,
        source TEXT NOT NULL, call_id TEXT NOT NULL REFERENCES code_calls(id),
        UNIQUE(space,name,version),UNIQUE(space,name,call_id)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS schedules(
        id INTEGER PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), request_id TEXT UNIQUE NOT NULL,
        spec TEXT NOT NULL, next_at INTEGER NOT NULL, last_result TEXT, enabled INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX IF NOT EXISTS due ON schedules(enabled,next_at);")?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct Scope {
    pub space: i64,
    pub run: RunId,
    pub attempt: Uuid,
}

pub(crate) struct Admission {
    pub link: Option<super::workflows::Link>,
    pub execute: Option<Execute>,
    pub parent: Option<RunId>,
    pub schedule: Option<(i64, i64)>,
}

pub(super) fn install(db: &Connection, run: &Run, origin: &Admission) -> Result<()> {
    let request = origin
        .execute
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    db.execute(
        "INSERT INTO code_runs(run_id,request,parent,schedule_id,visible) VALUES(?1,?2,?3,?4,?5)",
        params![
            run.id.0,
            request,
            origin.parent.map(|p| p.0),
            origin.schedule.map(|s| s.0),
            origin.schedule.is_none() && origin.parent.is_none()
        ],
    )?;
    if let Some((id, next)) = origin.schedule {
        db.execute(
            "UPDATE schedules SET next_at=?2 WHERE id=?1",
            params![id, next],
        )?;
    }
    if let Some(parent) = origin.parent {
        let text = format!("Delegated to #{} · {}", run.id, run.task);
        db.execute(
            "INSERT INTO activity(run_id,kind,actor,message) VALUES(?1,'delegated','dux',?2)",
            params![parent.0, text],
        )?;
    }
    Ok(())
}

pub(super) fn program(db: &Connection, id: RunId) -> Result<Option<Execute>> {
    let data: Option<String> = db
        .query_row(
            "SELECT request FROM code_runs WHERE run_id=?1",
            [id.0],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(data.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(super) fn abandon(db: &Connection, attempt: Uuid) -> Result<()> {
    db.execute("UPDATE code_ops SET state=CASE WHEN state='running' THEN 'uncertain' ELSE 'cancelled' END
      WHERE state IN ('running','pending') AND call_id IN (SELECT id FROM code_calls WHERE attempt=?1)",[attempt.to_string()])?;
    db.execute(
        "UPDATE code_calls SET state='interrupted' WHERE state='running' AND attempt=?1",
        [attempt.to_string()],
    )?;
    Ok(())
}

fn record(db: &Connection, run: &Run, kind: ActivityKind, label: &str) -> Result<()> {
    spaces::record(db, run, kind, "Code", label, None)
}

impl Engine {
    pub(crate) fn execute(
        &mut self,
        space: i64,
        request: Execute,
        schedule: Option<(i64, i64)>,
    ) -> Result<(Run, Option<chat::Generation>)> {
        if !cfg!(target_os = "linux") {
            return Err(Fault::Invalid("Code Mode needs a supported Linux sandbox"));
        }
        if request.input.to_string().len() > dux_codemode::RESULT_LIMIT {
            return Err(Fault::Invalid("Script input exceeds 16 KiB"));
        }
        let task = match &request.program {
            Program::Eval { source }
                if source.trim().is_empty() || source.len() > dux_codemode::SOURCE_LIMIT =>
            {
                return Err(Fault::Invalid("Supply up to 32 KiB of JavaScript"));
            }
            Program::Eval { .. } => "Run JavaScript".into(),
            Program::Run { script } => {
                if let Some(name) = script.strip_prefix("project:") {
                    if !crate::project::valid_name(name) {
                        return Err(Fault::Invalid("Invalid project script name"));
                    }
                } else {
                    self.source(space, script)?;
                }
                format!("Run {script}")
            }
        };
        let prompt = dux_protocol::Prompt {
            reply_to: None,
            attention: None,
            delivery: None,
            model: String::new(),
            text: task,
            request_id: request.request_id,
            skills: vec![],
        };
        self.admit(
            space,
            prompt,
            Some(Admission {
                link: None,
                execute: Some(request),
                parent: None,
                schedule,
            }),
        )
    }

    pub(crate) fn active(&self, scope: Scope) -> Result<Run> {
        let run = self.get(Some(scope.run))?.ok_or(Fault::Missing)?;
        if run.status != Status::Generating
            || run.chat.as_ref().map(|c| c.attempt_id) != Some(scope.attempt)
            || spaces::owner(&self.db, run.id)? != Some(scope.space)
        {
            return Err(Fault::Conflict("This attempt is no longer active"));
        }
        Ok(run)
    }

    pub(crate) fn begin_call(
        &mut self,
        scope: Scope,
        source: String,
        provider: Option<String>,
        parent: Option<Uuid>,
    ) -> Result<Uuid> {
        let run = self.active(scope)?;
        let id = Uuid::new_v4();
        let message = run
            .chat
            .as_ref()
            .and_then(|chat| chat.messages.last())
            .and_then(|m| m.reply_to)
            .ok_or(Fault::Missing)?;
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO code_calls(id,run_id,attempt,provider_id,source,state,message,parent) VALUES(?1,?2,?3,?4,?5,'running',?6,?7)",
            params![id.to_string(),run.id.0,scope.attempt.to_string(),provider,source,message.to_string(),parent.map(|p|p.to_string())])?;
        record(
            &tx,
            &run,
            ActivityKind::CodeStarted,
            &format!("Call {:08x}", id.as_fields().0),
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub(crate) fn end_call(
        &mut self,
        scope: Scope,
        id: Uuid,
        result: Value,
        success: bool,
        ms: i64,
    ) -> Result<()> {
        let run = self.active(scope)?;
        let state = if success { "completed" } else { "failed" };
        let tx = self.db.transaction()?;
        tx.execute("UPDATE code_calls SET result=?2,state=?3,elapsed_ms=?4 WHERE id=?1 AND state='running'",
            params![id.to_string(),result.to_string(),state,ms])?;
        record(
            &tx,
            &run,
            ActivityKind::CodeFinished,
            &format!("Call {state} · {ms} ms"),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn calls(&self, space: i64, id: RunId) -> Result<Vec<Call>> {
        if spaces::owner(&self.db, id)? != Some(space) {
            return Err(Fault::Missing);
        }
        let mut stmt = self.db.prepare(
            "SELECT id,attempt,source,state,result,elapsed_ms,message,parent
             FROM code_calls WHERE run_id=?1 ORDER BY rowid DESC LIMIT 16",
        )?;
        let mut rows = stmt.query([id.0])?;
        let mut ops = self
            .db
            .prepare("SELECT name,state FROM code_ops WHERE call_id=?1 ORDER BY id LIMIT 64")?;
        let mut calls = Vec::new();
        while let Some(row) = rows.next()? {
            let uuid = |i: usize| -> Result<Uuid> { parse_uuid(&row.get::<_, String>(i)?) };
            let result: Option<String> = row.get(4)?;
            let operations = ops
                .query_map([row.get::<_, String>(0)?], |r| {
                    Ok(dux_protocol::Operation {
                        name: r.get(0)?,
                        state: r.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            calls.push(Call {
                message: uuid(6)?,
                parent: row
                    .get::<_, Option<String>>(7)?
                    .as_deref()
                    .map(parse_uuid)
                    .transpose()?,
                operations,
                id: uuid(0)?,
                run: id,
                attempt: uuid(1)?,
                source: row.get(2)?,
                state: row.get(3)?,
                result: result.map(|s| serde_json::from_str(&s)).transpose()?,
                elapsed_ms: row.get(5)?,
            });
        }
        Ok(calls)
    }

    pub(crate) fn save_script(&mut self, space: i64, save: Save) -> Result<String> {
        if !crate::project::valid_name(&save.name) {
            return Err(Fault::Invalid("Invalid script name"));
        }
        let tx = self.db.transaction()?;
        let key = save.from.to_string();
        let (source, run): (String, i64) = tx
            .query_row(
                "SELECT source,run_id FROM code_calls JOIN space_runs USING(run_id)
            WHERE id=?1 AND space_id=?2 AND state='completed'",
                params![key, space],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
        let prior: Option<i64> = tx
            .query_row(
                "SELECT version FROM scripts WHERE space=?1 AND name=?2 AND call_id=?3",
                params![space, save.name, key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(version) = prior {
            return Ok(format!("{}@{version}", save.name));
        }
        let version: i64 = tx.query_row(
            "INSERT INTO scripts(space,name,version,source,call_id)
             SELECT ?1,?2,COALESCE(MAX(version),0)+1,?3,?4
             FROM scripts WHERE space=?1 AND name=?2 RETURNING version",
            params![space, save.name, source, key],
            |r| r.get(0),
        )?;
        let reference = format!("{}@{version}", save.name);
        tx.execute(
            "INSERT INTO activity(run_id,kind,actor,message) VALUES(?1,'script_saved','dux',?2)",
            params![run, format!("Saved {reference}")],
        )?;
        tx.commit()?;
        Ok(reference)
    }

    pub(crate) fn scripts(&self, space: i64) -> Result<Vec<String>> {
        let mut stmt = self.db.prepare("SELECT name || '@' || version FROM scripts WHERE space=?1 ORDER BY rowid DESC LIMIT 128")?;
        Ok(stmt
            .query_map([space], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn source(&self, space: i64, reference: &str) -> Result<String> {
        let (name, version) = reference
            .rsplit_once('@')
            .ok_or(Fault::Invalid("Specify name@version or project:name"))?;
        let version = version
            .parse::<u32>()
            .map_err(|_parse| Fault::Invalid("Invalid script version"))?;
        self.db
            .query_row(
                "SELECT source FROM scripts WHERE space=?1 AND name=?2 AND version=?3",
                params![space, name, version],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Fault::Missing)
    }

    pub(crate) fn begin_op(
        &mut self,
        scope: Scope,
        call: Uuid,
        name: String,
        label: String,
        detail: Option<std::result::Result<String, &'static str>>,
    ) -> Result<(i64, Option<oneshot::Receiver<bool>>)> {
        let mut run = self.active(scope)?;
        // Read at every operation, so switching to Ask also covers work already running.
        let detail = match super::personal::approvals(&self.db)? {
            Approvals::Auto => None,
            Approvals::Ask => detail.transpose().map_err(Fault::Invalid)?,
        };
        let tx = self.db.transaction()?;
        if detail.is_some() && self.approvals.len() >= super::MAX_STREAMS {
            return Err(Fault::Busy);
        }
        let approval = detail.as_ref().map(|_| Uuid::new_v4());
        let state = if approval.is_some() {
            "pending"
        } else {
            "running"
        };
        tx.execute(
            "INSERT INTO code_ops(call_id,name,approval,state) VALUES(?1,?2,?3,?4)",
            params![
                call.to_string(),
                name,
                approval.map(|id| id.to_string()),
                state
            ],
        )?;
        let id = tx.last_insert_rowid();
        record(&tx, &run, ActivityKind::Operation, &label)?;
        if let (Some(approval), Some(detail)) = (approval, detail) {
            run.status = Status::AwaitingApproval { approval };
            run.draft = detail;
            record(
                &tx,
                &run,
                ActivityKind::ApprovalRequested,
                &format!("Approve {name}? Inspect the operation before allowing it."),
            )?;
            super::save(&tx, &run)?;
            if let Some(task) = super::tasks::membership(&tx, run.id)? {
                super::events::emit(
                    &tx,
                    task,
                    "approval.requested",
                    "server",
                    Some(run.id),
                    serde_json::json!({"operation":name,"approval":approval}),
                )?;
            }
        }
        tx.commit()?;
        let receiver = approval.map(|_| {
            let (send, recv) = oneshot::channel();
            self.approvals.insert(run.id, send);
            recv
        });
        Ok((id, receiver))
    }

    pub(super) fn decide_code(&mut self, mut run: Run, decision: Decision) -> Result<Run> {
        if !self.approvals.contains_key(&run.id) {
            return Err(Fault::Conflict("Expired operation"));
        }
        let tx = self.db.transaction()?;
        let (state, kind) = if decision.allow {
            ("running", ActivityKind::Approved)
        } else {
            ("denied", ActivityKind::Rejected)
        };
        if tx.execute(
            "UPDATE code_ops SET state=?2 WHERE approval=?1 AND state='pending'",
            params![decision.approval.to_string(), state],
        )? != 1
        {
            return Err(Fault::Conflict("Expired operation"));
        }
        run.status = Status::Generating;
        run.draft.clear();
        record(
            &tx,
            &run,
            kind,
            if decision.allow {
                "Operation approved"
            } else {
                "Operation denied"
            },
        )?;
        super::save(&tx, &run)?;
        if let Some(task) = super::tasks::membership(&tx, run.id)? {
            super::events::emit(
                &tx,
                task,
                "approval.decided",
                "user",
                Some(run.id),
                serde_json::json!({"allow":decision.allow,"approval":decision.approval}),
            )?;
        }
        tx.commit()?;
        if let Some(sender) = self.approvals.remove(&run.id)
            && sender.send(decision.allow).is_err()
        {
            return Err(Fault::Conflict("Operation stopped"));
        }
        Ok(run)
    }

    pub(crate) fn finish_op(&mut self, id: i64, success: bool) -> Result<()> {
        self.db.execute(
            "UPDATE code_ops SET state=?2 WHERE id=?1 AND state='running'",
            params![id, if success { "completed" } else { "failed" }],
        )?;
        Ok(())
    }

    pub(crate) fn code_runs(&self, space: i64) -> Result<Vec<RunId>> {
        let mut stmt = self.db.prepare(
            "SELECT run_id FROM code_runs JOIN space_runs USING(run_id)
             WHERE space_id=?1 ORDER BY run_id DESC LIMIT 64",
        )?;
        Ok(stmt
            .query_map([space], |r| Ok(RunId(r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn child(&self, parent: RunId, child: RunId) -> Result<Run> {
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM code_runs WHERE run_id=?1 AND parent=?2
                UNION ALL SELECT 1 FROM members m JOIN tasks t ON t.id=m.task WHERE m.run=?1 AND m.role='worker' AND t.owner=?2 AND t.state='active')",
            params![child.0, parent.0],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Missing);
        }
        self.get(Some(child))?.ok_or(Fault::Missing)
    }
}
