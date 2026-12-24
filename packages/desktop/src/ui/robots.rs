use super::*;
use dux_protocol::CreateRobot;
use uuid::Uuid;

static SHUFFLE: Icon = Icon {
    name: "shuffle",
    view: 24.0,
    body: r#"<path d="M3 6h2c6 0 7 12 13 12h3m-3-3 3 3-3 3M3 18h2c2 0 3.5-1.5 5-3.5M14 9.5C15.5 7 16.5 6 19 6h2m-3-3 3 3-3 3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

static ATLAS: Icon = Icon::svg(
    "robot-atlas",
    include_str!("../../../../assets/robot-atlas.svg"),
);
static RELAY: Icon = Icon::svg(
    "robot-relay",
    include_str!("../../../../assets/robot-relay.svg"),
);
static VECTOR: Icon = Icon::svg(
    "robot-vector",
    include_str!("../../../../assets/robot-vector.svg"),
);

const COLORS: [(&str, u32); 8] = [
    ("Tangerine", 0xff5724),
    ("Violet", 0x964aff),
    ("Jade", 0x00d68b),
    ("Amber", 0xffbc05),
    ("Blue", 0x137dff),
    ("Rose", 0xfa2862),
    ("Lime", 0x9adc00),
    ("Cyan", 0x04cde8),
];

pub(super) fn sprite(id: u8, size: f32) -> El {
    let shape = match id / 8 {
        1 => &RELAY,
        2 => &VECTOR,
        _ => &ATLAS,
    };
    let color = COLORS.get(usize::from(id % 8)).map_or(0xff5724, |c| c.1);
    icon(shape, size).color(Color::srgb(color))
}

#[derive(Default)]
pub(crate) struct RobotDraft {
    pub open: bool,
    name: TextEdit,
    instructions: TextEdit,
    avatar: u8,
    retry: Option<CreateRobot>,
}

impl RobotDraft {
    fn shuffle(&mut self) {
        let [random, ..] = Uuid::new_v4().into_bytes();
        let offset = 1 + random % (CreateRobot::AVATARS - 1);
        self.avatar = (self.avatar + offset) % CreateRobot::AVATARS;
    }

    fn problem(&self) -> Option<&'static str> {
        let name = self.name.text.trim();
        if name.len() > 64 || name.chars().any(char::is_control) {
            Some("Use a single line of up to 64 bytes for the name.")
        } else if self.instructions.text.trim().len() > CreateRobot::MAX_INSTRUCTIONS {
            Some("Keep instructions under 2 KiB.")
        } else {
            None
        }
    }

    fn ready(&self) -> bool {
        self.problem().is_none()
            && !self.name.text.trim().is_empty()
            && !self.instructions.text.trim().is_empty()
    }
}

impl State {
    pub(crate) fn robot_avatar(&self) -> Option<u8> {
        self.page
            .spaces
            .iter()
            .find(|space| space.id == self.page.space.id)?
            .robot
    }

    pub(crate) fn close_robot(&mut self, tx: &mut Tx) {
        if !self.pending {
            self.robot = RobotDraft::default();
            self.error = None;
            tx.focus("new-robot", false);
        }
    }

    fn create_robot(&mut self, _: &mut Tx) {
        if !self.robot.ready() || self.pending {
            return;
        }
        let mut input = CreateRobot {
            request_id: Uuid::new_v4(),
            name: self.robot.name.text.trim().into(),
            avatar: self.robot.avatar,
            instructions: self.robot.instructions.text.trim().into(),
        };
        if let Some(previous) = &self.robot.retry
            && previous.name == input.name
            && previous.instructions == input.instructions
            && previous.avatar == input.avatar
        {
            input.request_id = previous.request_id;
        }
        self.robot.retry = Some(input.clone());
        self.post(Command::Robot(input));
    }
}

impl Palette {
    pub(super) fn robot_welcome(&self, s: &State, id: u8) -> El {
        let mut welcome = col()
            .key("agent-welcome")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .shrink()
            .center()
            .px(20.0)
            .gap(14.0)
            .child(sprite(id, 64.0))
            .child(
                text(format!("Ask {}", s.page.space.name))
                    .font(TextStyle::new(24.0, 600.0).lh(31.0).tracking(-0.65))
                    .color(self.ink)
                    .max_w(400.0)
                    .truncate(),
            );
        if s.input.text.is_empty() {
            welcome = welcome.child(
                self.button("agent-write", "Draft a message")
                    .h(36.0)
                    .px(14.0)
                    .radius(18.0)
                    .fill(self.track)
                    .hover(self.edge)
                    .child(self.label("Draft a message"))
                    .disabled(s.pending)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if s.input.text.is_empty() {
                            s.input = TextEdit::new("Help me write a message about ");
                            s.begin_draft();
                        }
                        tx.focus("composer", false);
                    }),
            );
        }
        if s.page.folder.is_none() {
            welcome = welcome.child(
                self.button("agent-folder", "Add a folder")
                    .h(36.0)
                    .px(14.0)
                    .radius(18.0)
                    .gap(8.0)
                    .hover(self.edge)
                    .child(icon(&FOLDER, 15.0).color(self.muted))
                    .child(self.note("Add a folder"))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.browse(Goal::Space(s.page.space.id), tx)
                    }),
            );
        }
        welcome
    }

    pub(super) fn new_robot(&self, s: &State) -> El {
        self.button("new-robot", "New agent")
            .w_full()
            .h(36.0)
            .px(10.0)
            .gap(8.0)
            .radius(12.0)
            .hover(self.selected)
            .child(sprite(0, 16.0))
            .child(self.label("New agent"))
            .child(spacer())
            .child(icon(&PLUS, 14.0).color(self.muted))
            .disabled(s.pending)
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.robot.open = true;
                s.error = None;
                tx.focus("agent-name", false);
            })
    }

    fn robot_picker(&self, s: &State) -> El {
        let id = s.robot.avatar;
        let mut shapes = row().w_full().gap(8.0);
        for (kind, name) in [(0u8, "Atlas"), (1, "Relay"), (2, "Vector")] {
            let active = id / 8 == kind;
            let next = kind * 8 + id % 8;
            shapes = shapes.child(
                self.button(&format!("chassis-{kind}"), name)
                    .a11y_selected(active)
                    .grow(1.0)
                    .w(0.0)
                    .h(92.0)
                    .radius(16.0)
                    .fill(if active { self.selected } else { self.track })
                    .border(1.5, if active { self.ink } else { Color::TRANSPARENT })
                    .hover(self.selected)
                    .child(
                        col()
                            .items_center()
                            .gap(8.0)
                            .child(sprite(next, 40.0))
                            .child(self.label(name)),
                    )
                    .disabled(s.pending)
                    .on_press(move |s: &mut State| s.robot.avatar = next),
            );
        }
        let mut colors = row().w_full().center();
        for (index, (name, rgb)) in (0u8..).zip(COLORS) {
            let active = id % 8 == index;
            colors = colors.child(
                self.button(&format!("paint-{index}"), name)
                    .help(name)
                    .a11y_selected(active)
                    .w(32.0)
                    .h(32.0)
                    .radius(16.0)
                    .hover(self.edge)
                    .child(
                        el().size(26.0, 26.0)
                            .center()
                            .radius(13.0)
                            .border(1.5, if active { self.ink } else { Color::TRANSPARENT })
                            .child(el().size(18.0, 18.0).radius(9.0).fill(Color::srgb(rgb))),
                    )
                    .disabled(s.pending)
                    .on_press(move |s: &mut State| s.robot.avatar = s.robot.avatar / 8 * 8 + index),
            );
        }
        col().w_full().gap(10.0).child(shapes).child(colors)
    }

    pub(super) fn robot_dialog(&self, s: &State, width: f32, height: f32) -> El {
        let draft = &s.robot;
        let ready = draft.ready() && !s.pending;
        let name = text_input(&draft.name, BODY)
            .key("agent-name")
            .label("Agent name")
            .placeholder("e.g. Nova", self.muted)
            .color(self.ink)
            .autofocus()
            .grow(1.0)
            .min_w(0.0)
            .read_only(s.pending)
            .on_edit(|s: &mut State| &mut s.robot.name)
            .on_submit(|_: &mut State, tx: &mut Tx| tx.focus("agent-instructions", false));
        let instructions = text_input(&draft.instructions, BODY)
            .key("agent-instructions")
            .label("Agent instructions")
            .placeholder(
                "Help me write clearly. Keep my tone and show a short example with each suggestion.",
                self.muted,
            )
            .color(self.ink)
            .w_full()
            .wrap_anywhere()
            .read_only(s.pending)
            .on_edit(|s: &mut State| &mut s.robot.instructions);
        let mut fields = col()
            .key("agent-fields")
            .w_full()
            .min_h(0.0)
            .shrink()
            .scroll(ScrollSpec::default())
            .gap(8.0)
            .px(20.0)
            .child(self.robot_picker(s))
            .child(self.label("Name").pt(4.0))
            .child(self.field().w_full().radius(12.0).h(42.0).child(name))
            .child(self.label("Instructions").pt(6.0))
            .child(
                col()
                    .w_full()
                    .padding(12.0)
                    .radius(12.0)
                    .fill(self.track)
                    .focus_within_ring(1.0, -1.0, self.ink.alpha(0.2))
                    .child(rune::auto_grow(instructions, 3, 5)),
            );
        if let Some(error) = draft.problem().or(s.error.as_deref()) {
            fields = fields.child(self.warning(error));
        }
        let panel = self
            .card(col())
            .key("robot-dialog")
            .role("dialog")
            .label("New agent")
            .w((width - 28.0).min(432.0))
            .max_h(height - 28.0)
            .radius(22.0)
            .shadow(12.0, 40.0, self.shadow)
            .modal_tx(true, State::close_robot)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .pl(20.0)
                    .pr(14.0)
                    .h(58.0)
                    .child(
                        text("New agent")
                            .font(TextStyle::new(18.0, 600.0))
                            .color(self.ink),
                    )
                    .child(spacer())
                    .child(
                        self.button("shuffle-robot", "Shuffle robot")
                            .px(10.0)
                            .gap(6.0)
                            .radius(15.0)
                            .disabled(s.pending)
                            .child(icon(&SHUFFLE, 15.0).color(self.muted))
                            .child(self.note("Shuffle"))
                            .on_press(|s: &mut State| s.robot.shuffle()),
                    )
                    .child(
                        self.tool("close-robot", "Close", &CLOSE)
                            .disabled(s.pending)
                            .on_press(State::close_robot),
                    ),
            )
            .child(fields)
            .child(
                row()
                    .w_full()
                    .padding(20.0)
                    .center_y()
                    .gap(12.0)
                    .child(
                        self.note("Creates a separate space.")
                            .min_w(0.0)
                            .shrink()
                            .wrap_anywhere(),
                    )
                    .child(spacer())
                    .child(
                        self.button("create-robot", "Create agent")
                            .radius(18.0)
                            .px(16.0)
                            .h(36.0)
                            .fill(if ready { self.outgoing } else { self.edge })
                            .disabled(!ready)
                            .child(
                                self.label(if s.pending {
                                    "Creating…"
                                } else {
                                    "Create agent"
                                })
                                .color(if ready {
                                    self.outgoing_ink
                                } else {
                                    self.muted
                                }),
                            )
                            .on_press(State::create_robot),
                    ),
            );
        el().absolute(0.0, 0.0)
            .size(width, height)
            .center()
            .fill(Color::BLACK.alpha(0.38))
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_always_changes_the_sprite_without_touching_the_draft() {
        let mut draft = RobotDraft {
            name: TextEdit::new("Nova"),
            instructions: TextEdit::new("Keep my tone."),
            ..RobotDraft::default()
        };
        for id in 0..CreateRobot::AVATARS {
            draft.avatar = id;
            draft.shuffle();
            assert_ne!(draft.avatar, id);
            assert!(draft.avatar < CreateRobot::AVATARS);
        }
        assert_eq!(draft.name.text, "Nova");
        assert_eq!(draft.instructions.text, "Keep my tone.");
        assert!(draft.ready());
        draft.instructions = TextEdit::new("a".repeat(CreateRobot::MAX_INSTRUCTIONS + 1));
        assert!(!draft.ready());
    }
}
