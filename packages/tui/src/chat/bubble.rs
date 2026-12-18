//! The chat's shapes: filled boxes with half-height caps and clipped corners, which read as rounded,
//! and the dots that pulse while dux works.

use super::theme::Styles;
use opentui::{
    animation::Interpolate,
    prelude::{App, Color, Component, Custom, Painter, Style, Theme, Widget},
};
use std::{f64::consts::TAU, time::Duration};

pub(super) struct Shape(pub Color);

impl Component for Shape {
    fn paint(&self, painter: &mut Painter<'_>) {
        let color = self.0;
        let (width, height) = painter.size();
        let (Ok(columns), Ok(right), Ok(bottom)) = (
            usize::try_from(width),
            i32::try_from(width),
            i32::try_from(height),
        ) else {
            return;
        };
        let (right, bottom) = (right - 1, bottom - 1);
        if right < 1 || bottom < 0 {
            return;
        }
        if bottom < 2 {
            painter.fill(0, 0, width, height, color);
            return;
        }
        // The first and last rows are half-height caps, and each corner keeps only its inner quarter.
        let edge = Style::new().fg(color);
        for (y, corners, run) in [(0, ('▗', '▖'), "▄"), (bottom, ('▝', '▘'), "▀")] {
            painter.cell(0, y, corners.0, edge);
            painter.text(1, y, &run.repeat(columns - 2), edge);
            painter.cell(right, y, corners.1, edge);
        }
        painter.fill(0, 1, width, height - 2, color);
    }
}

pub(super) fn shape(app: &App, styles: &Styles, color: fn(Theme) -> Color) -> Custom<Shape> {
    let shape = Custom::new(app, Shape(color(app.theme()))).padding_x(2);
    styles.bind(&shape, move |shape, t| {
        shape.update(|fill| fill.0 = color(t))
    });
    shape
}

/// Three dots that brighten in turn.
pub(super) struct Dots {
    elapsed: Duration,
    dim: Color,
    bright: Color,
}

impl Dots {
    pub(super) const WIDTH: u16 = 5;

    pub(super) const fn new(dim: Color, bright: Color) -> Self {
        Self {
            elapsed: Duration::ZERO,
            dim,
            bright,
        }
    }

    pub(super) fn recolor(&mut self, theme: Theme) {
        self.dim = theme.highlight_bg;
        self.bright = theme.foreground;
    }

    pub(super) fn advance(&mut self, by: Duration) {
        self.elapsed = self.elapsed.saturating_add(by);
    }
}

impl Component for Dots {
    fn paint(&self, painter: &mut Painter<'_>) {
        let turn = self.elapsed.as_secs_f64() * TAU / 1.2;
        for (x, lag) in [(0, 0.0), (2, 0.9), (4, 1.8)] {
            let glow = (turn - lag).sin().max(0.0);
            let color = self.dim.interpolate(&self.bright, glow);
            painter.cell(x, 0, '●', Style::new().fg(color));
        }
    }
}
