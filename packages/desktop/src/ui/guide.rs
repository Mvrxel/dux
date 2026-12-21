//! The first run. Each step sits beside a small piece of the real interface that explains it.
use super::*;
use crate::folders::Goal;
use crate::guide::{Guide, Progress, Step};
use dux_protocol::Approvals;
use rune::{Beat, Easing, Sequence};

const WIDE: f32 = 900.0;
const HERO: TextStyle = TextStyle::new(24.0, 600.0).lh(31.0).tracking(-0.65);
const CODE: TextStyle = TextStyle::new(12.5, 440.0).mono().lh(19.0);
const SHOWN: usize = 5;

/// A line of the preview conversation fades in from just below its place.
const ARRIVE: &[Beat] = &[
    Beat::new(0.0).opacity(0.0).translate(0.0, 6.0),
    Beat::new(0.28).opacity(1.0).easing(Easing::EASE_OUT),
];

/// What happens to an action in one of the modes.
#[derive(Clone, Copy)]
enum Outcome {
    Runs,
    Checked,
    CheckedThenAsks,
    Asks,
}

/// The actions in the preview, and what Auto does with each.
const ACTIONS: [(&str, bool, Outcome); 4] = [
    ("Edit src/login.ts", false, Outcome::Runs),
    ("git status", true, Outcome::Runs),
    ("npm test", true, Outcome::Checked),
    ("git push --force", true, Outcome::CheckedThenAsks),
];

impl Palette {
    /// The one thing to do next.
    fn primary(&self, key: &str, title: &str) -> El {
        self.button(key, title)
            .h(40.0)
            .px(18.0)
            .max_w(280.0)
            .radius(9.0)
            .fill(self.outgoing)
            .hover(self.outgoing.alpha(0.88))
            .child(
                self.label(title)
                    .color(self.outgoing_ink)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
    }

    fn quiet(&self, key: &str, title: &str) -> El {
        self.button(key, title)
            .h(34.0)
            .px(10.0)
            .hover(self.selected)
            .child(self.label(title).color(self.muted))
    }

    fn hero(&self, title: &str, lead: &str) -> El {
        col()
            .w_full()
            .gap(10.0)
            .child(text(title).font(HERO).color(self.ink).w_full().wrap())
            .child(text(lead).font(BODY).color(self.muted).w_full().wrap())
    }

    fn fine_print(&self, value: &str) -> El {
        self.note(value).w_full().wrap()
    }

    pub(super) fn guide(
        &self,
        root: El,
        s: &State,
        guide: &Guide,
        (width, height): (f32, f32),
        reduced: bool,
    ) -> El {
        let wide = width >= WIDE;
        let server = s.work == Some(Work::Connection);
        let step = if server {
            col().w_full().child(self.connection(s).px(0.0))
        } else {
            self.guide_step(s, guide, reduced)
        };
        let scene = if server {
            self.server_scene()
        } else {
            match guide.step {
                Step::Start if s.connection.active().is_some() => self.server_scene(),
                Step::Start | Step::Browser | Step::Plan => self.talk_scene(reduced),
                Step::Folder => self.places_scene(guide),
                Step::Approvals => self.actions_scene(guide.approvals),
            }
        };
        let scene = self.card(col()).key("guide-scene").child(scene);
        let top = if wide {
            ((height - 560.0) * 0.46).clamp(12.0, 92.0)
        } else {
            20.0
        };
        let mut body = col()
            .key("guide-body")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .pt(top)
            .pb(16.0)
            .px(4.0)
            .gap(28.0)
            .child(step);
        if !wide {
            body = body.child(scene.w_full().px(20.0).py(24.0));
            let left = self.column(s, guide, server, body).w_full().px(20.0);
            return root.child(left);
        }
        let left = self
            .column(s, guide, server, body)
            .w(448.0)
            .pl(28.0)
            .pr(32.0);
        root.child(left)
            .child(scene.grow(1.0).min_w(0.0).h_full().center().px(40.0))
    }

    /// The left side: the mark, the step and the way back.
    fn column(&self, s: &State, guide: &Guide, server: bool, body: El) -> El {
        let mut foot = row().key("guide-foot").w_full().h(34.0).center_y();
        let back = |key, title| self.quiet(key, title).ml(-10.0);
        if server {
            foot = foot.child(back("guide-back", "Back").on_press(|s: &mut State| {
                s.work = None;
                s.connection.error = None;
            }));
        } else {
            foot = match guide.step {
                Step::Start if s.has_conversations() => foot.child(
                    back("guide-close", "Back to your conversations").on_press(State::leave_guide),
                ),
                Step::Start if s.connection.active().is_some() => foot.child(
                    back("guide-local", "Use this computer instead").on_press(State::disconnect),
                ),
                Step::Start | Step::Folder => foot,
                Step::Browser => {
                    foot.child(back("guide-cancel", "Cancel").on_press(State::cancel_sign_in))
                }
                Step::Plan => foot.child(
                    back("guide-back", "Back").on_press(|s: &mut State| s.show_step(Step::Start)),
                ),
                Step::Approvals => foot.child(
                    back("guide-back", "Back").on_press(|s: &mut State| s.show_step(Step::Folder)),
                ),
            };
            // Signing in again is one step, not the start of a new setup.
            if s.progress == Progress::New && !s.has_conversations() {
                let number = match guide.step {
                    Step::Start | Step::Browser | Step::Plan => 1,
                    Step::Folder => 2,
                    Step::Approvals => 3,
                };
                foot = foot
                    .child(spacer())
                    .child(self.note(&format!("{number} of 3")));
            }
        }
        col()
            .key("guide")
            .h_full()
            .min_h(0.0)
            .pt(18.0)
            .pb(10.0)
            .gap(8.0)
            .child(row().pl(4.0).child(icon(&LOGO, 32.0)))
            .child(body)
            .child(foot.px(4.0))
    }

    fn guide_step(&self, s: &State, guide: &Guide, reduced: bool) -> El {
        let mut step = match guide.step {
            Step::Start => match s.connection.active() {
                Some(paired) => self.server_sign_in(s, guide, &paired.host),
                None => self.start(s),
            },
            Step::Browser => self.browser_step(guide, reduced),
            Step::Plan => col()
                .w_full()
                .gap(24.0)
                .child(self.badge(&REVIEW, self.error, "dux cannot use your plan yet"))
                .child(self.hero(
                    "One permission is missing",
                    "You signed in, but ChatGPT did not let dux use your plan. Sign in again and leave that permission on.",
                ))
                .child(
                    row().child(
                        self.primary("sign-in", "Sign in again")
                            .disabled(s.pending)
                            .on_press(State::sign_in),
                    ),
                ),
            Step::Folder => self.folder_step(s, guide),
            Step::Approvals => self.approvals_step(s, guide),
        };
        if let Some(error) = &s.error {
            step = step.child(self.warning(error));
        }
        step
    }

    fn badge(&self, image: &'static Icon, tint: Color, value: &str) -> El {
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .mb(-12.0)
            .child(icon(image, 16.0).color(tint))
            .child(self.note(value).shrink().min_w(0.0).truncate())
    }

    fn start(&self, s: &State) -> El {
        col()
            .w_full()
            .gap(24.0)
            .child(self.hero(
                "Hand over the work\nand keep talking",
                "Ask for the next thing while dux works on the last. Answers name the message they belong to.",
            ))
            .child(
                row()
                    .flex_wrap()
                    .gap(6.0)
                    .center_y()
                    .child(
                        self.primary("sign-in", "Sign in with ChatGPT")
                            .disabled(s.pending)
                            .on_press(State::sign_in),
                    )
                    .child(
                        self.quiet("welcome-connect", "Connect a VM")
                            .on_press(State::connect_server),
                    ),
            )
            .child(self.fine_print(
                "dux uses the ChatGPT plan you already have. What it reads to do a task is sent to OpenAI.",
            ))
            .child(self.fine_print(
                "On a VM your work keeps going when you close this computer. You can move there later in Settings.",
            ).mt(-14.0))
    }

    fn browser_step(&self, guide: &Guide, reduced: bool) -> El {
        let opened = guide.link.as_ref().is_none_or(|link| link.opened);
        let (title, lead) = if opened {
            (
                "Finish in your browser",
                "Sign in there and allow dux to use your ChatGPT plan. This window continues by itself.",
            )
        } else {
            (
                "Open the link in a browser",
                "dux could not open one here. Copy the link, sign in and allow dux to use your ChatGPT plan.",
            )
        };
        let ready = guide.link.is_some();
        let copy = if guide.copied {
            "Copied"
        } else {
            "Copy the link"
        };
        let copying = |s: &mut State, tx: &mut Tx| {
            if let Some(guide) = &mut s.guide
                && let Some(link) = &guide.link
            {
                tx.copy(&link.url);
                guide.copied = true;
            }
        };
        let actions = if opened {
            row()
                .child(
                    self.primary("open-page", "Open the page again")
                        .disabled(!ready)
                        .on_press(State::reopen_page),
                )
                .child(
                    self.quiet("copy-link", copy)
                        .disabled(!ready)
                        .on_press(copying),
                )
        } else {
            row().child(self.primary("copy-link", copy).on_press(copying))
        };
        let mut paste = col().w_full().gap(8.0).child(
            row().child(
                self.button("toggle-paste", "The browser is on another computer")
                    .expanded(guide.pasting)
                    .gap(6.0)
                    .pr(8.0)
                    .hover(Color::TRANSPARENT)
                    .child(self.chevron(guide.pasting))
                    .child(
                        self.label("The browser is on another computer")
                            .color(self.muted),
                    )
                    .on_press(|s: &mut State| {
                        if let Some(guide) = &mut s.guide {
                            guide.pasting = !guide.pasting;
                        }
                    }),
            ),
        );
        if guide.pasting {
            paste = paste
                .child(self.fine_print(
                    "After you sign in, that browser shows a page it cannot open. Copy its address, paste it here and press Enter.",
                ))
                .child(
                    row().w_full().child(
                        self.field().child(
                            text_input(&guide.address, LABEL)
                                .key("paste-address")
                                .label("Address of the page")
                                .placeholder("http://127.0.0.1…", self.muted)
                                .color(self.ink)
                                .single_line()
                                .min_w(0.0)
                                .grow(1.0)
                                .on_edit(|s: &mut State| match &mut s.guide {
                                    Some(guide) => &mut guide.address,
                                    // Never drawn without a guide. The handler needs a field.
                                    None => &mut s.new_name,
                                })
                                .on_submit(State::paste_address),
                        ),
                    ),
                );
            if let Some(refused) = guide.link.as_ref().and_then(|link| link.refused.as_deref()) {
                paste = paste.child(self.warning(refused));
            }
        }
        col()
            .w_full()
            .gap(24.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .mb(-12.0)
                    .child(self.spinner("sign-in", reduced))
                    .child(self.note("Waiting for ChatGPT")),
            )
            .child(self.hero(title, lead))
            .child(actions.flex_wrap().gap(6.0).center_y())
            .child(paste)
    }

    /// A paired window cannot change the account, so the user signs in on the server itself.
    fn server_sign_in(&self, s: &State, guide: &Guide, host: &str) -> El {
        let command = dux_client::connection::login_command(host);
        let copied = command.clone();
        let copy = if guide.copied { "Copied" } else { "Copy" };
        col()
            .w_full()
            .gap(24.0)
            .child(self.badge(&DONE, self.green, &format!("Connected to {host}")))
            .child(self.hero(
                "Sign in to ChatGPT there",
                "dux runs on that computer, so it uses ChatGPT from there. Run this in a terminal here and open the link it prints.",
            ))
            .child(
                row()
                    .w_full()
                    .padding(12.0)
                    .gap(8.0)
                    .radius(9.0)
                    .fill(self.surface)
                    .border(1.0, self.edge)
                    .child(
                        text(&command)
                            .key("login-command")
                            .font(CODE)
                            .color(self.ink)
                            .selectable(true)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .wrap_anywhere(),
                    )
                    .child(self.quiet("copy-command", copy).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            tx.copy(&copied);
                            if let Some(guide) = &mut s.guide {
                                guide.copied = true;
                            }
                        },
                    )),
            )
            .child(self.fine_print(
                "If the browser ends on a page it cannot open, paste the address of that page into the terminal.",
            ).mt(-12.0))
            .child(
                row().child(
                    self.primary("check-account", if s.pending { "Checking…" } else { "I signed in" })
                        .disabled(s.pending)
                        .on_press(State::check_account),
                ),
            )
    }

    fn folder_step(&self, s: &State, guide: &Guide) -> El {
        let mut step = col().w_full().gap(20.0);
        let account = guide.email.as_ref().map_or_else(
            || "Signed in to ChatGPT".into(),
            |email| format!("Signed in as {email}"),
        );
        let place = s.connection.active().map(|paired| paired.host.as_str());
        let known = guide.repositories.as_deref().unwrap_or_default();
        let lead = match (place, known.is_empty()) {
            (None, false) => "Pick a folder and dux can work in it. You used these last.".into(),
            (None, true) => "Pick a folder and dux can work in it.".into(),
            (Some(host), _) => format!("Pick a folder on {host} and dux can work in it."),
        };
        step = step
            .child(self.badge(&DONE, self.green, &account).mb(-8.0))
            .child(self.hero("Where is your project?", &lead));
        let mut list = col()
            .key("repositories")
            .role("radiogroup")
            .label("Projects")
            .w_full()
            .gap(2.0);
        if guide.repositories.is_none() {
            list = list.child(self.note("Looking for projects…").px(12.0).py(8.0));
        }
        for (index, folder) in known.iter().take(SHOWN).enumerate() {
            let chosen = guide.folder.as_ref() == Some(folder);
            let name = folder_name(folder);
            let path = folder.clone();
            let mut item = self
                .button(&format!("repository-{index}"), name)
                .role("radio")
                .checked(chosen)
                .w_full()
                .h(38.0)
                .px(12.0)
                .gap(10.0)
                .hover(self.selected)
                .child(icon(&FOLDER, 16.0).color(if chosen { self.ink } else { self.muted }))
                .child(self.label(name).max_w(200.0).truncate())
                .child(spacer())
                .child(
                    self.note(&short_path(folder))
                        .max_w(210.0)
                        .truncate()
                        .elide_head()
                        .help_when_truncated(folder),
                )
                .on_press(move |s: &mut State| s.choose_folder(path.clone()));
            if chosen {
                item = item.fill(self.selected);
            }
            list = list.child(item);
        }
        list = list.child(
            self.button("guide-browse", "Choose another folder")
                .w_full()
                .h(38.0)
                .px(12.0)
                .gap(10.0)
                .hover(self.selected)
                .child(icon(&PLUS, 16.0).color(self.muted))
                .child(self.label("Choose another folder…").color(self.muted))
                .child(spacer())
                .on_press(|s: &mut State, tx: &mut Tx| s.browse(Goal::Guide, tx)),
        );
        let mut actions = row().w_full().gap(6.0).center_y();
        if let Some(folder) = &guide.folder {
            actions = actions.child(
                self.primary("use-repository", &format!("Use {}", folder_name(folder)))
                    .shrink()
                    .min_w(0.0)
                    .on_press(|s: &mut State| s.show_step(Step::Approvals)),
            );
        }
        step.child(list).child(
            actions.child(
                self.quiet("skip-folder", "Start without a folder")
                    .on_press(State::finish_guide),
            ),
        )
    }

    fn approvals_step(&self, s: &State, guide: &Guide) -> El {
        let name = guide.folder.as_deref().map_or("the project", folder_name);
        let mut list = col()
            .key("guide-approvals")
            .role("radiogroup")
            .label("When dux asks")
            .w_full()
            .gap(2.0);
        for (key, title, line, mode) in [
            (
                "guide-auto",
                "Auto",
                "dux edits files right away. A model checks riskier commands first, and dux asks you when it has a concern.",
                Approvals::Auto,
            ),
            (
                "guide-ask",
                "Ask",
                "dux asks before every edit, command and helper.",
                Approvals::Ask,
            ),
            (
                "guide-full",
                "Full access",
                "dux runs everything without a check.",
                Approvals::Full,
            ),
        ] {
            let chosen = guide.approvals == mode;
            let dot = el().size(16.0, 16.0).radius(8.0).mt(2.0);
            let dot = if chosen {
                dot.border(5.0, self.accent)
            } else {
                dot.border(1.4, self.muted)
            };
            let mut item = row()
                .key(key)
                .role("radio")
                .label(title)
                .checked(chosen)
                .focusable(true)
                .w_full()
                .items_start()
                .gap(11.0)
                .px(12.0)
                .py(10.0)
                .radius(9.0)
                .hover(self.selected)
                .focus_ring(1.5, 1.0, self.accent)
                .child(dot)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(self.label(title))
                        .child(self.fine_print(line)),
                )
                .on_press(move |s: &mut State| {
                    if let Some(guide) = &mut s.guide {
                        guide.approvals = mode;
                    }
                });
            if chosen {
                item = item.fill(self.selected);
            }
            list = list.child(item);
        }
        let open = if s.pending {
            "Opening…".into()
        } else {
            format!("Open {name}")
        };
        col()
            .w_full()
            .gap(20.0)
            .child(self.hero(
                "When should dux ask you?",
                &format!("Commands run as you, so they can reach files outside {name} too."),
            ))
            .child(list)
            .child(
                row()
                    .flex_wrap()
                    .gap(14.0)
                    .center_y()
                    .child(
                        self.primary("open-project", &open)
                            .disabled(s.pending)
                            .on_press(State::begin),
                    )
                    .child(self.note("Change it any time in Settings.")),
            )
    }

    /// A finished answer arriving while the user talks about something else.
    fn talk_scene(&self, reduced: bool) -> El {
        let mine = |value: &str| {
            row().w_full().justify_end().child(
                text(value)
                    .font(BODY)
                    .color(self.ink)
                    .px(14.0)
                    .py(8.0)
                    .max_w(360.0)
                    .wrap()
                    .radius(14.0)
                    .fill(self.surface)
                    .border(1.0, self.edge),
            )
        };
        let theirs = |value: &str| text(value).font(BODY).color(self.ink).w_full().wrap();
        let late = col()
            .w_full()
            .gap(6.0)
            .child(
                row()
                    .gap(9.0)
                    .center_y()
                    .child(el().size(2.0, 18.0).fill(self.accent))
                    .child(self.note("Sign-in is broken in Safari. Fix it.")),
            )
            .child(theirs(
                "Fixed. Safari was dropping the session cookie. All 42 tests pass.",
            ));
        let lines = [
            (0.4, mine("Sign-in is broken in Safari. Fix it.")),
            (1.4, theirs("On it. I'll find the cause first.")),
            (2.8, mine("Meanwhile, what does checkout.ts do?")),
            (
                4.0,
                theirs("It adds up the cart, applies the discount and starts the payment."),
            ),
            (6.0, late),
        ];
        let mut talk = col()
            .key("scene-talk")
            .role("img")
            .label("An answer arrives while you ask about something else")
            .inert()
            .w_full()
            .max_w(460.0)
            .gap(20.0);
        for (delay, line) in lines {
            talk = talk.child(if reduced {
                line
            } else {
                line.sequence(Sequence::new(ARRIVE).delay(delay))
            });
        }
        talk
    }

    /// What the names in the sidebar mean, with the chosen folder in place.
    fn places_scene(&self, guide: &Guide) -> El {
        let name = guide.folder.as_deref().map_or("Your project", folder_name);
        let place = |image: &'static Icon, name: &str, indent: f32, active: bool, line: &str| {
            let tint = if active { self.ink } else { self.muted };
            let mut item = row()
                .w(188.0)
                .h(34.0)
                .pl(10.0 + indent)
                .pr(10.0)
                .gap(9.0)
                .center_y()
                .radius(8.0)
                .child(icon(image, 15.0).color(tint))
                .child(self.label(name).color(tint).shrink().min_w(0.0).truncate());
            if active {
                item = item.fill(self.selected);
            }
            row()
                .w_full()
                .gap(22.0)
                .items_start()
                .child(item)
                .child(self.note(line).grow(1.0).shrink().min_w(0.0).py(8.0).wrap())
        };
        col()
            .key("scene-places")
            .inert()
            .w_full()
            .max_w(520.0)
            .gap(6.0)
            .child(
                place(
                    &HOME,
                    "Main",
                    0.0,
                    false,
                    "For anything that needs no folder.",
                )
                .mb(14.0),
            )
            .child(place(
                &FOLDER,
                name,
                0.0,
                true,
                "A project is a folder. dux can read it, edit it and run commands there.",
            ))
            .child(place(
                &TOPIC,
                "General",
                24.0,
                false,
                "A Space is one conversation about it. This one is ready for you.",
            ))
            .child(place(
                &TOPIC,
                "Checkout",
                24.0,
                false,
                "Add another when a subject deserves its own.",
            ))
    }

    fn actions_scene(&self, mode: Approvals) -> El {
        let mut table = col()
            .key("scene-actions")
            .inert()
            .w_full()
            .max_w(480.0)
            .child(self.note("When dux wants to").pb(8.0));
        for (index, (name, code, auto)) in ACTIONS.into_iter().enumerate() {
            let outcome = match mode {
                Approvals::Auto => auto,
                Approvals::Ask => Outcome::Asks,
                Approvals::Full => Outcome::Runs,
            };
            let (line, asks) = match outcome {
                Outcome::Runs => ("Runs", false),
                Outcome::Checked => ("Checked, then runs", false),
                Outcome::CheckedThenAsks => ("Checked, then asks you", true),
                Outcome::Asks => ("Asks you", true),
            };
            if index > 0 {
                table = table.child(el().w_full().h(1.0).fill(self.edge));
            }
            table = table.child(
                row()
                    .w_full()
                    .h(42.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(name)
                            .font(if code { CODE } else { LABEL })
                            .color(self.ink)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(spacer())
                    .child(
                        self.note(line)
                            .color(if asks { self.ink } else { self.muted }),
                    )
                    .child(if asks {
                        icon(&REVIEW, 16.0).color(self.accent)
                    } else {
                        icon(&DONE, 16.0).color(self.green)
                    }),
            );
        }
        let question = match mode {
            Approvals::Auto => Some((
                "Run git push --force",
                "This replaces the history on the server. You did not ask for that.",
            )),
            Approvals::Ask => Some(("Edit src/login.ts", "Keeps the session cookie in Safari.")),
            Approvals::Full => None,
        };
        // The same height in every mode, so choosing one does not move the table.
        let mut slot = col().w_full().h(140.0).pt(20.0);
        if let Some((title, line)) = question {
            let pill = |value: &str, strong: bool| {
                let pill = row().h(30.0).px(13.0).radius(8.0).center();
                if strong {
                    pill.fill(self.outgoing)
                        .child(self.label(value).color(self.outgoing_ink))
                } else {
                    pill.border(1.0, self.edge).child(self.label(value))
                }
            };
            slot = slot.child(
                col()
                    .w_full()
                    .padding(14.0)
                    .gap(3.0)
                    .radius(12.0)
                    .fill(self.accent.alpha(0.07))
                    .border(1.0, self.edge)
                    .child(text(title).font(TITLE).color(self.ink))
                    .child(self.fine_print(line))
                    .child(
                        row()
                            .gap(6.0)
                            .pt(9.0)
                            .child(pill("Allow once", true))
                            .child(pill("Reject", false)),
                    ),
            );
        }
        table.child(slot)
    }

    /// Where dux runs when it is not this computer, and what has to be ready there.
    fn server_scene(&self) -> El {
        let place = |title: &str, line: &str, active: bool| {
            col()
                .grow(1.0)
                .w(0.0)
                .padding(14.0)
                .gap(2.0)
                .radius(11.0)
                .border(1.0, if active { self.accent } else { self.edge })
                .child(self.label(title))
                .child(self.fine_print(line))
        };
        let link = col()
            .w(56.0)
            .center()
            .gap(4.0)
            .child(self.note("SSH"))
            .child(el().w_full().h(1.0).fill(self.muted));
        let mut scene = col()
            .key("scene-server")
            .w_full()
            .max_w(500.0)
            .gap(18.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .child(place("This computer", "The window you talk in", false))
                    .child(link)
                    .child(place("Your VM", "dux and your projects", true)),
            )
            .child(self.note("What the VM needs").pt(10.0));
        for (number, title, line) in [
            (
                "1",
                "SSH that already works",
                "dux uses your keys. Connect once in a terminal first, so this computer trusts the VM.",
            ),
            (
                "2",
                "The dux command",
                "Put it in ~/.local/bin on the VM. dux then offers to start it there and keep it running.",
            ),
            (
                "3",
                "Your ChatGPT account",
                "You sign in on the VM after connecting. dux shows the command to run.",
            ),
        ] {
            scene = scene.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_start()
                    .child(self.note(number).w(16.0).color(self.accent))
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .child(self.label(title))
                            .child(self.fine_print(line)),
                    ),
            );
        }
        scene
    }

    /// For someone with conversations to read. The guide opens only when they ask for it.
    pub(super) fn signed_out(&self) -> El {
        row()
            .key("signed-out")
            .w_full()
            .min_h(42.0)
            .pl(14.0)
            .pr(6.0)
            .gap(10.0)
            .center_y()
            .radius(11.0)
            .border(1.0, self.edge)
            .child(icon(&REVIEW, 16.0).color(self.accent))
            .child(
                self.label("Sign in to ChatGPT to keep going")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                self.button("sign-in-again", "Sign in")
                    .px(12.0)
                    .child(self.label("Sign in"))
                    .on_press(State::open_guide),
            )
    }

    /// Shown once, above the first task after the guide.
    pub(super) fn first_work(&self) -> El {
        col()
            .key("first-work")
            .mx(14.0)
            .mb(8.0)
            .padding(14.0)
            .gap(3.0)
            .radius(12.0)
            .fill(self.surface)
            .border(1.0, self.edge)
            .child(self.label("dux is working on it here"))
            .child(self.fine_print(
                "It may give parts of a task to helpers. Ask for something else meanwhile, or close the window. The work goes on.",
            ))
            .child(
                row().pt(5.0).child(
                    self.button("got-it", "Got it")
                        .px(10.0)
                        .ml(-10.0)
                        .child(self.label("Got it"))
                        .on_press(|s: &mut State| s.remember(Progress::Done)),
                ),
            )
    }
}
