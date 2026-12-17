use super::theme::Colors;
use opentui::{
    animation::Interpolate,
    prelude::{Color, Component, Painter, Style},
};

const MARK: [&str; 12] = [
    "        ## ##",
    "        ## ##",
    "       ## ## ",
    "       ## ## ",
    "   ++++####  ",
    "  ++++++###  ",
    " +++  ++###  ",
    "+++   ####   ",
    "+++   ####   ",
    "+++  #####  #",
    " +++++###### ",
    "  +++  ###   ",
];

const LETTERS: [&str; 8] = [
    "  xxx   xxx  xxx    xxx",
    "  xxx   xxx   xxx  xxx ",
    " xxx   xxx     xxxxx   ",
    " xxx   xxx     xxxx    ",
    " xxx   xxx    xxxx     ",
    "xxx   xxx    xxxxx     ",
    " xxxxxxxx   xxx  xxx   ",
    "  xxxx xx  xxx    xxx  ",
];

pub(super) struct Mark(pub Colors);

impl Component for Mark {
    fn paint(&self, painter: &mut Painter<'_>) {
        pixels(painter, self.0, 0, 0, &MARK);
    }
}

pub(super) struct Banner {
    pub palette: Colors,
    pub landscape: bool,
}

impl Component for Banner {
    fn paint(&self, painter: &mut Painter<'_>) {
        let (Ok(width), Ok(height)) = (
            i32::try_from(painter.width()),
            i32::try_from(painter.height()),
        ) else {
            return;
        };
        let x = if width >= 62 && height >= 10 && self.landscape {
            landscape(painter, self.palette, width);
            (width - 51) / 3
        } else {
            (width - 37) / 2
        };
        let y = (height - 6) / 2;
        pixels(painter, self.palette, x, y, &MARK);
        pixels(painter, self.palette, x + 14, y + 2, &LETTERS);
    }
}

fn pixels(painter: &mut Painter<'_>, palette: Colors, x: i32, y: i32, rows: &[&str]) {
    for (row, [upper, lower]) in (0..).zip(rows.as_chunks::<2>().0) {
        let shade = |part| match part {
            b'#' => Some(
                palette
                    .ui
                    .accent
                    .interpolate(&palette.secondary, f64::from(row) * 0.075),
            ),
            b'+' => Some(palette.secondary.interpolate(&palette.ui.accent, 0.3)),
            b'x' => Some(palette.ui.foreground),
            _ => None,
        };
        for (col, (a, b)) in (0..).zip(upper.bytes().zip(lower.bytes())) {
            match (shade(a), shade(b)) {
                (Some(top), Some(bottom)) => {
                    painter.cell(x + col, y + row, '▀', Style::new().fg(top).bg(bottom))
                }
                (Some(c), None) => painter.cell(x + col, y + row, '▀', Style::new().fg(c)),
                (None, Some(c)) => painter.cell(x + col, y + row, '▄', Style::new().fg(c)),
                (None, None) => (),
            }
        }
    }
}

fn landscape(painter: &mut Painter<'_>, palette: Colors, width: i32) {
    let canvas = palette.ui.background;
    let light = palette.ui.accent;
    let ink = palette.secondary;
    let sun = light.interpolate(&Color::WHITE, 0.76);
    let center = width * 3 / 4;
    for col in 0..width {
        let dx = f64::from(col - center);
        let edge = (f64::from(col.min(width - 1 - col)) / 9.0).min(1.0);
        let hill = (dx * 0.54).sin() + 0.4 * (dx * 2.15).cos();
        let ridge = (dx.abs() * 0.41 + hill - 1.0).clamp(0.0, 3.0 + hill);
        let shore = (dx.abs() * 0.56 - 10.0 - hill).min(1.0 + hill);
        let pixel = |y: i32| {
            let dither = match (col % 2, y % 2) {
                (0, 0) => 0.0,
                (1, 1) => 0.25,
                (1, 0) => 0.5,
                _ => 0.75,
            };
            let dy = f64::from(y - 13);
            let radius = dx.hypot(dy + 2.5);
            let color = if dy >= -shore {
                canvas.interpolate(&ink, (0.18 - (dy + shore) * 0.06 - 0.1 * dither).max(0.0))
            } else if dy >= 0.0 {
                match (y, col - center) {
                    (14, -5..=4) | (15, -2..=3) | (16, -4..=0) | (17, -2..=2) => light,
                    (14, -10..=-8 | 7..=8) | (16, 3..=4) | (18, 0..=1) => ink,
                    _ => canvas.interpolate(&ink, 0.18 + 0.2 * dither),
                }
            } else if dy >= -ridge {
                canvas.interpolate(&ink, 0.3 + 0.22 * dither)
            } else if radius < 5.5 {
                sun.interpolate(&light, (dy + 8.0) * 0.06)
            } else {
                let glow = (1.0 - dx.hypot((dy + 2.0) * 1.6) / 20.0).max(0.0);
                let tone =
                    (glow + 0.29 * (1.0 + dy / 8.0).max(0.0) + (dither - 0.62) * 0.34).max(0.0);
                if tone > 0.5 {
                    ink.interpolate(&light, ((tone - 0.5) * 1.5).min(1.0))
                } else {
                    canvas.interpolate(&ink, tone * 2.0)
                }
            };
            let fade = (f64::from(y.min(19 - y)) / 4.0).min(1.0);
            canvas.interpolate(&color, edge * fade)
        };
        for row in 0..10 {
            let (top, bottom) = (pixel(row * 2), pixel(row * 2 + 1));
            if top != canvas || bottom != canvas {
                painter.cell(col, row, '▀', Style::new().fg(top).bg(bottom));
            }
        }
    }
    for (x, y, star) in [
        (center - 17, 1, '✦'),
        (center + 10, 2, '·'),
        (center - 9, 0, '·'),
        (width / 5, 1, '·'),
        (4, 3, '·'),
    ] {
        painter.cell(x, y, star, Style::new().fg(light));
    }
}
