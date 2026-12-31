//! Disk use as a tab's view: the counts, kept so that none is made twice, and what can be done
//! to what is shown.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use qxtui::Point;
use qxtui::core::{ContextMenu, Id, MenuItem, Ui, WidgetId};
use qxtui::terminal::{Key, KeyEvent};

use super::jobs::shown;
use super::{Files, Msg, Spot, format};
use crate::ops::{self, Op, Step};
use crate::read::{Count, Within};
use crate::settings::View as ViewKind;
use crate::usage::{Cut, Piece, Saved, Scan, Source, UsageEvent, UsageView};

/// Past this many, the oldest count that no tab shows is let go.
const KEPT: usize = 4;

struct Counting {
    id: u64,
    count: Count,
    scan: Scan,
    /// The count of another day, while this one is not done.
    old: Option<Arc<Saved>>,
}

/// What a view's pieces come from.
#[derive(Clone)]
enum Shown {
    Old(Arc<Saved>),
    Live(Scan),
}

impl Shown {
    fn way(&self, path: &Path) -> Option<Vec<(u64, String)>> {
        match self {
            Self::Old(saved) => saved.way(path),
            Self::Live(scan) => scan.way(path),
        }
    }

    fn path(&self, keys: &[u64]) -> Option<PathBuf> {
        match self {
            Self::Old(saved) => saved.path(keys),
            Self::Live(scan) => scan.path(keys),
        }
    }

    /// The keys from the root to what is at `path`, a folder or a file, and its piece.
    fn find(&self, path: &Path) -> Option<(Vec<u64>, Piece)> {
        let keys =
            |path: &Path| Some(self.way(path)?.into_iter().map(|(key, _)| key).collect::<Vec<_>>());
        let source = self.source();
        if let Some(keys) = keys(path) {
            let piece = source(&keys, Cut::Rings)?;
            return Some((keys, piece));
        }
        // a way leads to folders only: a file is one of its folder's pieces
        let mut keys = keys(path.parent()?)?;
        let name = path.file_name()?.to_string_lossy();
        for piece in source(&keys, Cut::Rings)?.below.into_iter().filter(|piece| piece.name == name) {
            keys.push(piece.key);
            // two names on the disk can be written the same
            if self.path(&keys).as_deref() == Some(path) {
                return Some((keys, piece));
            }
            keys.pop();
        }
        None
    }

    fn source(&self) -> Source {
        match self.clone() {
            Self::Old(saved) => Box::new(move |keys, cut| saved.piece(keys, cut)),
            Self::Live(scan) => Box::new(move |keys, cut| scan.piece(keys, cut)),
        }
    }
}

/// The counts made, the last used at the end.
#[derive(Default)]
pub struct Counts {
    kept: Vec<Counting>,
    last: u64,
}

/// A tab's disk use view: its own, so that each tab keeps its place in it.
pub struct Usage {
    view: Id<UsageView>,
    count: u64,
    shown: Shown,
}

#[cfg(test)]
impl Counts {
    /// As after files was started again: only what is on the disk is left.
    pub(super) fn forget(&mut self) {
        self.kept.clear();
    }

    pub(super) fn made(&self) -> u64 {
        self.last
    }
}

impl Usage {
    pub(super) fn view(&self) -> Id<UsageView> {
        self.view
    }
}

#[cfg(test)]
impl Usage {
    pub(super) fn path(&self, keys: &[u64]) -> Option<PathBuf> {
        self.shown.path(keys)
    }
}

impl Files {
    /// Where the current tab is.
    pub(super) fn spot(&self) -> Spot {
        let tab = self.tab();
        Spot { path: tab.folder.path().to_owned(), usage: tab.usage.is_some() }
    }

    /// Whether the current tab's count has `path`, so that going there stays in disk use.
    pub(super) fn counts(&self, path: &Path) -> bool {
        self.tab().usage.as_ref().is_some_and(|usage| usage.shown.way(path).is_some())
    }

    pub(super) fn show_usage(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        // what is in an archive takes no room of its own on the disk
        if super::inside::split(&path).is_some() {
            ui.toast("Disk use is counted in a folder");
            return;
        }
        self.go_to(ui, Spot { path, usage: true });
    }

    /// The same folder in the list again.
    pub(super) fn leave_usage(&mut self, ui: &mut Ui<Self>) {
        let path = self.tab().folder.path().to_owned();
        self.go_to(ui, Spot { path, usage: false });
    }

    /// Escape's way out of disk use: a step backwards, which adds nothing to go back to.
    fn close_usage(&mut self, ui: &mut Ui<Self>) {
        let now = self.spot();
        let list = Spot { path: now.path.clone(), usage: false };
        let tab = &mut self.tabs[self.current];
        tab.back.pop_if(|spot| *spot == list);
        tab.forward.push(now);
        self.show(ui, list);
    }

    /// The list of the folder `path` is in, with the cursor on it.
    pub(super) fn reveal(&mut self, ui: &mut Ui<Self>, path: &Path) {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return };
        if path.symlink_metadata().is_err() {
            ui.toast(format!("{} is no longer there", path.display()));
            return;
        }
        self.go_to(ui, Spot { path: folder.to_owned(), usage: false });
        // a list that leaves it out would have the cursor on another, which the next key hits
        let unfiltered = !std::mem::take(&mut self.listing_mut().look.filter).is_empty();
        if name.as_bytes().starts_with(b".") && !self.hidden {
            self.toggle_hidden(ui);
        } else if unfiltered {
            self.filter(String::new());
        }
        self.listing_mut().await_name(name.to_owned());
    }

    /// Has the current tab's view show the folder at `path`, making the view and the count
    /// where there is none.
    pub(super) fn enter_usage(&mut self, ui: &mut Ui<Self>, path: &Path) {
        if let Some(usage) = &self.tab().usage
            && let Some(way) = usage.shown.way(path)
        {
            if let Some(view) = ui.get_mut(usage.view) {
                view.go(way);
            }
            return;
        }
        self.drop_usage(ui, self.current);
        let (count, shown, way) = self.count_of(ui, path);
        let mut view = UsageView::new(shown.source());
        view.go(way);
        if matches!(shown, Shown::Live(_)) {
            let counting = self.counts.kept.iter().find(|c| c.id == count);
            view.refresh(counting.map_or(0, |c| c.count.look().progress().left));
        }
        let view = ui.add(self.panes.holder[usize::from(self.tab().right)], view);
        if let Some(style) = ui.style_mut(view) {
            (style.grow, style.basis) = (1.0, Some(0.0));
        }
        ui.on(view, move |event| Some(Msg::Disk(view, event.clone())));
        self.tabs[self.current].usage = Some(Usage { view, count, shown });
        self.forget_counts();
    }

    /// The count that has `path`, else a new one, and what to show of it and the way there.
    fn count_of(&mut self, ui: &Ui<Self>, path: &Path) -> (u64, Shown, Vec<(u64, String)>) {
        let found = self.counts.kept.iter().enumerate().rev();
        let found = found
            .filter_map(|(at, c)| {
                let old = c
                    .old
                    .as_ref()
                    .and_then(|old| Some((at, Shown::Old(Arc::clone(old)), old.way(path)?)));
                old.or_else(|| Some((at, Shown::Live(c.scan.clone()), c.scan.way(path)?)))
            })
            .next();
        if let Some((at, shown, way)) = found {
            let counting = self.counts.kept.remove(at);
            let id = counting.id;
            self.counts.kept.push(counting);
            return (id, shown, way);
        }
        self.counts.last += 1;
        let (id, sender) = (self.counts.last, ui.sender());
        let old = Saved::read(&self.cache, path).map(Arc::new);
        let count = Count::files(path, move |p| sender.post(Msg::Counted(id, p.left)));
        let scan = Scan::new(count.clone(), false);
        let shown = old.clone().map_or_else(|| Shown::Live(scan.clone()), Shown::Old);
        self.counts.kept.push(Counting { id, count, scan, old });
        (id, shown, Vec::new())
    }

    /// When what the current tab shows was counted, if that was another day's work.
    pub(super) fn shows_old(&self) -> Option<SystemTime> {
        match &self.tab().usage.as_ref()?.shown {
            Shown::Old(saved) => Some(saved.at),
            Shown::Live(_) => None,
        }
    }

    /// The count is done: it takes over from the old one, and is kept for the next time.
    fn count_done(&mut self, ui: &mut Ui<Self>, id: u64) {
        let Some(counting) = self.counts.kept.iter_mut().find(|c| c.id == id) else { return };
        counting.old = None;
        let scan = counting.scan.clone();
        self.each_half(|app, at| {
            let Some(usage) = app.tabs[at].usage.as_mut().filter(|u| u.count == id) else {
                return;
            };
            let Shown::Old(old) = usage.shown.clone() else { return };
            let Some(view) = ui.get_mut(usage.view) else { return };
            let Some(folder) = old.path(&view.way()) else { return };
            // one that has gone since leads to the nearest above it
            let found = folder.ancestors().find_map(|p| Some((p, scan.way(p)?)));
            let Some((path, way)) = found else { return };
            usage.shown = Shown::Live(scan.clone());
            let new = scan.clone();
            view.take_over(usage.shown.source(), way, 0, move |was, is| {
                old.path(was).is_some_and(|path| new.path(is) == Some(path))
            });
            if path != folder {
                app.reread(ui, at, path.to_owned());
            }
        });
        self.titles(ui);
        let cache = self.cache.clone();
        // the window does not wait for the disk
        std::thread::spawn(move || {
            // a count that cannot be kept is only counted again the next time
            let _ = scan.keep().write(&cache);
        });
    }

    fn forget_counts(&mut self) {
        while self.counts.kept.len() > KEPT {
            let shown = |id| self.halves().any(|t| t.usage.as_ref().is_some_and(|u| u.count == id));
            let Some(at) = self.counts.kept.iter().position(|c| !shown(c.id)) else { return };
            self.counts.kept.remove(at);
        }
    }

    pub(super) fn drop_usage(&mut self, ui: &mut Ui<Self>, at: usize) {
        if let Some(usage) = self.tabs[at].usage.take()
            && !self.keeps(usage.view)
        {
            ui.remove(usage.view);
        }
    }

    /// Has the current tab's view show, or the folder's pane where it has none, and the keys go
    /// to whichever it is.
    pub(super) fn sync_usage(&mut self, ui: &mut Ui<Self>) {
        let sides = self.sides();
        let current = self.seen_in_use().usage;
        let beside = if sides.two { self.seen_at(!sides.right).usage } else { None };
        let right = usize::from(sides.right);
        for tab in self.halves() {
            if let Some(usage) = &tab.usage {
                let shows = [current, beside].contains(&Some(usage.view));
                ui.set_collapsed(usage.view, !shows);
            }
        }
        let panes = self.panes;
        // what played or read beside the list stops, and is shown anew on the way back
        if current.is_some() && self.viewing.is_none() {
            ui.with(self, panes.side, |preview, cx| preview.clear(cx));
            self.previewing = None;
        }
        ui.set_collapsed(panes.folder[right], current.is_some());
        ui.set_collapsed(panes.folder[1 - right], beside.is_some());
        let side = self.side && current.is_none();
        ui.set_collapsed(panes.side, !side);
        if std::mem::replace(&mut self.viewing, current) != current && self.open.is_none() {
            match current {
                Some(view) => ui.focus(view),
                None => ui.focus(self.pane()),
            }
        }
    }

    /// News of a count: its views take what it has now.
    pub(super) fn counted(&mut self, ui: &mut Ui<Self>, id: u64, left: u32) {
        if left == 0 {
            self.count_done(ui, id);
        }
        self.each_half(|app, at| {
            let Some(usage) = app.tabs[at].usage.as_ref().filter(|u| u.count == id) else {
                return;
            };
            // an old count stays as it is until the new one takes its place
            if matches!(usage.shown, Shown::Old(_)) {
                return;
            }
            let Some(view) = ui.get_mut(usage.view) else { return };
            let was = view.way();
            view.refresh(left);
            let now = view.way();
            // the folder in the middle went, and one above took its place
            if now != was
                && let Some(path) = usage.shown.path(&now)
            {
                app.reread(ui, at, path);
            }
        });
        self.titles(ui);
    }

    /// What was done in the view of one of the tabs.
    pub(super) fn disk_event(&mut self, ui: &mut Ui<Self>, view: Id<UsageView>, event: UsageEvent) {
        let found = self.tabs.iter().position(|t| t.usage.as_ref().is_some_and(|u| u.view == view));
        let Some(at) = found else { return };
        let Some(shown) = self.tabs[at].usage.as_ref().map(|u| u.shown.clone()) else { return };
        match event {
            UsageEvent::Entered(keys) => {
                let Some(path) = shown.path(&keys) else { return };
                let tab = &mut self.tabs[at];
                if tab.folder.path() != path {
                    tab.back.push(Spot { path: tab.folder.path().to_owned(), usage: true });
                    tab.forward.clear();
                    self.reread(ui, at, path);
                }
            }
            UsageEvent::Opened(keys) => {
                if let Some(path) = shown.path(&keys) {
                    self.open_file(ui, path);
                }
            }
            UsageEvent::Menu(keys, point) => {
                if let Some(path) = shown.path(&keys) {
                    self.disk_menu(ui, path, point);
                }
            }
        }
    }

    fn disk_menu(&mut self, ui: &mut Ui<Self>, path: PathBuf, at: Point) {
        let piece = path.clone();
        let mut trash = MenuItem::new("Move to trash", Msg::DiskTrash(path.clone()));
        trash.hint = Some("Del".to_owned());
        let mut delete = MenuItem::new("Delete for good", Msg::DiskDelete(path.clone()));
        delete.hint = Some("Shift+Del".to_owned());
        let items = vec![
            MenuItem::new("Open", Msg::DiskOpen(path.clone())),
            MenuItem::new("Show in the list", Msg::ShowInList(path)),
            MenuItem::separator(),
            trash,
            delete,
        ];
        let menu = ui.open(ContextMenu::new(items, at));
        self.disk_hold(ui, &piece, menu.into());
    }

    /// Keeps the piece of `path` marked in the picture and the list while `over` is open.
    fn disk_hold(&mut self, ui: &mut Ui<Self>, path: &Path, over: WidgetId) {
        let Some(usage) = &self.tab().usage else { return };
        let Some((keys, _)) = usage.shown.find(path) else { return };
        if let Some(view) = ui.get_mut(usage.view) {
            view.hold(keys, over);
        }
    }

    /// Opens what a piece of the rings stands for: a folder in the list, a file as ever.
    pub(super) fn disk_open(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        // the count knows, but a link to a folder is a file to it and opens as one
        if path.symlink_metadata().is_ok_and(|found| found.is_dir()) {
            self.go_to(ui, Spot { path, usage: false });
        } else {
            self.open_file(ui, path);
        }
    }

    /// The keys that mean something while disk use shows; the view has had them first. Those of
    /// the list are not among them: they would act on rows nobody sees.
    pub(super) fn disk_key(&mut self, ui: &mut Ui<Self>, key: &KeyEvent) -> bool {
        let ch = if key.key == Key::Char { key.ch } else { '\0' };
        if key.ctrl && matches!(ch, '1' | '2') {
            self.leave_usage(ui);
            self.set_view(if ch == '2' { ViewKind::Grid } else { ViewKind::Details });
        } else if key.key == Key::Escape {
            self.close_usage(ui);
        } else if key.is_ctrl('t') {
            let path = self.tab().folder.path().to_owned();
            self.new_tab(ui, path);
        } else if key.is_ctrl('w') {
            self.close_tab(ui, self.current);
        } else if key.is_ctrl('z') {
            self.undo(ui, false);
        } else if key.is_ctrl('y') {
            self.undo(ui, true);
        } else if key.is_ctrl('l') {
            self.ask_path(ui);
        } else if key.alt && key.key == Key::Left {
            self.back(ui);
        } else if key.alt && key.key == Key::Right {
            self.forward(ui);
        } else if key.alt && key.key == Key::Up {
            self.up(ui);
        } else if key.ctrl || key.alt {
            return false;
        } else {
            match key.key {
                Key::Backspace | Key::Left => self.up(ui),
                Key::Delete => {
                    let Some(path) = self.disk_chosen(ui) else { return true };
                    if key.shift {
                        self.disk_delete(ui, path);
                    } else {
                        self.disk_trash(ui, path);
                    }
                }
                Key::F5 => self.count_again(),
                Key::Char => match ch {
                    // searching is of the list
                    's' => self.open_find(ui, Within::Names),
                    'S' => self.open_find(ui, Within::Contents),
                    'h' | '-' => self.up(ui),
                    'D' => {
                        if let Some(path) = self.disk_chosen(ui) {
                            self.disk_trash(ui, path);
                        }
                    }
                    'u' => self.undo(ui, false),
                    'R' => self.count_again(),
                    ',' => self.open_settings(ui),
                    'b' => self.back(ui),
                    'B' => self.forward(ui),
                    '~' => {
                        let home = self.home().to_owned();
                        self.open(ui, home);
                    }
                    'q' => self.quit(ui),
                    ':' => self.ask_path(ui),
                    _ => return false,
                },
                _ => return false,
            }
        }
        true
    }

    fn disk_chosen(&self, ui: &mut Ui<Self>) -> Option<PathBuf> {
        let usage = self.tab().usage.as_ref()?;
        let keys = ui.get_mut(usage.view)?.on()?;
        usage.shown.path(&keys)
    }

    /// Moves it to the trash. Where the picture is of another day, the question is asked
    /// whatever the settings say.
    pub(super) fn disk_trash(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        if path.symlink_metadata().is_err() {
            ui.toast(format!("{} is no longer there", path.display()));
            return;
        }
        let ask = self.settings.ask_trash || self.shows_old().is_some();
        if let Some(question) = self.trash_these(ui, vec![path.clone()], ask) {
            self.disk_hold(ui, &path, question);
        }
    }

    /// Deletes it for good, after a question that no setting turns off.
    pub(super) fn disk_delete(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        if path.symlink_metadata().is_err() {
            ui.toast(format!("{} is no longer there", path.display()));
        } else if self.holds_the_view(&path) {
            ui.toast("What is being counted is not deleted from its own picture");
        } else if ops::mounted(&path) {
            ui.toast(format!("“{}” is a mounted drive and is not deleted", shown(&path)));
        } else {
            let told = self.told_of(&path);
            if let Some(question) = self.ask_delete(ui, vec![path.clone()], told) {
                self.disk_hold(ui, &path, question);
            }
        }
    }

    /// Whether the counted root or the folder in the middle is `path` or lies in it.
    fn holds_the_view(&self, path: &Path) -> bool {
        let id = self.tab().usage.as_ref().map(|usage| usage.count);
        let counted = self.counts.kept.iter().find(|c| Some(c.id) == id);
        let root = counted.map(|c| c.count.root());
        [root, Some(self.tab().folder.path())].into_iter().flatten().any(|f| f.starts_with(path))
    }

    /// What the count says `path` holds, for a question.
    fn told_of(&self, path: &Path) -> Vec<String> {
        let Some(usage) = &self.tab().usage else { return Vec::new() };
        let Some((_, piece)) = usage.shown.find(path) else { return Vec::new() };
        let size = format::size(piece.size);
        let counting = self.counts.kept.iter().find(|c| c.id == usage.count);
        // a file is counted whole at once
        let unfinished =
            piece.folder && counting.is_some_and(|c| !c.count.look().progress().is_done());
        let mut held = match (piece.folder, piece.files) {
            (false, _) => size,
            (true, 1) => format!("{size} in 1 file"),
            (true, files) => format!("{size} in {files} files"),
        };
        let mut told = Vec::new();
        match self.shows_old() {
            Some(at) => {
                let date = format::date(at, SystemTime::now());
                told.push(format!("Holds {held}, as counted {date}: it may have changed."));
            }
            None => {
                if unfinished {
                    held = format!("at least {held}; the count is not done");
                }
                told.push(format!("Holds {held}."));
            }
        }
        told.extend(piece.note.map(str::to_owned));
        told
    }

    /// Counts the folder in the middle and all below it once more.
    fn count_again(&mut self) {
        let Some(id) = self.tab().usage.as_ref().map(|usage| usage.count) else { return };
        if let Some(counting) = self.counts.kept.iter().find(|c| c.id == id) {
            counting.count.all_again(self.tab().folder.path());
        }
    }

    /// Something was done in these folders: the counts that have them read them again.
    pub(super) fn recount(&self, folders: &[PathBuf]) {
        for counting in &self.counts.kept {
            let root = counting.count.root();
            folders.iter().filter(|f| f.starts_with(root)).for_each(|f| counting.count.again(f));
        }
    }
}

/// The folders an operation takes from or puts into, as far as it says before it runs.
pub(super) fn touched_by(op: &Op) -> Vec<PathBuf> {
    let above = |path: &PathBuf| path.parent().map(Path::to_owned);
    match op {
        Op::Copy { into, .. } | Op::Extract { into, .. } => vec![into.clone()],
        Op::Move { sources, into } => {
            sources.iter().filter_map(above).chain([into.clone()]).collect()
        }
        Op::Trash(paths) | Op::Delete(paths) => paths.iter().filter_map(above).collect(),
        Op::Make { path, .. } => above(path).into_iter().collect(),
        Op::Compress { archive, .. } => above(archive).into_iter().collect(),
        Op::Resume(job) => vec![job.into.clone()],
        _ => Vec::new(),
    }
}

/// The folders what was done shows in.
pub(super) fn touched_in(steps: &[Step]) -> Vec<PathBuf> {
    let paths = steps.iter().flat_map(|step| match step {
        Step::Moved { from, to } => vec![from, to],
        Step::Created(path) | Step::Made { path, .. } | Step::Unmade { path, .. } => vec![path],
        Step::Trashed(trashed) => vec![&trashed.original, &trashed.file],
        _ => Vec::new(),
    });
    let mut folders: Vec<PathBuf> =
        paths.filter_map(|path| path.parent().map(Path::to_owned)).collect();
    folders.sort();
    folders.dedup();
    folders
}
