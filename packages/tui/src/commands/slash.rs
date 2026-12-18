//! One parser for the slash commands typed into the palette or pasted into the composer.

use super::{code, worker::Command};
use dux_protocol::RunId;

/// A command line, read after trimming.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Slash<'a> {
    /// `/settings`, or `/theme` to open the theme picker directly.
    Settings {
        theme: bool,
    },
    Exit,
    /// Stops the model response on screen.
    Cancel,
    /// Starts a new attempt at the model response on screen.
    Resume,
    /// `/skill NAME` for the next message, or `None` for `/skill off`.
    Skill(Option<&'a str>),
    /// `/model NAME` to chat with a model, or `/model off` for local tasks.
    Model(&'a str),
    /// `/spaces`, or `/space` without a name.
    Spaces,
    /// `/space NAME` opens or creates a space.
    Space(&'a str),
    /// `/focus ID` shows a run.
    Focus(RunId),
    Skills,
    /// A Code Mode command, sent to the server as typed.
    Code(&'a str),
    Account(Account),
    /// A known command with arguments it cannot use, and how to use it.
    Usage(&'static str),
}

/// Commands that sign in to or ask about the ChatGPT account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Account {
    Connect,
    Status,
    Models,
    Logout,
}

impl Account {
    /// The worker command, and what the palette shows while it runs.
    pub(super) const fn job(self) -> (Command, &'static str) {
        match self {
            Self::Connect => (Command::Login, "Starting sign-in…"),
            Self::Status => (Command::Status, "Checking connection…"),
            Self::Models => (Command::Models, "Loading models…"),
            Self::Logout => (Command::Logout, "Signing out…"),
        }
    }
}

impl<'a> Slash<'a> {
    /// Reads a trimmed line, or returns `None` when it is not a command.
    pub(super) fn parse(line: &'a str) -> Option<Self> {
        let command = match line {
            "/settings" => Self::Settings { theme: false },
            "/theme" => Self::Settings { theme: true },
            "/exit" => Self::Exit,
            "/cancel" => Self::Cancel,
            "/resume" => Self::Resume,
            "/space" | "/spaces" => Self::Spaces,
            "/skills" => Self::Skills,
            "/connect" => Self::Account(Account::Connect),
            "/status" => Self::Account(Account::Status),
            "/models" => Self::Account(Account::Models),
            "/logout" => Self::Account(Account::Logout),
            _ if code::accepts(line) => Self::Code(line),
            _ => {
                let (name, argument) = line.split_once(' ')?;
                match name {
                    "/skill" => Self::Skill((argument != "off").then(|| argument.trim())),
                    "/model" => {
                        let model = argument.trim();
                        if model.is_empty() || model.contains(char::is_whitespace) {
                            Self::Usage("Use /model NAME or /model off")
                        } else {
                            Self::Model(model)
                        }
                    }
                    "/space" => Self::Space(argument.trim()),
                    "/focus" => argument
                        .parse()
                        .map_or(Self::Usage("Use /focus ID"), |id| Self::Focus(RunId(id))),
                    _ => return None,
                }
            }
        };
        Some(command)
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, Slash};
    use dux_protocol::RunId;

    #[test]
    fn commands_carry_their_arguments_and_bad_arguments_explain_the_usage() {
        for (line, command) in [
            ("/theme", Slash::Settings { theme: true }),
            ("/skill off", Slash::Skill(None)),
            ("/skill  verify-dux", Slash::Skill(Some("verify-dux"))),
            ("/model example", Slash::Model("example")),
            ("/model off", Slash::Model("off")),
            (
                "/model two words",
                Slash::Usage("Use /model NAME or /model off"),
            ),
            ("/space", Slash::Spaces),
            ("/space  qa", Slash::Space("qa")),
            ("/focus 12", Slash::Focus(RunId(12))),
            ("/focus twelve", Slash::Usage("Use /focus ID")),
            (
                "/run hello {\"a\": 1}",
                Slash::Code("/run hello {\"a\": 1}"),
            ),
            ("/scripts", Slash::Code("/scripts")),
            ("/logout", Slash::Account(Account::Logout)),
        ] {
            assert_eq!(Slash::parse(line), Some(command), "{line}");
        }
    }

    #[test]
    fn other_text_is_not_a_command() {
        for line in [
            "",
            "Fix the bug",
            "see /exit",
            "/exits",
            "/skill",
            "/focus",
            "/unknown x",
        ] {
            assert_eq!(Slash::parse(line), None, "{line}");
        }
    }
}
