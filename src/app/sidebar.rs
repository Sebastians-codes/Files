//! Places, drives and network folders, down the left.

use std::path::PathBuf;

use qxtui::Color;
use qxtui::Rect;
use qxtui::core::MenuItem;
use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::{Cx, Drag, DropEffect, Flags, Offer, View, Widget};
use qxtui::render::{Style, width};
use qxtui::terminal::{MouseEvent, MouseKind};

use super::carry;
use super::paint::{ink, row_colors, target_colors};
use super::places::Act;
use super::{Files, Msg, format};
use crate::desktop::drives::{DriveKind, Usage, Volume};

/// What a place is, and so what can be done with it.
#[derive(Clone, Debug)]
pub enum Role {
    Folder,
    Trash,
    Recent,
    /// A bookmark, by its address.
    Mark(String),
    Drive(Box<Volume>),
    /// A network folder.
    Share,
    /// The way to another network folder.
    Connect,
}

#[derive(Clone)]
pub enum Item {
    Head(&'static str),
    Place {
        name: String,
        path: PathBuf,
        sign: Sign,
        /// Shown where the cell is too small for the sign.
        letter: &'static str,
        tint: Color,
        /// How full the drive is, of 100, and the bytes that are free.
        full: Option<(u8, u64)>,
        role: Role,
    },
    Gap,
}

#[derive(Default)]
pub struct Sidebar {
    hover: Option<usize>,
    /// The first row in view, where there are more than the window holds.
    top: i32,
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
        self.top = self.top.min((rows(&cx.app.places) - canvas.height()).max(0));
        let mut y = -self.top;
        for (at, item) in cx.app.places.iter().enumerate() {
            match item {
                Item::Gap => {}
                Item::Head(title) => {
                    canvas.text(1, y, title, ink(theme.dim, theme.panel_bg));
                }
                Item::Place { name, path, sign, letter, tint, full, role } => {
                    let current =
                        *path == cx.app.seen_in_use().path && !matches!(role, Role::Connect);
                    // a drive that is not mounted has nothing to show yet
                    let away = matches!(role, Role::Drive(v) if v.mounted.is_none());
                    let into = self.over == Some(at);
                    let hover = into || cx.hovered() && self.hover == Some(at);
                    let (fg, lit) = match into {
                        true => target_colors(theme),
                        false => row_colors(canvas, current),
                    };
                    let bg = if current || hover { lit } else { theme.panel_bg };
                    let band = Rect::new(0, y, width, 1);
                    if current || hover {
                        let state =
                            PartState { current, hover, focus: true, ..PartState::default() };
                        canvas.part(Part::Row(bg), band, state);
                        canvas.fill_rect(band, bg);
                    }
                    let fg = if away && !current { theme.dim } else { fg };
                    let tint = match () {
                        () if current => fg,
                        () if away => theme.faint,
                        () => *tint,
                    };
                    let mark = Part::Mark { sign: *sign, ink: tint, ground: bg };
                    canvas.part(mark, Rect::new(2, y, 2, 1), PartState::default());
                    canvas.text(2, y, letter, ink(tint, bg));
                    let free = full.map(|(_, free)| format!("{} free", format::size(free)));
                    let free = free.unwrap_or_default();
                    // only where it leaves the name its room
                    let said = width::of_text(&free);
                    let fits = said > 0 && 5 + width::of_text(name) + 2 + said < width;
                    let room = if fits { width - 8 - said } else { width - 6 };
                    let wrote = canvas.text_fit(5, y, room, name, ink(fg, bg));
                    if into {
                        canvas.style(5, y, wrote, Style::BOLD);
                    }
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
        let step = match event.kind {
            MouseKind::WheelUp => -3,
            MouseKind::WheelDown => 3,
            MouseKind::Motion => 0,
            _ => return false,
        };
        let rect = cx.ui.rect();
        let most = (rows(&cx.app.places) - rect.h).max(0);
        let top = (self.top + step).clamp(0, most);
        let scrolled = std::mem::replace(&mut self.top, top) != top;
        if scrolled {
            cx.ui.repaint();
        }
        let at = item_at(&cx.app.places, event.y - rect.y + self.top);
        std::mem::replace(&mut self.hover, at) != at || step != 0
    }

    fn menu(&self, cx: &View<'_, Files>, at: qxtui::Point) -> Vec<MenuItem<Msg>> {
        match item_at(&cx.app.places, at.y + self.top).map(|at| &cx.app.places[at]) {
            Some(Item::Place { path, role, .. }) => cx.app.place_menu(path, role),
            _ => Vec::new(),
        }
    }

    fn click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let Some((at, row)) = row_at(&cx.app.places, at.y + self.top) else { return };
        if let Item::Place { path, role, .. } = &cx.app.places[at] {
            let path = path.clone();
            match role {
                Role::Connect => cx.app.side(&mut cx.ui, Act::AskAddress),
                Role::Drive(volume) if volume.mounted.is_none() => {
                    let device = volume.device.clone();
                    cx.app.mount(&mut cx.ui, device);
                }
                // the second row is how full a drive is, and leads to what fills it
                _ if row == 1 => cx.app.show_usage(&mut cx.ui, path),
                _ => cx.app.open(&mut cx.ui, path),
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
        let over = item_at(&cx.app.places, at.y + self.top);
        // the list of recent files takes none, and is one to say so
        let over = over.and_then(|at| match &cx.app.places[at] {
            Item::Place { path, role: Role::Recent, .. } => Some((at, path.clone())),
            item @ Item::Place { path, .. } if holds(item) => Some((at, path.clone())),
            _ => None,
        });
        let effect =
            over.as_ref().map_or(DropEffect::None, |(_, path)| cx.app.drop_answer(drag, path));
        let over = over.filter(|_| effect != DropEffect::None);
        drag.makes_way |= over.is_some();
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
        _effect: DropEffect,
    ) {
        if drag.offer().is_some_and(Offer::is_pasted) {
            let into = cx.app.tab().folder.path().to_owned();
            return cx.app.take_drop(&mut cx.ui, drag, into);
        }
        let Some(at) = item_at(&cx.app.places, at.y + self.top) else { return };
        if let Item::Place { path, .. } = &cx.app.places[at]
            && holds(&cx.app.places[at])
        {
            let path = path.clone();
            cx.app.take_drop(&mut cx.ui, drag, path);
        }
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}

impl Files {
    /// Makes the sidebar of what is known now.
    pub(super) fn arrange_places(&mut self) {
        let theme = qxtui::core::theme::Theme::default();
        let mut items = self.own.clone();
        let mut section = |title, found: Vec<Item>| {
            if !found.is_empty() {
                items.extend([Item::Gap, Item::Head(title)]);
                items.extend(found);
            }
        };
        let place = |name, path, (sign, letter): (Sign, &'static str), role| {
            let (tint, full) = (theme.dim, None);
            Item::Place { name, path, sign, letter, tint, full, role }
        };
        let marks = self.marks.iter().filter_map(|mark| {
            let path = mark.path()?;
            let own = || path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let name = mark.label.clone().unwrap_or_else(own);
            Some(place(name, path, (Sign::Folder, "■"), Role::Mark(mark.uri.clone())))
        });
        section("BOOKMARKS", marks.collect());
        section("DEVICES", self.drives.iter().filter_map(device).collect());
        let shares = self.shares.iter().map(|share| {
            let look = (Sign::Server, "⇄");
            place(share.name.clone(), share.path.clone(), look, Role::Share)
        });
        let connect = "Connect to server…".to_owned();
        let connect = place(connect, PathBuf::new(), (Sign::Plus, "+"), Role::Connect);
        section("NETWORK", shares.chain([connect]).collect());
        self.places = items;
    }
}

fn device((volume, usage): &(Volume, Option<Usage>)) -> Option<Item> {
    let mounted = volume.mounted.as_deref();
    // where the system starts from is nobody's device to browse
    if mounted.is_some_and(|at| at.starts_with("/boot") || at.starts_with("/efi")) {
        return None;
    }
    let full = usage.filter(|u| u.total > 0).map(|u| {
        let used = u.total.saturating_sub(u.available);
        ((used.saturating_mul(100) / u.total) as u8, u.available)
    });
    let root = mounted.is_some_and(|at| at.as_os_str() == "/");
    let name = if root { "System".to_owned() } else { volume.name.clone() };
    let (sign, letter) = match volume.kind {
        DriveKind::Internal => (Sign::Drive, "▤"),
        DriveKind::Removable => (Sign::Usb, "↑"),
        DriveKind::Optical => (Sign::Drive, "↑"),
    };
    let path = mounted.unwrap_or(&volume.device).to_path_buf();
    let tint = qxtui::core::theme::Theme::default().dim;
    let role = Role::Drive(Box::new(volume.clone()));
    Some(Item::Place { name, path, sign, letter, tint, full, role })
}

fn rows(items: &[Item]) -> i32 {
    items.iter().map(height).sum()
}

/// A drive takes two rows, its name and how full it is.
fn height(item: &Item) -> i32 {
    match item {
        Item::Place { full: Some(_), .. } => 2,
        _ => 1,
    }
}

/// Whether a place is a folder that files can be put into.
fn holds(item: &Item) -> bool {
    match item {
        Item::Place { role: Role::Recent | Role::Connect, .. } => false,
        Item::Place { role: Role::Drive(volume), .. } => volume.mounted.is_some(),
        Item::Place { .. } => true,
        Item::Head(_) | Item::Gap => false,
    }
}

/// The place on row `y`.
fn item_at(items: &[Item], y: i32) -> Option<usize> {
    row_at(items, y).map(|(at, _)| at)
}

/// The place on row `y`, and which of its rows that is.
fn row_at(items: &[Item], y: i32) -> Option<(usize, i32)> {
    let mut row = 0;
    for (at, item) in items.iter().enumerate() {
        let rows = height(item);
        if y >= row && y < row + rows {
            return matches!(item, Item::Place { .. }).then_some((at, y - row));
        }
        row += rows;
    }
    None
}
