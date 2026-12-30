//! Places, drives and network folders, down the left.

use qxtui::Rect;
use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::{Cx, Flags, View, Widget};
use qxtui::terminal::{MouseEvent, MouseKind};

use super::Files;
use super::paint::ink;

pub enum Item {
    Head(&'static str),
    Place {
        name: String,
        path: std::path::PathBuf,
        sign: Sign,
        /// How full the drive is, of 100.
        full: Option<u8>,
    },
    Gap,
}

#[derive(Default)]
pub struct Sidebar {
    hover: Option<usize>,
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
                Item::Place { name, path, sign, full } => {
                    let current = *path == cx.app.tab().path;
                    let hover = cx.hovered() && self.hover == Some(at);
                    let colors = canvas.row_colors(current, theme.text);
                    let band = Rect::new(0, y, width, 1);
                    if current || hover {
                        let state =
                            PartState { current, hover, focus: true, ..PartState::default() };
                        canvas.part(Part::Row(colors.bg), band, state);
                        canvas.fill_rect(band, colors.bg);
                    }
                    let tint = if current { colors.fg } else { theme.dim };
                    let mark = Part::Mark { sign: *sign, ink: tint, ground: colors.bg };
                    canvas.part(mark, Rect::new(2, y, 2, 1), PartState::default());
                    canvas.text(2, y, "·", ink(tint, colors.bg));
                    canvas.text_fit(5, y, width - 6, name, ink(colors.fg, colors.bg));
                    if let Some(full) = *full {
                        y += 1;
                        let columns = (width - 7).max(0);
                        let filled = columns * 16 * i32::from(full.min(100)) / 100;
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
                            canvas.text(5 + x, y, "▁", ink(tint, theme.panel_bg));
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
        let Some(at) = item_at(&cx.app.places, at.y) else { return };
        if let Item::Place { path, .. } = &cx.app.places[at] {
            let path = path.clone();
            cx.app.open(&mut cx.ui, path);
        }
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, Files, ()>, _to: qxtui::core::WidgetId) {
        self.hover = None;
        cx.ui.repaint();
    }
}

/// The place on row `y`: a drive takes two, its name and how full it is.
fn item_at(items: &[Item], y: i32) -> Option<usize> {
    let mut row = 0;
    for (at, item) in items.iter().enumerate() {
        let rows = match item {
            Item::Place { full: Some(_), .. } => 2,
            _ => 1,
        };
        if y >= row && y < row + rows {
            return matches!(item, Item::Place { .. }).then_some(at);
        }
        row += rows;
    }
    None
}
