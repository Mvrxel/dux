use super::{
    outbox::Outbox,
    state::{Command, State},
    theme::Styles,
};
use dux_protocol::{ActivityKind, Entry, SPACE_PAGE};
use opentui::prelude::{
    App, Container, Length, MousePointer, ScrollBox, Stylize, Text, Theme, View, Widget, WrapMode,
};
use std::rc::Rc;

pub(super) struct Activity {
    pub view: View,
    title: Text,
    events: Text,
    scroll: ScrollBox,
    hint: Text,
}

impl Activity {
    pub fn new(app: &App, styles: &Styles) -> Self {
        let title = styles
            .text(app, "")
            .bold()
            .wrap(WrapMode::None)
            .truncate(true);
        let events = styles.text(app, "");
        let scroll = ScrollBox::new(app)
            .grow(1.0)
            .min_height(0)
            .scrollbars(false)
            .sticky(true)
            .child(&events);
        let hint = Text::new(app, "");
        styles.bind(&hint, |text, t| {
            text.fg(t.accent);
        });
        let view = View::new(app)
            .shrink(0.0)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .child(&title)
            .child(&scroll)
            .child(&hint)
            .visible(false);
        styles.bind(&view, |view, t| {
            view.bg(t.surface);
        });
        Self {
            view,
            title,
            events,
            scroll,
            hint,
        }
    }

    pub fn layout(&self, parent: &View) {
        let dock = self.view.clone();
        let layout = parent.clone();
        parent.on_resize(move |_, rect| {
            if rect.width >= 86.0 {
                layout.row();
                dock.width(44).height(Length::Auto);
            } else {
                layout.column();
                dock.width(Length::Auto)
                    .height((rect.height * 0.53).max(5.0));
            }
            dock.padding_y(u16::from(rect.height >= 18.0))
                .gap(u16::from(rect.height >= 18.0));
        });
    }

    pub fn latest(&self) {
        self.scroll.scroll_to_bottom();
    }

    pub fn scroll(&self, amount: f64) {
        self.scroll.scroll_by(0.0, amount);
    }

    pub fn render(&self, state: &State, theme: Theme) {
        self.view.visible(state.updates_open);
        if !state.updates_open {
            return;
        }
        let Some(entry) = state.current() else {
            self.title.set_text("Activity");
            self.events.set_text("No activity in this space yet.");
            self.hint.set_text("Esc  Close");
            return;
        };
        let run = &entry.run;
        self.title
            .set_text(format!("Activity   #{}  ·  {}", run.id, run.workflow));
        self.hint.set_text(
            if run.workflow == dux_protocol::workflow::SCRIPT
                && run.status == dux_protocol::Status::Generating
            {
                "/cancel  Stop   /calls  Inspect"
            } else if run.status == dux_protocol::Status::Completed
                && entry
                    .activity
                    .iter()
                    .any(|e| e.kind == ActivityKind::CodeFinished)
            {
                "/calls  Inspect    /save NAME"
            } else if run.workflow == dux_protocol::workflow::SCRIPT {
                "/calls  Inspect    Esc  Close"
            } else if run.status.can_resume() {
                "/resume  New attempt    Esc  Close"
            } else if state.personal
                && matches!(
                    run.status,
                    dux_protocol::Status::Queued | dux_protocol::Status::Generating
                )
            {
                "Ctrl+R  Quote    /cancel  Stop"
            } else if run.status == dux_protocol::Status::Generating {
                "Ctrl+R  Steer    /cancel  Stop"
            } else if run.status.can_steer() {
                "Ctrl+R  Steer    Ctrl+P / N  Browse"
            } else {
                "Ctrl+P / N  Browse   Esc  Close"
            },
        );
        let mut lines = Vec::new();
        for event in &entry.activity {
            let time = event.at.get(11..19).unwrap_or(&event.at);
            if !lines.is_empty() {
                lines.push("\n\n".into());
            }
            lines.push(format!("{time}  ").fg(theme.muted));
            lines.push(format!("{}\n", event.actor).fg(theme.accent).bold());
            lines.push(match event.kind {
                ActivityKind::Started => "Task accepted".into(),
                _ => event.text.clone().into(),
            });
        }
        if entry.activity.is_empty() {
            lines.push(run.history.join("\n").into());
        }
        if let Some(page) = &state.snapshot {
            for task in page
                .tasks
                .iter()
                .filter(|t| {
                    !t.state.terminal()
                        || run
                            .chat
                            .as_ref()
                            .is_some_and(|c| c.messages.iter().any(|m| m.id == t.origin))
                })
                .take(8)
            {
                lines.push(
                    format!("\n\nTask #{} · {:?}\n", task.id, task.state)
                        .fg(theme.accent)
                        .bold(),
                );
                lines.push(task.goal.clone().into());
                if let Some(text) = &task.summary {
                    lines.push(format!("\n{text}").fg(theme.muted));
                }
                for worker in &task.workers {
                    lines.push(format!("\n  /focus {worker}").fg(theme.muted));
                }
            }
        }
        self.events.set_text(lines);
    }
}

pub(super) fn follow_ups(entry: &Entry) -> String {
    entry
        .activity
        .iter()
        .filter(|e| e.kind == ActivityKind::Steered)
        .map(|e| format!("\n↳ {}", e.text))
        .collect()
}

pub(super) struct Transcript {
    pub view: View,
    earlier: Text,
    timeline: Text,
    tasks: Vec<Text>,
}

impl Transcript {
    pub fn new(app: &App, outbox: &Rc<Outbox>, styles: &Styles) -> Self {
        let earlier = styles.muted(app, "↑  Earlier tasks · Ctrl+P");
        let timeline = Text::new(app, "").visible(false);
        let view = View::new(app)
            .gap(1)
            .child(&earlier)
            .child(&timeline)
            .visible(false);
        let tasks = (0..SPACE_PAGE - 1)
            .map(|index| {
                let outbox = Rc::clone(outbox);
                let row = Text::new(app, "")
                    .mouse_pointer(MousePointer::POINTER)
                    .on_click(move |_, _| {
                        let target = outbox.state.borrow().snapshot.as_ref().and_then(|page| {
                            page.entries
                                .get(index)
                                .map(|entry| (page.space.id, entry.run.id))
                        });
                        if let Some((space, id)) = target
                            && outbox.view(Command::Focus {
                                space,
                                id: Some(id),
                            })
                        {
                            outbox.state.borrow_mut().updates_open = true;
                            outbox.input.focus();
                        }
                    });
                view.add(&row);
                row
            })
            .collect();
        Self {
            view,
            earlier,
            timeline,
            tasks,
        }
    }

    pub fn render(&self, state: &State, theme: Theme) {
        let Some(page) = &state.snapshot else {
            return;
        };
        self.timeline.visible(state.timeline());
        self.view
            .visible(state.timeline() || page.entries.len() > 1);
        if state.timeline() {
            let mut lines = Vec::new();
            let mut last = None;
            for part in &page.messages {
                let message = &part.message;
                if last.is_some() {
                    lines.push("\n\n".into());
                }
                if let Some(id) = message.reply_to
                    && last != Some(id)
                    && let Some(origin) = page.messages.iter().find(|p| p.message.id == id)
                {
                    let excerpt: String = origin
                        .message
                        .text
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(68)
                        .collect();
                    lines.push(format!("↩ {excerpt}\n").fg(theme.muted));
                }
                if message.role == dux_protocol::Role::User {
                    lines.push("You  ".fg(theme.accent).bold());
                }
                lines.push(message.text.clone().fg(theme.foreground));
                last = Some(message.id);
            }
            self.timeline.set_text(lines);
        }
        self.earlier.visible(page.previous.is_some());
        let mut entries = page.entries.iter().rev().skip(1).rev();
        for row in &self.tasks {
            let Some(entry) = entries.next() else {
                row.visible(false);
                continue;
            };
            let run = &entry.run;
            if state.timeline() {
                row.visible(run.status != dux_protocol::Status::Completed)
                    .set_text(format!(
                        "#{}  {} · {}",
                        run.id,
                        run.status.label(),
                        run.task
                    ))
                    .fg(theme.muted);
                continue;
            }
            let mut parts = vec![
                format!("#{}  ", run.id).fg(theme.accent),
                format!("{}{}\n", state.instruction(run), follow_ups(entry)).fg(theme.foreground),
                format!("    ↳ {} · {}", run.workflow, run.status.label()).fg(theme.muted),
            ];
            if let Some(chat) = &run.chat {
                parts.push(format!("\n{}", state.answer(chat)).fg(theme.foreground));
                if let Some(error) = &chat.error {
                    parts.push(format!("\n{error}").fg(theme.error));
                }
            }
            row.visible(true).set_text(parts);
        }
    }
}
