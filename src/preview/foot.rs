//! The row under what has pages or chapters: where one is, and what the pointer can do.

use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::theme::ThemeRole;
use qxtui::render::{TextStyle, width};
use qxtui::{Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Contents,
    Back,
    Next,
    Smaller,
    Fit,
    Larger,
}

/// What the row says.
pub struct Says<'a> {
    /// Whether the list of chapters shows, if there is one.
    pub contents: Option<bool>,
    /// Where one is, between the two signs that go on from there.
    pub place: Option<&'a str>,
    /// How large it is shown, where that can be changed.
    pub zoom: Option<&'a str>,
}

/// Where the buttons were painted last.
#[derive(Debug, Default)]
pub struct Foot {
    buttons: Vec<(Rect, Button)>,
}

impl Foot {
    /// The button at a point of the widget.
    pub fn at(&self, at: Point) -> Option<Button> {
        let hit = self.buttons.iter().find(|(area, _)| area.contains(at.x, at.y));
        hit.map(|(_, button)| *button)
    }

    pub fn paint(&mut self, canvas: &mut Canvas<'_>, y: i32, says: &Says<'_>) {
        self.buttons.clear();
        let bg = canvas.color(ThemeRole::PanelBg);
        let text = TextStyle { fg: canvas.color(ThemeRole::Text), bg, bold: false };
        let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), ..text };
        let accent = TextStyle { fg: canvas.color(ThemeRole::Accent), ..text };
        let wide = canvas.width();
        let (mut left, mut right) = (1, wide - 1);
        if let Some(shows) = says.contents {
            let style = if shows { accent } else { dim };
            self.sign(canvas, Point::new(2, y), "◧", style, Button::Contents);
            left = 5;
        }
        // the place stays in the middle of the row, whatever is beside it
        let columns = says.place.map_or(0, |place| width::of_text(place).max(7) + 6);
        let middle = (wide - columns) / 2;
        if let Some(zoom) = says.zoom {
            let words = width::of_text(zoom).max(10);
            let from = right - words - 6;
            if middle + columns < from {
                self.sign(canvas, Point::new(from + 1, y), "−", dim, Button::Smaller);
                canvas.text(from + 3 + (words - width::of_text(zoom)) / 2, y, zoom, dim);
                self.buttons.push((Rect::new(from + 3, y, words, 1), Button::Fit));
                self.sign(canvas, Point::new(right - 2, y), "+", dim, Button::Larger);
                right = from;
            }
        }
        if let Some(place) = says.place.filter(|_| left + columns <= right) {
            let from = middle.clamp(left, right - columns);
            self.sign(canvas, Point::new(from + 1, y), "‹", dim, Button::Back);
            canvas.text(from + (columns - width::of_text(place)) / 2, y, place, text);
            self.sign(canvas, Point::new(from + columns - 2, y), "›", dim, Button::Next);
        }
    }

    fn sign(
        &mut self,
        canvas: &mut Canvas<'_>,
        at: Point,
        mark: &str,
        style: TextStyle,
        button: Button,
    ) {
        paint_mark(canvas, at, mark, style);
        // one cell is hard to hit
        self.buttons.push((Rect::new(at.x - 1, at.y, 3, 1), button));
    }
}

/// Writes a character that stands for something, as a drawn sign where the terminal shows one.
pub fn paint_mark(canvas: &mut Canvas<'_>, at: Point, mark: &str, style: TextStyle) {
    if let Some(sign) = Sign::of(mark) {
        let part = Part::Mark { sign, ink: style.fg, ground: style.bg };
        canvas.part(part, Rect::new(at.x, at.y, 1, 1), PartState::default());
    }
    canvas.text(at.x, at.y, mark, style);
}
