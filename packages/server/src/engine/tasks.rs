use super::{Engine, Fault, Result, code, events, spaces, topics};
use dux_protocol::{
    ActivityKind, Message, Notification, Role, Run, RunId, Status, StepStatus, Task, TaskControl,
    TaskState,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn uuid(id: String) -> Result<Uuid> {
    Uuid::parse_str(&id).map_err(|e| Fault::Storage(e.into()))
}

pub(super) fn prior<T: DeserializeOwned>(
    db: &Connection,
    key: Uuid,
    intent: &str,
) -> Result<Option<T>> {
    if let Some((original, reply)) = db
        .query_row(
            "SELECT intent,reply FROM receipts WHERE id=?1",
            [key.to_string()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if original != intent {
            return Err(Fault::Conflict("Request ID reused with different input"));
        }
        return Ok(Some(serde_json::from_str(&reply)?));
    }
    Ok(None)
}
pub(super) fn receipt(
    db: &Connection,
    key: Uuid,
    intent: &str,
    result: &impl Serialize,
) -> Result<()> {
    db.execute(
        "INSERT INTO receipts VALUES(?1,?2,?3)",
        params![key.to_string(), intent, serde_json::to_string(result)?],
    )?;
    Ok(())
}

pub(super) fn membership(db: &Connection, run: RunId) -> Result<Option<i64>> {
    Ok(db
        .query_row("SELECT task FROM members WHERE run=?1", [run.0], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(super) fn owner(db: &Connection, run: RunId) -> Result<i64> {
    db.query_row(
        "SELECT id FROM tasks WHERE owner=?1 AND state='active'",
        [run.0],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Fault::Conflict("Only the active coordinator can do this"))
}

pub(super) fn view(db: &Connection, space: i64, id: i64, detail: bool) -> Result<Task> {
    let mut stmt=db.prepare("SELECT revision,origin,goal,json_quote(state),json_quote(notify),owner,turns,workflow,summary FROM tasks WHERE space=?1 AND id=?2")?;
    let mut rows = stmt.query(params![space, id])?;
    let r = rows.next()?.ok_or(Fault::Missing)?;
    let mut task = Task {
        id,
        revision: r.get(0)?,
        origin: uuid(r.get(1)?)?,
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
        steps: vec![],
        events: vec![],
    };
    task.workers = db
        .prepare("SELECT run FROM members WHERE task=?1 AND role='worker' ORDER BY run")?
        .query_map([id], |r| Ok(RunId(r.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if detail {
        task.steps = db
            .prepare("SELECT name,state,run FROM steps WHERE task=?1 ORDER BY rowid")?
            .query_map([id], |r| {
                Ok(StepStatus {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    run_id: r.get::<_, Option<i64>>(2)?.map(RunId),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        task.events = events::latest(db, id, 12)?;
    }
    Ok(task)
}

pub(super) fn context(db: &Connection, space: i64, id: i64, run: RunId) -> Result<Value> {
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
        let changes=db.prepare("SELECT payload->>'$.data.text' FROM task_events WHERE task=?1 AND kind='task.steered' ORDER BY seq DESC LIMIT 8")?
            .query_map([id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        board
            .as_object_mut()
            .ok_or(Fault::Missing)?
            .insert("instructions_newest_first".into(), json!(changes));
    }
    if input.is_some() {
        board
            .as_object_mut()
            .ok_or(Fault::Missing)?
            .insert("step".into(), super::workflows::step_input(db, id, run)?);
    }
    Ok(board)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    goal: String,
    #[serde(default)]
    notify: Notification,
}

pub(super) fn insert(
    db: &Connection,
    space: i64,
    origin: Uuid,
    goal: &str,
    model: &str,
    notify: Notification,
    run: Option<RunId>,
) -> Result<i64> {
    super::validate_task(goal)?;
    if db.execute(
        "INSERT INTO tasks(space,origin,goal,model,notify,owner,direct)
        SELECT ?1,?2,?3,?4,json_extract(?5,'$'),?6,?6 IS NULL WHERE
        (SELECT COUNT(*) FROM tasks WHERE space=?1 AND state IN ('active','waiting','blocked'))<64",
        params![
            space,
            origin.to_string(),
            goal,
            model,
            serde_json::to_string(&notify)?,
            run.map(|r| r.0)
        ],
    )? == 0
    {
        return Err(Fault::Busy);
    }
    let task = db.last_insert_rowid();
    db.execute(
        "INSERT INTO topics(space,title,brief) VALUES(?1,?2,?2)",
        params![space, goal],
    )?;
    let topic = db.last_insert_rowid();
    db.execute(
        "INSERT INTO links VALUES(?1,?2,?3)",
        params![topic, origin.to_string(), task],
    )?;
    if let Some(run) = run {
        db.execute(
            "INSERT INTO members(run,task,role) VALUES(?1,?2,'owner')",
            params![run.0, task],
        )?;
    }
    events::emit(
        db,
        task,
        "task.created",
        "server",
        run,
        json!({"goal":goal}),
    )?;
    Ok(task)
}

pub(super) fn list(db: &Connection, space: i64, detail: bool) -> Result<Vec<Task>> {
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
        spaces::directory(&self.db, space)?;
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
    pub(crate) fn create_task(&mut self, scope: code::Scope, input: Create) -> Result<Task> {
        let mut run = self.active(scope)?;
        if let Some(task) = self.current(scope)? {
            if task.coordinator == Some(run.id)
                && task.goal == input.goal
                && task.notify == input.notify
            {
                return Ok(task);
            }
            return Err(Fault::Conflict("This run already belongs to a task"));
        }
        let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
        if let Some(last) = chat.messages.last_mut() {
            last.text.clear();
        }
        let tx = self.db.transaction()?;
        super::save(&tx, &run)?;
        super::live::remove(&tx, run.id)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM code_runs WHERE parent=?1)",
            [scope.run.0],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict("Create the task before delegating"));
        }
        let chat = run.chat.ok_or(Fault::Missing)?;
        let message = chat.messages.first().ok_or(Fault::Missing)?;
        if run.workflow != dux_protocol::workflow::CHAT {
            tx.query_row("SELECT 1 FROM code_runs WHERE run_id=?1 AND parent IS NULL AND schedule_id IS NULL AND NOT EXISTS(SELECT 1 FROM deliveries WHERE run=?1)",[scope.run.0],|_|Ok(())).optional()?.ok_or(Fault::Conflict("Only an interactive run can create a task"))?;
            topics::part(&tx, scope.space, message, message.id)?;
        }
        let id = insert(
            &tx,
            scope.space,
            message.id,
            &input.goal,
            &chat.model,
            input.notify,
            Some(run.id),
        )?;
        let task = view(&tx, scope.space, id, true)?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn task_control(
        &mut self,
        space: i64,
        id: i64,
        action: &str,
        command: TaskControl,
        actor: Option<code::Scope>,
    ) -> Result<Task> {
        if let Some(scope) = actor {
            let run = self.active(scope)?;
            if run.workflow != dux_protocol::workflow::CHAT
                || membership(&self.db, scope.run)?.is_some()
            {
                return Err(Fault::Conflict(
                    "Only a Space message can redirect another task",
                ));
            }
        }
        let intent = serde_json::to_string(&(space, id, action, &command))?;
        let tx = self.db.transaction()?;
        let task = view(&tx, space, id, false)?;
        if let Some(previous) = prior(&tx, command.request_id, &intent)? {
            return Ok(previous);
        }
        if task.revision != command.expected_revision || task.state.terminal() {
            return Err(Fault::Conflict("Task changed or finished"));
        }
        if (action == "steer") != command.text.is_some() {
            return Err(Fault::Invalid("Supply text only for steer"));
        }
        if let Some(text) = &command.text {
            super::validate_task(text)?
        }
        let mut stopped = Vec::new();
        match action {
            "cancel" => {
                let runs=tx.prepare("SELECT run FROM members JOIN runs ON runs.id=run WHERE members.task=?1 AND state IN ('generating','awaiting_approval','queued')
                    UNION SELECT d.run FROM deliveries d JOIN task_events e ON d.event=e.id JOIN runs r ON d.run=r.id WHERE e.task=?1 AND r.state IN ('generating','awaiting_approval')")?.query_map([id],|r|Ok(RunId(r.get(0)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
                for run in runs {
                    stop(&tx, run)?;
                    stopped.push(run)
                }
                tx.execute("UPDATE steps SET state='cancelled' WHERE task=?1 AND state IN ('pending','running')",[id])?;
                tx.execute("UPDATE deliveries SET followup=NULL WHERE run IS NULL AND event IN (SELECT id FROM task_events WHERE task=?1)",[id])?;
                tx.execute("UPDATE inbox SET answer='Cancelled',delivered=1 WHERE task=?1 AND answer IS NULL",[id])?;
                terminal(&tx, id, "cancelled", "Cancelled by user")?;
            }
            "resume" | "steer" => {
                if action == "resume" && task.state != TaskState::Blocked {
                    return Err(Fault::Conflict("Resume a blocked task"));
                }
                if tx.query_row("SELECT EXISTS(SELECT 1 FROM members m JOIN runs r ON r.id=m.run WHERE m.task=?1 AND m.role='worker' AND r.state='interrupted')",[id],|r|r.get::<_,bool>(0))?{
                    return Err(Fault::Conflict("Resolve the interrupted worker before resuming the task"))
                }
                let model: String =
                    tx.query_row("SELECT model FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
                if model.is_empty() {
                    return Err(Fault::Conflict(
                        "This script workflow has no coordinator model",
                    ));
                }
                if let Some(owner) = task.coordinator
                    && stop(&tx, owner)?
                {
                    stopped.push(owner)
                }
                tx.execute("UPDATE tasks SET state='waiting',direct=0,revision=revision+1,wake=1,turns=max(1,turns),waiting=NULL WHERE id=?1",[id])?;
                if let Some(scope) = actor {
                    tx.execute("INSERT OR IGNORE INTO links SELECT DISTINCT topic,p.id,?1 FROM links l JOIN parts p ON p.run=?2 WHERE l.task=?1",params![id,scope.run.0])?;
                }
                events::emit(
                    &tx,
                    id,
                    if action == "steer" {
                        "task.steered"
                    } else {
                        "task.resumed"
                    },
                    if actor.is_some() {
                        "coordinator"
                    } else {
                        "user"
                    },
                    actor.map(|s| s.run),
                    json!({"text":command.text}),
                )?;
            }
            _ => return Err(Fault::Missing),
        }
        let result = view(&tx, space, id, true)?;
        receipt(&tx, command.request_id, &intent, &result)?;
        tx.commit()?;
        for run in stopped {
            self.approvals.remove(&run);
            if let Some(handle) = self.streams.remove(&run) {
                handle.abort()
            }
        }
        Ok(result)
    }
}

fn stop(db: &Connection, id: RunId) -> Result<bool> {
    let data: String = db.query_row("SELECT snapshot FROM runs WHERE id=?1", [id.0], |r| {
        r.get(0)
    })?;
    let mut run: Run = serde_json::from_str(&data)?;
    if !matches!(
        run.status,
        Status::Generating | Status::AwaitingApproval { .. } | Status::Queued
    ) {
        return Ok(false);
    }
    code::abandon(db, run.chat.as_ref().ok_or(Fault::Missing)?.attempt_id)?;
    run.status = Status::Cancelled;
    run.draft.clear();
    super::save(db, &run)?;
    spaces::record(
        db,
        &run,
        ActivityKind::Cancelled,
        "You",
        "Stopped by task control",
        None,
    )?;
    db.execute(
        "UPDATE members SET outcome='cancelled' WHERE run=?1",
        [id.0],
    )?;
    Ok(true)
}

pub(super) fn terminal(db: &Connection, id: i64, state: &str, summary: &str) -> Result<()> {
    db.execute(
        "UPDATE tasks SET state=?2,summary=?3,revision=revision+1,wake=0 WHERE id=?1",
        params![id, state, summary],
    )?;
    db.execute("UPDATE topics SET brief=?2 WHERE id IN (SELECT topic FROM links WHERE task=?1) AND brief=(SELECT goal FROM tasks WHERE id=?1)",params![id,summary])?;
    events::emit(
        db,
        id,
        &format!("task.{state}"),
        "server",
        None,
        json!({"summary":summary}),
    )?;
    db.execute("DELETE FROM hooks WHERE task=?1", [id])?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Directive {
    Reply {
        parts: Value,
    },
    Wait {
        #[serde(default)]
        until: Option<String>,
        question: Option<Uuid>,
    },
    Complete {
        summary: String,
        reply: Option<Value>,
    },
    Fail {
        reason: String,
        reply: Option<Value>,
    },
    Block {
        question: String,
    },
}

fn parts(value: Value) -> Result<Vec<String>> {
    let texts = if let Value::String(s) = value {
        vec![s]
    } else {
        serde_json::from_value(value).map_err(|_e| Fault::Invalid("Expected reply parts"))?
    };
    if !(1..=3).contains(&texts.len())
        || texts.iter().any(|s| s.trim().is_empty() || s.len() > 4096)
    {
        return Err(Fault::Invalid("Supply one to three short reply parts"));
    }
    Ok(texts)
}

pub(super) fn publish(
    db: &Connection,
    space: i64,
    run: RunId,
    origin: Uuid,
    reply: Vec<String>,
) -> Result<Vec<Message>> {
    let group = Uuid::new_v4();
    let mut messages = vec![];
    for text in reply {
        let message = Message {
            id: Uuid::new_v4(),
            run_id: run,
            reply_to: Some(origin),
            role: Role::Assistant,
            text,
        };
        topics::part(db, space, &message, group)?;
        messages.push(message);
    }
    Ok(messages)
}

pub(super) fn directive(db: &Connection, run: &mut Run, action: Directive) -> Result<()> {
    let space = spaces::owner(db, run.id)?.ok_or(Fault::Missing)?;
    let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
    let target = chat
        .messages
        .pop()
        .and_then(|m| m.reply_to)
        .ok_or(Fault::Missing)?;
    if let Directive::Reply { parts: reply } = action {
        if run.workflow != dux_protocol::workflow::CHAT || membership(db, run.id)?.is_some() {
            return Err(Fault::Conflict("Only Space chat can reply directly"));
        }
        chat.messages
            .extend(publish(db, space, run.id, target, parts(reply)?)?);
        return Ok(());
    }
    if let Directive::Wait {
        question: Some(question),
        until: None,
    } = &action
        && run.workflow == dux_protocol::workflow::AGENT
        && let Some(task) = membership(db, run.id)?
        && db.query_row(
            "SELECT role='worker' FROM members WHERE run=?1",
            [run.id.0],
            |r| r.get::<_, bool>(0),
        )?
    {
        let key = question.to_string();
        if db.execute(
            "UPDATE members SET question=?1 WHERE run=?2 AND EXISTS(
            SELECT 1 FROM inbox WHERE id=?1 AND task=?3 AND sender=?2 AND expires IS NOT NULL)",
            params![key, run.id.0, task],
        )? == 0
        {
            return Err(Fault::Invalid("Unknown worker question"));
        }
        if db.execute(
            "UPDATE tasks SET turns=turns-1 WHERE id=?1 AND turns>0 AND direct=0",
            [task],
        )? == 0
        {
            return Err(Fault::Conflict("No authorized question turns left"));
        }
        db.execute("UPDATE inbox SET delivered=0 WHERE id=?1", [key])?;
        run.status = Status::Queued;
        events::emit(
            db,
            task,
            "agent.waiting",
            "worker",
            Some(run.id),
            json!({"question":question}),
        )?;
        return Ok(());
    }
    let id = owner(db, run.id)?;
    let task = view(db, space, id, false)?;
    let failed = matches!(action, Directive::Fail { .. });
    let reply = match action {
        Directive::Wait { until, question } => {
            if question.is_some() && until.is_some() {
                return Err(Fault::Invalid("Choose one wait condition"));
            }
            let mode = if let Some(q) = question {
                db.query_row("SELECT 1 FROM inbox WHERE id=?1 AND task=?2 AND sender=?3 AND expires IS NOT NULL",params![q.to_string(),id,run.id.0],|_|Ok(())).optional()?.ok_or(Fault::Missing)?;
                q.to_string()
            } else {
                until.unwrap_or_else(|| "all".into())
            };
            if !matches!(mode.as_str(), "all" | "any") && question.is_none() {
                return Err(Fault::Invalid("Invalid wait condition"));
            }
            db.execute(
                "UPDATE tasks SET state='waiting',waiting=?2,revision=revision+1,direct=(model='') WHERE id=?1",
                params![id, mode],
            )?;
            events::emit(
                db,
                id,
                "task.waiting",
                "coordinator",
                Some(run.id),
                json!({"until":mode}),
            )?;
            events::evaluate(db, id)?;
            None
        }
        Directive::Block { question } => {
            super::validate_task(&question)?;
            db.execute(
                "UPDATE tasks SET state='blocked',summary=?2,revision=revision+1 WHERE id=?1",
                params![id, question],
            )?;
            events::emit(
                db,
                id,
                "task.blocked",
                "coordinator",
                Some(run.id),
                json!({"question":question}),
            )?;
            Some(Value::String(question))
        }
        Directive::Complete { summary, reply }
        | Directive::Fail {
            reason: summary,
            reply,
        } => {
            super::validate_task(&summary)?;
            let (pending, unresolved) = events::outstanding(db, id)?;
            if pending || (!failed && unresolved) {
                return Err(Fault::Conflict("Required work is unfinished or failed"));
            }
            terminal(
                db,
                id,
                if failed { "failed" } else { "completed" },
                &summary,
            )?;
            dux_workflows::orchestration::notify(task.notify, failed, reply.is_some()).then(|| {
                reply.unwrap_or_else(|| {
                    json!(if failed {
                        "Task failed."
                    } else {
                        "Task completed."
                    })
                })
            })
        }
        Directive::Reply { .. } => return Err(Fault::Invalid("Invalid task directive")),
    };
    if let Some(value) = reply {
        chat.messages
            .extend(publish(db, space, run.id, task.origin, parts(value)?)?)
    }
    Ok(())
}
