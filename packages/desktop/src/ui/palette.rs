use rune::{Color, ColorScheme, El, TextStyle};
use rune_kit::MarkdownStyle;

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
    /// How a reply's Markdown looks, shared by a streaming answer and its settled copy.
    pub prose: MarkdownStyle,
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
        let (ink, muted, edge) = (
            pair(0x272422, 0xf4f3f2),
            pair(0x69635e, 0xb3b3b8),
            pair(0xe7e5df, 0x3c3c40),
        );
        let (accent, accent_hover) = (pair(0xb53816, 0xff966f), pair(0x992d10, 0xffae8d));
        let track = pair(0xefede9, 0x1b1b1d);
        let heading = |size, weight, line| TextStyle::new(size, weight).lh(line);
        let prose = MarkdownStyle::neutral(dark)
            .text(ink)
            .muted(muted)
            .link(accent)
            .link_underline(Color::TRANSPARENT)
            .link_hover(accent_hover)
            .body_font(super::BODY)
            .heading_font(1, heading(18.0, 600.0, 26.0))
            .heading_font(2, heading(16.0, 600.0, 24.0))
            .heading_font(3, heading(15.0, 670.0, 22.0))
            .heading_font(4, heading(15.0, 530.0, 22.0))
            .inline_code_bg(ink.alpha(0.08))
            .inline_code_font(0.92, 500.0)
            .inline_code_pad(4.0)
            .code_block(track, edge)
            .code_block_font(TextStyle::new(13.0, 440.0).mono().lh(20.0))
            .plain_code_text(muted)
            .quote(edge, 0.5, 8.0, muted)
            .rule(edge)
            .rule_margin(20.0, 20.0)
            .list(32.0, 8.0)
            .list_markers_outside(true)
            .list_nested_indent(16.0, 28.0)
            .wide_fade(0.0)
            // Hairline tables: a box inside a bubble reads as a second bubble.
            .table_outline(None)
            .table_rules(edge)
            .table_header_fill(Color::TRANSPARENT)
            .table_header_rule(edge)
            .table_header_text(muted)
            .table_header_weight(520.0)
            .table_header_pad(12.0, 8.0)
            .table_cell_padding(12.0, 9.0)
            .table_flush_left(true)
            .table_tabular_figures(true)
            .table_margin(12.0, 12.0)
            .selection(accent.alpha(0.24));
        Self {
            prose,
            background: pair(0xf5f4f1, 0x161617),
            panel: pair(0xfbfaf8, 0x222224),
            surface: pair(0xffffff, 0x2a2a2c),
            edge,
            track,
            selected: pair(0xffffff, 0x39393d),
            ink,
            muted,
            outgoing: pair(0x292624, 0xeae9e6),
            outgoing_ink: pair(0xfffefd, 0x1f1f21),
            accent,
            accent_hover,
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
