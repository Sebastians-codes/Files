//! The folder as rows under sortable column heads.

use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qxtui::core::View;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::render::Style;
use qxtui::{Rect, Size};

use super::super::format;
use super::super::kind::Kind;
use super::super::paint::{ink, row_colors};
use super::{Files, Flow, cut, lit};
use crate::read::{Entry, Sort};

/// The row of the column heads and the rule under them.
const HEAD: i32 = 2;

pub fn flow(width: i32) -> Flow {
    let pitch = Size::new((width - 1).max(1), 1);
    Flow { head: HEAD, left: 0, pitch, gap: Size::new(0, 0), across: 1 }
}

/// The column whose head is on cell `x`.
pub fn column(width: i32, x: i32) -> Sort {
    columns(width).at(x)
}

struct Columns {
    size: Option<i32>,
    modified: Option<i32>,
    kind: Option<i32>,
    /// Where the name ends.
    name_end: i32,
}

const SIZE: i32 = 10;
const MODIFIED: i32 = 14;
const KIND: i32 = 10;

/// Which columns fit, and where each begins. The name keeps at least 24 cells.
fn columns(width: i32) -> Columns {
    let mut end = width - 2;
    let mut fit = |wide: i32, needed: i32| {
        (width >= needed).then(|| {
            end -= wide + 2;
            end + 2
        })
    };
    let kind = fit(KIND, 72);
    let modified = fit(MODIFIED, 56);
    let size = fit(SIZE, 32);
    Columns { size, modified, kind, name_end: end }
}

impl Columns {
    fn at(&self, x: i32) -> Sort {
        let starts = |column: Option<i32>| column.is_some_and(|start| x >= start - 1);
        if starts(self.kind) {
            Sort::Extension
        } else if starts(self.modified) {
            Sort::Modified
        } else if starts(self.size) {
            Sort::Size
        } else {
            Sort::Name
        }
    }
}

fn head(cx: &View<'_, Files>, canvas: &mut Canvas<'_>, columns: &Columns) {
    let listing = cx.app.listing();
    let theme = canvas.theme();
    let heads = [
        (Some(3), Sort::Name, "Name"),
        (columns.size, Sort::Size, "Size"),
        (columns.modified, Sort::Modified, "Modified"),
        (columns.kind, Sort::Extension, "Kind"),
    ];
    for (x, column, title) in heads {
        let Some(x) = x else { continue };
        let sorted = listing.look.sort == column;
        let style = ink(if sorted { theme.text } else { theme.dim }, theme.panel_bg);
        let arrow = match (sorted, listing.look.descending) {
            (false, _) => "",
            (true, false) => " ▴",
            (true, true) => " ▾",
        };
        let said = format!("{title}{arrow}");
        // the sizes stand at the right of their column, and so does its head
        let x = match column {
            Sort::Size => x + SIZE - said.chars().count() as i32,
            _ => x,
        };
        canvas.text(x, 0, &said, style);
    }
    canvas.hline(1, 1, canvas.width() - 2, theme.border, '─');
}

/// One run of rows that lie together: the selection reads as one block.
fn band(canvas: &mut Canvas<'_>, top: i32, rows: i32, lit: bool, state: PartState) {
    let (_, bg) = row_colors(canvas, lit);
    let area = Rect::new(0, top, canvas.width() - 1, rows);
    let marked = PartState { current: lit, ..state };
    canvas.part(Part::Row(bg), area, marked);
    canvas.fill_rect(area, bg);
}

/// `lit`: the row lies on the selection's band. `cursor`: it is the one keys act on.
fn row(
    canvas: &mut Canvas<'_>,
    y: i32,
    entry: &Entry<'_>,
    (lit, cursor, hover, cut): (bool, bool, bool, bool),
    c: &Columns,
) {
    let theme = canvas.theme();
    let (fg, bg) = row_colors(canvas, lit);
    let ground = match lit || cursor || hover {
        true => bg,
        false => theme.panel_bg,
    };
    let text = if cut { theme.dim } else { fg };
    let strong = ink(text, ground);
    let quiet = match lit && !cut {
        true => strong,
        false => ink(theme.dim, ground),
    };
    let kind = Kind::of(entry.kind, entry.name);
    let tint = if cut { theme.dim } else { kind.colour(theme) };
    let mark = Part::Mark { sign: kind.sign(), ink: tint, ground };
    canvas.part(mark, Rect::new(2, y, 2, 1), PartState::default());
    canvas.text(2, y, kind.letter(), ink(tint, ground));
    if lit && !canvas.has_shapes() {
        canvas.text(0, y, "▌", ink(theme.accent, ground));
    }
    let name = entry.name.to_string_lossy();
    let room = c.name_end - 5 - if entry.link { 2 } else { 0 };
    let wrote = canvas.text_fit(5, y, room, &name, strong);
    if entry.link {
        canvas.text(5 + wrote + 1, y, "↗", ink(theme.dim, ground));
    }
    if cursor {
        canvas.style(5, y, wrote, Style::BOLD);
    }
    let facts = entry.facts;
    if let (Some(x), Some(facts), false) = (c.size, facts, entry.is_folder()) {
        let said = format::size(facts.size);
        canvas.text(x + SIZE - said.chars().count() as i32, y, &said, quiet);
    }
    if let (Some(x), Some(facts)) = (c.modified, facts) {
        let since = u64::try_from(facts.modified).unwrap_or(0);
        let time = UNIX_EPOCH + Duration::from_nanos(since);
        canvas.text_fit(x, y, MODIFIED, &format::date(time, SystemTime::now()), quiet);
    }
    if let Some(x) = c.kind {
        canvas.text_fit(x, y, KIND, kind.word(), quiet);
    }
}

pub fn paint(
    cx: &View<'_, Files>,
    canvas: &mut Canvas<'_>,
    shown: Range<usize>,
    hover: Option<usize>,
) {
    let columns = columns(canvas.width());
    head(cx, canvas, &columns);
    let listing = cx.app.listing();
    let lit = |at: usize| listing.entry(at).is_some_and(|entry| lit(cx.app, &entry, at));
    let y = |at: usize| HEAD + (at - shown.start) as i32;
    let mut at = shown.start;
    while at < shown.end {
        if lit(at) {
            let rows = (at..shown.end).take_while(|&next| lit(next)).count();
            let state = PartState { focus: true, ..PartState::default() };
            band(canvas, y(at), rows as i32, true, state);
            at += rows;
            continue;
        }
        if at == listing.cursor || hover == Some(at) {
            let state = PartState { hover: true, focus: true, ..PartState::default() };
            band(canvas, y(at), 1, false, state);
        }
        at += 1;
    }
    for at in shown.clone() {
        let Some(entry) = listing.entry(at) else { continue };
        let state = (lit(at), at == listing.cursor, hover == Some(at), cut(cx.app, &entry));
        row(canvas, y(at), &entry, state, &columns);
    }
}
