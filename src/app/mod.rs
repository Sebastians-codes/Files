//! The window.

mod details;
mod format;
mod mock;
mod model;
mod paint;
mod pathbar;
mod sidebar;

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use qxtui::Point;
use qxtui::core::canvas::Sign;
use qxtui::core::{App, ContextMenu, Id, MenuItem, Styled, Ui};
use qxtui::terminal::{Key, KeyEvent, PosixTerminal};
use qxtui::widgets::{Container, Label, Split, TabStrip, TabsEvent};

use details::Details;
use model::{Listing, Take};
use pathbar::PathBar;
use sidebar::{Item, Sidebar};

const SIDEBAR: i32 = 24;

struct Tab {
    path: PathBuf,
    listing: Listing,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl Tab {
    fn title(&self, home: &Path) -> String {
        if self.path == home {
            return "Home".to_owned();
        }
        self.path.file_name().map_or_else(|| "/".to_owned(), |n| n.to_string_lossy().into_owned())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    MoveTab(usize, usize),
    Enter,
    OpenInTab,
    Back,
}

struct Files {
    home: PathBuf,
    places: Vec<Item>,
    tabs: Vec<Tab>,
    current: usize,
    strip: Id<TabStrip>,
    status: Id<Label>,
    /// The first `g` of `gg`, the first `y` of `yy` and so on.
    pending: Option<char>,
}

impl Files {
    fn tab(&self) -> &Tab {
        &self.tabs[self.current]
    }

    fn listing(&self) -> &Listing {
        &self.tabs[self.current].listing
    }

    fn listing_mut(&mut self) -> &mut Listing {
        &mut self.tabs[self.current].listing
    }

    fn read(path: &Path) -> Listing {
        let _ = path;
        Listing::new(mock::rows(SystemTime::now()))
    }

    /// Shows `path` in the current tab.
    fn show(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let tab = &mut self.tabs[self.current];
        let mut listing = Files::read(&path);
        (listing.column, listing.reversed) = (tab.listing.column, tab.listing.reversed);
        // going up leaves the cursor on the folder that was left
        if let Ok(below) = tab.path.strip_prefix(&path)
            && let Some(first) = below.iter().next()
            && let Some(at) = listing.rows.iter().position(|row| row.name == first)
        {
            listing.take(at, Take::One);
        }
        (tab.path, tab.listing) = (path, listing);
        self.titles(ui);
    }

    fn open(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let tab = &mut self.tabs[self.current];
        if tab.path == path {
            return;
        }
        tab.back.push(tab.path.clone());
        tab.forward.clear();
        self.show(ui, path);
    }

    fn back(&mut self, ui: &mut Ui<Self>) {
        let tab = &mut self.tabs[self.current];
        if let Some(path) = tab.back.pop() {
            tab.forward.push(tab.path.clone());
            self.show(ui, path);
        }
    }

    fn forward(&mut self, ui: &mut Ui<Self>) {
        let tab = &mut self.tabs[self.current];
        if let Some(path) = tab.forward.pop() {
            tab.back.push(tab.path.clone());
            self.show(ui, path);
        }
    }

    fn up(&mut self, ui: &mut Ui<Self>) {
        if let Some(above) = self.tab().path.parent() {
            let above = above.to_owned();
            self.open(ui, above);
        }
    }

    /// The folder under the cursor, if it is one.
    fn folder_here(&self) -> Option<PathBuf> {
        let tab = self.tab();
        let row = tab.listing.rows.get(tab.listing.cursor)?;
        row.dir.then(|| tab.path.join(&row.name))
    }

    fn enter(&mut self, ui: &mut Ui<Self>) {
        if let Some(path) = self.folder_here() {
            self.open(ui, path);
        }
    }

    fn new_tab(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let listing = Files::read(&path);
        let tab = Tab { path, listing, back: Vec::new(), forward: Vec::new() };
        self.tabs.insert(self.current + 1, tab);
        self.current += 1;
        self.titles(ui);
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
            strip.set_titles(self.tabs.iter().map(|tab| tab.title(&self.home)));
            strip.set_selected(self.current);
        }
    }

    fn menu(&mut self, ui: &mut Ui<Self>, at: Point, on_row: bool) {
        let item = |label: &str, key: &str, msg: Option<Msg>| {
            let mut item = MenuItem::new(label, msg.unwrap_or(Msg::Back));
            item.hint = (!key.is_empty()).then(|| key.to_owned());
            item.enabled = msg.is_some();
            item
        };
        // greyed until the operations are wired
        let items = match on_row {
            true => vec![
                item("Open", "Enter", Some(Msg::Enter)),
                item("Open in new tab", "", Some(Msg::OpenInTab)),
                MenuItem::separator(),
                item("Cut", "Ctrl+X", None),
                item("Copy", "Ctrl+C", None),
                item("Rename", "r", None),
                item("Move to trash", "Del", None),
                MenuItem::separator(),
                item("Properties", "Alt+Enter", None),
            ],
            false => vec![
                item("New folder", "a", None),
                item("Paste", "Ctrl+V", None),
                MenuItem::separator(),
                item("Back", "b", Some(Msg::Back)),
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
        let mut said = format!(" {}", count(listing.rows.len(), "item"));
        let picked = listing.picked().count();
        if picked > 0 {
            let bytes = listing.picked().filter(|row| !row.dir).filter_map(|row| row.size).sum();
            said += &format!(" · {picked} selected, {}", format::size(bytes));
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
            let path = self.tab().path.clone();
            self.new_tab(ui, path);
        } else if key.is_ctrl('w') {
            self.close_tab(ui, self.current);
        } else if key.is_ctrl('a') {
            self.listing_mut().pick_all();
        } else if key.is_ctrl('d') || key.key == Key::PageDown {
            self.listing_mut().step(page, key.shift);
        } else if key.is_ctrl('u') && key.key == Key::Char || key.key == Key::PageUp {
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
                Key::Escape => self.listing_mut().clear(),
                Key::Tab => self.turn_tab(ui, 1),
                Key::BackTab => self.turn_tab(ui, self.tabs.len() - 1),
                Key::Char if !key.ctrl && !key.alt => match ch {
                    'j' => self.listing_mut().step(1, false),
                    'k' => self.listing_mut().step(-1, false),
                    'g' if pending == Some('g') => self.listing_mut().step(isize::MIN, false),
                    'g' => self.pending = Some('g'),
                    'G' => self.listing_mut().step(isize::MAX, false),
                    'h' | '-' => self.up(ui),
                    'l' => self.enter(ui),
                    'm' => self.listing_mut().mark(),
                    'V' => self.listing_mut().toggle_visual(),
                    'b' => self.back(ui),
                    '~' => {
                        let home = self.home.clone();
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
                let path = self.home.clone();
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
            Msg::Enter => self.enter(ui),
            Msg::OpenInTab => {
                if let Some(path) = self.folder_here() {
                    self.new_tab(ui, path);
                }
            }
            Msg::Back => self.back(ui),
        }
        self.changed(ui);
    }

    fn on_key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) {
        if self.key(ui, key) {
            self.changed(ui);
        }
    }
}

fn places(home: &Path) -> Vec<Item> {
    let place = |name: &str, path: PathBuf, sign: Sign| Item::Place {
        name: name.to_owned(),
        path,
        sign,
        full: None,
    };
    let drive = |name: &str, path: &str, full: u8| Item::Place {
        name: name.to_owned(),
        path: path.into(),
        sign: Sign::Save,
        full: Some(full),
    };
    vec![
        Item::Head("PLACES"),
        place("Home", home.to_owned(), Sign::Folder),
        place("Documents", home.join("Documents"), Sign::File),
        place("Downloads", home.join("Downloads"), Sign::ArrowDown),
        place("Pictures", home.join("Pictures"), Sign::Folder),
        place("Music", home.join("Music"), Sign::Play),
        place("Videos", home.join("Videos"), Sign::Play),
        place("Trash", home.join(".local/share/Trash/files"), Sign::Delete),
        Item::Gap,
        Item::Head("DEVICES"),
        drive("System", "/", 63),
        drive("Data", "/mnt/data", 93),
        Item::Gap,
        Item::Head("NETWORK"),
        place("nas", "/mnt/nas".into(), Sign::Terminal),
    ]
}

/// The window on `home`, without a terminal yet.
fn build(ui: &mut Ui<Files>, home: PathBuf, start: PathBuf) -> Files {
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
    let listing = Files::read(&start);
    let mut files = Files {
        places: places(&home),
        tabs: vec![Tab { path: start, listing, back: Vec::new(), forward: Vec::new() }],
        home,
        current: 0,
        strip,
        status,
        pending: None,
    };
    files.titles(ui);
    files.status(ui);
    files
}

/// Opens the window and runs it until it is closed.
pub fn run() -> io::Result<()> {
    let mut ui = Ui::<Files>::new(80, 24);
    ui.connect(PosixTerminal::new()?)?;
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let start = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let mut files = build(&mut ui, home, start);
    ui.run(&mut files);
    Ok(())
}
