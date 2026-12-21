//! Which messages belong together, so a conversation about several things stays readable.
//!
//! A thread is one request, everything said in reply to it and every message about its work.

use dux_protocol::{ChatPart, Entry, SpaceSnapshot};
use uuid::Uuid;

/// Follows replies up to the message that opened the exchange.
fn top<'a>(messages: &'a [ChatPart], part: &'a ChatPart) -> &'a ChatPart {
    let mut top = part;
    // A reply always follows what it answers, so this ends at the first message.
    for earlier in messages.iter().rev() {
        if top.message.reply_to == Some(earlier.message.id) {
            top = earlier;
        }
    }
    top
}

/// The messages of the thread around `id`, in the order they were sent.
pub(crate) fn thread(messages: &[ChatPart], id: Uuid) -> Option<Vec<&ChatPart>> {
    let part = messages.iter().find(|p| p.message.id == id)?;
    let root = top(messages, part);
    let related = |p: &ChatPart| {
        p.message.id == root.message.id || p.task_ids.iter().any(|t| root.task_ids.contains(t))
    };
    Some(
        messages
            .iter()
            .filter(|p| related(p) || related(top(messages, p)))
            .collect(),
    )
}

/// Whether a run answers the thread or does its work.
pub(crate) fn follows(page: &SpaceSnapshot, thread: &[&ChatPart], entry: &Entry) -> bool {
    let id = entry.run.id;
    thread.iter().any(|p| p.message.run_id == id)
        || page.tasks.iter().any(|task| {
            (task.coordinator == Some(id) || task.workers.contains(&id))
                && thread.iter().any(|p| p.task_ids.contains(&task.id))
        })
}

/// How many answers to a message stand apart from it, after something else was said.
pub(crate) fn later(messages: &[&ChatPart], id: Uuid) -> usize {
    let previous = std::iter::once(None).chain(messages.iter().map(|p| Some(&p.message)));
    previous
        .zip(messages)
        .filter(|(last, part)| {
            part.message.reply_to == Some(id) && dux_client::chat::apart(*last, id)
        })
        .count()
}
