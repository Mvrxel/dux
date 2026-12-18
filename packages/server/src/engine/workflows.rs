use super::{
    Engine, Fault, Result,
    chat::Generation,
    code::{Admission, Scope},
    events, spaces, tasks, topics,
};
use dux_protocol::{
    ActivityKind, Chat, Definition, Execute, Launch, Message, Notification, Program, Prompt, Role,
    Run, RunId, SaveWorkflow, Status, Step, Task,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

pub(crate) enum Link {
    Step(i64, String),
    Followup(i64),
    Owner(i64),
    Child(Vec<RunId>),
}

pub(super) fn attach(db: &Connection, run: &Run, admission: &Admission) -> Result<()> {
    let (task, role, peers) = match &admission.link {
        None => return Ok(()),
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

fn arguments(db: &Connection, task: i64, spec: &Step) -> Result<Value> {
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

fn anchor(db: &Connection, space: i64, goal: &str, model: &str) -> Result<Uuid> {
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
    topics::part(db, space, &message, origin)?;
    spaces::record(db, &run, ActivityKind::Started, "You", goal, None)?;
    Ok(origin)
}
pub(super) fn notify(db: &Connection, task: i64, failed: bool, summary: &str) -> Result<()> {
    let (space, run): (i64, i64) = db.query_row(
        "SELECT t.space,p.run FROM tasks t JOIN parts p ON p.id=t.origin WHERE t.id=?1",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let task = tasks::view(db, space, task, false)?;
    if task.notify == Notification::Always || (failed && task.notify != Notification::Never) {
        tasks::publish(
            db,
            space,
            RunId(run),
            task.origin,
            vec![summary.to_string()],
        )?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn workflows(&self, space: i64) -> Result<Vec<String>> {
        spaces::directory(&self.db, space)?;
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
        spaces::directory(&self.db, space)?;
        let intent = serde_json::to_string(&(space, "save", &save))?;
        if let Some(result) = tasks::prior(&self.db, save.request_id, &intent)? {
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
        tasks::receipt(&tx, save.request_id, &intent, &result)?;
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
        if let Some(result) = tasks::prior::<Task>(&self.db, input.request_id, &intent)? {
            return self.task(space, result.id);
        }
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
        if let Some(s) = scope {
            self.active(s)?;
        }
        let tx = self.db.transaction()?;
        let task = if let Some(scope) = scope {
            tasks::owner(&tx, scope.run)?
        } else {
            let goal = format!("Run {reference}");
            let origin = anchor(&tx, space, &goal, model)?;
            tasks::insert(&tx, space, origin, &goal, model, input.notify, None)?
        };
        if tx.execute("UPDATE tasks SET workflow=?2,input=?3,state=CASE WHEN direct THEN 'waiting' ELSE state END,
            turns=CASE WHEN direct THEN 0 ELSE max(turns,3) END WHERE id=?1 AND workflow IS NULL",params![task,reference,input.input.to_string()])?==0{return Err(Fault::Conflict("Task already owns a workflow"))}
        for step in def.steps {
            tx.execute(
                "INSERT INTO steps(task,name,spec) VALUES(?1,?2,?3)",
                params![task, step.id, serde_json::to_string(&step)?],
            )?;
        }
        events::emit(
            &tx,
            task,
            "workflow.started",
            "server",
            scope.map(|s| s.run),
            json!({"reference":reference}),
        )?;
        let result = tasks::view(&tx, space, task, true)?;
        tasks::receipt(&tx, input.request_id, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn ready(&mut self) -> Result<Option<Generation>> {
        if self.streams.len() >= 8 {
            return Ok(None);
        }
        let answered:Option<(i64,i64)>=self.db.query_row("SELECT m.run,t.space FROM members m JOIN inbox i ON i.id=m.question JOIN runs r ON r.id=m.run JOIN tasks t ON t.id=m.task
            WHERE i.answer IS NOT NULL AND r.state='queued' AND t.state IN ('active','waiting') ORDER BY m.run LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((id, space)) = answered {
            return self.release(space, RunId(id)).map(Some);
        }
        let deferred:Option<(i64,i64,bool)>=self.db.query_row("SELECT a.run,space_id,a.request->>'$.delivery.expected_attempt_id'=r.snapshot->>'$.chat.attempt_id'  FROM anchors a JOIN space_runs s ON s.run_id=a.run JOIN runs r ON r.id=a.deferred
            JOIN runs d ON d.id=a.run WHERE d.state='queued' AND r.state IN ('completed','failed','cancelled','interrupted') LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((id, _space, false)) = deferred {
            let mut run = self.get(Some(RunId(id)))?.ok_or(Fault::Missing)?;
            run.status = Status::Cancelled;
            let tx = self.db.transaction()?;
            tx.execute("UPDATE anchors SET deferred=NULL WHERE run=?1", [id])?;
            spaces::record(
                &tx,
                &run,
                ActivityKind::Cancelled,
                "dux",
                "Deferred target was replaced",
                None,
            )?;
            super::save(&tx, &run)?;
            tx.commit()?;
            return Ok(None);
        }
        if let Some((id, space, true)) = deferred {
            return self.release(space, RunId(id)).map(Some);
        }
        let owner:Option<(i64,i64,String,String)>=self.db.query_row("SELECT id,space,goal,model FROM tasks WHERE state='waiting' AND wake=1 AND turns>0 ORDER BY id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        if let Some((task, space, goal, model)) = owner {
            return self
                .admit(
                    space,
                    Prompt::new(model, goal),
                    Some(Admission {
                        link: Some(Link::Owner(task)),
                        execute: None,
                        parent: None,
                        schedule: None,
                    }),
                )
                .map(|(_, job)| job);
        }
        let followup:Option<(i64,i64,String,String)>=self.db.query_row("SELECT d.rowid,t.space,d.followup,e.payload FROM deliveries d JOIN task_events e ON d.event=e.id JOIN tasks t ON e.task=t.id
          WHERE d.followup IS NOT NULL AND d.run IS NULL AND t.state!='cancelled' ORDER BY d.rowid LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        if let Some((delivery, space, script, payload)) = followup {
            let execute = Execute::new(
                Program::Run {
                    script: script.clone(),
                },
                json!({"event":serde_json::from_str::<Value>(&payload)?}),
            );
            return self
                .admit(
                    space,
                    Prompt::new("", format!("Run {script}")),
                    Some(Admission {
                        link: Some(Link::Followup(delivery)),
                        execute: Some(execute),
                        parent: None,
                        schedule: None,
                    }),
                )
                .map(|(_, job)| job);
        }
        let next:Option<(i64,i64,String,String)>=self.db.query_row("SELECT t.id,space,model,spec FROM steps s JOIN tasks t ON s.task=t.id
            WHERE t.state IN ('active','waiting') AND s.state='pending' AND NOT EXISTS(SELECT 1 FROM json_each(s.spec,'$.needs') n JOIN steps p ON p.task=s.task AND p.name=n.value WHERE p.state!='completed')
            ORDER BY s.rowid LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let Some((task, space, model, spec)) = next else {
            return Ok(None);
        };
        let step: Step = serde_json::from_str(&spec)?;
        let input = match arguments(&self.db, task, &step) {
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
                skip(&tx, task)?;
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
        self.admit(
            space,
            prompt,
            Some(Admission {
                execute,
                link: Some(Link::Step(task, step.id)),
                parent: None,
                schedule: None,
            }),
        )
        .map(|(_, job)| job)
    }
}
