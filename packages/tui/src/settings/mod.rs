mod picker;
mod view;

use super::{
    art::Mark,
    theme::{Colors, Preferences, Profile, Styles},
};
use opentui::{
    input::KeyEventKind,
    prelude::{
        App, Container, Custom, Input, Justify, KeyEvent, MousePointer, Stylize, Text, View,
        Widget, WrapMode,
    },
};
use picker::{PAGE, Picker, Results};
use std::{cell::RefCell, rc::Rc};

const CONTROLS: [&str; 4] = ["Theme", "Mode", "Home art", "Chat width"];

/// A one-line label that truncates instead of wrapping.
fn line(app: &App) -> Text {
    Text::new(app, "")
        .selectable(false)
        .wrap(WrapMode::None)
        .truncate(true)
        .min_width(0)
}

/// A clickable row with a label on each side.
fn item(app: &App) -> View {
    View::new(app)
        .row()
        .justify(Justify::SpaceBetween)
        .padding_x(1)
        .height(1)
        .mouse_pointer(MousePointer::POINTER)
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
    themes: Results,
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
            let profile = &self.appearance.profile;
            if prev || next {
                picker.step(next, profile);
            } else {
                picker.edit(key, profile);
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
        self.themes.visible(picking);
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
            self.themes
                .render(app, profile, picker, &matches, self.page_size());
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
}

pub(super) fn mount(
    app: &App,
    chat: &View,
    trigger: &Text,
    composer: &Input,
    workflow: &str,
    appearance: Appearance,
) -> impl Fn(&App, bool) + 'static {
    let (settings, close, dimensions) = view::build(app, chat, composer, workflow, appearance);
    let overlay = settings.overlay.clone();
    let settings = Rc::new(RefCell::new(settings));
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
        for (index, (row, _, _)) in view.themes.rows.iter().enumerate() {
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
