mod context;
pub mod routing;
pub mod sources;

pub use context::{Context, ModelRequest, Skill, Tools};
use std::fmt;

pub const PERSONAL: &str = include_str!("prompt/personal.md");
pub const RESPOND: &str = include_str!("prompt/respond.md");
pub const ANNOUNCE: &str = include_str!("prompt/announce.md");
pub const CODE: &str = include_str!("prompt/code.md");

pub struct CodeCall {
    pub id: String,
    pub source: String,
}

pub trait Agent: Send + Sync {
    fn next(&self, input: Input<'_>) -> Result<Action, Error>;
}

pub enum Input<'a> {
    Prompt(Context<'a>),
    Personal(Context<'a>),
    Respond(Context<'a>),
    Announce(Context<'a>),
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
            Input::Prompt(context) => context::build(context, Tools::Project).map(Action::Generate),
            Input::Personal(context) => {
                context::build(context, Tools::Personal).map(Action::Generate)
            }
            Input::Respond(context) => {
                context::build(context, Tools::Respond).map(Action::Generate)
            }
            Input::Announce(context) => context::build(context, Tools::None).map(Action::Generate),
            Input::Code(call) => Ok(Action::ExecuteCode(call)),
            Input::Executed(request) => Ok(Action::Generate(request)),
            Input::Generated(text) if text.trim().is_empty() => {
                Err(Error("The model returned no text."))
            }
            Input::Generated(_) => Ok(Action::Finish),
        }
    }
}
pub const ORCHESTRATION: &str = include_str!("prompt/orchestration.md");
