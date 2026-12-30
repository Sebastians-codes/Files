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
use qxtui::terminal::{Key, KeyEvent, MouseEvent, MouseKind};
use qxtui::{Point, Rect, Size};

use super::code::{self, Code, Match};
use super::find::{self, Find, Typed};
use super::kind::{Format, Kind};
use super::load::{self, Body, Looked};
use super::media::{self, Fit, Info, Look};
use super::play::{Note, PLAYERS, Player, Run, Screen, Source};
use super::prose::Prose;
use super::stage::{LOUDER, Pointed, Stage, clock, margins, natural};
use super::text::Text;
use super::thumbs::{Edge, Thumbs};
use super::tool::Failed;

/// Somebody who walks on within this time doesn't want the file decoded.
const SETTLE: Duration = Duration::from_millis(60);
/// How long the room has to keep its size before a picture is decoded for it.
const REFIT: Duration = Duration::from_millis(150);
/// How long the file before stays when nothing can be shown of the next one yet, counted from
/// when it is known what that is: until then there is nothing to go over to.
const STAYS: Duration = Duration::from_millis(500);
/// How often the time of what plays is painted.
const TIME: Duration = Duration::from_millis(100);
/// How far an arrow goes in something that plays, in seconds.
const LEAP: f64 = 5.0;
/// How many files are kept ready at most.
const AHEAD: usize = 4;

const SETTLED: u32 = 0;
const RESIZED: u32 = 1;
const CLOCK: u32 = 2;
const LEFT: u32 = 3;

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
    find: Option<Find>,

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
}

enum Content {
    None,
    /// Why there is nothing else.
    Words(String),
    Code(Code),
    Prose(Prose),
    Media(Stage),
}

/// A file made ready before it is asked for.
struct Near {
    path: PathBuf,
    looked: Looked,
    opened: Option<Opened>,
}

struct Opened {
    info: Info,
    /// Its picture's pixels, if they were wanted.
    still: Option<(Fit, Vec<u8>)>,
}

enum Said {
    /// What the job of this turn found.
    Job(u64, Answer),
    Found(u64, Vec<Match>),
    /// Of the run with this number.
    Playing(u64, Result<Note, Failed>),
    Near(PathBuf, Option<Box<Near>>),
    /// The terminal has the picture with this number.
    There(u64, Seen),
}

struct Seen {
    picture: Picture,
    look: Look,
    /// What it was decoded for; `None` for the small one.
    fit: Option<Fit>,
    is_small: bool,
}

enum Answer {
    Looked(Result<Looked, Failed>),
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
            find: None,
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
    /// milliseconds, and for half a second at most when it takes a decoder longer; asked again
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
            let Near { mut looked, opened, .. } = self.near.swap_remove(at);
            if let (Body::Media { small, .. }, Some(Opened { still: Some(_), .. })) =
                (&mut looked.body, &opened)
            {
                *small = None;
            }
            self.place(cx, looked);
            self.wait(cx);
            if let Some(opened) = opened {
                self.open_up(cx, opened);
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
        self.start(cx, move |_| Answer::Looked(load::look(&path, &types, &thumbs)));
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
        self.prepare(cx);
    }

    fn leave_off_preparing(&mut self) {
        // a job given up answers nothing
        self.preparing.cancel();
        self.prepared = None;
    }

    /// Makes the next of the likely files ready, unless something is to do for this one.
    fn prepare<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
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
        self.prepared = Some(path.clone());
        self.preparing = cx.ui.spawn(move |cancel| {
            let near = load::look(&path, &types, &thumbs).ok().map(|looked| {
                let opened = match looked.body {
                    Body::Media { format, .. } if room.cells.w > 0 && room.cells.h > 0 => {
                        open(&path, format, None, room, cancel).ok()
                    }
                    _ => None,
                };
                Box::new(Near { path: path.clone(), looked, opened })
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

    /// The content on the screen.
    fn seen(&self) -> &Content {
        self.left.as_ref().map_or(&self.content, |left| &left.content)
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
        let timers = [self.clock.take(), self.refit.take(), self.leaving.take()];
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
        cx.ui.picture_then(still, move |picture| {
            Box::new(Said::There(number, Seen { picture, look, fit, is_small }))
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
        let left = matches!(content, Content::Media(_)).then(|| self.leave(facts)).flatten();
        self.set_content(cx, content);
        self.left = left;
        if let Some(thumb) = small {
            let (width, height) = (thumb.size.w.into(), thumb.size.h.into());
            self.bring(cx, thumb.still(), Look { width, height, rate: None, tiles: None }, None);
        }
        self.told(cx);
    }

    /// What is on the screen, if it is to be seen until there is a picture of the next file.
    fn leave(&mut self, facts: Option<Facts>) -> Option<Left> {
        if self.left.is_some() {
            return self.left.take();
        }
        let mut content = std::mem::replace(&mut self.content, Content::None);
        match &mut content {
            Content::None => return None,
            Content::Media(stage) => stage.stop(),
            _ => {}
        }
        Some(Left { facts, content })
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
            cells: margins(self.areas(&self.content, Size::new(rect.w, rect.h)).content),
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

    fn open_find(&mut self) -> bool {
        let is_text = matches!(self.content, Content::Code(_) | Content::Prose(_));
        if is_text {
            self.find.get_or_insert_default().select_all();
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
                    Box::new(Said::Found(turn, code::find(&text, &words, find::MOST, stop)))
                });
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
    fn position(&self) -> Option<String> {
        let percent = match self.seen() {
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
        if let Some(position) = self.position() {
            right -= canvas.text_right(0, &position, dim, 1) + 2;
        }
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let style = TextStyle { fg: canvas.color(ThemeRole::Text), bold: true, ..dim };
        let x = 1 + canvas.text_fit(1, 0, (right - 1).max(0), &name, style) + 2;
        // a song has all of it written beside its cover
        let is_song = matches!(self.seen(), Content::Media(stage) if stage.is_song());
        let known = facts.filter(|_| !is_song);
        let content = known.map_or_else(String::new, |facts| facts.content.join(" · "));
        if x + width::of_text(&content).min(8) <= right {
            canvas.text_fit(x, 0, right - x, &content, dim);
        }
        if canvas.height() >= SPACIOUS
            && let (Some(detail), Some(facts)) = (self.detail, facts)
        {
            canvas.text_fit(1, 1, canvas.width() - 2, &detail(facts), dim);
        }
    }

    /// Where the content goes in a preview of this size, and the row of what is under it.
    fn areas(&self, content: &Content, size: Size) -> Areas {
        let spacious = size.h >= SPACIOUS;
        let detailed = spacious && self.detail.is_some();
        let top = if self.caption { 1 + i32::from(spacious) + i32::from(detailed) } else { 0 };
        let bar = matches!(content, Content::Media(stage) if stage.has_bar());
        let foot = (self.find.is_some() || bar) && size.h > top + 2;
        // what plays keeps a free row over its bar, as it has one under the caption
        let under = i32::from(foot) + i32::from(foot && bar && spacious);
        Areas {
            content: Rect::new(0, top, size.w, (size.h - top - under).max(0)),
            foot: foot.then_some(size.h - 1),
        }
    }
}

/// From this height on the caption has a gap under it, and its second line.
const SPACIOUS: i32 = 12;

struct Areas {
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

    fn paint(&mut self, cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let bg = canvas.color(ThemeRole::PanelBg);
        canvas.fill(bg);
        if self.caption {
            self.paint_caption(canvas);
        }
        let size = Size::new(canvas.width(), canvas.height());
        let Areas { content: area, foot } = self.areas(self.seen(), size);
        if area.h < 1 || area.w < 4 {
            return;
        }
        match self.left.as_mut().map_or(&mut self.content, |left| &mut left.content) {
            Content::None => {}
            Content::Words(words) => {
                let style = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
                canvas.text_centered(area.y + area.h / 2, words, style);
            }
            Content::Code(code) => code.paint(canvas, area, bg),
            Content::Prose(prose) => prose.paint(canvas, area, bg),
            Content::Media(stage) => {
                let graphics = cx.graphics();
                stage.top = self.caption && self.detail.is_some();
                stage.paint(canvas, area, graphics.colors, graphics.cell);
                if let Some(y) = foot {
                    stage.paint_bar(canvas, y, self.volume, self.muted);
                }
            }
        }
        if let (Some(find), Some(y)) = (&mut self.find, foot) {
            let found = match &self.content {
                Content::Code(code) => (!self.searching).then(|| code.matches()),
                Content::Prose(prose) => Some(prose.found()),
                _ => None,
            };
            find.paint(canvas, y, found);
        }
    }

    fn watch(&self, cx: &View<'_, A>) -> u64 {
        let graphics = cx.graphics();
        let shows = u64::from(graphics.colors == Colors::None);
        (graphics.cell.w as u64) << 32 | (graphics.cell.h as u64) << 1 | shows
    }

    fn key(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool {
        if self.find.is_some() && self.find_key(cx, key) {
            return true;
        }
        let arrows = !self.steps;
        let used = match &mut self.content {
            Content::Code(code) => code.key(key, arrows),
            Content::Prose(prose) => prose.key(key, arrows),
            _ => !key.ctrl && !key.alt && self.media_key(cx, key),
        };
        if used {
            return true;
        }
        if key.is_ctrl('f') {
            return self.open_find();
        }
        if key.ctrl || key.alt {
            return false;
        }
        let event = match key.key {
            Key::Up | Key::Left if self.steps => PreviewEvent::Step(-1),
            Key::Down | Key::Right if self.steps => PreviewEvent::Step(1),
            Key::Space | Key::Escape => PreviewEvent::Close,
            Key::Char if key.ch == 'q' => PreviewEvent::Close,
            Key::Char if key.ch == '/' => return self.open_find(),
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
        let pointed = match &mut self.content {
            Content::Code(code) => return code.mouse(event, origin, cell.h),
            Content::Prose(prose) => return prose.mouse(event, origin, cell.h),
            Content::Media(stage) => stage.mouse(event, origin, cell),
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
        if let Content::Code(code) = &mut self.content {
            code.select_word(at);
        }
    }

    fn select_all(&mut self, _cx: &mut Cx<'_, A, PreviewEvent>) -> bool {
        if let Some(find) = &mut self.find {
            find.select_all();
            return true;
        }
        match &mut self.content {
            Content::Code(code) => code.select_all(),
            _ => false,
        }
    }

    fn selected_text<'a>(&'a self, _view: &View<'a, A>) -> Option<Cow<'a, str>> {
        if let Some(selected) = self.find.as_ref().and_then(Find::selected_text) {
            return Some(selected.into());
        }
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
                if std::mem::take(&mut self.hurried) && self.is_shown() && !self.busy {
                    self.decode(cx);
                }
                self.prepare(cx);
            }
            RESIZED => {
                self.refit = None;
                // what is ready was made for another room
                self.near.clear();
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
        if matches!(self.content, Content::Media(_)) {
            self.refit = Some(cx.ui.after(RESIZED, REFIT));
        }
    }

    fn received(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, what: Box<dyn Any + Send>) {
        let Ok(said) = what.downcast::<Said>() else { return };
        let answer = match *said {
            Said::Job(turn, answer) if turn == self.turn => answer,
            Said::Job(..) => return,
            Said::Found(turn, matches) => {
                if let Content::Code(code) = &mut self.content
                    && turn == self.search_turn
                {
                    self.searching = false;
                    code.set_matches(matches);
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
                return self.prepare(cx);
            }
        };
        self.busy = false;
        let failed = match answer {
            Answer::Looked(Ok(looked)) => {
                self.looked(cx, looked);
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
        self.prepare(cx);
    }
}

#[cfg(test)]
mod tests;
