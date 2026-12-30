//! Written text, laid out to be read: headings, lists, tables, code in its colours.

use std::ops::Range;

use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::theme::{Theme, ThemeRole};
use qxtui::render::{Style, TextStyle, width};
use qxtui::terminal::{KeyEvent, MouseEvent};
use qxtui::text::markdown::{self, Attr, Document, Layout, Piece};
use qxtui::text::syntax::TokenKind;
use qxtui::{Color, Point, Rect};

use super::code::{find, marked};
use super::find::MOST;
use super::scroll::Rows;
use super::text::Text;

/// Longer lines are hard to read.
const WIDEST: i32 = 92;

pub struct Prose {
    document: Document,
    layout: Option<Layout>,
    rows: Rows,
    area: Rect,
    /// What is looked for.
    wanted: String,
    /// Where it stands, in the text's order; a place that goes on in the next line is several.
    places: Vec<Place>,
    /// The place one is at, and how many there are.
    at: usize,
    count: usize,
}

/// A stretch of a line that belongs to a found place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    line: usize,
    bytes: Range<usize>,
    /// Which of the found places it is of.
    of: usize,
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
        Self {
            document,
            layout: None,
            rows: Rows::default(),
            area: Rect::default(),
            wanted: String::new(),
            places: Vec::new(),
            at: 0,
            count: 0,
        }
    }

    /// Another text in its place, which begins as this one did: the lines shown stay.
    pub fn replace(&mut self, document: Document) {
        self.document = document;
        self.layout = None;
    }

    /// Marks every place `words` stand at and goes to the first from here on; none for no
    /// words.
    pub fn find(&mut self, words: &str) {
        words.clone_into(&mut self.wanted);
        let from = self.places.iter().find(|place| place.of == self.at);
        let from = from.map_or((self.rows.first() as usize, 0), |p| (p.line, p.bytes.start));
        self.look();
        let next = self.places.iter().find(|place| (place.line, place.bytes.start) >= from);
        self.at = next.map_or(0, |place| place.of);
        self.show_place();
    }

    /// Which found place one is at, counted from 1, and of how many.
    pub fn found(&self) -> (usize, usize) {
        (if self.count == 0 { 0 } else { self.at + 1 }, self.count)
    }

    /// Goes to the found place `by` further on, round the end.
    pub fn next_found(&mut self, by: isize) {
        if self.count > 0 {
            self.at = (self.at as isize + by).rem_euclid(self.count as isize) as usize;
            self.show_place();
        }
    }

    fn show_place(&mut self) {
        if let Some(place) = self.places.iter().find(|place| place.of == self.at) {
            self.rows.reveal(place.line as i32);
        }
    }

    /// Finds what is wanted in the lines as they are laid out now.
    fn look(&mut self) {
        (self.places, self.count) = match &self.layout {
            Some(layout) if !self.wanted.is_empty() => places(layout, &self.wanted),
            _ => (Vec::new(), 0),
        };
        self.at = self.at.min(self.count.saturating_sub(1));
    }

    pub fn rows(&self) -> &Rows {
        &self.rows
    }

    /// Paints it into `area`, on the ground `bg`. The bar has the last column.
    pub fn paint(&mut self, canvas: &mut Canvas<'_>, area: Rect, bg: Color) {
        let columns = (area.w - 4).clamp(4, WIDEST);
        self.area = area;
        if self.layout.as_ref().is_none_or(|layout| layout.width() != columns) {
            let share = self.rows.percent().unwrap_or(0);
            let layout = self.document.layout(columns);
            let total = i32::try_from(layout.lines().len()).unwrap_or(i32::MAX);
            self.rows.fit(area.h, total);
            if self.layout.is_some() {
                // the same part of the text stays, as nearly as a share of it says
                self.rows.go((i64::from(total - area.h) * i64::from(share) / 100) as i32);
            }
            self.layout = Some(layout);
            self.look();
        }
        let Some(layout) = &self.layout else { return };
        self.rows.fit(area.h, layout.lines().len() as i32);
        canvas.scrolls(Rect { w: area.w - 1, ..area }, self.rows.first());
        let x = area.x + 1 + (area.w - 4 - columns).max(0) / 2;
        let ground = canvas.theme().named("markdown.codeBlock", ThemeRole::Field);
        let shown = layout.lines().iter().enumerate().skip(self.rows.first() as usize);
        for (y, (number, line)) in (area.y..area.bottom()).zip(shown) {
            let mut bg = bg;
            if line.code_block && !ground.is_default() {
                bg = ground;
                canvas.fill_rect(Rect::new(x, y, columns, 1), bg);
            }
            let first = self.places.partition_point(|place| place.line < number);
            let places = &self.places[first..];
            let places = &places[..places.partition_point(|place| place.line == number)];
            let (mut at, mut byte) = (x, 0);
            for piece in &line.pieces {
                let (fg, bold, extra) = look(piece, canvas.theme());
                let style = TextStyle { fg, bg, bold };
                let ticked = match piece.text.as_str() {
                    "☑ " => Some(true),
                    "☐ " => Some(false),
                    _ => None,
                };
                if let Some(sign) = ticked.map(Sign::Check).filter(|_| byte == 0) {
                    let mark = Part::Mark { sign, ink: fg, ground: bg };
                    canvas.part(mark, Rect::new(at, y, 1, 1), PartState::default());
                }
                canvas.text(at, y, &piece.text, style);
                let wide = width::of_text(&piece.text);
                if extra != Style::NONE {
                    canvas.style(at, y, wide, extra);
                }
                if let Some(url) = piece.url.as_deref().filter(|url| leads_out(url)) {
                    canvas.link(at, y, wide, url);
                }
                for place in places {
                    let from = place.bytes.start.max(byte) - byte;
                    let to = place.bytes.end.min(byte + piece.text.len()).saturating_sub(byte);
                    if from < to {
                        let x = at + width::of_text(&piece.text[..from]);
                        let (style, line) = marked(canvas, style, place.of == self.at);
                        let wide = canvas.text(x, y, &piece.text[from..to], style);
                        canvas.style(x, y, wide, extra.with(line));
                    }
                }
                at += wide;
                byte += piece.text.len();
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

/// Where `words` stand in the lines, and how many times. A sentence goes on from one line to the
/// next, past the bars and bullets they begin with.
fn places(layout: &Layout, words: &str) -> (Vec<Place>, usize) {
    // the lines after one another, and where each of them begins in there and leaves off
    let (mut all, mut lines) = (String::new(), Vec::with_capacity(layout.lines().len()));
    for line in layout.lines() {
        let skipped = line.pieces.first().filter(|piece| piece.attr.has(Attr::MUTED));
        let skipped = skipped.map_or(0, |piece| piece.text.len());
        let from = all.len();
        all.extend(line.pieces.iter().skip(usize::from(skipped > 0)).map(|p| p.text.as_str()));
        lines.push((from, skipped));
        all.push(if line.code_block { '\0' } else { ' ' });
    }
    let found = find(&Text::new(all), words, MOST, || false);
    let mut places = Vec::new();
    for (of, found) in found.iter().enumerate() {
        let mut line = lines.partition_point(|&(from, _)| from <= found.bytes.start) - 1;
        while let Some(&(from, skipped)) = lines.get(line)
            && from < found.bytes.end
        {
            // without the blank put between the lines
            let end = lines.get(line + 1).map_or(found.bytes.end, |&(next, _)| next - 1);
            let bytes = found.bytes.start.max(from)..found.bytes.end.min(end);
            if !bytes.is_empty() {
                let bytes = bytes.start - from + skipped..bytes.end - from + skipped;
                places.push(Place { line, bytes, of });
            }
            line += 1;
        }
    }
    (places, found.len())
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
    fn words_are_found_across_a_line_end_and_stay_found_when_the_room_changes() {
        let text = "> one two three four\n\nTwo\n\n```\none\ntwo\n```";
        let mut prose = Prose::new(read(text));
        let lines = |prose: &Prose| prose.places.iter().map(|p| (p.line, p.of)).collect::<Vec<_>>();
        painted(&mut prose, 15, 12);
        prose.find("two three");
        assert_eq!((prose.found(), lines(&prose)), ((1, 1), vec![(0, 0), (1, 0)]));
        painted(&mut prose, 40, 12);
        assert_eq!((prose.found(), lines(&prose)), ((1, 1), vec![(0, 0)]));
        // small letters find large ones, and a line of code ends where it ends
        prose.find("two");
        assert_eq!(prose.found(), (1, 3));
        prose.next_found(-1);
        assert_eq!(prose.found(), (3, 3));
        prose.find("one two");
        assert_eq!(prose.found(), (1, 1));
        prose.find("");
        assert_eq!((prose.found(), prose.places.len()), ((0, 0), 0));
    }

    #[test]
    fn a_link_that_could_do_something_is_only_text() {
        assert!(leads_out("https://example.org") && leads_out("mailto:a@example.org"));
        assert!(!leads_out("file:///etc/passwd") && !leads_out("#part") && !leads_out("x:y"));
    }
}
