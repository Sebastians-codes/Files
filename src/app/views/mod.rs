//! One widget for every view of a folder. What is picked, the cursor, the keys, the menu and the
//! scrolling are the same in all of them; a view only places its entries and draws them.

mod details;
pub use details::Column;
mod flow;
pub use flow::{Flow, Line, Lines, Shape};
mod grid;

pub use grid::STEPS;
#[cfg(test)]
pub use grid::signs;

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, PartState};
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::render::{Style, width};
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Track};

pub use grid::{
    draw_folders, file_covers, fitting, folder_covers, has_pictures, resized, want,
};

use super::model::Listing;
use super::paint::ink;
use super::{Files, Tab, rows};
use crate::read::{Entry, State};
use crate::settings::GridSize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Details,
    Grid(GridSize),
}

/// Where the rows of `listing` go. `step`: the rows from one line of the list to the next.
pub fn flow(listing: &Listing, mode: Mode, step: i32, width: i32) -> Flow {
    let shape = match mode {
        Mode::Details => details::flow(width, step),
        Mode::Grid(size) => grid::flow(size, width),
    };
    shape.lay(starts(listing), listing.len())
}

fn starts(listing: &Listing) -> impl Iterator<Item = usize> {
    listing.shown.iter().flat_map(|shown| shown.sections().map(|(row, _)| row))
}

/// How far up and down are from the cursor, with `across` entries on a line.
pub fn beside(listing: &Listing, across: usize, down: bool) -> isize {
    let lines = Lines::new(starts(listing), listing.len(), across);
    lines.beside(listing.cursor, down) as isize - listing.cursor as isize
}

/// Names each section that shows above its entries.
fn headings(cx: &View<'_, Files>, canvas: &mut Canvas<'_>, flow: &Flow, offset: i32) {
    let Some(shown) = &cx.app.seen().listing.shown else { return };
    let theme = canvas.theme();
    let sections: Vec<_> = shown.sections().collect();
    for line in flow.showing(offset, canvas.height()) {
        let Line::Head(at) = flow.lines.line(line) else { continue };
        let Some((start, name)) = sections.get(at) else { continue };
        let end = sections.get(at + 1).map_or(shown.len(), |next| next.0);
        let y = flow.y(line, offset);
        let room = (canvas.width() - 3).max(0);
        let wide = width::of_text(name);
        canvas.text(1, y, name, ink(theme.text, theme.panel_bg));
        canvas.style(1, y, wide, Style::BOLD);
        let count = (end - start).to_string();
        if wide + 2 + count.len() as i32 <= room {
            canvas.text(wide + 3, y, &count, ink(theme.dim, theme.panel_bg));
        }
    }
}

/// What is said in place of rows, where a tab has none to show.
pub(super) fn note(tab: &Tab) -> Option<String> {
    if let Some(find) = &tab.find {
        let note = match () {
            () if tab.listing.len() > 0 => return None,
            () if find.text.is_empty() => "Type to search below this folder",
            () if !find.done(&tab.listing) => "Searching…",
            () => "Nothing found",
        };
        return Some(note.to_owned());
    }
    let shown = tab.listing.shown.as_ref()?;
    let note = match &shown.state {
        State::Failed(error) => return Some(format!("This folder cannot be read: {error}")),
        State::Gone => "This folder is gone",
        State::Ready if shown.is_empty() && shown.filtered > 0 => "Nothing here has that name",
        State::Ready if shown.is_empty() => "Empty folder",
        _ => return None,
    };
    Some(note.to_owned())
}

fn cut(app: &Files, entry: &Entry<'_>) -> bool {
    let shown = app.seen().listing.shown.as_ref();
    shown.is_some_and(|shown| app.is_cut(&shown.path_of(entry)))
}

#[derive(Default)]
pub struct Pane {
    hover: Option<usize>,
    /// The scrollbar's thumb is held.
    grab: Option<Grab>,
    width: i32,
}

impl Pane {
    /// The entry at a place in the pane; `None` also while that shows a folder that was left.
    pub(super) fn index(app: &Files, width: i32, x: i32, y: i32) -> Option<usize> {
        if app.before.is_some() {
            return None;
        }
        let listing = app.listing();
        let flow = flow(listing, app.mode(app.tab().view, width), app.step(), width);
        flow.at(x, y, listing.offset)
    }

    /// The mouse over a folder that was left: what is under it is about to change, so only going
    /// back and forward counts.
    fn passing(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        match (event.kind, event.button) {
            (MouseKind::Release, _) => return self.grab.take().is_some(),
            (MouseKind::Press, 8 | 9) => _ = rows::press(cx, event, None),
            _ => return false,
        }
        cx.app.changed(&mut cx.ui);
        true
    }
}

impl Widget<Files> for Pane {
    type Event = ();

    fn flags(&self) -> Flags {
        Flags {
            clickable: true,
            captures_mouse: true,
            takes_right_button: true,
            as_painted: true,
            ..Flags::default()
        }
    }

    fn prepare(&mut self, cx: &mut Cx<'_, Files, ()>) {
        cx.app.arrange(&mut cx.ui);
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let seen = cx.app.seen();
        let (listing, mode) = (seen.listing, cx.app.mode(seen.view, canvas.width()));
        let flow = flow(listing, mode, seen.step, canvas.width());
        let view = flow.scroll(listing.offset, canvas.height());
        if let Some(note) = cx.app.note() {
            canvas.text_centered(canvas.height() / 2, &note, ink(theme.dim, theme.panel_bg));
        }
        let head = flow.shape.head;
        let height = (canvas.height() - head).max(0);
        canvas.scrolls(Rect::new(0, head, canvas.width() - 1, height), flow.scrolled(view.offset));
        let shown = flow.shown(view.offset, canvas.height());
        let hover = self.hover.filter(|_| cx.hovered());
        match mode {
            Mode::Details => details::paint(cx, canvas, &flow, shown, hover),
            Mode::Grid(size) => grid::paint(cx, canvas, size, &flow, shown, hover),
        }
        headings(cx, canvas, &flow, view.offset);
        vscroll::draw(
            canvas,
            canvas.width() - 1,
            Track { top: head, height },
            view,
            theme.dim,
            theme.faint,
            theme.scrollbar,
            PartState::default(),
        );
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        let rect = cx.ui.rect();
        let (x, y) = (event.x - rect.x, event.y - rect.y);
        if cx.app.before.is_some() {
            return self.passing(cx, event);
        }
        let mode = cx.app.mode(cx.app.tab().view, rect.w);
        let flow = flow(cx.app.listing(), mode, cx.app.step(), rect.w);
        let scroll = |app: &mut Files, to| app.listing_mut().scroll_to(&flow, rect.h, to);
        let head = flow.shape.head;
        let view = flow.scroll(cx.app.listing().offset, rect.h);
        let track = Track { top: rect.y + head, height: rect.h - head };
        let point = Point { y: event.y, pixel: (event.py >= 0).then_some(event.py) };
        // a row of tiles is as far as several rows of a list
        let wheel = if mode == Mode::Details { 3 } else { 1 };
        match event.kind {
            MouseKind::WheelUp => scroll(cx.app, view.offset - wheel),
            MouseKind::WheelDown => scroll(cx.app, view.offset + wheel),
            MouseKind::Release => return self.grab.take().is_some(),
            MouseKind::Motion => match self.grab {
                Some(grab) => {
                    let cell = cx.ui.cell_pixels().h;
                    let offset = track.drag(point, cell, grab, view);
                    scroll(cx.app, offset);
                }
                None => {
                    let at = Pane::index(cx.app, rect.w, x, y);
                    return std::mem::replace(&mut self.hover, at) != at;
                }
            },
            MouseKind::Press if y < head => match event.button {
                0 => {
                    let sort = details::column(&cx.app.settings.columns, rect.w, x);
                    cx.app.sort_by(sort);
                }
                2 => cx.app.column_menu(&mut cx.ui, qxtui::Point::new(event.x, event.y)),
                _ => return false,
            },
            MouseKind::Press if x == rect.w - 1 && view.total > view.visible => {
                let cell = cx.ui.cell_pixels().h;
                self.grab = Some(track.grab(point, cell, view));
            }
            MouseKind::Press => {
                let at = Pane::index(cx.app, rect.w, x, y);
                if !rows::press(cx, event, at) {
                    return false;
                }
            }
            _ => return false,
        }
        cx.app.changed(&mut cx.ui);
        true
    }

    fn double_click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let two = cx.app.settings.clicks == crate::settings::Clicks::Two;
        if two && at.x < self.width - 1 && Pane::index(cx.app, self.width, at.x, at.y).is_some() {
            cx.app.enter(&mut cx.ui);
        }
    }

    fn click_element(&self, cx: &View<'_, Files>, at: qxtui::Point) -> u64 {
        Pane::index(cx.app, self.width, at.x, at.y).map_or(u64::MAX, |at| at as u64)
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}
