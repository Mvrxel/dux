use crate::{
    Result,
    client::Client,
    protocol::{Run, RunId, Status},
};
use opentui::prelude::{
    App, AppOptions, Color, Container, Edge, ScrollBox, Stylize, Text, View, Widget,
};
use std::{path::PathBuf, thread, time::Duration};

enum Update {
    Snapshot(Option<Run>),
    Offline,
}

pub fn watch(mut client: Client, home: PathBuf, id: Option<RunId>) -> Result<()> {
    let app = App::new(AppOptions::default())?;
    mount(&app);
    let proxy = app.proxy();
    thread::spawn(move || {
        loop {
            let result = client.follow(id, |run| Ok(proxy.send(Update::Snapshot(run))?));
            if result.is_err() && proxy.send(Update::Offline).is_err() {
                return;
            }
            loop {
                thread::sleep(Duration::from_secs(1));
                if let Ok(next) = Client::discover(&home) {
                    client = next;
                    break;
                }
            }
        }
    });
    app.run()?;
    Ok(())
}

fn mount(app: &App) {
    let theme = app.theme();
    let title = Text::new(
        app,
        vec![
            " D ".bg(Color::hex(0xb45309)).fg(Color::WHITE).bold(),
            "  dux".bold(),
        ],
    );
    let status = Text::new(app, "").fg(theme.muted).shrink(0.0);
    let connection = Text::new(app, "Connecting")
        .fg(theme.accent)
        .grow(1.0)
        .min_width(0)
        .height(1);
    let header = View::new(app)
        .row()
        .gap(1)
        .child(&title.shrink(0.0))
        .child(&connection)
        .child(&status);
    let heading = Text::new(app, "").fg(theme.accent);
    let history = Text::new(app, "");
    let draft = Text::new(app, "").fg(theme.muted);
    let hint = Text::new(app, "").fg(theme.accent);
    let body = ScrollBox::new(app).grow(1.0).min_height(0).child(
        &View::new(app)
            .gap(1)
            .child(&heading)
            .child(&history)
            .child(&draft)
            .child(&hint),
    );
    let shortcuts = Text::new(
        app,
        vec![
            " p ".bg(theme.highlight_bg).fg(theme.accent).bold(),
            " stats ".into(),
            " ↑↓ ".bg(theme.highlight_bg).fg(theme.accent).bold(),
            " scroll ".into(),
            " q ".bg(theme.highlight_bg).fg(theme.accent).bold(),
            " quit".into(),
        ],
    );
    app.root()
        .padding_x(2)
        .gap(1)
        .child(&header)
        .child(&body)
        .child(&shortcuts);
    app.on_message(move |_, message: &Update| {
        let Update::Snapshot(snapshot) = message else {
            connection.set_text("Reconnecting");
            return;
        };
        connection.set_text("Live");
        let Some(run) = snapshot else {
            heading.set_text("Local workflows");
            history
                .set_text("Start a task in another terminal.\nThis view follows the latest run.");
            draft.set_text("dux start \"Ship a fix; Reproduce the bug\"");
            hint.set_text("");
            return;
        };
        heading.set_text(format!(
            "#{}   {}   ·   {}",
            run.id,
            run.workflow,
            run.status.label()
        ));
        let mut timeline = run.task.clone();
        timeline.push('\n');
        for (i, event) in run.history.iter().enumerate() {
            timeline.push_str(&format!("\n  {:02}   {event}", i + 1));
        }
        history.set_text(timeline);
        draft.set_text(run.draft.as_str());
        hint.set_text(match run.status {
            Status::AwaitingApproval { .. } => {
                format!("dux approve {}    or    dux reject {}", run.id, run.id)
            }
            Status::Approved => format!("dux export {}", run.id),
            Status::Rejected => "Export disabled".into(),
            _ => "Working…".into(),
        });
    });

    update_layout(app, &status);
    let resize_status = status.clone();
    app.on_resize(move |cx, _, _| update_layout(cx, &resize_status));
    app.on_key(move |cx, key| {
        if key.matches("p") {
            cx.toggle_debug_overlay();
            update_layout(cx, &status);
        } else if key.matches("q") {
            cx.quit();
        } else if key.matches("up") {
            body.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            body.scroll_by(0.0, 1.0);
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
        status.set_text(format!("{width} × {height}"));
    }
    let overlay_rows = if app.debug_overlay().is_some() { 12 } else { 0 };
    app.root().padding_edge(Edge::Top, overlay_rows);
}

#[cfg(test)]
mod tests {
    use super::{Update, mount};
    use crate::protocol::{Run, RunId, Status};
    use opentui::testing::TestApp;
    use uuid::Uuid;

    #[test]
    fn snapshots_replace_stale_guidance_and_preserve_history_across_disconnects() {
        let app = TestApp::new(80, 24);
        mount(&app);
        let send = |update| {
            app.proxy()
                .send(update)
                .expect("the UI should accept a message")
        };
        send(Update::Snapshot(None));
        assert!(app.text().contains("dux start"));
        let run = |status| Run {
            id: RunId(7),
            task: "Keep progress".into(),
            history: vec!["Task accepted".into(), "Draft ready for approval".into()],
            workflow: "solo".into(),
            status,
            draft: "# Keep progress".into(),
        };
        send(Update::Snapshot(Some(run(Status::AwaitingApproval {
            approval: Uuid::new_v4(),
        }))));
        assert!(app.text().contains("dux approve 7"));
        send(Update::Offline);
        assert!(app.text().contains("Reconnecting"));
        assert!(app.text().contains("Task accepted"));
        send(Update::Snapshot(Some(run(Status::Approved))));
        let screen = app.text();
        assert!(screen.contains("dux export 7"));
        assert!(!screen.contains("dux approve"));
        assert!(!screen.contains("Reconnecting"));
    }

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
        assert!(app.text().contains("dux"), "{}", app.text());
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
        assert!(app.text().contains("Stats need 42 × 18"), "{}", app.text());
        assert!(app.text().contains("quit"));
    }
}
