//! The folder as rows under sortable column heads.

use std::time::SystemTime;

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::theme::ThemeRole;
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::render::Style;
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Scroll, Track};

use super::Files;
use super::format;
use super::model::{Column, Row, Take};
use super::paint::ink;

/// The row of the column heads and the rule under them.
const HEAD: i32 = 2;
const WHEEL: i32 = 3;

#[derive(Default)]
pub struct Details {
    hover: Option<i32>,
    /// The scrollbar's thumb is held.
    grab: Option<Grab>,
    width: i32,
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
    let size = fit(SIZE, 40);
    Columns { size, modified, kind, name_end: end }
}

impl Columns {
    fn at(&self, x: i32) -> Column {
        let starts = |column: Option<i32>| column.is_some_and(|start| x >= start - 1);
        if starts(self.kind) {
            Column::Kind
        } else if starts(self.modified) {
            Column::Modified
        } else if starts(self.size) {
            Column::Size
        } else {
            Column::Name
        }
    }
}

fn icon(row: &Row) -> (Sign, char, ThemeRole) {
    match row.dir {
        true => (Sign::Folder, '▸', ThemeRole::Accent),
        false => (Sign::File, '·', ThemeRole::Dim),
    }
}

impl Details {
    fn head(&self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>, columns: &Columns) {
        let listing = cx.app.listing();
        let theme = canvas.theme();
        let heads = [
            (Some(3), Column::Name, "Name"),
            (columns.size, Column::Size, "Size"),
            (columns.modified, Column::Modified, "Modified"),
            (columns.kind, Column::Kind, "Kind"),
        ];
        for (x, column, title) in heads {
            let Some(x) = x else { continue };
            let sorted = listing.column == column;
            let style = ink(if sorted { theme.text } else { theme.dim }, theme.panel_bg);
            let arrow = match (sorted, listing.reversed) {
                (false, _) => "",
                (true, false) => " ▴",
                (true, true) => " ▾",
            };
            let said = format!("{title}{arrow}");
            // the sizes stand at the right of their column, and so does its head
            let x = match column {
                Column::Size => x + SIZE - said.chars().count() as i32,
                _ => x,
            };
            canvas.text(x, 0, &said, style);
        }
        canvas.hline(1, 1, canvas.width() - 2, theme.border, '─');
    }

    /// `alone`: nothing is picked, so the cursor's row is what an action takes.
    fn row(
        &self,
        canvas: &mut Canvas<'_>,
        y: i32,
        row: &Row,
        state: PartState,
        alone: bool,
        c: &Columns,
    ) {
        let theme = canvas.theme();
        let width = canvas.width() - 1;
        // beside picked rows the cursor must not pass for one of them
        let lit = row.picked || state.current && alone;
        let colors = canvas.row_colors(lit, theme.text);
        let band = Rect::new(0, y, width, 1);
        if lit || state.hover || state.current {
            let marked = PartState { current: lit, hover: state.hover || state.current, ..state };
            canvas.part(Part::Row(colors.bg), band, marked);
            canvas.fill_rect(band, colors.bg);
        }
        let strong = ink(colors.fg, colors.bg);
        let quiet = match lit {
            true => strong,
            false => ink(theme.dim, colors.bg),
        };
        let (sign, fallback, role) = icon(row);
        let tint = if lit { colors.fg } else { canvas.color(role) };
        let mark = Part::Mark { sign, ink: tint, ground: colors.bg };
        canvas.part(mark, Rect::new(2, y, 2, 1), PartState::default());
        canvas.text(2, y, fallback.encode_utf8(&mut [0; 4]), ink(tint, colors.bg));
        if row.picked && !canvas.has_shapes() {
            canvas.text(0, y, "▌", ink(theme.accent, colors.bg));
        }
        let name = row.name.to_string_lossy();
        canvas.text_fit(5, y, c.name_end - 5, &name, strong);
        if state.current && state.focus {
            let shown = qxtui::render::width::of_text(&name).min(c.name_end - 5);
            canvas.style(5, y, shown, Style::BOLD);
        }
        if let (Some(x), Some(size)) = (c.size, row.size) {
            let said = match (row.dir, size) {
                (false, size) => format::size(size),
                (true, 1) => "1 item".to_owned(),
                (true, items) => format!("{items} items"),
            };
            canvas.text(x + SIZE - said.chars().count() as i32, y, &said, quiet);
        }
        if let (Some(x), Some(time)) = (c.modified, row.modified) {
            canvas.text_fit(x, y, MODIFIED, &format::date(time, SystemTime::now()), quiet);
        }
        if let Some(x) = c.kind {
            canvas.text_fit(x, y, KIND, row.kind(), quiet);
        }
    }

    fn scroll(app: &Files, height: i32) -> Scroll {
        let listing = app.listing();
        let total = i32::try_from(listing.rows.len()).unwrap_or(i32::MAX);
        Scroll { offset: listing.offset, visible: (height - HEAD).max(0), total }
    }

    fn scroll_to(app: &mut Files, height: i32, offset: i32) {
        let view = Details::scroll(app, height);
        app.listing_mut().offset = offset.min(view.total - view.visible).max(0);
    }

    /// The row of the list on the widget's row `y`.
    fn index(app: &Files, y: i32) -> Option<usize> {
        let listing = app.listing();
        let at = usize::try_from(listing.offset + y - HEAD).ok()?;
        (y >= HEAD && at < listing.rows.len()).then_some(at)
    }
}

impl Widget<Files> for Details {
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
        let height = cx.ui.rect().h;
        let view = Details::scroll(cx.app, height);
        let listing = cx.app.listing_mut();
        let mut offset = view.offset;
        if std::mem::take(&mut listing.reveal) {
            let cursor = i32::try_from(listing.cursor).unwrap_or(i32::MAX);
            offset = offset.min(cursor).max(cursor - view.visible + 1);
        }
        Details::scroll_to(cx.app, height, offset);
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let columns = columns(canvas.width());
        self.head(cx, canvas, &columns);
        let listing = cx.app.listing();
        let view = Details::scroll(cx.app, canvas.height());
        if listing.rows.is_empty() {
            let style = ink(theme.dim, theme.panel_bg);
            canvas.text_centered(canvas.height() / 2, "This folder is empty", style);
        }
        let alone = listing.picked().next().is_none();
        canvas.scrolls(Rect::new(0, HEAD, canvas.width() - 1, view.visible), view.offset);
        let first = usize::try_from(view.offset).unwrap_or(0);
        let shown = usize::try_from(view.visible).unwrap_or(0);
        for (line, (at, row)) in listing.rows.iter().enumerate().skip(first).take(shown).enumerate()
        {
            let y = HEAD + line as i32;
            let state = PartState {
                current: at == listing.cursor,
                focus: true,
                hover: cx.hovered() && self.hover == Some(y),
                ..PartState::default()
            };
            self.row(canvas, y, row, state, alone, &columns);
        }
        vscroll::draw(
            canvas,
            canvas.width() - 1,
            Track { top: HEAD, height: view.visible },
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
        let view = Details::scroll(cx.app, rect.h);
        let track = Track { top: rect.y + HEAD, height: view.visible };
        let point = Point { y: event.y, pixel: (event.py >= 0).then_some(event.py) };
        match event.kind {
            MouseKind::WheelUp => Details::scroll_to(cx.app, rect.h, view.offset - WHEEL),
            MouseKind::WheelDown => Details::scroll_to(cx.app, rect.h, view.offset + WHEEL),
            MouseKind::Release => return self.grab.take().is_some(),
            MouseKind::Motion => match self.grab {
                Some(grab) => {
                    let cell = cx.ui.cell_pixels().h;
                    let offset = track.drag(point, cell, grab, view);
                    Details::scroll_to(cx.app, rect.h, offset);
                }
                None => return self.hover.replace(y) != Some(y),
            },
            MouseKind::Press if y < HEAD => {
                if event.button != 0 {
                    return false;
                }
                let column = columns(rect.w).at(x);
                cx.app.listing_mut().sort_by(column);
            }
            MouseKind::Press if x == rect.w - 1 && view.total > view.visible => {
                let cell = cx.ui.cell_pixels().h;
                self.grab = Some(track.grab(point, cell, view));
            }
            MouseKind::Press => {
                let at = Details::index(cx.app, y);
                match (event.button, at) {
                    (0, Some(at)) => {
                        let how = match () {
                            () if event.ctrl => Take::Toggle,
                            () if event.shift => Take::Range,
                            () => Take::One,
                        };
                        cx.app.listing_mut().take(at, how);
                    }
                    (0, None) => cx.app.listing_mut().clear(),
                    (2, at) => {
                        let listing = cx.app.listing_mut();
                        match at {
                            // a click on what is picked is about all of it
                            Some(at) if listing.rows[at].picked => listing.cursor = at,
                            Some(at) => listing.take(at, Take::One),
                            None => listing.clear(),
                        }
                        cx.app.menu(&mut cx.ui, qxtui::Point::new(event.x, event.y), at.is_some());
                    }
                    (8, _) => cx.app.back(&mut cx.ui),
                    (9, _) => cx.app.forward(&mut cx.ui),
                    _ => return false,
                }
            }
            _ => return false,
        }
        cx.app.changed(&mut cx.ui);
        true
    }

    fn double_click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        if at.x < self.width - 1 && Details::index(cx.app, at.y).is_some() {
            cx.app.enter(&mut cx.ui);
        }
    }

    fn click_element(&self, cx: &View<'_, Files>, at: qxtui::Point) -> u64 {
        Details::index(cx.app, at.y).map_or(u64::MAX, |row| row as u64)
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}
