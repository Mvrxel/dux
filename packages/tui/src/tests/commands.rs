//! The command palette and its account worker.

use crate::commands::{Command, Reply};
use opentui::testing::TestApp;

#[test]
fn settings_is_a_local_command_and_returns_to_the_chat() {
    for paste in [false, true] {
        let app = TestApp::new(80, 24);
        let (tasks, sent) = std::sync::mpsc::sync_channel(1);
        let accounts = super::mount(&app, tasks, "reviewed".into(), 1);
        if paste {
            app.paste("/settings");
        } else {
            app.type_text("/settings");
        }
        assert!(app.text().contains("Appearance"));
        app.press("enter");
        assert!(app.text().contains("Theme"));
        app.press("esc");
        app.type_text("Start");
        app.press("enter");
        assert!(
            matches!(sent.try_recv(), Ok(crate::state::Command::Start(_, task)) if task.task == "Start")
        );
        assert!(accounts.try_recv().is_err());
    }
}

#[test]
fn a_command_pasted_into_a_draft_or_inside_other_text_stays_in_the_composer() {
    for (typed, pasted) in [("Fix ", "/exit"), ("", "see /exit"), ("", "/exits")] {
        let app = TestApp::new(80, 24);
        let (tasks, sent) = std::sync::mpsc::sync_channel(1);
        let commands = super::mount(&app, tasks, "reviewed".into(), 1);
        app.type_text(typed);
        app.paste(pasted);
        assert!(!app.text().contains("Commands"), "{typed}{pasted}");
        app.press("enter");
        assert!(!app.is_quitting());
        let text = format!("{typed}{pasted}");
        assert!(
            matches!(sent.try_recv(), Ok(crate::state::Command::Start(_, task)) if task.task == text)
        );
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn exit_quits_only_the_terminal_on_enter() {
    for paste in [false, true] {
        let app = TestApp::new(80, 24);
        let (tasks, sent) = std::sync::mpsc::sync_channel(1);
        let commands = super::mount(&app, tasks, "reviewed".into(), 1);
        if paste {
            app.paste("/exit");
        } else {
            app.press("/");
            assert!(app.text().contains("/exit"));
            app.type_text("exit");
        }
        assert!(!app.is_quitting());
        app.press("enter");
        assert!(app.is_quitting());
        assert!(sent.try_recv().is_err());
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn small_terminals_keep_the_command_input_and_results_visible() {
    let app = TestApp::new(32, 8);
    let (tasks, sent) = std::sync::mpsc::sync_channel(1);
    let commands = super::mount(&app, tasks, "reviewed".into(), 1);
    let screen = app.text();
    assert!(
        screen.contains("Settings") && screen.contains("/ commands"),
        "{screen}"
    );
    app.press("/");
    app.type_text("status");
    let screen = app.text();
    assert!(
        screen.contains("/status") && screen.contains("/exit"),
        "{screen}"
    );
    app.press("enter");
    assert_eq!(
        commands.try_recv().expect("status command"),
        Command::Status
    );
    app.proxy()
        .send(Reply::Done("Signed out".into()))
        .expect("status reply");
    let screen = app.text();
    assert!(screen.contains("Signed out"), "{screen}");
    assert!(sent.try_recv().is_err());
}

#[test]
fn slash_commands_can_connect_check_models_and_sign_out_without_losing_the_run() {
    let app = TestApp::new(80, 24);
    let (tasks, sent) = std::sync::mpsc::sync_channel(1);
    let commands = super::mount(&app, tasks, "reviewed".into(), 1);
    let send = |update| {
        app.proxy()
            .send(update)
            .expect("account response should arrive")
    };
    app.proxy()
        .send(crate::tests::snapshot(None))
        .expect("workflow should appear");
    let command = |name, expected| {
        app.press("/");
        assert!(app.text().contains("/connect"), "{}", app.text());
        app.type_text(name);
        app.press("enter");
        assert_eq!(
            commands
                .try_recv()
                .expect("command should reach the worker"),
            expected
        );
    };
    command("connect", Command::Login);
    send(Reply::Waiting {
        url: "https://auth.openai.com/".into(),
        hint: "Continue with ChatGPT".into(),
    });
    assert!(app.text().contains("copy link"));
    app.paste("http://127.0.0.1/auth/callback?code=private");
    assert_eq!(
        commands.try_recv().expect("pasted redirect"),
        Command::Redirect("http://127.0.0.1/auth/callback?code=private".into())
    );
    assert!(!app.text().contains("private"));
    send(Reply::Done("Connected".into()));
    assert!(app.text().contains("Connected"));
    command("status", Command::Status);
    send(Reply::Done("Connected".into()));
    assert!(app.text().contains("Connected"));
    command("models", Command::Models);
    send(Reply::Done("Test model".into()));
    assert!(app.text().contains("Test model"));
    command("logout", Command::Logout);
    send(Reply::Done("Signed out".into()));
    assert!(app.text().contains("Signed out"));
    app.press("esc");
    assert!(app.text().contains("What should we work on?"));
    app.paste("/status");
    app.press("enter");
    assert_eq!(
        commands.try_recv().expect("pasted status command"),
        Command::Status
    );
    send(Reply::Done("Signed out".into()));
    assert!(app.text().contains("Signed out"));
    app.press("esc");
    assert!(sent.try_recv().is_err());
    app.type_text("Check src/lib.rs");
    app.press("enter");
    assert!(
        matches!(sent.try_recv(), Ok(crate::state::Command::Start(_, task)) if task.task == "Check src/lib.rs")
    );
}
