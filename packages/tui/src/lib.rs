mod activity;
mod art;
mod bubble;
mod chatgpt;
mod code;
mod dev_tools;
mod session;
mod settings;
mod theme;

use bubble::{Dots, shape};
use dux_protocol::{
    ActivityKind, Control, Decision, Entry, Prompt, RunId, SpaceSnapshot, Start, Status, Steer,
};
use opentui::{
    prelude::{
        Align, Alignment, AnimationTick, App, Container, Custom, Easing, Edge, Input, Justify,
        Length, Markdown, MousePointer, Overflow, ScrollBox, Stylize, Text, Theme, Timeline, Tween,
        View, Widget, WrapMode,
    },
    widget::MarkdownColors,
};
pub use session::watch;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Duration,
};
use theme::{Profile, Styles};
use uuid::Uuid;

const EXAMPLE: &str = "Ship a fix; Reproduce the bug; Test the retry";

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
    skill: Option<String>,
    space: i64,
    target: Option<RunId>,
    request: Uuid,
    text: String,
}

enum Command {
    Start(i64, Start),
    Prompt(i64, Prompt),
    Cancel(i64, RunId, Control),
    Resume(i64, RunId, Control),
    Decide { id: RunId, decision: Decision },
    Steer { space: i64, id: RunId, input: Steer },
    Switch(String),
    Focus { space: i64, id: Option<RunId> },
}

#[derive(Default)]
struct State {
    model: Option<String>,
    skill: Option<String>,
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
    welcome: View,
    example: View,
    body: ScrollBox,
    task: Text,
    answer: Text,
    updates_toggle: Text,
    activity: activity::Activity,
    earlier: activity::Transcript,
    context: Text,
    target: Text,
    handoff: Part,
    handoff_text: Text,
    card: Custom<bubble::Shape>,
    card_title: Text,
    card_body: Markdown,
    operation: Text,
    choices: View,
    decision: Text,
    decision_row: Part,
    result: Part,
    result_text: Text,
    typing: Part,
    /// Ends the typing animation when dropped.
    _pulse: AnimationTick,
    input: Input,
}

impl Chat {
    fn render_history(&self, state: &State, theme: Theme) {
        self.activity.render(state, theme);
        self.earlier.render(state, theme);
    }

    fn render(&self, state: &State, theme: Theme) {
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
        self.render_history(state, theme);
        let entry = state.current();
        let run = entry.map(|entry| &entry.run);
        self.welcome.visible(page.is_some() && run.is_none());
        self.example.visible(page.is_some() && run.is_none());
        self.body.visible(run.is_some());
        let pending = state.pending().is_some();
        self.input
            .placeholder(placeholder(self.input.rect().width, state));
        let Some(run) = run else {
            self.title.set_text("");
            return;
        };
        let decided = match run.status {
            Status::Approved => Some(true),
            Status::Rejected => Some(false),
            _ => None,
        };
        self.title.set_text(format!(
            "#{}  {}  ·  {}",
            run.id,
            run.workflow,
            run.status.label()
        ));
        let follow_ups = entry.map_or_else(String::new, activity::follow_ups);
        self.task.set_text(format!("{}{follow_ups}", run.task));

        let count = entry.map_or(run.history.len(), |e| {
            e.activity.len().max(run.history.len())
        });
        self.updates_toggle.set_text(format!(
            "{}  {count} {}    Ctrl+T",
            if state.updates_open { "▾" } else { "▸" },
            if count == 1 { "update" } else { "updates" },
        ));

        self.handoff.show(!run.draft.is_empty());
        let effect = pending && run.chat.is_some();
        let expanded = state.draft_open;
        self.handoff_text.set_text(if effect {
            "Inspect the requested operation before approving."
        } else if pending {
            "The handoff is ready. Approve it?"
        } else if decided.is_some() {
            "The handoff is ready."
        } else {
            "Here is the draft so far."
        });
        self.card_title.set_text(vec![
            if state.draft_open { "▾  " } else { "▸  " }.into(),
            if effect { "Operation" } else { "handoff.md" }.bold(),
            format!("  {} lines    Ctrl+O", run.draft.lines().count()).into(),
        ]);
        self.card.align_self(if state.draft_open {
            Align::Stretch
        } else {
            Align::Start
        });

        self.operation.visible(expanded && effect);
        self.card_body.visible(expanded && !effect);
        if effect {
            self.operation.set_text(run.draft.as_str());
        } else if self
            .card_body
            .with_markdown(|shown| shown != run.draft.as_str())
        {
            self.card_body.set_markdown(run.draft.as_str());
        }
        self.choices.visible(pending);

        self.decision_row.show(decided.is_some());
        self.result.show(decided.is_some());
        match decided {
            Some(true) => {
                self.decision.set_text("Approve");
                self.result_text.set_text(vec![
                    "Approved.".bold(),
                    " The handoff is released for export.".into(),
                ]);
            }
            Some(false) => {
                self.decision.set_text("Reject");
                self.result_text.set_text(vec![
                    "Rejected.".bold(),
                    " The handoff will not be exported.".into(),
                ]);
            }
            None => (),
        }
        let answer = run.chat.as_ref().map_or_else(String::new, |chat| {
            let mut answer = chat.answer().to_owned();
            if let Some(reason) = &chat.error {
                if !answer.is_empty() {
                    answer.push_str("\n\n");
                }
                answer.push_str(reason);
            }
            answer
        });
        self.answer.visible(!answer.is_empty()).set_text(answer);
        self.typing.show(if run.chat.is_some() {
            run.status == Status::Generating
        } else {
            !pending && decided.is_none()
        });
    }
}

fn placeholder(width: f32, state: &State) -> &'static str {
    if state.reply.is_some() {
        return if state
            .current()
            .is_some_and(|entry| entry.run.chat.is_some())
        {
            "Update this task"
        } else {
            "Add a step to this task"
        };
    }
    match (state.pending().is_some(), width < 38.0) {
        (true, true) => "y approve n reject",
        (true, false) => "Reply y to approve or n to reject",
        (false, true) => "Task · / commands",
        (false, false) => "Describe a task or type / for commands",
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
    arrow: Text,
    notice: Text,
    mode: Text,
    state: Rc<RefCell<State>>,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
}

fn style_arrow(theme: Theme, arrow: &Text, value: &str) {
    if value.trim().is_empty() {
        arrow.fg(theme.muted).bg(theme.highlight_bg);
    } else {
        arrow.fg(theme.background).bg(theme.foreground);
    }
}

impl Outbox {
    fn select_model(&self, name: &str) {
        let model = (name != "off").then(|| name.to_owned());
        let mut state = self.state.borrow_mut();
        if model.is_none() {
            state.skill = None;
        }
        state.model = model;
        self.show_mode(&state);
    }

    fn show_mode(&self, state: &State) {
        if let Some(model) = &state.model {
            let skill = state
                .skill
                .as_ref()
                .map_or_else(String::new, |s| format!(" · {s}"));
            self.mode.visible(true).set_text(format!(
                "ChatGPT · {model}{skill}   /model off for local tasks"
            ));
        } else {
            self.mode.visible(false);
        }
    }

    fn set_input(&self, app: &App, value: &str) {
        self.input.set_value(value);
        style_arrow(app.theme(), &self.arrow, value);
    }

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

    fn send(&self, app: &App) {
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
        let command = match (state.reply, state.pending(), answer(text), &state.model) {
            (Some(id), _, _, _) => Command::Steer {
                space,
                id,
                input: Steer {
                    request_id,
                    text: text.into(),
                },
            },
            (None, Some((id, approval)), Some(allow), _) => Command::Decide {
                id,
                decision: Decision { approval, allow },
            },
            (_, _, _, Some(model)) => Command::Prompt(
                space,
                Prompt {
                    request_id,
                    model: model.clone(),
                    skills: state.skill.iter().cloned().collect(),
                    text: text.to_owned(),
                },
            ),
            _ => Command::Start(
                space,
                Start {
                    request_id,
                    task: text.into(),
                    workflow: self.workflow.clone(),
                },
            ),
        };
        let uses_skill = matches!(command, Command::Prompt(..));
        let latest = matches!(command, Command::Start(..) | Command::Prompt(..))
            && state.snapshot.as_ref().is_some_and(|p| p.focus.is_some());
        drop(state);
        if self.post(command) {
            self.set_input(app, "");
            let mut state = self.state.borrow_mut();
            state.retry = None;
            if uses_skill {
                state.skill = None;
                self.show_mode(&state);
            }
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

fn button(
    app: &App,
    styles: &Styles,
    approve: bool,
    press: impl Fn() + 'static,
) -> Custom<bubble::Shape> {
    let fill = move |t: Theme| {
        if approve {
            t.foreground
        } else {
            t.highlight_bg
        }
    };
    let label = Text::new(app, "");
    styles.bind(&label, move |label, t| {
        label.set_text(if approve {
            vec!["Approve".fg(t.background).bold(), "  y".fg(t.highlight_bg)]
        } else {
            vec!["Reject".fg(t.foreground), "  n".fg(t.muted)]
        });
    });
    let button = Custom::new(app, bubble::Shape(fill(app.theme())))
        .padding_x(2)
        .shrink(0.0)
        .mouse_pointer(MousePointer::POINTER)
        .child(&label)
        .on_click(move |_, _| press());
    styles.bind(&button, move |button, t| button.update(|b| b.0 = fill(t)));
    let target = button.clone();
    button.on_hover(move |cx, over| {
        use opentui::animation::Interpolate;
        let t = cx.theme();
        let base = fill(t);
        target.update(|b| {
            b.0 = if over {
                base.interpolate(&t.accent, 0.3)
            } else {
                base
            }
        });
    })
}

#[cfg(test)]
fn mount(
    app: &App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
) -> mpsc::Receiver<chatgpt::Command> {
    mount_with_profile(app, commands, workflow, space, Profile::default())
}

fn mount_with_profile(
    app: &App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
    profile: Profile,
) -> mpsc::Receiver<chatgpt::Command> {
    let colors = profile.colors(app, profile.current());
    app.set_theme(colors.ui);
    let styles = Rc::new(Styles::default());
    let bubble = |text: &Text| {
        View::new(app)
            .row()
            .justify(Justify::End)
            .padding_edge(Edge::Left, 8)
            .child(
                &shape(app, &styles, |t| t.highlight_bg)
                    .padding_y(1)
                    .shrink(1.0)
                    .min_width(0)
                    .child(text),
            )
    };

    let title = styles
        .muted(app, "")
        .wrap(WrapMode::None)
        .truncate(true)
        .grow(1.0)
        .min_width(0)
        .height(1);
    let status = styles.muted(app, "").shrink(0.0).align_self(Align::Center);
    let connection = Text::new(app, "Connecting…")
        .align_self(Align::Center)
        .shrink(0.0);
    styles.bind(&connection, |text, t| {
        text.fg(t.warning);
    });
    let brand = Text::new(app, "░▒▓").shrink(0.0);
    let settings = Text::new(app, "")
        .shrink(0.0)
        .selectable(false)
        .mouse_pointer(MousePointer::POINTER);
    styles.bind(&settings, |text, t| {
        text.set_text(vec!["Settings".fg(t.foreground), "  F2".fg(t.muted)]);
    });
    let context = Text::new(app, "")
        .truncate(true)
        .wrap(WrapMode::None)
        .max_width(Length::Percent(35.0))
        .min_width(0);
    styles.bind(&context, |text, t| {
        text.fg(t.accent);
    });
    let header = View::new(app)
        .row()
        .align_items(Align::Center)
        .gap(1)
        .shrink(0.0)
        .child(&brand)
        .child(&styles.text(app, "dux".bold()).shrink(0.0))
        .child(&context)
        .child(&title)
        .child(&settings);
    let banner = Custom::new(
        app,
        art::Banner {
            palette: colors,
            landscape: true,
        },
    )
    .width(Length::Percent(100.0))
    .max_width(92)
    .align_self(Align::Center);
    let welcome = View::new(app).visible(false).child(&banner).child(
        &styles
            .text(app, "What should we work on?")
            .bold()
            .align(Alignment::Center),
    );
    let task = styles.text(app, "");
    let answer = styles.text(app, "").visible(false);
    let task_row = bubble(&task);

    let updates_toggle = styles.muted(app, "").mouse_pointer(MousePointer::POINTER);
    let activity = activity::Activity::new(app, &styles);
    let target = Text::new(app, "").margin_x(2).visible(false);
    styles.bind(&target, |text, t| {
        text.fg(t.accent);
    });
    let state = Rc::new(RefCell::new(State {
        space,
        ..State::default()
    }));
    let notice = Text::new(app, "").margin_x(2).visible(false);
    styles.bind(&notice, |text, t| {
        text.fg(t.error);
    });
    let input = styles.input(app).max_length(512).grow(1.0).min_width(0);
    let arrow = Text::new(app, " ↑ ").bold().selectable(false);
    styles.bind(&arrow, {
        let input = input.clone();
        move |arrow, t| style_arrow(t, arrow, &input.value())
    });
    input.on_change({
        let arrow = arrow.clone();
        move |cx, value| style_arrow(cx.theme(), &arrow, value)
    });
    let mode = styles.muted(app, "").margin_x(2).visible(false);
    let outbox = Rc::new(Outbox {
        mode: mode.clone(),
        arrow: arrow.clone(),
        input: input.clone(),
        notice: notice.clone(),
        state: Rc::clone(&state),
        commands,
        workflow,
    });

    let handoff_text = styles.text(app, "");
    let card_title = styles.text(app, "").wrap(WrapMode::None).truncate(true);
    let card_body = Markdown::new(app)
        .task_markers("☐", "☑")
        .margin_edge(Edge::Top, 1);
    styles.bind(&card_body, |body, t| {
        body.colors(MarkdownColors {
            text: t.foreground,
            heading: t.foreground,
            code: t.accent,
            code_bg: t.surface,
            marker: t.muted,
            ..MarkdownColors::from_theme(&t)
        });
    });
    let operation = styles.text(app, "").wrap(WrapMode::Char);
    let card = shape(app, &styles, |t| t.surface)
        .padding_y(1)
        .margin_edge(Edge::Top, 1)
        .align_self(Align::Start)
        .mouse_pointer(MousePointer::POINTER)
        .child(&card_title)
        .child(&card_body)
        .child(&operation);
    let decide = |allow| {
        let outbox = Rc::clone(&outbox);
        move || outbox.decide(allow)
    };
    let choices = View::new(app)
        .row()
        .gap(1)
        .margin_edge(Edge::Top, 1)
        .child(&button(app, &styles, true, decide(true)))
        .child(&button(app, &styles, false, decide(false)));
    let handoff = View::new(app)
        .child(&handoff_text)
        .child(&card)
        .child(&choices);

    let decision = styles.text(app, "");
    let decision_row = bubble(&decision);
    let result_text = styles.text(app, "");
    let result = View::new(app).child(&result_text);
    let dots = Custom::new(app, Dots::new(colors.ui.highlight_bg, colors.ui.foreground))
        .width(Dots::WIDTH)
        .height(1)
        .shrink(0.0);
    styles.bind(&dots, |dots, t| dots.update(|dots| dots.recolor(t)));
    let pulse = dots.on_animation_tick(20.0, {
        let dots = dots.clone();
        move |_, tick| dots.update(|dots| dots.advance(tick.elapsed))
    });
    let typing = View::new(app)
        .row()
        .gap(2)
        .child(&dots)
        .child(&styles.muted(app, "dux is typing"));

    let earlier = activity::Transcript::new(app, &outbox, &styles);
    context.mouse_pointer(MousePointer::POINTER).on_click({
        let outbox = Rc::clone(&outbox);
        move |_, _| {
            outbox.browse(0);
            outbox.input.focus();
        }
    });
    let body = ScrollBox::new(app)
        .visible(false)
        .grow(1.0)
        .min_height(0)
        .sticky(true)
        .scrollbars(false)
        .child(
            &View::new(app)
                .gap(1)
                .padding_edge(Edge::Top, 1)
                .child(&earlier.view)
                .child(&task_row)
                .child(&updates_toggle.align_self(Align::Start))
                .child(&answer)
                .child(&handoff)
                .child(&decision_row)
                .child(&result)
                .child(&typing),
        );

    let send = View::new(app)
        .shrink(0.0)
        .mouse_pointer(MousePointer::POINTER)
        .child(&arrow);
    let prompt = Text::new(app, "›").bold().shrink(0.0);
    let composer = shape(app, &styles, |t| t.surface)
        .row()
        .align_items(Align::Center)
        .gap(1)
        .shrink(0.0)
        .child(&prompt)
        .child(&input)
        .child(&send);
    input.on_resize({
        let input = input.clone();
        let state = Rc::clone(&state);
        move |_, rect| {
            input.placeholder(placeholder(rect.width, &state.borrow()));
        }
    });
    let sample = styles.muted(app, EXAMPLE).selectable(false);
    let example = View::new(app)
        .row()
        .gap(2)
        .align_self(Align::Center)
        .child(&styles.text(app, "Try").selectable(false))
        .child(&sample)
        .overflow(Overflow::Hidden)
        .visible(false)
        .mouse_pointer(MousePointer::POINTER)
        .on_hover(move |cx, over| {
            sample.fg(if over {
                cx.theme().foreground
            } else {
                cx.theme().muted
            });
        })
        .on_click({
            let input = input.clone();
            move |_, _| {
                if input.value().is_empty() {
                    input.insert(EXAMPLE).focus();
                }
            }
        });
    let column = View::new(app)
        .width(Length::Percent(100.0))
        .align_self(Align::Center)
        .justify(Justify::Center)
        .grow(1.0)
        .min_height(0)
        .child(&welcome)
        .child(&body)
        .child(&mode)
        .child(&notice)
        .child(&target)
        .child(&composer)
        .child(&example);
    let chat_frame = View::new(app)
        .grow(1.0)
        .min_width(0)
        .min_height(0)
        .child(&column);
    let area = View::new(app)
        .grow(1.0)
        .min_height(0)
        .gap(1)
        .child(&chat_frame)
        .child(&activity.view);
    activity.layout(&area);
    let chat_body = View::new(app)
        .grow(1.0)
        .min_height(0)
        .child(&header)
        .child(&connection)
        .child(&area);
    let conversation = View::new(app)
        .padding_x(2)
        .grow(1.0)
        .min_height(0)
        .min_width(0)
        .child(&status)
        .child(&chat_body);
    let pattern = brand.clone();
    chat_body.on_resize(move |_, rect| {
        pattern.visible(rect.width >= 34.0);
        header.padding_y(u16::from(rect.height >= 16.0));
    });
    chat_frame.on_resize({
        let banner = banner.clone();
        let example = example.clone();
        let welcome = welcome.clone();
        move |_, rect| {
            let space = u16::from(rect.height >= 13.0);
            composer.padding_y(space);
            welcome.gap(space).margin_edge(Edge::Bottom, space);
            banner
                .visible(rect.height >= 13.0 && rect.width >= 37.0)
                .height(if rect.height >= 19.0 { 10 } else { 6 });
            example.height(u16::from(rect.height >= 12.0 && rect.width >= 50.0));
        }
    });
    let open_settings = settings::mount(
        app,
        &chat_body,
        &settings,
        &input,
        &outbox.workflow,
        settings::Appearance {
            profile,
            styles: Rc::clone(&styles),
            apply: Box::new(move |prefs, colors| {
                let accent = colors.ui.accent;
                brand.fg(accent);
                prompt.fg(accent);
                column.max_width(if prefs.full_width {
                    Length::Percent(100.0)
                } else {
                    88.into()
                });
                banner.update(|art| {
                    art.palette = colors;
                    art.landscape = !prefs.minimal;
                });
            }),
        },
    );
    dev_tools::mount(app, &conversation, status, &styles);
    let accounts = chatgpt::mount(
        app,
        &conversation,
        &chat_body,
        &input,
        open_settings,
        &styles,
        Rc::clone(&outbox),
    );
    styles.apply(app, colors.ui);
    app.focus(&input);

    let chat = Rc::new(Chat {
        title,
        welcome,
        example,
        body: body.clone(),
        task,
        answer,
        updates_toggle: updates_toggle.clone(),
        activity,
        earlier,
        target,
        context,
        handoff: Part::new(app, handoff),
        handoff_text,
        card: card.clone(),
        card_title,
        card_body,
        operation,
        choices,
        decision,
        decision_row: Part::new(app, decision_row),
        result: Part::new(app, result),
        result_text,
        typing: Part::new(app, typing),
        _pulse: pulse,
        input,
    });
    styles.bind(&chat, {
        let state = Rc::clone(&state);
        move |chat, t| chat.render_history(&state.borrow(), t)
    });
    send.on_click({
        let outbox = Rc::clone(&outbox);
        let chat = Rc::clone(&chat);
        move |cx, _| {
            outbox.send(cx);
            outbox.input.focus();
            chat.render(&outbox.state.borrow(), cx.theme());
        }
    });
    chat.render(&state.borrow(), app.theme());
    let toggle = |open: fn(&mut State) -> &mut bool| {
        let (chat, state) = (Rc::clone(&chat), Rc::clone(&state));
        move |app: &App| {
            let mut state = state.borrow_mut();
            let open = open(&mut state);
            *open = !*open;
            chat.render(&state, app.theme());
        }
    };
    let (toggle_updates, toggle_draft) = (
        Rc::new(toggle(|state| &mut state.updates_open)),
        Rc::new(toggle(|state| &mut state.draft_open)),
    );
    updates_toggle.on_click({
        let toggle = Rc::clone(&toggle_updates);
        let input = outbox.input.clone();
        move |cx, _| {
            toggle(cx);
            input.focus();
        }
    });
    card.on_click({
        let toggle = Rc::clone(&toggle_draft);
        let input = outbox.input.clone();
        move |cx, _| {
            toggle(cx);
            input.focus();
        }
    });

    {
        let (chat, state, notice) = (Rc::clone(&chat), Rc::clone(&state), notice);
        let outbox = Rc::clone(&outbox);
        let scroll = body.clone();
        app.on_message(move |cx, update: &Update| match update {
            Update::Offline => {
                connection.set_text("Reconnecting…").visible(true);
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
                    if outbox.input.value().is_empty() {
                        outbox.set_input(cx, &retry.text);
                        state.reply = retry.target;
                        if state.model.is_some() && state.skill.is_none() {
                            state.skill.clone_from(&retry.skill);
                            outbox.show_mode(&state);
                        }
                    }
                    state.retry = Some(retry.clone());
                }
                chat.render(&state, cx.theme());
            }
            Update::Snapshot(page, switched) => {
                connection.visible(false);
                let mut state = state.borrow_mut();
                if state.current().map(|e| e.run.id) != page.entries.last().map(|e| e.run.id) {
                    state.draft_open = false;
                }
                if *switched {
                    if state.space != page.space.id {
                        state.updates_open = false;
                        state.skill = None;
                        outbox.show_mode(&state);
                        state.retry = None;
                    }
                    state.navigating = false;
                    state.reply = None;
                    state.draft_open = false;
                    notice.visible(false);
                }
                if let Some(entry) = page.entries.last()
                    && entry.run.chat.is_some()
                    && let Status::AwaitingApproval { approval } = entry.run.status
                    && state.pending() != Some((entry.run.id, approval))
                {
                    state.draft_open = true;
                }
                state.space = page.space.id;
                state.snapshot = Some(Arc::clone(page));
                chat.render(&state, cx.theme());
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
            outbox.send(cx);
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
                && entry.run.status.can_steer()
            {
                state.reply = Some(entry.run.id);
                outbox.input.focus();
            }
        } else if key.matches("esc") && state.borrow().reply.is_some() {
            state.borrow_mut().reply = None;
        } else if key.matches("esc") && state.borrow().updates_open {
            toggle_updates(cx);
        } else if key.matches("pageup") && state.borrow().updates_open {
            chat.activity.scroll(-8.0);
        } else if key.matches("pagedown") && state.borrow().updates_open {
            chat.activity.scroll(8.0);
        } else if key.matches("ctrl+t") {
            toggle_updates(cx);
        } else if key.matches("ctrl+o") {
            toggle_draft(cx);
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
            chat.render(&state.borrow(), cx.theme());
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
}
