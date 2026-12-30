//! Opening a file: in the viewer where the preview can show its kind, else with the program the
//! desktop has for it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use qxtui::core::{Id, Ui};

use super::{Files, Msg};
use crate::desktop::apps::{self, Apps, Target};
use crate::desktop::mime::MimeDb;
use crate::desktop::{self, recent, run};
use crate::preview::{self, Preview, Viewer, ViewerEvent};
use crate::read::{self, Category, Entry, Shown};
use crate::settings::OpenFiles;

fn start(dirs: &desktop::Dirs, path: PathBuf) -> Result<(), String> {
    let types = MimeDb::load(dirs);
    let programs = Apps::load(dirs);
    let mime = types.of(&path);
    let program = *programs
        .for_mime(&types, &mime)
        .first()
        .ok_or_else(|| format!("No program opens {mime}"))?;
    let path_kept = path.clone();
    let commands = apps::commands(dirs, program, &[Target::Path(path)])
        .ok_or_else(|| "No terminal found".to_owned())?;
    for command in &commands {
        run::detached(dirs, command).map_err(|e| e.to_string())?;
    }
    note(dirs, &types, &path_kept);
    Ok(())
}

/// Puts the file among the recent ones; that it opened matters more than that it is listed.
fn note(dirs: &desktop::Dirs, types: &MimeDb, path: &Path) {
    if path.is_file() {
        let now = SystemTime::now();
        let _ = recent::add(dirs, path, &types.of(path), "files", "files %u", now);
    }
}

/// Opens the files with one program, by its id.
pub fn with(dirs: &desktop::Dirs, id: &str, paths: Vec<PathBuf>) -> Result<(), String> {
    let programs = Apps::load(dirs);
    let program = programs.get(id).ok_or_else(|| format!("{id} is gone"))?;
    let kept = paths.clone();
    let targets: Vec<_> = paths.into_iter().map(Target::Path).collect();
    let commands =
        apps::commands(dirs, program, &targets).ok_or_else(|| "No terminal found".to_owned())?;
    for command in &commands {
        run::detached(dirs, command).map_err(|e| e.to_string())?;
    }
    let types = MimeDb::load(dirs);
    for path in &kept {
        note(dirs, &types, path);
    }
    Ok(())
}

/// What the viewer goes through from the file it is opened on.
#[derive(Debug, Default, PartialEq)]
pub struct Way {
    paths: Vec<PathBuf>,
    /// Whose rows these are in the list; empty for a file that is in none.
    ids: Vec<read::Id>,
    at: usize,
    /// Whether they are all shown small under the one on the screen.
    has_strip: bool,
    /// Whether the desktop's program takes the first file if it can't be read after all.
    hands_on: bool,
}

/// The viewer that is open.
pub struct Open {
    viewer: Id<Viewer>,
    ids: Vec<read::Id>,
    /// The file that goes to the desktop's program if it can't be read after all.
    hands_on: Option<PathBuf>,
}

fn is_media(category: Category) -> bool {
    matches!(category, Category::Picture | Category::Video | Category::Sound)
}

/// Those of `shown` that are looked at together with `path`: the marked ones if there are
/// several, else pictures, videos and songs with their like, and other files with other files.
/// The ends of names tell, for opening every file of a large folder would take long.
fn way(
    path: PathBuf,
    is_media_itself: bool,
    shown: Option<&Shown>,
    marked: &HashSet<read::Id>,
) -> Way {
    let alone = |path| Way { paths: vec![path], has_strip: true, ..Way::default() };
    let Some(shown) = shown else { return alone(path) };
    let is_it =
        |entry: &Entry<'_>| path.file_name() == Some(entry.name) && shown.path_of(entry) == path;
    let category = |entry: &Entry<'_>| Category::of(entry.kind, entry.name);
    let is_folder = shown.iter().find(is_it).is_some_and(|entry| entry.is_folder());
    let several = marked.len() > 1;
    let with = |entry: &Entry<'_>| match category(entry) {
        Category::Folder => is_folder && !several,
        _ if several => marked.contains(&entry.id),
        other => !is_folder && is_media(other) == is_media_itself,
    };
    let mut way = Way { has_strip: is_media_itself || several, ..Way::default() };
    for entry in shown.iter() {
        let is_it = is_it(&entry);
        if is_it {
            way.at = way.paths.len();
        }
        if is_it || with(&entry) {
            way.paths.push(shown.path_of(&entry));
            way.ids.push(entry.id);
        }
    }
    // it may have left the list meanwhile
    if way.paths.get(way.at) != Some(&path) { alone(path) } else { way }
}

impl Files {
    /// Opens a file as Enter, a double click and the menu do: in the viewer if it can show the
    /// kind, unless the settings leave it to the desktop's program.
    pub fn open_file(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        self.choose(ui, path, self.settings.files == OpenFiles::Here, true);
    }

    /// Shows a file in the viewer, whatever it is.
    pub fn view_file(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        self.choose(ui, path, true, false);
    }

    /// Has the file looked at: its kind is in its first bytes, and the programs' files are many,
    /// so all of it happens off the window's thread.
    fn choose(&mut self, ui: &mut Ui<Self>, path: PathBuf, here: bool, hands_on: bool) {
        let (dirs, sender) = (self.env.desktop.clone(), ui.sender());
        let types = self.types.clone();
        // the rows of disk use are none of the list's
        let listing = self.tab().usage.is_none().then(|| self.listing());
        let shown = listing.and_then(|listing| listing.shown.clone());
        let marked = listing.map(|listing| listing.picked().clone()).unwrap_or_default();
        std::thread::spawn(move || {
            let kind = here.then(|| preview::kind_of(&path, &types)).flatten();
            let is_shown = kind.is_some_and(|kind| kind.has_view());
            if is_shown || !hands_on {
                let way = way(path, is_shown, shown.as_ref(), &marked);
                sender.post(Msg::View(Way { hands_on, ..way }));
            } else if let Err(error) = start(&dirs, path) {
                sender.post(Msg::Say(error));
            }
        });
    }

    /// Opens the viewer over the window.
    pub fn view(&mut self, ui: &mut Ui<Self>, way: Way) {
        // Enter pressed twice
        if self.open.is_some() {
            return;
        }
        let mut preview = Preview::new(self.types.clone(), self.thumbs.clone());
        // what plays beside the list goes on from there, and there only
        ui.with(self, self.panes.side, |side, cx| {
            preview.go_on(side.standing());
            let (volume, heard) = side.volume();
            preview.set_volume(volume, heard);
            side.clear(cx);
        });
        let hands_on = way.paths.get(way.at).filter(|_| way.hands_on).cloned();
        let mut viewer = Viewer::new(preview, way.paths, way.at);
        viewer.has_strip = way.has_strip;
        let viewer = ui.open(viewer);
        ui.on(viewer, |event| Some(Msg::Viewed(event)));
        self.open = Some(Open { viewer, ids: way.ids, hands_on });
    }

    pub fn viewed(&mut self, ui: &mut Ui<Self>, event: ViewerEvent) {
        let Some(open) = &mut self.open else { return };
        match event {
            ViewerEvent::Went(at) => {
                open.hands_on = None;
                let id = open.ids.get(at).copied();
                let shown = self.listing().shown.as_ref();
                if let Some(row) = id.and_then(|id| shown?.row_of(id)) {
                    self.listing_mut().point(row);
                }
            }
            ViewerEvent::Unreadable => {
                let viewer = open.viewer;
                if let Some(path) = open.hands_on.take() {
                    ui.close(viewer);
                    self.choose(ui, path, false, true);
                }
            }
            ViewerEvent::Closed { standing, volume: (volume, heard) } => {
                self.open = None;
                self.previewing = None;
                ui.with(self, self.panes.side, |side, _| {
                    side.go_on(standing);
                    side.set_volume(volume, heard);
                });
            }
        }
    }

    /// Has the viewer look again at a file that was written anew.
    pub fn view_again(&mut self, ui: &mut Ui<Self>, path: &Path) {
        if let Some(open) = &self.open {
            let viewer = open.viewer;
            ui.with(self, viewer, |viewer, cx| viewer.look_again(cx, path));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use qxtui::terminal::{Key, KeyEvent, MouseEvent, MouseKind};

    use super::super::tests::{key, press, until, window};
    use super::*;

    /// One dot.
    const DOT: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\
        \xc4\x89\0\0\0\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\0\x05\0\x01\xff\x89\x99=\x1d\0\0\0\0\
        IEND\xaeB`\x82";

    /// A folder with these files, the cursor on `on`.
    fn among(test: &str, files: &[(&str, &[u8])], on: &str) -> (Ui<Files>, Files, PathBuf) {
        let (mut ui, mut app, home) = window(test);
        for (name, bytes) in files {
            fs::write(home.join(name), bytes).unwrap();
        }
        let count = files.len() + 2;
        until(&mut ui, &mut app, |app| app.listing().len() == count && app.before.is_none());
        go(&mut app, on);
        (ui, app, home)
    }

    fn go(app: &mut Files, name: &str) {
        let row = app.listing().shown.as_ref().unwrap().row_named(name.as_ref()).unwrap();
        app.listing_mut().point(row);
    }

    fn here(app: &Files) -> String {
        let (path, _) = app.here().unwrap();
        path.file_name().unwrap().to_str().unwrap().to_owned()
    }

    /// The names the viewer goes through.
    fn way_of(ui: &Ui<Files>, app: &Files) -> Vec<String> {
        let viewer = ui.get(app.open.as_ref().unwrap().viewer).unwrap();
        let names = viewer.paths().iter().map(|path| path.file_name().unwrap());
        names.map(|name| name.to_str().unwrap().to_owned()).collect()
    }

    /// Draws frames until the window says this.
    fn says(ui: &mut Ui<Files>, app: &mut Files, words: &str) {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(app, &mut Vec::new());
            let all: String = (0..30).map(|y| ui.screen().row_text(y)).collect();
            if all.contains(words) {
                return;
            }
            assert!(Instant::now() < limit, "no {words:?} in {all}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn click(ui: &mut Ui<Files>, app: &mut Files, (x, y): (i32, i32), button: i32) {
        for kind in [MouseKind::Press, MouseKind::Release] {
            let (px, py, shift, ctrl, alt) = (-1, -1, false, false, false);
            let event = MouseEvent { x, y, button, kind, px, py, shift, ctrl, alt };
            ui.dispatch_mouse(app, &event);
        }
        ui.frame(app, &mut Vec::new());
    }

    /// Where on the screen these words begin.
    fn place_of(ui: &Ui<Files>, words: &str) -> (i32, i32) {
        let rows = (0..30).map(|y| (y, ui.screen().row_text(y)));
        let found = rows
            .filter_map(|(y, row)| Some((row.find(words).map(|at| row[..at].chars().count())?, y)));
        let (x, y) = found.last().unwrap();
        (x as i32, y)
    }

    #[test]
    fn a_double_click_and_the_menu_open_it_and_a_click_closes_it() {
        let files: [(&str, &[u8]); 2] = [("a.png", DOT), ("c.png", DOT)];
        let (mut ui, mut app, _) = among("open-click", &files, "a.png");
        ui.frame(&mut app, &mut Vec::new());
        let row = place_of(&ui, "c.png");
        click(&mut ui, &mut app, row, 0);
        assert!(app.open.is_none());
        click(&mut ui, &mut app, row, 0);
        until(&mut ui, &mut app, |app| app.open.is_some());
        assert_eq!((way_of(&ui, &app).len(), here(&app).as_str()), (2, "c.png"));
        // the sign that closes it
        ui.frame(&mut app, &mut Vec::new());
        let sign = (90..100).rev().find(|&x| ui.screen().row_text(2).chars().nth(x) == Some('×'));
        click(&mut ui, &mut app, (sign.unwrap() as i32, 2), 0);
        until(&mut ui, &mut app, |app| app.open.is_none());

        let row = place_of(&ui, "a.png");
        click(&mut ui, &mut app, row, 2);
        ui.frame(&mut app, &mut Vec::new());
        let (x, y) = place_of(&ui, "Open with…");
        click(&mut ui, &mut app, (x, y - 1), 0);
        until(&mut ui, &mut app, |app| app.open.is_some());
        assert_eq!(here(&app), "a.png");
        ui.frame(&mut app, &mut Vec::new());
        // beside it, on the window below
        click(&mut ui, &mut app, (0, 20), 0);
        until(&mut ui, &mut app, |app| app.open.is_none());
        assert_eq!(here(&app), "a.png");
    }

    #[test]
    fn a_picture_opens_among_its_like_and_the_cursor_goes_along() {
        let files: [(&str, &[u8]); 4] =
            [("a.png", DOT), ("b.txt", b"b"), ("c.png", DOT), ("d.mp4", b"d")];
        let (mut ui, mut app, _) = among("open-like", &files, "c.png");
        key(&mut ui, &mut app, Key::Enter);
        until(&mut ui, &mut app, |app| app.open.is_some());
        assert_eq!(way_of(&ui, &app), ["a.png", "c.png", "d.mp4"]);
        key(&mut ui, &mut app, Key::Left);
        ui.frame(&mut app, &mut Vec::new());
        assert_eq!(here(&app), "a.png");
        key(&mut ui, &mut app, Key::Escape);
        until(&mut ui, &mut app, |app| app.open.is_none());
        assert_eq!(here(&app), "a.png");
    }

    #[test]
    fn several_marked_files_are_the_ones_gone_through() {
        let files: [(&str, &[u8]); 4] =
            [("a.png", DOT), ("b.png", DOT), ("c.png", DOT), ("d.png", DOT)];
        let (mut ui, mut app, _) = among("open-marked", &files, "a.png");
        press(&mut ui, &mut app, 'm', false);
        go(&mut app, "d.png");
        press(&mut ui, &mut app, 'm', false);
        go(&mut app, "d.png");
        key(&mut ui, &mut app, Key::Enter);
        until(&mut ui, &mut app, |app| app.open.is_some());
        assert_eq!(way_of(&ui, &app), ["a.png", "d.png"]);
        key(&mut ui, &mut app, Key::Left);
        key(&mut ui, &mut app, Key::Escape);
        until(&mut ui, &mut app, |app| app.open.is_none());
        assert_eq!((here(&app).as_str(), app.listing().picked_count()), ("a.png", 2));
    }

    #[test]
    fn what_the_viewer_cannot_show_goes_to_the_desktops_program() {
        let bad = [&DOT[..30], b"nothing of a picture"].concat();
        let files: [(&str, &[u8]); 3] =
            [("a.png", DOT), ("bad.png", &bad), ("c.odt", b"PK\x03\x04 and more")];
        let (mut ui, mut app, _) = among("open-other", &files, "c.odt");
        key(&mut ui, &mut app, Key::Enter);
        says(&mut ui, &mut app, "No program opens application/");
        assert!(app.open.is_none());

        // by its first bytes a picture, and none after all
        let (mut ui, mut app, _) = among("open-bad", &files, "bad.png");
        key(&mut ui, &mut app, Key::Enter);
        until(&mut ui, &mut app, |app| app.open.is_some());
        until(&mut ui, &mut app, |app| app.open.is_none());
        says(&mut ui, &mut app, "No program opens image/png");

        let (mut ui, mut app, _) = among("open-set", &files, "a.png");
        app.settings.files = OpenFiles::Program;
        key(&mut ui, &mut app, Key::Enter);
        says(&mut ui, &mut app, "No program opens image/png");
        assert!(app.open.is_none());
        // Space looks at a file without opening it, whoever opens it
        ui.dispatch_key(&mut app, &KeyEvent::of(Key::Space));
        until(&mut ui, &mut app, |app| app.open.is_some());
        assert_eq!(way_of(&ui, &app), ["a.png", "bad.png"]);
    }
}
