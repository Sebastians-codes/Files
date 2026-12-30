//! The widget that shows a file.

use std::any::Any;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use qxtui::anim::AnimId;
use qxtui::core::canvas::Canvas;
use qxtui::core::theme::ThemeRole;
use qxtui::core::{App, Cancel, Cx, Flags, Picture, View, Widget};
use qxtui::render::{TextStyle, width};
use qxtui::terminal::pictures::{Colors, Format as Pixels, Still};
use qxtui::terminal::{Key, KeyEvent, MouseEvent};
use qxtui::{Point, Rect, Size};

use super::code::Code;
use super::kind::{Format, Kind};
use super::load::{self, Body, Looked};
use super::media::{self, Fit, Info, Look, Run};
use super::prose::Prose;
use super::text::Text;
use super::thumbs::Thumbs;
use super::tool::Failed;

/// Somebody who walks on within this time doesn't want the file decoded.
const SETTLE: Duration = Duration::from_millis(60);
/// How long the room has to keep its size before a picture is decoded for it.
const REFIT: Duration = Duration::from_millis(150);
/// How far an arrow goes in something that plays, in seconds.
const LEAP: f64 = 5.0;

const SETTLED: u32 = 0;
const RESIZED: u32 = 1;
const CLOCK: u32 = 2;

/// Tells a file's MIME type. It may read the disk: the preview calls it in its jobs.
pub type Types = Arc<dyn Fn(&Path) -> String + Send + Sync>;

/// What is known of a file once it is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub path: PathBuf,
    pub mime: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// What its content says of itself, for a line under its name: `1920 × 1080`, `3:21`,
    /// `12 pages`, `412 lines`.
    pub content: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreviewEvent {
    /// The file asked for is on the screen; said again when more is known of it.
    Shown(Facts),
    /// An arrow key its content had no use for: show the file before (-1) or after (1).
    Step(i32),
    /// Space, Escape or q.
    Close,
}

/// Shows one file, whatever it is. The app names the file; everything else happens in here.
pub struct Preview {
    /// A second line under the name, where the app has something to say of the file.
    pub detail: Option<fn(&Facts) -> String>,
    types: Types,
    thumbs: Thumbs,
    path: Option<PathBuf>,
    facts: Option<Facts>,
    content: Content,
    job: Cancel,
    /// Counts the jobs: what an earlier one answers is no longer wanted.
    turn: u64,
    /// Runs since the last [`Preview::show`].
    settling: Option<AnimId>,
    /// Whether decoding waits for that.
    hurried: bool,
    refit: Option<AnimId>,
    clock: Option<AnimId>,
}

enum Content {
    None,
    /// Why there is nothing else.
    Words(String),
    Code(Code),
    Prose(Prose),
    Media(Media),
}

struct Media {
    format: Format,
    /// Its shape; the small picture's until the file itself was opened.
    look: Option<Look>,
    info: Option<Info>,
    picture: Option<Picture>,
    /// What the picture was decoded for; `None` for the small one.
    fit: Option<Fit>,
    /// What plays.
    run: Option<Arc<Run>>,
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Some(run) = &self.run {
            run.stop();
        }
    }
}

struct Opened {
    info: Info,
    /// Its picture's pixels, if it doesn't move.
    still: Option<(Fit, Vec<u8>)>,
}

struct Said {
    turn: u64,
    answer: Answer,
}

enum Answer {
    Looked(Result<Looked, Failed>),
    Rest(Result<(Text, Vec<String>), Failed>),
    /// The file was opened, and decoded for this room if it doesn't move.
    Opened(Result<Opened, Failed>),
    /// It played to its end.
    Over(Result<(), Failed>),
}

impl Preview {
    pub fn new(types: Types, thumbs: Thumbs) -> Self {
        Self {
            detail: None,
            types,
            thumbs,
            path: None,
            facts: None,
            content: Content::None,
            job: Cancel::default(),
            turn: 0,
            settling: None,
            hurried: false,
            refit: None,
            clock: None,
        }
    }

    /// Shows the file at `path`. What was there stays until the first of it is ready, a few
    /// milliseconds; asked again before that, only the last file counts.
    pub fn show<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, path: &Path)
    where
        A::Msg: Send,
    {
        if self.path.as_deref() == Some(path) {
            return;
        }
        self.path = Some(path.to_owned());
        self.hurried = self.settling.is_some();
        if let Some(timer) = self.settling.take() {
            cx.ui.cancel(timer);
        }
        self.settling = Some(cx.ui.after(SETTLED, SETTLE));
        let (path, types) = (path.to_owned(), Arc::clone(&self.types));
        let thumbs = self.thumbs.clone();
        self.start(cx, move |_| Answer::Looked(load::look(&path, &types, &thumbs)));
    }

    /// The files likely to be asked for next, the likeliest first: they are made ready while
    /// nothing else is to do, so that [`Preview::show`] has them at once.
    pub fn ahead<A: App>(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>, _paths: &[PathBuf])
    where
        A::Msg: Send,
    {
    }

    /// Shows nothing, and ends all that plays or is being read.
    pub fn clear<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        self.job.cancel();
        self.turn += 1;
        (self.path, self.facts) = (None, None);
        self.set_content(cx, Content::None);
        cx.ui.repaint();
    }

    /// The file asked for last.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file on the screen, which is an earlier one while the one asked for is being read.
    pub fn facts(&self) -> Option<&Facts> {
        self.facts.as_ref()
    }

    /// Runs `work` in place of the job before it.
    fn start<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        work: impl FnOnce(&Cancel) -> Answer + Send + 'static,
    ) where
        A::Msg: Send,
    {
        self.job.cancel();
        self.turn += 1;
        let turn = self.turn;
        self.job = cx.ui.spawn(move |cancel| Box::new(Said { turn, answer: work(cancel) }));
    }

    fn set_content<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, content: Content) {
        for timer in [self.clock.take(), self.refit.take()].into_iter().flatten() {
            cx.ui.cancel(timer);
        }
        self.content = content;
    }

    fn told<A: App>(&self, cx: &mut Cx<'_, A, PreviewEvent>) {
        if let Some(facts) = &self.facts {
            cx.ui.emit(PreviewEvent::Shown(facts.clone()));
        }
    }

    fn looked<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, looked: Looked)
    where
        A::Msg: Send,
    {
        let path = looked.facts.path.clone();
        self.facts = Some(looked.facts);
        let mut more = false;
        let content = match looked.body {
            Body::Nothing(why) => Content::Words(why.to_owned()),
            Body::Prose(document) => Content::Prose(Prose::new(document)),
            Body::Text { text, language, whole } => {
                more = !whole;
                let wraps = language.is_none();
                let mut code = Code::new(text, language);
                code.set_wrap(wraps);
                Content::Code(code)
            }
            Body::Media { format, small } => {
                let look = small.as_ref().map(|thumb| Look {
                    width: thumb.size.w.into(),
                    height: thumb.size.h.into(),
                    rate: None,
                });
                let picture = small.map(|thumb| cx.ui.picture(thumb.still()));
                Content::Media(Media { format, look, info: None, picture, fit: None, run: None })
            }
        };
        self.set_content(cx, content);
        self.told(cx);
        if more {
            self.start(cx, move |cancel| Answer::Rest(load::rest(&path, cancel)));
        } else if !self.hurried {
            self.decode(cx, 0.0);
        }
    }

    /// Opens what a decoder is needed for, or decodes it for the room there is now, from `at`
    /// seconds on.
    fn decode<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, at: f64)
    where
        A::Msg: Send,
    {
        let room = room(cx.ui.rect());
        let (Content::Media(media), Some(path)) = (&mut self.content, self.path.clone()) else {
            return;
        };
        // without a place yet it comes once it has one
        if room.w < 1 || room.h < 1 {
            return;
        }
        let can = cx.ui.pictures_can();
        let cell = cx.ui.cell_pixels();
        let format = media.format;
        let known = media.info.clone();
        let moving = known.as_ref().and_then(|info| info.picture.zip(info.picture?.rate));
        let Some((look, rate)) = moving else {
            self.start(cx, move |cancel| {
                Answer::Opened(open(&path, format, known, room, cell, cancel))
            });
            return;
        };
        if can.colors == Colors::None {
            return;
        }
        let paused = media.run.as_ref().is_some_and(|run| run.paused());
        if let Some(run) = media.run.take() {
            run.stop();
        }
        let fit = media::fit(&look, natural(&look, room, cell), cell, Some(can.video));
        let rate = rate.min(f64::from(can.rate.max(1)));
        let (picture, frames) = cx.ui.video(fit.pixels, Pixels::Rgba);
        let run = Run::new(paused, at);
        media.run = Some(Arc::clone(&run));
        (media.picture, media.fit) = (Some(picture), Some(fit));
        if self.clock.is_none() {
            self.clock = Some(cx.ui.every(CLOCK, Duration::from_millis(500)));
        }
        self.start(cx, move |_| Answer::Over(media::play(&run, format, &path, fit, rate, frames)));
    }

    fn opened<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, Opened { info, still }: Opened)
    where
        A::Msg: Send,
    {
        let Content::Media(media) = &mut self.content else { return };
        media.look = info.picture;
        if let Some((fit, pixels)) = still {
            media.picture = Some(cx.ui.picture(Still::pixels(fit.pixels, Pixels::Rgba, pixels)));
            media.fit = Some(fit);
        }
        if let Some(facts) = &mut self.facts {
            facts.content = said(&info);
        }
        let moves = info.picture.is_some_and(|look| look.rate.is_some());
        media.info = Some(info);
        self.told(cx);
        if moves {
            self.decode(cx, 0.0);
        }
    }

    /// Goes `by` seconds on in what plays.
    fn seek<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, by: f64) -> bool
    where
        A::Msg: Send,
    {
        let Content::Media(Media { info: Some(info), run: Some(run), .. }) = &self.content else {
            return false;
        };
        let end = info.length.map_or(f64::MAX, |length| (length - 0.5).max(0.0));
        let to = (run.at() + by).clamp(0.0, end);
        self.decode(cx, to);
        true
    }

    fn content_key(&mut self, key: &KeyEvent) -> bool {
        match &mut self.content {
            Content::Code(code) => code.key(key, false),
            Content::Prose(prose) => prose.key(key, false),
            Content::Media(Media { run: Some(run), .. })
                if key.key == Key::Enter || key.key == Key::Char && key.ch == 'p' =>
            {
                run.toggle();
                true
            }
            _ => false,
        }
    }

    /// Where in its content it is, for the end of the caption.
    fn place(&self) -> Option<String> {
        let percent = match &self.content {
            Content::Code(code) => code.rows().percent(),
            Content::Prose(prose) => prose.rows().percent(),
            Content::Media(Media { run: Some(run), info, .. }) => {
                let at = clock(run.at());
                let sign = if run.paused() { "⏸ " } else { "" };
                let length = info.as_ref().and_then(|info| info.length);
                return Some(match length {
                    Some(length) => format!("{sign}{at} / {}", clock(length)),
                    None => format!("{sign}{at}"),
                });
            }
            _ => None,
        };
        percent.map(|percent| format!("{percent} %"))
    }

    fn paint_caption(&self, canvas: &mut Canvas<'_>) {
        let shown = self.facts.as_ref().map(|facts| &facts.path).or(self.path.as_ref());
        let Some(path) = shown else { return };
        let bg = canvas.color(ThemeRole::PanelBg);
        let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
        let mut right = canvas.width() - 1;
        if let Some(place) = self.place() {
            right -= canvas.text_right(0, &place, dim, 1) + 2;
        }
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let style = TextStyle { fg: canvas.color(ThemeRole::Text), bold: true, ..dim };
        let x = 1 + canvas.text_fit(1, 0, (right - 1).max(0), &name, style) + 2;
        let content = self.facts.as_ref().map_or_else(String::new, |f| f.content.join(" · "));
        if x + width::of_text(&content).min(8) <= right {
            canvas.text_fit(x, 0, right - x, &content, dim);
        }
        if canvas.height() >= TALL
            && let (Some(detail), Some(facts)) = (self.detail, &self.facts)
        {
            canvas.text_fit(1, 1, canvas.width() - 2, &detail(facts), dim);
        }
    }
}

/// From this height on the caption has its second line and a gap.
const TALL: i32 = 12;

/// Where the content goes in a preview of this size, under the caption.
fn below(size: Size) -> Rect {
    let top = if size.h >= TALL { 3 } else { 1 };
    Rect::new(0, top, size.w, (size.h - top).max(0))
}

/// The cells a picture may take.
fn room(rect: Rect) -> Size {
    let area = below(Size::new(rect.w, rect.h));
    Size::new(area.w - 2, area.h - i32::from(area.h > 4))
}

/// The cells a picture takes at its own size, at most `room`: blown up it only gets blurred.
/// A tiny one still has to be seen, and a small picture made for the cache stands for a large
/// one.
fn natural(look: &Look, room: Size, cell: Size) -> Size {
    let cell = if cell.w > 0 && cell.h > 0 { cell } else { Size::new(8, 16) };
    let longest = look.width.max(look.height);
    let grow = if longest < 128.0 { (128.0 / longest).floor() } else { 1.0 };
    let cells = |pixels: f64, cell: i32| (pixels * grow / f64::from(cell)).ceil().max(1.0) as i32;
    Size::new(cells(look.width, cell.w).min(room.w), cells(look.height, cell.h).min(room.h))
}

fn open(
    path: &Path,
    format: Format,
    known: Option<Info>,
    room: Size,
    cell: Size,
    cancel: &Cancel,
) -> Result<Opened, Failed> {
    let info = match known {
        Some(info) => info,
        None => media::probe(path, format, cancel)?,
    };
    let Some(look) = info.picture.filter(|look| look.rate.is_none()) else {
        return Ok(Opened { info, still: None });
    };
    if cancel.is_cancelled() {
        return Err(Failed::Cancelled);
    }
    let fit = media::fit(&look, natural(&look, room, cell), cell, None);
    let pixels = media::still(&Run::default(), format, path, fit)?;
    Ok(Opened { info, still: Some((fit, pixels)) })
}

fn said(info: &Info) -> Vec<String> {
    let named = [&info.title, &info.artist, &info.album].into_iter().flatten().cloned();
    // a cover's size says nothing of the song
    let is_song = info.sound && info.picture.is_none_or(|look| look.rate.is_none());
    let size = info.picture.filter(|_| !is_song);
    let size = size.map(|look| format!("{} × {}", look.width.round(), look.height.round()));
    named.chain(size).chain(info.length.map(clock)).collect()
}

fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

impl<A: App> Widget<A> for Preview
where
    A::Msg: Send,
{
    type Event = PreviewEvent;

    fn flags(&self) -> Flags {
        Flags { focusable: true, captures_mouse: true, ..Flags::default() }
    }

    fn paint(&mut self, cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let bg = canvas.color(ThemeRole::PanelBg);
        canvas.fill(bg);
        self.paint_caption(canvas);
        let area = below(Size::new(canvas.width(), canvas.height()));
        if area.h < 1 || area.w < 4 {
            return;
        }
        let say = |canvas: &mut Canvas<'_>, words: &str| {
            let style = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
            canvas.text_centered(area.y + area.h / 2, words, style);
        };
        match &mut self.content {
            Content::None => {}
            Content::Words(words) => say(canvas, words),
            Content::Code(code) => code.paint(canvas, area, bg),
            Content::Prose(prose) => prose.paint(canvas, area, bg),
            Content::Media(media) => {
                let graphics = cx.graphics();
                if graphics.colors == Colors::None {
                    return say(canvas, "This terminal can't show pictures");
                }
                let Some((look, picture)) = media.look.zip(media.picture.as_ref()) else { return };
                let room = room(canvas.bounds());
                // the small one stands for one that fills the room, until its size is known
                let room = match media.fit {
                    Some(_) => natural(&look, room, graphics.cell),
                    None => room,
                };
                let cells = media::fit(&look, room, graphics.cell, None).cells;
                let x = area.x + (area.w - cells.w) / 2;
                canvas.picture(Rect::new(x, area.y, cells.w, cells.h), picture.id(), area, bg);
            }
        }
    }

    fn watch(&self, cx: &View<'_, A>) -> u64 {
        let graphics = cx.graphics();
        let shows = u64::from(graphics.colors == Colors::None);
        (graphics.cell.w as u64) << 32 | (graphics.cell.h as u64) << 1 | shows
    }

    fn key(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool {
        if self.content_key(key) {
            return true;
        }
        if key.shift && matches!(key.key, Key::Left | Key::Right) {
            return self.seek(cx, if key.key == Key::Left { -LEAP } else { LEAP });
        }
        if key.ctrl || key.alt {
            return false;
        }
        let event = match key.key {
            Key::Up | Key::Left => PreviewEvent::Step(-1),
            Key::Down | Key::Right => PreviewEvent::Step(1),
            Key::Space | Key::Escape => PreviewEvent::Close,
            Key::Char if key.ch == 'q' => PreviewEvent::Close,
            _ => return false,
        };
        cx.ui.emit(event);
        true
    }

    fn mouse(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, event: &MouseEvent) -> bool {
        let rect = cx.ui.rect();
        let (origin, cell) = (Point::new(rect.x, rect.y), cx.ui.cell_pixels().h);
        match &mut self.content {
            Content::Code(code) => code.mouse(event, origin, cell),
            Content::Prose(prose) => prose.mouse(event, origin, cell),
            _ => false,
        }
    }

    fn double_click(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>, at: Point) {
        if let Content::Code(code) = &mut self.content {
            code.select_word(at);
        }
    }

    fn select_all(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>) -> bool {
        match &mut self.content {
            Content::Code(code) => code.select_all(),
            _ => false,
        }
    }

    fn selected_text<'a>(&'a self, _view: &View<'a, A>) -> Option<Cow<'a, str>> {
        let Content::Code(code) = &self.content else { return None };
        code.selected_text()
    }

    fn scrollable(&self, _cx: &View<'_, A>) -> bool {
        match &self.content {
            Content::Code(code) => code.rows().is_long(),
            Content::Prose(prose) => prose.rows().is_long(),
            _ => false,
        }
    }

    fn tick(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: u32, _cycle: i64) {
        match key {
            SETTLED => {
                self.settling = None;
                let shown = self.facts.as_ref().map(|facts| &facts.path) == self.path.as_ref();
                if std::mem::take(&mut self.hurried) && shown {
                    self.decode(cx, 0.0);
                }
            }
            RESIZED => {
                self.refit = None;
                let shown = self.facts.as_ref().map(|facts| &facts.path) == self.path.as_ref();
                if let (Content::Media(media), true) = (&self.content, shown) {
                    let at = media.run.as_ref().map_or(0.0, |run| run.at());
                    self.decode(cx, at);
                }
            }
            _ => {}
        }
    }

    fn resized(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, _from: Rect, _to: Rect) {
        if let Some(timer) = self.refit.take() {
            cx.ui.cancel(timer);
        }
        if matches!(self.content, Content::Media(_)) {
            self.refit = Some(cx.ui.after(RESIZED, REFIT));
        }
    }

    fn received(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, what: Box<dyn Any + Send>) {
        let Ok(said) = what.downcast::<Said>() else { return };
        if said.turn != self.turn {
            return;
        }
        let failed = match said.answer {
            Answer::Looked(Ok(looked)) => return self.looked(cx, looked),
            Answer::Rest(Ok((text, content))) => {
                if let (Content::Code(code), Some(facts)) = (&mut self.content, &mut self.facts) {
                    code.grow(Arc::new(text));
                    facts.content = content;
                }
                return self.told(cx);
            }
            Answer::Opened(Ok(opened)) => return self.opened(cx, opened),
            Answer::Over(Ok(())) => {
                if let Some(timer) = self.clock.take() {
                    cx.ui.cancel(timer);
                }
                return;
            }
            Answer::Looked(Err(failed)) => {
                // what is on the screen is another file
                self.facts = None;
                failed
            }
            // what there is of the text stays
            Answer::Rest(Err(_)) => return,
            Answer::Opened(Err(failed)) | Answer::Over(Err(failed)) => failed,
        };
        if failed != Failed::Cancelled {
            self.set_content(cx, Content::Words(failed.to_string()));
        }
    }
}
