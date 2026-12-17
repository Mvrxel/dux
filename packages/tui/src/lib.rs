mod logo;

use dux_client::Client;
use dux_protocol::{Run, RunId, Status};
use opentui::prelude::{
    App, AppOptions, Color, Container, Edge, ScrollBox, Stylize, Text, View, Widget, WrapMode,
};
use std::{cell::Cell, path::PathBuf, rc::Rc, thread, time::Duration};

enum Update {
    Snapshot(Option<Run>),
    Offline,
}

pub fn watch(mut client: Client, home: PathBuf, id: Option<RunId>) -> opentui::Result<()> {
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
    app.run()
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
    let welcome = Welcome {
        large: Text::new(app, logo::LARGE.spans()).wrap(WrapMode::None),
        small: Text::new(app, logo::SMALL.spans()).wrap(WrapMode::None),
        idle: Rc::new(Cell::new(true)),
    };
    let heading = Text::new(app, "").fg(theme.accent);
    let history = Text::new(app, "");
    let draft = Text::new(app, "").fg(theme.muted);
    let hint = Text::new(app, "").fg(theme.accent);
    let body = ScrollBox::new(app).grow(1.0).min_height(0).child(
        &View::new(app)
            .gap(1)
            .child(&welcome.large)
            .child(&welcome.small)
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
    let message_welcome = welcome.clone();
    app.on_message(move |cx, message: &Update| {
        let Update::Snapshot(snapshot) = message else {
            connection.set_text("Reconnecting");
            return;
        };
        connection.set_text("Live");
        message_welcome.idle.set(snapshot.is_none());
        message_welcome.fit(cx);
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

    update_layout(app, &status, &welcome);
    let resize_status = status.clone();
    let resize_welcome = welcome.clone();
    app.on_resize(move |cx, _, _| update_layout(cx, &resize_status, &resize_welcome));
    app.on_key(move |cx, key| {
        if key.matches("p") {
            cx.toggle_debug_overlay();
            update_layout(cx, &status, &welcome);
        } else if key.matches("q") {
            cx.quit();
        } else if key.matches("up") {
            body.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            body.scroll_by(0.0, 1.0);
        }
    });
}

/// The logo shown while no run is on screen, in the largest size the terminal has room for.
#[derive(Clone)]
struct Welcome {
    large: Text,
    small: Text,
    idle: Rc<Cell<bool>>,
}

impl Welcome {
    /// Rows the header, welcome text, shortcuts and gaps need around the logo.
    const CHROME_ROWS: u16 = 14;
    /// Columns taken by the root padding.
    const CHROME_COLUMNS: u16 = 4;

    fn fit(&self, app: &App) {
        let (width, height) = app.size();
        let overlay = if app.debug_overlay().is_some() {
            OVERLAY_ROWS
        } else {
            0
        };
        let columns = width.saturating_sub(Self::CHROME_COLUMNS);
        let rows = height
            .saturating_sub(Self::CHROME_ROWS)
            .saturating_sub(overlay);
        let fits =
            |logo: &logo::Logo| self.idle.get() && columns >= logo.columns && rows >= logo.rows;
        let large = fits(&logo::LARGE);
        self.large.visible(large);
        self.small.visible(!large && fits(&logo::SMALL));
    }
}

const OVERLAY_ROWS: u16 = 12;

fn update_layout(app: &App, status: &Text, welcome: &Welcome) {
    const MIN_WIDTH: u16 = 42;
    const MIN_HEIGHT: u16 = 18;
    let (width, height) = app.size();
    if app.debug_overlay().is_some() && (width < MIN_WIDTH || height < MIN_HEIGHT) {
        app.set_debug_overlay(None);
        status.set_text(format!("Stats need {MIN_WIDTH} × {MIN_HEIGHT}"));
    } else {
        status.set_text(format!("{width} × {height}"));
    }
    let overlay_rows = if app.debug_overlay().is_some() {
        OVERLAY_ROWS
    } else {
        0
    };
    app.root().padding_edge(Edge::Top, overlay_rows);
    welcome.fit(app);
}

#[cfg(test)]
mod tests {
    use super::{Update, mount};
    use dux_protocol::{Run, RunId, Status};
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
    fn welcome_logo_fits_the_terminal_and_leaves_when_a_run_arrives() {
        const LARGE_ROW: &str = "▄▟████████████▙▄   ▐████▘";
        const SMALL_ROW: &str = "▗███▀▀▀█▙▐█▌";
        let app = TestApp::new(80, 40);
        mount(&app);
        assert!(app.text().contains(LARGE_ROW), "{}", app.text());

        app.resize(80, 24);
        let screen = app.text();
        assert!(screen.contains(SMALL_ROW), "{screen}");
        assert!(!screen.contains(LARGE_ROW), "{screen}");

        app.resize(32, 8);
        assert!(!app.text().contains(SMALL_ROW), "{}", app.text());
        assert!(app.text().contains("quit"));

        app.resize(80, 24);
        app.proxy()
            .send(Update::Snapshot(Some(Run {
                id: RunId(3),
                task: "Ship".into(),
                history: vec!["Task accepted".into()],
                workflow: "solo".into(),
                status: Status::Approved,
                draft: "# Ship".into(),
            })))
            .expect("the UI should accept a message");
        let screen = app.text();
        assert!(!screen.contains(SMALL_ROW), "{screen}");
        assert!(screen.contains("dux export 3"));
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
