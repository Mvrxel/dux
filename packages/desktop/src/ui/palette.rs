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
    pub shadow: Color,
    /// How a reply's Markdown looks, shared by a streaming answer and its settled copy.
    pub prose: MarkdownStyle,
}

impl Palette {
    pub fn new(scheme: ColorScheme, system_dark: bool) -> Self {
        let dark = match scheme {
            ColorScheme::System => system_dark,
            ColorScheme::Light => false,
            ColorScheme::Dark => true,
        };
        let pair = |light, night| Color::srgb(if dark { night } else { light });
        let (ink, muted, edge) = (
            pair(0x1c1c1c, 0xededed),
            pair(0x636363, 0xa3a3a3),
            pair(0xe4e4e2, 0x2b2b2b),
        );
        let (accent, accent_hover) = (pair(0xc4470f, 0xff8a4c), pair(0xa53a0b, 0xffa573));
        let track = pair(0xf1f1ef, 0x1e1e1e);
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
            background: pair(0xf0f0ef, 0x0c0c0c),
            panel: pair(0xfcfcfb, 0x161616),
            surface: pair(0xffffff, 0x222222),
            edge,
            track,
            selected: pair(0xe3e3e1, 0x282828),
            ink,
            muted,
            outgoing: pair(0x1c1c1c, 0xededed),
            outgoing_ink: pair(0xffffff, 0x161616),
            accent,
            accent_hover,
            green: pair(0x23804f, 0x6cc28f),
            error: pair(0xb3282c, 0xff9991),
            shadow: Color::BLACK.alpha(if dark { 0.22 } else { 0.06 }),
        }
    }

    /// A panel on the window background: one flat surface with a hairline edge.
    pub fn card(&self, base: El) -> El {
        base.fill(self.panel).border(1.0, self.edge).radius(12.0)
    }
}
