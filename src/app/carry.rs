//! Dragging what is chosen from one place of the window onto another.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qxtui::Point;
use qxtui::core::{ContextMenu, Drag, DragData, DragLook, DropEffect, MenuItem, Offer, Ui};
use qxtui::terminal::MouseEvent;

use super::model::Take;
use super::{Files, Msg, peek};
use crate::ops::{Op, in_drive_trash};
use crate::read::State;
use crate::settings::Drag as Rule;

/// How long a drag rests on a folder before it is opened.
const REST: Duration = Duration::from_millis(700);

/// What a drag inside the window carries.
pub struct Carried {
    pub paths: Vec<PathBuf>,
    /// Some of them are folders: they are not all "files" then.
    folders: bool,
    all_folders: bool,
    /// The mount table as the drag began. The kernel answers it at once, where a question
    /// to a disk could hang.
    mounts: Vec<u8>,
    /// Out of an archive: it and what it calls them. They are unpacked, whatever the drop says.
    unpacked: Option<(PathBuf, Vec<PathBuf>)>,
}

impl Carried {
    /// The files another program can be given. An archive's entries are none until they
    /// are unpacked, so they stay in this window.
    fn leaving(&self) -> Option<Vec<PathBuf>> {
        self.unpacked.is_none().then(|| self.paths.clone())
    }

    /// As it would be with `folder` on a disk of its own.
    #[cfg(test)]
    pub fn across(&self, folder: &Path) -> Self {
        let mounts = format!("1 0 8:1 / / rw\n2 1 8:2 / {} rw\n", folder.display()).into_bytes();
        Self { paths: self.paths.clone(), unpacked: self.unpacked.clone(), mounts, ..*self }
    }

    /// All of them, where each is a folder of the disk: what can be kept in the sidebar.
    pub fn only_folders(&self) -> Option<&[PathBuf]> {
        (self.all_folders && self.unpacked.is_none()).then_some(&self.paths)
    }

    /// Those of them that a drop into `into` would do something with.
    fn sources(&self, into: &Path) -> Vec<PathBuf> {
        let moves = |path: &&PathBuf| path.parent() != Some(into) && !into.starts_with(path);
        self.paths.iter().filter(moves).cloned().collect()
    }

    /// Whether `into` is one of them or lies in one.
    pub(super) fn holds(&self, into: &Path) -> bool {
        self.paths.iter().any(|path| into.starts_with(path))
    }

    /// Whether all of them lie on the disk `into` is on.
    fn on_disk_of(&self, sources: &[PathBuf], into: &Path) -> bool {
        let there = disk_of(&self.mounts, into);
        sources
            .iter()
            .all(|source| disk_of(&self.mounts, source.parent().unwrap_or(source)) == there)
    }
}

/// The device of what is mounted over `path`, by a `mountinfo` table.
fn disk_of<'a>(mountinfo: &'a [u8], path: &Path) -> Option<&'a [u8]> {
    let mut held: Option<(usize, &[u8])> = None;
    for line in mountinfo.split(|&b| b == b'\n') {
        let mut parts = line.split(|&b| b == b' ').skip(2);
        let (Some(device), Some(at)) = (parts.next(), parts.nth(1)) else { continue };
        let at = peek::unescaped(at);
        let at = Path::new(OsStr::from_bytes(&at));
        let deep = at.components().count();
        // of two on one place the later covers the earlier
        if path.starts_with(at) && held.is_none_or(|(held, _)| deep >= held) {
            held = Some((deep, device));
        }
    }
    held.map(|(_, device)| device)
}

/// What letting go does with what is carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Move,
    Copy,
    /// Where it was let go, a menu asks which of the two.
    Ask,
}

/// Where a drop would go, as the widget under the pointer last said.
#[derive(Clone, PartialEq)]
pub struct Spot {
    pub into: PathBuf,
    /// Resting here opens it, in the half of this side; `None`: the half in use.
    pub opens: Option<Option<bool>>,
    /// It would be kept in the sidebar, and nothing moved.
    pub marks: bool,
}

/// A press that may become a drag, or a click.
pub struct Press {
    /// The entry it is on.
    at: usize,
    from: (i32, i32),
    /// What was held back until it is clear that nothing is dragged: a press on what is
    /// picked must not unpick the rest, which is to be carried along.
    held_back: Option<Take>,
    opens: bool,
    /// The entry it is on where that is in a column beside the folder in use, and whether it
    /// is a folder.
    beside: Option<(PathBuf, bool)>,
}

impl Press {
    /// The press changes nothing until it turns out to be a click.
    pub fn holds_back(&self) -> bool {
        self.held_back.is_some()
    }
}

impl Files {
    pub fn is_trash(&self, path: &Path) -> bool {
        path.starts_with(self.env.ops.data.join("Trash")) || in_drive_trash(path)
    }

    /// A press on the entry `at` of the pane in use. `None`: it is no beginning of a drag,
    /// and is dealt with as any press.
    pub fn may_carry(&self, event: &MouseEvent, at: Option<usize>) -> Option<Press> {
        let at = at.filter(|_| event.button == 0)?;
        let picked = self.listing().is_selected(at) && !event.shift;
        let how = if event.ctrl { Take::Toggle } else { Take::One };
        let plain = !event.ctrl && !event.shift;
        let one = self.settings.clicks == crate::settings::Clicks::One;
        let held_back = picked.then_some(how);
        Some(Press { at, from: (event.x, event.y), held_back, opens: plain && one, beside: None })
    }

    /// A press on an entry of another column.
    pub fn may_carry_beside(&self, event: &MouseEvent, path: PathBuf, folder: bool) -> Press {
        let from = (event.x, event.y);
        Press { at: 0, from, held_back: None, opens: false, beside: Some((path, folder)) }
    }

    /// Takes into use the folder `path` lies in, with the cursor on it.
    pub fn go_beside(&mut self, ui: &mut Ui<Self>, path: &Path) {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return };
        self.open(ui, folder.to_owned());
        self.listing_mut().seek(vec![name.to_owned()]);
    }

    /// Has the row menu of `path` open at `at` when its folder, just taken into use, shows it.
    pub fn menu_once_there(&mut self, path: PathBuf, at: Point) {
        self.menu_due = Some((path, at, self.listing().touched()));
    }

    /// Opens the menu that waits for its row, or forgets it once it can't come any more.
    pub(super) fn open_menu_due(&mut self, ui: &mut Ui<Self>) {
        let Some((path, at, touched)) = self.menu_due.take() else { return };
        let listing = self.listing();
        if listing.touched() != touched || path.parent() != Some(self.tab().folder.path()) {
            return;
        }
        if listing.targets() == std::slice::from_ref(&path) {
            return self.row_menu(ui, at);
        }
        if listing.shown.as_ref().is_none_or(|shown| matches!(shown.state, State::Reading)) {
            self.menu_due = Some((path, at, touched));
        }
    }

    /// The pointer moved with the button held: a drag, once it left the cell of the press.
    pub fn carry(
        &mut self,
        ui: &mut Ui<Self>,
        pane: qxtui::core::WidgetId,
        press: &Press,
        event: &MouseEvent,
    ) -> bool {
        if (event.x, event.y) == press.from {
            return false;
        }
        let paths = match &press.beside {
            Some((path, _)) => vec![path.clone()],
            None => self.listing().targets_whole(),
        };
        let folders = match &press.beside {
            Some((_, folder)) => *folder,
            None => self.listing().targets_hold_folder(),
        };
        // what is taken out of the trash by hand would leave its record behind
        if paths.iter().any(|path| self.is_trash(path)) {
            return false;
        }
        let label = match &paths[..] {
            [] => return false,
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => format!("{} {}", many.len(), if folders { "items" } else { "files" }),
        };
        let unpacked = self.members_of(&paths);
        if self.in_archive() && unpacked.is_none() {
            return false;
        }
        let carried = Carried {
            unpacked,
            folders,
            all_folders: match &press.beside {
                Some((_, folder)) => *folder,
                None => self.listing().targets_all_folders(),
            },
            mounts: std::fs::read("/proc/self/mountinfo").unwrap_or_default(),
            paths,
        };
        let (count, taken) = (carried.paths.len(), carried.paths.iter().cloned().collect());
        let files = carried.leaving();
        let look = DragLook { coming: true, ..DragLook::default() };
        let said = label.clone();
        let data =
            DragData { payload: Box::new(carried), label, count, look, ..DragData::default() };
        let begun = ui.begin_drag(pane, data, Point::new(event.x, event.y));
        if begun {
            // before the look: with it the drag is ready to leave the window
            if let Some(files) = files {
                ui.drag_files(files);
            }
            self.dress_drag(ui, press.at, &said, taken);
            self.status(ui);
        }
        begun
    }

    /// The press ended where it began, so it was a click.
    pub fn clicked(&mut self, ui: &mut Ui<Self>, press: Press, at: Option<usize>) {
        if let Some((path, _)) = &press.beside {
            self.go_beside(ui, path);
            return self.changed(ui);
        }
        if at != Some(press.at) {
            return;
        }
        if let Some(how) = press.held_back {
            self.listing_mut().take(press.at, how);
        }
        if press.opens {
            self.enter(ui);
        }
        self.changed(ui);
    }

    /// What a drag inside the window would do on `into`. `None`: nothing.
    fn how(&self, carried: &Carried, drag: &Drag, into: &Path) -> Option<How> {
        let sources = carried.sources(into);
        let by_disk = || match carried.on_disk_of(&sources, into) {
            true => How::Move,
            false => How::Copy,
        };
        Some(match () {
            () if sources.is_empty() || into == self.recent_file() => return None,
            // taken, so that the drop can say why it does nothing
            () if super::inside::within(into) => How::Copy,
            () if carried.unpacked.is_some() && self.is_trash(into) => return None,
            () if carried.unpacked.is_some() => How::Copy,
            () if self.is_trash(into) => How::Move,
            // a held key says it for this one drag
            () if drag.ctrl() => How::Copy,
            () if drag.shift() => How::Move,
            () => match self.settings.drag {
                Rule::Disk => by_disk(),
                Rule::Ask => How::Ask,
                Rule::Move => How::Move,
                Rule::Copy => How::Copy,
            },
        })
    }

    pub(super) fn carried_effect(&self, carried: &Carried, drag: &Drag, into: &Path) -> DropEffect {
        match self.how(carried, drag, into) {
            None => DropEffect::None,
            Some(How::Copy) => DropEffect::Copy,
            Some(How::Move | How::Ask) => DropEffect::Move,
        }
    }

    pub(super) fn put_carried(
        &mut self,
        ui: &mut Ui<Self>,
        carried: &Carried,
        drag: &Drag,
        into: PathBuf,
    ) {
        if let Some(how) = self.how(carried, drag, &into) {
            if let Some((archive, only)) = &carried.unpacked
                && !super::inside::within(&into)
            {
                return self.unpack(ui, archive.clone(), only.clone(), into);
            }
            self.drop_carried(ui, carried.sources(&into), into, how, drag.at());
        }
    }

    /// Does what letting go at `at` asked for.
    pub fn drop_carried(
        &mut self,
        ui: &mut Ui<Self>,
        sources: Vec<PathBuf>,
        into: PathBuf,
        how: How,
        at: Point,
    ) {
        if how != How::Ask {
            return self.put(ui, sources, into, how == How::Move, self.settings.ask_trash);
        }
        let item = |label: &str, how| {
            MenuItem::new(label, Msg::Put(sources.clone(), into.clone(), how, at))
        };
        let items = vec![item("Move here", How::Move), item("Copy here", How::Copy)];
        ui.open(ContextMenu::new(items, at));
    }

    /// Moves or copies `sources` into `into`, which may be the trash.
    pub fn put(
        &mut self,
        ui: &mut Ui<Self>,
        sources: Vec<PathBuf>,
        into: PathBuf,
        moving: bool,
        ask: bool,
    ) {
        if sources.is_empty() {
            return;
        }
        if super::inside::within(&into) {
            ui.toast(super::inside::ONLY_LOOKED_INTO);
            return;
        }
        // what is copied into the trash's folder could never be restored
        if self.is_trash(&into) {
            self.trash_these(ui, sources, ask);
        } else if moving {
            self.start(ui, Op::Move { sources, into });
        } else {
            self.start(ui, Op::Copy { sources, into });
        }
        self.changed(ui);
    }

    /// Called as the drag of `pane` moves: says in the bottom line what letting go would do,
    /// and starts the wait that opens a folder rested on.
    pub fn carried_moved(&mut self, ui: &mut Ui<Self>, drag: &Drag) {
        let spot = drag.target().and_then(|_| self.spot.borrow().clone());
        self.says =
            spot.as_ref().zip(drag.payload().downcast_ref::<Carried>()).map(|(spot, carried)| {
                let sources = match spot.marks {
                    true => carried.paths.clone(),
                    false => carried.sources(&spot.into),
                };
                let what = match &sources[..] {
                    [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    many => format!(
                        "{} {}",
                        many.len(),
                        if carried.folders { "items" } else { "files" }
                    ),
                };
                let verb = match self.how(carried, drag, &spot.into) {
                    Some(How::Copy) => "Copy",
                    Some(How::Ask) => "Move or copy",
                    _ => "Move",
                };
                let to = match spot.into.file_name() {
                    _ if self.is_trash(&spot.into) => "the Trash".to_owned(),
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => "/".to_owned(),
                };
                if spot.marks {
                    return format!("Add {what} to the sidebar");
                }
                match super::inside::within(&spot.into) {
                    true => super::inside::ONLY_LOOKED_INTO.to_owned(),
                    false => format!("{verb} {what} to {to}"),
                }
            });
        self.says = self.says.take().or_else(|| self.taken_said());
        let rests = spot.and_then(|spot| Some((spot.into, spot.opens?)));
        if self.rest.as_ref().map(|rest| &rest.0) != rests.as_ref() {
            if let Some((_, timer)) = self.rest.take() {
                ui.cancel(timer);
            }
            self.rest = rests.map(|on| {
                let (path, side) = on.clone();
                (on, ui.after(REST, move || Msg::Rested(path.clone(), side)))
            });
        }
        self.status(ui);
    }

    pub fn carried_ended(&mut self, ui: &mut Ui<Self>) {
        (self.says, *self.spot.get_mut()) = (None, None);
        if let Some((_, timer)) = self.rest.take() {
            ui.cancel(timer);
        }
        self.undress_drag(ui);
        self.status(ui);
    }

    pub fn over_tab(&self, drag: &Drag, tab: usize) -> DropEffect {
        // where it was let go nobody says: no tab is meant
        if drag.offer().is_some_and(|offer: &Offer| !offer.is_placed()) {
            return DropEffect::None;
        }
        let Some(into) = self.tabs.get(tab).map(|tab| tab.folder.path().to_owned()) else {
            return DropEffect::None;
        };
        let effect = self.drop_effect(drag, &into);
        if effect != DropEffect::None {
            *self.spot.borrow_mut() = Some(Spot { into, opens: None, marks: false });
        }
        effect
    }

    /// The message that does what a drop on a tab asks for.
    pub fn tab_drop(&self, drag: &Drag, tab: usize) -> Option<Msg> {
        let into = self.tabs.get(tab)?.folder.path().to_owned();
        if let Some(carried) = drag.payload().downcast_ref::<Carried>() {
            let how = self.how(carried, drag, &into)?;
            if let Some((archive, only)) = &carried.unpacked
                && !super::inside::within(&into)
            {
                return Some(Msg::Unpack(archive.clone(), only.clone(), into));
            }
            return Some(Msg::Put(carried.sources(&into), into, how, drag.at()));
        }
        let offer = drag.offer()?;
        Some(Msg::Dropped(offer.paths(), into, offer.is_pasted()))
    }

    /// The wait on a folder is over.
    pub fn rested(&mut self, ui: &mut Ui<Self>, path: PathBuf, side: Option<bool>) {
        let still = ui.drag().is_some_and(|drag| drag.target().is_some())
            && self.spot.borrow().as_ref().is_some_and(|spot| spot.into == path);
        if !still {
            return;
        }
        if side.is_some_and(|right| self.tabs[self.current].right != right) {
            self.turn_half(ui);
        }
        let listing = self.listing();
        // a place of the sidebar is no row, although one may be of the same folder
        let shown = listing.shown.as_ref().filter(|shown| side.is_some() && shown.is_tree());
        let row = shown.and_then(|shown| {
            let way = path.strip_prefix(shown.path()).ok()?;
            shown.row_named(way.as_os_str())
        });
        match row {
            Some(at) => self.fold(at, true),
            None => self.open(ui, path),
        }
        self.changed(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_are_on_disk_leave_the_window() {
        let carried = |unpacked| Carried {
            paths: vec!["/a/b".into()],
            folders: false,
            all_folders: false,
            mounts: Vec::new(),
            unpacked,
        };
        assert_eq!(carried(None).leaving(), Some(vec!["/a/b".into()]));
        let archive = Some(("/a.zip".into(), vec!["b".into()]));
        assert_eq!(carried(archive).leaving(), None);
    }

    #[test]
    fn a_disk_is_what_is_mounted_over_a_path() {
        let mounts = b"22 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
            30 22 0:40 / /home rw - btrfs /dev/sdb rw\n\
            31 22 0:40 /x /srv/two\\040words rw - btrfs /dev/sdb rw\n\
            32 30 8:17 / /home/me/stick rw - vfat /dev/sdc1 rw\n";
        let of = |path: &str| disk_of(mounts, Path::new(path));
        assert_eq!(of("/etc"), Some(&b"8:1"[..]));
        assert_eq!(of("/home/me"), of("/srv/two words/a"));
        assert_eq!(of("/home/me/stick/a"), Some(&b"8:17"[..]));
        assert_eq!(of("/home/me/sticks"), of("/home"));
    }
}
