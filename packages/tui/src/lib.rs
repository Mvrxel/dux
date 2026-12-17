mod activity;
mod bubble;
mod chatgpt;
mod dev_tools;

use bubble::{Dots, Tint, shape, tinted};
mod session;
use dux_protocol::{ActivityKind, Decision, Entry, RunId, SpaceSnapshot, Start, Status, Steer};
use opentui::{
    prelude::{
        Align, AnimationTick, App, Color, Container, Custom, Easing, Edge, Input, Justify,
        Markdown, MousePointer, ScrollBox, Span, Stylize, Text, Theme, Timeline, Tween, View,
        Widget, WrapMode,
    },
    widget::MarkdownColors,
};
pub use session::watch;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, mpsc},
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
    Snapshot(Arc<SpaceSnapshot>, bool),
    Offline,
    Failed {
        retry: Option<Retry>,
        navigation: bool,
        error: String,
    },
}

#[derive(Clone)]
struct Retry {
    space: i64,
    target: Option<RunId>,
    request: Uuid,
    text: String,
}

enum Command {
    Start(i64, Start),
    Decide { id: RunId, decision: Decision },
    Steer { space: i64, id: RunId, input: Steer },
    Switch(String),
    Focus { space: i64, id: Option<RunId> },
}

#[derive(Default)]
struct State {
    space: i64,
    snapshot: Option<Arc<SpaceSnapshot>>,
    navigating: bool,
    updates_open: bool,
    draft_open: bool,
    reply: Option<RunId>,
    retry: Option<Retry>,
}

impl State {
    fn current(&self) -> Option<&Entry> {
        self.snapshot.as_ref()?.entries.last()
    }

    fn pending(&self) -> Option<(RunId, Uuid)> {
        let run = &self.current()?.run;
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
    activity: activity::Activity,
    earlier: activity::Transcript,
    context: Text,
    target: Text,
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
        let page = state.snapshot.as_deref();
        let name = page.map_or("default", |p| p.space.name.as_str());
        let pinned = page.is_some_and(|p| p.focus.is_some());
        self.context.set_text(if pinned {
            format!("{name} · Ctrl+L latest")
        } else {
            name.to_string()
        });
        self.target.visible(state.reply.is_some());
        if let Some(id) = state.reply {
            self.target
                .set_text(format!("↳ Steering #{}  ·  Esc to cancel", id));
        }
        self.activity.render(state);
        self.earlier.render(state);
        let entry = state.current();
        let run = entry.map(|entry| &entry.run);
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
            self.input.placeholder("/ ChatGPT · /spaces");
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
        let follow_ups = entry.map_or_else(String::new, activity::follow_ups);
        self.task.set_text(format!("{}{follow_ups}", run.task));

        let count = run.history.len();
        self.updates_toggle.set_text(format!(
            "↳ {count} {} · Ctrl+T to {}",
            if count == 1 { "update" } else { "updates" },
            if state.updates_open { "close" } else { "open" },
        ));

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
        self.input.placeholder(if state.reply.is_some() {
            "Add a step to this task"
        } else if pending {
            "Reply y to approve or n to reject"
        } else {
            "/ ChatGPT · /spaces"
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

    fn view(&self, command: Command) -> bool {
        let mut state = self.state.borrow_mut();
        if state.navigating || !self.input.value().is_empty() {
            self.notice
                .set_text("Finish your message before switching.")
                .visible(true);
            return false;
        }
        state.navigating = self.post(command);
        state.navigating
    }

    fn browse(&self, direction: i8) {
        let (space, id) = {
            let state = self.state.borrow();
            let Some(page) = state.snapshot.as_ref() else {
                return;
            };
            let focus = match direction {
                -1 => page
                    .entries
                    .iter()
                    .rev()
                    .nth(1)
                    .map(|e| e.run.id)
                    .or(page.previous),
                1 => page.next,
                _ => None,
            };
            if direction != 0 && focus.is_none() {
                return;
            }
            (page.space.id, focus)
        };
        self.view(Command::Focus { space, id });
    }

    fn send(&self) {
        let value = self.input.value();
        let text = value.trim();
        if text.is_empty() {
            return;
        }
        let state = self.state.borrow();
        if state.navigating {
            self.notice
                .set_text("Opening space… Send again when ready.")
                .visible(true);
            return;
        }
        let space = state.space;
        let request_id = state
            .retry
            .as_ref()
            .filter(|r| r.space == space && r.target == state.reply && r.text == text)
            .map_or_else(Uuid::new_v4, |r| r.request);
        let command = match (state.reply, state.pending(), answer(text)) {
            (Some(id), _, _) => Command::Steer {
                space,
                id,
                input: Steer {
                    request_id,
                    text: text.into(),
                },
            },
            (None, Some((id, approval)), Some(allow)) => Command::Decide {
                id,
                decision: Decision { approval, allow },
            },
            _ => Command::Start(
                space,
                Start {
                    request_id,
                    task: text.into(),
                    workflow: self.workflow.clone(),
                },
            ),
        };
        let latest = matches!(command, Command::Start(..))
            && state.snapshot.as_ref().is_some_and(|p| p.focus.is_some());
        drop(state);
        if self.post(command) {
            self.input.set_value("");
            let mut state = self.state.borrow_mut();
            state.retry = None;
            state.reply = None;
            drop(state);
            if latest {
                self.browse(0);
            }
        }
    }

    /// Answers the approval on screen, if one is still waiting.
    fn decide(&self, allow: bool) {
        if self.state.borrow().navigating {
            return;
        }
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

fn mount(
    app: &App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
) -> mpsc::Receiver<chatgpt::Command> {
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
    let context = Text::new(app, "default")
        .fg(theme.accent)
        .truncate(true)
        .wrap(WrapMode::None)
        .min_width(0)
        .shrink(1.0);
    let beside = side().child(&title);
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
        .child(&side().justify(Justify::End).child(&context).child(&live));

    let welcome = reply(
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
                     - `Keep tasks alive; Save work locally`\n\n\
                     Use `/spaces` to switch or `/space qa` to create a space.",
                ),
        ),
    );
    let stamp = Text::new(app, "").fg(FAINT).align_self(Align::Center);
    let task = Text::new(app, "");
    let task_row = bubble(&task);

    let updates_toggle = Text::new(app, "")
        .fg(FAINT)
        .mouse_pointer(MousePointer::POINTER);
    let activity = activity::Activity::new(app);
    let target = Text::new(app, "").fg(theme.accent).visible(false);
    let first = reply(
        &View::new(app)
            .child(&Text::new(app, "On it."))
            .child(&updates_toggle),
    );

    let state = Rc::new(RefCell::new(State {
        space,
        ..State::default()
    }));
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

    let earlier = activity::Transcript::new(app, &outbox);
    context.mouse_pointer(MousePointer::POINTER).on_click({
        let outbox = Rc::clone(&outbox);
        move |_, _| {
            outbox.browse(0);
            outbox.input.focus();
        }
    });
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
                .child(&earlier.view)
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
        .child(&arrow);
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
    let chat_body = View::new(app)
        .grow(1.0)
        .min_height(0)
        .gap(1)
        .child(
            &View::new(app)
                .grow(1.0)
                .min_width(0)
                .min_height(0)
                .child(&body)
                .child(&notice)
                .child(&target)
                .child(&composer),
        )
        .child(&activity.view);
    activity.layout(&chat_body);
    let conversation = View::new(app)
        .padding_x(2)
        .grow(1.0)
        .min_height(0)
        .min_width(0)
        .child(&header)
        .child(&status)
        .child(&chat_body);
    // The header and the composer flatten to one row when the dev tools leave the chat only a few.
    // A narrow chat gives the title's half of the header to the connection.
    conversation.on_resize(move |_, rect| {
        let space = u16::from(rect.height >= ROOMY);
        for pill in [&name, &live, &composer] {
            pill.padding_y(space);
        }
        beside.grow(if rect.width >= CENTERED { 1.0 } else { 0.0 });
    });
    dev_tools::mount(
        app,
        &conversation,
        status,
        &[
            (" Enter ", " send "),
            (" Ctrl+T ", " activity "),
            (" Ctrl+O ", " draft "),
        ],
    );
    let accounts = chatgpt::mount(app, &conversation, &chat_body, &input, Rc::clone(&outbox));
    app.focus(&input);

    let chat = Rc::new(Chat {
        title,
        stamp,
        welcome: Part::new(app, welcome),
        task,
        task_row: Part::new(app, task_row),
        first: Part::new(app, first),
        updates_toggle: updates_toggle.clone(),
        activity,
        earlier,
        context,
        target,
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
    send.on_click({
        let outbox = Rc::clone(&outbox);
        let chat = Rc::clone(&chat);
        move |_, _| {
            outbox.send();
            outbox.input.focus();
            chat.render(&outbox.state.borrow());
        }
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
        let input = outbox.input.clone();
        move |_, _| {
            toggle();
            input.focus();
        }
    });
    card.on_click({
        let toggle = Rc::clone(&toggle_draft);
        let input = outbox.input.clone();
        move |_, _| {
            toggle();
            input.focus();
        }
    });

    {
        let (chat, state, notice) = (Rc::clone(&chat), Rc::clone(&state), notice);
        let input = outbox.input.clone();
        let scroll = body.clone();
        app.on_message(move |_, update: &Update| match update {
            Update::Offline => {
                connection.set_text("● Reconnecting").fg(theme.warning);
            }
            Update::Failed {
                retry,
                navigation,
                error,
            } => {
                let mut state = state.borrow_mut();
                if *navigation {
                    state.navigating = false;
                }
                notice.set_text(format!("Not sent. {error}")).visible(true);
                if let Some(retry) = retry
                    && state.space == retry.space
                {
                    if input.value().is_empty() {
                        input.set_value(&retry.text);
                        state.reply = retry.target;
                    }
                    state.retry = Some(retry.clone());
                }
                chat.render(&state);
            }
            Update::Snapshot(page, switched) => {
                connection.set_text("● Live").fg(theme.success);
                let mut state = state.borrow_mut();
                if state.current().map(|e| e.run.id) != page.entries.last().map(|e| e.run.id) {
                    state.draft_open = false;
                }
                if *switched {
                    if state.space != page.space.id {
                        state.updates_open = false;
                        state.retry = None;
                    }
                    state.navigating = false;
                    state.reply = None;
                    state.draft_open = false;
                    notice.visible(false);
                }
                state.space = page.space.id;
                state.snapshot = Some(Arc::clone(page));
                chat.render(&state);
                if *switched {
                    scroll.scroll_to_bottom();
                    chat.activity.latest();
                }
            }
        });
    }

    app.on_key_capture(move |cx, key| {
        if !chat_body.is_visible() {
            return;
        }
        if key.matches("enter") {
            outbox.send();
        } else if key.matches("ctrl+p") {
            outbox.browse(-1);
        } else if key.matches("ctrl+n") {
            outbox.browse(1);
        } else if key.matches("ctrl+l") {
            outbox.browse(0);
        } else if key.matches("ctrl+r") {
            let mut state = state.borrow_mut();
            if !state.navigating
                && let Some(entry) = state.current()
                && !matches!(entry.run.status, Status::Approved | Status::Rejected)
            {
                state.reply = Some(entry.run.id);
                outbox.input.focus();
            }
        } else if key.matches("esc") && state.borrow().reply.is_some() {
            state.borrow_mut().reply = None;
        } else if key.matches("esc") && state.borrow().updates_open {
            toggle_updates();
        } else if key.matches("pageup") && state.borrow().updates_open {
            chat.activity.scroll(-8.0);
        } else if key.matches("pagedown") && state.borrow().updates_open {
            chat.activity.scroll(8.0);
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
        if key.matches("ctrl+r") || key.matches("esc") || key.matches("enter") {
            chat.render(&state.borrow());
        }
        cx.stop_propagation();
    });
    accounts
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
            draft: "# Keep progress\n\n- [ ] Save".into(),
        }))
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
            mount(&app, commands, "solo".into(), 1);
            let before = find(&app, "dux").0;
            assert!(before.abs_diff(width / 2) <= 2, "{}", app.text());
            show(
                &app,
                snapshot(Some(Run {
                    id: RunId(1),
                    task: "Keep tasks alive; Save work locally; Verify the result twice".repeat(2),
                    history: Vec::new(),
                    workflow: "solo".into(),
                    status: Status::Drafted,
                    draft: String::new(),
                })),
            );
            assert_eq!(find(&app, "dux").0, before, "{}", app.text());
            assert!(
                app.render().row(1).contains("#1  Keep tasks"),
                "{}",
                app.text()
            );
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
        mount(&app, commands, "solo".into(), 1);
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
        let none = || snapshot(None);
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
        mount(&app, commands, "solo".into(), 1);
        app.press("f12");
        app.press("right");
        for _ in 0..10 {
            show(&app, snapshot(None));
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
