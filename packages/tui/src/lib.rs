mod bubble;
mod dev_tools;
mod logo;

use bubble::{Dots, Tint, shape, tinted};
use dux_client::Client;
use dux_protocol::{Decision, Run, RunId, Start, Status};
use opentui::{
    prelude::{
        Align, AnimationTick, App, AppOptions, AppProxy, Color, Container, Custom, Easing, Edge,
        Input, Justify, Markdown, MousePointer, ScrollBox, Span, Stylize, Text, Theme, Timeline,
        Tween, View, Widget, WrapMode,
    },
    widget::MarkdownColors,
};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use uuid::Uuid;

const AMBER: Color = Color::hex(0xd97706);
const WHITE: Color = Color::hex(0xffffff);
const CANVAS: Color = Color::hex(0x0d0d0d);
const INK: Color = Color::hex(0xececec);
const FAINT: Color = Color::hex(0x8e8e8e);
/// dux's bubbles.
const THEIRS: Color = Color::hex(0x1c1c1c);
/// The user's bubbles, and whatever sits on top of one of dux's.
const MINE: Color = Color::hex(0x2f2f2f);
const HOVER: Color = Color::hex(0x444444);
const PRESSABLE: Color = Color::hex(0xdcdcdc);
/// Rows the chat needs before its header and composer grow from one row to three.
const ROOMY: f32 = 16.0;
/// Columns the chat needs before the name sits in the middle of the header, with the title beside it.
const CENTERED: f32 = 64.0;
/// Rows the header, welcome message, composer and gaps need around the welcome logo.
const LOGO_CHROME_ROWS: u16 = 16;
/// Columns taken by the chat's side padding.
const LOGO_CHROME_COLUMNS: u16 = 4;

fn theme() -> Theme {
    Theme {
        background: CANVAS,
        surface: THEIRS,
        foreground: INK,
        muted: FAINT,
        accent: Color::hex(0xf0c674),
        border: MINE,
        highlight_bg: MINE,
        input_bg: THEIRS,
        input_focused_bg: THEIRS,
        cursor: INK,
        ..Theme::dark()
    }
}

enum Update {
    Snapshot(Option<Arc<Run>>),
    Offline,
    /// A message the server did not accept. `retry` holds a task and the request ID it was sent with.
    Failed {
        retry: Option<(Uuid, String)>,
        error: String,
    },
}

enum Command {
    Start(Start),
    Decide { id: RunId, decision: Decision },
}

pub fn watch(mut client: Client, home: PathBuf, workflow: String) -> opentui::Result<()> {
    let app = App::new(AppOptions::default())?;
    let (commands, queue) = mpsc::sync_channel(8);
    mount(&app, commands, workflow);
    let (proxy, following) = (app.proxy(), home.clone());
    thread::spawn(move || {
        loop {
            let result = client.follow(None, |run| {
                Ok(proxy.send(Update::Snapshot(run.map(Arc::new)))?)
            });
            if result.is_err() && proxy.send(Update::Offline).is_err() {
                return;
            }
            loop {
                thread::sleep(Duration::from_secs(1));
                if let Ok(next) = Client::discover(&following) {
                    client = next;
                    break;
                }
            }
        }
    });
    let proxy = app.proxy();
    thread::spawn(move || deliver(&home, queue, &proxy));
    app.run()
}

/// Sends what the user typed to the server, off the UI thread. The follower shows the result.
fn deliver(home: &Path, queue: mpsc::Receiver<Command>, proxy: &AppProxy) {
    for command in queue {
        let (retry, result) = match command {
            Command::Start(start) => (
                Some((start.request_id, start.task.clone())),
                Client::discover(home).and_then(|client| client.start(start)),
            ),
            Command::Decide { id, decision } => (
                None,
                Client::discover(home).and_then(|client| client.answer(id, decision)),
            ),
        };
        if let Err(error) = result
            && proxy
                .send(Update::Failed {
                    retry,
                    error: error.to_string(),
                })
                .is_err()
        {
            return;
        }
    }
}

#[derive(Default)]
struct State {
    run: Option<Arc<Run>>,
    updates_open: bool,
    draft_open: bool,
    retry: Option<(Uuid, String)>,
}

impl State {
    fn pending(&self) -> Option<(RunId, Uuid)> {
        let run = self.run.as_ref()?;
        match run.status {
            Status::AwaitingApproval { approval } => Some((run.id, approval)),
            _ => None,
        }
    }
}

/// A message in the conversation. It brightens as it appears, and is readable from its first frame.
struct Part {
    view: View,
    fade: Timeline,
}

impl Part {
    fn new(app: &App, view: View) -> Self {
        let target = view.clone();
        let tween = Tween::new(0.3_f32, 1.0)
            .duration(Duration::from_millis(220))
            .ease(Easing::OutQuad)
            .on_update(move |_, opacity| {
                target.opacity(opacity);
            });
        let fade = Timeline::new(app)
            .autoplay(false)
            .add(Duration::ZERO, tween);
        Self { view, fade }
    }

    fn show(&self, visible: bool) {
        if visible && !self.view.is_visible() {
            self.fade.restart();
        }
        self.view.visible(visible);
    }
}

struct Chat {
    title: Text,
    stamp: Text,
    welcome: Part,
    task: Text,
    task_row: Part,
    first: Part,
    updates_toggle: Text,
    updates: View,
    updates_text: Text,
    second: Part,
    second_bubble: Custom<bubble::Shape>,
    second_text: Text,
    card: Custom<bubble::Shape>,
    card_title: Text,
    card_body: Markdown,
    choices: View,
    decision: Text,
    decision_row: Part,
    third: Part,
    third_text: Text,
    typing: Part,
    /// Ends the typing animation when dropped.
    _pulse: AnimationTick,
    input: Input,
}

impl Chat {
    fn render(&self, state: &State) {
        let run = state.run.as_deref();
        self.welcome.show(run.is_none());
        self.stamp.visible(run.is_some());
        for part in [&self.task_row, &self.first] {
            part.show(run.is_some());
        }
        let Some(run) = run else {
            self.title.set_text("");
            for part in [&self.second, &self.decision_row, &self.third, &self.typing] {
                part.show(false);
            }
            self.input.placeholder("Message dux");
            return;
        };
        let pending = state.pending().is_some();
        let decided = match run.status {
            Status::Approved => Some(true),
            Status::Rejected => Some(false),
            _ => None,
        };
        self.title.set_text(format!("#{}  {}", run.id, run.task));
        self.stamp.set_text(format!(
            "{} workflow · {}",
            run.workflow,
            run.status.label()
        ));
        self.task.set_text(run.task.as_str());

        let count = run.history.len();
        self.updates_toggle.set_text(format!(
            "↳ {count} {} · Ctrl+T to {}",
            if count == 1 { "update" } else { "updates" },
            if state.updates_open { "close" } else { "open" },
        ));
        self.updates.visible(state.updates_open);
        self.updates_text.set_text(run.history.join("\n"));

        self.second.show(!run.draft.is_empty());
        self.second_text.set_text(if pending {
            "The handoff is ready. Approve it?"
        } else if decided.is_some() {
            "The handoff is ready."
        } else {
            "Here is the draft so far."
        });
        self.card_title.set_text(vec![
            "▪ ".fg(AMBER),
            "handoff.md".bold(),
            format!(
                "  {} lines · Ctrl+O to {}",
                run.draft.lines().count(),
                if state.draft_open { "close" } else { "open" },
            )
            .fg(FAINT),
        ]);
        // An open draft takes the row's width, so its Markdown wraps inside the card.
        self.second_bubble
            .grow(if state.draft_open { 1.0 } else { 0.0 });
        self.card.align_self(if state.draft_open {
            Align::Stretch
        } else {
            Align::Start
        });
        self.card_body.visible(state.draft_open);
        if self
            .card_body
            .with_markdown(|shown| shown != run.draft.as_str())
        {
            self.card_body.set_markdown(run.draft.as_str());
        }
        self.choices.visible(pending);

        self.decision_row.show(decided.is_some());
        self.third.show(decided.is_some());
        match decided {
            Some(true) => {
                self.decision.set_text("Approve");
                self.third_text.set_text(vec![
                    "Approved.".bold(),
                    " The handoff is released for export.".into(),
                ]);
            }
            Some(false) => {
                self.decision.set_text("Reject");
                self.third_text.set_text(vec![
                    "Rejected.".bold(),
                    " The handoff will not be exported.".into(),
                ]);
            }
            None => (),
        }
        self.typing.show(!pending && decided.is_none());
        self.input.placeholder(if pending {
            "Reply y to approve or n to reject"
        } else {
            "Message dux"
        });
    }
}

/// Whether a reply answers a pending approval, and how.
fn answer(reply: &str) -> Option<bool> {
    match reply.to_ascii_lowercase().as_str() {
        "y" | "yes" | "approve" => Some(true),
        "n" | "no" | "reject" => Some(false),
        _ => None,
    }
}

/// Where the composer, the send button and the approval buttons put what the user asks for.
struct Outbox {
    input: Input,
    notice: Text,
    state: Rc<RefCell<State>>,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
}

impl Outbox {
    fn post(&self, command: Command) -> bool {
        let sent = self.commands.try_send(command).is_ok();
        if sent {
            self.notice.visible(false);
        } else {
            self.notice
                .set_text("Not sent. dux is still sending your earlier messages.")
                .visible(true);
        }
        sent
    }

    /// Turns the composer's text into one command. A reply to a pending approval answers the
    /// approval the user was shown; anything else starts a new task.
    fn send(&self) {
        let value = self.input.value();
        let text = value.trim();
        if text.is_empty() {
            return;
        }
        let command = {
            let mut state = self.state.borrow_mut();
            match (state.pending(), answer(text)) {
                (Some((id, approval)), Some(allow)) => Command::Decide {
                    id,
                    decision: Decision { approval, allow },
                },
                _ => Command::Start(Start {
                    // Sending the same task again after a failure must not start it twice.
                    request_id: state
                        .retry
                        .take()
                        .filter(|(_, task)| task == text)
                        .map_or_else(Uuid::new_v4, |(id, _)| id),
                    task: text.to_owned(),
                    workflow: self.workflow.clone(),
                }),
            }
        };
        if self.post(command) {
            self.input.set_value("");
        }
    }

    /// Answers the approval on screen, if one is still waiting.
    fn decide(&self, allow: bool) {
        let pending = self.state.borrow().pending();
        if let Some((id, approval)) = pending {
            self.post(Command::Decide {
                id,
                decision: Decision { approval, allow },
            });
        }
    }
}

/// A one-row button. It lightens under the pointer and runs `press` on a click.
fn button(
    app: &App,
    label: Vec<Span<'static>>,
    (rest, hover): (Color, Color),
    press: impl Fn() + 'static,
) -> Custom<bubble::Shape> {
    let tint: Tint = Rc::new(Cell::new(rest));
    let lit = Rc::clone(&tint);
    tinted(app, &tint)
        .shrink(0.0)
        .mouse_pointer(MousePointer::POINTER)
        .child(&Text::new(app, label))
        .on_hover(move |cx, over| {
            lit.set(if over { hover } else { rest });
            cx.request_redraw();
        })
        .on_click(move |_, _| press())
}

fn mount(app: &App, commands: mpsc::SyncSender<Command>, workflow: String) {
    app.set_theme(theme());
    let theme = app.theme();
    let reply = |body: &View| {
        View::new(app).row().padding_edge(Edge::Right, 8).child(
            &shape(app, THEIRS)
                .padding_y(1)
                .shrink(1.0)
                .min_width(0)
                .child(body),
        )
    };
    let bubble = |text: &Text| {
        View::new(app)
            .row()
            .justify(Justify::End)
            .padding_edge(Edge::Left, 8)
            .child(
                &shape(app, MINE)
                    .padding_y(1)
                    .shrink(1.0)
                    .min_width(0)
                    .child(text),
            )
    };

    let title = Text::new(app, "")
        .fg(FAINT)
        .wrap(WrapMode::None)
        .truncate(true)
        .grow(1.0)
        .min_width(0)
        .height(1);
    let status = Text::new(app, "")
        .fg(FAINT)
        .shrink(0.0)
        .align_self(Align::Center);
    let connection = Text::new(app, "○ Connecting")
        .fg(FAINT)
        .wrap(WrapMode::None);
    let side = || {
        View::new(app)
            .row()
            .align_items(Align::Center)
            .gap(1)
            .grow(1.0)
            .width(0)
            .min_width(0)
    };
    let mark = Text::new(app, logo::MINI.spans())
        .wrap(WrapMode::None)
        .shrink(0.0)
        .visible(false);
    let beside = side().child(&title).child(&mark);
    let name = shape(app, THEIRS)
        .shrink(0.0)
        .child(&Text::new(app, "dux".bold()));
    let live = shape(app, THEIRS).shrink(0.0).child(&connection);
    let header = View::new(app)
        .row()
        .align_items(Align::Center)
        .gap(1)
        .shrink(0.0)
        .child(&beside)
        .child(&name)
        .child(&side().justify(Justify::End).child(&live));

    let logo_large = Text::new(app, logo::LARGE.spans()).wrap(WrapMode::None);
    let logo_small = Text::new(app, logo::SMALL.spans()).wrap(WrapMode::None);
    let welcome = View::new(app)
        .gap(1)
        .child(&logo_large)
        .child(&logo_small)
        .child(&reply(
            &View::new(app).child(
                &Markdown::new(app)
                    .colors(MarkdownColors {
                        text: INK,
                        code: theme.accent,
                        code_bg: THEIRS,
                        ..MarkdownColors::from_theme(&theme)
                    })
                    .set_markdown(
                        "**What should we work on?**\n\n\
                     Write the goal, then the steps after semicolons:\n\n\
                     - `Ship a fix; Reproduce the bug; Test the retry`\n\
                     - `Keep tasks alive; Save work locally`",
                    ),
            ),
        ));
    let stamp = Text::new(app, "").fg(FAINT).align_self(Align::Center);
    let task = Text::new(app, "");
    let task_row = bubble(&task);

    let updates_toggle = Text::new(app, "")
        .fg(FAINT)
        .mouse_pointer(MousePointer::POINTER);
    let updates_text = Text::new(app, "").fg(FAINT);
    let updates = View::new(app)
        .row()
        .gap(1)
        .child(&View::new(app).bg(MINE).width(1))
        .child(&updates_text);
    let first = reply(
        &View::new(app)
            .child(&Text::new(app, "On it."))
            .child(&updates_toggle)
            .child(&updates),
    );

    let state = Rc::new(RefCell::new(State::default()));
    let notice = Text::new(app, "")
        .fg(theme.error)
        .margin_x(2)
        .visible(false);
    let input = Input::new(app)
        .max_length(512)
        .colors(INK, THEIRS)
        .focused_colors(INK, THEIRS)
        .placeholder_color(FAINT)
        .grow(1.0)
        .min_width(0);
    let outbox = Rc::new(Outbox {
        input: input.clone(),
        notice: notice.clone(),
        state: Rc::clone(&state),
        commands,
        workflow,
    });

    let second_text = Text::new(app, "");
    let card_title = Text::new(app, "").wrap(WrapMode::None).truncate(true);
    let card_body = Markdown::new(app)
        .colors(MarkdownColors {
            text: INK,
            heading: WHITE,
            code: theme.accent,
            code_bg: THEIRS,
            marker: FAINT,
            ..MarkdownColors::from_theme(&theme)
        })
        .task_markers("☐", "☑")
        .margin_edge(Edge::Top, 1);
    let card = shape(app, MINE)
        .padding_y(1)
        .margin_edge(Edge::Top, 1)
        .align_self(Align::Start)
        .mouse_pointer(MousePointer::POINTER)
        .child(&card_title)
        .child(&card_body);
    let decide = |allow| {
        let outbox = Rc::clone(&outbox);
        move || outbox.decide(allow)
    };
    let choices = View::new(app)
        .row()
        .gap(1)
        .margin_edge(Edge::Top, 1)
        .child(&button(
            app,
            vec!["Approve".fg(CANVAS).bold(), "  y".fg(MINE)],
            (PRESSABLE, WHITE),
            decide(true),
        ))
        .child(&button(
            app,
            vec!["Reject".into(), "  n".fg(FAINT)],
            (MINE, HOVER),
            decide(false),
        ));
    let second_bubble = shape(app, THEIRS)
        .padding_y(1)
        .shrink(1.0)
        .min_width(0)
        .child(&second_text)
        .child(&card);
    let second = View::new(app)
        .child(
            &View::new(app)
                .row()
                .padding_edge(Edge::Right, 8)
                .child(&second_bubble),
        )
        .child(&choices);

    let decision = Text::new(app, "");
    let decision_row = bubble(&decision);
    let third_text = Text::new(app, "");
    let third = reply(&View::new(app).child(&third_text));
    let dots = Custom::new(app, Dots::new(MINE, INK))
        .width(Dots::WIDTH)
        .height(1)
        .shrink(0.0);
    let pulse = dots.on_animation_tick(20.0, {
        let dots = dots.clone();
        move |_, tick| dots.update(|dots| dots.advance(tick.elapsed))
    });
    let typing = reply(
        &View::new(app)
            .row()
            .gap(2)
            .child(&dots)
            .child(&Text::new(app, "dux is typing").fg(FAINT)),
    );

    let body = ScrollBox::new(app)
        .grow(1.0)
        .min_height(0)
        .sticky(true)
        .scrollbars(false)
        .child(
            &View::new(app)
                .gap(1)
                .padding_edge(Edge::Top, 1)
                .child(&welcome)
                .child(&stamp)
                .child(&task_row)
                .child(&first)
                .child(&second)
                .child(&decision_row)
                .child(&third)
                .child(&typing),
        );

    let ready: Tint = Rc::new(Cell::new(MINE));
    let arrow = Text::new(app, "↑").fg(FAINT).bold();
    let send = tinted(app, &ready)
        .padding_x(1)
        .shrink(0.0)
        .mouse_pointer(MousePointer::POINTER)
        .child(&arrow)
        .on_click({
            let outbox = Rc::clone(&outbox);
            move |_, _| outbox.send()
        });
    // The send button lights up once there is something to send.
    input.on_change(move |cx, text| {
        let empty = text.trim().is_empty();
        ready.set(if empty { MINE } else { PRESSABLE });
        arrow.fg(if empty { FAINT } else { CANVAS });
        cx.request_redraw();
    });
    let composer = shape(app, THEIRS)
        .row()
        .align_items(Align::Center)
        .gap(1)
        .shrink(0.0)
        .child(&input)
        .child(&send);
    let conversation = View::new(app)
        .padding_x(2)
        .grow(1.0)
        .min_height(0)
        .min_width(0)
        .child(&header)
        .child(&status)
        .child(&body)
        .child(&notice)
        .child(&composer);
    // The header and the composer flatten to one row when the dev tools leave the chat only a few.
    // A narrow chat gives the title's half of the header to the connection.
    conversation.on_resize(move |_, rect| {
        let space = u16::from(rect.height >= ROOMY);
        for pill in [&name, &live, &composer] {
            pill.padding_y(space);
        }
        beside.grow(if rect.width >= CENTERED { 1.0 } else { 0.0 });
        // The mark beside the name needs the three-row header and the title's half of it.
        mark.visible(space == 1 && rect.width >= CENTERED);
        // The welcome logo takes the largest size that leaves room for the rest of the chat.
        let fits = |logo: &logo::Logo| {
            rect.width >= f32::from(logo.columns + LOGO_CHROME_COLUMNS)
                && rect.height >= f32::from(logo.rows + LOGO_CHROME_ROWS)
        };
        let large = fits(&logo::LARGE);
        logo_large.visible(large);
        logo_small.visible(!large && fits(&logo::SMALL));
    });
    dev_tools::mount(
        app,
        &conversation,
        status,
        &[
            (" Enter ", " send "),
            (" Ctrl+T ", " updates "),
            (" Ctrl+O ", " draft "),
        ],
    );
    app.focus(&input);

    let chat = Rc::new(Chat {
        title,
        stamp,
        welcome: Part::new(app, welcome),
        task,
        task_row: Part::new(app, task_row),
        first: Part::new(app, first),
        updates_toggle: updates_toggle.clone(),
        updates,
        updates_text,
        second: Part::new(app, second),
        second_bubble,
        second_text,
        card: card.clone(),
        card_title,
        card_body,
        choices,
        decision,
        decision_row: Part::new(app, decision_row),
        third: Part::new(app, third),
        third_text,
        typing: Part::new(app, typing),
        _pulse: pulse,
        input,
    });
    chat.render(&state.borrow());
    let toggle = |open: fn(&mut State) -> &mut bool| {
        let (chat, state) = (Rc::clone(&chat), Rc::clone(&state));
        move || {
            let mut state = state.borrow_mut();
            let open = open(&mut state);
            *open = !*open;
            chat.render(&state);
        }
    };
    let (toggle_updates, toggle_draft) = (
        Rc::new(toggle(|state| &mut state.updates_open)),
        Rc::new(toggle(|state| &mut state.draft_open)),
    );
    updates_toggle.on_click({
        let toggle = Rc::clone(&toggle_updates);
        move |_, _| toggle()
    });
    card.on_click({
        let toggle = Rc::clone(&toggle_draft);
        move |_, _| toggle()
    });

    {
        let (chat, state, notice) = (Rc::clone(&chat), Rc::clone(&state), notice);
        let input = outbox.input.clone();
        app.on_message(move |_, update: &Update| match update {
            Update::Offline => {
                connection.set_text("● Reconnecting").fg(theme.warning);
            }
            Update::Failed { retry, error } => {
                notice.set_text(format!("Not sent. {error}")).visible(true);
                if let Some((_, task)) = retry
                    && input.value().is_empty()
                {
                    input.set_value(task);
                }
                state.borrow_mut().retry.clone_from(retry);
            }
            Update::Snapshot(run) => {
                connection.set_text("● Live").fg(theme.success);
                state.borrow_mut().run.clone_from(run);
                chat.render(&state.borrow());
            }
        });
    }

    app.on_key_capture(move |cx, key| {
        if key.matches("enter") {
            outbox.send();
        } else if key.matches("ctrl+t") {
            toggle_updates();
        } else if key.matches("ctrl+o") {
            toggle_draft();
        } else if key.matches("up") {
            body.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            body.scroll_by(0.0, 1.0);
        } else if key.matches("pageup") {
            body.scroll_by(0.0, -10.0);
        } else if key.matches("pagedown") {
            body.scroll_by(0.0, 10.0);
        } else {
            return;
        }
        cx.stop_propagation();
    });
}

#[cfg(test)]
mod tests {
    use super::{Command, Update, mount};
    use dux_protocol::{Run, RunId, Start, Status};
    use opentui::testing::TestApp;
    use std::sync::{Arc, mpsc};
    use uuid::Uuid;

    fn chat(queue: usize) -> (TestApp, mpsc::Receiver<Command>) {
        let app = TestApp::new(80, 30);
        let (commands, sent) = mpsc::sync_channel(queue);
        mount(&app, commands, "solo".into());
        (app, sent)
    }

    fn started(sent: &mpsc::Receiver<Command>) -> Option<Start> {
        match sent.try_recv() {
            Ok(Command::Start(start)) => Some(start),
            _ => None,
        }
    }

    fn show(app: &TestApp, update: Update) {
        app.proxy()
            .send(update)
            .expect("the UI should accept a message");
    }

    fn run(id: i64, status: Status) -> Update {
        Update::Snapshot(Some(Arc::new(Run {
            id: RunId(id),
            task: "Keep progress".into(),
            history: vec!["Task accepted".into(), "Draft ready for approval".into()],
            workflow: "solo".into(),
            status,
            draft: "# Keep progress\n\n- [ ] Save".into(),
        })))
    }

    #[test]
    fn welcome_logo_fits_the_terminal_and_leaves_when_a_run_arrives() {
        const LARGE_ROW: &str = "▄▟████████████▙▄   ▐████▘";
        const SMALL_ROW: &str = "▗███▀▀▀█▙▐█▌";
        const MINI_ROW: &str = "▄▛▜█▘";
        let (app, _sent) = chat(8);
        app.resize(80, 44);
        let screen = app.text();
        assert!(screen.contains(LARGE_ROW), "{screen}");
        assert!(screen.contains("What should we work on?"), "{screen}");

        app.resize(80, 30);
        let screen = app.text();
        assert!(screen.contains(SMALL_ROW), "{screen}");
        assert!(!screen.contains(LARGE_ROW), "{screen}");
        assert!(screen.contains(MINI_ROW), "{screen}");
        assert!(screen.contains("What should we work on?"), "{screen}");

        app.resize(60, 20);
        let screen = app.text();
        assert!(!screen.contains(SMALL_ROW), "{screen}");
        assert!(!screen.contains(MINI_ROW), "{screen}");
        assert!(screen.contains("What should we work on?"), "{screen}");

        app.resize(80, 30);
        show(&app, run(7, Status::Drafted));
        let screen = app.text();
        assert!(!screen.contains(SMALL_ROW), "{screen}");
        assert!(screen.contains(MINI_ROW), "{screen}");
        assert!(screen.contains("Keep progress"), "{screen}");
    }

    #[test]
    fn a_reply_answers_the_approval_on_screen_and_the_chat_survives_a_disconnect() {
        let (app, sent) = chat(8);
        let approval = Uuid::new_v4();
        show(&app, run(7, Status::Drafted));
        let screen = app.text();
        assert!(screen.contains("#7  Keep progress"), "{screen}");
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
        assert!(screen.contains("Live"), "{screen}");
        assert!(!screen.contains("Approve it?"), "{screen}");
    }

    #[test]
    fn a_message_starts_a_task_and_a_failed_one_is_retried_under_the_same_request() {
        let (app, sent) = chat(8);
        show(&app, Update::Snapshot(None));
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
                retry: Some((start.request_id, start.task)),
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
        assert!(screen.contains("Ctrl+O to close"), "{screen}");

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
    fn a_long_title_is_cut_short_and_leaves_the_name_centered() {
        for width in [80, 96, 97] {
            let app = TestApp::new(width, 30);
            let (commands, _sent) = mpsc::sync_channel(8);
            mount(&app, commands, "solo".into());
            let before = find(&app, "dux").0;
            assert!(before.abs_diff(width / 2) <= 2, "{}", app.text());
            show(
                &app,
                Update::Snapshot(Some(Arc::new(Run {
                    id: RunId(1),
                    task: "Keep tasks alive; Save work locally; Verify the result twice".repeat(2),
                    history: Vec::new(),
                    workflow: "solo".into(),
                    status: Status::Drafted,
                    draft: String::new(),
                }))),
            );
            assert_eq!(find(&app, "dux").0, before, "{}", app.text());
            assert!(app.render().row(1).contains("#1  Keep"), "{}", app.text());
        }
    }

    #[test]
    fn the_send_button_sends_what_the_composer_holds() {
        let (app, sent) = chat(8);
        let (x, y) = find(&app, "↑");
        app.click(x, y);
        assert!(
            sent.try_recv().is_err(),
            "an empty message must not be sent"
        );
        app.type_text("Fix login");
        app.click(x, y);
        let start = started(&sent).expect("the task must be sent");
        assert_eq!(start.task, "Fix login");
    }

    #[test]
    fn f12_toggles_dev_tools_and_typing_leaves_them_closed() {
        let (app, _sent) = chat(8);
        let screen = app.text();
        assert!(screen.contains("F12"), "{screen}");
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
        mount(&app, commands, "solo".into());
        app.press("f12");
        let wide = app.render();
        assert!(wide.row(1).contains("dux"), "{}", app.text());
        assert!(wide.row(0).contains("Dev Tools"));

        app.resize(42, 18);
        let compact = app.render();
        assert!(compact.row(0).contains("Dev Tools"));
        assert!(compact.row(12).contains("dux"), "{}", app.text());
        assert!(compact.row(17).contains("quit"));
        assert!(app.debug_overlay().is_some());

        app.resize(42, 17);
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Need 42 × 18"));
        app.resize(32, 24);
        app.press("f12");
        let small = app.text();
        assert!(!small.contains("Performance"));
        assert!(small.contains("Need 42 × 18"));
        assert!(small.contains("quit"));
        app.resize(80, 24);
        assert!(!app.text().contains("Need 42 × 18"));
        assert!(app.debug_overlay().is_none());
    }

    #[test]
    fn activity_follows_updates_even_while_closed_and_preserves_the_chat() {
        let (app, _sent) = chat(8);
        let none = || Update::Snapshot(None);
        show(&app, none());
        app.press("f12");
        app.press("right");
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Live · No runs"));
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
        mount(&app, commands, "solo".into());
        app.press("f12");
        app.press("right");
        for _ in 0..10 {
            show(&app, Update::Snapshot(None));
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
