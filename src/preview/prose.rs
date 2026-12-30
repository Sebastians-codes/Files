//! Written text, laid out to be read: headings, lists, tables, code in its colours.

use qxtui::core::canvas::Canvas;
use qxtui::core::theme::{Theme, ThemeRole};
use qxtui::render::{Style, TextStyle, width};
use qxtui::terminal::{KeyEvent, MouseEvent};
use qxtui::text::markdown::{self, Attr, Document, Layout, Piece};
use qxtui::text::syntax::TokenKind;
use qxtui::{Color, Point, Rect};

use super::scroll::Rows;

/// Longer lines are hard to read.
const WIDEST: i32 = 92;

pub struct Prose {
    document: Document,
    layout: Option<Layout>,
    rows: Rows,
    area: Rect,
}

/// Reads a Markdown file's text, without the settings some have before it.
pub fn read(text: &str) -> Document {
    markdown::parse(body(text))
}

fn body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return text;
    };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        at += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return &rest[at..];
        }
    }
    text
}

impl Prose {
    pub fn new(document: Document) -> Self {
        Self { document, layout: None, rows: Rows::default(), area: Rect::default() }
    }

    pub fn rows(&self) -> &Rows {
        &self.rows
    }

    /// Paints it into `area`, on the ground `bg`. The bar has the last column.
    pub fn paint(&mut self, canvas: &mut Canvas<'_>, area: Rect, bg: Color) {
        let columns = (area.w - 4).clamp(4, WIDEST);
        self.area = area;
        if self.layout.as_ref().is_none_or(|layout| layout.width() != columns) {
            // the same part of the text stays, as nearly as a share of it says
            let share = self.rows.percent().unwrap_or(0);
            let layout = self.document.layout(columns);
            let total = i32::try_from(layout.lines().len()).unwrap_or(i32::MAX);
            self.rows.fit(area.h, total);
            self.rows.go((i64::from(total - area.h) * i64::from(share) / 100) as i32);
            self.layout = Some(layout);
        }
        let Some(layout) = &self.layout else { return };
        self.rows.fit(area.h, layout.lines().len() as i32);
        canvas.scrolls(Rect { w: area.w - 1, ..area }, self.rows.first());
        let x = area.x + 1 + (area.w - 4 - columns).max(0) / 2;
        let ground = canvas.theme().named("markdown.codeBlock", ThemeRole::Field);
        let shown = layout.lines().iter().skip(self.rows.first() as usize);
        for (y, line) in (area.y..area.bottom()).zip(shown) {
            let mut bg = bg;
            if line.code_block && !ground.is_default() {
                bg = ground;
                canvas.fill_rect(Rect::new(x, y, columns, 1), bg);
            }
            let mut at = x;
            for piece in &line.pieces {
                let (fg, bold, extra) = look(piece, canvas.theme());
                let style = TextStyle { fg, bg, bold };
                canvas.text(at, y, &piece.text, style);
                let wide = width::of_text(&piece.text);
                if extra != Style::NONE {
                    canvas.style(at, y, wide, extra);
                }
                if let Some(url) = piece.url.as_deref().filter(|url| leads_out(url)) {
                    canvas.link(at, y, wide, url);
                }
                at += wide;
            }
        }
        self.rows.draw(canvas, area.right() - 1, area.y);
    }

    pub fn key(&mut self, key: &KeyEvent, arrows: bool) -> bool {
        self.rows.key(key, arrows)
    }

    /// As [`Code::mouse`](super::code::Code::mouse).
    pub fn mouse(&mut self, event: &MouseEvent, origin: Point, cell: i32) -> bool {
        let bar = origin.x + self.area.right() - 1;
        self.rows.mouse(event, bar, origin.y + self.area.y, cell)
    }
}

/// Whether the terminal can open it: a link inside the text means nothing to it, and a file's
/// text is not to be trusted with other kinds.
fn leads_out(url: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
}

fn look(piece: &Piece, theme: &Theme) -> (Color, bool, Style) {
    let is = |attr| piece.attr.has(attr);
    let block = is(Attr::CODE_BLOCK);
    let fg = if block {
        theme.syntax_color(piece.token)
    } else if is(Attr::RULE) {
        theme.border
    } else if is(Attr::MUTED) {
        theme.dim
    } else if is(Attr::LINK) {
        theme.syntax_color(TokenKind::Link)
    } else if is(Attr::CODE) {
        theme.named("markdown.code", ThemeRole::Accent)
    } else if is(Attr::HEADING) {
        if piece.level <= 2 { theme.title } else { theme.accent }
    } else if is(Attr::QUOTE) {
        theme.dim
    } else {
        theme.text
    };
    let mut extra = Style::NONE;
    let mut add = |on: bool, style| {
        if on {
            extra = extra.with(style);
        }
    };
    add(is(Attr::ITALIC), Style::ITALIC);
    add(is(Attr::STRIKE), Style::STRIKE);
    add(is(Attr::LINK) || is(Attr::HEADING) && piece.level == 1, Style::UNDERLINE);
    if block && let Some(syntax) = &theme.syntax {
        add(true, syntax.style(piece.token));
    }
    (fg, is(Attr::BOLD | Attr::HEADING) || block && piece.token.bold(), extra)
}

#[cfg(test)]
mod tests {
    use qxtui::render::CellBuffer;

    use super::*;

    fn painted(prose: &mut Prose, w: i32, h: i32) -> Vec<String> {
        let mut buffer = CellBuffer::new(w, h);
        let whole = Rect::new(0, 0, w, h);
        let theme = Theme::NIGHT_RGB;
        let mut canvas = Canvas::new(&mut buffer, whole, whole, &theme);
        prose.paint(&mut canvas, whole, theme.panel_bg);
        let row = |y| (0..w - 2).map(|x| buffer.get(x, y).unwrap().ch()).collect::<String>();
        (0..h).map(|y| row(y).trim_end().to_owned()).collect()
    }

    #[test]
    fn settings_before_the_text_are_left_out() {
        assert_eq!(body("---\ntitle: x\n---\n# Hi"), "# Hi");
        assert_eq!(body("---\nno end"), "---\nno end");
        assert_eq!(body("# Hi\n---\n"), "# Hi\n---\n");
    }

    #[test]
    fn it_wraps_and_stays_in_the_middle_of_a_wide_room() {
        let mut prose = Prose::new(read("# Head\n\none two three"));
        assert_eq!(painted(&mut prose, 13, 5), [" Head", "", " one two", " three", ""]);
        let wide = painted(&mut prose, WIDEST + 4 + 20, 3);
        assert_eq!(wide[0], format!("{}Head", " ".repeat(11)));
    }

    #[test]
    fn a_link_that_could_do_something_is_only_text() {
        assert!(leads_out("https://example.org") && leads_out("mailto:a@example.org"));
        assert!(!leads_out("file:///etc/passwd") && !leads_out("#part") && !leads_out("x:y"));
    }
}
