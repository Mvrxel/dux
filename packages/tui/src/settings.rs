use super::{
    art::Mark,
    theme::{Colors, Preferences, Profile, Styles},
};
use opentui::{
    input::KeyEventKind,
    prelude::{
        Align, App, BorderStyle, Container, Custom, Edge, Input, Justify, KeyCode, KeyEvent,
        Length, Modifiers, MousePointer, Stylize, Text, View, Widget, WrapMode,
    },
};
use std::{cell::RefCell, rc::Rc};

const CONTROLS: [&str; 4] = ["Theme", "Mode", "Home art", "Chat width"];
const PAGE: usize = 10;

fn shortcuts(app: &App, styles: &Styles) -> View {
    let keys = View::new(app).row().padding_x(1);
    for column in [
        [
            ("/", "Commands"),
            ("F12", "Dev tools"),
            ("Ctrl+R", "Steer"),
            ("Ctrl+C", "Quit"),
        ],
        [
            ("Ctrl+T", "Activity"),
            ("Ctrl+O", "Draft"),
            ("Ctrl+P", "Previous"),
            ("Ctrl+L", "Latest"),
        ],
    ] {
        let list = View::new(app).grow(1.0);
        for (key, action) in column {
            list.add(
                &View::new(app)
                    .row()
                    .child(&styles.text(app, key).width(8))
                    .child(&styles.muted(app, action)),
            );
        }
        keys.add(&list);
    }
    keys
}

#[derive(Default)]
struct Picker {
    direct: bool,
    query: String,
    cursor: usize,
}

impl Picker {
    fn matches(&self, profile: &Profile) -> Vec<usize> {
        let query = self.query.to_ascii_lowercase();
        profile
            .schemes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.name.to_ascii_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect()
    }

    fn filter(&mut self, text: &str) {
        self.query.extend(
            text.chars()
                .filter(|c| c.is_ascii_graphic() || *c == ' ')
                .take(32_usize.saturating_sub(self.query.len())),
        );
        self.cursor = 0;
    }
}

type Apply = Box<dyn Fn(&Preferences, Colors)>;

pub(super) struct Appearance {
    pub profile: Profile,
    pub styles: Rc<Styles>,
    pub apply: Apply,
}

struct Settings {
    appearance: Appearance,
    selected: usize,
    picker: Option<Picker>,
    composer: Input,
    overlay: View,
    dialog: View,
    title: Text,
    about: View,
    logo: Custom<Mark>,
    options: View,
    rows: [(View, Text); 4],
    help: View,
    search: Text,
    list: View,
    results: Vec<(View, Text, Text)>,
    hint: Text,
}

impl Settings {
    fn open(&mut self, app: &App, direct: bool) {
        app.blur();
        self.overlay.visible(true);
        self.selected = 0;
        if direct {
            self.choose(true);
        }
        self.render(app);
    }

    fn choose(&mut self, direct: bool) {
        self.picker = Some(Picker {
            cursor: self.appearance.profile.current(),
            direct,
            ..Picker::default()
        });
    }

    fn back(&mut self, app: &App) {
        if self.picker.take().is_none_or(|picker| picker.direct) {
            self.overlay.visible(false);
            self.composer.focus();
        }
        self.render(app);
    }

    fn save(&mut self, app: &App) {
        let profile = &mut self.appearance.profile;
        if let Err(e) = profile.save() {
            profile.warning = Some(format!("Could not save settings. {e}"));
        }
        if profile.warning.is_some() {
            self.picker = None;
        }
        if self.picker.is_some() {
            self.back(app);
        } else {
            self.render(app);
        }
    }

    fn change(&mut self, app: &App, index: usize, forward: bool) {
        self.selected = index;
        let prefs = &mut self.appearance.profile.prefs;
        match index {
            0 => {
                self.choose(false);
                self.render(app);
                return;
            }
            1 => prefs.mode = prefs.mode.cycle(forward),
            2 => prefs.minimal = !prefs.minimal,
            _ => prefs.full_width = !prefs.full_width,
        }
        self.save(app);
    }

    fn page_size(&self) -> usize {
        match self.overlay.rect().height {
            h if h >= 18.0 => PAGE,
            h if h >= 12.0 => 7,
            _ => 3,
        }
    }

    fn confirm(&mut self, app: &App, row: Option<usize>) {
        let Some(picker) = &self.picker else { return };
        let page = self.page_size();
        let cursor = row.map_or(picker.cursor, |i| picker.cursor / page * page + i);
        let profile = &mut self.appearance.profile;
        if let Some(scheme) = picker
            .matches(profile)
            .get(cursor)
            .and_then(|i| profile.schemes.get(*i))
        {
            profile.prefs.theme.clone_from(&scheme.name);
            self.save(app);
        }
    }

    fn key(&mut self, app: &App, key: &KeyEvent) {
        let prev = key.matches("up") || key.matches("shift+tab");
        let next = key.matches("down") || key.matches("tab");
        if key.matches("esc") || (key.matches("f2") && key.kind == KeyEventKind::Press) {
            self.back(app);
            return;
        }
        if let Some(picker) = &mut self.picker {
            if key.matches("enter") {
                self.confirm(app, None);
                return;
            }
            let count = picker.matches(&self.appearance.profile).len().max(1);
            if prev {
                picker.cursor = (picker.cursor + count - 1) % count;
            } else if next {
                picker.cursor = (picker.cursor + 1) % count;
            } else if key.matches("backspace") {
                picker.query.pop();
                picker.cursor = 0;
            } else if key.matches("ctrl+u") {
                picker.query.clear();
                picker.cursor = self.appearance.profile.current();
            } else if let KeyCode::Char(ch) = key.code
                && matches!(key.modifiers, Modifiers::NONE | Modifiers::SHIFT)
            {
                picker.filter(&ch.to_string());
            }
        } else if prev {
            self.selected = (self.selected + CONTROLS.len() - 1) % CONTROLS.len();
        } else if next {
            self.selected = (self.selected + 1) % CONTROLS.len();
        } else if key.matches("left")
            || key.matches("right")
            || key.matches("enter")
            || key.matches("space")
        {
            self.change(app, self.selected, !key.matches("left"));
            return;
        }
        self.render(app);
    }

    fn render(&self, app: &App) {
        let Appearance {
            profile,
            styles,
            apply,
        } = &self.appearance;
        let matches = self
            .picker
            .as_ref()
            .map(|p| p.matches(profile))
            .unwrap_or_default();
        let selected = self
            .picker
            .as_ref()
            .and_then(|p| matches.get(p.cursor))
            .copied()
            .unwrap_or_else(|| profile.current());
        let colors = profile.colors(app, selected);
        let t = colors.ui;
        if t != app.theme() {
            styles.apply(app, t);
        }
        let prefs = &profile.prefs;
        apply(prefs, colors);
        if !self.overlay.is_visible() {
            return;
        }
        let rect = self.overlay.rect();
        let wide = rect.width >= 51.0;
        let picking = self.picker.is_some();
        let spacious = rect.height >= if picking { 18.0 } else { 17.0 };
        self.dialog
            .padding_x(if wide { 2 } else { 0 })
            .gap(u16::from(spacious))
            .bg(t.surface)
            .border_color(t.highlight_bg);
        self.overlay.bg(t.background.with_alpha(206));
        self.about
            .visible(!picking && spacious && rect.width >= 36.0);
        self.help
            .visible(!picking && rect.height >= 22.0 && rect.width >= 38.0);
        self.options.visible(!picking);
        self.list.visible(picking);
        self.search.visible(picking);
        self.hint.visible(rect.height >= 8.0).fg(t.muted);
        if let Some(picker) = &self.picker {
            if matches.len() > self.page_size() {
                self.title.set_text(vec![
                    "Choose theme".fg(t.foreground),
                    format!(" {}/{}", picker.cursor + 1, matches.len()).fg(t.muted),
                ]);
            } else {
                self.title.set_text("Choose theme");
            }
            self.render_picker(app, picker, &matches);
            self.hint.set_text(if wide {
                "↑↓ Preview    Enter Apply    Esc Cancel"
            } else {
                "↑↓ Preview   Enter Apply"
            });
            return;
        }
        self.title.set_text("Settings");
        self.logo.update(|mark| mark.0 = colors);
        let values = [
            format!("{}  ›", prefs.theme),
            format!("‹ {} ›", prefs.mode.name()),
            format!("‹ {} ›", if prefs.minimal { "Logo" } else { "Landscape" }),
            format!("‹ {} ›", if prefs.full_width { "Full" } else { "Centered" }),
        ];
        for (i, ((row, label), value)) in self.rows.iter().zip(values).enumerate() {
            let active = self.selected == i;
            row.bg(if active { t.highlight_bg } else { t.surface });
            label
                .set_text(value)
                .fg(if active { t.accent } else { t.muted });
        }
        if let Some(warning) = &profile.warning {
            self.hint.set_text(warning).fg(t.warning);
        } else {
            self.hint.set_text(if wide {
                "↑↓ Select    Enter Change    Esc Close"
            } else {
                "↑↓ Select   Enter Change"
            });
        }
    }

    fn render_picker(&self, app: &App, picker: &Picker, matches: &[usize]) {
        let profile = &self.appearance.profile;
        let t = app.theme();
        let query = if picker.query.is_empty() {
            "Type to filter"
        } else {
            &picker.query
        };
        self.search.set_text(vec![
            "› ".fg(t.accent),
            query.fg(if picker.query.is_empty() {
                t.muted
            } else {
                t.foreground
            }),
        ]);
        let page = self.page_size();
        let start = picker.cursor / page * page;
        self.list.height(matches.len().clamp(1, page));
        for (offset, (row, label, swatches)) in self.results.iter().enumerate() {
            let index = start + offset;
            let scheme = matches.get(index).and_then(|i| profile.schemes.get(*i));
            row.visible(offset < page && (scheme.is_some() || offset == 0));
            let Some(scheme) = scheme else {
                row.bg(t.surface);
                label.set_text("No matching themes").fg(t.muted);
                swatches.set_text("");
                continue;
            };
            let active = picker.cursor == index;
            let colors = scheme.colors(profile.prefs.mode.resolve(app));
            let marker = if active { "› " } else { "  " };
            let check = if scheme.name == profile.prefs.theme {
                " ✓"
            } else {
                ""
            };
            row.bg(if active { t.highlight_bg } else { t.surface });
            label
                .set_text(format!("{marker}{}{check}", scheme.name))
                .fg(if active { t.accent } else { t.foreground });
            swatches.set_text(vec![
                "██".fg(colors.ui.background),
                "██".fg(colors.secondary),
                "██".fg(colors.ui.accent),
                "██".fg(colors.ui.foreground),
            ]);
        }
    }
}

pub(super) fn mount(
    app: &App,
    chat: &View,
    trigger: &Text,
    composer: &Input,
    workflow: &str,
    appearance: Appearance,
) -> impl Fn(&App, bool) + 'static {
    let styles = &appearance.styles;
    let close = styles
        .muted(app, "Esc  ×")
        .selectable(false)
        .mouse_pointer(MousePointer::POINTER);
    let title = styles.text(app, "Settings").bold();
    let heading = View::new(app)
        .row()
        .padding_x(1)
        .justify(Justify::SpaceBetween)
        .child(&title)
        .child(&close);
    let logo = Custom::new(
        app,
        Mark(appearance.profile.colors(app, appearance.profile.current())),
    )
    .size(13, 6);
    let dimensions = styles.muted(app, "");
    let about = View::new(app)
        .row()
        .padding_x(1)
        .align_items(Align::Center)
        .gap(2)
        .child(&logo)
        .child(
            &View::new(app)
                .child(
                    &View::new(app)
                        .row()
                        .child(&styles.text(app, "dux").bold())
                        .child(&styles.muted(app, format!("  v{}", env!("CARGO_PKG_VERSION")))),
                )
                .child(&styles.muted(app, format!("{workflow} workflow")))
                .child(&dimensions),
        );
    let line = || {
        Text::new(app, "")
            .selectable(false)
            .wrap(WrapMode::None)
            .truncate(true)
            .min_width(0)
    };
    let item = || {
        View::new(app)
            .row()
            .justify(Justify::SpaceBetween)
            .padding_x(1)
            .height(1)
            .mouse_pointer(MousePointer::POINTER)
    };
    let options = View::new(app);
    let rows = CONTROLS.map(|label| {
        let value = line();
        let row = item()
            .child(&styles.text(app, label).selectable(false).shrink(0.0))
            .child(&value);
        options.add(&row);
        (row, value)
    });
    let help = shortcuts(app, styles);
    let search = line().margin_x(1);
    let list = View::new(app);
    let results = (0..PAGE)
        .map(|_| {
            let label = line();
            let swatches = line().shrink(0.0);
            let row = item().child(&label).child(&swatches);
            list.add(&row);
            (row, label, swatches)
        })
        .collect();
    let hint = line().margin_x(1);
    let dialog = View::new(app)
        .width(Length::Percent(100.0))
        .max_width(54)
        .border(BorderStyle::Rounded)
        .child(&heading)
        .child(&about)
        .child(&options)
        .child(&help)
        .child(&search)
        .child(&list)
        .child(&hint)
        .on_mouse(|cx, _| cx.stop_propagation());
    let overlay = View::new(app)
        .absolute()
        .position(Edge::All, 0)
        .align_items(Align::Center)
        .justify(Justify::Center)
        .visible(false)
        .child(&dialog);
    chat.add(&overlay);
    let settings = Rc::new(RefCell::new(Settings {
        appearance,
        selected: 0,
        picker: None,
        composer: composer.clone(),
        overlay: overlay.clone(),
        dialog,
        title,
        about,
        logo,
        options,
        rows,
        help,
        search,
        list,
        results,
        hint,
    }));
    {
        let view = settings.borrow();
        view.render(app);
        for (index, (row, value)) in view.rows.iter().enumerate() {
            let weak = Rc::downgrade(&settings);
            let value = value.clone();
            row.on_click(move |cx, event| {
                if let Some(settings) = weak.upgrade() {
                    let left = f64::from(event.x) == value.rect().screen_x.floor();
                    settings.borrow_mut().change(cx, index, !left);
                }
            });
        }
        for (index, (row, _, _)) in view.results.iter().enumerate() {
            let weak = Rc::downgrade(&settings);
            row.on_click(move |cx, _| {
                if let Some(settings) = weak.upgrade() {
                    settings.borrow_mut().confirm(cx, Some(index));
                }
            });
        }
    }
    let resize = Rc::downgrade(&settings);
    overlay.on_resize(move |cx, _| {
        let (cols, lines) = cx.size();
        dimensions.set_text(format!("{cols} × {lines}"));
        if let Some(settings) = resize.upgrade() {
            settings.borrow().render(cx);
        }
    });
    let back = Rc::downgrade(&settings);
    let dismiss = move |cx: &mut opentui::prelude::Cx<'_>, _: &opentui::prelude::MouseEvent| {
        if let Some(settings) = back.upgrade() {
            settings.borrow_mut().back(cx);
        }
    };
    close.on_click(dismiss.clone());
    overlay.on_click(dismiss);
    let trigger_settings = Rc::clone(&settings);
    trigger.on_click(move |cx, _| trigger_settings.borrow_mut().open(cx, false));
    let system = Rc::clone(&settings);
    app.on_theme_mode(move |cx, _| system.borrow().render(cx));
    let pasted = Rc::clone(&settings);
    app.on_paste(move |cx, text| {
        let mut settings = pasted.borrow_mut();
        if settings.overlay.is_visible() {
            if let Some(picker) = &mut settings.picker {
                picker.filter(text);
                settings.render(cx);
            }
            cx.stop_propagation();
        }
    });
    let chat = chat.clone();
    let keys = Rc::clone(&settings);
    app.on_key_capture(move |cx, key| {
        if !chat.is_visible() || key.matches("ctrl+c") || key.matches("ctrl+z") {
            return;
        }
        if !overlay.is_visible() {
            if !key.matches("f2") {
                return;
            }
            if key.kind == KeyEventKind::Press {
                keys.borrow_mut().open(cx, false);
            }
        } else if key.kind != KeyEventKind::Release {
            keys.borrow_mut().key(cx, key);
        }
        cx.stop_propagation();
    });
    move |app, direct| settings.borrow_mut().open(app, direct)
}
