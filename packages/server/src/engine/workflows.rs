use super::{
    Engine, Fault, Result,
    code::{Admission, Scope},
    events,
    receipts::{prior, receipt},
    reports, spaces, tasks, topics, transcript,
};
use dux_protocol::{
    ActivityKind, Chat, Definition, Launch, Message, Notification, Role, Run, RunId, SaveWorkflow,
    Status, Step, Task,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

/// Caps the helpers one task can start, counting finished ones.
const MAX_HELPERS: i64 = 16;

pub(crate) enum Link {
    Step(i64, String),
    Followup(i64),
    Owner(i64),
    Child(Vec<RunId>),
    Announce(i64),
}

pub(super) fn attach(db: &Connection, run: &Run, admission: &Admission) -> Result<()> {
    let (task, role, peers) = match &admission.link {
        None => return Ok(()),
        Some(Link::Announce(task)) => {
            reports::claim(db, *task, run.id)?;
            db.execute("UPDATE code_runs SET visible=0 WHERE run_id=?1", [run.id.0])?;
            return Ok(());
        }
        Some(Link::Followup(delivery)) => {
            if db.execute("UPDATE deliveries SET run=?2 WHERE rowid=?1 AND run IS NULL AND followup IS NOT NULL",params![delivery,run.id.0])?!=1{return Err(Fault::Conflict("Delivery already processed"))}
            db.execute("UPDATE code_runs SET visible=0 WHERE run_id=?1", [run.id.0])?;
            let task = db.query_row(
                "SELECT task FROM deliveries d JOIN task_events e ON d.event=e.id WHERE d.rowid=?1",
                [delivery],
                |r| r.get(0),
            )?;
            events::emit(db, task, "hook.started", "server", Some(run.id), json!({}))?;
            return Ok(());
        }
        Some(Link::Child(peers)) => {
            let Some(task) = tasks::membership(db, admission.parent.ok_or(Fault::Missing)?)? else {
                if !peers.is_empty() {
                    return Err(Fault::Invalid("Peer links require a task"));
                }
                return Ok(());
            };
            if db.query_row(
                "SELECT count(*) FROM members WHERE task=?1 AND role='worker'",
                [task],
                |r| r.get::<_, i64>(0),
            )? >= MAX_HELPERS
            {
                return Err(Fault::Conflict(
                    "This task already used its 16 helpers. Finish with their results",
                ));
            }
            if peers.len() > 8 {
                return Err(Fault::Invalid("Too many peers"));
            }
            for peer in peers {
                if tasks::membership(db, *peer)? != Some(task) {
                    return Err(Fault::Missing);
                }
            }
            db.execute(
                "UPDATE tasks SET turns=max(turns,3) WHERE id=?1 AND owner=?2",
                params![task, admission.parent.map(|r| r.0)],
            )?;
            (task, "worker", serde_json::to_string(peers)?)
        }
        Some(Link::Step(task, name)) => {
            if db.execute("UPDATE steps SET run=?3,state='running' WHERE task=?1 AND name=?2 AND state='pending'",params![task,name,run.id.0])?!=1{return Err(Fault::Conflict("Step already started"))}
            (*task, "worker", "[]".into())
        }
        Some(Link::Owner(task)) => {
            let previous: Option<i64> =
                db.query_row("SELECT owner FROM tasks WHERE id=?1", [task], |r| r.get(0))?;
            if let Some(previous) = previous {
                transcript::hand_over(db, RunId(previous), run)?;
            }
            if db.execute("UPDATE tasks SET owner=?2,state='active',wake=0,waiting=NULL,turns=turns-1,revision=revision+1,
                cursor=(SELECT coalesce(max(seq),0) FROM task_events WHERE task=?1)
                WHERE id=?1 AND wake=1 AND turns>0 AND state='waiting'",params![task,run.id.0])?!=1{return Err(Fault::Conflict("Coordinator already active"))}
            (*task, "owner", "[]".into())
        }
    };
    if db.execute("INSERT INTO members(run,task,role,parent,peers) SELECT ?1,?2,?3,?4,?5 WHERE
        (SELECT COUNT(*) FROM members WHERE task=?2)<96 AND EXISTS(SELECT 1 FROM tasks WHERE id=?2 AND state IN ('active','waiting'))",
        params![run.id.0,task,role,admission.parent.map(|r|r.0),peers])?!=1{return Err(Fault::Conflict("Task stopped or run limit reached"))}
    db.execute("UPDATE code_runs SET visible=0 WHERE run_id=?1", [run.id.0])?;
    events::emit(
        db,
        task,
        "run.started",
        "server",
        Some(run.id),
        json!({"role":role,"parent":admission.parent}),
    )?;
    Ok(())
}

pub(super) fn skip(db: &Connection, task: i64) -> Result<()> {
    while db.execute("UPDATE steps AS s SET state='skipped' WHERE task=?1 AND state='pending' AND EXISTS(
        SELECT 1 FROM json_each(s.spec,'$.needs') n JOIN steps p ON p.task=s.task AND p.name=n.value WHERE p.state IN ('skipped','failed','cancelled'))",[task])?>0 {}
    Ok(())
}

pub(super) fn arguments(db: &Connection, task: i64, spec: &Step) -> Result<Value> {
    let input: String =
        db.query_row("SELECT input FROM tasks WHERE id=?1", [task], |r| r.get(0))?;
    let mut needs = serde_json::Map::new();
    for dep in &spec.needs {
        let output: String = db.query_row(
            "SELECT output FROM steps WHERE name=?1 AND task=?2 AND state='completed'",
            params![dep, task],
            |r| r.get(0),
        )?;
        needs.insert(dep.clone(), serde_json::from_str(&output)?);
    }
    let input = json!({"input":serde_json::from_str::<Value>(&input)?,"needs":needs});
    if input.to_string().len() > dux_codemode::RESULT_LIMIT {
        return Err(Fault::Invalid("Step input exceeds 16 KiB"));
    }
    Ok(input)
}
pub(super) fn step_input(db: &Connection, task: i64, run: RunId) -> Result<Value> {
    let spec: String =
        db.query_row("SELECT spec FROM steps WHERE run=?1", [run.0], |r| r.get(0))?;
    arguments(db, task, &serde_json::from_str(&spec)?)
}

/// Creates the message a workflow task answers. Automatic work keeps it out of the conversation.
fn anchor(db: &Connection, space: i64, goal: &str, model: &str, automatic: bool) -> Result<Uuid> {
    let id = RunId(db.query_row("SELECT coalesce(max(id),0)+1 FROM runs", [], |r| r.get(0))?);
    let origin = Uuid::new_v4();
    let message = Message {
        id: origin,
        run_id: id,
        reply_to: None,
        role: Role::User,
        text: goal.into(),
    };
    let run = Run {
        id,
        workflow: "workflow".into(),
        status: Status::Completed,
        task: goal.into(),
        history: vec!["Workflow admitted".into()],
        draft: String::new(),
        chat: Some(Chat {
            model: model.into(),
            skills: vec![],
            attempt_id: Uuid::new_v4(),
            messages: vec![message.clone()],
            error: None,
            usage: None,
        }),
    };
    db.execute(
        "INSERT INTO runs(id,request_id,snapshot,active) VALUES(?1,?2,?3,0)",
        params![
            id.0,
            Uuid::new_v4().to_string(),
            serde_json::to_string(&run)?
        ],
    )?;
    db.execute("INSERT INTO space_runs VALUES(?1,?2)", params![id.0, space])?;
    spaces::pin_folder(db, space, id, None)?;
    if automatic {
        topics::quiet(db, space, &message)?;
        db.execute("INSERT INTO code_runs(run_id,visible) VALUES(?1,0)", [id.0])?;
    } else {
        topics::part(db, space, &message, origin)?;
    }
    let actor = if automatic { "dux" } else { "You" };
    spaces::record(db, &run, ActivityKind::Started, actor, goal, None)?;
    Ok(origin)
}
/// Checks what a launch supplies and returns its model, which only agent steps need.
fn validate<'a>(def: &Definition, input: &'a Launch) -> Result<&'a str> {
    let model = input.model.as_deref().unwrap_or("");
    if model == "external:codex"
        || model.len() > 128
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:./".contains(&b))
        || (model.is_empty()
            && def.steps.iter().any(|s| {
                s.agent
                    .as_ref()
                    .is_some_and(|a| a.harness.as_deref() != Some("codex"))
            }))
    {
        return Err(Fault::Invalid("Supply a model for agent steps"));
    }
    if input.input.to_string().len() > 8192 {
        return Err(Fault::Invalid("Workflow input exceeds 8 KiB"));
    }
    Ok(model)
}

/// Attaches the steps of a workflow to its task.
fn install(
    db: &Connection,
    task: i64,
    reference: &str,
    def: Definition,
    input: &Launch,
    run: Option<RunId>,
) -> Result<()> {
    if db.execute("UPDATE tasks SET workflow=?2,input=?3,state=CASE WHEN direct THEN 'waiting' ELSE state END,
        turns=CASE WHEN direct THEN 0 ELSE max(turns,3) END WHERE id=?1 AND workflow IS NULL",params![task,reference,input.input.to_string()])?==0{return Err(Fault::Conflict("Task already owns a workflow"))}
    for step in def.steps {
        db.execute(
            "INSERT INTO steps(task,name,spec) VALUES(?1,?2,?3)",
            params![task, step.id, serde_json::to_string(&step)?],
        )?;
    }
    events::emit(
        db,
        task,
        "workflow.started",
        "server",
        run,
        json!({"reference":reference}),
    )?;
    Ok(())
}

/// Starts a workflow that a schedule or an event asked for, in the caller's transaction.
pub(super) fn automatic(
    db: &Connection,
    space: i64,
    reference: &str,
    def: Definition,
    input: &Launch,
) -> Result<i64> {
    let model = validate(&def, input)?;
    let goal = format!("Run {reference}");
    let origin = anchor(db, space, &goal, model, true)?;
    let task = tasks::insert(db, space, origin, &goal, model, input.notify, None)?;
    // A topic for every occurrence would bury the ones people talk about.
    let topics = db
        .prepare("DELETE FROM links WHERE task=?1 RETURNING topic")?
        .query_map([task], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for topic in topics {
        db.execute("DELETE FROM topics WHERE id=?1", [topic])?;
    }
    install(db, task, reference, def, input, None)?;
    Ok(task)
}

/// What a finished workflow has to say: the error of a failed step, or the results nobody consumed.
fn findings(db: &Connection, task: i64, failed: bool) -> Result<Vec<String>> {
    let sql = if failed {
        "SELECT s.name,coalesce(r.snapshot->>'$.chat.error','') FROM steps s LEFT JOIN runs r ON r.id=s.run
         WHERE s.task=?1 AND s.state='failed' ORDER BY s.rowid LIMIT 4"
    } else {
        "SELECT s.name,coalesce(s.output,'') FROM steps s WHERE s.task=?1 AND NOT EXISTS(
            SELECT 1 FROM steps n, json_each(n.spec,'$.needs') d WHERE n.task=s.task AND d.value=s.name)
         ORDER BY s.rowid LIMIT 4"
    };
    db.prepare(sql)?
        .query_map([task], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (step, text) = row?;
            let text: String = text.chars().take(1500).collect();
            Ok(format!("{step}: {text}"))
        })
        .collect()
}

pub(super) fn notify(db: &Connection, task: i64, failed: bool, summary: &str) -> Result<()> {
    let (space, run): (i64, i64) = db.query_row(
        "SELECT t.space,p.run FROM tasks t JOIN parts p ON p.id=t.origin WHERE t.id=?1",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let task = tasks::view(db, space, task, false)?;
    if task.notify == Notification::Always || (failed && task.notify != Notification::Never) {
        let mut text = vec![summary.to_string()];
        let model: String =
            db.query_row("SELECT model FROM tasks WHERE id=?1", [task.id], |r| {
                r.get(0)
            })?;
        // Raw results need a model to word them.
        if !model.is_empty() {
            text.extend(findings(db, task.id, failed)?);
        }
        reports::file(
            db,
            task.id,
            RunId(run),
            if failed { "failure" } else { "result" },
            text,
        )?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn workflows(&self, space: i64) -> Result<Vec<String>> {
        spaces::project(&self.db, space)?;
        Ok(self.db.prepare("SELECT name||'@'||version FROM definitions WHERE space=?1 ORDER BY rowid DESC LIMIT 128")?.query_map([space],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn workflow(&self, space: i64, reference: &str) -> Result<Definition> {
        let definition: String = self
            .db
            .query_row(
                "SELECT definition FROM definitions WHERE space=?1 AND name||'@'||version=?2",
                params![space, reference],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
        Ok(serde_json::from_str(&definition)?)
    }
    pub(crate) fn save_workflow(&mut self, space: i64, save: SaveWorkflow) -> Result<String> {
        spaces::project(&self.db, space)?;
        let intent = serde_json::to_string(&(space, "save", &save))?;
        if let Some(result) = prior(&self.db, save.request_id, &intent)? {
            return Ok(result);
        }
        let def = save.definition;
        if def.schema_version != 1
            || !crate::project::valid_name(&def.name)
            || !(1..=32).contains(&def.steps.len())
        {
            return Err(Fault::Invalid(
                "Invalid workflow name, version or step count",
            ));
        }
        let mut ids = BTreeSet::new();
        for step in &def.steps {
            if !crate::project::valid_name(&step.id)
                || !ids.insert(&step.id)
                || step.needs.len() > 16
                || step.needs.iter().collect::<BTreeSet<_>>().len() != step.needs.len()
            {
                return Err(Fault::Invalid("Invalid step ID or dependencies"));
            }
            match (&step.script, &step.agent) {
                (Some(script), None) => {
                    self.source(space, script)?;
                }
                (None, Some(agent))
                    if matches!(agent.harness.as_deref(), None | Some("dux" | "codex")) =>
                {
                    super::validate_task(&agent.task)?
                }
                _ => {
                    return Err(Fault::Invalid(
                        "Each step requires one pinned script or agent",
                    ));
                }
            }
        }
        let mut done = BTreeSet::new();
        while done.len() < ids.len() {
            let before = done.len();
            for step in &def.steps {
                if step.needs.iter().all(|n| done.contains(n)) {
                    done.insert(&step.id);
                }
            }
            if before == done.len() {
                return Err(Fault::Invalid("Cycle or unknown dependency"));
            }
        }
        let tx = self.db.transaction()?;
        let version:i64=tx.query_row("INSERT INTO definitions SELECT ?1,?2,coalesce(max(version),0)+1,?3 FROM definitions WHERE space=?1 AND name=?2 RETURNING version",
            params![space,def.name,serde_json::to_string(&def)?],|r|r.get(0))?;
        let result = format!("{}@{version}", def.name);
        receipt(&tx, save.request_id, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn launch(
        &mut self,
        space: i64,
        reference: String,
        input: Launch,
        scope: Option<Scope>,
    ) -> Result<Task> {
        let def = self.workflow(space, &reference)?;
        let intent = serde_json::to_string(&(space, &reference, &input, scope.map(|s| s.run)))?;
        if let Some(result) = prior::<Task>(&self.db, input.request_id, &intent)? {
            return self.task(space, result.id);
        }
        let model = validate(&def, &input)?;
        if let Some(s) = scope {
            self.active(s)?;
        }
        let tx = self.db.transaction()?;
        let task = if let Some(scope) = scope {
            tasks::owner(&tx, scope.run)?
        } else {
            let goal = format!("Run {reference}");
            let origin = anchor(&tx, space, &goal, model, false)?;
            tasks::insert(&tx, space, origin, &goal, model, input.notify, None)?
        };
        install(&tx, task, &reference, def, &input, scope.map(|s| s.run))?;
        let result = tasks::view(&tx, space, task, true)?;
        receipt(&tx, input.request_id, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }
}
