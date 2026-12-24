//! Model and script responses in a space: admission, control, progress and prior history.

mod admission;
mod control;
mod history;
mod progress;
mod restart;
mod steer;
mod turns;

pub(crate) use steer::UNREAD;
pub(super) use steer::instruct;

use super::tasks;
use dux_protocol::{Control, Message, RunId, Steer, Usage};
use rusqlite::Connection;
use uuid::Uuid;

pub(crate) const MAX_ANSWER: usize = dux_protocol::live::MAX_TEXT;

pub(super) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_commands (
            request_id TEXT PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
            command TEXT NOT NULL CHECK (json_valid(command))
        ) STRICT;
        CREATE TABLE IF NOT EXISTS past_attempts (
            id TEXT PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES space_runs(run_id),
            state TEXT NOT NULL, reply TEXT NOT NULL CHECK (json_valid(reply))
        ) STRICT;
        CREATE INDEX IF NOT EXISTS attempts_by_run ON past_attempts(run_id);",
    )
}

#[derive(serde::Serialize)]
pub(crate) enum Command {
    Steer(Steer),
    Cancel(Control),
    Resume(Control),
}

impl Command {
    fn request_id(&self) -> Uuid {
        match self {
            Self::Steer(input) => input.request_id,
            Self::Cancel(input) | Self::Resume(input) => input.request_id,
        }
    }
}

/// Decides what a run may do and who reads its text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Talks to the user: answers a message or passes on what a coordinator reported.
    /// It reads, and hands work to a coordinator.
    Responder,
    /// Coordinates or carries out work in private.
    Worker,
}

pub(crate) struct Generation {
    pub robot: Option<Message>,
    pub part: Part,
    /// A coordinator's report started this run, not a message from the user.
    pub report: bool,
    pub space: i64,
    pub board: serde_json::Value,
    pub execute: Option<dux_protocol::Execute>,
    pub id: RunId,
    pub attempt: Uuid,
    pub model: String,
    pub usage: Option<Usage>,
    pub opened: bool,
    /// The folder this run works in, fixed when the run was admitted.
    pub directory: Option<std::path::PathBuf>,
    pub personal: bool,
    pub auto: bool,
    pub skills: Vec<String>,
    pub history: Vec<Vec<Message>>,
    pub current: Vec<Message>,
    /// The steps of earlier attempts, or of this one before the user joined in.
    pub transcript: Vec<serde_json::Value>,
}

impl Generation {
    pub fn scope(&self) -> super::code::Scope {
        super::code::Scope {
            space: self.space,
            run: self.id,
            attempt: self.attempt,
        }
    }

    /// Whether this run decides for its task. Every other member of the task is a worker.
    pub fn coordinates(&self) -> bool {
        self.board
            .pointer("/task/coordinator")
            .is_some_and(|id| *id == serde_json::json!(self.id))
    }
}

pub(crate) enum Progress {
    Context(String),
    Text(String),
    /// Everything the model returned in one step, before any of its calls run.
    Step(Vec<serde_json::Value>),
    Opening,
    Proposal(dux_protocol::approval::StepRequest, Option<Usage>),
    Completed(Option<Usage>),
    Directive(tasks::Directive, Option<Usage>),
    Failed(&'static str),
    Interrupted,
}

#[cfg(test)]
mod tests {
    use super::{Command, Progress};
    use crate::engine::{Engine, Fault};
    use dux_protocol::{Control, Message, OpenSpace, Prompt};
    use rusqlite::Connection;

    #[test]
    fn late_writes_cannot_replace_the_latest_answer() {
        let mut engine =
            Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
        let space = engine
            .open_space(OpenSpace {
                directory: "/project".into(),
                name: "dev".into(),
            })
            .expect("space");
        let (run, old) = engine
            .prompt(space.id, Prompt::new("test", "Check login"))
            .expect("task admitted");
        let original = old.expect("first job");
        engine
            .progress(run.id, original.attempt, Progress::Text("early".into()))
            .expect("early text");
        engine
            .control(
                space.id,
                run.id,
                Command::Cancel(Control::new(original.attempt)),
            )
            .expect("stop");
        let (_, next) = engine
            .control(
                space.id,
                run.id,
                Command::Resume(Control::new(original.attempt)),
            )
            .expect("replace");
        let next = next.expect("second job");
        for update in [
            Progress::Text("late".into()),
            Progress::Completed(None),
            Progress::Failed("late error"),
        ] {
            assert!(matches!(
                engine.progress(run.id, original.attempt, update),
                Err(Fault::Conflict(_))
            ));
        }
        let archived: String = engine
            .db
            .query_row(
                "SELECT reply FROM past_attempts WHERE id=?1",
                [original.attempt.to_string()],
                |r| r.get(0),
            )
            .expect("prior attempt");
        assert_eq!(
            serde_json::from_str::<Message>(&archived)
                .expect("archived text")
                .text,
            "early"
        );
        engine
            .progress(run.id, next.attempt, Progress::Text("current".into()))
            .expect("current partial");
        let synchronous: i64 = engine
            .db
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .expect("setting");
        assert_eq!(synchronous, 2, "every other write waits for the disk");
        let latest = engine
            .get(Some(run.id))
            .expect("lookup")
            .expect("task exists");
        assert_eq!(latest.chat.expect("reply").answer(), "current");
    }
}
