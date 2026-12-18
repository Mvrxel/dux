//! The F12 dev tools and their activity log.

use super::{Update, chat, mount, run, show, snapshot};
use dux_protocol::Status;
use opentui::testing::TestApp;
use std::sync::mpsc;

#[test]
fn f12_toggles_dev_tools_and_typing_leaves_them_closed() {
    let (app, _sent) = chat(8);
    let screen = app.text();
    assert!(!screen.contains("F12"), "{screen}");
    app.type_text("pd");
    assert!(app.debug_overlay().is_none());
    assert!(!app.text().contains("Dev Tools"));
    for _ in 0..2 {
        app.press("backspace");
    }
    assert_eq!(app.text(), screen);
    for old in ["ctrl+d", "cmd+d"] {
        app.press(old);
        assert!(
            app.debug_overlay().is_none(),
            "{old} must not open dev tools"
        );
    }

    app.feed(b"\x1b[24~");
    let open = app.text();
    assert!(open.contains("Dev Tools"));
    assert!(open.contains("Performance"));
    assert!(open.contains("FPS:"));
    assert!(open.contains("dux"));
    app.feed(b"\x1b[24;1:2~\x1b[24;1:3~");
    assert!(app.debug_overlay().is_some());
    app.feed(b"\x1b[24;1:1~");
    assert!(app.debug_overlay().is_none());
    assert_eq!(app.text(), screen);

    app.press("f12");
    assert!(app.debug_overlay().is_some());
    assert!(!app.is_quitting());
}

#[test]
fn resizing_docks_tools_above_the_chat_then_closes_them_if_they_no_longer_fit() {
    let app = TestApp::new(80, 24);
    let (commands, _sent) = mpsc::sync_channel(8);
    mount(&app, commands, "solo".into(), 1);
    app.press("f12");
    let wide = app.render();
    assert!(wide.row(1).contains("dux"), "{}", app.text());
    assert!(wide.row(0).contains("Dev Tools"));

    app.resize(42, 18);
    let compact = app.render();
    assert!(compact.row(0).contains("Dev Tools"));
    assert!(compact.row(12).contains("dux"), "{}", app.text());
    assert!(compact.row(12).contains("Settings"));
    assert!(app.debug_overlay().is_some());

    app.resize(42, 17);
    assert!(app.debug_overlay().is_none());
    assert!(app.text().contains("Need 42 × 18"));
    app.resize(32, 24);
    app.press("f12");
    let small = app.text();
    assert!(!small.contains("Performance"));
    assert!(small.contains("Need 42 × 18"));
    assert!(small.contains("Settings"));
    app.resize(80, 24);
    assert!(!app.text().contains("Need 42 × 18"));
    assert!(app.debug_overlay().is_none());
}

#[test]
fn activity_follows_updates_even_while_closed_and_preserves_the_chat() {
    let (app, _sent) = chat(8);
    let none = || snapshot(None);
    show(&app, none());
    app.press("f12");
    app.press("right");
    assert!(app.debug_overlay().is_none());
    assert!(app.text().contains("No runs"));
    app.advance(std::time::Duration::from_secs(2));
    show(&app, Update::Offline);
    assert!(app.text().contains("2.00s   Reconnecting"));
    app.press("esc");
    assert!(!app.text().contains("Latest updates"));
    assert!(!app.is_quitting());

    show(&app, run(7, Status::Drafted));
    app.press("f12");
    let screen = app.text();
    assert!(screen.contains("#7  Drafted"));
    assert!(screen.contains("2 updates"), "{screen}");
    app.press("left");
    assert!(app.debug_overlay().is_some());
    app.press("f12");
    assert!(!app.text().contains("Performance"));
    assert!(app.text().contains("Keep progress"));
}

#[test]
fn activity_keeps_only_the_nine_latest_updates_newest_first() {
    let app = TestApp::new(42, 18);
    let (commands, _sent) = mpsc::sync_channel(8);
    mount(&app, commands, "solo".into(), 1);
    app.press("f12");
    app.press("right");
    for _ in 0..10 {
        show(&app, snapshot(None));
        app.advance(std::time::Duration::from_secs(1));
    }
    let screen = app.text();
    assert_eq!(screen.matches("No runs").count(), 9, "{screen}");
    assert!(!screen.contains("0.00s"));
    assert!(
        screen.find("9.00s").expect("latest update")
            < screen.find("1.00s").expect("oldest retained update")
    );
    assert!(screen.contains("dux"));
}
