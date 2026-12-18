//! Settings and themes, and what they keep of the chat while open.

use super::{Command, Update, chat, find, run, show, snapshot, started};
use dux_protocol::{RunId, Status};
use opentui::testing::TestApp;
use std::sync::{Arc, mpsc};
use uuid::Uuid;

#[test]
fn settings_cover_the_chat_and_preserve_the_draft_while_runs_change() {
    let (app, sent) = chat(8);
    show(&app, snapshot(None));
    let home = app.text();
    assert!(!home.contains("Live") && !home.contains("Ctrl+C"), "{home}");
    app.type_text("Check");
    app.press("f2");
    let settings = app.text();
    for detail in [
        "solo workflow",
        "80 × 30",
        "Sunset",
        "Ctrl+C",
        "F12",
        env!("CARGO_PKG_VERSION"),
    ] {
        assert!(settings.contains(detail), "{settings}");
    }
    app.press("enter");
    app.press("down");
    app.press("enter");
    assert!(app.text().contains("Aurora"));
    app.press("down");
    app.press("down");
    app.press("enter");
    assert!(app.text().contains("Logo"));
    app.paste("/exit");
    app.type_text("/exit");
    app.press("f12");
    app.press("ctrl+o");
    show(&app, run(8, Status::Drafted));
    assert!(app.text().contains("Aurora"));
    assert!(!app.is_quitting() && app.debug_overlay().is_none());
    assert!(sent.try_recv().is_err());
    app.press("esc");
    let chat = app.text();
    assert!(chat.contains("#8") && !chat.contains("☐ Save"), "{chat}");
    app.type_text(" files");
    app.press("enter");
    assert_eq!(
        started(&sent).expect("composer focus must return").task,
        "Check files"
    );
}

#[test]
fn clicking_preferences_updates_the_home_screen_and_the_example_only_fills_a_blank_input() {
    let (app, sent) = chat(8);
    app.resize(110, 25);
    show(&app, snapshot(None));
    let click = |label| {
        let (x, y) = find(&app, label);
        app.click(x, y);
    };
    let arrow = find(&app, "↑").0;
    assert!(app.text().contains('✦'));
    click("Settings");
    click("Sunset");
    click("Twilight");
    assert!(app.text().contains("Twilight"));
    click("Home art");
    click("Chat width");
    let settings = app.text();
    assert!(
        settings.contains("Logo") && settings.contains("Full"),
        "{settings}"
    );
    click("Esc");
    assert!(!app.text().contains('✦'));
    assert!(find(&app, "↑").0 > arrow);
    click("Try");
    app.type_text(" twice");
    assert!(sent.try_recv().is_err());
    app.press("enter");
    assert_eq!(
        started(&sent).expect("send the edited example").task,
        format!("{} twice", super::EXAMPLE)
    );
    app.type_text("Draft");
    click(super::EXAMPLE);
    app.press("enter");
    assert_eq!(started(&sent).expect("keep the draft").task, "Draft");
}

#[test]
fn compact_settings_keep_the_controls_and_block_clicks_on_the_chat() {
    let (app, sent) = chat(8);
    show(
        &app,
        run(
            7,
            Status::AwaitingApproval {
                approval: Uuid::new_v4(),
            },
        ),
    );
    let (x, y) = find(&app, "Approve  y");
    app.press("f2");
    assert!(app.text().contains("Theme"));
    app.click(x, y);
    assert!(sent.try_recv().is_err());
    assert!(!app.text().contains("Theme"));
    app.press("f2");
    for (cols, lines) in [(42, 17), (32, 8), (80, 24)] {
        app.resize(cols, lines);
        let screen = app.text();
        for label in ["Theme", "Landscape", "Chat width", "Esc"] {
            assert!(screen.contains(label), "{screen}");
        }
    }
    assert!(app.text().contains("80 × 24"));
    app.press("f2");
    assert!(app.text().contains("Approve it?"));
}

#[test]
fn preview_is_reversible_and_only_a_confirmed_theme_survives_restart() {
    let home = tempfile::tempdir().expect("isolated preferences");
    let launch = || {
        let app = TestApp::new(80, 30);
        let (commands, sent) = mpsc::sync_channel(8);
        super::mount_with_profile(
            &app,
            commands,
            "solo".into(),
            1,
            super::Profile::load(home.path()),
            None,
        );
        show(&app, snapshot(None));
        (app, sent)
    };
    let (app, sent) = launch();
    let initial = app.theme();
    app.paste("/theme");
    app.press("enter");
    app.press("down");
    assert_ne!(app.theme(), initial);
    assert!(app.text().contains("Sunset ✓"));
    app.press("esc");
    assert_eq!(app.theme(), initial);
    assert!(!home.path().join("terminal.json").exists());
    app.type_text("/theme");
    app.press("enter");
    app.type_text("zz");
    app.press("enter");
    assert!(app.text().contains("No matching themes"));
    app.press("ctrl+u");
    app.paste("nOR");
    assert!(app.text().contains("› Nord"), "{}", app.text());
    let preview = app.theme();
    assert_ne!(preview, initial);
    app.press("enter");
    assert!(!app.text().contains("Choose theme"));
    assert_eq!(app.theme(), preview);
    assert!(sent.try_recv().is_err());
    app.press("f2");
    app.press("down");
    app.press("left");
    app.press("down");
    app.press("enter");
    app.press("down");
    app.press("enter");
    app.press("esc");
    let saved = app.theme();
    assert_ne!(saved, preview);
    drop(app);
    let (app, _sent) = launch();
    assert_eq!(app.theme(), saved);
    app.press("f2");
    let settings = app.text();
    for label in ["Nord", "Light", "Logo", "Full"] {
        assert!(settings.contains(label), "{settings}");
    }
}

#[test]
fn system_switches_the_active_chat_in_place_and_an_explicit_mode_stays_fixed() {
    use opentui::prelude::{Event, ThemeMode};
    let (app, sent) = chat(8);
    show(
        &app,
        run(
            1,
            Status::AwaitingApproval {
                approval: Uuid::new_v4(),
            },
        ),
    );
    assert!(app.text().contains("handoff.md"));
    app.press("ctrl+o");
    app.type_text("Still editing");
    app.advance(std::time::Duration::from_secs(1));
    let dark = app.theme();
    app.event(Event::ThemeMode(ThemeMode::Light));
    let light = app.theme();
    assert_ne!(dark.background, light.background);
    for (label, foreground, background) in [
        ("Still editing", light.foreground, light.surface),
        ("Keep progress", light.foreground, light.highlight_bg),
        ("Approve  y", light.background, light.foreground),
        ("Save", light.foreground, light.surface),
    ] {
        let (x, y) = find(&app, label);
        let screen = app.render();
        let cell = screen
            .cell(x.into(), y.into())
            .expect("sample text on screen");
        assert_eq!((cell.fg, cell.bg), (foreground, background), "{label}");
    }
    app.press("f2");
    app.press("down");
    app.press("right");
    app.press("esc");
    assert_eq!(app.theme(), dark);
    app.event(Event::ThemeMode(ThemeMode::Dark));
    app.event(Event::ThemeMode(ThemeMode::Light));
    assert_eq!(app.theme(), dark);
    assert!(app.text().contains("☐ Save"));
    app.press("enter");
    assert_eq!(
        started(&sent).expect("draft remains editable").task,
        "Still editing"
    );
}

#[test]
fn the_compact_picker_pages_wrap_and_click_the_theme_shown() {
    let (app, sent) = chat(8);
    app.resize(32, 8);
    app.press("f2");
    app.press("enter");
    app.press("up");
    assert!(app.text().contains("› Tokyo Night"), "{}", app.text());
    let (x, y) = find(&app, "Tokyo Night");
    app.click(x, y);
    assert!(app.text().contains("Tokyo Night  ›"));
    app.press("enter");
    app.press("down");
    assert!(app.text().contains("› Sunset"));
    app.press("esc");
    assert!(app.text().contains("Tokyo Night  ›"));
    assert!(sent.try_recv().is_err());
}

#[test]
fn changing_the_theme_keeps_activity_and_the_steering_target_in_the_selected_space() {
    let (app, sent) = chat(8);
    app.resize(110, 30);
    let mut page = match run(3, Status::Drafted) {
        Update::Snapshot(page, _) => Some(page),
        _ => None,
    }
    .expect("a run has a snapshot");
    let space = Arc::get_mut(&mut page).expect("fixture has a single owner");
    space.space.id = 7;
    space.space.name = "qa".into();
    space
        .entries
        .last_mut()
        .expect("task in qa")
        .activity
        .push(dux_protocol::Activity {
            id: 1,
            at: "2026-01-10T12:15:00Z".into(),
            kind: dux_protocol::ActivityKind::Drafted,
            actor: "Author".into(),
            text: "Draft ready".into(),
        });
    show(&app, Update::Snapshot(page, true));
    assert!(app.text().contains("qa"));
    app.press("ctrl+t");
    app.press("ctrl+r");
    app.type_text("Keep Safari");
    let original = app.theme();
    app.press("f2");
    app.press("enter");
    app.type_text("nord");
    app.press("enter");
    app.press("esc");
    assert_ne!(app.theme(), original);
    let (x, y) = find(&app, "Author");
    let frame = app.render();
    let actor = frame
        .cell(x.into(), y.into())
        .expect("actor on the activity panel");
    assert_eq!(
        (actor.fg, actor.bg),
        (app.theme().accent, app.theme().surface)
    );
    assert!(app.text().contains("Steering #3"));
    app.press("enter");
    assert!(
        matches!(sent.try_recv(), Ok(Command::Steer {space:7,id: RunId(3),input}) if input.text=="Keep Safari")
    );
}
