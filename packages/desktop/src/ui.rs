mod composer;
mod details;
mod icons;
mod transcript;
mod work;

use super::{Command, Inspection, Reply, State, Work};
use icons::*;
use rune::{
    Color, Cx, El, Icon, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row, spacer, text,
    text_input,
};

const BACKGROUND: u32 = 0x161719;
const PANEL: u32 = 0x1e1f22;
const SURFACE: u32 = 0x27282b;
const EDGE: u32 = 0x393b40;
const INK: u32 = 0xf6f6f7;
const MUTED: u32 = 0xb4b6bd;
const ACCENT: u32 = 0xff9068;
const ACCENT_HOVER: u32 = 0xffa581;
const GREEN: u32 = 0x62d5a5;
const ERROR: u32 = 0xff9187;
const BODY: TextStyle = TextStyle::new(15.0, 400.0).lh(22.0);
const LABEL: TextStyle = TextStyle::new(14.0, 500.0).lh(19.0);
const SMALL: TextStyle = TextStyle::new(12.5, 400.0).lh(17.0);

fn color(rgb: u32) -> Color {
    Color::srgb(rgb)
}

fn label(value: &str) -> El {
    text(value).font(LABEL).color(color(INK))
}

fn note(value: &str) -> El {
    text(value).font(SMALL).color(color(MUTED))
}

fn button(key: &str, title: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .center()
        .h(32.0)
        .radius(16.0)
        .hover(color(EDGE))
        .focus_ring(1.5, 1.0, color(ACCENT))
        .press_scale(0.96)
}

fn tool(key: &str, title: &str, image: &'static Icon) -> El {
    button(key, title)
        .w(32.0)
        .child(icon(image, 17.0).color(color(MUTED)))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (width, height) = cx.window_size();
    let mut root = row().w_full().h_full().fill(color(BACKGROUND));
    let narrow = width < 780.0;
    let panel_width = if narrow {
        width
    } else {
        (width * 0.32).clamp(300.0, 380.0)
    };
    let available = if s.work.is_some() && !narrow {
        width - panel_width
    } else {
        width
    };
    let mut chat = col()
        .key("chat")
        .w(available)
        .h_full()
        .items_center()
        .child(header(s));
    if s.page.entries.is_empty() {
        chat = chat.child(welcome());
    } else {
        chat = chat.child(transcript::messages(s, available));
    }
    let mut bottom = col()
        .w_full()
        .max_w(804.0)
        .px(18.0)
        .pt(10.0)
        .pb(16.0)
        .gap(8.0);
    if s.page.focus.is_some() {
        let space = s.page.space.id;
        bottom = bottom.child(
            row().w_full().center().child(
                button("latest", "Latest tasks")
                    .px(12.0)
                    .fill(color(SURFACE))
                    .child(note("Back to latest"))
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
                .child(icon(&REPLY, 15.0).color(color(ACCENT)))
                .child(note(&target).shrink().min_w(0.0).truncate())
                .child(
                    tool("stop-reply", "Cancel reply", &CLOSE)
                        .on_press(|s: &mut State| s.reply = None),
                ),
        );
    }
    if let Some(error) = &s.error {
        bottom = bottom.child(warning(error));
    }
    if s.offline {
        bottom = bottom.child(note("Connection lost. Waiting for the dux server…"));
    }
    root = root.child(chat.child(bottom.child(composer::view(s, available, height))));
    if let Some(work) = s.work {
        root = root.child(work::panel(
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

fn warning(error: &str) -> El {
    text(error)
        .key("error")
        .role("alert")
        .font(SMALL)
        .color(color(ERROR))
        .w_full()
        .max_h(72.0)
        .wrap_anywhere()
}

fn header(s: &State) -> El {
    let project = s
        .directory
        .file_name()
        .unwrap_or(s.directory.as_os_str())
        .to_string_lossy();
    let title = if s.page.space.name == "default" {
        project.to_string()
    } else {
        format!("{} · {}", project, s.page.space.name)
    };
    let identity = row()
        .shrink()
        .min_w(0.0)
        .items_center()
        .h(36.0)
        .gap(7.0)
        .child(icon(&LOGO, 22.0))
        .child(label(&title).elide_middle());
    let mut right = row().w(84.0).justify_end();
    if s.work.is_none() {
        right = right.child(
            button("details", "Open details")
                .gap(7.0)
                .px(11.0)
                .child(label("Details"))
                .child(icon(&WORK, 18.0).color(color(MUTED)))
                .on_press(|s: &mut State| s.work = Some(Work::Details)),
        );
    }
    row()
        .w_full()
        .h(58.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .child(el().w(84.0))
        .child(spacer())
        .child(identity)
        .child(spacer())
        .child(right)
}

fn welcome() -> El {
    let example = "Ship a fix; Reproduce the bug; Test the retry";
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .center()
        .gap(14.0)
        .pb(16.0)
        .child(icon(&LOGO, 72.0).a11y_hidden())
        .child(
            text("What should we work on?")
                .font(TextStyle::new(24.0, 600.0).tracking(-0.65))
                .color(color(INK)),
        )
        .child(
            button("example", "Insert an example task")
                .px(14.0)
                .gap(8.0)
                .fill(color(SURFACE))
                .child(note("Try a sample handoff").color(color(INK)))
                .child(icon(&REPLY, 15.0).color(color(ACCENT)))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if !s.pending && s.input.text.is_empty() {
                        s.input = TextEdit::new(example);
                        s.begin_draft();
                        tx.focus("composer", false);
                    }
                }),
        )
}
