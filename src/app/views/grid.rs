//! The folder as tiles with small pictures, in the sizes of [`GridSize`].

use std::ops::Range;

use qxtui::core::View;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::render::{Style, width};
use qxtui::terminal::pictures::Colors;
use qxtui::{Rect, Size};

use super::super::kind::Kind;
use super::super::paint::{ink, row_colors};
use super::{Files, Flow, cut, lit};
use crate::preview::Edge;
use crate::read::Entry;
use crate::settings::{Choice, GridSize};

/// Fewer tiles beside each other than this are no grid to speak of.
const FEWEST: i32 = 3;

/// The cells a tile's picture has; its name stands under it.
fn art(size: GridSize) -> Size {
    match size {
        GridSize::Tiny => Size::new(8, 3),
        GridSize::Small => Size::new(10, 4),
        GridSize::Medium => Size::new(13, 5),
        GridSize::Large => Size::new(20, 8),
        GridSize::Huge => Size::new(30, 12),
    }
}

/// A tile with the blank column and row after it.
fn pitch(size: GridSize) -> Size {
    let art = art(size);
    Size::new(art.w + 3, art.h + 2)
}

/// Tiles beside each other, the margin and the scrollbar's column left out.
fn across(size: GridSize, width: i32) -> i32 {
    ((width - 2) / pitch(size).w).max(1)
}

/// `size`, or the largest below it that still puts a few beside each other.
pub fn fitting(mut size: GridSize, width: i32) -> GridSize {
    while across(size, width) < FEWEST && stepped(size, -1) != size {
        size = stepped(size, -1);
    }
    size
}

/// The size `by` steps up or down from `size`.
pub fn stepped(size: GridSize, by: isize) -> GridSize {
    let sizes = GridSize::ALL;
    let at = sizes.iter().position(|one| one.0 == size).unwrap_or(0);
    sizes[at.saturating_add_signed(by).min(sizes.len() - 1)].0
}

pub fn flow(size: GridSize, width: i32) -> Flow {
    let across = across(size, width) as usize;
    Flow { head: 0, left: 1, pitch: pitch(size), gap: Size::new(1, 1), across }
}

/// Asks for the pictures of the tiles that show.
pub fn want(app: &mut Files, size: GridSize, cell: Size, shown: Range<usize>) {
    let settings = &app.settings;
    if !settings.thumbnails {
        return;
    }
    let limit = u64::from(settings.thumbnail_limit).saturating_mul(1_000_000);
    let art = art(size);
    let edge = Edge::filling((art.w * cell.w).max(art.h * cell.h));
    let listing = app.listing();
    let wanted = shown.filter_map(|at| {
        let entry = listing.entry(at)?;
        let pictured =
            matches!(Kind::of(entry.kind, entry.name), Kind::Picture | Kind::Video | Kind::Pdf);
        let facts = entry.facts.filter(|facts| limit == 0 || facts.size <= limit)?;
        let path = listing.shown.as_ref()?.path_of(&entry);
        pictured.then_some((path, facts.modified.into()))
    });
    let wanted = wanted.collect();
    app.pictures.want(wanted, edge);
}

pub fn paint(
    cx: &View<'_, Files>,
    canvas: &mut Canvas<'_>,
    size: GridSize,
    flow: &Flow,
    shown: Range<usize>,
    hover: Option<usize>,
) {
    let theme = canvas.theme();
    let listing = cx.app.listing();
    let art = art(size);
    for at in shown.clone() {
        let Some(entry) = listing.entry(at) else { continue };
        let tile = flow.rect(at - shown.start);
        let cursor = at == listing.cursor;
        let lit = lit(cx.app, &entry, at);
        let hovered = hover == Some(at);
        let (fg, mut bg) = row_colors(canvas, lit);
        // with shapes a row is marked by its frame and bar, which would cut into the picture
        if canvas.has_shapes() {
            let base = match theme.panel_bg.is_rgb() {
                true => theme.panel_bg,
                false => theme.overlay_ground(),
            };
            bg = base.mix(theme.accent, if lit { 0.22 } else { 0.1 });
        }
        let marked = lit || cursor || hovered;
        if marked {
            // the ground says it: a row's bar at the left would cut into the picture
            let state = PartState { focus: true, hover: !lit, ..PartState::default() };
            canvas.part(Part::Row(bg), tile, state);
            canvas.fill_rect(tile, bg);
        }
        picture(cx, canvas, Rect::new(tile.x + 1, tile.y, art.w, art.h), &entry);
        let ground = if marked { bg } else { theme.panel_bg };
        let text = if cut(cx.app, &entry) { theme.dim } else { fg };
        let name = entry.name.to_string_lossy();
        let room = tile.w - 2;
        let wide = width::of_text(&name).min(room);
        let left = tile.x + 1 + (room - wide) / 2;
        canvas.text_fit(left, tile.y + art.h, room, &name, ink(text, ground));
        if cursor {
            canvas.style(left, tile.y + art.h, wide, Style::BOLD);
        }
    }
}

fn picture(cx: &View<'_, Files>, canvas: &mut Canvas<'_>, area: Rect, entry: &Entry<'_>) {
    let theme = canvas.theme();
    let shown = cx.app.listing().shown.as_ref();
    let path = shown.map(|shown| shown.path_of(entry));
    let graphics = cx.graphics();
    let made = path.and_then(|path| cx.app.pictures.of(&path));
    if let Some((picture, size)) = made
        && graphics.colors != Colors::None
        && cx.app.settings.thumbnails
    {
        let cells = fitted(*size, graphics.cell, Size::new(area.w, area.h));
        let x = area.x + (area.w - cells.w) / 2;
        let y = area.y + (area.h - cells.h) / 2;
        let at = Rect::new(x, y, cells.w, cells.h);
        canvas.picture(at, picture.id(), canvas.bounds(), theme.panel_bg);
        return;
    }
    card(canvas, area, Kind::of(entry.kind, entry.name), entry);
}

/// What stands where there is no picture: a folder's shape, or a page that says what it is.
fn card(canvas: &mut Canvas<'_>, area: Rect, kind: Kind, entry: &Entry<'_>) {
    let theme = canvas.theme();
    let tint = kind.colour(theme);
    let fill = |canvas: &mut Canvas<'_>, part: Rect, colour| {
        canvas.part(Part::Control(colour), part, PartState::default());
        canvas.fill_rect(part, colour);
    };
    if kind == Kind::Folder {
        let (wide, high) = ((area.w * 9 / 13).max(5), (area.h * 4 / 5).max(2));
        let (x, y) = (area.x + (area.w - wide) / 2, area.y + area.h - high);
        fill(canvas, Rect::new(x, y, wide * 4 / 9, 1), tint);
        fill(canvas, Rect::new(x, y + 1, wide, high - 1), tint);
        return;
    }
    let wide = (area.w * 7 / 13).max(5);
    let x = area.x + (area.w - wide) / 2;
    fill(canvas, Rect::new(x, area.y, wide, area.h), theme.faint);
    let ending = entry.extension();
    let said = match ending.len() {
        1..=4 => String::from_utf8_lossy(ending).to_uppercase(),
        _ => kind.letter().to_owned(),
    };
    let left = x + (wide - width::of_text(&said)) / 2;
    let middle = area.y + area.h / 2;
    canvas.text(left, middle, &said, ink(tint, theme.faint));
    canvas.style(left, middle, width::of_text(&said), Style::BOLD);
}

/// The cells a picture of `size` pixels takes in a room of `most` cells, no larger than it is.
fn fitted(size: Size, cell: Size, most: Size) -> Size {
    let cell = if cell.w > 0 && cell.h > 0 { cell } else { Size::new(8, 16) };
    let (width, height) = (f64::from(size.w.max(1)), f64::from(size.h.max(1)));
    let scale = (f64::from(most.w * cell.w) / width).min(f64::from(most.h * cell.h) / height);
    let scale = scale.min(1.0);
    let cells = |pixels: f64, cell: i32, most: i32| {
        ((pixels * scale / f64::from(cell)).round() as i32).clamp(1, most)
    };
    Size::new(cells(width, cell.w, most.w), cells(height, cell.h, most.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_window_takes_smaller_tiles() {
        assert_eq!(fitting(GridSize::Huge, 200), GridSize::Huge);
        assert_eq!(fitting(GridSize::Huge, 80), GridSize::Large);
        assert_eq!(fitting(GridSize::Medium, 40), GridSize::Tiny);
        assert_eq!(fitting(GridSize::Medium, 10), GridSize::Tiny);
        assert_eq!(stepped(GridSize::Tiny, -1), GridSize::Tiny);
        assert_eq!(stepped(GridSize::Huge, 1), GridSize::Huge);
        assert_eq!(stepped(GridSize::Medium, 1), GridSize::Large);
    }

    #[test]
    fn a_click_between_tiles_is_on_none() {
        let flow = flow(GridSize::Medium, 50);
        assert_eq!(flow.at(1, 0, 0, 10), Some(0));
        assert_eq!(flow.at(17, 0, 0, 10), Some(1));
        assert_eq!(flow.at(1, 7, 1, 10), Some(6));
        for (x, y) in [(0, 0), (16, 0), (1, 6), (49, 0), (1, -1)] {
            assert_eq!(flow.at(x, y, 0, 10), None, "{x} {y}");
        }
    }
}
