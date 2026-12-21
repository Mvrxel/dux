use super::{Fault, Result, automations, spaces, tasks, topics};
use dux_protocol::{
    SPACE_PAGE,
    live::WINDOW,
    work::{Page, Read},
};
use rusqlite::{Connection, OptionalExtension};

// Work and the cursor used to suppress unchanged data must come from the same
// read transaction.
pub(crate) fn page(db: &mut Connection, space: i64, input: Read) -> Result<Page> {
    if input.entries.len() > SPACE_PAGE || input.messages.len() > WINDOW * 2 {
        return Err(Fault::Invalid("Invalid work window"));
    }
    let tx = db.transaction()?;
    let (revision, tasks_revision) = tx
        .query_row(
            "SELECT revision,tasks FROM work_heads WHERE space=?1",
            [space],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Fault::Missing)?;
    let sequence = topics::sequence(&tx, space)?;
    let spaces::Window {
        order,
        mut entries,
        previous,
        next,
    } = spaces::window(&tx, space, input.focus, &input.entries)?;
    let mut messages = topics::recent(&tx, space, input.sequence.unwrap_or(0))?;
    if input.focus.is_some() || spaces::project(&tx, space)?.is_some() {
        // A report comes from a hidden run. It belongs with the message it answers.
        let mut shown = Vec::new();
        for part in messages {
            let message = &part.message;
            if order.contains(&message.run_id)
                || topics::answers(&tx, message)?.is_some_and(|run| order.contains(&run))
            {
                shown.push(part);
            }
        }
        messages = shown;
    }
    let tasks = (input.tasks != Some(tasks_revision))
        .then(|| tasks::list(&tx, space, false))
        .transpose()?;
    let folder = spaces::folder(&tx, space)?;
    let needs_you = automations::needs_you(&tx, space)?;
    let listed = spaces::listed(&tx, space)?;
    tx.commit()?;

    let mut reuse = Vec::new();
    for part in &mut messages {
        let message = &mut part.message;
        if input.messages.contains(&(message.id, message.text.len())) {
            reuse.push(message.id);
            message.text.clear();
        }
    }
    for entry in &mut entries {
        // Both interfaces render activity. History duplicates the same log.
        entry.run.history.clear();
        if let Some(chat) = &mut entry.run.chat {
            for message in &mut chat.messages {
                if messages.iter().any(|part| part.message.id == message.id) {
                    message.text.clear();
                } else if !message.text.is_empty()
                    && input.messages.contains(&(message.id, message.text.len()))
                {
                    reuse.push(message.id);
                    message.text.clear();
                }
            }
        }
    }
    Ok(Page {
        revision,
        order,
        entries,
        previous,
        next,
        tasks,
        tasks_revision,
        sequence,
        messages,
        reuse,
        folder,
        needs_you,
        spaces: listed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, chat::Progress};
    use dux_protocol::{OpenSpace, Prompt, RunId, Status};

    #[test]
    fn text_does_not_invalidate_work_and_finishing_omits_known_text_and_activity() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("SQLite")).expect("engine");
        let space = engine
            .open_space(OpenSpace {
                directory: "/project".into(),
                name: "notes".into(),
            })
            .expect("space")
            .id;
        let (run, job) = engine
            .prompt(space, Prompt::new("test", "Summarize"))
            .expect("prompt");
        let attempt = job.expect("new job").attempt;
        let first = page(&mut engine.db, space, Read::default()).expect("first page");
        let entry = first.entries.first().expect("chat");
        let event = entry.activity.last().expect("started").id;
        let known = || Read {
            focus: None,
            entries: vec![(run.id, event, run.status)],
            sequence: Some(first.sequence),
            tasks: Some(first.tasks_revision),
            messages: vec![],
        };
        let text = "Zażółć 🦆".repeat(300);
        engine
            .progress(run.id, attempt, Progress::Text(text.clone()))
            .expect("append");
        let same = page(&mut engine.db, space, known()).expect("text only");
        assert_eq!(same.revision, first.revision);
        assert!(same.entries.is_empty() && same.messages.is_empty() && same.tasks.is_none());
        let reply = entry
            .run
            .chat
            .as_ref()
            .expect("chat")
            .messages
            .last()
            .expect("answer")
            .id;
        engine
            .progress(run.id, attempt, Progress::Completed(None))
            .expect("finish");
        let mut input = known();
        input.messages.push((reply, text.len()));
        let update = page(&mut engine.db, space, input).expect("final patch");
        assert!(update.revision > first.revision);
        assert_eq!(update.reuse, [reply]);
        assert_eq!(update.messages.len(), 1);
        assert!(
            update
                .messages
                .first()
                .expect("published part")
                .message
                .text
                .is_empty()
        );
        let changed = update.entries.first().expect("completed run");
        assert_eq!(changed.activity.len(), 1);
        assert!(changed.activity.first().expect("new event").id > event);
        assert!(
            changed
                .run
                .chat
                .as_ref()
                .expect("reply")
                .answer()
                .is_empty()
        );
        let mut clipped = known();
        clipped.messages.push((reply, 512));
        let repair = page(&mut engine.db, space, clipped).expect("repair prefix");
        assert_eq!(
            repair.messages.first().expect("full message").message.text,
            text
        );
    }

    #[test]
    fn invalid_cache_windows_are_rejected_before_loading_runs() {
        let mut db = Connection::open_in_memory().expect("SQLite");
        let input = Read {
            entries: vec![(RunId(1), 0, Status::Queued); SPACE_PAGE + 1],
            ..Read::default()
        };
        assert!(matches!(page(&mut db, 1, input), Err(Fault::Invalid(_))));
    }
}
