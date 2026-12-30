//! The widget that shows a file.

use std::any::Any;
use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use qxtui::anim::AnimId;
use qxtui::core::canvas::{Canvas, Part, PartState};
use qxtui::core::theme::ThemeRole;
use qxtui::core::{App, Cancel, Cx, Flags, Graphics, Picture, View, Widget, WidgetId};
use qxtui::render::{TextStyle, width};
use qxtui::terminal::pictures::{Colors, Format as Pixels, Still};
use qxtui::terminal::{Key, KeyEvent, MouseEvent, MouseKind};
use qxtui::{Point, Rect, Size};

use super::code::{self, Code, Match};
use super::find::{self, Find, Typed};
use super::foot::Foot;
use super::kind::{Format, Kind};
use super::load::{self, Body, Looked};
use super::media::{self, Fit, Info, Look};
use super::pages::{self, Pages, Print, Zoom};
use super::pdf;
use super::play::{Note, PLAYERS, Player, Run, Screen, Source};
use super::prose::Prose;
use super::stage::{LOUDER, Pointed, Stage, clock, margins, natural};
use super::text::Text;
use super::thumbs::{Edge, Thumbs};
use super::tool::Failed;

use paper::{Read, Reading};

mod paper;

/// Somebody who walks on within this time doesn't want the file decoded.
const SETTLE: Duration = Duration::from_millis(60);
/// How long the room has to keep its size before a picture is decoded for it.
const REFIT: Duration = Duration::from_millis(150);
/// How long the file before stays when nothing can be shown of the next one yet, counted from
/// when it is known what that is: until then there is nothing to go over to. Decoding a large photo
/// takes a second while the machine is busy.
const STAYS: Duration = Duration::from_millis(2000);
/// How often the time of what plays is painted.
const TIME: Duration = Duration::from_millis(100);
/// How far an arrow goes in something that plays, in seconds.
const LEAP: f64 = 5.0;
/// How many files are kept ready at most.
const AHEAD: usize = 4;

const SETTLED: u32 = 0;
const RESIZED: u32 = 1;
const CLOCK: u32 = 2;
const READING: u32 = 3;
const LEFT: u32 = 4;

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
    /// Space or Escape: done with the preview.
    Close,
    /// q: done with what the preview is part of.
    Quit,
}

/// Shows one file, whatever it is. The app names the file; everything else happens in here.
pub struct Preview {
    /// Whether the first row says the file's name and what it is.
    pub caption: bool,
    /// A second line under the name, where the app has something to say of the file. A picture
    /// then stands right under it.
    pub detail: Option<fn(&Facts) -> String>,
    /// Whether a video or a sound begins by itself.
    pub plays: bool,
    /// Whether the arrows ask for the next file; else they go through a long one.
    pub steps: bool,
    types: Types,
    thumbs: Thumbs,
    players: &'static [Player],
    volume: i32,
    muted: bool,

    path: Option<PathBuf>,
    facts: Option<Facts>,
    content: Content,
    /// The file before, which is painted while there is nothing to see of this one.
    left: Option<Left>,
    /// Counts the pictures brought to the terminal.
    pictures: u64,
    /// Shared by every picture on its way there.
    #[cfg(test)]
    coming: Arc<()>,
    /// Counts what was on the screen, for the jobs that belong to it.
    part: u64,
    find: Option<Find>,
    reading: Option<Reading>,
    foot: Foot,
    /// How large the next paper is shown.
    zoom: Zoom,

    job: Cancel,
    /// Counts the jobs: what an earlier one answers is no longer wanted.
    turn: u64,
    busy: bool,
    /// Whether the file was written while a job read it.
    stale: bool,
    /// The same for the search, which goes on beside them.
    search: Cancel,
    search_turn: u64,
    searching: bool,
    /// The files asked for by [`Preview::ahead`], and those of them that are ready.
    likely: Vec<PathBuf>,
    near: Vec<Near>,
    preparing: Cancel,
    prepared: Option<PathBuf>,

    /// Runs since the last [`Preview::show`].
    settling: Option<AnimId>,
    /// Whether decoding waits for that.
    hurried: bool,
    refit: Option<AnimId>,
    clock: Option<AnimId>,
    leaving: Option<AnimId>,
}

struct Left {
    facts: Option<Facts>,
    content: Content,
    reading: Option<Reading>,
}

enum Content {
    None,
    /// Why there is nothing else.
    Words(String),
    Code(Code),
    Prose(Prose),
    Media(Stage),
    Pages(Pages),
}

/// A file made ready before it is asked for.
struct Near {
    path: PathBuf,
    looked: Looked,
    ready: Option<Ready>,
}

/// What takes longest of it.
enum Ready {
    Media(Opened),
    /// The first page of a paper.
    Page(Print, Vec<u8>),
}

struct Opened {
    info: Info,
    /// Its picture's pixels, if they were wanted.
    still: Option<(Fit, Vec<u8>)>,
}

enum Said {
    /// What the job of this turn found.
    Job(u64, Answer),
    Found(u64, Found),
    /// Of the run with this number.
    Playing(u64, Result<Note, Failed>),
    Near(PathBuf, Option<Box<Near>>),
    /// The terminal has the picture with this number.
    There(u64, Seen),
    /// Of the content with this number.
    Read(u64, Read),
}

struct Seen {
    picture: Picture,
    look: Look,
    /// What it was decoded for; `None` for the small one.
    fit: Option<Fit>,
    is_small: bool,
}

enum Found {
    /// In a text.
    Lines(Vec<Match>),
    /// Among the words of a paper.
    Words(Vec<Range<usize>>),
}

enum Answer {
    Looked(Result<Box<Looked>, Failed>),
    Rest(Result<(Text, Vec<String>), Failed>),
    /// The file was opened, and decoded for this room if it doesn't move.
    Opened(Result<Opened, Failed>),
}

/// The room a picture is decoded for.
#[derive(Clone, Copy)]
struct Room {
    cells: Size,
    cell: Size,
    /// Whether what moves is to have a still picture.
    stills: bool,
}

impl Preview {
    pub fn new(types: Types, thumbs: Thumbs) -> Self {
        Self {
            caption: true,
            detail: None,
            plays: true,
            steps: true,
            types,
            thumbs,
            players: PLAYERS,
            volume: 100,
            muted: false,
            path: None,
            facts: None,
            content: Content::None,
            left: None,
            pictures: 0,
            #[cfg(test)]
            coming: Arc::default(),
            part: 0,
            find: None,
            reading: None,
            foot: Foot::default(),
            zoom: Zoom::Fit,
            job: Cancel::default(),
            turn: 0,
            busy: false,
            stale: false,
            search: Cancel::default(),
            search_turn: 0,
            searching: false,
            likely: Vec::new(),
            near: Vec::new(),
            preparing: Cancel::default(),
            prepared: None,
            settling: None,
            hurried: false,
            refit: None,
            clock: None,
            leaving: None,
        }
    }

    /// Shows the file at `path`. What was there stays until the first of it is ready, a few
    /// milliseconds, and for two seconds at most when it takes a decoder longer; asked again
    /// before that, only the last file counts.
    pub fn show<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, path: &Path)
    where
        A::Msg: Send,
    {
        if self.path.as_deref() == Some(path) {
            return;
        }
        self.path = Some(path.to_owned());
        self.stale = false;
        self.hurried = self.settling.is_some();
        if let Some(timer) = self.settling.take() {
            cx.ui.cancel(timer);
        }
        self.settling = Some(cx.ui.after(SETTLED, SETTLE));
        self.wait(cx);
        if let Some(at) = self.near.iter().position(|near| near.path == path) {
            let Near { mut looked, ready, .. } = self.near.swap_remove(at);
            // with the picture itself at hand the small one is only a change more
            match (&mut looked.body, &ready) {
                (Body::Media { small, .. }, Some(Ready::Media(Opened { still: Some(_), .. })))
                | (Body::Paper { small, .. }, Some(Ready::Page(..))) => *small = None,
                _ => {}
            }
            self.place(cx, looked);
            self.wait(cx);
            match (ready, &mut self.content) {
                (Some(Ready::Media(opened)), _) => self.open_up(cx, opened),
                (Some(Ready::Page(print, pixels)), Content::Pages(pages)) => {
                    pages.begun(0, print, Cancel::default());
                    self.bring_page(cx, 0, print, pixels);
                }
                _ => {}
            }
        }
        // also what was ready is looked at again: it may have been written since
        self.look(cx);
    }

    /// For a file that was written since it was shown. What is on the screen stays until the new
    /// content is there, a text where it was scrolled to, and a video that only got longer plays
    /// on. It may be called at every write: a look under way is never cut short by the next.
    pub fn look_again<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        self.stale = self.busy;
        if !self.busy {
            self.look(cx);
        }
    }

    fn look<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        let Some(path) = self.path.clone() else { return };
        let (types, thumbs) = (Arc::clone(&self.types), self.thumbs.clone());
        self.start(cx, move |cancel| {
            Answer::Looked(load::look(&path, &types, &thumbs, cancel).map(Box::new))
        });
    }

    /// The files likely to be asked for next, the likeliest first: they are made ready while
    /// nothing else is to do, so that [`Preview::show`] has them at once.
    pub fn ahead<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, paths: &[PathBuf])
    where
        A::Msg: Send,
    {
        self.likely = paths.iter().take(AHEAD).cloned().collect();
        self.near.retain(|near| paths.contains(&near.path));
        if self.prepared.as_ref().is_some_and(|path| !paths.contains(path)) {
            self.leave_off_preparing();
        }
        self.make_ready(cx);
    }

    fn leave_off_preparing(&mut self) {
        // a job given up answers nothing
        self.preparing.cancel();
        self.prepared = None;
    }

    /// Makes the next of the likely files ready, unless something is to do for this one.
    fn make_ready<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        if self.busy || self.settling.is_some() || self.prepared.is_some() {
            return;
        }
        let is_ready = |path: &PathBuf| self.near.iter().any(|near| near.path == *path);
        let mut likely = self.likely.iter();
        let next = likely.find(|&path| Some(path) != self.path.as_ref() && !is_ready(path));
        let Some(path) = next.cloned() else { return };
        let (types, thumbs) = (Arc::clone(&self.types), self.thumbs.clone());
        let room = self.room(cx);
        let rect = cx.ui.rect();
        let sheet = self.paper_areas(Size::new(rect.w, rect.h), 0).content;
        let is_full = cx.ui.pictures_can().colors == Colors::Full;
        let (zoom, whole) = (self.next_zoom(), rect.w);
        self.prepared = Some(path.clone());
        self.preparing = cx.ui.spawn(move |cancel| {
            let near = load::look(&path, &types, &thumbs, cancel).ok().map(|looked| {
                let ready = match &looked.body {
                    Body::Media { format, .. } if room.cells.w > 0 && room.cells.h > 0 => {
                        open(&path, *format, None, room, cancel).ok().map(Ready::Media)
                    }
                    Body::Paper { paper, contents, .. } if is_full && sheet.h > 0 => {
                        let list = contents.as_ref().map_or(0, |list| list.columns(whole));
                        let area = Rect { w: sheet.w - list, ..sheet };
                        let first =
                            pages::lay_out(&paper.pages, zoom, pages::room(area), room.cell);
                        let print = first[0].print;
                        let page = pdf::page(&path, paper, 0, print, cancel);
                        page.ok().map(|pixels| Ready::Page(print, pixels))
                    }
                    _ => None,
                };
                Box::new(Near { path: path.clone(), looked, ready })
            });
            Box::new(Said::Near(path, near))
        });
    }

    /// Shows nothing, and ends all that plays or is being read.
    pub fn clear<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        self.job.cancel();
        self.turn += 1;
        (self.busy, self.stale) = (false, false);
        self.leave_off_preparing();
        self.likely.clear();
        self.near.clear();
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
        match &self.left {
            Some(left) => left.facts.as_ref(),
            None => self.facts.as_ref(),
        }
    }

    /// How loud what plays is, of 100, and whether it is heard at all.
    pub fn volume(&self) -> (i32, bool) {
        (self.volume, !self.muted)
    }

    pub fn set_volume(&mut self, volume: i32, heard: bool) {
        (self.volume, self.muted) = (volume.clamp(0, 100), !heard);
        if let Some(run) = self.run() {
            run.set_volume(self.volume, self.muted);
        }
    }

    fn run(&self) -> Option<&Run> {
        match &self.content {
            Content::Media(stage) => stage.run(),
            _ => None,
        }
    }

    /// Whether the file asked for is the one that was read last.
    fn is_shown(&self) -> bool {
        self.facts.as_ref().map(|facts| &facts.path) == self.path.as_ref()
    }

    // ---- jobs ------------------------------------------------------------------------------

    /// Runs `work` in place of the job before it.
    fn start<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        work: impl FnOnce(&Cancel) -> Answer + Send + 'static,
    ) where
        A::Msg: Send,
    {
        self.job.cancel();
        // what is made ready has the machine again once this is done
        self.leave_off_preparing();
        self.turn += 1;
        self.busy = true;
        let turn = self.turn;
        self.job = cx.ui.spawn(move |cancel| Box::new(Said::Job(turn, work(cancel))));
    }

    fn set_content<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, content: Content) {
        self.zoom = self.next_zoom();
        self.part += 1;
        let timers =
            [self.clock.take(), self.refit.take(), self.leaving.take(), self.close_reading()];
        for timer in timers.into_iter().flatten() {
            cx.ui.cancel(timer);
        }
        self.left = None;
        self.search.cancel();
        self.search_turn += 1;
        self.searching = false;
        self.find = None;
        self.content = content;
    }

    /// Says why there is nothing to see of the file.
    fn fail<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, why: &Failed) {
        let first = self.left.is_some();
        self.set_content(cx, Content::Words(why.to_string()));
        if first {
            self.told(cx);
        }
    }

    // ---- from one file to the next ---------------------------------------------------------

    /// Gives the file before its time, from now on.
    fn wait<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) {
        if let Some(timer) = self.leaving.take() {
            cx.ui.cancel(timer);
        }
        self.leaving = self.left.is_some().then(|| cx.ui.after(LEFT, STAYS));
    }

    /// Shows this file from now on, and no longer the one before.
    fn go_over<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) {
        if let Some(timer) = self.leaving.take() {
            cx.ui.cancel(timer);
        }
        if self.left.take().is_some() {
            self.told(cx);
            cx.ui.repaint();
        }
    }

    /// Takes a picture to the terminal; it is shown once it is there.
    fn bring<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        still: Still,
        look: Look,
        fit: Option<Fit>,
    ) {
        self.pictures += 1;
        let number = self.pictures;
        // a small one that isn't as large as they get is the whole picture
        let longest = look.width.max(look.height);
        let is_small =
            fit.is_none() && Edge::ALL.iter().any(|edge| f64::from(edge.pixels()) == longest);
        let Content::Media(stage) = &self.content else { return };
        let (rect, cell) = (cx.ui.rect(), cx.ui.cell_pixels());
        let area = self.areas(Size::new(rect.w, rect.h)).content;
        let cells = stage.will_take(&look, is_small, area, cell);
        self.take_there(cx, still, cells, move |picture| {
            Said::There(number, Seen { picture, look, fit, is_small })
        });
    }

    /// Takes a picture that will cover `cells` to the terminal: once it is there, `said` arrives.
    fn take_there<A: App>(
        &self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        still: Still,
        cells: Size,
        said: impl FnOnce(Picture) -> Said + 'static,
    ) {
        #[cfg(test)]
        let coming = Arc::clone(&self.coming);
        cx.ui.picture_then(still, cells, move |picture| {
            #[cfg(test)]
            drop(coming);
            Box::new(said(picture))
        });
    }

    fn there<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, number: u64, seen: Seen) {
        let Content::Media(stage) = &mut self.content else { return };
        if number <= stage.number {
            return;
        }
        stage.number = number;
        (stage.picture, stage.look) = (Some(seen.picture), Some(seen.look));
        (stage.fit, stage.is_small) = (seen.fit, seen.is_small);
        self.go_over(cx);
        cx.ui.repaint();
    }

    /// Says what is known of the file on the screen.
    fn told<A: App>(&self, cx: &mut Cx<'_, A, PreviewEvent>) {
        if let Some(facts) = self.facts.as_ref().filter(|_| self.left.is_none()) {
            cx.ui.emit(PreviewEvent::Shown(facts.clone()));
        }
    }

    /// Puts what a look at the file found on the screen.
    fn place<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, looked: Looked) {
        let facts = self.facts.replace(looked.facts);
        let mut small = None;
        let content = match looked.body {
            Body::Paper { paper, contents, unread, small } => {
                let left = self.leave(cx, facts);
                self.place_paper(cx, paper, contents, unread, small);
                self.left = left;
                return self.told(cx);
            }
            Body::Nothing(why) => Content::Words(why.to_owned()),
            Body::Prose(document) => Content::Prose(Prose::new(document)),
            Body::Text { text, language, whole } => {
                let wraps = language.is_none();
                let mut code = Code::new(text, language);
                code.whole = whole;
                code.set_wrap(wraps);
                Content::Code(code)
            }
            Body::Media { format, small: thumb } => {
                small = thumb;
                Content::Media(Stage::new(format, self.pictures))
            }
        };
        let left = matches!(content, Content::Media(_)).then(|| self.leave(cx, facts)).flatten();
        self.set_content(cx, content);
        self.left = left;
        if let Some(thumb) = small {
            let (width, height) = (thumb.size.w.into(), thumb.size.h.into());
            self.bring(cx, thumb.still(), Look { width, height, rate: None, tiles: None }, None);
        }
        self.told(cx);
    }

    /// What is on the screen, if it is to be seen until there is a picture of the next file.
    fn leave<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        facts: Option<Facts>,
    ) -> Option<Left> {
        if self.left.is_some() {
            return self.left.take();
        }
        self.zoom = self.next_zoom();
        let mut content = std::mem::replace(&mut self.content, Content::None);
        match &mut content {
            Content::None => return None,
            Content::Media(stage) => stage.stop(),
            Content::Pages(pages) => pages.leave_off(),
            _ => {}
        }
        Some(Left { facts, content, reading: self.lay_aside(cx) })
    }

    /// Puts `left` in the place of what is to come, and the other way round.
    fn swap(&mut self, left: &mut Left) {
        std::mem::swap(&mut self.facts, &mut left.facts);
        std::mem::swap(&mut self.content, &mut left.content);
        std::mem::swap(&mut self.reading, &mut left.reading);
    }

    /// Puts what is new of the file in the place of what is on the screen of it.
    fn renew<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, looked: Looked)
    where
        A::Msg: Send,
    {
        let before = self.facts.as_ref().map_or(0, |facts| facts.size);
        let Looked { facts, body } = looked;
        match (&mut self.content, body) {
            (Content::Code(code), Body::Text { text, whole, .. }) => {
                // a long one is there to its end already: that stays until the new end is read
                let cut = code.whole && !whole;
                self.facts = Some(facts);
                if cut {
                    code.whole = false;
                } else {
                    self.grown(cx, text, whole);
                }
            }
            (Content::Prose(prose), Body::Prose(document)) => {
                prose.replace(document);
                self.facts = Some(facts);
                self.told(cx);
            }
            (Content::Media(stage), Body::Media { format, small }) if stage.format == format => {
                let plays = stage.run().map(Run::standing).is_some_and(|now| !now.over);
                if plays && facts.size > before {
                    let content = self.facts.take().map(|facts| facts.content);
                    self.facts = Some(Facts { content: content.unwrap_or_default(), ..facts });
                    return self.told(cx);
                }
                self.place(cx, Looked { facts, body: Body::Media { format, small } });
            }
            (_, Body::Paper { paper, contents, unread, .. }) if self.reading.is_some() => {
                self.facts = Some(facts);
                self.renew_paper(cx, paper, contents, unread);
                self.told(cx);
            }
            (_, body) => self.place(cx, Looked { facts, body }),
        }
    }

    /// Takes in more of the text on the screen.
    fn grown<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, text: Arc<Text>, whole: bool)
    where
        A::Msg: Send,
    {
        if let Content::Code(code) = &mut self.content {
            code.grow(text);
            code.whole = whole;
        }
        if self.find.is_some() {
            self.look_for(cx);
        }
        self.told(cx);
    }

    fn looked<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, looked: Looked)
    where
        A::Msg: Send,
    {
        let same = |facts: &Facts| {
            let new = &looked.facts;
            (&facts.path, facts.size, facts.modified) == (&new.path, new.size, new.modified)
        };
        if !self.facts.as_ref().is_some_and(same) {
            if self.is_shown() {
                self.renew(cx, looked);
            } else {
                self.place(cx, looked);
                self.wait(cx);
            }
        }
        match &self.content {
            Content::Code(code) if !code.whole => {
                let Some(path) = self.path.clone() else { return };
                self.start(cx, move |cancel| Answer::Rest(load::rest(&path, cancel)));
            }
            Content::Media(_) if !self.hurried => self.decode(cx),
            _ => {}
        }
    }

    fn room<A: App>(&self, cx: &Cx<'_, A, PreviewEvent>) -> Room {
        let rect = cx.ui.rect();
        Room {
            cells: margins(self.areas(Size::new(rect.w, rect.h)).content),
            cell: cx.ui.cell_pixels(),
            stills: !self.plays,
        }
    }

    /// Opens what a decoder is needed for, decodes it for the room there is now, or lets it
    /// play: whatever is still to be done.
    fn decode<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        let room = self.room(cx);
        let plays = self.plays;
        let (Content::Media(stage), Some(path)) = (&mut self.content, self.path.clone()) else {
            return;
        };
        // without a place yet it comes once it has one
        if room.cells.w < 1 || room.cells.h < 1 {
            return;
        }
        if let (Some((look, _)), Some((_, run))) = (stage.moving(), &stage.run) {
            let can = cx.ui.pictures_can();
            let fit = fitted(&look, room.cells, room.cell, Some(can.video));
            run.refit(fit);
            (stage.fit, stage.asked) = (Some(fit), Some(fit));
            return;
        }
        if plays && stage.run.is_none() && stage.plays() {
            self.play(cx);
        }
        let Content::Media(stage) = &mut self.content else { return };
        if stage.moving().is_some() && plays {
            return;
        }
        let look = stage.info.as_ref().and_then(|info| info.picture);
        let fit = look.map(|look| fitted(&look, room.cells, room.cell, None));
        if stage.info.is_some() && (look.is_none() || fit == stage.asked) {
            return;
        }
        let (format, known) = (stage.format, stage.info.clone());
        self.start(cx, move |cancel| Answer::Opened(open(&path, format, known, room, cancel)));
    }

    /// Takes in what a job found when it opened the file.
    fn open_up<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, Opened { info, still }: Opened)
    where
        A::Msg: Send,
    {
        let Content::Media(stage) = &mut self.content else { return };
        let look = info.picture;
        let still = still.zip(look);
        if let Some(((fit, _), _)) = &still {
            stage.asked = Some(*fit);
        }
        if let Some(facts) = &mut self.facts {
            facts.content = said(&info);
        }
        stage.info = Some(info);
        if let Some(((fit, pixels), look)) = still {
            self.bring(cx, Still::pixels(fit.pixels, Pixels::Rgba, pixels), look, Some(fit));
        }
        // a song without a cover, or a terminal without pictures: this is all there will be
        if look.is_none() || cx.ui.pictures_can().colors == Colors::None {
            self.go_over(cx);
        }
        self.told(cx);
    }

    // ---- playing ---------------------------------------------------------------------------

    /// Lets the video or the sound begin.
    fn play<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        let Room { cells, cell, .. } = self.room(cx);
        let can = cx.ui.pictures_can();
        let (Content::Media(stage), Some(path)) = (&mut self.content, self.path.clone()) else {
            return;
        };
        let has_sound = stage.info.as_ref().is_some_and(|info| info.sound);
        let mut screen = None;
        if let Some((look, rate)) = stage.moving().filter(|_| can.colors != Colors::None) {
            let fit = fitted(&look, cells, cell, Some(can.video));
            let (picture, frames) = cx.ui.video(fit.pixels, Pixels::Rgba);
            stage.coming = Some((picture, fit));
            screen = Some(Screen { frames, rate: rate.min(f64::from(can.rate.max(1))) });
        }
        if screen.is_none() && !has_sound {
            return;
        }
        let fit = stage.coming.as_ref().map(|(_, fit)| *fit);
        let run = Arc::new(Run::new(fit, has_sound, 0.0, false));
        run.set_volume(self.volume, self.muted);
        self.search_turn += 1;
        let number = self.search_turn;
        stage.run = Some((number, Arc::clone(&run)));
        let source = Source { path, format: stage.format };
        let (me, sender, players) = (cx.ui.me(), cx.ui.sender(), self.players);
        _ = cx.ui.spawn(move |_| {
            let say = |note| sender.to(me, Said::Playing(number, Ok(note)));
            let end = run.play(&source, screen, players, &say);
            Box::new(Said::Playing(number, end.map(|()| Note::Changed)))
        });
        self.keep_time(cx);
    }

    /// The time is painted for as long as it goes on.
    fn keep_time<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) {
        let goes = match &self.content {
            Content::Media(stage) if stage.has_bar() => {
                stage.run().map(Run::standing).is_some_and(|now| !now.paused && !now.over)
            }
            _ => false,
        };
        if goes && self.clock.is_none() {
            self.clock = Some(cx.ui.every(CLOCK, TIME));
        } else if !goes && let Some(timer) = self.clock.take() {
            cx.ui.cancel(timer);
        }
    }

    fn toggle<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) -> bool
    where
        A::Msg: Send,
    {
        match &self.content {
            Content::Media(stage) if stage.run().is_some() => stage.run().map(Run::toggle),
            Content::Media(stage) if stage.plays() => {
                self.play(cx);
                None
            }
            _ => return false,
        };
        self.keep_time(cx);
        true
    }

    fn playing<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        number: u64,
        note: Result<Note, Failed>,
    ) {
        let Content::Media(stage) = &mut self.content else { return };
        if stage.run.as_ref().map(|(number, _)| *number) != Some(number) {
            return;
        }
        match note {
            Ok(Note::Seen) => {
                if let Some((picture, fit)) = stage.coming.take() {
                    stage.look = stage.info.as_ref().and_then(|info| info.picture);
                    (stage.picture, stage.fit) = (Some(picture), Some(fit));
                    stage.is_small = false;
                    // the small one may still be on its way
                    (stage.asked, stage.number) = (Some(fit), self.pictures);
                    self.go_over(cx);
                }
            }
            Ok(Note::Changed) => {}
            Err(failed) => return self.fail(cx, &failed),
        }
        self.keep_time(cx);
    }

    /// The keys of what plays.
    fn media_key<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool
    where
        A::Msg: Send,
    {
        let Content::Media(stage) = &self.content else { return false };
        if !stage.plays() {
            return false;
        }
        match key.key {
            Key::Enter => return self.toggle(cx),
            Key::Left | Key::Right if key.shift && stage.has_bar() => {
                let by = if key.key == Key::Left { -LEAP } else { LEAP };
                if let Some(run) = stage.run() {
                    stage.seek(run.standing().at + by);
                }
            }
            Key::Char => match key.ch {
                'p' => return self.toggle(cx),
                'm' => self.set_volume(self.volume, self.muted),
                '+' | '=' => self.set_volume(self.volume + LOUDER, true),
                '-' => self.set_volume(self.volume - LOUDER, true),
                _ => return false,
            },
            _ => return false,
        }
        self.keep_time(cx);
        true
    }

    // ---- finding ---------------------------------------------------------------------------

    fn open_find<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) -> bool
    where
        A::Msg: Send,
    {
        let is_text =
            matches!(self.content, Content::Code(_) | Content::Prose(_) | Content::Pages(_));
        if is_text {
            self.find.get_or_insert_default().select_all();
            self.need_words(cx);
        }
        is_text
    }

    /// Looks for the words in the field.
    fn look_for<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        self.search.cancel();
        self.search_turn += 1;
        let words = self.find.as_ref().map_or(String::new(), |find| find.words().to_owned());
        match &mut self.content {
            Content::Prose(prose) => prose.find(&words),
            Content::Code(code) if words.is_empty() => {
                self.searching = false;
                code.set_matches(Vec::new());
            }
            Content::Code(code) => {
                self.searching = true;
                let (text, turn) = (Arc::clone(code.text()), self.search_turn);
                self.search = cx.ui.spawn(move |cancel| {
                    let stop = || cancel.is_cancelled();
                    let found = code::find(&text, &words, find::MOST, stop);
                    Box::new(Said::Found(turn, Found::Lines(found)))
                });
            }
            Content::Pages(pages) => {
                self.searching = !words.is_empty();
                match pages.words() {
                    _ if words.is_empty() => pages.set_found(Vec::new()),
                    // it goes on once they are read
                    None => self.need_words(cx),
                    Some(all) => {
                        let (all, turn) = (Arc::clone(all), self.search_turn);
                        self.search = cx.ui.spawn(move |_| {
                            let found = all.find(&words, find::MOST);
                            Box::new(Said::Found(turn, Found::Words(found)))
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn find_key<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool
    where
        A::Msg: Send,
    {
        let Some(find) = &mut self.find else { return false };
        match find.key(key) {
            Typed::Ignored => return false,
            Typed::Used => {}
            Typed::Words => self.look_for(cx),
            Typed::Go(by) => match &mut self.content {
                Content::Code(code) => code.next_match(by),
                Content::Prose(prose) => prose.next_found(by),
                Content::Pages(pages) => pages.next_found(by),
                _ => {}
            },
            Typed::Paste => {
                if let Some(text) = cx.ui.read_clipboard()
                    && self.find.as_mut().is_some_and(|find| find.insert(&text))
                {
                    self.look_for(cx);
                }
            }
            Typed::Cut(text) => {
                cx.ui.copy_silently(&text);
                self.look_for(cx);
            }
            Typed::Close => {
                self.find = None;
                self.look_for(cx);
            }
        }
        true
    }

    // ---- painting --------------------------------------------------------------------------

    /// Where in its content it is, for the end of the caption.
    fn position(&self, size: Size) -> Option<String> {
        if self.reading.is_some() {
            // the row under it says so, if there is one
            let rows = self.areas(size).foot.filter(|_| self.find.is_none());
            return self.place_in_paper().filter(|_| rows.is_none());
        }
        let percent = match &self.content {
            Content::Code(code) => code.rows().percent(),
            Content::Prose(prose) => prose.rows().percent(),
            Content::Media(stage) if !stage.has_bar() => {
                return stage
                    .run()
                    .filter(|run| run.standing().paused)
                    .map(|_| "paused".to_owned());
            }
            _ => None,
        };
        percent.map(|percent| format!("{percent} %"))
    }

    fn paint_caption(&self, canvas: &mut Canvas<'_>) {
        let facts = self.facts();
        let shown = facts.map(|facts| &facts.path).or(self.path.as_ref());
        let Some(path) = shown else { return };
        let bg = canvas.color(ThemeRole::PanelBg);
        let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
        let mut right = canvas.width() - 1;
        if let Some(position) = self.position(Size::new(canvas.width(), canvas.height())) {
            right -= canvas.text_right(0, &position, dim, 1) + 2;
        }
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let style = TextStyle { fg: canvas.color(ThemeRole::Text), bold: true, ..dim };
        let mut left = 1;
        if let Some(facts) = self.facts.as_ref().filter(|_| right > 12) {
            let is_code = matches!(&self.content, Content::Code(code) if code.is_code());
            let (sign, letter) = facts.kind.mark(is_code);
            let mark = Part::Mark { sign, ink: dim.fg, ground: bg };
            canvas.part(mark, Rect::new(left, 0, 2, 1), PartState::default());
            canvas.text(left, 0, letter, dim);
            left += 3;
        }
        let x = left + canvas.text_fit(left, 0, (right - left).max(0), &name, style) + 2;
        // a song has all of it written beside its cover
        let is_song = matches!(&self.content, Content::Media(stage) if stage.is_song());
        let known = facts.filter(|_| !is_song);
        let content = known.map_or_else(String::new, |facts| facts.content.join(" · "));
        if x + width::of_text(&content).min(8) <= right {
            canvas.text_fit(x, 0, right - x, &content, dim);
        }
        if canvas.height() >= SPACIOUS
            && let (Some(detail), Some(facts)) = (self.detail, facts)
        {
            canvas.text_fit(left, 1, canvas.width() - left - 1, &detail(facts), dim);
        }
    }

    /// Paints the file whose content it has.
    fn paint_shown(&mut self, graphics: Graphics, canvas: &mut Canvas<'_>) {
        let bg = canvas.color(ThemeRole::PanelBg);
        canvas.fill(bg);
        if self.caption {
            self.paint_caption(canvas);
        }
        let Areas { list, content: area, foot } =
            self.areas(Size::new(canvas.width(), canvas.height()));
        if area.h < 1 || area.w < 4 {
            return;
        }
        match &mut self.content {
            Content::None => {}
            Content::Words(words) => {
                let style = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
                canvas.text_centered(area.y + area.h / 2, words, style);
            }
            Content::Code(code) => code.paint(canvas, area, bg),
            Content::Prose(prose) => prose.paint(canvas, area, bg),
            Content::Media(stage) => {
                stage.top = self.caption && self.detail.is_some();
                stage.paint(canvas, area, graphics.colors, graphics.cell);
                if let Some(y) = foot {
                    stage.paint_bar(canvas, y, self.volume, self.muted);
                }
            }
            Content::Pages(pages) => pages.paint(canvas, bg),
        }
        self.paint_reading(canvas, list, foot.filter(|_| self.find.is_none()));
        if let (Some(find), Some(y)) = (&mut self.find, foot) {
            let found = match &self.content {
                Content::Code(code) => (!self.searching).then(|| code.matches()),
                Content::Prose(prose) => Some(prose.found()),
                Content::Pages(pages) => (!self.searching).then(|| pages.found()),
                _ => None,
            };
            find.paint(canvas, y, found);
        }
    }

    /// The rows of the caption and the gap under it.
    fn top(&self, size: Size) -> i32 {
        let spacious = size.h >= SPACIOUS;
        let detailed = spacious && self.detail.is_some();
        if self.caption { 1 + i32::from(spacious) + i32::from(detailed) } else { 0 }
    }

    /// Where the content goes in a preview of this size, and the row of what is under it.
    fn areas(&self, size: Size) -> Areas {
        if let Some(reading) = &self.reading {
            return self.paper_areas(size, reading.columns(size.w));
        }
        let (spacious, top) = (size.h >= SPACIOUS, self.top(size));
        let bar = matches!(&self.content, Content::Media(stage) if stage.has_bar());
        let foot = (self.find.is_some() || bar) && size.h > top + 2;
        // what plays keeps a free row over its bar, as it has one under the caption
        let under = i32::from(foot) + i32::from(foot && bar && spacious);
        Areas {
            list: None,
            content: Rect::new(0, top, size.w, (size.h - top - under).max(0)),
            foot: foot.then_some(size.h - 1),
        }
    }

    /// The same for a paper, with `columns` for the list of its chapters.
    fn paper_areas(&self, size: Size, columns: i32) -> Areas {
        let top = self.top(size);
        let foot = size.h > top + 2;
        let high = (size.h - top - i32::from(foot)).max(0);
        Areas {
            list: (columns > 0).then_some(Rect::new(0, top, columns, high)),
            content: Rect::new(columns, top, size.w - columns, high),
            foot: foot.then_some(size.h - 1),
        }
    }
}

/// From this height on the caption has a gap under it, and its second line.
const SPACIOUS: i32 = 12;

struct Areas {
    /// Of the chapters, beside the content.
    list: Option<Rect>,
    content: Rect,
    foot: Option<i32>,
}

/// `most` is what the terminal can take of a video.
fn fitted(look: &Look, room: Size, cell: Size, most: Option<Size>) -> Fit {
    media::fit(look, natural(look, room, cell), cell, most)
}

fn open(
    path: &Path,
    format: Format,
    known: Option<Info>,
    room: Room,
    cancel: &Cancel,
) -> Result<Opened, Failed> {
    let info = match known {
        Some(info) => info,
        None => media::probe(path, format, cancel)?,
    };
    let Some(look) = info.picture.filter(|look| look.rate.is_none() || room.stills) else {
        return Ok(Opened { info, still: None });
    };
    let fit = fitted(&look, room.cells, room.cell, None);
    // many a video begins in black
    let later = look.rate.is_some() && info.length.is_some_and(|length| length > 6.0);
    let pixels = media::still(path, format, &look, fit, if later { 3.0 } else { 0.0 }, cancel)?;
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

impl<A: App> Widget<A> for Preview
where
    A::Msg: Send,
{
    type Event = PreviewEvent;

    fn flags(&self) -> Flags {
        Flags { focusable: true, captures_mouse: true, ..Flags::default() }
    }

    fn prepare(&mut self, cx: &mut Cx<'_, A, PreviewEvent>) {
        self.turn_pages(cx);
    }

    fn paint(&mut self, cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let mut left = self.left.take();
        if let Some(left) = &mut left {
            self.swap(left);
        }
        self.paint_shown(cx.graphics(), canvas);
        if let Some(left) = &mut left {
            self.swap(left);
        }
        self.left = left;
    }

    fn watch(&self, cx: &View<'_, A>) -> u64 {
        let graphics = cx.graphics();
        (graphics.cell.w as u64) << 32 | (graphics.cell.h as u64) << 2 | graphics.colors as u64
    }

    fn key(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool {
        if self.find.is_some() && self.find_key(cx, key) {
            return true;
        }
        if self.reading_key(cx, key) {
            return true;
        }
        let arrows = !self.steps;
        let used = match &mut self.content {
            Content::Code(code) => code.key(key, arrows),
            Content::Prose(prose) => prose.key(key, arrows),
            Content::Pages(pages) => pages.key(key, arrows),
            _ => !key.ctrl && !key.alt && self.media_key(cx, key),
        };
        if used {
            return true;
        }
        if key.is_ctrl('f') {
            return self.open_find(cx);
        }
        if key.ctrl || key.alt {
            return false;
        }
        let event = match key.key {
            Key::Up | Key::Left if self.steps => PreviewEvent::Step(-1),
            Key::Down | Key::Right if self.steps => PreviewEvent::Step(1),
            Key::Space | Key::Escape => PreviewEvent::Close,
            Key::Char if key.ch == 'q' => PreviewEvent::Quit,
            Key::Char if key.ch == '/' => return self.open_find(cx),
            _ => return false,
        };
        cx.ui.emit(event);
        true
    }

    fn paste(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, text: &str) -> bool {
        let Some(find) = &mut self.find else { return false };
        if find.insert(text) {
            self.look_for(cx);
        }
        true
    }

    fn mouse(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, event: &MouseEvent) -> bool {
        if event.ctrl && matches!(event.kind, MouseKind::WheelUp | MouseKind::WheelDown) {
            // the terminal's, for its letters
            return false;
        }
        let rect = cx.ui.rect();
        let (origin, cell) = (Point::new(rect.x, rect.y), cx.ui.cell_pixels());
        if let Some(find) = &mut self.find
            && event.kind == MouseKind::Press
            && event.button == 0
            && event.y == rect.bottom() - 1
        {
            find.press(Point::new(event.x - origin.x, 0));
            return true;
        }
        if self.reading_mouse(cx, event, Point::new(event.x - origin.x, event.y - origin.y)) {
            return true;
        }
        let pointed = match &mut self.content {
            Content::Code(code) => return code.mouse(event, origin, cell.h),
            Content::Prose(prose) => return prose.mouse(event, origin, cell.h),
            Content::Media(stage) => stage.mouse(event, origin, cell),
            Content::Pages(pages) => {
                let used = pages.mouse(event, origin, cell);
                if pages.needs_words() {
                    self.need_words(cx);
                }
                return used;
            }
            _ => return false,
        };
        match pointed {
            Pointed::Nothing => return false,
            Pointed::Done => {}
            Pointed::Toggle => return self.toggle(cx),
            Pointed::Mute => self.set_volume(self.volume, self.muted),
            Pointed::Louder(by) => self.set_volume(self.volume + by, true),
        }
        self.keep_time(cx);
        true
    }

    fn double_click(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>, at: Point) {
        match &mut self.content {
            Content::Code(code) => code.select_word(at),
            Content::Pages(pages) => pages.select_word(at),
            _ => {}
        }
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, _to: WidgetId) {
        if self.pointer_left_list() {
            cx.ui.repaint();
        }
    }

    fn select_all(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>) -> bool {
        if let Some(find) = &mut self.find {
            find.select_all();
            return true;
        }
        match &mut self.content {
            Content::Code(code) => code.select_all(),
            Content::Pages(pages) => pages.select_all(),
            _ => false,
        }
    }

    fn selected_text<'a>(&'a self, _view: &View<'a, A>) -> Option<Cow<'a, str>> {
        if let Some(selected) = self.find.as_ref().and_then(Find::selected_text) {
            return Some(selected.into());
        }
        match &self.content {
            Content::Code(code) => code.selected_text(),
            Content::Pages(pages) => pages.selected_text().map(Cow::Owned),
            _ => None,
        }
    }

    fn scrollable(&self, _cx: &View<'_, A>) -> bool {
        match &self.content {
            Content::Code(code) => code.rows().is_long(),
            Content::Prose(prose) => prose.rows().is_long(),
            Content::Pages(pages) => pages.rows().is_long(),
            _ => false,
        }
    }

    fn tick(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: u32, _cycle: i64) {
        match key {
            SETTLED => {
                self.settling = None;
                if std::mem::take(&mut self.hurried) && self.is_shown() && !self.busy {
                    self.decode(cx);
                }
                self.make_ready(cx);
            }
            READING => {
                self.waited();
                self.need_words(cx);
            }
            RESIZED => {
                self.refit = None;
                // what is ready was made for another room
                self.near.clear();
                cx.ui.repaint();
                if self.is_shown() && !self.busy {
                    self.decode(cx);
                }
            }
            LEFT => {
                self.leaving = None;
                self.go_over(cx);
            }
            _ => self.keep_time(cx),
        }
    }

    fn resized(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, _from: Rect, _to: Rect) {
        if let Some(timer) = self.refit.take() {
            cx.ui.cancel(timer);
        }
        if matches!(self.content, Content::Media(_) | Content::Pages(_)) {
            self.refit = Some(cx.ui.after(RESIZED, REFIT));
        }
    }

    fn received(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, what: Box<dyn Any + Send>) {
        let Ok(said) = what.downcast::<Said>() else { return };
        let answer = match *said {
            Said::Job(turn, answer) if turn == self.turn => answer,
            Said::Job(..) => return,
            Said::Found(turn, found) => {
                if turn != self.search_turn {
                    return;
                }
                self.searching = false;
                match (&mut self.content, found) {
                    (Content::Code(code), Found::Lines(found)) => code.set_matches(found),
                    (Content::Pages(pages), Found::Words(found)) => pages.set_found(found),
                    _ => {}
                }
                return;
            }
            Said::Read(part, read) => {
                if part == self.part {
                    self.was_read(cx, read);
                }
                return;
            }
            Said::Playing(number, note) => return self.playing(cx, number, note),
            Said::There(number, seen) => return self.there(cx, number, seen),
            Said::Near(path, near) => {
                if self.prepared.as_ref() != Some(&path) {
                    return;
                }
                self.prepared = None;
                match near {
                    Some(near) => self.near.push(*near),
                    // it can't be read, and is not to be tried for ever
                    None => self.likely.retain(|likely| *likely != path),
                }
                return self.make_ready(cx);
            }
        };
        self.busy = false;
        let failed = match answer {
            Answer::Looked(Ok(looked)) => {
                self.looked(cx, *looked);
                None
            }
            Answer::Rest(Ok((text, content))) => {
                if let Some(facts) = &mut self.facts {
                    facts.content = content;
                }
                self.grown(cx, Arc::new(text), true);
                None
            }
            Answer::Opened(Ok(opened)) => {
                self.open_up(cx, opened);
                self.decode(cx);
                None
            }
            Answer::Looked(Err(failed)) => {
                // what is on the screen is another file
                self.facts = None;
                Some(failed)
            }
            // what there is of the text stays
            Answer::Rest(Err(_)) => None,
            Answer::Opened(Err(failed)) => Some(failed),
        };
        if let Some(failed) = failed.filter(|failed| *failed != Failed::Cancelled) {
            self.fail(cx, &failed);
        }
        if self.stale && !self.busy {
            self.look_again(cx);
        }
        self.make_ready(cx);
    }
}

#[cfg(test)]
mod tests;
