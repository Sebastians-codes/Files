//! One large view of a file over the window: the file on a calm ground, its name above it, and
//! the files beside it one step away.

use std::any::Any;
use std::path::{Path, PathBuf};

use qxtui::Color;
use qxtui::Rect;
use qxtui::core::canvas::Canvas;
use qxtui::core::{App, Cx, Flags, Id, Overlay, OverlayKind, View, Widget, WidgetId};
use qxtui::render::{Shape, TextStyle};
use qxtui::terminal::{KeyEvent, MouseEvent, MouseKind};

use super::tones::Tones;
use super::{Preview, PreviewEvent};

/// The rows over the content: a free one, the name's, and one more.
const TOP: i32 = 3;
/// The columns at each side of it.
const SIDE: i32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum ViewerEvent {
    /// This file is shown now.
    Went(PathBuf),
    /// The viewer is gone; the file it showed last, and how far that had played.
    Closed(PathBuf, Option<f64>),
}

/// Opened with [`Ui::open`](qxtui::core::Ui::open). Escape, q, Space and a press beside it
/// close it.
pub struct Viewer {
    paths: Vec<PathBuf>,
    at: usize,
    whole: bool,
    /// How much of the row above the content is to be seen.
    light: f32,
    over_close: bool,
    /// The preview until it is on the screen.
    new: Option<Preview>,
    preview: Option<Id<Preview>>,
    /// What the file on the screen says of itself.
    facts: Vec<String>,
}

impl Viewer {
    /// Shows `paths[at]` in `preview`; the others are the ones to go to.
    pub fn new(mut preview: Preview, paths: Vec<PathBuf>, at: usize) -> Self {
        preview.viewer = true;
        preview.caption = false;
        preview.many = paths.len() > 1;
        Self {
            at: at.min(paths.len().saturating_sub(1)),
            paths,
            whole: false,
            light: 1.0,
            over_close: false,
            new: Some(preview),
            preview: None,
            facts: Vec::new(),
        }
    }

    pub fn path(&self) -> &Path {
        self.paths.get(self.at).map_or(Path::new(""), |path| path)
    }

    /// Its box: nearly the whole screen, and all of a small one.
    fn boxed(&self, screen: Rect) -> Rect {
        if self.whole || screen.w < 60 || screen.h < 18 {
            return screen;
        }
        Rect::new(screen.x + 2, screen.y + 1, screen.w - 4, screen.h - 2)
    }

    fn body(&self, screen: Rect) -> Rect {
        let stage = self.boxed(screen);
        if self.whole {
            return stage;
        }
        let (w, h) = (stage.w - 2 * SIDE, stage.h - TOP - 1);
        Rect::new(stage.x + SIDE, stage.y + TOP, w.max(0), h.max(0))
    }

    /// The cells of the sign that closes it.
    fn close_sign(stage: Rect) -> Rect {
        Rect::new(stage.right() - 6, stage.y + 1, 3, 1)
    }

    fn go<A: App>(&mut self, cx: &mut Cx<'_, A, ViewerEvent>, to: usize)
    where
        A::Msg: Send,
    {
        if to == self.at || to >= self.paths.len() {
            return;
        }
        self.at = to;
        self.light = 1.0;
        self.show(cx);
        cx.ui.emit(ViewerEvent::Went(self.path().to_owned()));
        cx.ui.repaint();
    }

    fn show<A: App>(&mut self, cx: &mut Cx<'_, A, ViewerEvent>)
    where
        A::Msg: Send,
    {
        if let Some(preview) = self.preview {
            let path = self.path().to_owned();
            cx.ui.with(cx.app, preview, |preview, cx| preview.show(cx, &path));
        }
    }

    /// The neighbours are made ready, so that the next step has one at once.
    fn prepare<A: App>(&mut self, cx: &mut Cx<'_, A, ViewerEvent>)
    where
        A::Msg: Send,
    {
        let near = [Some(self.at + 1), self.at.checked_sub(1), Some(self.at + 2)];
        let near = near.into_iter().flatten().filter_map(|at| self.paths.get(at).cloned());
        let near: Vec<PathBuf> = near.collect();
        if let Some(preview) = self.preview {
            cx.ui.with(cx.app, preview, |preview, cx| preview.ahead(cx, &near));
        }
    }

    fn close<A: App>(&mut self, cx: &mut Cx<'_, A, ViewerEvent>) {
        let me = cx.ui.me();
        cx.ui.close(me);
    }

    fn paint_top(&self, canvas: &mut Canvas<'_>, stage: Rect, tones: &Tones) {
        let y = stage.y + 1;
        let faint = |ink: Color| tones.stage.mix(ink, self.light);
        let style = |fg| TextStyle { fg, bg: tones.stage, bold: false };
        let close = Self::close_sign(stage);
        let name = self.path().file_name().unwrap_or_default().to_string_lossy();
        let mut rest = Vec::new();
        if self.paths.len() > 1 {
            rest.push(format!("{} of {}", self.at + 1, self.paths.len()));
        }
        rest.extend(self.facts.iter().cloned());
        let x = stage.x + SIDE;
        let room = close.x - 2 - x;
        // the name is cut before all of the rest is gone
        let kept = rest.first().map_or(0, |first| first.chars().count() as i32 + 3);
        let wide = canvas.text_fit(x, y, (room - kept).max(0), &name, style(faint(tones.text)));
        let after = x + wide + 3;
        canvas.text_fit(after, y, close.x - 2 - after, &rest.join(" · "), style(faint(tones.dim)));
        let ink = if self.over_close { tones.accent } else { tones.dim };
        canvas.text(close.x + 1, y, "×", style(faint(ink)));
    }
}

impl<A: App> Widget<A> for Viewer
where
    A::Msg: Send,
{
    type Event = ViewerEvent;

    fn flags(&self) -> Flags {
        Flags { clickable: true, captures_mouse: true, as_painted: true, ..Flags::default() }
    }

    fn overlay(&self) -> Overlay {
        Overlay {
            kind: OverlayKind::Modal,
            dims: true,
            outside_closes: true,
            // its pictures would not grow with it
            animates: false,
            ..Overlay::default()
        }
    }

    fn overlay_box(&self, _cx: &View<'_, A>, screen: Rect) -> Option<Rect> {
        Some(self.boxed(screen))
    }

    fn body_rect(&self, _cx: &View<'_, A>, screen: Rect) -> Option<Rect> {
        Some(self.body(screen))
    }

    fn mounted(&mut self, cx: &mut Cx<'_, A, ViewerEvent>) {
        if let Some(preview) = self.new.take() {
            let me = cx.ui.me();
            self.preview = Some(cx.ui.add(me, preview));
            self.show(cx);
        }
        if let Some(preview) = self.preview {
            cx.ui.focus(preview);
        }
    }

    fn detached(&mut self, cx: &mut Cx<'_, A, ViewerEvent>) {
        let standing = self.preview.and_then(|id| cx.ui.get(id)?.standing());
        let standing = standing.filter(|(path, _)| path == self.path());
        let at = standing.map(|(_, at)| at);
        cx.ui.emit(ViewerEvent::Closed(self.path().to_owned(), at));
    }

    /// The window under it gets none of what is typed.
    fn key(&mut self, _cx: &mut Cx<'_, A, ViewerEvent>, key: &KeyEvent) -> bool {
        !key.ctrl && !key.alt
    }

    fn mouse(&mut self, cx: &mut Cx<'_, A, ViewerEvent>, event: &MouseEvent) -> bool {
        let screen = cx.ui.rect();
        let stage = self.boxed(screen);
        self.over_close =
            !self.whole && Self::close_sign(stage).contains(event.x, event.y) && !event.ctrl;
        if event.kind == MouseKind::Press && event.button == 0 && self.over_close {
            self.close(cx);
            return true;
        }
        if let Some(preview) = self.preview {
            cx.ui.with(cx.app, preview, |preview, cx| preview.wake(cx));
        }
        true
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, A, ViewerEvent>, _to: WidgetId) {
        if std::mem::take(&mut self.over_close) {
            cx.ui.repaint();
        }
    }

    fn child(&mut self, cx: &mut Cx<'_, A, ViewerEvent>, _from: WidgetId, event: &dyn Any) -> bool {
        let Some(event) = event.downcast_ref::<PreviewEvent>() else { return false };
        match event {
            PreviewEvent::Shown(facts) => {
                self.facts = facts.content.clone();
                self.prepare(cx);
            }
            PreviewEvent::Step(by) => {
                if let Some(to) = self.at.checked_add_signed(*by as isize) {
                    self.go(cx, to);
                }
            }
            PreviewEvent::Close => self.close(cx),
            PreviewEvent::Whole => {
                self.whole = !self.whole;
                let whole = self.whole;
                if let Some(preview) = self.preview {
                    cx.ui.with(cx.app, preview, |preview, _| preview.whole = whole);
                }
            }
            PreviewEvent::Light(light) => self.light = *light,
        }
        cx.ui.repaint();
        true
    }

    fn paint(&mut self, cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let stage = self.boxed(cx.rect());
        let tones = Tones::of(canvas.theme());
        canvas.shape(Shape {
            area: stage,
            radius: if self.whole { 0 } else { canvas.theme().shapes.popup_radius },
            fill: tones.stage,
            stands: Some(tones.stage),
            ..Shape::default()
        });
        canvas.fill_rect(stage, tones.stage);
        if !self.whole {
            self.paint_top(canvas, stage, &tones);
        }
    }
}
