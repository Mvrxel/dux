use opentui::prelude::{App, Color, Content, Input, Text, Theme, ThemeMode};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    #[default]
    System,
    Dark,
    Light,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::System, true) | (Self::Light, false) => Self::Dark,
            (Self::Dark, true) | (Self::System, false) => Self::Light,
            (Self::Light, true) | (Self::Dark, false) => Self::System,
        }
    }

    pub fn resolve(self, app: &App) -> ThemeMode {
        match self {
            Self::System => app.theme_mode().unwrap_or(ThemeMode::Dark),
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Colors {
    pub ui: Theme,
    pub secondary: Color,
}

impl Colors {
    fn new(
        [
            background,
            surface,
            element,
            foreground,
            muted,
            accent,
            secondary,
        ]: [Color; 7],
    ) -> Self {
        let defaults = Theme::for_mode(ThemeMode::from_background(background));
        let ui = Theme {
            background,
            surface,
            foreground,
            muted,
            accent,
            border: element,
            highlight_bg: element,
            highlight_fg: foreground,
            focus: accent,
            selection_fg: background,
            selection_bg: foreground,
            input_bg: surface,
            input_focused_bg: surface,
            cursor: foreground,
            track: surface,
            thumb: muted,
            ..defaults
        };
        Self { ui, secondary }
    }
}

#[derive(Clone)]
pub(super) struct Scheme {
    pub name: String,
    dark: Colors,
    light: Colors,
}

impl Scheme {
    pub fn colors(&self, mode: ThemeMode) -> Colors {
        match mode {
            ThemeMode::Light => self.light,
            ThemeMode::Dark => self.dark,
        }
    }

    fn custom(name: String, path: &Path) -> io::Result<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Definition {
            dark: Option<Swatch>,
            light: Option<Swatch>,
        }
        let definition: Definition = serde_json::from_slice(&read(path)?)?;
        let dark = definition.dark.map(Swatch::colors).transpose()?;
        let light = definition.light.map(Swatch::colors).transpose()?;
        let fallback = dark
            .or(light)
            .ok_or_else(|| io::Error::other("expected dark or light"))?;
        Ok(Self {
            name,
            dark: dark.unwrap_or(fallback),
            light: light.unwrap_or(fallback),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Swatch {
    background: String,
    panel: String,
    element: String,
    text: String,
    muted: String,
    accent: String,
    secondary: String,
}

impl Swatch {
    fn colors(self) -> io::Result<Colors> {
        fn color(value: &str) -> io::Result<Color> {
            Color::parse(value)
                .filter(|_| value.starts_with('#') && matches!(value.len(), 4 | 7))
                .ok_or_else(|| io::Error::other("expected #rgb or #rrggbb"))
        }
        Ok(Colors::new([
            color(&self.background)?,
            color(&self.panel)?,
            color(&self.element)?,
            color(&self.text)?,
            color(&self.muted)?,
            color(&self.accent)?,
            color(&self.secondary)?,
        ]))
    }
}

const DEFAULT: &str = "Sunset";

fn builtins() -> Vec<Scheme> {
    let pair = |name: &str, dark: [u32; 7], light: [u32; 7]| Scheme {
        name: name.into(),
        dark: Colors::new(dark.map(Color::hex)),
        light: Colors::new(light.map(Color::hex)),
    };
    vec![
        pair(
            DEFAULT,
            [
                0x0e0e11, 0x1d1d23, 0x303038, 0xf3eee9, 0x96939e, 0xff8754, 0xcf284c,
            ],
            [
                0xfff8f2, 0xf7ebe3, 0xeedcd1, 0x362727, 0x80645b, 0xb44112, 0xe5767f,
            ],
        ),
        pair(
            "Aurora",
            [
                0x071616, 0x102828, 0x1a3b3d, 0xe1faf2, 0x8db6b4, 0x60e5bf, 0x1762a9,
            ],
            [
                0xf0fbf7, 0xe0f3ef, 0xc3e6e1, 0x143835, 0x486f70, 0x007257, 0x50a7c7,
            ],
        ),
        pair(
            "Twilight",
            [
                0x151023, 0x241d37, 0x392c52, 0xf2eaff, 0xb0a0c9, 0xc0a1ff, 0x6743d2,
            ],
            [
                0xf9f6ff, 0xeee9fa, 0xded5f6, 0x311e46, 0x716288, 0x6a3cc1, 0xde8dcc,
            ],
        ),
        pair(
            "Catppuccin",
            [
                0x1e1e2e, 0x28283c, 0x45475a, 0xcdd6f4, 0xa6adc8, 0xf5c2e7, 0x7763c4,
            ],
            [
                0xeff1f5, 0xe6e9ef, 0xccd0da, 0x4c4f69, 0x60627e, 0x8839ef, 0xea76cb,
            ],
        ),
        pair(
            "Dracula",
            [
                0x282a36, 0x343746, 0x44475a, 0xf8f8f2, 0xadb5d9, 0xff79c6, 0x8952be,
            ],
            [
                0xf8f8f2, 0xefeaf2, 0xded9ed, 0x282a36, 0x625e7d, 0xa52f72, 0x9973c9,
            ],
        ),
        pair(
            "Gruvbox",
            [
                0x282828, 0x32302f, 0x504945, 0xebdbb2, 0xbdae93, 0xfabd2f, 0xcc241d,
            ],
            [
                0xfbf1c7, 0xf2e5bc, 0xebdbb2, 0x3c3836, 0x766448, 0x9d4011, 0xd79921,
            ],
        ),
        pair(
            "Nord",
            [
                0x2e3440, 0x3b4252, 0x4c566a, 0xeceff4, 0xbdc8dc, 0x88c0d0, 0x5e81ac,
            ],
            [
                0xeceff4, 0xe5e9f0, 0xd1dae7, 0x2e3440, 0x52647c, 0x315e86, 0x88c0d0,
            ],
        ),
        pair(
            "Rose Pine",
            [
                0x191724, 0x1f1d2e, 0x393552, 0xe0def4, 0xa9a5c1, 0xebbcba, 0xb4637a,
            ],
            [
                0xfaf4ed, 0xf2e9e1, 0xe8ddd5, 0x575279, 0x797593, 0x99365c, 0xd7a0a9,
            ],
        ),
        pair(
            "Solarized",
            [
                0x002b36, 0x073642, 0x164653, 0xd0dcd9, 0x93a1a1, 0x5abbff, 0x2aa198,
            ],
            [
                0xfdf6e3, 0xeee8d5, 0xdcd6c4, 0x073642, 0x526a72, 0x15699c, 0x2aa198,
            ],
        ),
        pair(
            "Tokyo Night",
            [
                0x1a1b26, 0x24283b, 0x343b58, 0xc0caf5, 0x939ec6, 0x7aa2f7, 0x8757bd,
            ],
            [
                0xe9e9f0, 0xdfe0e9, 0xcdd2e3, 0x343b58, 0x565f89, 0x2959aa, 0x9d7cd8,
            ],
        ),
    ]
}

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Preferences {
    pub theme: String,
    pub mode: Mode,
    pub minimal: bool,
    pub full_width: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: DEFAULT.into(),
            mode: Mode::System,
            minimal: false,
            full_width: false,
        }
    }
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    const LIMIT: u32 = 64 * 1024;
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(u64::from(LIMIT) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT as usize {
        return Err(io::Error::other("file exceeds 64 KiB"));
    }
    Ok(bytes)
}

pub(super) struct Profile {
    pub schemes: Vec<Scheme>,
    pub prefs: Preferences,
    pub warning: Option<String>,
    file: Option<PathBuf>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schemes: builtins(),
            prefs: Preferences::default(),
            warning: None,
            file: None,
        }
    }
}

impl Profile {
    pub fn load(home: &Path) -> Self {
        let mut profile = Self::default();
        let file = home.join("terminal.json");
        match read(&file).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)) {
            Ok(prefs) => {
                profile.prefs = prefs;
                profile.file = Some(file);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => profile.file = Some(file),
            Err(e) => {
                profile.warning = Some(format!("Cannot load terminal.json. Saving disabled. {e}"))
            }
        }
        if let Err(e) = profile.discover(&home.join("themes")) {
            profile
                .warning
                .get_or_insert_with(|| format!("Cannot load themes. {e}"));
        }
        if !profile
            .schemes
            .iter()
            .any(|s| s.name == profile.prefs.theme)
        {
            profile
                .warning
                .get_or_insert_with(|| "Saved theme unavailable. Using Sunset.".into());
            profile.prefs.theme = DEFAULT.into();
        }
        profile
    }

    fn discover(&mut self, dir: &Path) -> io::Result<()> {
        let entries = match dir.read_dir() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        let mut files = BTreeMap::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            if files.len() == 64 {
                return Err(io::Error::other("at most 64 custom themes"));
            }
            let Some(name) = path.file_stem().and_then(|s| s.to_str()).filter(|s| {
                s.len() <= 32
                    && !s.trim().is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || " -_".contains(c))
            }) else {
                self.warning
                    .get_or_insert_with(|| "Invalid theme filename.".into());
                continue;
            };
            files.insert(name.to_owned(), path);
        }
        for (name, path) in files {
            if self
                .schemes
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&name))
            {
                self.warning
                    .get_or_insert_with(|| format!("Duplicate theme {name}"));
                continue;
            }
            match Scheme::custom(name.clone(), &path) {
                Ok(scheme) => self.schemes.push(scheme),
                Err(e) => {
                    self.warning
                        .get_or_insert_with(|| format!("Skipped {name}. {e}"));
                }
            }
        }
        Ok(())
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(path) = &self.file {
            let dir = path
                .parent()
                .ok_or_else(|| io::Error::other("invalid profile"))?;
            let mut temp = NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(&mut temp, &self.prefs)?;
            temp.persist(path)?;
        }
        Ok(())
    }

    pub fn colors(&self, app: &App, index: usize) -> Colors {
        self.schemes.get(index).map_or_else(
            || Colors {
                ui: app.theme(),
                secondary: app.theme().accent,
            },
            |scheme| scheme.colors(self.prefs.mode.resolve(app)),
        )
    }

    pub fn current(&self) -> usize {
        self.schemes
            .iter()
            .position(|s| s.name == self.prefs.theme)
            .unwrap_or(0)
    }
}

// OpenTUI applies a new app theme to future widgets. Repaint the mounted ones
// in place so changing colors preserves focus, scroll position and draft text.
type Recolor = Box<dyn Fn(Theme)>;

#[derive(Default)]
pub(super) struct Styles {
    bindings: RefCell<Vec<Recolor>>,
}

impl Styles {
    pub fn bind<W: Clone + 'static>(&self, widget: &W, paint: impl Fn(&W, Theme) + 'static) {
        let target = widget.clone();
        self.bindings
            .borrow_mut()
            .push(Box::new(move |theme| paint(&target, theme)));
    }

    pub fn apply(&self, app: &App, theme: Theme) {
        app.set_theme(theme);
        for paint in self.bindings.borrow().iter() {
            paint(theme);
        }
    }

    pub fn text(&self, app: &App, content: impl Into<Content>) -> Text {
        let text = Text::new(app, content);
        self.bind(&text, |text, t| {
            text.fg(t.foreground);
        });
        text
    }

    pub fn muted(&self, app: &App, content: impl Into<Content>) -> Text {
        let text = Text::new(app, content);
        self.bind(&text, |text, t| {
            text.fg(t.muted);
        });
        text
    }

    pub fn input(&self, app: &App) -> Input {
        let input = Input::new(app);
        self.bind(&input, |input, t| {
            input
                .colors(t.foreground, t.surface)
                .focused_colors(t.foreground, t.surface)
                .placeholder_color(t.muted)
                .cursor_color(t.foreground);
        });
        input
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT, Profile};
    use opentui::prelude::{Color, ThemeMode};
    use std::fs;

    const OCEAN: &str = r##"{"dark":{
        "background":"#123","panel":"#234","element":"#456","text":"#fff",
        "muted":"#abc","accent":"#00ffcc","secondary":"#abc"
    }}"##;

    #[test]
    fn custom_themes_have_a_single_variant_fallback_and_cannot_replace_builtins() {
        let home = tempfile::tempdir().expect("private profile");
        let dir = home.path().join("themes");
        fs::create_dir(&dir).expect("custom themes directory");
        fs::write(dir.join("Ocean.json"), OCEAN).expect("write theme");
        fs::write(dir.join("sunset.json"), OCEAN).expect("write duplicate");
        fs::write(home.path().join("terminal.json"), r#"{"theme":"Ocean"}"#).expect("choose Ocean");
        let profile = Profile::load(home.path());
        assert!(
            profile
                .warning
                .as_deref()
                .is_some_and(|s| s.contains("Duplicate"))
        );
        let ocean = profile
            .schemes
            .get(profile.current())
            .expect("selected custom theme");
        assert_eq!(ocean.name, "Ocean");
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let colors = ocean.colors(mode);
            assert_eq!(colors.ui.background, Color::hex(0x112233));
            assert_eq!(colors.ui.accent, Color::hex(0x00ffcc));
        }
        assert_eq!(
            profile
                .schemes
                .iter()
                .filter(|s| s.name.eq_ignore_ascii_case(DEFAULT))
                .count(),
            1
        );
    }

    #[test]
    fn malformed_or_oversized_themes_do_not_prevent_startup_or_change_other_themes() {
        let home = tempfile::tempdir().expect("private profile");
        let dir = home.path().join("themes");
        fs::create_dir(&dir).expect("custom themes directory");
        fs::write(home.path().join("terminal.json"), r#"{"theme":"Bad"}"#).expect("select theme");
        fs::write(dir.join("Ocean.json"), OCEAN).expect("valid theme");
        for bad in [
            OCEAN.replace("#123", "#xyz"),
            " ".repeat(65_537) + OCEAN,
            "{}".into(),
        ] {
            fs::write(dir.join("Bad.json"), bad).expect("invalid theme");
            let profile = Profile::load(home.path());
            assert!(
                profile
                    .warning
                    .as_deref()
                    .is_some_and(|s| s.contains("Skipped Bad"))
            );
            assert_eq!(profile.prefs.theme, DEFAULT);
            assert!(profile.schemes.iter().any(|s| s.name == "Ocean"));
        }
    }

    #[test]
    fn invalid_preferences_are_preserved_on_disk() {
        let home = tempfile::tempdir().expect("private profile");
        let file = home.path().join("terminal.json");
        fs::write(&file, "{").expect("write incomplete preferences");
        let mut profile = Profile::load(home.path());
        assert!(
            profile
                .warning
                .as_deref()
                .is_some_and(|s| s.contains("Saving disabled"))
        );
        profile.prefs.minimal = true;
        profile.save().expect("no file is writable");
        assert_eq!(
            fs::read_to_string(file).expect("read unchanged preferences"),
            "{"
        );
    }
}
