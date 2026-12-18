use dux_protocol::{Control, Decision, Entry, Prompt, RunId, SpaceSnapshot, Start, Status, Steer};
use std::sync::Arc;
use uuid::Uuid;

pub(super) enum Update {
    Snapshot(Arc<SpaceSnapshot>, bool),
    Text(Vec<dux_client::workspace::Text>),
    Offline,
    Failed {
        retry: Option<Retry>,
        navigation: bool,
        error: String,
    },
}

#[derive(Clone)]
pub(super) struct Retry {
    pub(super) attention: Option<dux_protocol::Attention>,
    pub(super) quote: Option<Uuid>,
    pub(super) skill: Option<String>,
    pub(super) space: i64,
    pub(super) target: Option<RunId>,
    pub(super) request: Uuid,
    pub(super) text: String,
}

pub(super) enum Command {
    Start(i64, Start),
    Prompt(i64, Prompt),
    Cancel(i64, RunId, Control),
    Resume(i64, RunId, Control),
    Decide { id: RunId, decision: Decision },
    Steer { space: i64, id: RunId, input: Steer },
    Switch(String),
    Focus { space: i64, id: Option<RunId> },
}

#[derive(Default)]
pub(super) struct State {
    pub(super) attention: Option<dux_protocol::Attention>,
    pub(super) quote: Option<Uuid>,
    pub(super) model: Option<String>,
    pub(super) skill: Option<String>,
    pub(super) space: i64,
    pub(super) snapshot: Option<Arc<SpaceSnapshot>>,
    pub(super) navigating: bool,
    pub(super) updates_open: bool,
    pub(super) draft_open: bool,
    pub(super) reply: Option<RunId>,
    pub(super) retry: Option<Retry>,
}

impl State {
    pub(super) fn current(&self) -> Option<&Entry> {
        self.snapshot.as_ref()?.entries.last()
    }

    pub(super) fn pending(&self) -> Option<(RunId, Uuid)> {
        let run = &self.current()?.run;
        match run.status {
            Status::AwaitingApproval { approval } => Some((run.id, approval)),
            _ => None,
        }
    }
}

impl State {
    pub(super) fn focus_message(&self) -> Option<Uuid> {
        let page = self.snapshot.as_ref()?;
        let chat = self.current()?.run.chat.as_ref()?;
        page.messages
            .iter()
            .rev()
            .map(|p| &p.message)
            .find(|m| {
                chat.messages
                    .iter()
                    .any(|old| m.id == old.id || m.reply_to == Some(old.id))
            })
            .map(|m| m.id)
    }
    pub(super) fn begin_draft(&mut self, empty: bool) {
        if empty {
            self.attention = None;
        } else if self.attention.is_none() {
            self.attention = self.snapshot.as_ref().map(|p| dux_protocol::Attention {
                message_id: self.focus_message(),
                seen_through: p.sequence,
            });
        }
    }
    pub(super) fn answer(&self, chat: &dux_protocol::Chat) -> String {
        let mut lines = Vec::new();
        if let Some(page) = &self.snapshot {
            for part in &page.messages {
                let m = &part.message;
                if m.role == dux_protocol::Role::Assistant
                    && chat
                        .messages
                        .iter()
                        .any(|c| c.id == m.id || Some(c.id) == m.reply_to)
                {
                    lines.push(m.text.as_str());
                }
            }
        }
        if lines.is_empty() {
            chat.answer().to_owned()
        } else {
            lines.join("\n\n")
        }
    }
}
