use super::{Command, Update, mount};
use dux_protocol::{Run, RunId, Start, Status};
use opentui::testing::TestApp;
use std::sync::{Arc, mpsc};
use uuid::Uuid;

fn chat(queue: usize) -> (TestApp, mpsc::Receiver<Command>) {
    let app = TestApp::new(80, 30);
    let (commands, sent) = mpsc::sync_channel(queue);
    mount(&app, commands, "solo".into(), 1);
    (app, sent)
}

fn started(sent: &mpsc::Receiver<Command>) -> Option<Start> {
    match sent.try_recv() {
        Ok(Command::Start(_, start)) => Some(start),
        _ => None,
    }
}

fn show(app: &TestApp, update: Update) {
    app.proxy()
        .send(update)
        .expect("the UI should accept a message");
}

pub(super) fn snapshot(run: Option<Run>) -> Update {
    use dux_protocol::{Entry, Space, SpaceSnapshot};
    Update::Snapshot(
        Arc::new(SpaceSnapshot {
            sequence: 0,
            messages: vec![],
            tasks: vec![],
            space: Space {
                id: 1,
                name: "default".into(),
            },
            names: vec!["default".into()],
            focus: None,
            previous: None,
            next: None,
            entries: run
                .into_iter()
                .map(|run| Entry {
                    run,
                    activity: Vec::new(),
                })
                .collect(),
        }),
        false,
    )
}

fn run(id: i64, status: Status) -> Update {
    snapshot(Some(Run {
        id: RunId(id),
        task: "Keep progress".into(),
        history: vec!["Task accepted".into(), "Draft ready for approval".into()],
        workflow: "solo".into(),
        status,
        chat: None,
        draft: "# Keep progress\n\n- [ ] Save".into(),
    }))
}

#[test]
fn a_skill_only_applies_to_the_selected_task() {
    let (app, sent) = chat(8);
    show(&app, snapshot(None));
    for command in ["/model example", "/skill verify-dux"] {
        app.paste(command);
        app.press("enter");
    }
    assert!(app.text().contains("verify-dux"), "{}", app.text());
    for selected in [true, false] {
        app.type_text("Check");
        app.press("enter");
        assert!(
            matches!(sent.try_recv(),Ok(Command::Prompt(1,p)) if p.skills.iter().any(|name|name=="verify-dux")==selected)
        );
    }
}

#[test]
fn controls_use_the_attempt_visible_when_the_menu_opened() {
    let (app, sent) = chat(8);
    let attempt = Uuid::new_v4();
    let show_attempt = |id, attempt_id, status| {
        let mut task = Run {
            id: RunId(id),
            workflow: "chat".into(),
            task: "Check login".into(),
            status,
            history: vec![],
            draft: String::new(),
            chat: None,
        };
        task.chat = Some(dux_protocol::Chat {
            model: "test".into(),
            skills: vec![],
            attempt_id,
            messages: vec![],
            error: None,
            usage: None,
        });
        show(&app, snapshot(Some(task)));
        app.text()
    };
    show_attempt(1, attempt, Status::Generating);
    app.press("/");
    app.type_text("cancel");
    show_attempt(2, Uuid::new_v4(), Status::Generating);
    app.press("enter");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Cancel(1,RunId(1),input)) if input.attempt_id==attempt)
    );
    show_attempt(1, attempt, Status::Interrupted);
    app.paste("/resume");
    app.press("enter");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Resume(1,RunId(1),input)) if input.attempt_id==attempt)
    );
}

#[test]
fn model_selection_is_explicit_and_can_be_turned_off() {
    let (app, sent) = chat(8);
    show(&app, snapshot(None));
    app.paste("/model example");
    app.press("enter");
    assert!(app.text().contains("ChatGPT · example"), "{}", app.text());
    app.type_text("Hello");
    app.press("enter");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Prompt(1,p)) if p.text=="Hello" && p.model=="example")
    );
    app.paste("/model off");
    app.press("enter");
    app.type_text("Local");
    app.press("enter");
    assert_eq!(started(&sent).expect("offline task").task, "Local");
}

#[test]
fn a_reply_answers_the_approval_on_screen_and_the_chat_survives_a_disconnect() {
    let (app, sent) = chat(8);
    let approval = Uuid::new_v4();
    show(&app, run(7, Status::Drafted));
    let screen = app.text();
    assert!(screen.contains("#7  solo  ·  Drafted"), "{screen}");
    assert!(screen.contains("Keep progress"), "{screen}");
    assert!(screen.contains("dux is typing"), "{screen}");
    assert!(!screen.contains("Approve"), "{screen}");

    show(&app, run(7, Status::AwaitingApproval { approval }));
    let screen = app.text();
    assert!(screen.contains("Approve it?"), "{screen}");
    assert!(!screen.contains("dux is typing"), "{screen}");
    app.type_text("Yes");
    app.press("enter");
    let (id, decision) = match sent.try_recv() {
        Ok(Command::Decide { id, decision }) => Some((id, decision)),
        _ => None,
    }
    .expect("a reply to a pending approval must answer it");
    assert_eq!(
        (id, decision.approval, decision.allow),
        (RunId(7), approval, true)
    );

    show(&app, Update::Offline);
    let screen = app.text();
    assert!(screen.contains("Reconnecting"), "{screen}");
    assert!(screen.contains("Approve it?"), "{screen}");

    show(&app, run(7, Status::Approved));
    let screen = app.text();
    assert!(screen.contains("released for export"), "{screen}");
    assert!(!screen.contains("Reconnecting"), "{screen}");
    assert!(!screen.contains("Approve it?"), "{screen}");
}

#[test]
fn a_message_starts_a_task_and_a_failed_one_is_retried_under_the_same_request() {
    let (app, sent) = chat(8);
    show(&app, snapshot(None));
    assert!(app.text().contains("What should we work on?"));
    app.press("enter");
    assert!(
        sent.try_recv().is_err(),
        "an empty message must not be sent"
    );

    app.type_text("  Fix login; Test it ");
    app.press("enter");
    let start = started(&sent).expect("the task must be sent");
    assert_eq!(
        (start.task.as_str(), start.workflow.as_str()),
        ("Fix login; Test it", "solo")
    );
    assert!(!app.text().contains("Fix login"), "{}", app.text());

    show(
        &app,
        Update::Failed {
            retry: Some(super::Retry {
                attention: None,
                quote: None,
                skill: None,
                space: 1,
                target: None,
                request: start.request_id,
                text: start.task,
            }),
            navigation: false,
            error: "The dux server is stopped".into(),
        },
    );
    let screen = app.text();
    assert!(
        screen.contains("Not sent. The dux server is stopped"),
        "{screen}"
    );
    assert!(screen.contains("Fix login; Test it"), "{screen}");
    app.press("enter");
    let retry = started(&sent).expect("the retry must be sent");
    assert_eq!(retry.request_id, start.request_id);
    assert!(!app.text().contains("Not sent"), "{}", app.text());
}

#[test]
fn a_full_queue_keeps_the_message_in_the_composer() {
    let (app, sent) = chat(1);
    for task in ["One", "Two"] {
        app.type_text(task);
        app.press("enter");
    }
    let screen = app.text();
    assert!(screen.contains("still sending"), "{screen}");
    assert!(screen.contains("Two"), "{screen}");
    assert!(sent.try_recv().is_ok());
    assert!(sent.try_recv().is_err());
}

#[test]
fn steering_keeps_the_selected_target_if_a_new_task_arrives() {
    let (app, sent) = chat(8);
    show(&app, run(3, Status::Drafted));
    assert!(app.text().contains("#3"));
    app.press("ctrl+r");
    app.type_text("Check Safari");
    show(
        &app,
        run(
            4,
            Status::AwaitingApproval {
                approval: Uuid::new_v4(),
            },
        ),
    );
    assert!(app.text().contains("Steering #3"), "{}", app.text());
    app.press("enter");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Steer {space:1,id:RunId(3),input}) if input.text=="Check Safari")
    );
    assert!(!app.text().contains("Steering #3"));
}

#[test]
fn old_messages_select_their_own_activity_and_space_switches_block_misdirected_sends() {
    let (app, sent) = chat(8);
    let mut page = match run(4, Status::Queued) {
        Update::Snapshot(page, _) => Some(page),
        _ => None,
    }
    .expect("run generates a snapshot");
    Arc::get_mut(&mut page)
        .expect("one fixture owner")
        .entries
        .insert(
            0,
            dux_protocol::Entry {
                run: Run {
                    id: RunId(2),
                    task: "Earlier goal".into(),
                    workflow: "solo".into(),
                    status: Status::Approved,
                    history: vec![],
                    draft: String::new(),
                    chat: None,
                },
                activity: vec![],
            },
        );
    show(&app, Update::Snapshot(page, false));
    assert!(app.text().contains("Keep progress"));
    app.press("pageup");
    assert!(app.text().contains("Earlier goal"), "{}", app.text());
    let (x, y) = find(&app, "Earlier goal");
    app.click(x, y);
    assert!(matches!(
        sent.try_recv(),
        Ok(Command::Focus {
            space: 1,
            id: Some(RunId(2))
        })
    ));
    app.type_text("New goal");
    app.press("enter");
    assert!(sent.try_recv().is_err());
    assert!(app.text().contains("New goal"), "{}", app.text());
}

#[test]
fn updates_and_the_draft_open_on_request() {
    let (app, _sent) = chat(8);
    show(
        &app,
        run(
            7,
            Status::AwaitingApproval {
                approval: Uuid::new_v4(),
            },
        ),
    );
    let screen = app.text();
    assert!(screen.contains("2 updates"), "{screen}");
    assert!(screen.contains("3 lines"), "{screen}");
    assert!(!screen.contains("Task accepted"), "{screen}");
    assert!(!screen.contains("☐ Save"), "{screen}");
    app.press("ctrl+t");
    app.press("ctrl+o");
    let screen = app.text();
    assert!(screen.contains("Task accepted"), "{screen}");
    assert!(screen.contains("☐ Save"), "{screen}");
}

/// The cell where `label` starts on the screen.
fn find(app: &TestApp, label: &str) -> (u16, u16) {
    let screen = app.render();
    (0_u16..30)
        .find_map(|y| {
            let row = screen.row(u32::from(y));
            let before = row.find(label)?;
            let x = row.get(..before)?.chars().count();
            Some((u16::try_from(x).ok()?, y))
        })
        .expect("the label should be on screen")
}

#[test]
fn clicks_open_the_draft_and_answer_the_approval_on_screen() {
    let (app, sent) = chat(8);
    let approval = Uuid::new_v4();
    show(&app, run(7, Status::AwaitingApproval { approval }));
    let (x, y) = find(&app, "handoff.md");
    app.click(x, y);
    let screen = app.text();
    assert!(screen.contains("☐ Save"), "{screen}");
    assert!(screen.contains("▾  handoff.md"), "{screen}");

    let (x, y) = find(&app, "Reject");
    app.click(x, y);
    let (id, decision) = match sent.try_recv() {
        Ok(Command::Decide { id, decision }) => Some((id, decision)),
        _ => None,
    }
    .expect("a click on Reject must answer the approval");
    assert_eq!(
        (id, decision.approval, decision.allow),
        (RunId(7), approval, false)
    );

    show(&app, run(7, Status::Rejected));
    assert!(!app.text().contains("Approve"), "{}", app.text());
}

#[test]
fn a_long_task_appears_once_and_leaves_the_header_controls_in_place() {
    for width in [42, 80, 110] {
        let app = TestApp::new(width, 30);
        let (commands, _sent) = mpsc::sync_channel(8);
        mount(&app, commands, "solo".into(), 1);
        let before = find(&app, "Settings");
        show(
            &app,
            snapshot(Some(Run {
                id: RunId(1),
                task: "Keep tasks alive; Save work locally; Verify the result twice".into(),
                history: Vec::new(),
                workflow: "solo".into(),
                status: Status::Drafted,
                draft: String::new(),
                chat: None,
            })),
        );
        assert_eq!(find(&app, "Settings"), before);
        assert!(app.render().row(1).contains("#1"), "{}", app.text());
        assert_eq!(app.text().matches("Keep tasks alive").count(), 1);
    }
}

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
fn the_send_button_sends_what_the_composer_holds() {
    let (app, sent) = chat(8);
    let (x, y) = find(&app, "↑");
    let arrow = || {
        app.render()
            .cell(x.into(), y.into())
            .expect("send arrow")
            .bg
    };
    let empty = arrow();
    app.click(x, y);
    assert!(
        sent.try_recv().is_err(),
        "an empty message must not be sent"
    );
    app.type_text("Fix login");
    assert_ne!(arrow(), empty);
    app.click(x, y);
    assert_eq!(arrow(), empty);
    let start = started(&sent).expect("the task must be sent");
    assert_eq!(start.task, "Fix login");
}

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

#[test]
fn a_new_snapshot_does_not_move_a_draft_and_a_quoted_question_is_an_independent_message() {
    use dux_protocol::{Chat, ChatPart, Message, Role};
    let (app, sent) = chat(8);
    let render = |seq, text: &str| {
        let message = Message {
            id: Uuid::new_v4(),
            run_id: RunId(seq),
            text: text.into(),
            role: Role::Assistant,
            reply_to: None,
        };
        let run = Run {
            id: message.run_id,
            workflow: "chat".into(),
            task: "Check login".into(),
            history: vec![],
            draft: String::new(),
            status: Status::Completed,
            chat: Some(Chat {
                model: "example".into(),
                messages: vec![message.clone()],
                skills: vec![],
                attempt_id: Uuid::new_v4(),
                error: None,
                usage: None,
            }),
        };
        let mut update = snapshot(Some(run));
        if let Update::Snapshot(page, _) = &mut update {
            let page = Arc::get_mut(page).expect("one snapshot");
            page.sequence = seq;
            page.messages.push(ChatPart {
                group_id: message.id,
                message: message.clone(),
                task_ids: vec![],
                topic_ids: vec![],
            });
        }
        show(&app, update);
        message.id
    };
    let login = render(1, "Login works.");
    app.paste("/model example");
    app.press("enter");
    app.type_text("Check");
    let build = render(2, "Build took 10s.");
    app.type_text(" Safari");
    app.press("enter");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Prompt(_,p)) if p.attention.as_ref().is_some_and(|a|a.message_id==Some(login)&&a.seen_through==1))
    );
    app.press("ctrl+r");
    app.type_text("Which build?");
    app.press("enter");
    assert!(matches!(sent.try_recv(),Ok(Command::Prompt(_,p)) if p.reply_to==Some(build)));
}
