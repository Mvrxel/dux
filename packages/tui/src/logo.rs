//! The dux mark as terminal art: a leaning lowercase d whose stem is split like a `//` comment.

use opentui::prelude::{Color, Span, Stylize};

const STEM: u32 = 0x00ff_7024;
const BOWL: u32 = 0x00f5_2c4e;

/// Art paired with a mask of the same shape: `s` cells belong to the stem, `b` cells to the bowl.
pub struct Logo {
    art: &'static str,
    mask: &'static str,
    pub columns: u16,
    pub rows: u16,
}

pub const LARGE: Logo = Logo {
    art: "
                      ▄▄▄▄▄  ▗▄▄▟█▛
                      ▐███▛  ▟████▘
                      ▟███▘ ▗████▌
                     ▐███▌  ▟████▘
                     ████  ▐████▌
          ▄▄▟████▙▄▄ ▝▜█▌  █████
       ▄▟████████████▙▄   ▐████▘
    ▗▟█████████████████▙  ████▌
   ▟██████████▀▀▀▘   ▀██▙ ▐███▘
 ▗█████████▛▘     ▟██▄ ▀█▌ ██▌
▗█████████▀      ▐█████▄ ▘▐██▘
▟████████▌       ████████▟██▌
█████████       ▐███████████
█████████▖   ▄▛ ▟██████████▌    ▗▟
▐█████████████▌ ████████████▄▄▟█▛
 ▜███████████▛  ▜█████████████▀
  ▝▀▜█████▀▀     ▀▜██████▛▀▀",
    mask: "
                      sssss  ssssss
                      sssss  ssssss
                      sssss ssssss
                     sssss  ssssss
                     ssss  ssssss
          bbbbbbbbbb ssss  sssss
       bbbbbbbbbbbbbbbb   ssssss
    bbbbbbbbbbbbbbbbbbbb  sssss
   bbbbbbbbbbbbbbb   bbbb sssss
 bbbbbbbbbbbb     ssss bbb sss
bbbbbbbbbbb      sssssss bssss
bbbbbbbbbb       ssssssssssss
bbbbbbbbb       ssssssssssss
bbbbbbbbbb   bb ssssssssssss    ss
bbbbbbbbbbbbbbb sssssssssssssssss
 bbbbbbbbbbbbb  sssssssssssssss
  bbbbbbbbbb     sssssssssss",
    columns: 35,
    rows: 17,
};

pub const SMALL: Logo = Logo {
    art: "
         ▟█ ▟█
        ▗█▌▐█▌
   ▄▟██▙▝▀ ▟█
 ▗███▀▀▀█▙▐█▌
▗██▛  ▗█████
▐██▙▄▛▐████▙▄▛
 ▀██▀ ▝███▀▀",
    mask: "
         ss ss
        ssssss
   bbbbbss ss
 bbbbbbbbbsss
bbbb  ssssss
bbbbbbssssssss
 bbbb ssssss",
    columns: 14,
    rows: 7,
};

/// Three rows, to sit beside the name in the header.
pub const MINI: Logo = Logo {
    art: "
   ▞▞
▄▛▜█▘
█▙██▖",
    mask: "
   ss
bbbss
bbsss",
    columns: 5,
    rows: 3,
};

impl Logo {
    /// The art as runs of one colour each, so the stem and bowl keep their own colours.
    pub fn spans(&self) -> Vec<Span<'static>> {
        let mut spans: Vec<(char, String)> = Vec::new();
        let cells = self.art.chars().zip(self.mask.chars()).skip(1);
        for (cell, part) in cells {
            match spans.last_mut() {
                Some((last, run)) if *last == part || part == ' ' || part == '\n' => run.push(cell),
                _ => spans.push((part, String::from(cell))),
            }
        }
        spans
            .into_iter()
            .map(|(part, run)| run.fg(Color::hex(if part == 'b' { BOWL } else { STEM })))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{LARGE, Logo, MINI, SMALL};

    fn check(logo: &Logo) {
        let art: Vec<&str> = logo.art.lines().skip(1).collect();
        let mask: Vec<&str> = logo.mask.lines().skip(1).collect();
        assert_eq!(art.len(), usize::from(logo.rows));
        assert_eq!(art.len(), mask.len());
        let mut widest = 0;
        for (art, mask) in art.iter().zip(&mask) {
            let cells: Vec<char> = art.chars().collect();
            let parts: Vec<char> = mask.chars().collect();
            assert_eq!(cells.len(), parts.len(), "{art}");
            for (cell, part) in cells.iter().zip(&parts) {
                assert_eq!(*cell == ' ', *part == ' ', "{art}");
                assert!(matches!(part, ' ' | 's' | 'b'), "{mask}");
            }
            widest = widest.max(cells.len());
        }
        assert_eq!(widest, usize::from(logo.columns));
        let drawn: String = logo
            .spans()
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(drawn, logo.art.trim_start_matches('\n'));
    }

    #[test]
    fn every_cell_of_the_art_has_a_colour_and_the_declared_size() {
        check(&LARGE);
        check(&SMALL);
        check(&MINI);
    }
}
