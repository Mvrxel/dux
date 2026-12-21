use super::{Engine, Fault, Result, automations::Trigger, code::Scope, events, tasks};
use dux_protocol::TaskEvent;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subscription {
    event: String,
    script: Option<String>,
    /// Starts this workflow directly, without a decision script.
    workflow: Option<String>,
    outcome: Option<String>,
    scope: Option<String>,
    #[serde(rename = "allowScript")]
    allowed: Option<String>,
}
pub(crate) struct Delivery {
    pub event: TaskEvent,
    pub consumer: String,
    pub source: Option<String>,
}

impl Engine {
    pub(crate) fn subscribe(&mut self, scope: Scope, input: Subscription) -> Result<Uuid> {
        self.active(scope)?;
        if !matches!(
            input.event.as_str(),
            "agent.settled"
                | "check.finished"
                | "task.completed"
                | "task.failed"
                | "task.blocked"
                | "task.cancelled"
                | "agent.asked"
                | "agent.answered"
                | "run.steered"
        ) {
            return Err(Fault::Invalid("Unsupported subscription event"));
        }
        let task = match input.scope.as_deref().unwrap_or("task") {
            "task" => Some(tasks::owner(&self.db, scope.run)?),
            "space" => None,
            _ => return Err(Fault::Invalid("Expected task or space scope")),
        };
        let script = match (input.script, input.workflow) {
            (Some(script), None) if input.outcome.is_none() => script,
            (None, Some(workflow)) if input.allowed.is_none() => {
                return self.add_trigger(
                    scope,
                    Trigger {
                        event: input.event,
                        outcome: input.outcome,
                        workflow,
                        task,
                    },
                );
            }
            _ => {
                return Err(Fault::Invalid(
                    "Supply a workflow with an optional outcome, or a script with an optional allowScript",
                ));
            }
        };
        self.source(scope.space, &script)?;
        if let Some(script) = &input.allowed {
            self.source(scope.space, script)?;
        }
        let id = Uuid::new_v4();
        if self.db.execute("INSERT INTO hooks SELECT ?1,?2,?3,?4,?5,?6 WHERE (SELECT count(*) FROM hooks WHERE space=?2)<32",
            params![id.to_string(),scope.space,task,input.event,script,input.allowed])?==0{return Err(Fault::Busy)}
        Ok(id)
    }
    pub(crate) fn unsubscribe(&mut self, scope: Scope, id: Uuid) -> Result<()> {
        self.active(scope)?;
        if self.remove_trigger(scope, id)? {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        if tx.execute("DELETE FROM hooks WHERE space=?1 AND id=?2 AND (task IS NULL OR task IN (SELECT id FROM tasks WHERE owner=?3))",params![scope.space,id.to_string(),scope.run.0])?==0{return Err(Fault::Missing)}
        tx.execute(
            "UPDATE deliveries SET result='cancelled',followup=NULL WHERE consumer=?1 AND run IS NULL",
            [id.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn delivery(&self) -> Result<Option<Delivery>> {
        let entry:Option<(String,String,Option<String>)>=self.db.query_row("SELECT e.payload,d.consumer,d.script FROM deliveries d JOIN task_events e ON d.event=e.id WHERE result IS NULL ORDER BY d.rowid LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((payload, consumer, script)) = entry else {
            return Ok(None);
        };
        let event: TaskEvent = serde_json::from_str(&payload)?;
        let source = script
            .map(|script| self.source(event.space_id, &script))
            .transpose()?;
        Ok(Some(Delivery {
            event,
            consumer,
            source,
        }))
    }
    pub(crate) fn deliver(&mut self, delivery: Delivery, decision: Value) -> Result<()> {
        let event = delivery.event;
        let task = event.task_id;
        let tx = self.db.transaction()?;
        if tx.execute(
            "UPDATE deliveries SET result=?3 WHERE event=?1 AND consumer=?2 AND result IS NULL",
            params![
                event.id.to_string(),
                delivery.consumer,
                decision.to_string()
            ],
        )? == 0
        {
            return Ok(());
        }
        let (state, cursor): (String, i64) =
            tx.query_row("SELECT state,cursor FROM tasks WHERE id=?1", [task], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let mut valid = true;
        if decision == json!({"action":"wake","target":"owner"}) {
            if cursor < event.seq && matches!(state.as_str(), "active" | "waiting") {
                tx.execute("UPDATE tasks SET wake=1 WHERE id=?1 AND direct=0", [task])?;
                events::evaluate(&tx, task)?;
            }
        } else if decision.get("action") == Some(&json!("run")) {
            valid = if let Some(reference) = decision.get("script").and_then(Value::as_str) {
                state!="cancelled" && tx.execute("UPDATE deliveries SET followup=allowed WHERE event=?1 AND consumer=?2 AND allowed=?3
                    AND (SELECT COUNT(*) FROM deliveries WHERE followup IS NOT NULL AND run IS NULL)<128",params![event.id.to_string(),delivery.consumer,reference])?==1
            } else {
                false
            };
        } else if decision.get("action") == Some(&json!("send"))
            && decision.get("target") == Some(&json!("owner"))
        {
            if let Some(text) = decision
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| super::validate_task(s).is_ok())
            {
                tx.execute("INSERT INTO inbox(id,task,sender,target,text) SELECT ?1,id,0,owner,?3 FROM tasks WHERE id=?2 AND owner IS NOT NULL AND state IN ('waiting','active') AND (SELECT count(*) FROM inbox WHERE task=?2)<128",params![Uuid::new_v4().to_string(),task,text])?;
            } else {
                valid = false
            }
        } else if decision != json!({"action":"record"}) && decision != json!({"action":"ignore"}) {
            valid = false
        }
        if delivery.consumer != "plugins" || !valid {
            events::emit(
                &tx,
                task,
                if valid {
                    "hook.delivered"
                } else {
                    "hook.failed"
                },
                "plugin",
                None,
                json!({"consumer":delivery.consumer,"cause":event.id,"action":decision.get("action").and_then(Value::as_str).map(|s|s.chars().take(24).collect::<String>())}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn expire_questions(&mut self) -> Result<bool> {
        let tx = self.db.transaction()?;
        let next:Option<(String,i64)>=tx.query_row("UPDATE inbox SET answer='Question expired',delivered=0 WHERE id=(SELECT id FROM inbox WHERE expires<=unixepoch() AND answer IS NULL LIMIT 1) RETURNING id,task",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((id, task)) = next {
            events::emit(
                &tx,
                task,
                "question.expired",
                "server",
                None,
                json!({"id":id}),
            )?;
            events::settle(&tx, task)?;
            events::evaluate(&tx, task)?;
            tx.commit()?;
            return Ok(true);
        }
        Ok(false)
    }
}
