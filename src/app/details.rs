//! The folder as rows under sortable column heads.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::render::Style;
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::vscroll::{self, Grab, Point, Scroll, Track};

use super::Files;
use super::format;
use super::kind::Kind;
use super::model::Take;
use super::paint::ink;
use crate::read::{Entry, Sort, State};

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

impl Details {
    fn head(&self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>, columns: &Columns) {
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
        let theme = canvas.theme();
        let colors = canvas.row_colors(lit, theme.text);
        let area = Rect::new(0, top, canvas.width() - 1, rows);
        let marked = PartState { current: lit, ..state };
        canvas.part(Part::Row(colors.bg), area, marked);
        canvas.fill_rect(area, colors.bg);
    }

    /// `lit`: the row lies on the selection's band. `cursor`: it is the one keys act on.
    fn row(
        &self,
        canvas: &mut Canvas<'_>,
        y: i32,
        entry: &Entry<'_>,
        (lit, cursor, hover, cut): (bool, bool, bool, bool),
        c: &Columns,
    ) {
        let theme = canvas.theme();
        let colors = canvas.row_colors(lit, theme.text);
        let ground = match lit || cursor || hover {
            true => colors.bg,
            false => theme.panel_bg,
        };
        let text = if cut { theme.dim } else { colors.fg };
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

    fn scroll(app: &Files, height: i32) -> Scroll {
        let listing = app.listing();
        let total = i32::try_from(listing.len()).unwrap_or(i32::MAX);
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
        (y >= HEAD && at < listing.len()).then_some(at)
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
        let tab = &cx.app.tabs[cx.app.current];
        let first = usize::try_from(tab.listing.offset).unwrap_or(0);
        let visible = usize::try_from(view.visible).unwrap_or(0);
        tab.folder.in_view(first..first + visible);
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        self.width = canvas.width();
        canvas.fill(theme.panel_bg);
        let columns = columns(canvas.width());
        self.head(cx, canvas, &columns);
        let listing = cx.app.listing();
        let view = Details::scroll(cx.app, canvas.height());
        let said = match &listing.shown {
            Some(shown) => match &shown.state {
                State::Failed(error) => Some(format!("This folder cannot be read: {error}")),
                State::Gone => Some("This folder is gone".to_owned()),
                State::Ready if shown.is_empty() && shown.filtered > 0 => {
                    Some("Nothing here has that name".to_owned())
                }
                State::Ready if shown.is_empty() => Some("This folder is empty".to_owned()),
                _ => None,
            },
            None => None,
        };
        if let Some(said) = said {
            let style = ink(theme.dim, theme.panel_bg);
            canvas.text_centered(canvas.height() / 2, &said, style);
        }
        canvas.scrolls(Rect::new(0, HEAD, canvas.width() - 1, view.visible), view.offset);
        let first = usize::try_from(view.offset).unwrap_or(0);
        let end = listing.len().min(first + usize::try_from(view.visible).unwrap_or(0));
        let picked = |at: usize| listing.entry(at).is_some_and(|e| listing.is_picked(e.id));
        // beside picked rows the cursor must not pass for one of them
        let alone = listing.picked_count() == 0;
        let lit = |at: usize| picked(at) || at == listing.cursor && alone;
        let hovered = self.hover.filter(|_| cx.hovered()).map(|y| first as i32 + y - HEAD);
        let mut at = first;
        while at < end {
            let y = HEAD + (at - first) as i32;
            if lit(at) {
                let rows = (at..end).take_while(|&next| lit(next)).count();
                let state = PartState { focus: true, ..PartState::default() };
                Details::band(canvas, y, rows as i32, true, state);
                at += rows;
                continue;
            }
            if at == listing.cursor || hovered == Some(at as i32) {
                let state = PartState { hover: true, focus: true, ..PartState::default() };
                Details::band(canvas, y, 1, false, state);
            }
            at += 1;
        }
        for at in first..end {
            let Some(entry) = listing.entry(at) else { continue };
            let cut = listing.shown.as_ref().is_some_and(|s| cx.app.is_cut(&s.path_of(&entry)));
            let state = (lit(at), at == listing.cursor, hovered == Some(at as i32), cut);
            self.row(canvas, HEAD + (at - first) as i32, &entry, state, &columns);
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
                cx.app.sort_by(column);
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
                            Some(at)
                                if listing.entry(at).is_some_and(|e| listing.is_picked(e.id)) =>
                            {
                                listing.point(at);
                            }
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
