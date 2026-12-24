mod automations;
mod composer;
mod connection;
mod details;
pub(super) mod files;
mod folders;
mod guide;
mod icons;
mod palette;
mod preview;
mod pull_request;
mod reply;
mod robots;
pub(crate) use robots::RobotDraft;
mod spaces;
mod steps;
mod transcript;
mod work;

use super::{Command, Inspection, Reply, State, Work};
use crate::folders::Goal;
use icons::*;
use palette::Palette;
use rune::{
    Color, Cx, El, Icon, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row, spacer, text,
    text_input,
};

const BODY: TextStyle = TextStyle::new(14.5, 430.0).lh(23.0);
const LABEL: TextStyle = TextStyle::new(13.0, 500.0).lh(19.0);
const SMALL: TextStyle = TextStyle::new(12.5, 430.0).lh(18.0);
const TITLE: TextStyle = TextStyle::new(14.0, 580.0).lh(20.0);

/// Space around the window and between its cards.
const GAP: f32 = 8.0;
/// A wide window keeps Work beside the conversation once there is work to follow.
const DOCKED: f32 = 1100.0;
const SIDEBAR: f32 = 216.0;

/// The directory as the user would type it, with their home folder shortened.
fn short_path(path: &str) -> String {
    let mut parts = path.splitn(4, '/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(""), Some("home" | "Users"), Some(_), Some(rest)) => format!("~/{rest}"),
        _ => path.to_owned(),
    }
}

/// The last part of a path, which is what people call the folder.
fn folder_name(path: &str) -> &str {
    path.rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    Palette::new(s.scheme, cx.system_dark()).render(s, cx)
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
            .h(30.0)
            .radius(12.0)
            .hover(self.edge)
            .focus_ring(1.5, 1.0, self.accent)
            .press_scale(0.96)
    }

    fn tool(&self, key: &str, title: &str, image: &'static Icon) -> El {
        self.button(key, title)
            .w(30.0)
            .child(icon(image, 16.0).color(self.muted))
    }

    fn render(&self, s: &State, cx: &mut Cx<State>) -> El {
        let window = self.window(s, cx);
        let (width, height) = cx.window_size();
        if s.robot.open {
            return window.child(self.robot_dialog(s, width, height));
        }
        match &s.browser {
            Some(browser) => window.child(self.browser(s, browser, width, height)),
            None => window,
        }
    }

    fn window(&self, s: &State, cx: &mut Cx<State>) -> El {
        let (width, height) = cx.window_size();
        let mut root = row()
            .key("desktop")
            .w_full()
            .h_full()
            .padding(GAP)
            .gap(GAP)
            .fill(self.background);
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
        if let Some(guide) = &s.guide {
            return self.guide(root, s, guide, (width, height), cx.is_reduced_motion());
        }
        let narrow = width < 690.0;
        let work = s.work.or_else(|| {
            (s.personal && width >= DOCKED && !s.panel_closed && !s.page.tasks.is_empty())
                .then_some(Work::Tasks)
        });
        let expanded = work.is_some() && s.panel_expanded;
        let panel_width = if narrow {
            width
        } else if expanded {
            (width * 0.56).min(width - 3.0 * GAP - 320.0)
        } else {
            (width * 0.34).clamp(324.0, 480.0)
        };
        let mut available = width - 2.0 * GAP;
        if work.is_some() && !narrow {
            available -= panel_width + GAP;
        }
        let can_dock =
            s.personal && !expanded && width >= if work.is_some() { DOCKED } else { 780.0 };
        let sidebar = can_dock && !s.sidebar_hidden;
        if sidebar {
            root = root.child(self.spaces(s, SIDEBAR, false));
            available -= SIDEBAR + GAP;
        } else if s.personal && s.spaces_open {
            return root.child(self.spaces(s, width - 2.0 * GAP, true));
        }
        let mut chat = self
            .card(col())
            .key("chat")
            .w(available)
            .h_full()
            .items_center()
            .child(self.header(
                s,
                cx.is_reduced_motion(),
                can_dock,
                work.is_none(),
                available,
            ));
        if s.page.entries.is_empty() {
            chat = chat.child(if s.personal {
                self.personal_welcome(s)
            } else {
                self.welcome()
            });
        } else {
            if s.open_thread().is_some() {
                chat = chat.child(self.thread_bar());
            }
            chat = chat.child(self.messages(s, available, cx.is_reduced_motion()));
        }
        let mut bottom = col()
            .w_full()
            .max_w(792.0)
            .px(if narrow { 12.0 } else { 20.0 })
            .pt(10.0)
            .pb(if narrow { 12.0 } else { 20.0 })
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
        if s.quote_jump.is_some() {
            bottom = bottom.child(
                row().w_full().center().child(
                    self.button("return-to-reply", "Back to reply")
                        .px(12.0)
                        .gap(6.0)
                        .fill(self.track)
                        .child(icon(&BACK, 14.0).color(self.accent))
                        .child(self.label("Back to reply"))
                        .on_press(State::return_to_reply),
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
                    .radius(16.0)
                    .border(1.0, self.muted.alpha(0.4))
                    .pl(12.0)
                    .pr(3.0)
                    .py(3.0)
                    .child(icon(&REPLY, 15.0).color(self.accent))
                    .child(self.note(&target).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .child(
                        self.tool("stop-reply", "Cancel reply", &CLOSE)
                            .on_press(|s: &mut State| s.reply = None),
                    ),
            );
        }
        if let Some(error) = &s.error {
            bottom = bottom.child(self.warning(error));
        }
        if s.personal && s.signed_out {
            bottom = bottom.child(self.signed_out());
        }
        if s.offline {
            bottom = bottom.child(self.note("Connection lost. Waiting for the dux server…"));
        }
        if work.is_none()
            && s.page.focus.is_none()
            && let Some(strip) = self.strip(s, cx.is_reduced_motion())
        {
            bottom = bottom.child(strip);
        }
        root = root.child(chat.child(bottom.child(self.composer(s, height))));
        if let Some(work) = work {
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

    fn header(&self, s: &State, reduced: bool, can_dock: bool, tools: bool, width: f32) -> El {
        use dux_protocol::{Status, TaskState};
        use rune::{Beat, Easing, Sequence};
        const PULSE: &[Beat] = &[
            Beat::new(0.0).scale(0.92),
            Beat::new(0.625).scale(1.06).easing(Easing::EASE_IN_OUT),
            Beat::new(1.25).scale(0.92).easing(Easing::EASE_IN_OUT),
        ];
        let busy = !s.offline
            && (s.sending
                || s.page
                    .tasks
                    .iter()
                    .any(|t| matches!(t.state, TaskState::Active | TaskState::Waiting))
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
        let mut logo = s
            .robot_avatar()
            .map_or_else(|| icon(&LOGO, 20.0), |id| robots::sprite(id, 24.0))
            .key("logo");
        if busy && !reduced {
            logo = logo.sequence(Sequence::new(PULSE).repeating());
        }
        let mark = row()
            .size(24.0, 24.0)
            .center()
            .role("img")
            .label(if busy { "dux working" } else { "dux" })
            .child(logo);
        let mut bar = row().w_full().h(52.0).center_y().gap(6.0).pl(16.0).pr(11.0);
        if can_dock {
            let title = if s.sidebar_hidden {
                "Show spaces"
            } else {
                "Hide spaces"
            };
            bar = bar.child(
                self.tool("toggle-spaces", title, &SIDEBAR_TOGGLE)
                    .help(title)
                    .expanded(!s.sidebar_hidden)
                    .on_press(|s: &mut State| s.sidebar_hidden = !s.sidebar_hidden),
            );
        }
        bar = bar.child(mark);
        let name = if s.page.space.name == "default" {
            "Project"
        } else {
            &s.page.space.name
        };
        if s.personal && !can_dock {
            bar = bar.child(
                self.button("switch-space", "Switch space")
                    .px(8.0)
                    .gap(5.0)
                    .shrink()
                    .min_w(0.0)
                    .child(text(name).font(TITLE).color(self.ink).truncate())
                    .child(icon(&SELECT, 14.0).color(self.muted))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.spaces_open = true;
                        tx.focus("space-filter", false);
                    }),
            );
        } else {
            bar = bar.child(
                text(name)
                    .px(3.0)
                    .font(TITLE)
                    .color(self.ink)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
        }
        if s.personal {
            let path = s.page.folder.as_deref().map(short_path);
            let mut folder = self
                .button("folder", "Choose a folder for this space")
                .px(8.0)
                .gap(6.0)
                .help(s.page.folder.as_deref().unwrap_or("No folder"))
                .child(icon(&FOLDER, 14.0).color(self.muted));
            if width >= 480.0 {
                folder = folder.shrink().min_w(0.0).child(
                    self.note(path.as_deref().unwrap_or("Choose a folder"))
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                );
            }
            bar = bar.child(folder.on_press(|s: &mut State, tx: &mut Tx| {
                s.browse(Goal::Space(s.page.space.id), tx);
            }));
        }
        bar = bar.child(spacer());
        if tools {
            bar = bar
                .child(
                    self.tool("work", "Open work", &WORK)
                        .help("Work")
                        .on_press(|s: &mut State| s.open_work(Work::Tasks)),
                )
                .child(
                    self.tool("details", "Open settings", &GEAR)
                        .help("Settings")
                        .on_press(|s: &mut State| s.open_work(Work::Details)),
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
