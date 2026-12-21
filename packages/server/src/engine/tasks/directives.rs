//! Applies the directive a run returns at the end of its turn.

use super::{membership, owner, terminal, view};
use crate::engine::{Fault, Result, events, reports, spaces, topics, validate_task};
use dux_protocol::{Message, Role, Run, RunId, Status};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Directive {
    Reply {
        parts: Value,
        /// The message this answers. Without one the server picks it.
        to: Option<Value>,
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

pub(in crate::engine) fn parts(value: Value) -> Result<Vec<String>> {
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

pub(in crate::engine) fn publish(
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

/// Reports whether the user said something that no coordinator turn has read yet.
pub(in crate::engine) fn unread(db: &Connection, task: i64) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM inbox WHERE task=?1 AND target=0 AND delivered=0 AND answer IS NULL",
        )?
        .exists([task])?)
}

/// Sets a decision aside because the user spoke while the coordinator was making it.
fn reconsider(db: &Connection, run: RunId, task: i64, action: &Directive) -> Result<()> {
    let draft: String = match action {
        Directive::Complete { summary: text, .. }
        | Directive::Fail { reason: text, .. }
        | Directive::Block { question: text } => text.chars().take(512).collect(),
        Directive::Wait { .. } | Directive::Reply { .. } => String::new(),
    };
    super::wake(db, task)?;
    events::emit(
        db,
        task,
        "task.reconsidered",
        "server",
        Some(run),
        json!({"draft":draft}),
    )?;
    Ok(())
}

fn wait_for_answer(db: &Connection, run: &mut Run, task: i64, question: Uuid) -> Result<()> {
    let key = question.to_string();
    if db.execute(
        "UPDATE members SET question=?1 WHERE run=?2 AND EXISTS( SELECT 1
                 FROM inbox WHERE id=?1 AND task=?3 AND sender=?2 AND expires IS
                 NOT NULL)",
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
    Ok(())
}

fn wait_for_work(
    db: &Connection,
    run: RunId,
    id: i64,
    until: Option<String>,
    question: Option<Uuid>,
) -> Result<()> {
    if question.is_some() && until.is_some() {
        return Err(Fault::Invalid("Choose one wait condition"));
    }
    let mode = if let Some(q) = question {
        db.query_row(
            "SELECT 1 FROM inbox WHERE id=?1 AND task=?2 AND sender=?3 AND
                 expires IS NOT NULL",
            params![q.to_string(), id, run.0],
            |_| Ok(()),
        )
        .optional()?
        .ok_or(Fault::Missing)?;
        q.to_string()
    } else {
        until.unwrap_or_else(|| "all".into())
    };
    if !matches!(mode.as_str(), "all" | "any") && question.is_none() {
        return Err(Fault::Invalid("Invalid wait condition"));
    }
    db.execute(
        "UPDATE tasks SET
                 state='waiting',waiting=?2,revision=revision+1,direct=(model='')
                 WHERE id=?1",
        params![id, mode],
    )?;
    events::emit(
        db,
        id,
        "task.waiting",
        "coordinator",
        Some(run),
        json!({"until":mode}),
    )?;
    events::evaluate(db, id)
}

pub(in crate::engine) fn directive(
    db: &Connection,
    run: &mut Run,
    action: Directive,
) -> Result<()> {
    let space = spaces::owner(db, run.id)?.ok_or(Fault::Missing)?;
    let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
    let target = chat
        .messages
        .pop()
        .and_then(|m| m.reply_to)
        .ok_or(Fault::Missing)?;
    if let Directive::Reply { parts: reply, to } = action {
        let to = to.and_then(|id| serde_json::from_value(id).ok());
        if reports::announces(db, run.id)? {
            chat.messages
                .extend(reports::reply(db, run.id, parts(reply)?, to)?);
            return Ok(());
        }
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
        return wait_for_answer(db, run, task, *question);
    }
    let id = owner(db, run.id)?;
    if unread(db, id)? {
        return reconsider(db, run.id, id, &action);
    }
    let task = view(db, space, id, false)?;
    let failed = matches!(action, Directive::Fail { .. });
    let reply = match action {
        Directive::Wait { until, question } => {
            wait_for_work(db, run.id, id, until, question)?;
            None
        }
        Directive::Block { question } => {
            validate_task(&question)?;
            db.execute(
                "UPDATE tasks SET state='blocked',summary=?2,revision=revision+1
                 WHERE id=?1",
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
            Some(("question", Value::String(question)))
        }
        Directive::Complete { summary, reply }
        | Directive::Fail {
            reason: summary,
            reply,
        } => {
            validate_task(&summary)?;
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
            dux_workflows::orchestration::notify(task.notify, failed, reply.is_some())
                .then(|| {
                    reply.unwrap_or_else(|| {
                        json!(if failed {
                            "Task failed."
                        } else {
                            "Task completed."
                        })
                    })
                })
                .map(|reply| (if failed { "failure" } else { "result" }, reply))
        }
        Directive::Reply { .. } => return Err(Fault::Invalid("Invalid task directive")),
    };
    if let Some((kind, value)) = reply {
        chat.messages
            .extend(reports::file(db, id, run.id, kind, parts(value)?)?)
    }
    Ok(())
}
