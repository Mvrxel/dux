mod composer;
mod connection;
mod details;
mod icons;
mod palette;
mod reply;
mod spaces;
mod transcript;
mod work;

use super::{Command, Inspection, Reply, State, Work};
use icons::*;
use palette::Palette;
use rune::{
    Color, Cx, El, Icon, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row, spacer, text,
    text_input,
};

const BODY: TextStyle = TextStyle::new(15.0, 400.0).lh(22.0);
const LABEL: TextStyle = TextStyle::new(14.0, 500.0).lh(19.0);
const SMALL: TextStyle = TextStyle::new(12.5, 400.0).lh(17.0);

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let palette = Palette::new(
        s.scheme,
        cx.system_dark(),
        !cx.system_reduced_transparency(),
    );
    palette.render(s, cx)
}

impl Palette {
    fn label(&self, value: &str) -> El {
        text(value).font(LABEL).color(self.ink)
    }

    fn note(&self, value: &str) -> El {
        text(value).font(SMALL).color(self.muted)
    }

    fn button(&self, key: &str, title: &str) -> El {
        row()
            .key(key)
            .role("button")
            .label(title)
            .focusable(true)
            .center()
            .h(32.0)
            .radius(16.0)
            .hover(self.edge)
            .focus_ring(1.5, 1.0, self.accent)
            .press_scale(0.96)
    }

    fn tool(&self, key: &str, title: &str, image: &'static Icon) -> El {
        self.button(key, title)
            .w(32.0)
            .child(icon(image, 17.0).color(self.muted))
    }

    fn render(&self, s: &State, cx: &mut Cx<State>) -> El {
        let (width, height) = cx.window_size();
        let mut root = row().key("desktop").w_full().h_full().fill(self.background);
        if s.connection.busy() || (s.session.is_none() && s.connection.active().is_some()) {
            return root.center().child(
                col()
                    .max_w(392.0)
                    .w_full()
                    .max_h(height - 32.0)
                    .py(20.0)
                    .gap(16.0)
                    .child(row().pl(17.0).child(icon(&LOGO, 32.0)))
                    .child(self.connection(s)),
            );
        }
        let narrow = width < 690.0;
        let panel_width = if narrow {
            width
        } else {
            (width * 0.34).clamp(280.0, 364.0)
        };
        let available = if s.work.is_some() && !narrow {
            width - panel_width
        } else {
            width
        };
        let sidebar = s.personal && width >= if s.work.is_some() { 1100.0 } else { 780.0 };
        let available = if sidebar {
            root = root.child(self.spaces(s, 224.0, false));
            available - 224.0
        } else if s.personal && s.spaces_open {
            return root.child(self.spaces(s, width, true));
        } else {
            available
        };
        let mut chat = col()
            .key("chat")
            .w(available)
            .h_full()
            .items_center()
            .child(self.header(s, cx.is_reduced_motion(), sidebar));
        if s.page.entries.is_empty() {
            chat = chat.child(if s.personal {
                self.personal_welcome(s)
            } else {
                self.welcome()
            });
        } else {
            chat = chat.child(self.messages(s, available, cx.is_reduced_motion()));
        }
        let mut bottom = col()
            .w_full()
            .max_w(808.0)
            .px(24.0)
            .pt(10.0)
            .pb(22.0)
            .gap(8.0);
        if s.page.focus.is_some() {
            let space = s.page.space.id;
            bottom = bottom.child(
                row().w_full().center().child(
                    self.button("latest", "Latest tasks")
                        .px(12.0)
                        .fill(self.surface)
                        .child(self.note("Back to latest"))
                        .on_press(move |s: &mut State| s.post(Command::Browse(space, None))),
                ),
            );
        }
        if let Some(reply) = &s.reply {
            let target = match reply {
                Reply::Steer(id) => format!("Adding instructions to run #{id}"),
                Reply::Quote(_, excerpt) => format!("Replying to “{excerpt}”"),
            };
            bottom = bottom.child(
                row()
                    .items_center()
                    .gap(8.0)
                    .w_full()
                    .child(icon(&REPLY, 15.0).color(self.accent))
                    .child(self.note(&target).shrink().min_w(0.0).truncate())
                    .child(
                        self.tool("stop-reply", "Cancel reply", &CLOSE)
                            .on_press(|s: &mut State| s.reply = None),
                    ),
            );
        }
        if let Some(error) = &s.error {
            bottom = bottom.child(self.warning(error));
        }
        if s.offline {
            bottom = bottom.child(self.note("Connection lost. Waiting for the dux server…"));
        }
        root = root.child(chat.child(bottom.child(self.composer(s, available, height))));
        if let Some(work) = s.work {
            root = root.child(self.panel(
                s,
                work,
                panel_width,
                height,
                narrow,
                cx.is_reduced_motion(),
            ));
        }
        root
    }

    fn warning(&self, error: &str) -> El {
        text(error)
            .key("error")
            .role("alert")
            .font(SMALL)
            .color(self.error)
            .w_full()
            .max_h(72.0)
            .wrap_anywhere()
    }

    fn header(&self, s: &State, reduced: bool, sidebar: bool) -> El {
        use dux_protocol::{Status, TaskState};
        use rune::{Beat, Easing, Sequence};
        const PULSE: &[Beat] = &[
            Beat::new(0.0).scale(0.92),
            Beat::new(0.625)
                .scale(1.05)
                .rotate(-0.09)
                .easing(Easing::EASE_IN_OUT),
            Beat::new(1.25).scale(0.92).easing(Easing::EASE_IN_OUT),
        ];
        let busy = !s.offline
            && (s.sending
                || s.page.tasks.iter().any(|t| t.state == TaskState::Active)
                || s.page.entries.iter().any(|entry| {
                    matches!(
                        entry.run.status,
                        Status::Generating
                            | Status::Queued
                            | Status::Drafted
                            | Status::Revising
                            | Status::Revised
                    )
                }));
        let mut logo = icon(&LOGO, 25.0).key("logo");
        let mut mark = self
            .glass(row().size(44.0, 44.0).center().radius(22.0), self.surface)
            .role("img")
            .label(if busy { "dux working" } else { "dux" });
        if busy {
            mark = mark
                .border(1.5, self.accent)
                .shadow(0.0, 12.0, self.accent.alpha(0.21));
            if !reduced {
                logo = logo.sequence(Sequence::new(PULSE).repeating());
            }
        }
        let mut bar = row().w_full().h(80.0).center().child(mark.child(logo));
        if s.personal && !sidebar {
            bar = bar.child(
                self.button("switch-space", "Switch space")
                    .px(10.0)
                    .gap(7.0)
                    .max_w(130.0)
                    .child(icon(&LAYERS, 16.0).color(self.muted))
                    .child(
                        self.label(&s.page.space.name)
                            .min_w(0.0)
                            .shrink()
                            .truncate(),
                    )
                    .pin(Some(12.0), Some(24.0), None, None)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.spaces_open = true;
                        tx.focus("space-filter", false);
                    }),
            );
        }
        if s.work.is_none() {
            let open = self
                .button("details", "Open details")
                .size(40.0, 40.0)
                .radius(20.0)
                .help("Details")
                .child(icon(&WORK, 20.0).color(self.ink))
                .on_press(|s: &mut State| s.open_work(Work::Details));
            bar = bar.child(
                self.glass(open, self.surface)
                    .pin(None, Some(20.0), Some(24.0), None),
            );
        }
        bar
    }

    fn welcome(&self) -> El {
        let example = "Ship a fix; Reproduce the bug; Test the retry";
        col()
            .w_full()
            .grow(1.0)
            .shrink()
            .center()
            .gap(14.0)
            .pb(22.0)
            .child(
                text("What should we work on?")
                    .font(TextStyle::new(24.0, 600.0).tracking(-0.65))
                    .color(self.ink),
            )
            .child(
                self.button("example", "Insert an example task")
                    .px(14.0)
                    .gap(8.0)
                    .fill(self.surface)
                    .child(self.note("Try a sample handoff").color(self.ink))
                    .child(icon(&REPLY, 15.0).color(self.accent))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if !s.pending && s.input.text.is_empty() {
                            s.input = TextEdit::new(example);
                            s.begin_draft();
                            tx.focus("composer", false);
                        }
                    }),
            )
    }
}
