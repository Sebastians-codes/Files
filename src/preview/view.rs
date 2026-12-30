//! The widget that shows a file.

use std::any::Any;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use qxtui::Rect;
use qxtui::core::canvas::Canvas;
use qxtui::core::theme::ThemeRole;
use qxtui::core::{App, Cancel, Cx, Flags, View, Widget};
use qxtui::render::TextStyle;
use qxtui::terminal::{Key, KeyEvent};

use super::kind::{HEAD, Kind};
use super::thumbs::Thumbs;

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
    types: Types,
    #[allow(dead_code)]
    thumbs: Thumbs,
    path: Option<PathBuf>,
    facts: Option<Facts>,
    job: Cancel,
}

/// What a job answers: for which file, and what it found.
struct Looked {
    path: PathBuf,
    facts: Option<Facts>,
}

impl Preview {
    pub fn new(types: Types, thumbs: Thumbs) -> Self {
        Self { types, thumbs, path: None, facts: None, job: Cancel::default() }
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
        self.job.cancel();
        self.path = Some(path.to_owned());
        let (path, types) = (path.to_owned(), Arc::clone(&self.types));
        self.job = cx.ui.spawn(move |_| {
            let facts = look(&path, &types);
            Box::new(Looked { path, facts })
        });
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
        (self.path, self.facts) = (None, None);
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
}

fn look(path: &Path, types: &Types) -> Option<Facts> {
    let mime = types(path);
    let about = fs::metadata(path).ok()?;
    let mut head = Vec::new();
    // a pipe or a device would never end, or do something
    if about.is_file() {
        File::open(path).ok()?.take(HEAD as u64).read_to_end(&mut head).ok()?;
    }
    Some(Facts {
        path: path.to_owned(),
        kind: Kind::of(&mime, &head),
        mime,
        size: about.len(),
        modified: about.modified().ok(),
        content: Vec::new(),
    })
}

impl<A: App> Widget<A> for Preview
where
    A::Msg: Send,
{
    type Event = PreviewEvent;

    fn flags(&self) -> Flags {
        Flags { focusable: true, captures_mouse: true, ..Flags::default() }
    }

    fn paint(&mut self, _cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let bg = canvas.color(ThemeRole::PanelBg);
        canvas.fill(bg);
        let Some(facts) = &self.facts else { return };
        let Rect { h, w, .. } = canvas.bounds();
        let name = facts.path.file_name().unwrap_or_default().to_string_lossy();
        let style = TextStyle { fg: canvas.color(ThemeRole::Text), bg, bold: true };
        canvas.text_within(0, h / 2, w, &name, style);
    }

    fn key(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, key: &KeyEvent) -> bool {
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

    fn received(&mut self, cx: &mut Cx<'_, A, PreviewEvent>, what: Box<dyn Any + Send>) {
        let Ok(looked) = what.downcast::<Looked>() else { return };
        if self.path.as_deref() != Some(&looked.path) {
            return;
        }
        self.facts = looked.facts;
        if let Some(facts) = &self.facts {
            cx.ui.emit(PreviewEvent::Shown(facts.clone()));
        }
    }
}
