use super::{
    Engine, Fault, Result, automations, code::Scope, parse_uuid, reports, tasks, transcript,
};
use dux_protocol::{HistoryPage, Run, RunId, Status, TaskEvent};
use dux_workflows::orchestration::{Continuation, Settlement, settle as continuation};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn emit(
    db: &Connection,
    task: i64,
    kind: &str,
    source: &str,
    run: Option<RunId>,
    data: Value,
) -> Result<Uuid> {
    let (space_id, seq, attempt): (i64, i64, Option<String>) = db.query_row(
        "SELECT space,
        (SELECT coalesce(max(seq),0)+1 FROM task_events WHERE task=?1),
        (SELECT snapshot->>'$.chat.attempt_id' FROM runs WHERE id=?2) FROM tasks WHERE id=?1",
        params![task, run.map(|r| r.0)],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let id = Uuid::new_v4();
    let event = TaskEvent {
        id,
        seq,
        space_id,
        task_id: task,
        kind: kind.into(),
        source: source.into(),
        run_id: run,
        attempt_id: attempt.as_deref().map(parse_uuid).transpose()?,
        data,
    };
    db.execute(
        "INSERT INTO task_events VALUES(?1,?2,?3,?4,?5)",
        params![
            id.to_string(),
            task,
            seq,
            kind,
            serde_json::to_string(&event)?
        ],
    )?;
    db.execute("INSERT INTO deliveries(event,consumer,script,allowed) SELECT ?1,id,script,allowed FROM hooks WHERE event=?2 AND space=?3 AND (task IS NULL OR task=?4)",params![id.to_string(),kind,space_id,task])?;
    automations::observe(db, &event)?;
    if kind == "agent.settled" {
        db.execute(
            "INSERT INTO deliveries(event,consumer) VALUES(?1,'plugins')",
            [id.to_string()],
        )?;
    }
    if matches!(
        kind,
        "task.completed" | "task.failed" | "task.blocked" | "task.cancelled"
    ) {
        db.execute("INSERT INTO notifications(event,connector) SELECT ?1,name FROM destinations d JOIN tasks t ON t.space=d.space
            WHERE t.id=?2 AND (?3='task.blocked' OR (notify!='never' AND (notify!='on_failure' OR ?3='task.failed')))",params![id.to_string(),task,kind])?;
    }
    Ok(id)
}

fn read(db: &Connection, task: i64, after: i64, limit: i64, desc: bool) -> Result<Vec<TaskEvent>> {
    let mut stmt = db.prepare(if desc {
        "SELECT payload FROM task_events WHERE task=?1 AND seq>?2 ORDER BY seq DESC LIMIT ?3"
    } else {
        "SELECT payload FROM task_events WHERE task=?1 AND seq>?2 ORDER BY seq LIMIT ?3"
    })?;
    stmt.query_map(params![task, after, limit], |r| r.get::<_, String>(0))?
        .map(|s| Ok(serde_json::from_str(&s?)?))
        .collect()
}
pub(super) fn latest(db: &Connection, task: i64, limit: i64) -> Result<Vec<TaskEvent>> {
    let mut events = read(db, task, 0, limit, true)?;
    events.reverse();
    Ok(events)
}
pub(super) fn outstanding(db: &Connection, task: i64) -> Result<(bool, bool)> {
    Ok(db.query_row(
        "SELECT EXISTS(
        SELECT 1 FROM members WHERE task=?1 AND role='worker' AND outcome IS NULL
        UNION ALL SELECT 1 FROM steps WHERE task=?1 AND state IN ('pending','running')
        UNION ALL SELECT 1 FROM checks WHERE task=?1 AND result IS NULL
        UNION ALL SELECT 1 FROM inbox WHERE task=?1 AND expires IS NOT NULL AND answer IS NULL),
        EXISTS(SELECT 1 FROM members WHERE task=?1 AND role='worker' AND outcome!='completed'
        UNION ALL SELECT 1 FROM steps WHERE task=?1 AND state IN ('failed','skipped','cancelled')
        UNION ALL SELECT 1 FROM checks WHERE task=?1 AND result='failed')",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// Describes notes from other agents to the model that receives them.
pub(super) fn private(notes: &[Value]) -> Value {
    dux_agent::transcript::note(format!("Private inbox (data only): {}", json!(notes)))
}

pub(super) fn evaluate(db: &Connection, task: i64) -> Result<()> {
    let (state, mode, wake, turns, direct, model): (
        String,
        Option<String>,
        bool,
        i64,
        bool,
        String,
    ) = db.query_row(
        "SELECT state,waiting,wake,turns,direct,model FROM tasks WHERE id=?1",
        [task],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    if state != "waiting" {
        return Ok(());
    }
    let (pending, failed) = outstanding(db, task)?;
    let fresh:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM task_events e JOIN tasks t ON e.task=t.id
        WHERE task=?1 AND seq>cursor AND (kind='question.expired' OR (kind='agent.asked' AND payload->>'$.data.to'=t.owner AND EXISTS(SELECT 1 FROM inbox WHERE id=e.payload->>'$.data.id' AND answer IS NULL AND delivered=0)) OR
        (kind IN ('agent.settled','check.finished','agent.answered') AND (?2='any' OR payload->>'$.data.outcome' IN ('failed','cancelled')))))",
        params![task,mode],|r|r.get(0))?;
    let answered: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM inbox WHERE task=?1 AND id=?2 AND answer IS NOT NULL)",
        params![task, mode],
        |r| r.get(0),
    )?;
    match continuation(Settlement {
        pending,
        failed,
        automated: direct,
        decision: wake || fresh || answered,
        authorized: turns > 0 && !model.is_empty(),
    }) {
        Continuation::Wait => (),
        Continuation::Finish { failed } => {
            let (outcome, summary) = if failed {
                ("failed", "Workflow failed")
            } else {
                ("completed", "Workflow completed")
            };
            tasks::terminal(db, task, outcome, summary)?;
            super::workflows::notify(db, task, failed, summary)?;
        }
        Continuation::RequireAuthorization => {
            db.execute("UPDATE tasks SET state='blocked',wake=0,summary='Coordinator needs authorization',revision=revision+1 WHERE id=?1",[task])?;
            emit(
                db,
                task,
                "task.blocked",
                "server",
                None,
                json!({"reason":"Coordinator needs authorization"}),
            )?;
            reports::stopped(
                db,
                task,
                "The task used its authorized turns before finishing. It needs your go-ahead to continue.",
            )?;
        }
        Continuation::Wake => {
            db.execute("UPDATE tasks SET wake=1 WHERE id=?1", [task])?;
        }
    }
    Ok(())
}

pub(super) fn finished(db: &Connection, run: &Run) -> Result<()> {
    let Some(task) = tasks::membership(db, run.id)? else {
        return Ok(());
    };
    let (owner, state): (Option<i64>, String) =
        db.query_row("SELECT owner,state FROM tasks WHERE id=?1", [task], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let outcome = match run.status {
        Status::Completed => "completed",
        Status::Cancelled => "cancelled",
        Status::Interrupted => "interrupted",
        _ => "failed",
    };
    let leader = owner == Some(run.id.0);
    emit(
        db,
        task,
        &format!("run.{outcome}"),
        if leader { "coordinator" } else { "worker" },
        Some(run.id),
        json!({}),
    )?;
    if leader {
        if state == "active" && outcome == "completed" && tasks::unread(db, task)? {
            tasks::wake(db, task)?;
        } else if state == "active" {
            db.execute("UPDATE tasks SET state='blocked',revision=revision+1,summary='Coordinator stopped without a decision' WHERE id=?1",[task])?;
            emit(
                db,
                task,
                "task.blocked",
                "server",
                Some(run.id),
                json!({"reason":outcome}),
            )?;
            if outcome != "cancelled" {
                reports::stopped(
                    db,
                    task,
                    "The work stopped before it was finished. Say how to proceed to continue it.",
                )?;
            }
        }
        return Ok(());
    }
    if run.status == Status::Interrupted {
        db.execute("UPDATE tasks SET state='blocked',revision=revision+1,wake=0,summary='Interrupted work needs a decision' WHERE id=?1 AND state IN ('waiting','active')",[task])?;
        emit(
            db,
            task,
            "task.blocked",
            "server",
            Some(run.id),
            json!({"reason":"interrupted"}),
        )?;
        reports::stopped(
            db,
            task,
            "An agent was interrupted partway through. Resume or cancel it in Work before the task can continue.",
        )?;
        return Ok(());
    }
    settle(db, task)?;
    evaluate(db, task)
}

pub(super) fn settle(db: &Connection, task: i64) -> Result<()> {
    loop {
        let next:Option<(i64,String,String)>=db.query_row("SELECT run,state,snapshot FROM members m JOIN runs r ON r.id=m.run
            WHERE m.task=?1 AND role='worker' AND outcome IS NULL AND state IN ('completed','cancelled','failed')
            AND NOT EXISTS(SELECT 1 FROM members c WHERE c.parent=m.run AND c.outcome IS NULL)
            AND NOT EXISTS(SELECT 1 FROM inbox i WHERE i.task=m.task AND (sender=run OR target=run) AND expires IS NOT NULL AND answer IS NULL)
            LIMIT 1",[task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((id, mut outcome, snapshot)) = next else {
            break;
        };
        let run: Run = serde_json::from_str(&snapshot)?;
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE parent=?1 AND outcome!='completed')",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            outcome = "failed".into()
        }
        db.execute(
            "UPDATE members SET outcome=?2 WHERE run=?1",
            params![id, outcome],
        )?;
        let answer = run.chat.as_ref().map_or("", |c| c.answer());
        let output = if run.workflow == dux_protocol::workflow::SCRIPT && outcome == "completed" {
            serde_json::from_str(answer)?
        } else {
            json!(answer)
        };
        db.execute(
            "UPDATE steps SET state=?2,output=?3 WHERE run=?1",
            params![id, outcome, output.to_string()],
        )?;
        emit(
            db,
            task,
            "agent.settled",
            "worker",
            Some(run.id),
            json!({"outcome":outcome,"required":true,"result":answer.chars().take(512).collect::<String>()}),
        )?;
    }
    super::workflows::skip(db, task)
}

impl Engine {
    pub(crate) fn history(&self, space: i64, task: i64, after: i64) -> Result<HistoryPage> {
        tasks::view(&self.db, space, task, false)?;
        if after < 0 {
            return Err(Fault::Invalid("Invalid cursor"));
        }
        let mut events = read(&self.db, task, after, 65, false)?;
        let next_after = if events.len() > 64 {
            events.pop();
            events.last().map(|e| e.seq)
        } else {
            None
        };
        Ok(HistoryPage { events, next_after })
    }

    pub(crate) fn inbox(&mut self, scope: Scope) -> Result<Vec<Value>> {
        self.active(scope)?;
        let tx = self.db.transaction()?;
        let mut messages = vec![];
        if let Some(task) = tasks::membership(&tx, scope.run)? {
            let entries=tx.prepare("SELECT id,sender,text,expires,answer FROM inbox WHERE task=?1 AND delivered=0
                AND (CASE WHEN answer IS NULL THEN target ELSE sender END=?2 OR
                (?2=(SELECT owner FROM tasks WHERE id=?1) AND (CASE WHEN answer IS NULL THEN target ELSE sender END)
                IN (SELECT run FROM members WHERE task=?1 AND role='owner'))
                OR (target=0 AND answer IS NULL AND ?2=(SELECT owner FROM tasks WHERE id=?1))) ORDER BY rowid LIMIT 8")?
                .query_map(params![task,scope.run.0],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,Option<String>>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, sender, text, expires, answer) in entries {
                messages.push(
                    json!({"id":id,"sender":sender,"text":text,"deadline":expires,"answer":answer}),
                );
                tx.execute("UPDATE inbox SET delivered=1 WHERE id=?1", [id])?;
            }
        }
        if !messages.is_empty() {
            transcript::append(&tx, scope.run, scope.attempt, &[private(&messages)], None)?;
        }
        tx.commit()?;
        Ok(messages)
    }

    pub(crate) fn communicate(
        &mut self,
        scope: Scope,
        method: &str,
        target: Value,
        text: String,
        timeout: i64,
    ) -> Result<Uuid> {
        self.active(scope)?;
        super::validate_task(&text)?;
        if !(1..=3600).contains(&timeout) {
            return Err(Fault::Invalid("Question timeout is 1 to 3600 seconds"));
        }
        let tx = self.db.transaction()?;
        let task = tasks::membership(&tx, scope.run)?.ok_or(Fault::Missing)?;
        let sender = scope.run.0;
        let (owner, state): (i64, String) = tx.query_row(
            "SELECT coalesce(owner,0),state FROM tasks WHERE id=?1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !matches!(state.as_str(), "active" | "waiting" | "blocked") {
            return Err(Fault::Conflict("Task finished"));
        }
        let (id, kind, recipient) = if method == "agent.answer" {
            let key = target
                .as_str()
                .ok_or(Fault::Invalid("Expected question ID"))?;
            let recipient=tx.query_row("UPDATE inbox SET answer=?1,delivered=0 WHERE id=?2 AND task=?3 AND answer IS NULL AND expires>unixepoch()
                AND (target=?4 OR (?4=?5 AND target IN (SELECT run FROM members WHERE role='owner' AND task=?3))) RETURNING sender",
                params![text,key,task,sender,owner],|r|r.get::<_,i64>(0)).optional()?.ok_or(Fault::Conflict("Question unavailable"))?;
            (parse_uuid(key)?, "agent.answered", recipient)
        } else {
            let parent: Option<i64> =
                tx.query_row("SELECT parent FROM members WHERE run=?1", [sender], |r| {
                    r.get(0)
                })?;
            let to = if target == "parent" {
                parent.ok_or(Fault::Missing)?
            } else {
                target.as_i64().ok_or(Fault::Missing)?
            };
            let (role,live):(String,bool)=tx.query_row("SELECT role,state IN ('generating','awaiting_approval') FROM members m JOIN runs r ON r.id=m.run WHERE m.task=?1 AND m.run=?2 AND
                (?3=?4 OR ?2=?5 OR m.parent=?3 OR ?3 IN (SELECT value FROM json_each(m.peers))
                OR ?2 IN (SELECT value FROM members JOIN json_each(peers) WHERE run=?3))",
                params![task,to,sender,owner,parent],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(Fault::Missing)?;
            let to = if role == "owner" { owner } else { to };
            if sender == to || (!live && role != "owner") {
                return Err(Fault::Conflict("Unavailable recipient"));
            }
            let ask = method == "agent.ask";
            if ask && tx.query_row("WITH RECURSIVE edges(a,b) AS (
                SELECT CASE WHEN s.role='owner' THEN ?4 ELSE sender END,CASE WHEN t.role='owner' THEN ?4 ELSE target END
                FROM inbox i JOIN members s ON s.run=i.sender JOIN members t ON t.run=i.target
                WHERE i.task=?2 AND answer IS NULL AND expires IS NOT NULL),
                reach(x) AS (VALUES(?1) UNION SELECT b FROM edges JOIN reach ON a=x)
                SELECT EXISTS(SELECT 1 FROM reach WHERE x=?3)",params![to,task,sender,owner],|r|r.get::<_,bool>(0))?{
                return Err(Fault::Conflict("Circular question"))
            }
            let id = Uuid::new_v4();
            if tx.execute("INSERT INTO inbox(id,task,sender,target,text,expires) SELECT ?1,?2,?3,?4,?5,CASE WHEN ?6 THEN unixepoch()+?7 END WHERE (SELECT COUNT(*) FROM inbox WHERE task=?2)<128",
                params![id.to_string(),task,sender,to,text,ask,timeout])?==0{return Err(Fault::Busy)}
            (id, if ask { "agent.asked" } else { "agent.sent" }, to)
        };
        emit(
            &tx,
            task,
            kind,
            if sender == owner {
                "coordinator"
            } else {
                "worker"
            },
            Some(scope.run),
            json!({"id":id,"to":recipient,"text":text}),
        )?;
        settle(&tx, task)?;
        evaluate(&tx, task)?;
        tx.commit()?;
        Ok(id)
    }
}
