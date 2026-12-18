use opentui::prelude::{App, Content, Input, Text, Theme};
use std::cell::RefCell;

// OpenTUI applies a new app theme to future widgets. Repaint the mounted ones
// in place so changing colors preserves focus, scroll position and draft text.
type Recolor = Box<dyn Fn(Theme)>;

#[derive(Default)]
pub(crate) struct Styles {
    bindings: RefCell<Vec<Recolor>>,
}

impl Styles {
    pub fn bind<W: Clone + 'static>(&self, widget: &W, paint: impl Fn(&W, Theme) + 'static) {
        let target = widget.clone();
        self.bindings
            .borrow_mut()
            .push(Box::new(move |theme| paint(&target, theme)));
    }

    pub fn apply(&self, app: &App, theme: Theme) {
        app.set_theme(theme);
        for paint in self.bindings.borrow().iter() {
            paint(theme);
        }
    }

    pub fn text(&self, app: &App, content: impl Into<Content>) -> Text {
        let text = Text::new(app, content);
        self.bind(&text, |text, t| {
            text.fg(t.foreground);
        });
        text
    }

    pub fn muted(&self, app: &App, content: impl Into<Content>) -> Text {
        let text = Text::new(app, content);
        self.bind(&text, |text, t| {
            text.fg(t.muted);
        });
        text
    }

    pub fn input(&self, app: &App) -> Input {
        let input = Input::new(app);
        self.bind(&input, |input, t| {
            input
                .colors(t.foreground, t.surface)
                .focused_colors(t.foreground, t.surface)
                .placeholder_color(t.muted)
                .cursor_color(t.foreground);
        });
        input
    }
}
