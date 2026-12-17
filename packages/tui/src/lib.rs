mod dev_tools;

use dux_client::Client;
use dux_protocol::{Run, RunId, Status};
use opentui::prelude::{App, AppOptions, Color, Container, ScrollBox, Stylize, Text, View, Widget};
use std::{path::PathBuf, thread, time::Duration};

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
    let workflow = View::new(app)
        .padding_x(2)
        .gap(1)
        .grow(1.0)
        .min_height(0)
        .min_width(0)
        .child(&header)
        .child(&body);
    dev_tools::mount(app, &workflow, status);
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

    app.on_key(move |cx, key| {
        if key.matches("q") {
            cx.quit();
        } else if key.matches("up") {
            body.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            body.scroll_by(0.0, 1.0);
        }
    });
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
    fn control_and_command_d_toggle_dev_tools_without_exiting() {
        let app = TestApp::new(80, 24);
        mount(&app);
        let screen = app.text();
        assert!(screen.contains("Ctrl+D / Cmd+D"));
        for key in ["p", "d"] {
            app.press(key);
            assert_eq!(app.text(), screen);
            assert!(app.debug_overlay().is_none());
        }

        app.feed(b"\x04");
        let open = app.text();
        assert!(open.contains("Dev Tools"));
        assert!(open.contains("Performance"));
        assert!(open.contains("FPS:"));
        assert!(open.contains("dux"));
        app.feed(b"\x1b[100;5:2u\x1b[100;5:3u");
        assert!(app.debug_overlay().is_some());
        app.feed(b"\x1b[100;9u");
        assert!(app.debug_overlay().is_none());
        assert_eq!(app.text(), screen);
        assert!(!app.is_quitting());

        app.press("cmd+d");
        assert!(app.debug_overlay().is_some());
        app.press("q");
        assert!(app.is_quitting());
    }

    #[test]
    fn resizing_docks_tools_above_the_run_then_closes_them_if_they_no_longer_fit() {
        let app = TestApp::new(80, 24);
        mount(&app);
        app.press("ctrl+d");
        let wide = app.render();
        assert!(wide.row(0).contains("dux"));
        assert!(wide.row(0).contains("Dev Tools"));

        app.resize(42, 18);
        let compact = app.render();
        assert!(compact.row(0).contains("Dev Tools"));
        assert!(compact.row(12).contains("dux"));
        assert!(compact.row(17).contains("quit"));
        assert!(app.debug_overlay().is_some());

        app.resize(42, 17);
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Need 42 × 18"));
        app.resize(32, 24);
        app.press("ctrl+d");
        let small = app.text();
        assert!(!small.contains("Performance"));
        assert!(small.contains("Need 42 × 18"));
        assert!(small.contains("quit"));
        app.resize(80, 24);
        assert!(app.text().contains("80 × 24"));
        assert!(app.debug_overlay().is_none());
    }

    #[test]
    fn activity_follows_updates_even_while_closed_and_preserves_the_workflow() {
        let app = TestApp::new(80, 24);
        mount(&app);
        let send = |update| {
            app.proxy()
                .send(update)
                .expect("the UI should accept an update")
        };
        send(Update::Snapshot(None));
        app.press("ctrl+d");
        app.press("right");
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Live · No runs"));
        app.advance(std::time::Duration::from_secs(2));
        send(Update::Offline);
        assert!(app.text().contains("2.00s   Reconnecting"));
        app.press("esc");
        assert!(!app.text().contains("Latest updates"));
        assert!(!app.is_quitting());

        send(Update::Snapshot(Some(Run {
            id: RunId(7),
            task: "Keep progress".into(),
            history: vec!["Task accepted".into()],
            workflow: "solo".into(),
            status: Status::Drafted,
            draft: "# Keep progress".into(),
        })));
        app.press("ctrl+d");
        let screen = app.text();
        assert!(screen.contains("#7  Drafted"));
        assert!(screen.contains("Reconnecting"));
        assert!(screen.contains("Task accepted"));
        app.press("left");
        assert!(app.debug_overlay().is_some());
        assert!(!app.text().contains("Reconnecting"));
        app.press("ctrl+d");
        assert!(!app.text().contains("Performance"));
        assert!(app.text().contains("Keep progress"));
    }

    #[test]
    fn activity_keeps_only_the_nine_latest_updates_newest_first() {
        let app = TestApp::new(42, 18);
        mount(&app);
        app.press("ctrl+d");
        app.press("right");
        for _ in 0..10 {
            app.proxy()
                .send(Update::Snapshot(None))
                .expect("the UI should accept a snapshot");
            app.advance(std::time::Duration::from_secs(1));
        }
        let screen = app.text();
        assert_eq!(screen.matches("Live · No runs").count(), 9, "{screen}");
        assert!(!screen.contains("0.00s"));
        assert!(
            screen.find("9.00s").expect("latest update")
                < screen.find("1.00s").expect("oldest retained update")
        );
        assert!(screen.contains("dux"));
    }
}
