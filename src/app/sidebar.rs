//! Places, drives and network folders, down the left.

use qxtui::Color;
use qxtui::Rect;
use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::{Cx, Drag, DropEffect, Flags, Offer, View, Widget};
use qxtui::render::width;
use qxtui::terminal::{MouseEvent, MouseKind};

use super::carry;
use super::paint::{ink, row_colors};
use super::{Files, format};
use crate::desktop::drives::{DriveKind, Usage, Volume};

pub enum Item {
    Head(&'static str),
    Place {
        name: String,
        path: std::path::PathBuf,
        sign: Sign,
        /// Shown where the cell is too small for the sign.
        letter: &'static str,
        tint: Color,
        /// How full the drive is, of 100, and the bytes that are free.
        full: Option<(u8, u64)>,
    },
    Gap,
}

#[derive(Default)]
pub struct Sidebar {
    hover: Option<usize>,
    /// The place that what is dragged over the window would go into.
    over: Option<usize>,
}

impl Widget<Files> for Sidebar {
    type Event = ();

    fn flags(&self) -> Flags {
        Flags { clickable: true, as_painted: true, ..Flags::default() }
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        canvas.fill(theme.panel_bg);
        let width = canvas.width();
        let mut y = 0;
        for (at, item) in cx.app.places.iter().enumerate() {
            match item {
                Item::Gap => {}
                Item::Head(title) => {
                    canvas.text(1, y, title, ink(theme.dim, theme.panel_bg));
                }
                Item::Place { name, path, sign, letter, tint, full } => {
                    let current = *path == cx.app.tab().folder.path();
                    let hover = self.over == Some(at) || cx.hovered() && self.hover == Some(at);
                    let (fg, lit) = row_colors(canvas, current);
                    let bg = if current || hover { lit } else { theme.panel_bg };
                    let band = Rect::new(0, y, width, 1);
                    if current || hover {
                        let state =
                            PartState { current, hover, focus: true, ..PartState::default() };
                        canvas.part(Part::Row(bg), band, state);
                        canvas.fill_rect(band, bg);
                    }
                    let tint = if current { fg } else { *tint };
                    let mark = Part::Mark { sign: *sign, ink: tint, ground: bg };
                    canvas.part(mark, Rect::new(2, y, 2, 1), PartState::default());
                    canvas.text(2, y, letter, ink(tint, bg));
                    let free = full.map(|(_, free)| format!("{} free", format::size(free)));
                    let free = free.unwrap_or_default();
                    // only where it leaves the name its room
                    let said = width::of_text(&free);
                    let fits = said > 0 && 5 + width::of_text(name) + 2 + said < width;
                    let room = if fits { width - 8 - said } else { width - 6 };
                    canvas.text_fit(5, y, room, name, ink(fg, bg));
                    if fits {
                        canvas.text(width - 1 - said, y, &free, ink(theme.dim, bg));
                    }
                    if let Some((full, _)) = *full {
                        y += 1;
                        let columns = (width - 7).max(0);
                        let mut filled = columns * 16 * i32::from(full.min(100)) / 100;
                        // a drive with room left must not look full
                        if full < 100 {
                            filled = filled.min((columns - 1).max(0) * 16);
                        }
                        let fill = if full >= 90 { theme.danger } else { theme.accent };
                        let meter = Part::Meter {
                            ground: theme.panel_bg,
                            empty: theme.faint,
                            fill,
                            filled,
                        };
                        canvas.part(meter, Rect::new(5, y, columns, 1), PartState::default());
                        for x in 0..columns {
                            let tint = if x * 16 < filled { fill } else { theme.faint };
                            // a half block, where no shape is drawn over it
                            let bar = if canvas.has_shapes() { "▁" } else { "▄" };
                            canvas.text(5 + x, y, bar, ink(tint, theme.panel_bg));
                        }
                    }
                }
            }
            y += 1;
        }
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        if event.kind != MouseKind::Motion {
            return false;
        }
        let at = item_at(&cx.app.places, event.y - cx.ui.rect().y);
        std::mem::replace(&mut self.hover, at) != at
    }

    fn click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let Some((at, row)) = row_at(&cx.app.places, at.y) else { return };
        if let Item::Place { path, .. } = &cx.app.places[at] {
            let path = path.clone();
            // the second row is how full a drive is, and leads to what fills it
            if row == 1 {
                cx.app.show_usage(&mut cx.ui, path);
            } else {
                cx.app.open(&mut cx.ui, path);
            }
            cx.app.changed(&mut cx.ui);
        }
    }

    fn drag_over(
        &mut self,
        cx: &mut Cx<'_, Files, ()>,
        drag: &mut Drag,
        at: qxtui::Point,
    ) -> DropEffect {
        // where a pasted path was let go nobody says: it is taken, and no place is meant
        if drag.offer().is_some_and(Offer::is_pasted) {
            let into = cx.app.tab().folder.path().to_owned();
            return cx.app.drop_effect(drag, &into);
        }
        let over = item_at(&cx.app.places, at.y).and_then(|at| match &cx.app.places[at] {
            Item::Place { path, .. } => Some((at, path.clone())),
            _ => None,
        });
        let effect =
            over.as_ref().map_or(DropEffect::None, |(_, path)| cx.app.drop_effect(drag, path));
        let over = over.filter(|_| effect != DropEffect::None);
        if let Some((_, into)) = &over {
            let spot = carry::Spot { into: into.clone(), opens: None };
            *cx.app.spot.borrow_mut() = Some(spot);
        }
        let over = over.map(|over| over.0);
        if std::mem::replace(&mut self.over, over) != over {
            cx.ui.repaint();
        }
        effect
    }

    fn drag_leave(&mut self, cx: &mut Cx<'_, Files, ()>, _drag: &Drag) {
        self.over = None;
        cx.ui.repaint();
    }

    fn dropped(
        &mut self,
        cx: &mut Cx<'_, Files, ()>,
        drag: &Drag,
        at: qxtui::Point,
        effect: DropEffect,
    ) {
        if drag.offer().is_some_and(Offer::is_pasted) {
            let into = cx.app.tab().folder.path().to_owned();
            return cx.app.take_drop(&mut cx.ui, drag, into, effect);
        }
        let Some(at) = item_at(&cx.app.places, at.y) else { return };
        if let Item::Place { path, .. } = &cx.app.places[at] {
            let path = path.clone();
            cx.app.take_drop(&mut cx.ui, drag, path, effect);
        }
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}

/// Puts the mounted file systems under the places, in place of what was there.
pub fn set_drives(items: &mut Vec<Item>, drives: Vec<(Volume, Option<Usage>)>) {
    if let Some(at) = items.iter().position(|item| matches!(item, Item::Gap)) {
        items.truncate(at);
    }
    let theme = qxtui::core::theme::Theme::default();
    let mounted = drives.into_iter().filter_map(|(volume, usage)| {
        let path = volume.mounted?;
        // where the system starts from is nobody's device to browse
        if path.starts_with("/boot") || path.starts_with("/efi") {
            return None;
        }
        let full = usage.filter(|u| u.total > 0).map(|u| {
            let used = u.total.saturating_sub(u.available);
            ((used.saturating_mul(100) / u.total) as u8, u.available)
        });
        let name = if path.as_os_str() == "/" { "System".to_owned() } else { volume.name };
        let (sign, letter) = match volume.kind {
            DriveKind::Internal => (Sign::Drive, "▤"),
            DriveKind::Removable => (Sign::Usb, "↑"),
            DriveKind::Optical => (Sign::Drive, "↑"),
        };
        Some(Item::Place { name, path, sign, letter, tint: theme.dim, full })
    });
    let mounted: Vec<Item> = mounted.collect();
    if !mounted.is_empty() {
        items.extend([Item::Gap, Item::Head("DEVICES")]);
        items.extend(mounted);
    }
}

/// The place on row `y`: a drive takes two, its name and how full it is.
fn item_at(items: &[Item], y: i32) -> Option<usize> {
    row_at(items, y).map(|(at, _)| at)
}

/// The place on row `y`, and which of its rows that is.
fn row_at(items: &[Item], y: i32) -> Option<(usize, i32)> {
    let mut row = 0;
    for (at, item) in items.iter().enumerate() {
        let rows = match item {
            Item::Place { full: Some(_), .. } => 2,
            _ => 1,
        };
        if y >= row && y < row + rows {
            return matches!(item, Item::Place { .. }).then_some((at, y - row));
        }
        row += rows;
    }
    None
}
