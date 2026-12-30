//! The folder as rows under sortable column heads.

use std::ops::Range;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qxtui::core::View;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::render::{Style, TextStyle, width};
use qxtui::{Rect, Size};

use super::super::format;
use super::super::kind::Kind;
use super::super::model::Listing;
use super::super::paint::{calm_colors, ink, row_colors};
use super::super::place_look;
use super::{Files, Flow, Shape, Spacing, cut};
use crate::desktop::places::PlaceKind;
use crate::read::{Entry, Hit, Line, Sort};
use crate::settings::Rows;

pub fn flow(width: i32, spacing: Spacing) -> Shape {
    let Spacing { step, rows } = spacing;
    // the row of the column heads, and the rule under them where there is room to spare
    let head = if rows == Rows::Tight { 1 } else { 2 };
    let pitch = Size::new((width - 1).max(1), step);
    Shape { head, left: 0, pitch, gap: Size::new(0, 0), across: 1, heading: step }
}

/// The column whose head is on cell `x`.
pub fn column(setting: &str, width: i32, x: i32) -> Sort {
    let columns = columns(setting, width);
    let shown = columns.shown.iter().rev().find(|shown| x >= shown.x - 1);
    shown.map_or(Sort::Name, |shown| shown.column.sort())
}

/// A column after the name. In the settings it is `word`, or `word:width`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Size,
    Modified,
    Kind,
    Accessed,
    Created,
    Permissions,
}

impl Column {
    pub const ALL: [Column; 6] = [
        Column::Size,
        Column::Modified,
        Column::Kind,
        Column::Accessed,
        Column::Created,
        Column::Permissions,
    ];

    fn word(self) -> &'static str {
        match self {
            Column::Size => "size",
            Column::Modified => "modified",
            Column::Kind => "kind",
            Column::Accessed => "accessed",
            Column::Created => "created",
            Column::Permissions => "permissions",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Column::Size => "Size",
            Column::Modified => "Modified",
            Column::Kind => "Kind",
            Column::Accessed => "Accessed",
            Column::Created => "Created",
            Column::Permissions => "Permissions",
        }
    }

    fn wide(self) -> i32 {
        match self {
            Column::Modified | Column::Accessed | Column::Created => 14,
            Column::Size | Column::Kind => 10,
            Column::Permissions => 11,
        }
    }

    fn sort(self) -> Sort {
        match self {
            Column::Size => Sort::Size,
            Column::Modified => Sort::Modified,
            Column::Kind => Sort::Extension,
            Column::Accessed => Sort::Accessed,
            Column::Created => Sort::Created,
            Column::Permissions => Sort::Mode,
        }
    }

    /// The columns of `setting`, each with its width; what names none is passed over.
    fn listed(setting: &str) -> impl Iterator<Item = (Column, i32)> {
        setting.split(',').filter_map(|part| {
            let (word, wide) = part.split_once(':').unwrap_or((part, ""));
            let column = Column::ALL.into_iter().find(|c| c.word() == word.trim())?;
            Some((column, wide.trim().parse().unwrap_or(column.wide()).clamp(4, 40)))
        })
    }

    /// Whether a list this wide has room for it.
    pub fn is_shown(self, setting: &str, width: i32) -> bool {
        columns(setting, width).shown.iter().any(|shown| shown.column == self)
    }

    pub fn is_in(self, setting: &str) -> bool {
        Column::listed(setting).any(|(column, _)| column == self)
    }

    /// `setting` with this column taken out, or put in before the first that comes after it.
    pub fn toggled(self, setting: &str) -> String {
        let mut parts: Vec<&str> = setting.split(',').filter(|part| !part.is_empty()).collect();
        if self.is_in(setting) {
            parts.retain(|part| !self.is_in(part));
        } else {
            let after = |part: &&str| {
                Column::listed(part).any(|(column, _)| column as usize > self as usize)
            };
            let at = parts.iter().position(after).unwrap_or(parts.len());
            parts.insert(at, self.word());
        }
        parts.join(",")
    }
}

#[derive(Clone, Copy)]
struct Shown {
    column: Column,
    x: i32,
    wide: i32,
}

struct Columns {
    shown: Vec<Shown>,
    /// Where the name ends.
    name_end: i32,
}

/// Which of the chosen columns fit, and where each begins. The first leaves the name 18 cells,
/// the others 26.
fn columns(setting: &str, width: i32) -> Columns {
    let mut fitting: Vec<(Column, i32)> = Vec::new();
    let mut taken = 0;
    for (column, wide) in Column::listed(setting) {
        let name = if fitting.is_empty() { 18 } else { 26 };
        if taken + wide + 2 > width - 2 - name {
            break;
        }
        taken += wide + 2;
        fitting.push((column, wide));
    }
    let mut end = width - 2;
    let mut shown: Vec<Shown> = fitting
        .into_iter()
        .rev()
        .map(|(column, wide)| {
            end -= wide + 2;
            Shown { column, x: end + 2, wide }
        })
        .collect();
    shown.reverse();
    Columns { shown, name_end: end }
}

fn head(cx: &View<'_, Files>, canvas: &mut Canvas<'_>, columns: &Columns) {
    let (listing, spacing) = (cx.app.seen().listing, cx.app.seen().spacing);
    let theme = canvas.theme();
    let after = columns.shown.iter().map(|s| (s.x, s.wide, s.column.sort(), s.column.title()));
    for (x, wide, column, title) in std::iter::once((3, 0, Sort::Name, "Name")).chain(after) {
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
            Sort::Size => x + wide - said.chars().count() as i32,
            _ => x,
        };
        canvas.text(x, 0, &said, style);
    }
    if spacing.rows == Rows::Tight {
        canvas.style(1, 0, canvas.width() - 2, Style::UNDERLINE);
    } else {
        canvas.hline(1, 1, canvas.width() - 2, theme.border, '─');
    }
}

/// One run of rows that lie together: the selection reads as one block.
fn band(canvas: &mut Canvas<'_>, top: i32, rows: i32, lit: bool, state: PartState) {
    let calm = lit && !state.focus;
    let (_, bg) = if calm { calm_colors(canvas) } else { row_colors(canvas, lit) };
    let area = Rect::new(0, top, canvas.width() - 1, rows);
    let marked = PartState { current: lit, ..state };
    canvas.part(Part::Row(bg), area, marked);
    canvas.fill_rect(area, bg);
}

/// The rows the entry `at` covers: two where a line of its contents stands under its name.
fn lines(listing: &Listing, at: usize) -> i32 {
    let found = listing.entry(at).and_then(|entry| listing.shown.as_ref()?.hit(&entry));
    if found.is_some_and(|hit| !hit.lines.is_empty()) { 2 } else { 1 }
}

/// What a folder that is known for something is marked with.
fn known(cx: &View<'_, Files>, entry: &Entry<'_>) -> Option<PlaceKind> {
    let shown = cx.app.seen().listing.shown.as_ref();
    let shown = shown.filter(|_| Kind::of(entry.kind, entry.name) == Kind::Folder)?;
    cx.app.known.get(&shown.path_of(entry)).copied()
}

/// `lit`: the row lies on the selection's band. `cursor`: it is the one keys act on.
fn row(
    canvas: &mut Canvas<'_>,
    y: i32,
    (entry, name): (&Entry<'_>, &str),
    (lit, cursor, hover, cut, calm): (bool, bool, bool, bool, bool),
    c: &Columns,
    known: Option<PlaceKind>,
    found: Option<(&Hit, &Path)>,
) {
    let theme = canvas.theme();
    let (fg, bg) = if calm && lit { calm_colors(canvas) } else { row_colors(canvas, lit) };
    let ground = match lit || hover {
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
    let at = Rect::new(2, y, 2, 1);
    let (sign, letter) = match known.and_then(|known| place_look(known, theme)) {
        Some((sign, letter, _)) => (sign, letter),
        None => (kind.sign(), kind.letter()),
    };
    canvas.part(Part::Mark { sign, ink: tint, ground }, at, PartState::default());
    canvas.text(2, y, letter, ink(tint, ground));
    if lit && !calm && !canvas.has_shapes() {
        canvas.text(0, y, "▌", ink(theme.accent, ground));
    }
    let room = c.name_end - 5 - if entry.link { 2 } else { 0 };
    let wrote = canvas.text_fit(5, y, room, name, strong);
    if entry.link {
        canvas.text(5 + wrote + 1, y, "↗", ink(theme.dim, ground));
    }
    if let Some((hit, root)) = found {
        let marked = ink(theme.accent, ground);
        mark(canvas, (5, y), wrote, name, &hit.spots, marked);
        let after = 5 + wrote + 2 + if entry.link { 2 } else { 0 };
        // where a name alone does not tell which of several it is
        let below = hit.folder_below(root);
        let worded = hit.lines.first().is_some_and(|line| line.number == 0);
        if !worded && !below.as_os_str().is_empty() && c.name_end - after > 4 {
            let said = end_of(&below.to_string_lossy(), c.name_end - after);
            canvas.text(after, y, &said, quiet);
        }
        if let Some(line) = hit.lines.first() {
            content(canvas, y + 1, canvas.width() - 3, line, hit.line_count, (quiet, marked));
        }
    }
    // where the cursor's row is not selected, a line under its name and no ground
    if cursor && !calm {
        let mark = if lit { Style::BOLD } else { Style::BOLD | Style::UNDERLINE };
        canvas.style(5, y, wrote, mark);
    }
    let Some(facts) = entry.facts else { return };
    let date = |nanos: i64| {
        let since = u64::try_from(nanos).unwrap_or(0);
        format::date(UNIX_EPOCH + Duration::from_nanos(since), SystemTime::now())
    };
    for &Shown { column, x, wide } in &c.shown {
        let said = match column {
            Column::Size if entry.is_folder() => continue,
            Column::Size => {
                let said = format::size(facts.size);
                canvas.text(x + wide - said.chars().count() as i32, y, &said, quiet);
                continue;
            }
            // nothing says when: an archive's folder that it has no entry for
            Column::Modified if facts.modified == 0 => continue,
            Column::Accessed if facts.accessed == 0 => continue,
            Column::Modified => date(facts.modified),
            Column::Accessed => date(facts.accessed),
            Column::Created => match facts.created {
                Some(created) => date(created),
                None => continue,
            },
            Column::Permissions => permissions(facts.mode),
            Column::Kind => {
                canvas.text_fit(x, y, wide, kind.word(), quiet);
                continue;
            }
        };
        canvas.text_fit(x, y, wide, &said, quiet);
    }
}

/// A path in `columns`: where it does not fit, its end, which says the most.
fn end_of(path: &str, columns: i32) -> String {
    if width::of_text(path) <= columns {
        return path.to_owned();
    }
    let mut from = path.len();
    for (at, _) in path.char_indices().rev() {
        if width::of_text(&path[at..]) >= columns {
            break;
        }
        from = at;
    }
    format!("…{}", &path[from..])
}

/// Draws again, lit, the parts of a name or line that were found, as far as `wrote` shows them.
fn mark(
    canvas: &mut Canvas<'_>,
    (x, y): (i32, i32),
    wrote: i32,
    said: &str,
    spots: &[Range<usize>],
    style: TextStyle,
) {
    for spot in spots {
        let (Some(before), Some(part)) = (said.get(..spot.start), said.get(spot.clone())) else {
            continue;
        };
        let from = width::of_text(before);
        if from + width::of_text(part) < wrote {
            canvas.text(x + from, y, part, style);
            canvas.style(x + from, y, width::of_text(part), Style::BOLD);
        }
    }
}

/// A matched line as it is shown: what stands before it, the line with no tabs, and where
/// in it to start so that the first match is in sight.
pub(crate) fn excerpt(line: &Line, count: usize) -> (String, String, usize) {
    // line 0 is said of the file, and is none of its lines
    let mut head = match line.number {
        0 => String::new(),
        number => format!("{number}: "),
    };
    if count > 1 {
        head = format!("{count} lines · {head}");
    }
    let first = line.spots.first().map_or(0, |spot| spot.start);
    let text = line.text.replace(['\t', '\r'], " ");
    // the blank before the words is of no use, and a far match would be cut off
    let from = text.char_indices().rev().filter(|&(at, _)| at < first).nth(20).map_or(0, |c| c.0);
    let from = from.max(text.len() - text.trim_start().len()).min(first);
    (head, text, from)
}

/// The first line with the text, under the name: its number, and the line from a little before
/// what was found.
fn content(
    canvas: &mut Canvas<'_>,
    y: i32,
    end: i32,
    line: &Line,
    count: usize,
    (quiet, marked): (TextStyle, TextStyle),
) {
    let (head, text, from) = excerpt(line, count);
    let cut = &text[from..];
    let x = 5 + canvas.text_fit(5, y, end - 5, &head, quiet);
    let wrote = canvas.text_fit(x, y, end - x, cut, quiet);
    let spots: Vec<Range<usize>> = line
        .spots
        .iter()
        .filter(|s| s.start >= from)
        .map(|s| s.start - from..s.end - from)
        .collect();
    mark(canvas, (x, y), wrote, cut, &spots, marked);
}

/// The permission bits as `ls` writes them.
pub fn permissions(mode: u16) -> String {
    let bit = |shift: u32, letter| if mode & (1 << shift) != 0 { letter } else { '-' };
    (0..9).rev().map(|at| bit(at, ['x', 'w', 'r'][at as usize % 3])).collect()
}

pub fn paint(
    cx: &View<'_, Files>,
    canvas: &mut Canvas<'_>,
    flow: &Flow,
    shown: Range<usize>,
    hover: Option<usize>,
) {
    let columns = columns(&cx.app.settings.columns, canvas.width());
    head(cx, canvas, &columns);
    let listing = cx.app.seen().listing;
    let lit = |at: usize| listing.is_selected(at);
    let (step, calm) = (cx.app.seen().spacing.step, cx.app.seen().calm);
    let y = |at: usize| flow.rect(at, listing.offset).y;
    let mut at = shown.start;
    while at < shown.end {
        if lit(at) {
            // a heading in between ends the block
            let joined = |&next: &usize| lit(next) && y(next) == y(at) + (next - at) as i32 * step;
            let rows = (at..shown.end).take_while(joined).count();
            let state = PartState { focus: !calm, ..PartState::default() };
            // picked neighbours are one block, the air between them too
            let tall = (rows as i32 - 1) * step + lines(listing, at + rows - 1);
            band(canvas, y(at), tall, true, state);
            at += rows;
            continue;
        }
        if hover == Some(at) {
            let state = PartState { hover: true, focus: true, ..PartState::default() };
            band(canvas, y(at), lines(listing, at), false, state);
        }
        at += 1;
    }
    for at in shown.clone() {
        let Some(entry) = listing.entry(at) else { continue };
        let found = listing.shown.as_ref().and_then(|s| Some((s.hit(&entry)?, s.path())));
        let cursor = listing.cursor_row() == Some(at);
        let state = (lit(at), cursor, hover == Some(at), cut(cx.app, &entry), calm);
        let known = known(cx, &entry);
        let name = cx.app.name_of(&entry);
        row(canvas, y(at), (&entry, &name), state, &columns, known, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_chosen_fit_the_width_and_answer_their_heads() {
        let titles = |setting: &str, width| {
            columns(setting, width).shown.iter().map(|s| s.column.title()).collect::<Vec<_>>()
        };
        assert_eq!(titles("size,modified,kind", 120), ["Size", "Modified", "Kind"]);
        assert_eq!(titles("size,modified,kind", 31), [""; 0]);
        assert_eq!(titles("kind, size:20,nothing", 120), ["Kind", "Size"]);
        assert_eq!(column("permissions", 80, 70), Sort::Mode);
        assert_eq!(column("permissions", 80, 3), Sort::Name);
        assert_eq!(Column::Kind.toggled("size,modified"), "size,modified,kind");
        assert_eq!(Column::Modified.toggled("size,kind"), "size,modified,kind");
        assert_eq!(Column::Size.toggled("size:8,kind"), "kind");
        assert_eq!(permissions(0o754), "rwxr-xr--");
    }
}
