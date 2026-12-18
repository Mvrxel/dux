mod activity;
mod art;
mod bubble;
mod chat;
mod code;
mod commands;
mod dev_tools;
mod outbox;
mod session;
mod settings;
mod state;
mod theme;

use bubble::{Dots, shape};
use chat::{Chat, Part, placeholder};
use dux_protocol::{ActivityKind, Entry, Status};
use opentui::{
    prelude::{
        Align, Alignment, App, Container, Custom, Edge, Justify, Length, Markdown, MousePointer,
        Overflow, ScrollBox, Stylize, Text, Theme, View, Widget, WrapMode,
    },
    widget::MarkdownColors,
};
use outbox::{Outbox, style_arrow};
pub use session::watch;
use state::{Command, Retry, State, Update};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
};
use theme::{Profile, Styles};

const EXAMPLE: &str = "Ship a fix; Reproduce the bug; Test the retry";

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
) -> mpsc::Receiver<commands::Command> {
    mount_with_profile(app, commands, workflow, space, Profile::default())
}

fn mount_with_profile(
    app: &App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
    profile: Profile,
) -> mpsc::Receiver<commands::Command> {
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
    let accounts = commands::mount(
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
mod tests;
