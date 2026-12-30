//! A PDF in the preview: its pages, or its text where the terminal can't show them, with the
//! list of its chapters and the row under both.

use super::super::contents::{Contents, Hit};
use super::super::foot::{Button, Foot, Says};
use super::super::pages::{Pages, Zoom};
use super::super::pdf::{self, Paper, Words};
use super::super::thumbs::Thumb;
use super::*;

/// Its words are read this long after its pages are shown, so that finding has them at once.
const READ: Duration = Duration::from_millis(500);

/// What is known of the paper on the screen, whichever way it is shown.
pub(super) struct Reading {
    paper: Arc<Paper>,
    contents: Option<Contents>,
    /// The size of the widget when it was painted last.
    size: Option<Size>,
    /// The first line of each page, where the text is shown.
    lines: Vec<usize>,
    /// The number of a page as far as it was typed.
    typed: Option<usize>,
    /// Reads its text for a terminal without pictures.
    text: Option<Cancel>,
    /// Reads its words for finding and selecting.
    words: Option<Cancel>,
    waiting: Option<AnimId>,
    /// Whether the pointer went down on what is read, which has it until it is let go.
    held: bool,
}

impl Drop for Reading {
    fn drop(&mut self) {
        [&self.text, &self.words].into_iter().flatten().for_each(Cancel::cancel);
    }
}

impl Reading {
    /// The columns the list of chapters takes of `whole`.
    pub fn columns(&self, whole: i32) -> i32 {
        self.contents.as_ref().map_or(0, |contents| contents.columns(whole))
    }
}

/// An answer of the jobs of the paper that is on the screen.
pub(super) enum Read {
    Page(usize, Print, Option<Vec<u8>>),
    Text(Result<(Text, Vec<usize>), Failed>),
    Words(Words),
}

impl Preview {
    pub(super) fn place_paper<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        paper: Paper,
        contents: Option<Contents>,
        small: Option<Thumb>,
    ) {
        let paper = Arc::new(paper);
        let small = small.map(|thumb| cx.ui.picture(thumb.still()));
        let pages = Pages::new(Arc::clone(&paper), self.next_zoom(), small);
        self.set_content(cx, Content::Pages(pages));
        self.reading = Some(Reading {
            paper,
            contents,
            size: None,
            lines: Vec::new(),
            typed: None,
            text: None,
            words: None,
            waiting: Some(cx.ui.after(READING, READ)),
            held: false,
        });
    }

    /// Runs `work` for the paper on the screen.
    fn read<A: App>(
        &self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        work: impl FnOnce(&Path, &Cancel) -> Read + Send + 'static,
    ) -> Cancel
    where
        A::Msg: Send,
    {
        let path = self.facts.as_ref().map_or_else(PathBuf::new, |facts| facts.path.clone());
        let part = self.part;
        cx.ui.spawn(move |cancel| Box::new(Said::Read(part, work(&path, cancel))))
    }

    /// Lays the pages out for the room there is, and has those drawn that are missing.
    pub(super) fn turn_pages<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        let Some(reading) = &self.reading else { return };
        let is_full = cx.ui.pictures_can().colors == Colors::Full;
        if is_full && !matches!(self.content, Content::Pages(_)) {
            let paper = Arc::clone(&reading.paper);
            self.turn_over(cx, Content::Pages(Pages::new(paper, self.zoom, None)));
        } else if !is_full && reading.text.is_none() {
            self.turn_over(cx, Content::None);
            let text = self.read(cx, |path, cancel| {
                let text = pdf::text(path, cancel);
                Read::Text(text.map(|(text, lines)| (Text::new(text), lines)))
            });
            if let Some(reading) = &mut self.reading {
                reading.text = Some(text);
            }
        }
        let rect = cx.ui.rect();
        let size = Size::new(rect.w, rect.h);
        let area = self.areas(size).content;
        if area.w < 4 || area.h < 1 {
            return;
        }
        let was = self.reading.as_mut().and_then(|reading| reading.size.replace(size));
        if self.refit.is_none() && was.is_some_and(|was| was != size) {
            // it hears of its new size only after this frame
            self.refit = Some(cx.ui.after(RESIZED, REFIT));
        }
        if let Content::Pages(pages) = &mut self.content {
            pages.fit(area, cx.ui.cell_pixels());
        }
        // a room that still changes is not drawn for
        while self.refit.is_none()
            && let Content::Pages(pages) = &mut self.content
            && let Some((page, print)) = pages.wants()
        {
            let job = self.read(cx, move |path, cancel| {
                Read::Page(page, print, pdf::page(path, page, print, cancel).ok())
            });
            if let Content::Pages(pages) = &mut self.content {
                pages.begun(page, print, job);
            }
        }
        if let Content::Pages(pages) = &mut self.content {
            pages.mark(|still| cx.ui.picture(still));
        }
    }

    /// Shows the same paper another way, at the same page.
    fn turn_over<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, content: Content) {
        let (reading, page) = (self.reading.take(), self.page());
        self.set_content(cx, content);
        self.reading = reading;
        if let Some(reading) = &mut self.reading {
            // the jobs of the other way are no longer listened to
            for job in [reading.text.take(), reading.words.take()].into_iter().flatten() {
                job.cancel();
            }
        }
        self.go_to_page(page);
    }

    pub(super) fn was_read<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, read: Read)
    where
        A::Msg: Send,
    {
        match (read, &mut self.content) {
            (Read::Page(page, print, pixels), Content::Pages(pages)) => {
                pages.drawn(page, print, pixels, |still| cx.ui.picture(still));
            }
            (Read::Words(words), Content::Pages(pages)) => {
                pages.set_words(words);
                if self.find.is_some() {
                    self.look_for(cx);
                }
            }
            (Read::Text(Ok((text, lines))), Content::None) => {
                let mut code = Code::new(Arc::new(text), None);
                code.numbers = false;
                code.partings.clone_from(&lines);
                code.set_wrap(true);
                self.content = Content::Code(code);
                if let Some(reading) = &mut self.reading {
                    reading.lines = lines;
                }
            }
            (Read::Text(Err(failed)), Content::None) if failed != Failed::Cancelled => {
                self.set_content(cx, Content::Words(failed.to_string()));
            }
            _ => {}
        }
    }

    /// Has the words of the pages read, unless that was done.
    pub(super) fn need_words<A: App>(&mut self, cx: &mut Cx<'_, A, PreviewEvent>)
    where
        A::Msg: Send,
    {
        let is_needed = matches!(self.content, Content::Pages(_))
            && self.reading.as_ref().is_some_and(|reading| reading.words.is_none());
        if !is_needed {
            return;
        }
        // one that can't be read is one without words
        let words =
            self.read(cx, |path, cancel| Read::Words(pdf::words(path, cancel).unwrap_or_default()));
        if let Some(reading) = &mut self.reading {
            reading.words = Some(words);
            if let Some(timer) = reading.waiting.take() {
                cx.ui.cancel(timer);
            }
        }
    }

    // ---- where one is ----------------------------------------------------------------------

    /// The page one reads, from 0.
    pub(super) fn page(&self) -> usize {
        match (&self.content, &self.reading) {
            (Content::Pages(pages), _) => pages.page(),
            (Content::Code(code), Some(reading)) => {
                let last = reading.lines.len().max(1) - 1;
                match code.rows().percent() {
                    Some(100) => last,
                    _ => reading.lines.partition_point(|&line| line <= code.top()).max(1) - 1,
                }
            }
            _ => 0,
        }
    }

    pub(super) fn go_to_page(&mut self, page: usize) {
        match (&mut self.content, &self.reading) {
            (Content::Pages(pages), _) => pages.go_to_page(page),
            (Content::Code(code), Some(reading)) => {
                if let Some(&line) = reading.lines.get(page) {
                    code.go_to_line(line);
                }
            }
            _ => {}
        }
    }

    /// To the page after or before this one.
    fn step_page(&mut self, forward: bool) {
        if let Content::Pages(pages) = &mut self.content {
            pages.step(forward);
        } else {
            let page = self.page();
            self.go_to_page(if forward { page + 1 } else { page.saturating_sub(1) });
        }
    }

    fn step_chapter(&mut self, forward: bool) -> bool {
        let contents = self.reading.as_ref().and_then(|reading| reading.contents.as_ref());
        let Some(contents) = contents else { return false };
        if let Some(page) = contents.step(self.page(), forward) {
            self.go_to_page(page);
        }
        true
    }

    fn toggle_contents(&mut self, whole: i32) -> bool {
        let contents = self.reading.as_mut().and_then(|reading| reading.contents.as_mut());
        let Some(contents) = contents else { return false };
        contents.wanted = Some(contents.columns(whole) == 0);
        true
    }

    /// Where one is, as `3 / 12`; nothing where there is one page.
    pub(super) fn place_in_paper(&self) -> Option<String> {
        let reading = self.reading.as_ref().filter(|reading| reading.paper.pages.len() > 1)?;
        let page = match reading.typed {
            Some(typed) => format!("{typed}_"),
            None => (self.page() + 1).to_string(),
        };
        Some(format!("{page} / {}", reading.paper.pages.len()))
    }

    // ---- painting, keys and pointer --------------------------------------------------------

    /// Paints the list of chapters into `list`, and the row under the pages.
    pub(super) fn paint_reading(
        &mut self,
        canvas: &mut Canvas<'_>,
        list: Option<Rect>,
        foot: Option<i32>,
    ) {
        let page = self.page();
        let place = self.place_in_paper();
        let Some(reading) = &mut self.reading else { return };
        if let (Some(contents), Some(list)) = (&mut reading.contents, list) {
            contents.paint(canvas, list, page);
        }
        if let Some(y) = foot {
            let zoom = match &self.content {
                Content::Pages(pages) => Some(pages.zoom().to_string()),
                _ => None,
            };
            let contents = reading.contents.is_some().then_some(list.is_some());
            let says = Says { contents, place: place.as_deref(), zoom: zoom.as_deref() };
            self.foot.paint(canvas, y, &says);
        }
    }

    /// The keys of a paper that are the same whichever way it is shown.
    pub(super) fn reading_key<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        key: &KeyEvent,
    ) -> bool {
        let Some(reading) = &mut self.reading else { return false };
        if key.ctrl || key.alt {
            return false;
        }
        let typed = reading.typed.take();
        let last = reading.paper.pages.len();
        if key.key != Key::Char {
            return typed.is_some() && matches!(key.key, Key::Enter | Key::Escape);
        }
        match key.ch {
            // one digit after the other: 1, 12, 123
            '0'..='9' if typed.is_some() || key.ch != '0' => {
                let digit = key.ch as usize - '0' as usize;
                let number = typed.unwrap_or(0) * 10 + digit;
                let number = if number <= last { number } else { digit.clamp(1, last) };
                reading.typed = Some(number);
                self.go_to_page(number - 1);
                true
            }
            't' => self.toggle_contents(cx.ui.rect().w),
            'n' | ']' => self.step_chapter(true),
            'p' | '[' => self.step_chapter(false),
            // the text of a paper has whole paragraphs for lines: it is never shown unwrapped
            'w' => matches!(self.content, Content::Code(_)),
            _ => false,
        }
    }

    /// A mouse event that isn't for the pages themselves; `at` is its point in the widget.
    pub(super) fn reading_mouse<A: App>(
        &mut self,
        cx: &mut Cx<'_, A, PreviewEvent>,
        event: &MouseEvent,
        at: Point,
    ) -> bool {
        let rect = cx.ui.rect();
        let Areas { list, foot, .. } = self.areas(Size::new(rect.w, rect.h));
        let Some(reading) = &mut self.reading else { return false };
        if event.kind != MouseKind::Motion {
            reading.typed = None;
        }
        if reading.held {
            reading.held = event.kind != MouseKind::Release;
            return false;
        }
        if let (Some(contents), Some(_)) = (&mut reading.contents, list) {
            let origin = Point::new(rect.x, rect.y);
            match contents.mouse(event, origin, cx.ui.cell_pixels().h) {
                Hit::Go(page) => {
                    self.go_to_page(page);
                    return true;
                }
                Hit::Used => return true,
                Hit::Nothing => {}
            }
        }
        let is_press = event.kind == MouseKind::Press && event.button == 0;
        if Some(at.y) != foot {
            reading.held = is_press;
            return false;
        }
        match self.foot.at(at).filter(|_| is_press) {
            Some(Button::Contents) => _ = self.toggle_contents(rect.w),
            Some(Button::Back) => self.step_page(false),
            Some(Button::Next) => self.step_page(true),
            Some(button) => {
                if let Content::Pages(pages) = &mut self.content {
                    match button {
                        Button::Smaller => pages.zoom_by(false),
                        Button::Larger => pages.zoom_by(true),
                        _ => pages.toggle_whole(),
                    }
                }
            }
            None => return false,
        }
        true
    }

    /// How large the next paper is shown: as this one was made, unless by a step of its own.
    pub(super) fn next_zoom(&self) -> Zoom {
        match &self.content {
            Content::Pages(pages) if !matches!(pages.zoom(), Zoom::By(_)) => pages.zoom(),
            _ => self.zoom,
        }
    }

    pub(super) fn pointer_left_list(&mut self) -> bool {
        let contents = self.reading.as_mut().and_then(|reading| reading.contents.as_mut());
        contents.is_some_and(Contents::pointer_left)
    }

    pub(super) fn waited(&mut self) {
        if let Some(reading) = &mut self.reading {
            reading.waiting = None;
        }
    }

    /// Its timer, to be ended with it.
    pub(super) fn close_reading(&mut self) -> Option<AnimId> {
        self.foot = Foot::default();
        self.reading.take().and_then(|mut reading| reading.waiting.take())
    }
}
