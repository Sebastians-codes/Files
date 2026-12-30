//! What the widgets of the window share.

use qxtui::Color;
use qxtui::core::canvas::Canvas;
use qxtui::render::TextStyle;

pub fn ink(fg: Color, bg: Color) -> TextStyle {
    TextStyle { fg, bg, bold: false }
}

/// A row's colours in the half not in use: the choice shows, and calmly.
pub fn calm_colors(canvas: &Canvas<'_>) -> (Color, Color) {
    let theme = canvas.theme();
    let ground = theme.panel_bg;
    let base = if ground.is_rgb() { ground } else { theme.overlay_ground() };
    (theme.text, base.mix(theme.dim, 0.16))
}

/// The ink and ground of a row. Without shapes the theme marks a row by its ink alone, which is
/// too little to find the selection by: there the ground is tinted as well.
pub fn row_colors(canvas: &Canvas<'_>, lit: bool) -> (Color, Color) {
    let theme = canvas.theme();
    let colors = canvas.row_colors(lit, theme.text);
    let mut ground = colors.bg;
    if !canvas.has_shapes() && ground == theme.panel_bg {
        // the panel's own is often the terminal's, which has no colour to tint
        let base = if ground.is_rgb() { ground } else { theme.overlay_ground() };
        ground = base.mix(theme.accent, if lit { 0.2 } else { 0.09 });
    }
    (colors.fg, ground)
}
