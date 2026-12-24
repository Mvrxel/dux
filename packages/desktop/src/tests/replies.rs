//! How a personal reply looks while it arrives and after it settles.

use super::*;
use dux_protocol::{Chat, ChatPart, Message as Part, Quote, Role};

const RUN: RunId = RunId(9);

fn settle(ui: &mut Runtime<State>) {
    for _ in 0..40 {
        ui.frame(1.0 / 60.0);
    }
}

fn part(role: Role, reply_to: Option<Uuid>, text: &str) -> Part {
    Part {
        id: Uuid::new_v4(),
        run_id: RUN,
        role,
        reply_to,
        text: text.into(),
    }
}

fn publish(page: &mut SpaceSnapshot, message: &Part) {
    let answered = page
        .messages
        .iter()
        .map(|p| &p.message)
        .find(|m| Some(m.id) == message.reply_to);
    let quote = answered.map(|m| Quote {
        role: m.role,
        text: m.text.clone(),
    });
    page.messages.push(ChatPart {
        group_id: message.id,
        task_ids: vec![],
        topic_ids: vec![],
        quote,
        message: message.clone(),
    });
}

/// A personal space where dux has started answering `question`.
fn answering(
    question: &Part,
    answer: &Part,
    attempt: Uuid,
) -> (Runtime<State>, mpsc::Receiver<Command>) {
    let (mut state, queue) = connected();
    state.personal = true;
    publish(&mut state.page, question);
    state.page.entries.push(Entry {
        run: Run {
            id: RUN,
            task: question.text.clone(),
            workflow: dux_protocol::workflow::CHAT.into(),
            status: Status::Generating,
            history: vec![],
            draft: String::new(),
            chat: Some(Chat {
                skills: vec![],
                model: "test".into(),
                attempt_id: attempt,
                messages: vec![question.clone(), answer.clone()],
                error: None,
                usage: None,
            }),
        },
        activity: vec![],
    });
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut ui = Runtime::new(state, ui::view, (900.0, 700.0), env);
    ui.frame(0.0);
    (ui, queue)
}

fn drawn(ui: &Runtime<State>) -> Vec<String> {
    ui.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .collect()
}

fn answer_mut(state: &mut State) -> &mut Part {
    state
        .page
        .entries
        .first_mut()
        .and_then(|entry| entry.run.chat.as_mut())
        .and_then(|chat| chat.messages.last_mut())
        .expect("the run must keep its answer")
}

#[test]
fn a_reply_shows_dots_then_markdown_and_keeps_its_bubble_when_it_settles() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(Role::Assistant, Some(question.id), "");
    let attempt = Uuid::new_v4();
    let (mut ui, queue) = answering(&question, &answer, attempt);
    let (bubble, stop) = (
        format!("message-{}", answer.id),
        format!("stop-{}-{attempt}", RUN),
    );

    assert!(ui.find("typing").is_some(), "dots stand in for the answer");
    assert!(ui.find(&bubble).is_some());
    assert!(ui.find(&stop).is_some() && ui.find("send").is_none());

    // A draft brings Send back, so the user can keep talking while dux answers.
    ui.update(|s, _| s.input = TextEdit::new("One more thing"));
    ui.frame(0.1);
    assert!(ui.find("send").is_some() && ui.find(&stop).is_none());
    ui.update(|s, _| s.input.clear());
    ui.frame(0.1);
    assert!(drawn(&ui).iter().all(|text| !text.contains("Responding")));

    ui.update(|s, _| answer_mut(s).text = "The **retry** now waits.".into());
    ui.frame(0.4);
    assert!(ui.find("typing").is_none());
    let text = drawn(&ui).concat();
    assert!(text.contains("retry") && !text.contains("**"), "{text}");

    ui.click(&stop);
    assert!(matches!(queue.try_recv(),
        Ok(Command::Cancel(1, RUN, control)) if control.attempt_id == attempt));

    ui.update(|s, _| {
        let settled = answer_mut(s).clone();
        publish(&mut s.page, &settled);
        let run = &mut s.page.entries.first_mut().expect("the run").run;
        run.status = Status::Completed;
    });
    ui.frame(0.4);
    assert!(
        ui.find(&bubble).is_some(),
        "the settled reply keeps the bubble"
    );
    assert!(ui.find(&stop).is_none() && ui.find("send").is_some());
    assert!(ui.find(&format!("quote-{}", answer.id)).is_some());
}

#[test]
fn a_second_message_in_a_turn_follows_the_first_without_quoting_the_question() {
    let question = part(Role::User, None, "Which tools do you have?");
    let opening = part(Role::Assistant, Some(question.id), "Let me check.");
    let answer = part(Role::Assistant, Some(question.id), "");
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, _| publish(&mut s.page, &opening));
    ui.frame(0.4);
    assert!(
        ui.find("typing").is_some(),
        "dux keeps working under its opening"
    );

    let aside = part(Role::User, None, "And the weather?");
    ui.update(|s, _| {
        let mut settled = answer_mut(s).clone();
        settled.text = "| Tool | Use |\n|---|---|\n| search | history |".into();
        publish(&mut s.page, &settled);
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
    });
    ui.frame(0.4);
    assert!(ui.find(&format!("origin-{}", answer.id)).is_none());
    assert!(
        drawn(&ui).iter().all(|text| !text.contains('|')),
        "a table, not pipes"
    );

    // The same answer names its question once another message stands between them.
    ui.update(|s, _| {
        let late = s.page.messages.pop().expect("the answer");
        publish(&mut s.page, &aside);
        s.page.messages.push(late);
    });
    ui.frame(0.4);
    assert!(ui.find(&format!("origin-{}", answer.id)).is_some());
}

#[test]
fn a_press_that_began_on_send_cannot_stop_the_answer() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(Role::Assistant, Some(question.id), "");
    let (mut ui, queue) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, _| s.input = TextEdit::new("One more thing"));
    ui.frame(0.1);
    let (x, y) = ui.find("send").expect("a draft shows Send");
    ui.pointer_down(x, y);
    ui.frame(0.02);
    // The draft goes away under the pointer, and Stop takes the button's place.
    ui.update(|s, _| s.input.clear());
    ui.frame(0.02);
    ui.pointer_up(x, y);
    ui.frame(0.02);
    assert!(queue.try_recv().is_err(), "neither Send nor Stop may fire");
}

#[test]
fn stop_reaches_only_the_task_in_focus() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(Role::Assistant, Some(question.id), "Still looking");
    let attempt = Uuid::new_v4();
    let (mut ui, queue) = answering(&question, &answer, attempt);
    let stop = format!("stop-{}-{attempt}", RUN);
    let later = RunId(10);
    ui.update(|s, _| {
        let mut done = s.page.entries.first().expect("the active run").clone();
        done.run.id = later;
        done.run.status = Status::Completed;
        s.page.entries.push(done);
        s.page.focus = Some(later);
    });
    ui.frame(0.4);
    assert!(ui.find(&stop).is_none() && ui.find("send").is_some());

    ui.update(|s, _| s.page.focus = Some(RUN));
    ui.frame(0.4);
    ui.click(&stop);
    assert!(matches!(queue.try_recv(),
        Ok(Command::Cancel(1, RUN, control)) if control.attempt_id == attempt));
}

#[test]
fn a_focused_turn_keeps_its_opening_between_the_question_and_the_answer() {
    let question = part(Role::User, None, "Which tools do you have?");
    let opening = part(Role::Assistant, Some(question.id), "Let me check.");
    let answer = part(Role::Assistant, Some(question.id), "Search and tasks.");
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, _| {
        // Sealing the opening left the run listing only the question and the answer.
        publish(&mut s.page, &opening);
        publish(&mut s.page, &answer);
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
        s.page.focus = Some(RUN);
    });
    ui.frame(0.4);
    let top = |part: &Part| {
        ui.find(&format!("message-{}", part.id))
            .expect("each public message is drawn")
            .1
    };
    assert!(top(&question) < top(&opening) && top(&opening) < top(&answer));
}

#[test]
fn a_late_answer_quotes_its_question_and_opens_a_thread_without_the_rest() {
    let login = part(Role::User, None, "Fix the login");
    let started = part(Role::Assistant, Some(login.id), "On it.");
    let weather = part(Role::User, None, "What about the weather?");
    let sunny = part(Role::Assistant, Some(weather.id), "Sunny.");
    let safari = part(Role::User, None, "Safari too");
    let noted = part(Role::Assistant, Some(safari.id), "Passed on.");
    let aside = part(Role::User, None, "Thanks");
    let fixed = part(
        Role::Assistant,
        Some(safari.id),
        "Fixed in **both** browsers.",
    );
    let (mut ui, queue) = answering(&login, &started, Uuid::new_v4());
    ui.update(|s, _| {
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
        for message in [&started, &weather, &sunny, &safari, &noted, &aside, &fixed] {
            publish(&mut s.page, message);
        }
        // The correction was passed on to the work that the first message started.
        for part in &mut s.page.messages {
            if [login.id, started.id, safari.id, noted.id, fixed.id].contains(&part.message.id) {
                part.task_ids = vec![5];
            }
        }
    });
    ui.frame(0.4);
    let bubble = |m: &Part| format!("message-{}", m.id);
    let quote = |m: &Part| format!("origin-{}", m.id);
    for message in [&started, &sunny, &noted] {
        assert!(ui.find(&quote(message)).is_none(), "{}", message.text);
    }
    let (_, above) = ui.find(&quote(&fixed)).expect("a quote");
    assert!(above < ui.find(&bubble(&fixed)).expect("the answer").1);
    assert_eq!(
        drawn(&ui).iter().filter(|t| *t == "Safari too").count(),
        2,
        "the message and its quote"
    );
    assert!(drawn(&ui).contains(&"1 more reply".to_owned()));
    assert!(ui.find(&format!("thread-{}", login.id)).is_none());

    ui.click(&format!("thread-{}", safari.id));
    ui.frame(0.4);
    for message in [&login, &started, &safari, &noted, &fixed] {
        assert!(ui.find(&bubble(message)).is_some(), "{}", message.text);
    }
    for message in [&weather, &sunny, &aside] {
        assert!(ui.find(&bubble(message)).is_none(), "{}", message.text);
    }

    ui.update(|s, tx| {
        s.input = TextEdit::new("And Firefox?");
        s.send(tx);
    });
    assert!(
        matches!(queue.try_recv(), Ok(Command::Send(m, _)) if m.reply_to == Some(fixed.id)),
        "writing in a thread continues it"
    );
    ui.update(|s, tx| {
        s.receive(Event::Done(Ok(None)), tx);
    });
    ui.frame(0.1);
    assert!(ui.find("close-thread").is_some(), "the thread stays open");
    ui.update(|s, tx| {
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        s.key(&escape, tx);
    });
    ui.frame(0.4);
    assert!(ui.find("close-thread").is_none());
    assert!(ui.find(&bubble(&weather)).is_some());
}

#[test]
fn quotes_show_rendered_words_and_do_not_link_to_an_absent_message() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(
        Role::Assistant,
        Some(question.id),
        "Fixed **search** in `spaces.rs` for #12.",
    );
    let follow_up = part(Role::User, Some(answer.id), "Which folders?");
    let (mut ui, _) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, _| {
        publish(&mut s.page, &answer);
        publish(&mut s.page, &part(Role::User, None, "Another topic"));
        publish(&mut s.page, &follow_up);
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
    });
    settle(&mut ui);
    let words = "Fixed search in spaces.rs for #12.";
    assert!(drawn(&ui).iter().any(|text| text == words));
    ui.click(&format!("quote-{}", answer.id));
    assert!(
        matches!(&ui.state.reply, Some(Reply::Quote(id, text)) if *id == answer.id && text == words)
    );
    ui.update(|s, _| s.page.messages.retain(|p| p.message.id != answer.id));
    settle(&mut ui);
    let origin = format!("origin-{}", follow_up.id);
    assert!(ui.find(&origin).is_some());
    ui.click(&origin);
    assert!(ui.state.quote_jump.is_none());
}

#[test]
fn a_quote_jumps_to_the_exact_virtual_row_and_back_without_changing_the_draft() {
    let question = part(Role::User, None, "Did Safari pass?");
    let answer = part(Role::Assistant, Some(question.id), "Yes, on both versions.");
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, tx| {
        s.input = TextEdit::new("And Firefox?");
        for _ in 0..35 {
            publish(&mut s.page, &part(Role::User, None, "Did Safari pass?"));
        }
        publish(&mut s.page, &answer);
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
        tx.scroll_to_bottom_instant("messages");
    });
    settle(&mut ui);
    let target = format!("message-{}", question.id);
    let source = format!("origin-{}", answer.id);
    assert!(ui.find(&target).is_none());
    ui.click(&source);
    settle(&mut ui);
    let (_, y) = ui.find(&target).expect("the precise quoted message");
    assert!(y > 50.0 && y < ui.find("composer").expect("composer").1);
    assert!(ui.state.thread.is_none());
    ui.click("return-to-reply");
    settle(&mut ui);
    assert!(ui.find(&source).is_some() && ui.find(&target).is_none());
    assert_eq!(ui.state.input.text, "And Firefox?");
}

#[test]
fn an_answer_in_progress_names_an_earlier_question() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(Role::Assistant, Some(question.id), "");
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    let quote = format!("origin-{}", answer.id);
    assert!(ui.find(&quote).is_none());
    ui.update(|s, _| publish(&mut s.page, &part(Role::User, None, "And the weather?")));
    ui.frame(0.4);
    assert!(ui.find(&quote).is_some() && ui.find("typing").is_some());
    ui.click(&quote);
    ui.frame(0.4);
    assert_eq!(ui.state.quote_jump, Some((question.id, answer.id)));
    assert!(ui.find("return-to-reply").is_some());
}

#[test]
fn a_directory_space_shows_a_report_under_the_message_it_answers() {
    let question = part(Role::User, None, "Fix the login");
    let answer = part(Role::Assistant, Some(question.id), "On it.");
    let mut report = part(Role::Assistant, Some(question.id), "Login works again.");
    report.run_id = RunId(12);
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    ui.update(|s, _| {
        s.personal = false;
        publish(&mut s.page, &answer);
        publish(&mut s.page, &report);
        s.page.entries.first_mut().expect("the run").run.status = Status::Completed;
    });
    ui.frame(0.4);
    let top = |part: &Part| {
        ui.find(&format!("message-{}", part.id))
            .expect("each public message is drawn")
            .1
    };
    assert!(top(&question) < top(&answer) && top(&answer) < top(&report));
}

#[test]
fn a_long_conversation_draws_only_what_is_near_and_keeps_the_place_of_the_reader() {
    let question = part(Role::User, None, "What changed?");
    let answer = part(Role::Assistant, Some(question.id), "Looking");
    let (mut ui, _queue) = answering(&question, &answer, Uuid::new_v4());
    let first = part(Role::User, None, "The first message");
    ui.update(|s, _| {
        s.page.messages.clear();
        publish(&mut s.page, &first);
        for _ in 0..30 {
            publish(
                &mut s.page,
                &part(Role::Assistant, None, &"A paragraph.\n\n".repeat(12)),
            );
        }
    });
    // The top edge of the text that contains `word`, when it is inside the window.
    let top = |ui: &Runtime<State>, word: &str| {
        ui.elements()
            .into_iter()
            .filter(|e| e.text.as_deref().is_some_and(|t| t.contains(word)))
            .map(|e| {
                let [_, y, ..] = e.rect;
                y
            })
            .find(|y| (0.0..700.0).contains(y))
    };
    settle(&mut ui);
    let drawn_rows = ui
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("message-")))
        .count();
    assert!(drawn_rows < 12, "{drawn_rows} of 32 messages are laid out");

    // A long piece that arrives at once is in view to its end.
    ui.update(|s, _| {
        let text = "More.\n\n".repeat(200) + "The end";
        answer_mut(s).text = text;
    });
    settle(&mut ui);
    assert!(top(&ui, "The end").is_some());

    // Someone reading an earlier message keeps their place while the reply grows.
    ui.wheel(450.0, 300.0, 100_000.0);
    settle(&mut ui);
    let place = top(&ui, "The first message").expect("the start can be reached");
    ui.update(|s, _| answer_mut(s).text.push_str("\n\nAnd one more thing"));
    settle(&mut ui);
    assert_eq!(top(&ui, "The first message"), Some(place));
}
