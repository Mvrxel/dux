use super::{Colors, Scheme};
use opentui::prelude::Color;

pub(super) const DEFAULT: &str = "Sunset";

/// The schemes that ship with dux, `DEFAULT` first.
pub(super) fn schemes() -> Vec<Scheme> {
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
