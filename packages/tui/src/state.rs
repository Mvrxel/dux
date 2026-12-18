use dux_client::chat::DraftFocus;
use dux_protocol::{Control, Decision, Entry, Prompt, RunId, SpaceSnapshot, Start, Status, Steer};
use std::sync::Arc;
use uuid::Uuid;

pub(super) enum Update {
    Snapshot(Arc<SpaceSnapshot>, bool),
    Text(Vec<dux_client::workspace::Text>),
    Offline,
    Accepted(Retry),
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
    SelectModel(String),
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
    pub(super) personal: bool,
    pub(super) submitting: bool,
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
        DraftFocus::CurrentChat.message_id(self.snapshot.as_deref()?)
    }

    pub(super) fn begin_draft(&mut self, empty: bool) {
        DraftFocus::CurrentChat.update(&mut self.attention, self.snapshot.as_deref(), empty);
    }

    pub(super) fn timeline(&self) -> bool {
        self.personal && self.snapshot.as_ref().is_some_and(|p| p.focus.is_none())
    }

    pub(super) fn instruction<'a>(&self, run: &'a dux_protocol::Run) -> &'a str {
        if self.personal
            && let Some(message) = run.chat.as_ref().and_then(|c| c.messages.first())
        {
            return &message.text;
        }
        &run.task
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
