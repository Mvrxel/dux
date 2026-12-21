//! Records provider progress on the active attempt and settles the run when it ends.

use super::{MAX_ANSWER, Progress};
use crate::engine::{
    Engine, Fault, Result, code, events, live, reports, save, schedule, spaces, tasks, topics,
};
use dux_protocol::{ActivityKind, Role, Run, RunId, Status};
use rusqlite::{Connection, params};
use uuid::Uuid;

impl Engine {
    /// Streamed text is committed without waiting for the disk. Every other step waits, and
    /// that also secures the text before it.
    pub(crate) fn progress(&mut self, id: RunId, attempt: Uuid, update: Progress) -> Result<()> {
        if !matches!(update, Progress::Text(_)) {
            return self.apply(id, attempt, update);
        }
        self.db.execute_batch("PRAGMA synchronous=NORMAL")?;
        let result = self.apply(id, attempt, update);
        self.db.execute_batch("PRAGMA synchronous=FULL")?;
        result
    }

    fn apply(&mut self, id: RunId, attempt: Uuid, update: Progress) -> Result<()> {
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
            Progress::Proposal(step, usage) => {
                chat.usage = usage;
                crate::engine::approvals::propose(&tx, &mut run, step)?;
                None
            }
            Progress::Opening => {
                let message = chat.messages.last_mut().ok_or(Fault::Missing)?;
                if !message.text.trim().is_empty()
                    && tx.execute(
                        "UPDATE turns SET opening=?2 WHERE run=?1 AND opening IS NULL",
                        params![id.0, message.id.to_string()],
                    )? == 1
                {
                    let space = spaces::owner(&tx, id)?.ok_or(Fault::Missing)?;
                    topics::part(&tx, space, message, message.id)?;
                    tx.execute(
                        "DELETE FROM evidence WHERE rowid=(SELECT rowid FROM parts WHERE id=?1)",
                        [message.id.to_string()],
                    )?;
                    message.id = Uuid::new_v4();
                    message.text.clear();
                    live::start(&tx, space, &run)?;
                }
                None
            }
            Progress::Text(text) => {
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks t JOIN spaces s ON s.id=t.space WHERE t.owner=?1 AND s.directory IS NOT NULL)",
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
                if let Some(task) = tasks::membership(&tx, id)?
                    && tx
                        .prepare("SELECT 1 FROM tasks WHERE owner=?1 AND state='active'")?
                        .exists([id.0])?
                {
                    let space = spaces::owner(&tx, id)?.ok_or(Fault::Missing)?;
                    if spaces::project(&tx, space)?.is_none() {
                        let answer = chat.messages.last_mut().ok_or(Fault::Missing)?;
                        if answer.text.trim().is_empty() {
                            return Err(Fault::Invalid("Expected a model answer"));
                        }
                        // A coordinator resumed by its helpers answers the original request.
                        answer.reply_to = Some(tasks::view(&tx, space, task, false)?.origin);
                        topics::part(&tx, space, answer, answer.id)?;
                        if tasks::unread(&tx, task)? {
                            tasks::wake(&tx, task)?;
                        } else if events::outstanding(&tx, task)?.0 {
                            tx.execute("UPDATE tasks SET turns=max(turns,1) WHERE id=?1", [task])?;
                            tasks::wait_for_work(&tx, id, task, None, None)?;
                        } else {
                            tasks::terminal(&tx, task, "completed", &run.task)?;
                        }
                    } else {
                        chat.messages.retain(|m| m.role == Role::User);
                    }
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
        if !matches!(
            run.status,
            Status::Generating | Status::AwaitingApproval { .. }
        ) {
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
        self.db.execute(
            "UPDATE proposals SET progress='uncertain' WHERE progress='running'",
            [],
        )?;
        let pending = self
            .db
            .prepare(
                "SELECT snapshot FROM runs WHERE state='generating' OR
                 (state='awaiting_approval' AND json_extract(snapshot,'$.chat') IS
                 NOT NULL AND NOT EXISTS(SELECT 1 FROM proposals p WHERE p.run=runs.id AND p.state='pending'))",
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
    reports::settle(db, run)?;
    if run.status != Status::Queued {
        events::finished(db, run)?;
    }
    Ok(())
}
