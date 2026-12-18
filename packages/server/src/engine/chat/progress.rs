//! Records provider progress on the active attempt and settles the run when it ends.

use super::{MAX_ANSWER, Progress};
use crate::engine::{
    Engine, Fault, Result, code, events, live, save, schedule, spaces, tasks, topics,
};
use dux_protocol::{ActivityKind, Role, Run, RunId, Status};
use rusqlite::Connection;
use uuid::Uuid;

impl Engine {
    pub(crate) fn progress(&mut self, id: RunId, attempt: Uuid, update: Progress) -> Result<()> {
        let mut run = self.get(Some(id))?.ok_or(Fault::Missing)?;
        let chat = run.chat.as_mut().ok_or(Fault::Missing)?;
        if (run.status != Status::Generating
            && !(matches!(run.status, Status::AwaitingApproval { .. })
                && matches!(update, Progress::Interrupted | Progress::Failed(_))))
            || chat.attempt_id != attempt
        {
            return Err(Fault::Conflict("This generation is no longer active"));
        }
        let tx = self.db.transaction()?;
        let transition = match update {
            Progress::Context(sources) => {
                run.history.push(sources.clone());
                spaces::record(
                    &tx,
                    &run,
                    ActivityKind::ContextLoaded,
                    "dux",
                    &sources,
                    None,
                )?;
                None
            }
            Progress::Text(text) => {
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1)",
                    [id.0],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Ok(());
                }
                let message = chat.messages.last_mut().ok_or(Fault::Missing)?;
                if message.text.len().saturating_add(text.len()) > MAX_ANSWER {
                    return Err(Fault::Provider("The reply exceeded the local size limit."));
                }
                live::append(&tx, id, message.text.len(), &text)?;
                message.text.push_str(&text);
                None
            }
            Progress::Directive(action, usage) => {
                chat.usage = usage;
                tasks::directive(&tx, &mut run, action)?;
                Some((
                    if run.status == Status::Queued {
                        Status::Queued
                    } else {
                        Status::Completed
                    },
                    ActivityKind::Completed,
                    "Decision recorded".to_owned(),
                ))
            }
            Progress::Completed(usage) => {
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1 AND state='active')",
                    [id.0],
                    |r| r.get::<_, bool>(0),
                )? {
                    chat.messages.retain(|m| m.role == Role::User);
                }
                chat.usage = usage;
                let label = match usage {
                    Some(counts) => format!(
                        "Response complete · {} input tokens · {} output tokens",
                        counts.input_tokens, counts.output_tokens
                    ),
                    None => "Response complete".to_owned(),
                };
                Some((Status::Completed, ActivityKind::Completed, label))
            }
            Progress::Failed(reason) => {
                chat.error = Some(reason.into());
                Some((Status::Failed, ActivityKind::Failed, reason.to_owned()))
            }
            Progress::Interrupted => Some((
                Status::Interrupted,
                ActivityKind::Interrupted,
                "Server stopped during the response".to_owned(),
            )),
        };
        if let Some((status, kind, label)) = transition {
            code::abandon(&tx, attempt)?;
            run.draft.clear();
            run.status = status;
            schedule::settle(&tx, &run)?;
            spaces::record(&tx, &run, kind, "dux", &label, None)?;
            run.history.push(label);
        }
        save(&tx, &run)?;
        if run.status != Status::Generating {
            finish(&tx, &run)?;
        }
        tx.commit()?;
        if run.status != Status::Generating {
            self.approvals.remove(&id);
            self.streams.remove(&id);
        }
        Ok(())
    }

    /// Marks every response a stopped server left running as interrupted.
    pub(in crate::engine) fn interrupt_chat(&mut self) -> Result<()> {
        let pending = self
            .db
            .prepare(
                "SELECT snapshot FROM runs WHERE state='generating' OR
                 (state='awaiting_approval' AND json_extract(snapshot,'$.chat') IS
                 NOT NULL)",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for json in pending {
            let run: Run = serde_json::from_str(&json)?;
            let chat = run.chat.ok_or(Fault::Missing)?;
            self.progress(run.id, chat.attempt_id, Progress::Interrupted)?;
        }
        Ok(())
    }
}

/// Publishes a completed chat answer to the timeline, closes the live preview and notifies
/// the run's task.
fn finish(db: &Connection, run: &Run) -> Result<()> {
    if run.workflow == dux_protocol::workflow::CHAT
        && run.status == Status::Completed
        && tasks::membership(db, run.id)?.is_none()
    {
        let space = spaces::owner(db, run.id)?.ok_or(Fault::Missing)?;
        for m in &run.chat.as_ref().ok_or(Fault::Missing)?.messages {
            if !m.text.is_empty() {
                topics::part(db, space, m, m.id)?
            }
        }
    }
    live::remove(db, run.id)?;
    if run.status != Status::Queued {
        events::finished(db, run)?;
    }
    Ok(())
}
