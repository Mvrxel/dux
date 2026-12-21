//! Sending from the composer: tasks, model prompts with skills, retries and quotes.

use super::{Command, Update, chat, find, show, snapshot, started};
use dux_protocol::{Run, RunId, Status};
use std::sync::Arc;
use uuid::Uuid;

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
                quote: None,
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
