//! How a picture, a video or a sound is laid out, and the bar under what plays.

use std::sync::Arc;

use qxtui::core::Picture;
use qxtui::core::canvas::{Canvas, Part, PartState, Sign};
use qxtui::core::theme::ThemeRole;
use qxtui::render::bar::Bar;
use qxtui::render::{TextStyle, width};
use qxtui::terminal::pictures::Colors;
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::{Point, Rect, Size};

use super::kind::Format;
use super::media::{self, Fit, Info, Look};
use super::play::{Run, Standing};

/// A wheel's step changes the volume by this much.
pub const LOUDER: i32 = 5;

pub struct Stage {
    pub format: Format,
    /// The picture stands at the top of its room, not in the middle of it.
    pub top: bool,
    /// Its shape; the small picture's until the file itself was opened.
    pub look: Option<Look>,
    pub info: Option<Info>,
    pub picture: Option<Picture>,
    /// What the picture was decoded for; `None` for the small one.
    pub fit: Option<Fit>,
    /// It is the small one of a larger, whose size isn't known yet.
    pub is_small: bool,
    /// What one was decoded for last, which may still be on its way to the terminal.
    pub asked: Option<Fit>,
    /// The number of the picture; one with a lower number comes too late.
    pub number: u64,
    /// The one that moves, until its first frame is there.
    pub coming: Option<(Picture, Fit)>,
    /// What plays, and its number.
    pub run: Option<(u64, Arc<Run>)>,
    /// What was painted last, for the pointer.
    pub(super) line: Rect,
    button: Rect,
    volume: Rect,
    image: Rect,
    /// The line is held; whether it goes on playing once it is let go.
    held: Option<bool>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Some((_, run)) = &self.run {
            run.stop();
        }
    }
}

/// What the pointer asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Pointed {
    /// Nothing more than was done already.
    Done,
    Toggle,
    Mute,
    /// By so much of 100.
    Louder(i32),
    /// Nothing of its own was hit.
    Nothing,
}

impl Stage {
    /// The pictures of it have higher numbers than `number`.
    pub fn new(format: Format, number: u64) -> Self {
        let nowhere = Rect::default();
        Self {
            format,
            top: false,
            look: None,
            info: None,
            picture: None,
            fit: None,
            is_small: false,
            asked: None,
            number,
            coming: None,
            run: None,
            line: nowhere,
            button: nowhere,
            volume: nowhere,
            image: nowhere,
            held: None,
        }
    }

    pub fn run(&self) -> Option<&Run> {
        self.run.as_ref().map(|(_, run)| &**run)
    }

    /// The picture, if it is one that moves.
    pub fn moving(&self) -> Option<(Look, f64)> {
        let look = self.info.as_ref()?.picture?;
        Some((look, look.rate?))
    }

    /// Whether there is anything to play.
    pub fn plays(&self) -> bool {
        self.moving().is_some() || self.info.as_ref().is_some_and(|info| info.sound)
    }

    /// Whether it has the bar: a GIF goes round by itself, and a line for that is only unrest.
    pub fn has_bar(&self) -> bool {
        self.format != Format::Gif && self.plays()
    }

    fn length(&self) -> Option<f64> {
        self.info.as_ref()?.length
    }

    /// Ends what plays, for it is only looked at until the next file is there: nothing of it
    /// changes any more.
    pub fn stop(&mut self) {
        if let Some((_, run)) = &self.run {
            let now = run.standing();
            self.held = Some(!now.paused && !now.over);
            run.stop();
        }
    }

    /// Goes to `to` seconds, a moment before the end at most.
    pub fn seek(&self, to: f64) {
        let last = self.length().map_or(f64::MAX, |length| (length - 0.1).max(0.0));
        if let Some(run) = self.run() {
            run.seek(to.clamp(0.0, last));
        }
    }

    // ---- painting --------------------------------------------------------------------------

    /// Paints it into `area`. `cell` is a cell's size in pixels.
    pub fn paint(&mut self, canvas: &mut Canvas<'_>, area: Rect, colors: Colors, cell: Size) {
        self.image = Rect::default();
        let bg = canvas.color(ThemeRole::PanelBg);
        if self.is_song() {
            let details = self.info.as_ref().map(|info| info.details.clone());
            return self.paint_song(canvas, area, &details.unwrap_or_default(), colors, cell);
        }
        if colors == Colors::None {
            let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
            canvas.text_centered(area.y + area.h / 2, "This terminal can't show pictures", dim);
            return;
        }
        // right under the name and details, whatever room is left below
        let room = margins(area);
        let takes = |look| takes(&look, self.is_small, room, cell).h.min(area.h);
        let high = self.look.map_or(area.h, takes);
        self.paint_picture(canvas, Rect { h: high, ..area }, room, cell);
    }

    /// The cells a picture is going to take in `area`.
    pub fn will_take(&self, look: &Look, is_small: bool, area: Rect, cell: Size) -> Size {
        let room = match &self.info {
            Some(info) if self.is_song() => {
                cover_room(area, words(&info.details).1, info.details.len() as i32, cell).1
            }
            _ => margins(area),
        };
        let none = room.w < 1 || room.h < 1;
        if none { Size::new(0, 0) } else { takes(look, is_small, room, cell) }
    }

    fn paint_picture(&mut self, canvas: &mut Canvas<'_>, area: Rect, room: Size, cell: Size) {
        let Some((look, picture)) = self.look.zip(self.picture.as_ref()) else { return };
        let cells = takes(&look, self.is_small, room, cell);
        let x = area.x + (area.w - cells.w) / 2;
        let y = if self.top { area.y } else { area.y + (area.h - cells.h) / 2 };
        self.image = Rect::new(x, y, cells.w, cells.h);
        let bg = canvas.color(ThemeRole::PanelBg);
        canvas.picture(self.image, picture.id(), area, bg);
    }

    /// Whether it is there to be heard, with a cover at most to look at.
    pub fn is_song(&self) -> bool {
        self.moving().is_none() && self.info.as_ref().is_some_and(|info| info.sound)
    }

    /// A song: its cover, and beside or under it what is known of it.
    fn paint_song(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        details: &[(&'static str, String)],
        colors: Colors,
        cell: Size,
    ) {
        let bg = canvas.color(ThemeRole::PanelBg);
        let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), bg, bold: false };
        let text = TextStyle { fg: canvas.color(ThemeRole::Text), ..dim };
        let (names, wide) = words(details);
        let rows = details.len() as i32;
        let has_cover = colors != Colors::None && self.picture.is_some();
        let (beside, room) = cover_room(area, wide, rows, cell);
        let wide = wide.min(area.w - 2);
        let above = area.h - rows - 1;
        let table = if has_cover && beside {
            // both together in the middle
            let cover = self.look.map_or(0, |look| takes(&look, self.is_small, room, cell).w);
            let left = area.x + (area.w - cover - 4 - wide) / 2;
            self.paint_picture(canvas, Rect { x: left, w: cover, ..area }, room, cell);
            Rect::new(left + cover + 4, area.y + ((area.h - rows) / 2).max(0), wide, rows)
        } else {
            let mut y = area.y + ((area.h - rows) / 2).max(0);
            if has_cover && above >= 6 {
                let cover = Rect { h: above, ..area };
                self.paint_picture(canvas, cover, room, cell);
                y = if self.image.is_empty() { cover.bottom() } else { self.image.bottom() } + 1;
            }
            // without a cover, a note stands for it where there is a row to spare
            if !has_cover && y >= area.y + 2 {
                let accent = canvas.color(ThemeRole::Accent);
                let at = Rect::new(area.x + area.w / 2 - 1, y - 2, 2, 1);
                let mark = Part::Mark { sign: Sign::Music, ink: accent, ground: bg };
                canvas.part(mark, at, PartState::default());
                canvas.text(at.x, at.y, "♪", TextStyle { fg: accent, ..dim });
            }
            Rect::new(area.x + (area.w - wide) / 2, y, wide, rows)
        };
        for (y, (name, value)) in (table.y..area.bottom()).zip(details) {
            canvas.text_fit(table.x, y, table.w, name, dim);
            let bold = *name == "Title";
            let style = TextStyle { bold, ..text };
            canvas.text_fit(table.x + names, y, table.w - names, value, style);
        }
    }

    /// The bar in row `y`: a sign to stop and go, the time, a line to go along, how loud it is.
    pub fn paint_bar(&mut self, canvas: &mut Canvas<'_>, y: i32, volume: i32, muted: bool) {
        let bg = canvas.color(ThemeRole::PanelBg);
        let text = TextStyle { fg: canvas.color(ThemeRole::Text), bg, bold: false };
        let dim = TextStyle { fg: canvas.color(ThemeRole::Dim), ..text };
        let accent = canvas.color(ThemeRole::Accent);
        let wide = canvas.width();
        let standing = self.run().map(Run::standing);
        let goes = standing.as_ref().is_some_and(|now| !now.paused && !now.over);
        // while the line is dragged it only stands still for a moment
        let goes = self.held.unwrap_or(goes);

        self.button = Rect::new(1, y, 3, 1);
        if goes {
            canvas.text(2, y, "❚❚", text);
        } else {
            let mark = Part::Mark { sign: Sign::Play, ink: accent, ground: bg };
            canvas.part(mark, Rect::new(2, y, 1, 1), PartState::default());
            canvas.text(2, y, "▶", TextStyle { fg: accent, ..text });
        }

        let length = self.length();
        let at = standing.as_ref().map_or(0.0, |now| now.at);
        let at = length.map_or(at, |length| at.min(length));
        let whole = length.map(clock).unwrap_or_default();
        let at_words = format!("{:>1$}", clock(at), whole.len());
        let mut left = 5 + canvas.text(5, y, &at_words, text) + 2;
        let mut right = wide - 1;

        self.volume = Rect::default();
        let has_sound = self.info.as_ref().is_some_and(|info| info.sound);
        if has_sound && wide >= 44 {
            let silent = matches!(&standing, Some(Standing { silent: Some(_), .. }));
            let words = match (silent, muted) {
                (true, _) => "no sound".to_owned(),
                (_, true) => "♪  off".to_owned(),
                _ => format!("♪ {volume:>3} %"),
            };
            right -= canvas.text_right(y, &words, dim, 1);
            self.volume = Rect::new(right, y, wide - 1 - right, 1);
            right -= 3;
        }
        if length.is_some() && right - left > whole.len() as i32 + 8 {
            right -= whole.len() as i32;
            canvas.text(right, y, &whole, dim);
            right -= 2;
        }
        self.line = Rect::default();
        if let Some(length) = length.filter(|length| *length > 0.0 && right - left >= 6) {
            left = left.min(right);
            self.line = Rect::new(left, y, right - left, 1);
            let empty_fg = canvas.color(ThemeRole::Border);
            let bar = Bar { fg: accent, empty_fg, fill: '━', empty: '─' };
            canvas.bar(&bar, left, y, right - left, at / length);
        }
    }

    // ---- the pointer -----------------------------------------------------------------------

    /// A mouse event of the screen; `origin` is the widget's place there and `cell` a cell's
    /// size in pixels.
    pub fn mouse(&mut self, event: &MouseEvent, origin: Point, cell: Size) -> Pointed {
        let at = Point::new(event.x - origin.x, event.y - origin.y);
        let left = event.button == 0;
        match event.kind {
            MouseKind::Press if left && self.line.contains(at.x, at.y) && self.run().is_some() => {
                let run = self.run().expect("there is one");
                let now = run.standing();
                let goes = !now.paused && !now.over;
                run.pause(true);
                self.held = Some(goes);
                self.drag(event, origin, cell);
                Pointed::Done
            }
            MouseKind::Motion if self.held.is_some() => {
                self.drag(event, origin, cell);
                Pointed::Done
            }
            MouseKind::Release => {
                let Some(goes) = self.held.take() else { return Pointed::Nothing };
                if let Some(run) = self.run() {
                    run.pause(!goes);
                }
                Pointed::Done
            }
            MouseKind::Press if left && self.volume.contains(at.x, at.y) => Pointed::Mute,
            MouseKind::Press if left && self.plays() => {
                let hit = self.button.contains(at.x, at.y) || self.image.contains(at.x, at.y);
                if hit { Pointed::Toggle } else { Pointed::Nothing }
            }
            MouseKind::WheelUp if self.has_bar() => Pointed::Louder(LOUDER),
            MouseKind::WheelDown if self.has_bar() => Pointed::Louder(-LOUDER),
            _ => Pointed::Nothing,
        }
    }

    fn drag(&self, event: &MouseEvent, origin: Point, cell: Size) {
        let Some(length) = self.length() else { return };
        let left = origin.x + self.line.x;
        let columns = if event.px >= 0 && cell.w > 0 {
            f64::from(event.px) / f64::from(cell.w) - f64::from(left)
        } else {
            f64::from(event.x - left) + 0.5
        };
        self.seek(length * (columns / f64::from(self.line.w.max(1))).clamp(0.0, 1.0));
    }
}

/// The cells a picture may take of `area`.
pub fn margins(area: Rect) -> Size {
    Size::new(area.w - 2, area.h - i32::from(area.h > 4))
}

/// The cells a picture takes in `room`.
fn takes(look: &Look, is_small: bool, room: Size, cell: Size) -> Size {
    // the small one stands for one that fills the room
    let room = if is_small { room } else { natural(look, room, cell) };
    media::fit(look, room, cell, None).cells
}

/// How wide the names of a song's details are, and names and values together.
fn words(details: &[(&'static str, String)]) -> (i32, i32) {
    let names = details.iter().map(|(name, _)| width::of_text(name)).max().unwrap_or(0) + 2;
    let values = details.iter().map(|(_, value)| width::of_text(value)).max().unwrap_or(0);
    (names, names + values)
}

/// The room for a song's cover, and whether that is beside its words, which are `wide` and take
/// `rows`, or above them: wherever it gets larger.
fn cover_room(area: Rect, wide: i32, rows: i32, cell: Size) -> (bool, Size) {
    let beside = Size::new(area.w - wide.min(area.w - 2) - 6, margins(area).h);
    let above = Rect { h: area.h - rows - 1, ..area };
    let side = |w: i32, h: i32| (w * cell.w.max(1)).min(h * cell.h.max(1));
    if beside.w >= 16 && side(beside.w, beside.h) >= side(area.w, above.h) {
        (true, beside)
    } else {
        (false, margins(above))
    }
}

/// The cells a picture takes at its own size, at most `room`: blown up it only gets blurred.
/// A tiny one still has to be seen.
pub fn natural(look: &Look, room: Size, cell: Size) -> Size {
    let cell = if cell.w > 0 && cell.h > 0 { cell } else { Size::new(8, 16) };
    let longest = look.width.max(look.height);
    let grow = if longest < 128.0 { (128.0 / longest).floor() } else { 1.0 };
    let cells = |pixels: f64, cell: i32| (pixels * grow / f64::from(cell)).ceil().max(1.0) as i32;
    Size::new(cells(look.width, cell.w).min(room.w), cells(look.height, cell.h).min(room.h))
}

/// Seconds as a player's clock shows them.
pub fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
