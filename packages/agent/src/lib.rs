mod context;
pub mod review;
pub mod routing;
pub mod sources;
pub mod transcript;

pub use context::{Context, ModelRequest, Skill, Tools};
use std::fmt;

pub const PROPOSALS: &str = include_str!("prompt/proposals.md");
pub const RESPONDER: &str = include_str!("prompt/responder.md");
pub const READ: &str = include_str!("prompt/read.md");
pub const AUTOMATIONS: &str = include_str!("prompt/automations.md");
pub const CODE: &str = concat!(
    include_str!("prompt/files.md"),
    include_str!("prompt/code.md")
);

pub struct CodeCall {
    pub id: String,
    pub source: String,
}

pub trait Agent: Send + Sync {
    fn next(&self, input: Input<'_>) -> Result<Action, Error>;
}

pub enum Input<'a> {
    /// Private work: a coordinator, a worker or a helper of a script.
    Work(Context<'a>),
    /// The agent that talks to the user.
    Respond(Context<'a>),
    Generated(&'a str),
    Code(CodeCall),
    Executed(ModelRequest),
}

pub enum Action {
    Generate(ModelRequest),
    ExecuteCode(CodeCall),
    Finish,
}

#[derive(Debug)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}

pub struct Dux;

impl Agent for Dux {
    fn next(&self, input: Input<'_>) -> Result<Action, Error> {
        match input {
            Input::Work(context) => context::build(context, Tools::Work).map(Action::Generate),
            Input::Respond(context) => {
                context::build(context, Tools::Respond).map(Action::Generate)
            }
            Input::Code(call) => Ok(Action::ExecuteCode(call)),
            Input::Executed(request) => Ok(Action::Generate(request)),
            Input::Generated(text) if text.trim().is_empty() => {
                Err(Error("The model returned no text."))
            }
            Input::Generated(_) => Ok(Action::Finish),
        }
    }
}

/// Characters that reorder the text around them, which could disguise an operation.
pub fn directional(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Tells the model where its file operations act. A responder can only read there.
pub fn folder(directory: Option<&std::path::Path>, reads: bool) -> String {
    directory.map_or_else(
        || "\n\nNo folder is selected, so you have no files or shell here. If a request needs them, ask the user to choose a folder for this Space.".into(),
        |path| {
            let access = if reads {
                "You can read files there"
            } else {
                "File and shell operations act there"
            };
            format!(
                "\n\nThis Space works in the folder {}. {access}.",
                path.display()
            )
        },
    )
}

pub const COORDINATOR: &str = include_str!("prompt/coordinator.md");
pub const WORKER: &str = include_str!("prompt/worker.md");
