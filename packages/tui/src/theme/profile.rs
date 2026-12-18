use super::{
    Colors, Mode, Scheme,
    builtins::{self, DEFAULT},
};
use opentui::prelude::{App, Color};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

impl Scheme {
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

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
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

pub(crate) struct Profile {
    pub schemes: Vec<Scheme>,
    pub prefs: Preferences,
    pub warning: Option<String>,
    file: Option<PathBuf>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schemes: builtins::schemes(),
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
