use super::*;
use dux_protocol::device::Access;

impl Palette {
    pub(super) fn connection_row(&self, s: &State) -> El {
        let label = if s.connection.active().is_some() {
            if s.offline { "Offline" } else { "Connected" }
        } else {
            "This computer"
        };
        self.button("connection", "Connection")
            .w_full()
            .h(42.0)
            .px(12.0)
            .radius(13.0)
            .gap(8.0)
            .fill(self.surface)
            .child(self.label("Connection"))
            .child(spacer())
            .child(self.note(label))
            .child(icon(&CHEVRON, 15.0).color(self.muted))
            .on_press(|s: &mut State| s.open_work(Work::Connection))
    }

    pub(super) fn connection(&self, s: &State) -> El {
        let state = &s.connection;
        let mut card = col()
            .key("connection-view")
            .w_full()
            .px(17.0)
            .pb(18.0)
            .gap(12.0)
            .min_h(0.0)
            .shrink()
            .scroll(ScrollSpec::default());
        let title = |label: &str| {
            text(label)
                .font(TextStyle::new(19.0, 600.0).lh(25.0))
                .color(self.ink)
        };
        if state.busy() {
            return card
                .child(title(if state.install {
                    "Setting up dux…"
                } else {
                    "Connecting…"
                }))
                .child(
                    self.note("Opening your conversations securely.")
                        .wrap_anywhere(),
                );
        }
        if let Some(paired) = state.active() {
            let online = !s.offline && !state.revoked && s.session.is_some();
            let status = if state.revoked {
                "Access removed"
            } else if online {
                "Connected"
            } else {
                "Offline"
            };
            let permission = match paired.device.access {
                Access::Read => "Read conversations",
                Access::Work => "Read and request work",
                Access::Approve => "Read, request work and approve actions",
            };
            card = card
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(8.0)
                        .child(el().size(9.0, 9.0).radius(5.0).fill(if online {
                            self.green
                        } else {
                            self.muted
                        }))
                        .child(title(status)),
                )
                .child(
                    col()
                        .w_full()
                        .gap(6.0)
                        .padding(14.0)
                        .fill(self.surface)
                        .radius(16.0)
                        .child(self.label(&paired.host).wrap_anywhere())
                        .child(self.note(&paired.device.name).wrap_anywhere())
                        .child(self.note(permission).wrap_anywhere()),
                )
                .child(
                    self.note("Your work continues on the server when you close dux.")
                        .wrap_anywhere(),
                );
            if !online {
                let action = if state.install {
                    "Set up and reconnect"
                } else if state.revoked {
                    "Pair again"
                } else {
                    "Try again"
                };
                card = card.child(
                    self.button("retry-connection", action)
                        .w_full()
                        .h(40.0)
                        .radius(20.0)
                        .fill(self.ink)
                        .hover(self.ink.alpha(0.9))
                        .child(self.label(action).color(self.background))
                        .on_press(State::connect),
                );
            } else {
                card = card.child(self.note("Reconnects automatically.").wrap_anywhere());
            }
            card = card
                .child(
                    self.button("disconnect", "Disconnect")
                        .w_full()
                        .h(40.0)
                        .radius(20.0)
                        .fill(self.surface)
                        .child(self.label("Disconnect"))
                        .on_press(State::disconnect),
                )
                .child(
                    self.note("Return to the conversations on this computer.")
                        .wrap_anywhere(),
                );
        } else {
            card = card.child(title("Connect to your dux"))
                .child(self.note("Choose a saved computer or enter its address. Your conversations and work stay there.").wrap_anywhere());
            let host = state.host.text.trim();
            let resume = state.saved.as_ref().is_some_and(|p| p.host == host) && !state.revoked;
            let (_, access) = dux_client::connection::device_defaults(state.saved.as_ref(), host);
            let permissions = match access {
                Access::Read => "Uses your SSH access. This device can only read conversations.",
                Access::Work => {
                    "Uses your SSH access. This device can send messages and request work."
                }
                Access::Approve => {
                    "Uses your SSH access. This device can send messages and approve actions."
                }
            };
            card = card.child(
                row()
                    .w_full()
                    .h(42.0)
                    .radius(13.0)
                    .px(12.0)
                    .gap(8.0)
                    .center_y()
                    .fill(self.surface)
                    .child(icon(&SEARCH, 16.0).color(self.muted))
                    .child(
                        text_input(&state.host, LABEL)
                            .key("ssh-host")
                            .label("SSH host or address")
                            .placeholder("Name or address", self.muted)
                            .color(self.ink)
                            .min_w(0.0)
                            .grow(1.0)
                            .on_edit(|s: &mut State| &mut s.connection.host)
                            .on_input_change(|s: &mut State, _: &mut Tx| {
                                s.connection.install = false;
                                s.connection.revoked = false;
                                s.connection.error = None;
                            })
                            .on_submit(|s: &mut State, _: &mut Tx| {
                                if !s.connection.host.text.trim().is_empty()
                                    && !s.connection.install
                                    && !s.connection.revoked
                                {
                                    s.connect();
                                }
                            }),
                    ),
            );
            let needle = host.to_ascii_lowercase();
            for (i, alias) in state
                .hosts
                .iter()
                .filter(|a| a.as_str() != host && a.to_ascii_lowercase().contains(&needle))
                .take(5)
                .enumerate()
            {
                let alias = alias.clone();
                card = card.child(
                    self.button(&format!("saved-host-{i}"), &alias)
                        .w_full()
                        .px(10.0)
                        .h(33.0)
                        .gap(8.0)
                        .child(self.label(&alias).truncate().min_w(0.0).shrink())
                        .child(spacer())
                        .child(self.note("SSH"))
                        .on_press(move |s: &mut State| {
                            s.connection.host = TextEdit::new(&alias);
                            s.connection.error = None;
                            s.connection.install = false;
                            s.connection.revoked = false;
                        }),
                );
            }
            let action = if state.install {
                "Set up and connect"
            } else if state.revoked {
                "Pair again"
            } else if resume {
                "Reconnect"
            } else {
                "Connect"
            };
            if state.install {
                card = card.child(
                    self.note("Set up dux to start automatically and keep working when you close your laptop.")
                        .wrap_anywhere(),
                );
            }
            card = card
                .child(
                    self.button("connect", action)
                        .w_full()
                        .h(40.0)
                        .radius(20.0)
                        .fill(self.ink)
                        .hover(self.ink.alpha(0.9))
                        .child(self.label(action).color(self.background))
                        .disabled(host.is_empty())
                        .opacity(if host.is_empty() { 0.45 } else { 1.0 })
                        .on_press(State::connect),
                )
                .child(self.note(permissions).wrap_anywhere());
        }
        if state.revoked && s.has_drafts() {
            card = card
                .child(
                    self.note("You have unsent drafts on this device.")
                        .wrap_anywhere(),
                )
                .child(
                    self.button("clear-drafts", "Discard unsent drafts")
                        .child(self.label("Discard unsent drafts").color(self.error))
                        .on_press(|s: &mut State| {
                            s.drafts.clear();
                            s.input.clear();
                            s.connection.error = None;
                        }),
                );
        }
        if let Some(error) = &state.error
            && !state.install
        {
            card = card.child(self.warning(error));
        }
        card
    }
}
