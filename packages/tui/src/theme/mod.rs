//! Color schemes, the saved appearance, and the bindings that repaint mounted widgets.

mod builtins;
mod profile;
mod styles;

use opentui::prelude::{App, Color, Theme, ThemeMode};
use serde::{Deserialize, Serialize};

pub(super) use profile::{Preferences, Profile};
pub(super) use styles::Styles;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    #[default]
    System,
    Dark,
    Light,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::System, true) | (Self::Light, false) => Self::Dark,
            (Self::Dark, true) | (Self::System, false) => Self::Light,
            (Self::Light, true) | (Self::Dark, false) => Self::System,
        }
    }

    pub fn resolve(self, app: &App) -> ThemeMode {
        match self {
            Self::System => app.theme_mode().unwrap_or(ThemeMode::Dark),
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Colors {
    pub ui: Theme,
    pub secondary: Color,
}

impl Colors {
    fn new(
        [
            background,
            surface,
            element,
            foreground,
            muted,
            accent,
            secondary,
        ]: [Color; 7],
    ) -> Self {
        let defaults = Theme::for_mode(ThemeMode::from_background(background));
        let ui = Theme {
            background,
            surface,
            foreground,
            muted,
            accent,
            border: element,
            highlight_bg: element,
            highlight_fg: foreground,
            focus: accent,
            selection_fg: background,
            selection_bg: foreground,
            input_bg: surface,
            input_focused_bg: surface,
            cursor: foreground,
            track: surface,
            thumb: muted,
            ..defaults
        };
        Self { ui, secondary }
    }
}

#[derive(Clone)]
pub(super) struct Scheme {
    pub name: String,
    dark: Colors,
    light: Colors,
}

impl Scheme {
    pub fn colors(&self, mode: ThemeMode) -> Colors {
        match mode {
            ThemeMode::Light => self.light,
            ThemeMode::Dark => self.dark,
        }
    }
}
