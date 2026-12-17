use opentui::prelude::{
    Align, App, AppOptions, Color, Container, Edge, Justify, Stylize, Text, Widget,
};

fn main() -> opentui::Result<()> {
    let app = App::new(AppOptions::default())?;
    mount(&app);
    app.run()
}

fn mount(app: &App) {
    let theme = app.theme();
    let title = Text::new(
        app,
        vec![
            " D ".bg(Color::hex(0xb45309)).fg(Color::WHITE).bold(),
            concat!("  ", env!("CARGO_PKG_NAME")).bold(),
            concat!("  v", env!("CARGO_PKG_VERSION")).fg(theme.muted),
        ],
    );
    let status = Text::new(app, "").fg(theme.muted);
    let shortcuts = Text::new(
        app,
        vec![
            " p ".bg(theme.highlight_bg).fg(theme.accent).bold(),
            " performance    ".into(),
            " q ".bg(theme.highlight_bg).fg(theme.accent).bold(),
            " quit".into(),
        ],
    );
    app.root()
        .justify(Justify::Center)
        .align_items(Align::Center)
        .gap(1)
        .child(&title)
        .child(&status)
        .child(&shortcuts);

    update_layout(app, &status);
    let resize_status = status.clone();
    app.on_resize(move |cx, _, _| update_layout(cx, &resize_status));
    app.on_key(move |cx, key| {
        if key.matches("p") {
            cx.toggle_debug_overlay();
            update_layout(cx, &status);
        } else if key.matches("q") {
            cx.quit();
        }
    });
}

fn update_layout(app: &App, status: &Text) {
    const MIN_WIDTH: u16 = 42;
    const MIN_HEIGHT: u16 = 18;
    let (width, height) = app.size();
    if app.debug_overlay().is_some() && (width < MIN_WIDTH || height < MIN_HEIGHT) {
        app.set_debug_overlay(None);
        status.set_text(format!("Stats need {MIN_WIDTH} × {MIN_HEIGHT}"));
    } else {
        status.set_text(format!("OpenTUI  ·  {width} × {height}"));
    }
    let overlay_rows = if app.debug_overlay().is_some() { 10 } else { 0 };
    app.root().padding_edge(Edge::Top, overlay_rows);
}

#[cfg(test)]
mod tests {
    use super::mount;
    use opentui::testing::TestApp;

    #[test]
    fn welcome_screen_tracks_terminal_size() {
        let app = TestApp::new(80, 24);
        mount(&app);
        let screen = app.text();
        assert!(screen.contains("dux"));
        assert!(screen.contains("80 × 24"));

        app.resize(32, 8);
        let compact = app.text();
        assert!(compact.contains("32 × 8"));
        assert!(compact.contains("quit"));
    }

    #[test]
    fn performance_overlay_toggles_without_exiting() {
        let app = TestApp::new(42, 18);
        mount(&app);
        app.press("p");
        assert!(app.debug_overlay().is_some());
        assert!(app.text().contains("dux"));
        app.press("p");
        assert!(app.debug_overlay().is_none());
        assert!(!app.is_quitting());
        app.press("q");
        assert!(app.is_quitting());
    }

    #[test]
    fn shrinking_the_window_keeps_shortcuts_visible() {
        let app = TestApp::new(80, 24);
        mount(&app);
        app.press("p");
        app.resize(32, 8);
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Stats need 42 × 18"));
        assert!(app.text().contains("quit"));
    }
}
