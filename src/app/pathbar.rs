//! Back, forward and up, and the path as parts to click.

use std::path::{Path, PathBuf};

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::core::{Cx, Flags, Styled, View, Widget};
use qxtui::render::{Style, width};
use qxtui::terminal::{MouseEvent, MouseKind};

use super::Files;
use super::paint::ink;
use crate::read::Within;

#[derive(Clone, PartialEq, Eq)]
enum Act {
    Back,
    Forward,
    Up,
    Go(PathBuf),
    Grid,
    Size(isize),
    Search,
    Two,
}

#[derive(Default)]
pub struct PathBar {
    /// The side it stands over; `None` for the one across the window.
    side: Option<bool>,
    /// What was painted where: from a column, so many cells.
    spots: Vec<(i32, i32, Act)>,
    hover: Option<i32>,
    calm: bool,
}

/// The path's parts from the root, the home folder standing for all above it.
fn parts(path: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    let mut parts = Vec::new();
    for above in path.ancestors() {
        if above == home {
            parts.push(("Home".to_owned(), above.to_owned()));
            break;
        }
        let name = match above.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => "/".to_owned(),
        };
        parts.push((name, above.to_owned()));
    }
    parts.reverse();
    parts
}

impl Styled for PathBar {}

impl PathBar {
    pub fn of(right: bool) -> PathBar {
        PathBar { side: Some(right), ..PathBar::default() }
    }

    fn spot(&self, x: i32) -> Option<&(i32, i32, Act)> {
        self.spots.iter().find(|(from, cells, _)| x >= *from && x < from + cells)
    }

    fn chip(&mut self, canvas: &mut Canvas<'_>, x: i32, said: &str, act: Act, on: bool) -> i32 {
        let theme = canvas.theme();
        let cells = width::of_text(said) + 2;
        let hover = on && self.hover.is_some_and(|at| at >= x && at < x + cells);
        let ground = if hover { theme.faint } else { theme.panel_bg };
        if hover {
            let area = Rect::new(x, 0, cells, 1);
            let state = PartState { hover, ..PartState::default() };
            canvas.part(Part::Control(ground), area, state);
            canvas.fill_rect(area, ground);
        }
        let tint = match () {
            () if !on => theme.faint,
            () if self.calm => theme.dim,
            () => theme.text,
        };
        canvas.text(x + 1, 0, said, ink(tint, ground));
        if on {
            self.spots.push((x, cells, act));
        }
        x + cells
    }
}

impl Widget<Files> for PathBar {
    type Event = ();

    fn flags(&self) -> Flags {
        Flags { clickable: true, as_painted: true, ..Flags::default() }
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        canvas.fill(theme.panel_bg);
        self.spots.clear();
        if !cx.hovered() {
            self.hover = None;
        }
        if let Some(right) = self.side {
            cx.app.look_at_side(right);
        }
        self.calm = cx.app.aside.get();
        let tab = cx.app.tab();
        let parts = parts(tab.folder.path(), cx.app.home());
        let cells = |part: &(String, PathBuf)| width::of_text(&part.0) + 4;
        let grid = tab.usage.is_none() && cx.app.is_grid();
        // where the buttons at the right begin
        let buttons = canvas.width() - if grid { 19 } else { 12 };
        let mut x = 1;
        // a narrow bar gives up the two that have keys before the folder's own name
        if 19 + parts.last().map_or(0, cells) <= buttons {
            x = self.chip(canvas, x, "‹", Act::Back, !tab.back.is_empty());
            x = self.chip(canvas, x, "›", Act::Forward, !tab.forward.is_empty());
        }
        x = self.chip(canvas, x, "↑", Act::Up, tab.folder.path().parent().is_some());
        x += 2;
        // how the folder shows, at the right
        let usage = tab.usage.is_some();
        let mut right = canvas.width() - 4;
        // from disk use the one way that is not there already is back to the folder
        self.chip(canvas, right, if grid || usage { "≡" } else { "▦" }, Act::Grid, true);
        right -= 4;
        self.chip(canvas, right, "⌕", Act::Search, true);
        right -= 4;
        self.chip(canvas, right, "◫", Act::Two, true);
        if grid {
            right -= 7;
            let next = self.chip(canvas, right, "−", Act::Size(-1), true);
            self.chip(canvas, next, "+", Act::Size(1), true);
        }
        // the folder itself matters most: drop from the front until the rest fits
        let mut first = 0;
        while first + 1 < parts.len() && x + parts[first..].iter().map(cells).sum::<i32>() > right {
            first += 1;
        }
        let dim = ink(theme.dim, theme.panel_bg);
        if first > 0 {
            x = canvas.text(x, 0, "… › ", dim) + x;
        }
        for (at, (mut name, path)) in parts.into_iter().enumerate().skip(first) {
            if at > first {
                canvas.text(x, 0, "›", dim);
                x += 1;
            }
            // a name longer than all the room is cut, not drawn over the buttons
            if x + width::of_text(&name) + 2 > buttons {
                while !name.is_empty() && x + width::of_text(&name) + 3 > buttons {
                    name.pop();
                }
                name.push('…');
            }
            x = self.chip(canvas, x, &name, Act::Go(path), true);
        }
        // the folder of the half in use stands out from the other's
        if let Some(&(from, cells, _)) = self.spots.last()
            && self.side.is_some()
            && !self.calm
        {
            canvas.style(from + 1, 0, cells - 2, Style::BOLD | Style::UNDERLINE);
        }
        cx.app.aside.set(false);
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        if event.kind != MouseKind::Motion {
            return false;
        }
        let x = event.x - cx.ui.rect().x;
        let before = self.hover.replace(x).and_then(|at| self.spot(at).map(|spot| spot.0));
        before != self.spot(x).map(|spot| spot.0)
    }

    fn click(&mut self, cx: &mut Cx<'_, Files, ()>, at: qxtui::Point) {
        let Some((_, _, act)) = self.spot(at.x) else { return };
        match act.clone() {
            Act::Back => cx.app.back(&mut cx.ui),
            Act::Forward => cx.app.forward(&mut cx.ui),
            Act::Up => cx.app.up(&mut cx.ui),
            Act::Go(path) => cx.app.open(&mut cx.ui, path),
            Act::Grid if cx.app.tab().usage.is_some() => cx.app.leave_usage(&mut cx.ui),
            Act::Grid => cx.app.toggle_grid(),
            Act::Size(by) => cx.app.resize_grid(by),
            Act::Search => cx.app.open_find(&mut cx.ui, Within::Names),
            Act::Two => cx.app.toggle_two(&mut cx.ui),
        }
        cx.app.changed(&mut cx.ui);
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}
