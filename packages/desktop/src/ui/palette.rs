use rune::{Color, ColorScheme, El};

pub(super) struct Palette {
    pub background: Color,
    pub panel: Color,
    pub surface: Color,
    pub edge: Color,
    pub track: Color,
    pub selected: Color,
    pub ink: Color,
    pub muted: Color,
    pub outgoing: Color,
    pub outgoing_ink: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub green: Color,
    pub error: Color,
    pub active: Color,
    pub shadow: Color,
    rim: Color,
    transparent: bool,
}

impl Palette {
    pub fn new(scheme: ColorScheme, system_dark: bool, transparent: bool) -> Self {
        let dark = match scheme {
            ColorScheme::System => system_dark,
            ColorScheme::Light => false,
            ColorScheme::Dark => true,
        };
        let pair = |light, night| Color::srgb(if dark { night } else { light });
        Self {
            background: pair(0xf5f4f1, 0x161617),
            panel: pair(0xfbfaf8, 0x222224),
            surface: pair(0xffffff, 0x2a2a2c),
            edge: pair(0xe7e5df, 0x3c3c40),
            track: pair(0xefede9, 0x1b1b1d),
            selected: pair(0xffffff, 0x39393d),
            ink: pair(0x272422, 0xf4f3f2),
            muted: pair(0x69635e, 0xb3b3b8),
            outgoing: pair(0x292624, 0xeae9e6),
            outgoing_ink: pair(0xfffefd, 0x1f1f21),
            accent: pair(0xb53816, 0xff966f),
            accent_hover: pair(0x992d10, 0xffae8d),
            green: pair(0x247452, 0x8dd3ad),
            error: pair(0xb3282c, 0xff9991),
            active: pair(0x335da4, 0x9abbff),
            shadow: Color::BLACK.alpha(if dark { 0.22 } else { 0.06 }),
            rim: Color::WHITE.alpha(if dark { 0.22 } else { 0.95 }),
            transparent,
        }
    }

    pub fn glass(&self, base: El, fill: Color) -> El {
        let base = base.shadow(4.0, 14.0, self.shadow);
        if self.transparent {
            base.backdrop_blur(12.0)
                .fill(fill.alpha(0.88))
                .gradient(Color::WHITE.alpha(0.06), Color::TRANSPARENT)
                .border_gradient(1.0, self.rim, self.rim.alpha(0.08))
        } else {
            base.fill(fill).border(1.0, self.edge)
        }
    }
}
