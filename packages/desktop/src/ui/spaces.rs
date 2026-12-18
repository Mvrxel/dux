use super::*;

impl State {
    fn open_space(&mut self, name: String) {
        if self.page.space.name == name {
            self.spaces_open = false;
            self.space_filter.clear();
            self.focus_input = true;
        } else {
            self.post(Command::Space(name));
        }
    }

    fn create_space(&mut self, _: &mut Tx) {
        let name = self.space_filter.text.trim().to_owned();
        if !name.is_empty() {
            self.open_space(name)
        }
    }
}

impl Palette {
    fn space_item(&self, s: &State, name: &str, index: usize) -> El {
        let selected = s.page.space.name == name;
        let target = name.to_owned();
        let body = self
            .button(&format!("space-{index}"), name)
            .w_full()
            .h(38.0)
            .px(11.0)
            .radius(11.0)
            .gap(8.0)
            .child(icon(if name == "Main" { &LAYERS } else { &HASH }, 16.0).color(self.muted))
            .child(self.label(name).min_w(0.0).shrink().truncate())
            .child(spacer())
            .on_press(move |s: &mut State| s.open_space(target.clone()));
        if selected {
            body.fill(self.selected)
        } else {
            body
        }
    }

    pub(super) fn spaces(&self, s: &State, width: f32, overlay: bool) -> El {
        let query = s.space_filter.text.trim().to_lowercase();
        let search = row()
            .w_full()
            .h(36.0)
            .gap(7.0)
            .center_y()
            .px(10.0)
            .radius(11.0)
            .fill(self.track)
            .child(icon(&SEARCH, 15.0).color(self.muted))
            .child(
                text_input(&s.space_filter, LABEL)
                    .key("space-filter")
                    .label("Find or create a space")
                    .placeholder("Find or create", self.muted)
                    .color(self.ink)
                    .min_w(0.0)
                    .grow(1.0)
                    .on_edit(|s: &mut State| &mut s.space_filter)
                    .on_submit(State::create_space),
            );
        let mut header = row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(search.grow(1.0).min_w(0.0));
        if overlay {
            header = header.child(
                self.tool("close-spaces", "Close spaces", &CLOSE)
                    .on_press(|s: &mut State| s.spaces_open = false),
            );
        }
        let mut list = col()
            .w_full()
            .gap(5.0)
            .min_h(0.0)
            .grow(1.0)
            .scroll(ScrollSpec::default())
            .child(self.space_item(s, "Main", 0))
            .child(
                row()
                    .w_full()
                    .pt(14.0)
                    .px(9.0)
                    .center_y()
                    .child(self.note("Spaces"))
                    .child(spacer())
                    .child(self.tool("new-space", "New space", &PLUS).on_press(
                        |s: &mut State, tx: &mut Tx| {
                            s.space_filter.clear();
                            tx.focus("space-filter", false);
                        },
                    )),
            );
        for (index, name) in s.page.names.iter().enumerate() {
            if name != "Main" && name.to_lowercase().contains(&query) {
                list = list.child(self.space_item(s, name, index + 1));
            }
        }
        if !query.is_empty() && !s.page.names.iter().any(|name| name.to_lowercase() == query) {
            list = list.child(
                self.button("create-space", "Create space")
                    .w_full()
                    .px(10.0)
                    .gap(6.0)
                    .child(icon(&PLUS, 15.0).color(self.accent))
                    .child(
                        self.label(&format!("Create “{}”", s.space_filter.text.trim()))
                            .min_w(0.0)
                            .shrink()
                            .truncate(),
                    )
                    .on_press(State::create_space),
            );
        }
        col()
            .key("personal-spaces")
            .role("navigation")
            .label("Spaces")
            .w(width)
            .h_full()
            .fill(self.panel)
            .px(13.0)
            .py(20.0)
            .gap(16.0)
            .child(header)
            .child(list)
    }

    pub(super) fn personal_welcome(&self, s: &State) -> El {
        let mut view = col()
            .w_full()
            .min_h(0.0)
            .grow(1.0)
            .shrink()
            .center()
            .gap(12.0)
            .px(22.0)
            .child(
                text("What’s on your mind?")
                    .font(TextStyle::new(24.0, 600.0).tracking(-0.65))
                    .color(self.ink),
            );
        if s.setup_required && s.connection.active().is_some() {
            return view.child(
                self.note("Sign in to ChatGPT on your dux server to start a conversation.")
                    .wrap_anywhere(),
            );
        }
        if s.setup_required {
            view = view
                .child(self.note("Connect ChatGPT to start a conversation."))
                .child(
                    self.button("sign-in", "Sign in with ChatGPT")
                        .fill(self.ink)
                        .px(18.0)
                        .h(38.0)
                        .child(self.label("Sign in with ChatGPT").color(self.background))
                        .on_press(|s: &mut State| s.post(Command::Login)),
                )
                .child(
                    self.button("welcome-connect", "Connect to an existing dux")
                        .px(14.0)
                        .child(self.label("Connect to an existing dux").color(self.muted))
                        .on_press(|s: &mut State| s.open_work(Work::Connection)),
                );
        }
        view
    }
}
