mod context;

pub use context::{Context, ModelRequest, Skill};
use std::fmt;

pub trait Agent: Send + Sync {
    fn next(&self, input: Input<'_>) -> Result<Action, Error>;
}

pub enum Input<'a> {
    Prompt(Context<'a>),
    Generated(&'a str),
}

pub enum Action {
    Generate(ModelRequest),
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
            Input::Prompt(context) => context::build(context).map(Action::Generate),
            Input::Generated(text) if text.trim().is_empty() => {
                Err(Error("The model returned no text."))
            }
            Input::Generated(_) => Ok(Action::Finish),
        }
    }
}
