//! The window.

mod details;
mod format;
mod jobs;
mod kind;
mod model;
mod open;
mod paint;
mod pathbar;
mod sidebar;

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use qxtui::Color;
use qxtui::Point;
use qxtui::core::canvas::Sign;
use qxtui::core::theme::Theme;
use qxtui::core::{App, ContextMenu, Id, MenuItem, Styled, Ui};
use qxtui::terminal::{Key, KeyEvent, PosixTerminal};
use qxtui::widgets::{Container, Label, Modal, Prompt, PromptEvent, Split, TabStrip, TabsEvent};

use crate::desktop::{self, drives, places::PlaceKind};
use crate::ops;
use crate::read::{Folder, Look, Shown, Sort, State};
use details::Details;
use jobs::Job;
use model::Listing;
use pathbar::PathBar;
use sidebar::{Item, Sidebar};

const SIDEBAR: i32 = 24;

struct Tab {
    folder: Folder,
    listing: Listing,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl Tab {
    fn title(&self, home: &Path) -> String {
        let path = self.folder.path();
        if path == home {
            return "Home".to_owned();
        }
        path.file_name().map_or_else(|| "/".to_owned(), |n| n.to_string_lossy().into_owned())
    }
}

pub enum Msg {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    MoveTab(usize, usize),
    /// A folder's news.
    Rows(Shown),
    Enter,
    OpenInTab,
    Back,
    Cut,
    Copy,
    Paste,
    CopyPath,
    Rename,
    Trash,
    DeleteAsk,
    NewFolder,
    NewFile,
    Delete(Option<Id<Modal<Files>>>, Vec<PathBuf>),
    Close(Id<Modal<Files>>),
    Renamed(PathBuf, String),
    Made(PathBuf, String, bool),
    Filter(String),
    Job(u64, ops::Event),
    Done(u64, ops::Summary),
    Answer(u64, Option<usize>),
    Drives(Vec<(drives::Volume, Option<drives::Usage>)>),
    Say(String),
}

/// The folders the window works with: the user's own, or a test's.
pub struct Env {
    pub desktop: desktop::Dirs,
    pub ops: ops::Dirs,
}

pub struct Files {
    env: Env,
    places: Vec<Item>,
    tabs: Vec<Tab>,
    current: usize,
    strip: Id<TabStrip>,
    status: Id<Label>,
    /// The first `g` of `gg`, the first `y` of `yy` and so on.
    pending: Option<char>,
    jobs: Vec<Job>,
    last_job: u64,
    history: ops::History,
    /// What was cut or copied, and which.
    held: HashSet<PathBuf>,
    cut: bool,
    /// Names starting with a dot are shown.
    hidden: bool,
}

impl Files {
    fn home(&self) -> &Path {
        &self.env.desktop.home
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.current]
    }

    fn listing(&self) -> &Listing {
        &self.tabs[self.current].listing
    }

    fn listing_mut(&mut self) -> &mut Listing {
        &mut self.tabs[self.current].listing
    }

    /// Whether `path` is cut: its row is faint until it is pasted.
    fn is_cut(&self, path: &Path) -> bool {
        self.cut && self.held.contains(path)
    }

    fn read(ui: &Ui<Self>, path: PathBuf, look: &Look) -> Folder {
        let sender = ui.sender();
        Folder::open(path, look.clone(), move |shown| sender.post(Msg::Rows(shown)))
    }

    fn tab_on(&self, ui: &Ui<Self>, path: PathBuf, look: Look) -> Tab {
        Tab {
            folder: Files::read(ui, path, &look),
            listing: Listing::new(look),
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    /// Shows `path` in the current tab.
    fn show(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let tab = &mut self.tabs[self.current];
        let look = Look { filter: String::new(), hidden: self.hidden, ..tab.listing.look.clone() };
        let mut listing = Listing::new(look.clone());
        // going up leaves the cursor on the folder that was left
        if let Ok(below) = tab.folder.path().strip_prefix(&path)
            && let Some(first) = below.iter().next()
        {
            listing.seek(vec![first.to_owned()]);
        }
        (tab.folder, tab.listing) = (Files::read(ui, path, &look), listing);
        self.titles(ui);
    }

    fn open(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let tab = &mut self.tabs[self.current];
        if tab.folder.path() == path {
            return;
        }
        tab.back.push(tab.folder.path().to_owned());
        tab.forward.clear();
        self.show(ui, path);
    }

    fn back(&mut self, ui: &mut Ui<Self>) {
        let tab = &mut self.tabs[self.current];
        if let Some(path) = tab.back.pop() {
            tab.forward.push(tab.folder.path().to_owned());
            self.show(ui, path);
        }
    }

    fn forward(&mut self, ui: &mut Ui<Self>) {
        let tab = &mut self.tabs[self.current];
        if let Some(path) = tab.forward.pop() {
            tab.back.push(tab.folder.path().to_owned());
            self.show(ui, path);
        }
    }

    fn up(&mut self, ui: &mut Ui<Self>) {
        if let Some(above) = self.tab().folder.path().parent() {
            let above = above.to_owned();
            self.open(ui, above);
        }
    }

    /// The path under the cursor, and whether it is a folder.
    fn here(&self) -> Option<(PathBuf, bool)> {
        let listing = self.listing();
        let entry = listing.entry(listing.cursor)?;
        Some((listing.shown.as_ref()?.path_of(&entry), entry.is_folder()))
    }

    /// Goes into the folder under the cursor, or opens the file there.
    fn enter(&mut self, ui: &mut Ui<Self>) {
        match self.here() {
            Some((path, true)) => self.open(ui, path),
            Some((path, false)) => self.open_file(ui, path),
            None => {}
        }
    }

    fn new_tab(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let look = Look { hidden: self.hidden, ..Look::default() };
        let tab = self.tab_on(ui, path, look);
        self.tabs.insert(self.current + 1, tab);
        self.current += 1;
        self.titles(ui);
    }

    /// The same folder again, in another order or with another filter.
    fn look(&mut self, look: Look) {
        let tab = &mut self.tabs[self.current];
        tab.listing.look = look.clone();
        tab.folder.set_look(look);
    }

    fn sort_by(&mut self, sort: Sort) {
        let look = self.listing_mut().sort_by(sort);
        self.tabs[self.current].folder.set_look(look);
    }

    fn filter(&mut self, filter: String) {
        let look = Look { filter, ..self.listing().look.clone() };
        self.listing_mut().offset = 0;
        self.look(look);
    }

    fn toggle_hidden(&mut self) {
        self.hidden = !self.hidden;
        for tab in &mut self.tabs {
            tab.listing.look.hidden = self.hidden;
            tab.folder.set_look(tab.listing.look.clone());
        }
    }

    fn ask_filter(&mut self, ui: &mut Ui<Self>) {
        let said = self.listing().look.filter.clone();
        let prompt = ui.open(Prompt::new("Find in this folder", "name or *.jpg").text(&said));
        ui.on(prompt, |event| match event {
            PromptEvent::Changed(text) | PromptEvent::Submitted(text) => {
                Some(Msg::Filter(text.clone()))
            }
            PromptEvent::Cancelled => Some(Msg::Filter(String::new())),
        });
    }

    fn terminal_here(&mut self, ui: &mut Ui<Self>) {
        let dirs = &self.env.desktop;
        let done = desktop::terminal::here(dirs, self.tab().folder.path())
            .ok_or_else(|| "No terminal found".to_owned())
            .and_then(|cmd| desktop::run::detached(dirs, &cmd).map_err(|e| e.to_string()));
        if let Err(error) = done {
            ui.toast(error);
        }
    }

    fn copy_path(&mut self, ui: &mut Ui<Self>) {
        if let Some((path, _)) = self.here() {
            let said = path.to_string_lossy().into_owned();
            ui.copy(&said);
        }
    }

    fn close_tab(&mut self, ui: &mut Ui<Self>, at: usize) {
        if at >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            ui.quit();
            return;
        }
        self.tabs.remove(at);
        if self.current > at || self.current == self.tabs.len() {
            self.current -= 1;
        }
        self.titles(ui);
    }

    fn titles(&mut self, ui: &mut Ui<Self>) {
        if let Some(strip) = ui.get_mut(self.strip) {
            let home = &self.env.desktop.home;
            strip.set_titles(self.tabs.iter().map(|tab| tab.title(home)));
            strip.set_selected(self.current);
        }
    }

    fn menu(&mut self, ui: &mut Ui<Self>, at: Point, on_row: bool) {
        let item = |label: &str, key: &str, msg: Msg| {
            let mut item = MenuItem::new(label, msg);
            item.hint = (!key.is_empty()).then(|| key.to_owned());
            item
        };
        let paste = {
            let mut item = item("Paste", "Ctrl+V", Msg::Paste);
            item.enabled = !self.held.is_empty();
            item
        };
        let items = match on_row {
            true => vec![
                item("Open", "Enter", Msg::Enter),
                item("Open in new tab", "", Msg::OpenInTab),
                MenuItem::separator(),
                item("Cut", "Ctrl+X", Msg::Cut),
                item("Copy", "Ctrl+C", Msg::Copy),
                paste,
                item("Copy path", "yp", Msg::CopyPath),
                MenuItem::separator(),
                item("Rename", "F2", Msg::Rename),
                item("Move to trash", "Del", Msg::Trash),
                item("Delete for good", "Shift+Del", Msg::DeleteAsk),
            ],
            false => vec![
                item("New folder", "A", Msg::NewFolder),
                item("New file", "a", Msg::NewFile),
                paste,
                MenuItem::separator(),
                item("Back", "b", Msg::Back),
            ],
        };
        ui.open(ContextMenu::new(items, at));
    }

    /// Paints what the listing or the path changed.
    fn changed(&mut self, ui: &mut Ui<Self>) {
        self.status(ui);
        ui.invalidate_all();
    }

    fn status(&mut self, ui: &mut Ui<Self>) {
        let listing = self.listing();
        let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let mut said = format!(" {}", count(listing.len(), "item"));
        if let Some(shown) = &listing.shown {
            if matches!(shown.state, State::Reading) {
                said += " · reading…";
            }
            if shown.filtered > 0 {
                said += &format!(" · “{}” leaves out {}", listing.look.filter, shown.filtered);
            }
            if shown.hidden > 0 {
                said += &format!(" · {} hidden", shown.hidden);
            }
        }
        let picked = listing.picked_count();
        if picked > 0 {
            said += &format!(" · {picked} selected");
            // folders alone have no size to tell
            let bytes = listing.picked_bytes();
            if bytes > 0 {
                said += &format!(", {}", format::size(bytes));
            }
        }
        for job in &self.jobs {
            said += &format!("   {}", job.said());
        }
        if let Some(label) = ui.get_mut(self.status) {
            label.set_text(&said);
        }
    }

    /// The keys of QxFiles, with the arrows and the usual chords beside them.
    fn key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) -> bool {
        let ch = if key.key == Key::Char { key.ch } else { '\0' };
        let pending = self.pending.take();
        let page = 20;
        if key.is_ctrl('t') {
            let path = self.tab().folder.path().to_owned();
            self.new_tab(ui, path);
        } else if key.is_ctrl('w') {
            self.close_tab(ui, self.current);
        } else if key.is_ctrl('a') {
            self.listing_mut().pick_all();
        } else if key.is_ctrl('c') {
            self.hold(ui, false);
        } else if key.is_ctrl('x') {
            self.hold(ui, true);
        } else if key.is_ctrl('v') {
            self.paste(ui);
        } else if key.is_ctrl('z') {
            self.undo(ui, false);
        } else if key.is_ctrl('y') {
            self.undo(ui, true);
        } else if key.is_ctrl('h') {
            self.toggle_hidden();
        } else if key.is_ctrl('l') || key.is_ctrl('f') {
            self.ask_filter(ui);
        } else if key.ctrl && key.shift && matches!(ch, 'n' | 'N') {
            self.make(ui, true);
        } else if key.is_ctrl('d') || key.key == Key::PageDown {
            self.listing_mut().step(page, key.shift);
        } else if key.is_ctrl('u') || key.key == Key::PageUp {
            self.listing_mut().step(-page, key.shift);
        } else if key.alt && key.key == Key::Left {
            self.back(ui);
        } else if key.alt && key.key == Key::Right {
            self.forward(ui);
        } else if key.alt && key.key == Key::Up {
            self.up(ui);
        } else {
            match key.key {
                Key::Up => self.listing_mut().step(-1, key.shift),
                Key::Down => self.listing_mut().step(1, key.shift),
                Key::Home => self.listing_mut().step(isize::MIN, key.shift),
                Key::End => self.listing_mut().step(isize::MAX, key.shift),
                Key::Left | Key::Backspace => self.up(ui),
                Key::Right | Key::Enter => self.enter(ui),
                Key::Delete if key.shift => self.delete(ui),
                Key::Delete => self.trash(ui),
                Key::F2 => self.rename(ui),
                Key::F5 => self.tabs[self.current].folder.refresh(),
                Key::Escape => {
                    if !self.listing().look.filter.is_empty() {
                        self.filter(String::new());
                    }
                    self.listing_mut().clear();
                }
                Key::Tab => self.turn_tab(ui, 1),
                Key::BackTab => self.turn_tab(ui, self.tabs.len() - 1),
                Key::Char if !key.ctrl && !key.alt => match ch {
                    'j' => self.listing_mut().step(1, false),
                    'k' => self.listing_mut().step(-1, false),
                    'g' if pending == Some('g') => self.listing_mut().step(isize::MIN, false),
                    'y' if pending == Some('y') => self.hold(ui, false),
                    'd' if pending == Some('d') => self.hold(ui, true),
                    'p' if pending == Some('y') => self.copy_path(ui),
                    'p' if pending == Some('p') => self.paste(ui),
                    'w' if pending == Some('c') => self.rename(ui),
                    'g' | 'y' | 'd' | 'p' | 'c' => self.pending = Some(ch),
                    'G' => self.listing_mut().step(isize::MAX, false),
                    'h' | '-' => self.up(ui),
                    'l' | 'o' | 'O' => self.enter(ui),
                    'm' => self.listing_mut().mark(),
                    'V' => self.listing_mut().toggle_visual(),
                    'r' => self.rename(ui),
                    'a' => self.make(ui, false),
                    // Ctrl+Shift+N is some terminals' own
                    'A' => self.make(ui, true),
                    'D' => self.trash(ui),
                    'X' => self.delete(ui),
                    'u' => self.undo(ui, false),
                    'R' => self.tabs[self.current].folder.refresh(),
                    '.' => self.toggle_hidden(),
                    '/' | 'f' => self.ask_filter(ui),
                    't' => self.terminal_here(ui),
                    'b' => self.back(ui),
                    '~' => {
                        let home = self.home().to_owned();
                        self.open(ui, home);
                    }
                    'q' => ui.quit(),
                    _ => return false,
                },
                _ => return false,
            }
        }
        true
    }

    fn turn_tab(&mut self, ui: &mut Ui<Self>, by: usize) {
        self.current = (self.current + by) % self.tabs.len();
        self.titles(ui);
    }
}

impl App for Files {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Self>, msg: Msg) {
        match msg {
            Msg::Tab(at) => self.current = at.min(self.tabs.len() - 1),
            Msg::CloseTab(at) => self.close_tab(ui, at),
            Msg::NewTab => {
                let path = self.home().to_owned();
                self.new_tab(ui, path);
            }
            Msg::MoveTab(from, to) => {
                if from < self.tabs.len() && to < self.tabs.len() {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.current = to;
                    self.titles(ui);
                }
            }
            Msg::Rows(shown) => {
                // two tabs on one folder each have their own reading of it
                for tab in &mut self.tabs {
                    if tab.folder.sent(&shown) {
                        tab.listing.update(shown);
                        break;
                    }
                }
            }
            Msg::Enter => self.enter(ui),
            Msg::OpenInTab => {
                if let Some((path, true)) = self.here() {
                    self.new_tab(ui, path);
                }
            }
            Msg::Back => self.back(ui),
            Msg::Cut => self.hold(ui, true),
            Msg::Copy => self.hold(ui, false),
            Msg::Paste => self.paste(ui),
            Msg::CopyPath => self.copy_path(ui),
            Msg::Rename => self.rename(ui),
            Msg::Trash => self.trash(ui),
            Msg::DeleteAsk => self.delete(ui),
            Msg::NewFolder => self.make(ui, true),
            Msg::NewFile => self.make(ui, false),
            Msg::Delete(modal, paths) => {
                if let Some(modal) = modal {
                    ui.close(modal);
                }
                self.listing_mut().clear();
                self.start(ui, ops::Op::Delete(paths));
            }
            Msg::Close(modal) => ui.close(modal),
            Msg::Renamed(from, new) => self.renamed(ui, from, new),
            Msg::Made(into, name, folder) => self.made(ui, &into, &name, folder),
            Msg::Filter(filter) => self.filter(filter),
            Msg::Job(id, event) => self.job_news(ui, id, event),
            Msg::Done(id, summary) => self.job_done(ui, id, summary),
            Msg::Answer(id, chip) => self.answer(ui, id, chip),
            Msg::Drives(drives) => sidebar::set_drives(&mut self.places, drives),
            Msg::Say(said) => ui.toast(said),
        }
        self.changed(ui);
    }

    fn on_key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) {
        if self.key(ui, key) {
            self.changed(ui);
        }
    }
}

fn places(env: &Env) -> Vec<Item> {
    let theme = Theme::default();
    type Look = (Sign, &'static str, Color);
    let place = |name: String, path: PathBuf, (sign, letter, tint): Look| Item::Place {
        name,
        path,
        sign,
        letter,
        tint,
        full: None,
    };
    let folder = (Sign::Folder, "■", theme.dim);
    let mut items = vec![Item::Head("PLACES")];
    for found in desktop::places::places(&env.desktop) {
        let look = match found.kind {
            PlaceKind::Home => (Sign::Folder, "⌂", theme.accent),
            PlaceKind::Documents => (Sign::File, "≡", theme.text),
            PlaceKind::Downloads => (Sign::ArrowDown, "↓", theme.success),
            PlaceKind::Pictures => (Sign::Folder, "▨", theme.success),
            PlaceKind::Music => (Sign::Bell, "♪", theme.warning),
            PlaceKind::Videos => (Sign::Play, "▶", theme.danger),
            _ => folder,
        };
        let name = found.name.to_string_lossy().into_owned();
        items.push(place(name, found.path, look));
    }
    let bookmarks = desktop::bookmarks::load(&env.desktop).unwrap_or_default();
    for mark in bookmarks {
        let Some(path) = mark.path() else { continue };
        let name = mark
            .label
            .unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        items.push(place(name, path, folder));
    }
    let trash = env.ops.data.join("Trash/files");
    items.push(place("Trash".to_owned(), trash, (Sign::Delete, "×", theme.dim)));
    items
}

/// The window on `home`, without a terminal yet.
fn build(ui: &mut Ui<Files>, env: Env, start: PathBuf) -> Files {
    let page = ui.root(Container::column());
    let mut tabs = TabStrip::new(Vec::<String>::new());
    (tabs.closable, tabs.addable, tabs.movable) = (true, true, true);
    let strip = ui.add(page, tabs.height(1));
    ui.add(page, PathBar::default().height(1));
    let split = ui.add(page, Split::new(0.2).grow(1.0));
    let (_side, _details) = Split::panes(ui, split, Sidebar::default(), Details::default());
    let status = ui.add(page, Label::new("").height(1));
    ui.on(strip, |event| match event {
        TabsEvent::Selected(at) => Some(Msg::Tab(at)),
        TabsEvent::Closed(at) => Some(Msg::CloseTab(at)),
        TabsEvent::Added => Some(Msg::NewTab),
        TabsEvent::Moved { from, to } => Some(Msg::MoveTab(from, to)),
    });
    let width = ui.size().w.max(1);
    Split::set_ratio(ui, split, (SIDEBAR as f32 / width as f32).min(0.4));
    let mut files = Files {
        places: places(&env),
        env,
        tabs: Vec::new(),
        current: 0,
        strip,
        status,
        pending: None,
        jobs: Vec::new(),
        last_job: 0,
        history: ops::History::default(),
        held: HashSet::new(),
        cut: false,
        hidden: false,
    };
    let tab = files.tab_on(ui, start, Look::default());
    files.tabs.push(tab);
    files.titles(ui);
    files.status(ui);
    files
}

/// What the command line asked for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub folder: Option<PathBuf>,
    /// Picked in `folder` once it is read.
    pub select: Vec<OsString>,
}

/// Opens the window and runs it until it is closed.
pub fn run(start: Start) -> io::Result<()> {
    let mut ui = Ui::<Files>::new(80, 24);
    ui.connect(PosixTerminal::new()?)?;
    let env = Env {
        desktop: desktop::Dirs::from_env(|n| std::env::var_os(n)),
        ops: ops::Dirs::from_env(),
    };
    let folder = start
        .folder
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| env.desktop.home.clone());
    let tools = drives::Tools::find(&env.desktop);
    let sender = ui.sender();
    // asking for the drives takes as long as the slowest of them
    std::thread::spawn(move || {
        let Ok(volumes) = drives::list(&tools) else { return };
        let used = volumes.into_iter().map(|volume| {
            let usage = volume.mounted.as_deref().and_then(|at| drives::usage(at).ok());
            (volume, usage)
        });
        sender.post(Msg::Drives(used.collect()));
    });
    let mut files = build(&mut ui, env, folder);
    files.listing_mut().seek(start.select);
    ui.run(&mut files);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// The window on a home of the test's own, with no terminal.
    fn window(test: &str) -> (Ui<Files>, Files, PathBuf) {
        let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-folders").join(test);
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(at.join("home/box")).unwrap();
        std::fs::write(at.join("home/note"), "x").unwrap();
        let env = Env {
            desktop: desktop::Dirs {
                home: at.join("home"),
                config_home: at.join("config"),
                data_home: at.join("data"),
                ..desktop::Dirs::default()
            },
            ops: ops::Dirs { data: at.join("data"), mounts: Vec::new() },
        };
        let mut ui = Ui::new(100, 30);
        let app = build(&mut ui, env, at.join("home"));
        (ui, app, at.join("home"))
    }

    /// Draws frames, which takes in the news, until `done` says so.
    fn until(ui: &mut Ui<Files>, app: &mut Files, done: impl Fn(&Files) -> bool) {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(app, &mut Vec::new());
            if done(app) {
                return;
            }
            assert!(Instant::now() < limit, "nothing came of it");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn press(ui: &mut Ui<Files>, app: &mut Files, ch: char, ctrl: bool) {
        let key = KeyEvent { ch, ctrl, ..KeyEvent::of(Key::Char) };
        ui.dispatch_key(app, &key);
    }

    #[test]
    fn a_file_is_cut_pasted_and_put_back() {
        let (mut ui, mut app, home) = window("app-cut");
        until(&mut ui, &mut app, |app| app.listing().len() == 2);
        press(&mut ui, &mut app, 'j', false);
        press(&mut ui, &mut app, 'x', true);
        press(&mut ui, &mut app, 'k', false);
        press(&mut ui, &mut app, 'l', false);
        until(&mut ui, &mut app, |app| app.tab().folder.path().ends_with("box"));
        press(&mut ui, &mut app, 'v', true);
        until(&mut ui, &mut app, |app| app.jobs.is_empty() && app.listing().len() == 1);
        assert!(home.join("box/note").exists() && !home.join("note").exists());
        assert_eq!(app.listing().targets(), [home.join("box/note")]);
        press(&mut ui, &mut app, 'u', false);
        until(&mut ui, &mut app, |app| app.jobs.is_empty() && app.listing().len() == 0);
        assert!(home.join("note").exists());
    }

    #[test]
    fn delete_goes_to_the_trash_of_the_given_folder() {
        let (mut ui, mut app, home) = window("app-trash");
        until(&mut ui, &mut app, |app| app.listing().len() == 2);
        press(&mut ui, &mut app, 'j', false);
        press(&mut ui, &mut app, 'D', false);
        until(&mut ui, &mut app, |app| app.jobs.is_empty() && app.listing().len() == 1);
        assert!(home.parent().unwrap().join("data/Trash/files/note").exists());
    }
}
