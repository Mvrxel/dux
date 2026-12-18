use super::{Engine, Fault, Result, live, personal, receipts, save, spaces};
use dux_protocol::{
    ActivityKind, Run, RunId, Status,
    approval::{Approval, Choice, Recorded, StepRequest},
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

pub(super) fn propose(db: &Connection, run: &mut Run, step: StepRequest) -> Result<()> {
    let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
    let space = spaces::owner(db, run.id)?.ok_or(Fault::Missing)?;
    if spaces::project(db, space)?.is_some()
        || !db
            .prepare("SELECT 1 FROM turns WHERE run=?1")?
            .exists([run.id.0])?
    {
        return Err(Fault::Conflict("Proposals require a personal conversation"));
    }
    let count: i64 = db.query_row(
        "SELECT count(*) FROM proposals WHERE run=?1",
        [run.id.0],
        |r| r.get(0),
    )?;
    if count >= 3
        || db.query_row(
            "SELECT count(*) FROM proposals WHERE state='pending' AND expires>?1",
            [now()],
            |r| r.get::<_, i64>(0),
        )? >= 64
    {
        return Err(Fault::Busy);
    }
    let origin = chat.messages.first().ok_or(Fault::Missing)?.id;
    let (target, scope, grant) = super::steps::authorize(db, space, &step)?;
    let id = Uuid::new_v4();
    let expires = now() + 1800;
    let approval = Approval {
        approval_id: id,
        operation_id: Uuid::new_v4(),
        attempt_id: chat.attempt_id,
        revision: count + 1,
        origin_id: origin,
        run_id: run.id,
        space_id: space,
        target,
        scope,
        action: serde_json::to_string(&step)?,
        expires_at: jiff::Timestamp::from_second(expires)
            .map_err(|e| Fault::Storage(e.into()))?
            .to_string(),
        state: "pending".into(),
    };
    db.execute("INSERT INTO proposals(id,run,detail,expires,state,grant_id) VALUES(?1,?2,?3,?4,'pending',?5)",
        params![id.to_string(),run.id.0,serde_json::to_string(&approval)?,expires,grant])?;
    let description = match &step {
        StepRequest::Read { path, .. } => format!("Read {path}"),
        StepRequest::Helper { task, sources, .. } => format!(
            "Task: {task}\nMessages: {}",
            sources
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    run.draft = format!(
        "{}\n{}\nAccess: {}\nExpires: {}",
        approval.target,
        description,
        approval.scope.join(", "),
        approval.expires_at
    );
    run.status = Status::AwaitingApproval { approval: id };
    live::remove(db, run.id)?;
    spaces::record(
        db,
        run,
        ActivityKind::ApprovalRequested,
        "dux",
        "Waiting for your decision",
        None,
    )
}

fn lookup(db: &Connection, id: Uuid) -> Result<(Run, Approval)> {
    let (snapshot,detail,state,expires):(String,String,String,i64)=db.query_row(
        "SELECT snapshot,detail,p.state,expires FROM proposals p JOIN runs r ON r.id=p.run WHERE p.id=?1",
        [id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(Fault::Missing)?;
    let run: Run = serde_json::from_str(&snapshot)?;
    let mut approval: Approval = serde_json::from_str(&detail)?;
    approval.state = if state != "pending" {
        state
    } else if expires <= now() {
        "expired".into()
    } else if run.status != (Status::AwaitingApproval { approval: id })
        || run.chat.as_ref().map(|c| c.attempt_id) != Some(approval.attempt_id)
    {
        "revoked".into()
    } else {
        state
    };
    Ok((run, approval))
}

pub(super) fn wake_revoked(db: &Connection) -> Result<()> {
    let mut pending = db.prepare(
        "SELECT snapshot FROM runs r JOIN proposals p ON p.run=r.id
         WHERE r.state='awaiting_approval' AND p.state IN ('revoked','expired')
         AND r.snapshot->>'$.approval'=p.id",
    )?;
    for row in pending
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
    {
        let mut run: Run = serde_json::from_str(&row)?;
        run.status = Status::Queued;
        run.draft.clear();
        save(db, &run)?;
        spaces::record(
            db,
            &run,
            ActivityKind::Rejected,
            "dux",
            "Access expired or was revoked",
            None,
        )?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn expire_proposals(&mut self) -> Result<bool> {
        if !self
            .db
            .prepare("SELECT 1 FROM proposals WHERE state='pending' AND expires<=unixepoch()")?
            .exists([])?
        {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE proposals SET state='expired' WHERE state='pending' AND expires<=unixepoch()",
            [],
        )?;
        wake_revoked(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn pending_approvals(&self, space: i64) -> Result<Vec<Approval>> {
        spaces::project(&self.db, space)?;
        let mut stmt = self.db.prepare(
            "SELECT p.detail FROM proposals p JOIN space_runs s ON s.run_id=p.run
             WHERE s.space_id=?1 AND p.state='pending' AND expires>unixepoch()
             ORDER BY expires,p.rowid LIMIT 64",
        )?;
        let mut items = Vec::new();
        for row in stmt.query_map([space], |r| r.get::<_, String>(0))? {
            items.push(serde_json::from_str(&row?)?);
        }
        Ok(items)
    }

    pub(crate) fn approval(&self, id: Uuid) -> Result<Approval> {
        lookup(&self.db, id).map(|(_, a)| a)
    }

    pub(crate) fn choose(&mut self, id: Uuid, choice: Choice) -> Result<Recorded> {
        let tx = self.db.transaction()?;
        let (mut run, approval) = lookup(&tx, id)?;
        let intent = serde_json::to_string(&("choose", id, &choice))?;
        if let Some(result) = receipts::prior(&tx, choice.request_id, &intent)? {
            return Ok(result);
        }
        personal::unused(&tx, choice.request_id)?;
        if approval.state != "pending"
            || choice.attempt_id != approval.attempt_id
            || choice.expected_revision != approval.revision
        {
            return Err(Fault::Conflict("This decision has changed or expired"));
        }
        let (decision, kind) = if choice.allow {
            super::steps::validate(&tx, &approval)?;
            ("approved", ActivityKind::Approved)
        } else {
            ("rejected", ActivityKind::Rejected)
        };
        tx.execute(
            "UPDATE proposals SET state=?2 WHERE id=?1",
            params![id.to_string(), decision],
        )?;
        run.status = Status::Queued;
        run.draft.clear();
        save(&tx, &run)?;
        spaces::record(&tx, &run, kind, "You", decision, None)?;
        let result = Recorded {
            approval_id: id,
            operation_id: approval.operation_id,
            request_id: choice.request_id,
            decision: decision.into(),
        };
        receipts::receipt(&tx, choice.request_id, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn approved_step(
        &mut self,
        id: RunId,
        attempt: Uuid,
    ) -> Result<Option<super::steps::Work>> {
        let tx = self.db.transaction()?;
        let pending: Option<String> = tx
            .query_row(
                "SELECT detail FROM proposals p JOIN runs r ON r.id=p.run
            WHERE p.run=?1 AND p.state='approved' AND p.progress='waiting' AND r.state='generating'
            AND p.detail->>'$.attempt_id'=?2 AND r.snapshot->>'$.chat.attempt_id'=?2 ORDER BY p.rowid LIMIT 1",
                params![id.0, attempt.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(detail) = pending else {
            return Ok(None);
        };
        let approval: Approval = serde_json::from_str(&detail)?;
        if approval.attempt_id != attempt {
            return Err(Fault::Conflict(
                "The previous permission is no longer valid",
            ));
        }
        let work = super::steps::validate(&tx, &approval)?;
        tx.execute(
            "UPDATE proposals SET progress='running' WHERE id=?1",
            [approval.approval_id.to_string()],
        )?;
        tx.commit()?;
        Ok(Some(work))
    }
}
