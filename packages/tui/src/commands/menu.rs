//! The commands the palette lists, with a short description of each.

use opentui::prelude::{Color, Span, Stylize};

/// The palette hint while it lists commands or shows a result.
pub(super) const HELP: &str = "/ commands    Esc back";
const LOCAL: [(&str, &str); 11] = [
    ("/cancel", "Stop the focused reply"),
    ("/resume", "Start a new attempt"),
    ("/skills", "List · /skill NAME to use"),
    ("/model NAME", "Enable chat · off to stop"),
    ("/settings", "Appearance"),
    ("/theme", "Choose theme"),
    ("/spaces", "List spaces"),
    ("/space NAME", "Open or create"),
    ("/scripts", "List · /run REF"),
    ("/calls", "Inspect · /save NAME"),
    ("/runs", "Background · /focus ID"),
];
const COMPACT: [(&str, &str); 2] = [("/settings", "/theme"), ("/space NAME", "/spaces")];
const MENU: [(&str, &str); 5] = [
    ("/connect", "ChatGPT sign-in"),
    ("/status", "Account status"),
    ("/models", "List models"),
    ("/logout", "Sign out"),
    ("/exit", "Quit dux"),
];

/// Lines in the full list.
pub(super) const ROWS: usize = LOCAL.len() + MENU.len();

/// The list, with only the most used local commands when `compact`.
pub(super) fn lines(muted: Color, compact: bool) -> Vec<Span<'static>> {
    let local = if compact {
        COMPACT.as_slice()
    } else {
        LOCAL.as_slice()
    };
    local
        .iter()
        .chain(&MENU)
        .enumerate()
        .flat_map(|(i, (name, description))| {
            let newline = if i == 0 { "" } else { "\n" };
            [format!("{newline}{name:<12}").bold(), description.fg(muted)]
        })
        .collect()
}
