//! One widget for every view of a folder. What is picked, the cursor, the keys, the menu and the
//! scrolling are the same in all of them; a view only places its entries and draws them.

mod details;
pub use details::Column;
pub(super) use details::excerpt;
mod flow;
pub use flow::{Flow, Line, Lines, Shape};
mod grid;

pub use grid::STEPS;

use std::collections::HashSet;
use std::path::PathBuf;

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, PartState};
use qxtui::core::{Cx, Drag, DropEffect, Flags, Offer, View, Widget};
use qxtui::render::{Style, width};
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Track};

pub use grid::{fitting, resized};

use super::carry;
use super::model::Listing;
use super::paint::ink;
use super::peek::Wish;
use super::places::ShelfKind;
use super::{Files, rows};
use crate::preview::Edge;
use crate::read::{Entry, State};
use crate::settings::GridSize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Details,
    Grid(GridSize),
}

/// The flow of the view of the current folder. `step`: the rows from one line of the list
/// to the next.
fn flow(app: &Files, width: i32) -> Flow {
    let shape = match app.mode(width) {
        Mode::Details => details::flow(width, app.step()),
        Mode::Grid(size) => grid::flow(size, width),
    };
    let listing = app.listing();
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
    let Some(shown) = &cx.app.listing().shown else { return };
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

fn cut(app: &Files, entry: &Entry<'_>) -> bool {
    let shown = app.listing().shown.as_ref();
    shown.is_some_and(|shown| app.is_cut(&shown.path_of(entry)))
}

/// The folder among the entries at `at`, and its row.
fn folder_under(app: &Files, width: i32, at: qxtui::Point) -> Option<(usize, PathBuf)> {
    let at = Pane::index(app, width, at.x, at.y)?;
    let entry = app.listing().entry(at).filter(Entry::is_folder)?;
    Some((at, app.listing().shown.as_ref()?.path_of(&entry)))
}

/// What one side's tiles want pictures of.
#[derive(Default)]
pub struct Wanted {
    pictures: (Vec<(PathBuf, i128)>, Option<Edge>),
    folders: (Vec<(PathBuf, i64)>, HashSet<PathBuf>, Option<Wish>),
}

impl Files {
    /// Asks for what the tiles of all sides that show want: a side asking alone would have the
    /// other's given up.
    fn ask_pictures(&mut self) {
        let tab = &self.tabs[self.current];
        let shown = [!tab.right || tab.other.is_some(), tab.right || tab.other.is_some()];
        let (mut pictures, mut edge) = (Vec::new(), None);
        let (mut folders, mut near, mut wish) = (Vec::new(), HashSet::new(), None::<Wish>);
        for (wanted, _) in self.wanted.iter().zip(shown).filter(|(_, shown)| *shown) {
            pictures.extend_from_slice(&wanted.pictures.0);
            edge = edge.max(wanted.pictures.1);
            folders.extend_from_slice(&wanted.folders.0);
            near.extend(wanted.folders.1.iter().cloned());
            if let Some(other) = wanted.folders.2
                && wish.is_none_or(|wish| other.size.w > wish.size.w)
            {
                wish = Some(other);
            }
        }
        match edge {
            Some(edge) => self.pictures.want(pictures, edge),
            None => self.pictures.rest(),
        }
        match wish {
            Some(wish) => self.peeks.want(folders, &near, wish),
            None => self.peeks.rest(),
        }
    }
}

pub struct Pane {
    /// The side of the window it is on.
    right: bool,
    hover: Option<usize>,
    /// The folder that what is dragged over the window would go into.
    /// What is dragged would go into the folder shown.
    whole: bool,
    /// A press that may yet become a drag.
    press: Option<carry::Press>,
    over: Option<usize>,
    /// The scrollbar's thumb is held.
    grab: Option<Grab>,
    width: i32,
}

impl Pane {
    pub fn on(right: bool) -> Pane {
        Pane { right, hover: None, over: None, whole: false, press: None, grab: None, width: 0 }
    }

    fn scroll_to(app: &mut Files, flow: &Flow, height: i32, offset: i32) {
        let view = flow.scroll(app.listing().offset, height);
        app.listing_mut().offset = offset.min(view.total - view.visible).max(0);
    }

    pub(super) fn index(app: &Files, width: i32, x: i32, y: i32) -> Option<usize> {
        flow(app, width).at(x, y, app.listing().offset)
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
        cx.app.fit_halves(&mut cx.ui);
        cx.app.look_at_side(self.right);
        self.lay(cx);
        cx.app.aside.set(false);
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        cx.app.look_at_side(self.right);
        self.draw(cx, canvas);
        cx.app.aside.set(false);
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        cx.app.look_at_side(self.right);
        let taken = self.pointed(cx, event);
        cx.app.aside.set(false);
        taken
    }

    fn click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let Some(press) = self.press.take() else { return };
        cx.app.look_at_side(self.right);
        let at = Pane::index(cx.app, self.width, at.x, at.y);
        cx.app.aside.set(false);
        cx.app.clicked(&mut cx.ui, press, at);
    }

    fn drag_moved(&mut self, cx: &mut Cx<'_, Files, ()>, drag: &Drag) {
        cx.app.carried_moved(&mut cx.ui, drag);
    }

    fn drag_ended(&mut self, cx: &mut Cx<'_, Files, ()>, _drag: &Drag, _effect: DropEffect) {
        cx.app.carried_ended(&mut cx.ui);
    }

    fn double_click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let two = cx.app.settings.clicks == crate::settings::Clicks::Two;
        // the press before it took this side into use
        if two && at.x < self.width - 1 && Pane::index(cx.app, self.width, at.x, at.y).is_some() {
            cx.app.enter(&mut cx.ui);
        }
    }

    fn click_element(&self, cx: &View<'_, Files>, at: qxtui::Point) -> u64 {
        cx.app.look_at_side(self.right);
        let found = Pane::index(cx.app, self.width, at.x, at.y).map_or(u64::MAX, |at| at as u64);
        cx.app.aside.set(false);
        found
    }

    fn hover_item(&self, cx: &View<'_, Files>, x: i32, y: i32) -> Option<u64> {
        let rect = cx.rect();
        cx.app.look_at_side(self.right);
        let found = Pane::index(cx.app, self.width, x - rect.x, y - rect.y);
        cx.app.aside.set(false);
        found.map(|at| at as u64)
    }

    fn tooltip(&self, cx: &View<'_, Files>, item: u64) -> Option<String> {
        cx.app.look_at_side(self.right);
        let hint = usize::try_from(item).ok().and_then(|at| cx.app.hit_hint(at, self.width));
        cx.app.aside.set(false);
        hint
    }

    fn drag_over(
        &mut self,
        cx: &mut Cx<'_, Files, ()>,
        drag: &mut Drag,
        at: qxtui::Point,
    ) -> DropEffect {
        // a pasted path goes to the folder in use, wherever the pointer was last seen
        let placed = !drag.offer().is_some_and(Offer::is_pasted);
        if placed {
            cx.app.look_at_side(self.right);
        }
        let under = folder_under(cx.app, self.width, at).filter(|_| placed);
        let into = match &under {
            Some((_, folder)) => folder.clone(),
            None => cx.app.tab().folder.path().to_owned(),
        };
        // beside search results lies no folder of theirs
        let beside_results = under.is_none() && cx.app.tab().find.is_some();
        let effect = match beside_results && drag.offer().is_none() {
            true => DropEffect::None,
            false => cx.app.drop_effect(drag, &into),
        };
        let takes = effect != DropEffect::None;
        let over = under.as_ref().filter(|_| takes).map(|under| under.0);
        let whole = placed && takes && under.is_none();
        if takes {
            let opens = over.map(|_| Some(self.right));
            *cx.app.spot.borrow_mut() = Some(carry::Spot { into, opens });
        }
        cx.app.aside.set(false);
        if (self.over, self.whole) != (over, whole) {
            (self.over, self.whole) = (over, whole);
            cx.ui.repaint();
        }
        effect
    }

    fn drag_leave(&mut self, cx: &mut Cx<'_, Files, ()>, _drag: &Drag) {
        (self.over, self.whole) = (None, false);
        cx.ui.repaint();
    }

    fn dropped(
        &mut self,
        cx: &mut Cx<'_, Files, ()>,
        drag: &Drag,
        at: qxtui::Point,
        _effect: DropEffect,
    ) {
        let placed = !drag.offer().is_some_and(Offer::is_pasted);
        if placed {
            cx.app.look_at_side(self.right);
        }
        let folder = folder_under(cx.app, self.width, at).filter(|_| placed);
        let into = match folder {
            Some((_, folder)) => folder,
            None => cx.app.tab().folder.path().to_owned(),
        };
        cx.app.aside.set(false);
        cx.app.take_drop(&mut cx.ui, drag, into);
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}

impl Pane {
    fn lay(&mut self, cx: &mut Cx<'_, Files, ()>) {
        let rect = cx.ui.rect();
        let mode = cx.app.mode(rect.w);
        let flow = flow(cx.app, rect.w);
        // not laid out yet: scrolling to the cursor now would go by a room that isn't there
        if rect.w < 1 || rect.h <= flow.shape.head {
            return;
        }
        cx.app.tab_mut().across = flow.shape.across as isize;
        let listing = cx.app.listing_mut();
        let mut offset = listing.offset;
        if std::mem::take(&mut listing.reveal) {
            offset = flow.reveal(offset, listing.cursor, rect.h);
        }
        Pane::scroll_to(cx.app, &flow, rect.h, offset);
        let shown = flow.shown(cx.app.listing().offset, rect.h);
        if cx.app.tab().find.is_none() {
            cx.app.tab().folder.in_view(shown.clone());
        }
        let cell = cx.ui.cell_pixels();
        if let Mode::Grid(size) = mode {
            grid::want(cx.app, size, cell, shown.clone());
            grid::draw_folders(cx.app, &mut cx.ui, size, cell, shown);
        } else {
            // no other view shows any
            cx.app.wanted[usize::from(self.right)] = Wanted::default();
        }
        cx.app.ask_pictures();
    }

    fn draw(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let mode = cx.app.mode(canvas.width());
        let flow = flow(cx.app, canvas.width());
        let listing = cx.app.listing();
        let view = flow.scroll(listing.offset, canvas.height());
        let find = cx.app.tab().find.as_ref();
        if let Some(find) = find.filter(|_| listing.len() == 0) {
            let said = match () {
                () if find.text.is_empty() => "Type to search below this folder",
                () if !find.done(listing) => "Searching…",
                () => "Nothing found",
            };
            canvas.text_centered(canvas.height() / 2, said, ink(theme.dim, theme.panel_bg));
        }
        let said = listing.shown.as_ref().filter(|_| find.is_none()).and_then(|shown| match &shown
            .state
        {
            State::Failed(error) => Some(format!("This folder cannot be read: {error}")),
            State::Gone => Some("This folder is gone".to_owned()),
            State::Ready if shown.is_empty() && shown.filtered > 0 => {
                Some("Nothing here has that name".to_owned())
            }
            State::Ready if shown.is_empty() => Some(
                match cx.app.shelf_kind() {
                    Some(ShelfKind::Trash) => "The trash is empty",
                    Some(ShelfKind::Recent) => "No recent files",
                    None => "Empty folder",
                }
                .to_owned(),
            ),
            _ => None,
        });
        if let Some(said) = said {
            canvas.text_centered(canvas.height() / 2, &said, ink(theme.dim, theme.panel_bg));
        }
        let head = flow.shape.head;
        let height = (canvas.height() - head).max(0);
        canvas.scrolls(Rect::new(0, head, canvas.width() - 1, height), flow.scrolled(view.offset));
        let shown = flow.shown(view.offset, canvas.height());
        let hover = self.over.or_else(|| self.hover.filter(|_| cx.hovered()));
        match mode {
            Mode::Details => details::paint(cx, canvas, &flow, shown, hover),
            Mode::Grid(size) => grid::paint(cx, canvas, size, &flow, shown, hover),
        }
        headings(cx, canvas, &flow, view.offset);
        // the folder shown is what a drop would go into: an edge in the accent says so
        if self.whole {
            for y in head..canvas.height() {
                canvas.text(0, y, "▎", ink(theme.accent, theme.panel_bg));
            }
        }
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

    fn pointed(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        let rect = cx.ui.rect();
        let (x, y) = (event.x - rect.x, event.y - rect.y);
        let mode = cx.app.mode(rect.w);
        let flow = flow(cx.app, rect.w);
        let head = flow.shape.head;
        let view = flow.scroll(cx.app.listing().offset, rect.h);
        let track = Track { top: rect.y + head, height: rect.h - head };
        let point = Point { y: event.y, pixel: (event.py >= 0).then_some(event.py) };
        // a row of tiles is as far as several rows of a list
        let wheel = if mode == Mode::Details { 3 } else { 1 };
        match event.kind {
            MouseKind::WheelUp => Pane::scroll_to(cx.app, &flow, rect.h, view.offset - wheel),
            MouseKind::WheelDown => Pane::scroll_to(cx.app, &flow, rect.h, view.offset + wheel),
            MouseKind::Release => return self.grab.take().is_some(),
            MouseKind::Motion if event.button == 0 && self.press.is_some() => {
                let me = cx.ui.me();
                if self
                    .press
                    .as_ref()
                    .is_some_and(|press| cx.app.carry(&mut cx.ui, me, press, event))
                {
                    self.press = None;
                    self.hover = None;
                }
                return true;
            }
            MouseKind::Motion => match self.grab {
                Some(grab) => {
                    let cell = cx.ui.cell_pixels().h;
                    let offset = track.drag(point, cell, grab, view);
                    Pane::scroll_to(cx.app, &flow, rect.h, offset);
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
                self.press = cx.app.may_carry(event, at);
                if self.press.as_ref().is_some_and(carry::Press::holds_back) {
                } else if !rows::press(cx, event, at) {
                    return false;
                }
            }
            _ => return false,
        }
        cx.app.aside.set(false);
        cx.app.changed(&mut cx.ui);
        true
    }
}
