use crate::{Message, Space};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL: &str = "dux.live.v1";
pub const WINDOW: usize = 8;
pub const MAX_SNAPSHOT: usize = 16 * 1024;
pub const MAX_FRAME: usize = 32 * 1024;
pub const MAX_TEXT: usize = 32 * 1024;
pub const MAX_APPEND: usize = 4096;
pub const MAX_PENDING: usize = 128;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cursor {
    pub epoch: Uuid,
    pub seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Part {
    pub position: i64,
    pub group_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Uuid>,
    pub message: Message,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preview {
    pub key: i64,
    pub attempt_id: Uuid,
    pub message: Message,
    pub offset: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct View {
    pub focus: i64,
    pub cursor: Cursor,
    pub spaces: Vec<Space>,
    pub history: Vec<Part>,
    pub active: Vec<Preview>,
    pub needs_input: u32,
    pub older: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Page {
    pub history: Vec<Part>,
    pub older: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Part(Part),
    Start(Preview),
    Append(i64, usize, String),
    Finish {
        key: i64,
        position: i64,
        bytes: usize,
    },
    Remove(i64),
    Space(Space),
    NeedsInput(u32),
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Delta {
    pub prev: i64,
    pub seq: i64,
    pub changes: Vec<Change>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Frame {
    Snapshot(View),
    Delta(Delta),
    /// A single append carries prev, seq, key, UTF-8 byte offset and text.
    Append(i64, i64, i64, usize, String),
    Ready(Cursor),
    /// Opt-in notification for clients that also render workflow state.
    Work {
        revision: i64,
        feed: Box<Frame>,
    },
}

impl Frame {
    pub fn changes(mut delta: Delta) -> Self {
        if matches!(delta.changes.as_slice(), [Change::Append(..)])
            && let Some(Change::Append(key, offset, text)) = delta.changes.pop()
        {
            return Self::Append(delta.prev, delta.seq, key, offset, text);
        }
        Self::Delta(delta)
    }

    pub fn expanded(self) -> Self {
        match self {
            Self::Append(prev, seq, key, offset, text) => Self::Delta(Delta {
                prev,
                seq,
                changes: vec![Change::Append(key, offset, text)],
            }),
            other => other,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Ack(Cursor),
    Focus(i64),
    Resync,
}
