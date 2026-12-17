use super::{ActivityKind, Command, Entry, FAINT, INK, Outbox, State, THEIRS};
use dux_protocol::SPACE_PAGE;
use opentui::prelude::{
    App, Container, Length, MousePointer, ScrollBox, Stylize, Text, View, Widget, WrapMode,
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
    pub fn new(app: &App) -> Self {
        let title = Text::new(app, "")
            .bold()
            .wrap(WrapMode::None)
            .truncate(true);
        let events = Text::new(app, "").fg(INK);
        let scroll = ScrollBox::new(app)
            .grow(1.0)
            .min_height(0)
            .scrollbars(false)
            .sticky(true)
            .child(&events);
        let hint = Text::new(app, "").fg(app.theme().accent);
        let view = View::new(app)
            .bg(THEIRS)
            .shrink(0.0)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .child(&title)
            .child(&scroll)
            .child(&hint)
            .visible(false);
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

    pub fn render(&self, state: &State) {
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
            if matches!(
                run.status,
                dux_protocol::Status::Approved | dux_protocol::Status::Rejected
            ) {
                "Ctrl+P / N  Browse   Esc  Close"
            } else {
                "Ctrl+R  Steer    Ctrl+P / N  Browse"
            },
        );
        let mut lines = Vec::new();
        for event in &entry.activity {
            let time = event.at.get(11..19).unwrap_or(&event.at);
            if !lines.is_empty() {
                lines.push("\n\n".into());
            }
            lines.push(format!("{time}  ").fg(FAINT));
            lines.push(
                format!("{}\n", event.actor)
                    .fg(super::theme().accent)
                    .bold(),
            );
            lines.push(match event.kind {
                ActivityKind::Started => "Task accepted".into(),
                _ => event.text.clone().into(),
            });
        }
        if entry.activity.is_empty() {
            lines.push(run.history.join("\n").into());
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
    tasks: Vec<Text>,
}

impl Transcript {
    pub fn new(app: &App, outbox: &Rc<Outbox>) -> Self {
        let earlier = Text::new(app, "↑  Earlier tasks · Ctrl+P").fg(FAINT);
        let view = View::new(app).gap(1).child(&earlier).visible(false);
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
            tasks,
        }
    }

    pub fn render(&self, state: &State) {
        let Some(page) = &state.snapshot else {
            return;
        };
        self.view.visible(page.entries.len() > 1);
        self.earlier.visible(page.previous.is_some());
        let mut entries = page.entries.iter().rev().skip(1).rev();
        for row in &self.tasks {
            let Some(entry) = entries.next() else {
                row.visible(false);
                continue;
            };
            let run = &entry.run;
            row.visible(true).set_text(vec![
                format!("#{}  ", run.id).fg(super::theme().accent),
                format!("{}{}\n", run.task, follow_ups(entry)).fg(INK),
                format!("    ↳ {} · {}", run.workflow, run.status.label()).fg(FAINT),
            ]);
        }
    }
}
