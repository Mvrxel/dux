use super::admission::{insert, new_run};
use crate::engine::{Engine, Fault, Result, personal, receipts, spaces, topics};
use dux_protocol::{AccountState, ActivityKind, Prompt, Receipt, RunId, Turn, workflow};
use rusqlite::{OptionalExtension, params};

impl Engine {
    pub(crate) fn turn(
        &mut self,
        space: i64,
        input: Turn,
        account: AccountState,
    ) -> Result<Receipt> {
        if spaces::project(&self.db, space)?.is_some() {
            return Err(Fault::Conflict("Choose a personal space"));
        }
        if !input.valid() {
            return Err(Fault::Invalid("Enter a message of up to 16 KiB"));
        }
        let intent = serde_json::to_string(&("turn", space, &input.text, input.reply_to))?;
        let key = input.request_id;
        let tx = self.db.transaction()?;
        if let Some(result) = receipts::prior(&tx, key, &intent)? {
            return Ok(result);
        }
        personal::unused(&tx, key)?;
        match account {
            AccountState::SetupRequired => return Err(Fault::Conflict("setup_required")),
            AccountState::LimitReached => return Err(Fault::Conflict("limit_reached")),
            AccountState::Ready => {}
        }
        if tx.query_row(
            "SELECT COUNT(*) FROM turns t JOIN runs r ON r.id=t.run WHERE r.state='queued'",
            [],
            |r| r.get::<_, i64>(0),
        )? >= 64
        {
            return Err(Fault::Busy);
        }
        let model: String = tx.query_row("SELECT model FROM profile", [], |row| row.get(0))?;
        let prompt = Prompt {
            request_id: key,
            model,
            text: input.text,
            attention: input.attention,
            reply_to: input.reply_to,
            delivery: None,
            skills: vec![],
        };
        topics::validate(&tx, space, &prompt)?;
        let boundary = topics::sequence(&tx, space)?;
        let request = serde_json::to_string(&prompt)?;
        let id = RunId(tx.query_row("SELECT coalesce(max(id),0)+1 FROM runs", [], |r| r.get(0))?);
        let mut run = new_run(id, prompt, workflow::CHAT, true);
        run.task = run.task.split_whitespace().collect::<Vec<_>>().join(" ");
        run.task.truncate(run.task.floor_char_boundary(512));
        let chat = run.chat.as_ref().ok_or(Fault::Missing)?;
        let result = Receipt {
            request_id: key,
            run_id: id,
            attempt_id: chat.attempt_id,
            message_id: chat.messages.first().ok_or(Fault::Missing)?.id,
        };
        insert(&tx, space, &run, &key.to_string(), None, &request, None)?;
        tx.execute(
            "INSERT INTO turns(run,boundary) VALUES(?1,?2)",
            params![id.0, boundary],
        )?;
        spaces::record(&tx, &run, ActivityKind::Started, "You", &run.task, None)?;
        receipts::receipt(&tx, key, &intent, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub(in crate::engine) fn queued_turn(&self) -> Result<Option<(i64, RunId)>> {
        Ok(self
            .db
            .query_row(
                "SELECT space_id,id FROM runs r JOIN turns t ON r.id=t.run
            JOIN space_runs s ON r.id=s.run_id WHERE r.state='queued' ORDER BY r.id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, RunId(r.get(1)?))),
            )
            .optional()?)
    }
}
