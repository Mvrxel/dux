//! The window for picking a folder on the server.
use super::*;
use crate::folders::{Browser, Goal};
use rune::{Curve, Easing, Transition};

impl Palette {
    fn folder_row(&self, key: &str, name: &str, image: &'static Icon, active: bool) -> El {
        let row = self
            .button(key, name)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(9.0)
            .hover(self.selected)
            .a11y_selected(active)
            .child(icon(image, 15.0).color(self.muted))
            .child(self.label(name).min_w(0.0).shrink().truncate())
            .child(spacer());
        if active { row.fill(self.selected) } else { row }
    }

    fn folder_rows(&self, browser: &Browser) -> El {
        let mut list = col()
            .key("folder-list")
            .role("listbox")
            .label("Folders")
            .w_full()
            .h(300.0)
            .shrink()
            .min_h(0.0)
            .px(8.0)
            .py(6.0)
            .gap(1.0)
            .scroll(ScrollSpec::default());
        let note = |text: &str| {
            self.note(text)
                .key("folder-note")
                .w_full()
                .px(10.0)
                .py(8.0)
                .wrap_anywhere()
        };
        if browser.filter().is_empty()
            && let Some(path) = browser.above()
        {
            list = list.child(
                self.folder_row("folder-up", "Up one folder", &UP, false)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.enter_folder(path.clone(), tx);
                    }),
            );
        }
        match browser.listing() {
            None => return list.child(note("Loading…")),
            Some(Err(error)) => return list.child(self.warning(error).px(10.0).py(8.0)),
            Some(Ok(_)) => (),
        }
        let (names, partial) = browser.matches();
        if names.is_empty() {
            return list.child(note(if browser.filter().is_empty() {
                "No folders inside this one."
            } else {
                "No folder matches."
            }));
        }
        for (index, name) in names.iter().enumerate() {
            let target = (*name).to_owned();
            let key = format!("folder-{index}");
            list = list.child(
                self.folder_row(&key, name, &FOLDER, browser.index == Some(index))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.enter_named(&target, tx)),
            );
        }
        if partial {
            list = list.child(note("There are more folders. Type a name to find one."));
        }
        list
    }

    pub(super) fn browser(&self, s: &State, browser: &Browser, width: f32, height: f32) -> El {
        let (title, verb) = match browser.goal {
            Goal::Project => ("Add a project", "Add"),
            Goal::Space(_) | Goal::Guide => ("Choose a folder", "Use"),
        };
        let target = browser.target();
        let name = target
            .as_deref()
            .map(|path| path.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/"));
        let place = s.connection.active().map_or_else(
            || "On this computer".to_owned(),
            |pairing| format!("On {}", pairing.host),
        );
        let mut field = text_input(&browser.path, LABEL)
            .key("folder-path")
            .label("Folder path")
            .color(self.ink)
            .min_w(0.0)
            .grow(1.0)
            .autofocus()
            .on_edit(|s: &mut State| match &mut s.browser {
                Some(browser) => &mut browser.path,
                // Never drawn without a browser. The handler still needs a field to return.
                None => &mut s.new_name,
            })
            .on_input_change(State::browser_edited)
            .on_input_key(State::folder_key)
            .on_submit(State::submit_folder);
        if let Some(index) = browser.index {
            field = field
                .active_descendant(format!("folder-{index}"))
                .controls("folder-list");
        }
        let can_use = target.is_some() && !s.pending;
        let confirm = self
            .button("use-folder", verb)
            .h(32.0)
            .px(14.0)
            .max_w(240.0)
            .fill(if can_use { self.outgoing } else { self.edge })
            .hover(self.outgoing)
            .child(
                self.label(&name.map_or_else(|| verb.to_owned(), |n| format!("{verb} “{n}”")))
                    .color(if can_use {
                        self.outgoing_ink
                    } else {
                        self.muted
                    })
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
            )
            .disabled(!can_use)
            .on_press(State::use_folder);
        let mut panel = self
            .card(col())
            .key("folder-browser")
            .role("dialog")
            .label(title)
            .w((width - 32.0).min(560.0))
            .max_h(height - 32.0)
            .shadow(12.0, 40.0, self.shadow)
            .modal_tx(true, State::close_browser)
            .transition(Transition::opacity())
            .transition_motion(
                Curve::tween(0.14, Easing::EASE_OUT),
                Curve::tween(0.10, Easing::EASE_OUT),
            )
            .child(
                row()
                    .w_full()
                    .h(48.0)
                    .pl(18.0)
                    .pr(10.0)
                    .gap(8.0)
                    .center_y()
                    .child(text(title).font(TITLE).color(self.ink))
                    .child(self.note(&place).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .child(
                        self.tool("close-folders", "Close", &CLOSE)
                            .on_press(State::close_browser),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .px(16.0)
                    .pb(4.0)
                    .child(self.field().child(field)),
            )
            .child(self.folder_rows(browser));
        if let Some(error) = &s.error {
            panel = panel.child(self.warning(error).px(18.0).py(6.0));
        }
        el().absolute(0.0, 0.0)
            .size(width, height)
            .center()
            .fill(Color::BLACK.alpha(0.36))
            .child(
                panel.child(
                    row()
                        .w_full()
                        .px(16.0)
                        .py(12.0)
                        .gap(10.0)
                        .center_y()
                        .child(
                            self.note("Click a folder to open it, or type a path.")
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(confirm),
                ),
            )
    }
}
