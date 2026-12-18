use dux_protocol::{Control, Decision, Entry, Prompt, RunId, SpaceSnapshot, Start, Status, Steer};
use std::sync::Arc;
use uuid::Uuid;

pub(super) enum Update {
    Snapshot(Arc<SpaceSnapshot>, bool),
    Offline,
    Failed {
        retry: Option<Retry>,
        navigation: bool,
        error: String,
    },
}

#[derive(Clone)]
pub(super) struct Retry {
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
