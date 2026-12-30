//! The window.

use std::io;

use qxtui::core::{App, Ui};
use qxtui::terminal::{Key, KeyEvent, PosixTerminal};
use qxtui::widgets::Container;

struct Files;

impl App for Files {
    type Msg = ();

    fn update(&mut self, _: &mut Ui<Self>, (): ()) {}

    fn on_key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) {
        if key.key == Key::Char && key.ch == 'q' {
            ui.quit();
        }
    }
}

/// Opens the window and runs it until it is closed.
pub fn run() -> io::Result<()> {
    let mut ui = Ui::<Files>::new(80, 24);
    ui.connect(PosixTerminal::new()?)?;
    ui.root(Container::column());
    ui.run(&mut Files);
    Ok(())
}
