use super::*;
use crate::preview::{Action, Viewport};

static GLOBE: Icon = Icon {
    name: "preview-globe",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="12" cy="12" r="9.5"/><ellipse cx="12" cy="12" rx="4" ry="9.5"/><path d="M2.5 12h19"/></g>"#,
};
static RELOAD: Icon = Icon {
    name: "preview-reload",
    view: 24.0,
    body: r#"<path d="M20 11a8 8 0 1 0-2 6M20 5v6h-6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

impl State {
    fn show_page(&mut self) {
        self.preview.open(self.connection.wake.clone());
    }
}

impl Palette {
    pub(super) fn preview_entry(&self) -> El {
        row().w_full().px(16.0).pb(10.0).child(
            self.button("open-preview", "Open web preview")
                .w_full()
                .h(36.0)
                .px(11.0)
                .gap(9.0)
                .radius(11.0)
                .fill(self.track)
                .child(icon(&GLOBE, 16.0).color(self.accent))
                .child(self.label("Web preview"))
                .child(spacer())
                .child(
                    icon(&BACK, 12.0)
                        .rotate(std::f32::consts::PI)
                        .color(self.muted),
                )
                .on_press(|s: &mut State| s.open_work(Work::Preview)),
        )
    }

    pub(super) fn preview(&self, s: &State, width: f32, height: f32, reduced: bool) -> El {
        let preview = &s.preview;
        let fit = Viewport::fit(width - 32.0, height - 211.0);
        let loaded = preview.frame.is_some();
        let mut field = self
            .field()
            .radius(12.0)
            .gap(6.0)
            .child(if preview.busy {
                self.spinner("preview", reduced)
            } else {
                icon(&GLOBE, 15.0).color(self.muted)
            })
            .child(
                text_input(&preview.address, LABEL)
                    .key("preview-url")
                    .label("Web address")
                    .placeholder("localhost:3000", self.muted)
                    .color(self.ink)
                    .single_line()
                    .autofocus()
                    .grow(1.0)
                    .min_w(0.0)
                    .shrink()
                    .disabled(preview.busy)
                    .on_edit(|s: &mut State| &mut s.preview.address)
                    .on_input_change(|s: &mut State, _: &mut Tx| s.preview.error = None)
                    .on_submit(|s: &mut State, _: &mut Tx| s.show_page()),
            );
        if loaded {
            field = field.child(
                self.tool("preview-reload", "Reload page", &RELOAD)
                    .help("Reload")
                    .disabled(preview.busy)
                    .on_press(|s: &mut State| s.preview.send(Action::Reload)),
            );
        }
        let bar = row().w_full().center_y().gap(6.0).child(field).child(
            self.button("preview-go", "Load page")
                .px(12.0)
                .h(34.0)
                .radius(12.0)
                .fill(self.outgoing)
                .hover(self.accent)
                .child(self.label("Go").color(self.outgoing_ink))
                .disabled(preview.busy)
                .on_press(State::show_page),
        );
        let mode = |key: &str, title: &str, viewport: Viewport| {
            let active = preview.viewport == viewport;
            self.button(key, title)
                .px(7.0)
                .h(27.0)
                .role("tab")
                .a11y_selected(active)
                .fill(if active {
                    self.surface
                } else {
                    Color::TRANSPARENT
                })
                .child(
                    self.note(title)
                        .color(if active { self.ink } else { self.muted }),
                )
                .disabled(preview.busy)
                .on_press(move |s: &mut State| {
                    if s.preview.viewport != viewport {
                        s.preview.send(Action::Resize(viewport));
                    }
                })
        };
        let mut controls = row()
            .w_full()
            .center_y()
            .gap(2.0)
            .child(
                row()
                    .role("tablist")
                    .label("Viewport")
                    .padding(3.0)
                    .radius(11.0)
                    .fill(self.track)
                    .child(mode("preview-fit", "Fit", fit))
                    .child(mode("preview-desktop", "Desktop", Viewport::Desktop))
                    .child(mode("preview-phone", "Phone", Viewport::Phone)),
            )
            .child(spacer());
        if let Some(frame) = &preview.frame {
            controls = controls.child(
                self.tool("preview-back", "Previous page", &BACK)
                    .help("Back")
                    .disabled(!frame.back || preview.busy)
                    .on_press(|s: &mut State| s.preview.send(Action::Back)),
            );
            for (key, title, delta, angle) in [
                ("preview-up", "Scroll up", -620, std::f32::consts::PI),
                ("preview-down", "Scroll down", 620, 0.0),
            ] {
                controls = controls.child(
                    self.button(key, title)
                        .w(30.0)
                        .help(title)
                        .child(icon(&CHEVRON, 15.0).rotate(angle).color(self.muted))
                        .disabled(preview.busy)
                        .on_press(move |s: &mut State| s.preview.send(Action::Scroll(delta))),
                );
            }
        }
        let mut body = col()
            .key("preview-canvas")
            .on_layout(move |s: &mut State, _| s.preview.layout(fit))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .radius(16.0)
            .fill(self.track)
            .center()
            .gap(10.0);
        let (w, h) = preview.viewport.size();
        if let Some(frame) = &preview.frame {
            let (w, h) = (f32::from(w), f32::from(h));
            let scale = ((width - 32.0) / w).min((height - 211.0) / h).min(1.0);
            body = body.child(
                el().key("preview-page")
                    .label(frame.url.as_str())
                    .size(w * scale, h * scale)
                    .pixels(&frame.pixels)
                    .radius(14.0)
                    .border(1.0, self.edge)
                    .on_drag(move |s: &mut State, drag, _| {
                        if matches!(drag.phase, rune::Phase::Up)
                            && !drag.cancelled
                            && drag.w > 0.0
                            && drag.h > 0.0
                        {
                            if drag.dy.abs() > 12.0 {
                                s.preview.send(Action::Scroll(if drag.dy > 0.0 {
                                    -550
                                } else {
                                    550
                                }));
                            } else if drag.dx.abs() < 6.0 {
                                s.preview
                                    .send(Action::Click(drag.x * w / drag.w, drag.y * h / drag.h));
                            }
                        }
                    }),
            );
        } else if preview.busy {
            body = body.child(self.note("Loading page…"));
        } else {
            body = body
                .px(18.0)
                .child(
                    el().size(48.0, 48.0)
                        .radius(16.0)
                        .fill(self.accent.alpha(0.10))
                        .center()
                        .child(icon(&GLOBE, 25.0).color(self.accent)),
                )
                .child(text("Preview a website").font(TITLE).color(self.ink))
                .child(self.note("Enter a URL or local server address."));
        }
        let mut view = col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(14.0)
            .pb(12.0)
            .gap(10.0)
            .child(bar)
            .child(controls);
        if let Some(error) = &preview.error {
            view = view.child(self.warning(error).key("preview-error"));
        }
        view.child(body).child(
            row()
                .w_full()
                .center_y()
                .child(if crate::preview::address(&preview.address.text).is_ok() {
                    self.button("preview-external", "Open in browser")
                        .px(6.0)
                        .h(24.0)
                        .child(self.note("Open in browser ↗"))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            let result = crate::preview::address(&s.preview.address.text)
                                .and_then(|url| Ok(tx.open_url_redacted(url.as_str())?));
                            if let Err(error) = result {
                                s.preview.error = Some(error.to_string());
                            }
                        })
                } else {
                    self.note("On this computer").h(24.0)
                })
                .child(spacer())
                .child(self.note(&format!("{w} × {h}"))),
        )
    }
}
