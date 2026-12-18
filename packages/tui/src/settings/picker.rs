//! The theme picker: a filter query, a cursor over the matching themes, and the page of them on screen.

use super::{item, line};
use crate::theme::Profile;
use opentui::prelude::{App, Container, KeyCode, KeyEvent, Modifiers, Stylize, Text, View, Widget};

/// The most themes on one page.
pub(super) const PAGE: usize = 10;

#[derive(Default)]
pub(super) struct Picker {
    /// Opened with `/theme`, so leaving it closes settings too.
    pub(super) direct: bool,
    pub(super) query: String,
    pub(super) cursor: usize,
}

impl Picker {
    /// Indexes of the schemes whose names contain the query, ignoring ASCII case.
    pub(super) fn matches(&self, profile: &Profile) -> Vec<usize> {
        let query = self.query.to_ascii_lowercase();
        profile
            .schemes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.name.to_ascii_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn filter(&mut self, text: &str) {
        self.query.extend(
            text.chars()
                .filter(|c| c.is_ascii_graphic() || *c == ' ')
                .take(32_usize.saturating_sub(self.query.len())),
        );
        self.cursor = 0;
    }

    /// Moves the cursor to the next or previous match, wrapping at either end.
    pub(super) fn step(&mut self, forward: bool, profile: &Profile) {
        let count = self.matches(profile).len().max(1);
        self.cursor = if forward {
            (self.cursor + 1) % count
        } else {
            (self.cursor + count - 1) % count
        };
    }

    /// Edits the query with Backspace, Ctrl+U or a typed character.
    pub(super) fn edit(&mut self, key: &KeyEvent, profile: &Profile) {
        if key.matches("backspace") {
            self.query.pop();
            self.cursor = 0;
        } else if key.matches("ctrl+u") {
            self.query.clear();
            self.cursor = profile.current();
        } else if let KeyCode::Char(ch) = key.code
            && matches!(key.modifiers, Modifiers::NONE | Modifiers::SHIFT)
        {
            self.filter(&ch.to_string());
        }
    }
}

/// The query line and one page of matching themes with their swatches.
pub(super) struct Results {
    pub(super) search: Text,
    pub(super) list: View,
    pub(super) rows: Vec<(View, Text, Text)>,
}

impl Results {
    pub(super) fn new(app: &App) -> Self {
        let search = line(app).margin_x(1);
        let list = View::new(app);
        let rows = (0..PAGE)
            .map(|_| {
                let label = line(app);
                let swatches = line(app).shrink(0.0);
                let row = item(app).child(&label).child(&swatches);
                list.add(&row);
                (row, label, swatches)
            })
            .collect();
        Self { search, list, rows }
    }

    pub(super) fn visible(&self, visible: bool) {
        self.list.visible(visible);
        self.search.visible(visible);
    }

    pub(super) fn render(
        &self,
        app: &App,
        profile: &Profile,
        picker: &Picker,
        matches: &[usize],
        page: usize,
    ) {
        let t = app.theme();
        let query = if picker.query.is_empty() {
            "Type to filter"
        } else {
            &picker.query
        };
        self.search.set_text(vec![
            "› ".fg(t.accent),
            query.fg(if picker.query.is_empty() {
                t.muted
            } else {
                t.foreground
            }),
        ]);
        let start = picker.cursor / page * page;
        self.list.height(matches.len().clamp(1, page));
        for (offset, (row, label, swatches)) in self.rows.iter().enumerate() {
            let index = start + offset;
            let scheme = matches.get(index).and_then(|i| profile.schemes.get(*i));
            row.visible(offset < page && (scheme.is_some() || offset == 0));
            let Some(scheme) = scheme else {
                row.bg(t.surface);
                label.set_text("No matching themes").fg(t.muted);
                swatches.set_text("");
                continue;
            };
            let active = picker.cursor == index;
            let colors = scheme.colors(profile.prefs.mode.resolve(app));
            let marker = if active { "› " } else { "  " };
            let check = if scheme.name == profile.prefs.theme {
                " ✓"
            } else {
                ""
            };
            row.bg(if active { t.highlight_bg } else { t.surface });
            label
                .set_text(format!("{marker}{}{check}", scheme.name))
                .fg(if active { t.accent } else { t.foreground });
            swatches.set_text(vec![
                "██".fg(colors.ui.background),
                "██".fg(colors.secondary),
                "██".fg(colors.ui.accent),
                "██".fg(colors.ui.foreground),
            ]);
        }
    }
}
