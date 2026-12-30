//! One widget for every view of a folder. What is picked, the cursor, the keys, the menu and the
//! scrolling are the same in all of them; a view only places its entries and draws them.

mod details;
pub use details::Column;
mod grid;

pub use grid::STEPS;

use qxtui::core::canvas::{Canvas, PartState};
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Scroll, Track};
use qxtui::{Rect, Size};

pub use grid::{fitting, resized};

use super::paint::ink;
use super::{Files, rows};
use crate::read::{Entry, State};
use crate::settings::GridSize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Details,
    Grid(GridSize),
}

/// Where a view's entries go: in rows of `across`, each `pitch` cells from the one before it.
#[derive(Clone, Copy)]
pub struct Flow {
    /// Rows above the entries that stay as they scroll.
    head: i32,
    left: i32,
    pitch: Size,
    /// The part of `pitch` between entries, where a click is on none.
    gap: Size,
    across: usize,
}

impl Flow {
    /// `step`: the rows from one line of the list to the next.
    pub fn new(mode: Mode, width: i32, step: i32) -> Flow {
        match mode {
            Mode::Details => details::flow(width, step),
            Mode::Grid(size) => grid::flow(size, width),
        }
    }

    /// The room of the entry `n` places after the first shown.
    fn rect(&self, n: usize) -> Rect {
        let (column, row) = ((n % self.across) as i32, (n / self.across) as i32);
        let (x, y) = (self.left + column * self.pitch.w, self.head + row * self.pitch.h);
        Rect::new(x, y, self.pitch.w - self.gap.w, self.pitch.h - self.gap.h)
    }

    /// The entry on the widget's cell (x, y), scrolled by `offset` rows.
    fn at(&self, x: i32, y: i32, offset: i32, len: usize) -> Option<usize> {
        let (x, y) = (x - self.left, y - self.head);
        if x < 0 || y < 0 {
            return None;
        }
        let (column, row) = (x / self.pitch.w, offset + y / self.pitch.h);
        let between = x % self.pitch.w >= self.pitch.w - self.gap.w
            || y % self.pitch.h >= self.pitch.h - self.gap.h;
        if column >= self.across as i32 || between {
            return None;
        }
        let at = usize::try_from(row).ok()? * self.across + column as usize;
        (at < len).then_some(at)
    }

    /// The scrolling, in rows.
    fn scroll(&self, offset: i32, len: usize, height: i32) -> Scroll {
        let total = i32::try_from(len.div_ceil(self.across)).unwrap_or(i32::MAX);
        let visible = ((height - self.head) / self.pitch.h).max(1);
        Scroll { offset, visible, total }
    }

    /// The entries that show, a row cut off at the bottom among them.
    fn shown(&self, offset: i32, len: usize, height: i32) -> std::ops::Range<usize> {
        let first = usize::try_from(offset).unwrap_or(0) * self.across;
        let room = (height - self.head).max(0);
        let rows = usize::try_from((room + self.pitch.h - 1) / self.pitch.h).unwrap_or(0);
        first.min(len)..len.min(first + rows * self.across)
    }
}

/// Picked, or under the cursor where nothing is: beside picked entries the cursor must not pass
/// for one of them.
fn lit(app: &Files, entry: &Entry<'_>, at: usize) -> bool {
    let listing = app.listing();
    listing.is_picked(entry.id) || at == listing.cursor && listing.picked_count() == 0
}

fn cut(app: &Files, entry: &Entry<'_>) -> bool {
    let shown = app.listing().shown.as_ref();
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
    fn scroll_to(app: &mut Files, flow: &Flow, height: i32, offset: i32) {
        let view = flow.scroll(app.listing().offset, app.listing().len(), height);
        app.listing_mut().offset = offset.min(view.total - view.visible).max(0);
    }

    pub(super) fn index(app: &Files, width: i32, x: i32, y: i32) -> Option<usize> {
        let listing = app.listing();
        Flow::new(app.mode(width), width, app.step()).at(x, y, listing.offset, listing.len())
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
        let rect = cx.ui.rect();
        let mode = cx.app.mode(rect.w);
        let flow = Flow::new(mode, rect.w, cx.app.step());
        // not laid out yet: scrolling to the cursor now would go by a room that isn't there
        if rect.w < 1 || rect.h <= flow.head {
            return;
        }
        cx.app.across = flow.across as isize;
        let listing = cx.app.listing_mut();
        let view = flow.scroll(listing.offset, listing.len(), rect.h);
        let mut offset = view.offset;
        if std::mem::take(&mut listing.reveal) {
            let row = i32::try_from(listing.cursor / flow.across).unwrap_or(i32::MAX);
            offset = offset.min(row).max(row - view.visible + 1);
        }
        Pane::scroll_to(cx.app, &flow, rect.h, offset);
        let listing = cx.app.listing();
        let shown = flow.shown(listing.offset, listing.len(), rect.h);
        cx.app.tab().folder.in_view(shown.clone());
        let cell = cx.ui.cell_pixels();
        if let Mode::Grid(size) = mode {
            grid::want(cx.app, size, cell, shown.clone());
            grid::draw_folders(cx.app, &mut cx.ui, size, cell, shown);
        }
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let mode = cx.app.mode(canvas.width());
        let flow = Flow::new(mode, canvas.width(), cx.app.step());
        let listing = cx.app.listing();
        let view = flow.scroll(listing.offset, listing.len(), canvas.height());
        let said = listing.shown.as_ref().and_then(|shown| match &shown.state {
            State::Failed(error) => Some(format!("This folder cannot be read: {error}")),
            State::Gone => Some("This folder is gone".to_owned()),
            State::Ready if shown.is_empty() && shown.filtered > 0 => {
                Some("Nothing here has that name".to_owned())
            }
            State::Ready if shown.is_empty() => Some("Empty folder".to_owned()),
            _ => None,
        });
        if let Some(said) = said {
            canvas.text_centered(canvas.height() / 2, &said, ink(theme.dim, theme.panel_bg));
        }
        let height = (canvas.height() - flow.head).max(0);
        canvas.scrolls(Rect::new(0, flow.head, canvas.width() - 1, height), view.offset);
        let shown = flow.shown(view.offset, listing.len(), canvas.height());
        let hover = self.hover.filter(|_| cx.hovered());
        match mode {
            Mode::Details => details::paint(cx, canvas, shown, hover),
            Mode::Grid(size) => grid::paint(cx, canvas, size, &flow, shown, hover),
        }
        vscroll::draw(
            canvas,
            canvas.width() - 1,
            Track { top: flow.head, height },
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
        let mode = cx.app.mode(rect.w);
        let flow = Flow::new(mode, rect.w, cx.app.step());
        let listing = cx.app.listing();
        let view = flow.scroll(listing.offset, listing.len(), rect.h);
        let track = Track { top: rect.y + flow.head, height: rect.h - flow.head };
        let point = Point { y: event.y, pixel: (event.py >= 0).then_some(event.py) };
        // a row of tiles is as far as several rows of a list
        let wheel = if mode == Mode::Details { 3 } else { 1 };
        match event.kind {
            MouseKind::WheelUp => Pane::scroll_to(cx.app, &flow, rect.h, view.offset - wheel),
            MouseKind::WheelDown => Pane::scroll_to(cx.app, &flow, rect.h, view.offset + wheel),
            MouseKind::Release => return self.grab.take().is_some(),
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
            MouseKind::Press if y < flow.head => match event.button {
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
