use crate::{Client, Result};
use dux_protocol::{
    Listed, Message, RunId, SpaceSnapshot, Status,
    live::{Preview, View},
    work::{Page, Read},
};
use flate2::read::GzDecoder;
use std::io::Read as _;
use uuid::Uuid;

pub(super) struct State {
    pub page: SpaceSnapshot,
    pub revision: i64,
    pub epoch: Uuid,
    tasks: i64,
}

/// A suffix belongs to exactly one attempt and byte offset. A late update
/// cannot write into a replacement answer or duplicate text from a newer read.
pub struct Text {
    run: RunId,
    attempt: Uuid,
    id: Uuid,
    offset: usize,
    text: String,
}

fn answer(page: &mut SpaceSnapshot, run: RunId, attempt: Uuid, id: Uuid) -> Option<&mut String> {
    let entry = page.entries.iter_mut().find(|e| e.run.id == run)?;
    if !matches!(
        entry.run.status,
        Status::Generating | Status::AwaitingApproval { .. }
    ) {
        return None;
    }
    let chat = entry
        .run
        .chat
        .as_mut()
        .filter(|chat| chat.attempt_id == attempt)?;
    Some(&mut chat.messages.last_mut().filter(|m| m.id == id)?.text)
}

impl Text {
    pub fn run(&self) -> RunId {
        self.run
    }

    pub fn apply(&self, page: &mut SpaceSnapshot) {
        if let Some(text) = answer(page, self.run, self.attempt, self.id)
            && text.len() == self.offset
        {
            text.push_str(&self.text);
        }
    }
}

fn complete(view: &View) -> impl Iterator<Item = &Message> {
    view.history
        .iter()
        .filter(|p| p.offset == 0)
        .map(|p| &p.message)
        .chain(
            view.active
                .iter()
                .filter(|p| p.offset == 0)
                .map(|p| &p.message),
        )
}

fn read(
    client: &Client,
    view: &View,
    focus: Option<RunId>,
    cached: Option<&State>,
) -> Result<Page> {
    let mut input = Read {
        focus,
        messages: complete(view)
            .filter(|m| !m.text.is_empty())
            .filter(|m| {
                !cached.is_some_and(|s| {
                    s.page
                        .entries
                        .iter()
                        .any(|e| e.run.id == m.run_id && e.run.status == Status::Completed)
                })
            })
            .map(|m| (m.id, m.text.len()))
            .collect(),
        ..Read::default()
    };
    if let Some(old) = cached {
        input.sequence = Some(old.page.sequence);
        input.tasks = Some(old.tasks);
        input.entries = old
            .page
            .entries
            .iter()
            .map(|e| {
                (
                    e.run.id,
                    e.activity.last().map_or(0, |event| event.id),
                    e.run.status,
                )
            })
            .collect();
    }
    let body = client.post(&format!("spaces/{}/work", view.focus), input)?;
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut data = Vec::new();
    GzDecoder::new(body.into_reader().take(LIMIT))
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if u64::try_from(data.len())? > LIMIT {
        return Err("Work page exceeded the read limit".into());
    }
    Ok(serde_json::from_slice(&data)?)
}

impl State {
    pub fn load(
        client: &Client,
        view: &View,
        focus: Option<RunId>,
        cached: Option<&Self>,
    ) -> Result<Self> {
        let cached = cached.filter(|s| {
            s.page.space.id == view.focus && s.epoch == view.cursor.epoch && s.page.focus == focus
        });
        let mut patch = read(client, view, focus, cached)?;
        let space = view
            .spaces
            .iter()
            .find(|s| s.id == view.focus)
            .ok_or("Missing current space")?;
        let restore = |message: &mut Message| -> Result<()> {
            if patch.reuse.contains(&message.id) {
                let found = complete(view)
                    .find(|m| m.id == message.id)
                    .ok_or("Missing live text")?;
                message.text.clone_from(&found.text);
            }
            Ok(())
        };
        let old = cached.map(|s| &s.page);
        let mut messages = old.map(|p| p.messages.clone()).unwrap_or_default();
        for mut part in patch.messages {
            restore(&mut part.message)?;
            messages.push(part);
        }
        messages.drain(..messages.len().saturating_sub(32));
        let mut entries = Vec::with_capacity(patch.order.len());
        for id in patch.order {
            let previous = old.and_then(|p| p.entries.iter().find(|e| e.run.id == id));
            let Some(index) = patch.entries.iter().position(|e| e.run.id == id) else {
                entries.push(previous.ok_or("Missing cached run")?.clone());
                continue;
            };
            let mut entry = patch.entries.swap_remove(index);
            if let Some(prior) = previous {
                let mut activity = prior.activity.clone();
                activity.append(&mut entry.activity);
                activity.drain(..activity.len().saturating_sub(96));
                entry.activity = activity;
            }
            if let Some(chat) = &mut entry.run.chat {
                for message in &mut chat.messages {
                    if let Some(part) = messages.iter().find(|p| p.message.id == message.id) {
                        message.text.clone_from(&part.message.text);
                    } else {
                        restore(message)?;
                    }
                }
            }
            entries.push(entry);
        }
        let tasks = patch
            .tasks
            .or_else(|| old.map(|p| p.tasks.clone()))
            .ok_or("Missing work summary")?;
        // A server from before projects sends no list. Its spaces then appear without folders.
        let spaces = if patch.spaces.is_empty() {
            view.spaces
                .iter()
                .map(|s| Listed {
                    id: s.id,
                    name: s.name.clone(),
                    robot: None,
                    folder: None,
                })
                .collect()
        } else {
            patch.spaces
        };
        Ok(Self {
            epoch: view.cursor.epoch,
            revision: patch.revision,
            tasks: patch.tasks_revision,
            page: SpaceSnapshot {
                space: space.clone(),
                names: view.spaces.iter().map(|s| s.name.clone()).collect(),
                spaces,
                entries,
                messages,
                tasks,
                focus,
                previous: patch.previous,
                next: patch.next,
                sequence: patch.sequence,
                folder: patch.folder,
                needs_you: patch.needs_you,
            },
        })
    }

    /// The work read can be ahead of the socket. Only append missing bytes.
    /// A clipped preview without the preceding bytes needs a fresh page.
    pub fn append(&mut self, previews: &[Preview]) -> Option<Vec<Text>> {
        let mut updates = Vec::new();
        for preview in previews {
            let (run, attempt, id) = (
                preview.message.run_id,
                preview.attempt_id,
                preview.message.id,
            );
            let Some(current) = answer(&mut self.page, run, attempt, id) else {
                continue;
            };
            let offset = current.len();
            let start = offset.checked_sub(preview.offset)?;
            if start >= preview.message.text.len() {
                continue;
            }
            let suffix = preview.message.text.get(start..)?;
            current.push_str(suffix);
            updates.push(Text {
                run,
                attempt,
                id,
                offset,
                text: suffix.to_owned(),
            });
        }
        Some(updates)
    }
}
