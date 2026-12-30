//! What the widgets of the window share.

use qxtui::Color;
use qxtui::render::TextStyle;

pub fn ink(fg: Color, bg: Color) -> TextStyle {
    TextStyle { fg, bg, bold: false }
}
