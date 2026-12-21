use super::{
    Engine, Fault,
    chat::{Command, Progress},
    code::{Admission, Scope},
    workflows::Link,
};
use dux_protocol::{Control, OpenSpace, Prompt, Role, Run, RunId, Status, TaskControl, TaskState};
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

fn fixture() -> (Engine, i64) {
    let mut engine = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = engine
        .open_space(OpenSpace {
            directory: "/project".into(),
            name: "dev".into(),
        })
        .expect("space");
    (engine, space.id)
}
fn scope(space: i64, run: &Run) -> Scope {
    Scope {
        space,
        run: run.id,
        attempt: run.chat.as_ref().expect("chat").attempt_id,
    }
}
fn start(engine: &mut Engine, space: i64) -> (Scope, i64) {
    let (run, _) = engine
        .prompt(space, Prompt::new("test", "Check sign-in"))
        .expect("admit");
    let responder = scope(space, &run);
    let create = || serde_json::from_value(json!({"goal":"Login"})).expect("task input");
    let task = engine.create_task(responder, create()).expect("hand over");
    let again = engine
        .create_task(responder, create())
        .expect("repeat the hand over");
    assert_eq!(again.id, task.id);
    engine
        .progress(run.id, responder.attempt, Progress::Completed(None))
        .expect("the responder finishes first");
    let job = engine
        .ready()
        .expect("ready")
        .expect("a separate coordinator");
    assert_ne!(job.id, run.id);
    let owner = Scope {
        space,
        run: job.id,
        attempt: job.attempt,
    };
    (owner, task.id)
}
fn child(engine: &mut Engine, parent: Scope, peers: Vec<RunId>) -> Scope {
    let (run, _) = engine
        .admit(
            parent.space,
            Prompt::new("test", "Check Safari"),
            Some(Admission {
                link: Some(Link::Child(peers)),
                execute: None,
                parent: Some(parent.run),
                schedule: None,
            }),
        )
        .expect("spawn");
    scope(parent.space, &run)
}
fn directive(engine: &mut Engine, actor: Scope, decision: Value) -> super::Result<()> {
    engine.progress(
        actor.run,
        actor.attempt,
        Progress::Directive(serde_json::from_value(decision).expect("directive"), None),
    )
}

#[test]
fn a_worker_wait_releases_the_attempt_and_only_the_recipient_can_resolve_it() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    let a = child(&mut e, owner, vec![]);
    let b = child(&mut e, owner, vec![a.run]);
    let c = child(&mut e, owner, vec![]);
    directive(&mut e, owner, json!({"kind":"wait"})).expect("wait");
    e.communicate(a, "agent.send", json!("parent"), "Note".into(), 60)
        .expect("send");
    assert!(e.ready().expect("no paid turn for note").is_none());
    assert!(
        e.communicate(c, "agent.send", json!(a.run), "Unlinked".into(), 60)
            .is_err()
    );
    let ask = e
        .communicate(a, "agent.ask", json!(b.run), "Which version?".into(), 60)
        .expect("ask linked peer");
    assert!(
        e.communicate(b, "agent.ask", json!(a.run), "Circular".into(), 60)
            .is_err()
    );
    directive(&mut e, a, json!({"kind":"wait","question":ask})).expect("suspend worker");
    assert!(e.ready().expect("no early continuation").is_none());
    assert!(
        e.communicate(c, "agent.answer", json!(ask), "Wrong".into(), 60)
            .is_err()
    );
    assert_eq!(e.inbox(b).expect("inbox").len(), 1);
    e.communicate(b, "agent.answer", json!(ask), "Safari 18".into(), 60)
        .expect("answer");
    assert!(
        e.communicate(b, "agent.answer", json!(ask), "Again".into(), 60)
            .is_err()
    );
    let resumed = e.ready().expect("ready").expect("answer should wake A");
    assert_eq!(resumed.id, a.run);
    assert_ne!(resumed.attempt, a.attempt);
    assert!(
        e.progress(a.run, a.attempt, Progress::Completed(None))
            .is_err()
    );
    let inbox = e
        .inbox(Scope {
            attempt: resumed.attempt,
            ..a
        })
        .expect("new inbox");
    assert_eq!(
        inbox.first().and_then(|v| v.get("answer")),
        Some(&json!("Safari 18"))
    );
    assert_eq!(e.task(space, id).expect("task").remaining_turns, 2);
    assert!(e.ready().expect("deduplicated").is_none());
}

#[test]
fn a_finished_parent_cannot_hide_a_failed_descendant() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    let parent = child(&mut e, owner, vec![]);
    let check = child(&mut e, parent, vec![]);
    e.progress(parent.run, parent.attempt, Progress::Completed(None))
        .expect("parent reply");
    assert!(
        e.history(space, id, 0)
            .expect("history")
            .events
            .iter()
            .all(|e| e.kind != "agent.settled")
    );
    assert!(directive(&mut e, owner, json!({"kind":"complete","summary":"Early"})).is_err());
    directive(&mut e, owner, json!({"kind":"wait"})).expect("wait");
    assert!(e.ready().expect("still running").is_none());
    e.progress(
        check.run,
        check.attempt,
        Progress::Failed("Required test failed"),
    )
    .expect("failure");
    let job = e.ready().expect("ready").expect("wake");
    let actor = Scope {
        space,
        run: job.id,
        attempt: job.attempt,
    };
    assert!(directive(&mut e, actor, json!({"kind":"complete","summary":"Wrong"})).is_err());
    directive(
        &mut e,
        actor,
        json!({"kind":"fail","reason":"Tests failed"}),
    )
    .expect("mark failed");
    assert_eq!(e.task(space, id).expect("task").state, TaskState::Failed);
    let report = e
        .ready()
        .expect("ready")
        .expect("a failure is never silent");
    assert!(report.report && said(&report).contains("failure"));
    assert!(
        !said(&report).contains("Tests failed"),
        "a reason is private"
    );
    let page = e.space(space, None).expect("space");
    assert!(page.messages.iter().all(|m| m.message.role == Role::User));
}

#[test]
fn cancelling_a_worker_and_cancelling_a_task_have_distinct_effects() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    let first = child(&mut e, owner, vec![]);
    let second = child(&mut e, owner, vec![]);
    e.control(
        space,
        first.run,
        Command::Cancel(Control::new(first.attempt)),
    )
    .expect("cancel one");
    assert!(e.active(second).is_ok());
    let task = e.task(space, id).expect("task");
    assert_eq!(task.state, TaskState::Active);
    e.task_control(
        space,
        id,
        "cancel",
        TaskControl {
            request_id: Uuid::new_v4(),
            text: None,
            expected_revision: task.revision,
        },
    )
    .expect("cancel task");
    for actor in [owner, second] {
        assert_eq!(
            e.get(Some(actor.run))
                .expect("run")
                .expect("present")
                .status,
            Status::Cancelled
        );
        assert!(matches!(
            e.progress(actor.run, actor.attempt, Progress::Text("late".into())),
            Err(Fault::Conflict(_))
        ));
    }
    assert!(e.ready().expect("no wake").is_none());
}

#[test]
fn interleaved_replies_keep_the_original_anchor_beyond_the_transcript_window() {
    let (mut e, space) = fixture();
    let mut anchors = vec![];
    for i in 0..50 {
        let subject = match i % 5 {
            0 => "Login",
            1 => "Build",
            2 => "Export",
            3 => "Checkout",
            _ => "Billing",
        };
        let (run, job) = e
            .prompt(space, Prompt::new("test", format!("{subject} change {i}")))
            .expect("message");
        let actor = scope(space, &run);
        let user = run
            .chat
            .as_ref()
            .expect("chat")
            .messages
            .first()
            .expect("user")
            .id;
        if i < 5 {
            anchors.push((user, subject));
            e.remember(
                actor,
                None,
                subject.into(),
                format!("{subject} decision"),
                vec![user],
            )
            .expect("remember");
        }
        let job = job.expect("generation");
        assert!(
            job.history
                .iter()
                .flatten()
                .map(|m| m.text.len())
                .sum::<usize>()
                <= 24 * 1024
        );
        e.progress(
            run.id,
            actor.attempt,
            Progress::Text(format!("Verified {i}")),
        )
        .expect("answer");
        e.progress(run.id, actor.attempt, Progress::Completed(None))
            .expect("finish");
    }
    let page = e.space(space, None).expect("public");
    let attention = dux_protocol::Attention {
        seen_through: page.sequence,
        message_id: page.messages.last().map(|p| p.message.id),
    };
    for (id, subject) in anchors {
        let mut prompt = Prompt::new("test", "What did we decide?");
        prompt.reply_to = Some(id);
        prompt.attention = Some(attention.clone());
        let (_, job) = e.prompt(space, prompt).expect("explicit reply");
        let board = job.expect("board").board;
        assert_eq!(board.pointer("/reply_to/message/id"), Some(&json!(id)));
        assert!(
            board
                .pointer("/reply_to/message/text")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with(subject))
        );
    }
}

/// The message that started a responder.
fn said(job: &super::chat::Generation) -> &str {
    &job.current.last().expect("message").text
}

fn public(e: &Engine, space: i64) -> Vec<String> {
    e.space(space, None)
        .expect("page")
        .messages
        .into_iter()
        .filter(|p| p.message.role == Role::Assistant)
        .map(|p| p.message.text)
        .collect()
}

#[test]
fn reports_are_announced_in_order_and_published_as_filed_when_the_responder_fails() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    e.report_progress(owner, json!("Found the cause."))
        .expect("progress");
    let first = e.ready().expect("ready").expect("announcement");
    assert!(said(&first).contains("Found the cause."));
    let context = first.board.to_string();
    assert!(
        context.contains("objectives") && context.contains("Check sign-in"),
        "the responder sees the work in progress and what the user asked: {context}"
    );
    directive(
        &mut e,
        owner,
        json!({"kind":"complete","summary":"Private","reply":["Fixed.","Tested."]}),
    )
    .expect("finish");
    assert!(
        e.ready().expect("ready").is_none(),
        "one announcement at a time keeps the order"
    );
    for command in [
        Command::Cancel(Control::new(first.attempt)),
        Command::Resume(Control::new(first.attempt)),
    ] {
        assert!(matches!(
            e.control(space, first.id, command),
            Err(Fault::Conflict(_))
        ));
    }
    e.progress(first.id, first.attempt, Progress::Failed("Offline"))
        .expect("fail");
    assert_eq!(public(&e, space), ["Found the cause."]);
    let second = e.ready().expect("ready").expect("second announcement");
    assert!(!said(&second).contains("Private") && !second.board.to_string().contains("Private"));
    assert!(
        second
            .history
            .iter()
            .flatten()
            .any(|m| m.text == "Found the cause."),
        "the responder must know what was already said"
    );
    e.progress(
        second.id,
        second.attempt,
        Progress::Text("All fixed.".into()),
    )
    .expect("words");
    e.progress(second.id, second.attempt, Progress::Completed(None))
        .expect("announce");
    assert_eq!(public(&e, space), ["Found the cause.", "All fixed."]);
    assert!(e.ready().expect("ready").is_none());
    assert_eq!(e.task(space, id).expect("task").state, TaskState::Completed);
}

#[test]
fn a_coordinator_that_stops_without_a_decision_tells_the_user_and_can_be_told_to_continue() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    e.progress(owner.run, owner.attempt, Progress::Failed("Offline"))
        .expect("fail");
    assert_eq!(e.task(space, id).expect("task").state, TaskState::Blocked);
    let job = e.ready().expect("ready").expect("announcement");
    assert!(said(&job).contains("blocked"));
    e.progress(job.id, job.attempt, Progress::Interrupted)
        .expect("interrupted");
    assert_eq!(public(&e, space).len(), 1);

    let (run, _) = e
        .prompt(space, Prompt::new("test", "Continue with Safari"))
        .expect("message");
    let responder = scope(space, &run);
    assert!(
        e.tell(owner, id, "Not the user").is_err(),
        "only a responder passes on the user's words"
    );
    e.tell(responder, id, "Continue").expect("tell");
    let next = e.ready().expect("ready").expect("a new coordinator turn");
    assert!(next.board.to_string().contains("Continue with Safari"));
    let actor = Scope {
        space,
        run: next.id,
        attempt: next.attempt,
    };
    assert_eq!(e.inbox(actor).expect("inbox").len(), 1);
    directive(&mut e, actor, json!({"kind":"complete","summary":"Done"})).expect("finish");
    assert!(matches!(
        e.tell(responder, id, "Too late"),
        Err(Fault::Conflict(_))
    ));
}

#[test]
fn a_report_answers_the_latest_word_on_its_task_or_the_message_the_responder_picks() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    let messages = |e: &Engine| e.space(space, None).expect("page").messages;
    let origin = messages(&e).first().expect("request").message.id;
    let say = |e: &mut Engine, text: &str, quote: Option<Uuid>, tell: bool| {
        let mut prompt = Prompt::new("test", text);
        prompt.reply_to = quote;
        let (run, _) = e.prompt(space, prompt).expect("message");
        let responder = scope(space, &run);
        if tell {
            e.tell(responder, id, "Passed on").expect("tell");
        }
        e.progress(run.id, responder.attempt, Progress::Completed(None))
            .expect("answer");
        let chat = run.chat.expect("chat");
        chat.messages.first().expect("user message").id
    };
    let note = say(&mut e, "Safari too", None, true);
    let side = say(&mut e, "What is a cookie?", Some(origin), false);
    e.inbox(owner).expect("the coordinator reads the note");
    for n in 0..6 {
        say(&mut e, &format!("Unrelated {n}"), None, false);
    }
    let words = e.background(owner).expect("safety check").said;
    assert!(
        words.contains(&"Safari too".to_owned()),
        "a safety check knows every note the user passed on: {words:?}"
    );

    let mut answers = Vec::new();
    for (text, to) in [
        ("Latest", None),
        ("Picked", Some(origin)),
        ("A side question is not about the task", Some(side)),
        ("Unknown", Some(Uuid::new_v4())),
    ] {
        e.report_progress(owner, json!("Found the cause."))
            .expect("progress");
        let job = e.ready().expect("ready").expect("report");
        let start = said(&job);
        assert!(start.starts_with(super::reports::HEADING), "{start}");
        assert!(start.contains(&origin.to_string()) && start.contains(&note.to_string()));
        assert!(!start.contains(&side.to_string()));
        let actor = Scope {
            space,
            run: job.id,
            attempt: job.attempt,
        };
        let work = serde_json::from_value(json!({"goal":"More"})).expect("task input");
        assert!(
            e.create_task(actor, work).is_err() && e.tell(actor, id, "More").is_err(),
            "a report cannot start or change work"
        );
        directive(&mut e, actor, json!({"kind":"reply","parts":text,"to":to})).expect("reply");
        let part = messages(&e).pop().expect("answer");
        assert_eq!(
            (part.message.text.as_str(), part.task_ids),
            (text, vec![id])
        );
        answers.push(part.message.reply_to);
    }
    assert_eq!(answers, [Some(note), Some(origin), Some(note), Some(note)]);
    assert!(e.ready().expect("each report is announced once").is_none());
}

#[test]
fn a_coordinator_can_finish_without_telling_the_user() {
    let (mut e, space) = fixture();
    let (owner, id) = start(&mut e, space);
    directive(
        &mut e,
        owner,
        json!({"kind":"complete","summary":"Nothing to change"}),
    )
    .expect("finish");
    assert!(e.ready().expect("ready").is_none());
    let task = e.task(space, id).expect("task");
    assert_eq!(task.state, TaskState::Completed);
    assert_eq!(task.summary.as_deref(), Some("Nothing to change"));
    assert!(public(&e, space).is_empty());
}
