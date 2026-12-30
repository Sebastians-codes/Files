//! The folder as rows under sortable column heads.

use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::core::{PictureId, View};
use qxtui::render::Style;
use qxtui::terminal::pictures::Colors;
use qxtui::{Rect, Size};

use super::super::format;
use super::super::kind::Kind;
use super::super::paint::{ink, row_colors};
use super::super::place_look;
use super::{Files, Flow, cut, grid, lit};
use crate::desktop::places::PlaceKind;
use crate::read::{Entry, Sort};

/// The row of the column heads and the rule under them.
const HEAD: i32 = 2;

pub fn flow(width: i32) -> Flow {
    let pitch = Size::new((width - 1).max(1), 1);
    Flow { head: HEAD, left: 0, pitch, gap: Size::new(0, 0), across: 1 }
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
    let listing = cx.app.listing();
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

/// What a folder's row is marked with: a known one its sign, another the folder's shape.
#[derive(Clone, Copy, Default)]
struct Marked {
    known: Option<PlaceKind>,
    shape: Option<PictureId>,
}

fn marked(cx: &View<'_, Files>, canvas: &Canvas<'_>, entry: &Entry<'_>) -> Marked {
    let shown = cx.app.listing().shown.as_ref();
    let Some(shown) = shown.filter(|_| Kind::of(entry.kind, entry.name) == Kind::Folder) else {
        return Marked::default();
    };
    let known = cx.app.known.get(&shown.path_of(entry)).copied();
    let graphics = cx.graphics();
    let shape = (known.is_none() && graphics.colors != Colors::None)
        .then(|| cx.app.peeks.plain.get(&grid::row_shape(canvas.theme(), graphics.cell)))
        .flatten()
        .map(|picture| picture.id());
    Marked { known, shape }
}

/// `lit`: the row lies on the selection's band. `cursor`: it is the one keys act on.
fn row(
    canvas: &mut Canvas<'_>,
    y: i32,
    entry: &Entry<'_>,
    (lit, cursor, hover, cut): (bool, bool, bool, bool),
    c: &Columns,
    folder: Marked,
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
    let at = Rect::new(2, y, 2, 1);
    let (sign, letter) = match folder.known.and_then(|known| place_look(known, theme)) {
        Some((sign, letter, _)) => (sign, letter),
        None => (kind.sign(), kind.letter()),
    };
    match folder.shape.filter(|_| canvas.has_shapes() && !cut) {
        Some(picture) => canvas.picture(at, picture, canvas.bounds(), ground),
        None => {
            let mark = Part::Mark { sign, ink: tint, ground };
            canvas.part(mark, at, PartState::default());
            canvas.text(2, y, letter, ink(tint, ground));
        }
    }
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

/// The permission bits as `ls` writes them.
fn permissions(mode: u16) -> String {
    let bit = |shift: u32, letter| if mode & (1 << shift) != 0 { letter } else { '-' };
    (0..9).rev().map(|at| bit(at, ['x', 'w', 'r'][at as usize % 3])).collect()
}

pub fn paint(
    cx: &View<'_, Files>,
    canvas: &mut Canvas<'_>,
    shown: Range<usize>,
    hover: Option<usize>,
) {
    let columns = columns(&cx.app.settings.columns, canvas.width());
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
        let folder = marked(cx, canvas, &entry);
        row(canvas, y(at), &entry, state, &columns, folder);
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
