//! The folder as tiles with small pictures.

use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::render::{Style, width};
use qxtui::terminal::pictures::Colors;
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Scroll, Track};
use qxtui::{Rect, Size};

use super::kind::Kind;
use super::paint::{ink, row_colors};
use super::{Files, rows};
use crate::read::{Entry, State};

/// A tile: its picture above, its name under it, a blank row and a blank column.
const WIDE: i32 = 16;
const HIGH: i32 = 7;
const ART: Size = Size::new(13, 5);

#[derive(Default)]
pub struct Grid {
    hover: Option<usize>,
    grab: Option<Grab>,
    width: i32,
}

/// Tiles beside each other in a grid this wide, the scrollbar's column left out.
fn across(width: i32) -> i32 {
    ((width - 2) / WIDE).max(1)
}

impl Grid {
    fn scroll(app: &Files, size: Size) -> Scroll {
        let listing = app.listing();
        let total = listing.len().div_ceil(across(size.w) as usize);
        let total = i32::try_from(total).unwrap_or(i32::MAX);
        Scroll { offset: listing.offset, visible: (size.h / HIGH).max(1), total }
    }

    fn scroll_to(app: &mut Files, size: Size, offset: i32) {
        let view = Grid::scroll(app, size);
        app.listing_mut().offset = offset.min(view.total - view.visible).max(0);
    }

    /// The entry whose tile holds the widget's cell (x, y).
    fn index(app: &Files, width: i32, x: i32, y: i32) -> Option<usize> {
        let (column, row) = ((x - 1) / WIDE, app.listing().offset + y / HIGH);
        if x < 1 || y < 0 || column >= across(width) || y % HIGH == HIGH - 1 {
            return None;
        }
        let at = usize::try_from(row * across(width) + column).ok()?;
        (at < app.listing().len()).then_some(at)
    }

    /// The entries whose tiles show, a row cut off at the bottom among them.
    fn shown(app: &Files, size: Size) -> std::ops::Range<usize> {
        let per = across(size.w) as usize;
        let first = usize::try_from(app.listing().offset).unwrap_or(0) * per;
        let rows = usize::try_from((size.h + HIGH - 1) / HIGH).unwrap_or(0);
        first..app.listing().len().min(first + rows * per)
    }

    fn art(&self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>, area: Rect, entry: &Entry<'_>) {
        let theme = canvas.theme();
        let kind = Kind::of(entry.kind, entry.name);
        let shown = cx.app.listing().shown.as_ref();
        let path = shown.map(|shown| shown.path_of(entry));
        let graphics = cx.graphics();
        let made = path.and_then(|path| cx.app.pictures.of(&path));
        if let Some((picture, size)) = made
            && graphics.colors != Colors::None
        {
            let cells = fitted(*size, graphics.cell);
            let x = area.x + (area.w - cells.w) / 2;
            let y = area.y + (area.h - cells.h) / 2;
            let at = Rect::new(x, y, cells.w, cells.h);
            canvas.picture(at, picture.id(), canvas.bounds(), theme.panel_bg);
            return;
        }
        card(canvas, area, kind, entry);
    }
}

/// What stands where there is no picture: a folder's shape, or a page that says what it is.
fn card(canvas: &mut Canvas<'_>, area: Rect, kind: Kind, entry: &Entry<'_>) {
    let theme = canvas.theme();
    let tint = kind.colour(theme);
    let fill = |canvas: &mut Canvas<'_>, part: Rect, colour| {
        canvas.part(Part::Control(colour), part, PartState::default());
        canvas.fill_rect(part, colour);
    };
    let x = area.x + (area.w - 9) / 2;
    if kind == Kind::Folder {
        fill(canvas, Rect::new(x, area.y + 1, 4, 1), tint);
        fill(canvas, Rect::new(x, area.y + 2, 9, 3), tint);
        return;
    }
    fill(canvas, Rect::new(x + 1, area.y, 7, 5), theme.faint);
    let ending = entry.extension();
    let said = match ending.len() {
        1..=4 => String::from_utf8_lossy(ending).to_uppercase(),
        _ => kind.letter().to_owned(),
    };
    let left = x + 1 + (7 - width::of_text(&said)) / 2;
    let style = ink(tint, theme.faint);
    canvas.text(left, area.y + 2, &said, style);
    canvas.style(left, area.y + 2, width::of_text(&said), Style::BOLD);
}

/// The cells a picture of `size` pixels takes in a tile, no larger than it is.
fn fitted(size: Size, cell: Size) -> Size {
    let cell = if cell.w > 0 && cell.h > 0 { cell } else { Size::new(8, 16) };
    let (width, height) = (f64::from(size.w.max(1)), f64::from(size.h.max(1)));
    let scale = (f64::from(ART.w * cell.w) / width).min(f64::from(ART.h * cell.h) / height);
    let scale = scale.min(1.0);
    let cells = |pixels: f64, cell: i32, most: i32| {
        ((pixels * scale / f64::from(cell)).round() as i32).clamp(1, most)
    };
    Size::new(cells(width, cell.w, ART.w), cells(height, cell.h, ART.h))
}

impl Widget<Files> for Grid {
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
        let size = Size::new(rect.w, rect.h);
        // not laid out yet: scrolling to the cursor now would go by a room that isn't there
        if size.w < 1 || size.h < 1 {
            return;
        }
        cx.app.across = across(size.w) as isize;
        let view = Grid::scroll(cx.app, size);
        let per = across(size.w) as usize;
        let listing = cx.app.listing_mut();
        let mut offset = view.offset;
        if std::mem::take(&mut listing.reveal) {
            let row = i32::try_from(listing.cursor / per).unwrap_or(i32::MAX);
            offset = offset.min(row).max(row - view.visible + 1);
        }
        Grid::scroll_to(cx.app, size, offset);
        let shown = Grid::shown(cx.app, size);
        cx.app.tabs[cx.app.current].folder.in_view(shown.clone());
        let listing = cx.app.listing();
        let wanted = shown.filter_map(|at| {
            let entry = listing.entry(at)?;
            let pictured =
                matches!(Kind::of(entry.kind, entry.name), Kind::Picture | Kind::Video | Kind::Pdf);
            let time = entry.facts.map(|facts| facts.modified)?;
            let path = listing.shown.as_ref()?.path_of(&entry);
            pictured.then_some((path, time.into()))
        });
        let wanted = wanted.collect();
        cx.app.pictures.want(wanted);
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let listing = cx.app.listing();
        let size = Size::new(canvas.width(), canvas.height());
        let view = Grid::scroll(cx.app, size);
        if let Some(shown) = &listing.shown
            && shown.is_empty()
            && !matches!(shown.state, State::Reading)
        {
            let dim = ink(theme.dim, theme.panel_bg);
            canvas.text_centered(canvas.height() / 2, "Nothing to show", dim);
        }
        let per = across(size.w);
        let first = Grid::shown(cx.app, size).start;
        let alone = listing.picked_count() == 0;
        for at in Grid::shown(cx.app, size) {
            let Some(entry) = listing.entry(at) else { continue };
            let n = (at - first) as i32;
            let (x, y) = (1 + n % per * WIDE, n / per * HIGH);
            let cursor = at == listing.cursor;
            let lit = listing.is_picked(entry.id) || cursor && alone;
            let hovered = cx.hovered() && self.hover == Some(at);
            let (fg, bg) = row_colors(canvas, lit);
            if lit || cursor || hovered {
                let area = Rect::new(x, y, WIDE - 1, HIGH - 1);
                let state =
                    PartState { focus: true, current: lit, hover: !lit, ..PartState::default() };
                canvas.part(Part::Row(bg), area, state);
                canvas.fill_rect(area, bg);
            }
            self.art(cx, canvas, Rect::new(x + 1, y, ART.w, ART.h), &entry);
            let ground = if lit || cursor || hovered { bg } else { theme.panel_bg };
            let cut = listing.shown.as_ref().is_some_and(|s| cx.app.is_cut(&s.path_of(&entry)));
            let text = if cut { theme.dim } else { fg };
            let name = entry.name.to_string_lossy();
            let room = WIDE - 3;
            let wide = width::of_text(&name).min(room);
            let left = x + 1 + (room - wide) / 2;
            canvas.text_fit(left, y + ART.h, room, &name, ink(text, ground));
            if cursor {
                canvas.style(left, y + ART.h, wide, Style::BOLD);
            }
        }
        vscroll::draw(
            canvas,
            canvas.width() - 1,
            Track { top: 0, height: canvas.height() },
            view,
            theme.dim,
            theme.faint,
            theme.scrollbar,
            PartState::default(),
        );
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        let rect = cx.ui.rect();
        let size = Size::new(rect.w, rect.h);
        let (x, y) = (event.x - rect.x, event.y - rect.y);
        let view = Grid::scroll(cx.app, size);
        let track = Track { top: rect.y, height: rect.h };
        let point = Point { y: event.y, pixel: (event.py >= 0).then_some(event.py) };
        match event.kind {
            MouseKind::WheelUp => Grid::scroll_to(cx.app, size, view.offset - 1),
            MouseKind::WheelDown => Grid::scroll_to(cx.app, size, view.offset + 1),
            MouseKind::Release => return self.grab.take().is_some(),
            MouseKind::Motion => match self.grab {
                Some(grab) => {
                    let cell = cx.ui.cell_pixels().h;
                    let offset = track.drag(point, cell, grab, view);
                    Grid::scroll_to(cx.app, size, offset);
                }
                None => {
                    let at = Grid::index(cx.app, rect.w, x, y);
                    return std::mem::replace(&mut self.hover, at) != at;
                }
            },
            MouseKind::Press if x == rect.w - 1 && view.total > view.visible => {
                let cell = cx.ui.cell_pixels().h;
                self.grab = Some(track.grab(point, cell, view));
            }
            MouseKind::Press => {
                let at = Grid::index(cx.app, rect.w, x, y);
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
        if Grid::index(cx.app, self.width, at.x, at.y).is_some() {
            cx.app.enter(&mut cx.ui);
        }
    }

    fn click_element(&self, cx: &View<'_, Files>, at: qxtui::Point) -> u64 {
        Grid::index(cx.app, self.width, at.x, at.y).map_or(u64::MAX, |at| at as u64)
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}
