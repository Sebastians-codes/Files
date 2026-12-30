//! The preview opened on its own: a viewer for the files it is given.

use std::io;
use std::path::PathBuf;

use qxtui::core::{App, Id, Ui};
use qxtui::terminal::{KeyEvent, PosixTerminal};

use super::{Preview, PreviewEvent, Thumbs, Types};

struct Viewer {
    paths: Vec<PathBuf>,
    at: usize,
    preview: Id<Preview>,
}

impl Viewer {
    fn step(&mut self, ui: &mut Ui<Self>, by: i32) {
        let to = self.at.saturating_add_signed(by as isize).min(self.paths.len() - 1);
        if to != self.at {
            self.at = to;
            self.show(ui);
        }
    }

    fn show(&mut self, ui: &mut Ui<Self>) {
        let path = self.paths[self.at].clone();
        ui.with(self, self.preview, |preview, cx| preview.show(cx, &path));
    }

    /// The neighbours are made ready, so that the next arrow has one at once.
    fn prepare(&mut self, ui: &mut Ui<Self>) {
        let near = [Some(self.at + 1), self.at.checked_sub(1), Some(self.at + 2)];
        let near = near.into_iter().flatten().filter_map(|at| self.paths.get(at).cloned());
        let near: Vec<PathBuf> = near.collect();
        ui.with(self, self.preview, |preview, cx| preview.ahead(cx, &near));
    }
}

impl App for Viewer {
    type Msg = PreviewEvent;

    fn update(&mut self, ui: &mut Ui<Self>, said: PreviewEvent) {
        match said {
            PreviewEvent::Step(by) => self.step(ui, by),
            PreviewEvent::Close => ui.quit(),
            PreviewEvent::Shown(_) => self.prepare(ui),
            PreviewEvent::Whole | PreviewEvent::Light(_) => {}
        }
    }

    fn on_key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) {
        if key.is_ctrl('c') {
            ui.quit();
        }
    }
}

/// Shows `paths` one at a time in the terminal, until it is closed.
pub fn view(paths: Vec<PathBuf>, types: Types, thumbs: Thumbs) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut ui = Ui::<Viewer>::new(80, 24);
    ui.connect(PosixTerminal::new()?)?;
    // asked at once, so that the answer is there when the first picture is
    ui.pictures_can();
    let preview = ui.root(Preview::new(types, thumbs));
    ui.on(preview, Some);
    ui.focus(preview);
    let mut viewer = Viewer { paths, at: 0, preview };
    viewer.show(&mut ui);
    ui.run(&mut viewer);
    Ok(())
}
