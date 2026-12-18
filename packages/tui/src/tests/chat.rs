//! The conversation: approvals, steering, earlier runs, the draft and the header.

use super::{Command, Update, chat, find, mount, run, show, snapshot};
use dux_protocol::{Run, RunId, Status};
use opentui::testing::TestApp;
use std::sync::{Arc, mpsc};
use uuid::Uuid;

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
fn personal_messages_cannot_grant_permission_and_stay_until_accepted() {
    let app = TestApp::new(90, 32);
    let (commands, sent) = mpsc::sync_channel(4);
    let _account = super::mount_with_profile(
        &app,
        commands,
        "reviewed".into(),
        1,
        super::Profile::default(),
        Some("test".into()),
    );
    let approval = Uuid::new_v4();
    let mut pending = Run {
        id: RunId(1),
        task: "Compare".into(),
        history: vec![],
        workflow: "chat".into(),
        status: Status::AwaitingApproval { approval },
        draft: "Read notes.txt".into(),
        chat: None,
    };
    pending.chat = Some(dux_protocol::Chat {
        attempt_id: Uuid::new_v4(),
        model: "test".into(),
        skills: vec![],
        messages: vec![],
        error: None,
        usage: None,
    });
    show(&app, snapshot(Some(pending)));
    let screen = app.text();
    assert!(
        screen.contains("Read notes.txt") && screen.contains("Allow once"),
        "{screen}"
    );
    app.type_text("yes");
    app.press("enter");
    app.press("enter");
    assert!(app.text().contains("yes"));
    assert!(matches!(sent.try_recv(),Ok(Command::Prompt(1,prompt)) if prompt.text=="yes"));
    assert!(sent.try_recv().is_err());
    app.press("f8");
    assert!(
        matches!(sent.try_recv(),Ok(Command::Decide{decision,..}) if decision.approval==approval && !decision.allow)
    );
}
