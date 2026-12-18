use super::State;
use rune::{ColorScheme, Tx};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
use uuid::Uuid;

const FILE: &str = "desktop-theme";
pub const OPTIONS: [(ColorScheme, &str); 3] = [
    (ColorScheme::System, "System"),
    (ColorScheme::Light, "Light"),
    (ColorScheme::Dark, "Dark"),
];

pub fn load(home: &Path) -> io::Result<ColorScheme> {
    let file = match fs::File::open(home.join(FILE)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(ColorScheme::System),
        result => result?,
    };
    let mut value = String::new();
    file.take(32).read_to_string(&mut value)?;
    OPTIONS
        .into_iter()
        .find(|(_, label)| value.trim().eq_ignore_ascii_case(label))
        .map(|(scheme, _)| scheme)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Unknown desktop theme"))
}

fn save(home: &Path, scheme: ColorScheme) -> io::Result<()> {
    let name = match scheme {
        ColorScheme::System => "system",
        ColorScheme::Light => "light",
        ColorScheme::Dark => "dark",
    };
    let temp = home.join(format!(".{FILE}-{}", Uuid::new_v4()));
    fs::write(&temp, name)?;
    if let Err(err) = fs::rename(&temp, home.join(FILE)) {
        fs::remove_file(temp)?;
        return Err(err);
    }
    Ok(())
}

impl State {
    pub fn choose_theme(&mut self, scheme: ColorScheme, tx: &mut Tx) {
        self.scheme = scheme;
        tx.set_color_scheme(scheme);
        self.theme_error = save(&self.home, scheme)
            .err()
            .map(|err| format!("Could not save theme. {err}"));
    }
}
