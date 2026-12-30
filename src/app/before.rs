//! Another folder, order or view comes in one frame: until its rows are there, with the pictures
//! that only have to be fetched, the window goes on showing what it did. Keys act on the new one
//! from the start.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qxtui::anim::AnimId;
use qxtui::core::Ui;

use super::model::Listing;
use super::views::{self, Mode};
use super::{Files, Msg};
use crate::read::State;
use crate::settings::FolderView;

/// How long what was left may stay. After this the new one shows as far as it has come.
const LONGEST: Duration = Duration::from_millis(200);

/// What the window goes on showing.
pub struct Before {
    path: PathBuf,
    listing: Listing,
    view: FolderView,
    back: bool,
    forward: bool,
    /// Runs since the last thing done; not yet where that is new.
    limit: Option<AnimId>,
    new: bool,
}

/// What is painted of a tab.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub path: &'a Path,
    pub listing: &'a Listing,
    pub view: FolderView,
    /// Whether there is a folder to go back to, and one to go forward to.
    pub back: bool,
    pub forward: bool,
}

impl Files {
    pub fn seen(&self) -> Seen<'_> {
        if let Some(before) = &self.before {
            let Before { path, listing, view, back, forward, .. } = before;
            return Seen { path, listing, view: *view, back: *back, forward: *forward };
        }
        let tab = self.tab();
        Seen {
            path: tab.folder.path(),
            listing: &tab.listing,
            view: tab.view,
            back: !tab.back.is_empty(),
            forward: !tab.forward.is_empty(),
        }
    }

    /// Called before something else is to show: what shows now stays until that is ready.
    pub fn leave(&mut self) {
        if let Some(before) = &mut self.before {
            before.new = true;
            return;
        }
        let Seen { path, listing, view, back, forward } = self.seen();
        // nothing has shown yet
        if listing.shown.is_none() {
            return;
        }
        let (path, listing) = (path.to_owned(), listing.clone());
        self.before = Some(Before { path, listing, view, back, forward, limit: None, new: true });
    }

    /// Goes over to what is to show if that is ready, else sees to what it needs.
    pub fn settle(&mut self, ui: &mut Ui<Self>) {
        let Some(before) = &mut self.before else { return };
        if std::mem::take(&mut before.new) {
            let limit = ui.after(LONGEST, || Msg::Late);
            if let Some(old) = before.limit.replace(limit) {
                ui.cancel(old);
            }
        }
        // without room for it there is nothing to wait for
        if self.arrange(ui).is_none_or(|rows| self.is_ready(rows)) {
            self.go_over(ui);
        }
    }

    pub fn go_over(&mut self, ui: &mut Ui<Self>) {
        if let Some(before) = self.before.take() {
            if let Some(limit) = before.limit {
                ui.cancel(limit);
            }
            self.titles(ui);
        }
    }

    /// Scrolls the current tab's folder to where it is to be, and asks for what is missing of
    /// the rows then in view. `None` while the pane has no room.
    pub fn arrange(&mut self, ui: &mut Ui<Self>) -> Option<Range<usize>> {
        let room = ui.rect(self.panes.folder);
        let mode = self.mode(self.tab().view, room.w);
        let flow = views::flow(self.listing(), mode, self.step(), room.w);
        // not laid out yet: scrolling to the cursor now would go by a room that isn't there
        if room.w < 1 || room.h <= flow.shape.head {
            return None;
        }
        self.across = flow.shape.across as isize;
        let listing = self.listing_mut();
        let mut offset = listing.offset;
        if std::mem::take(&mut listing.reveal) {
            offset = flow.reveal(offset, listing.cursor, room.h);
        }
        listing.scroll_to(&flow, room.h, offset);
        let shown = flow.shown(listing.offset, room.h);
        self.tab().folder.in_view(shown.clone());
        if let Mode::Grid(size) = mode {
            let cell = ui.cell_pixels();
            views::want(self, size, cell, shown.clone());
            views::draw_folders(self, ui, size, cell, shown.clone());
        } else {
            // no other view shows any
            self.pictures.rest();
            self.peeks.rest();
        }
        Some(shown)
    }

    /// Whether nothing would still change that comes by itself in a moment. A picture that has
    /// yet to be made doesn't count.
    fn is_ready(&self, rows: Range<usize>) -> bool {
        let listing = self.listing();
        let Some(shown) = listing.shown.as_ref().filter(|shown| shown.look == listing.look) else {
            return false;
        };
        let known = |at: usize| shown.get(at).is_none_or(|entry| entry.facts.is_some());
        let whole = match shown.state {
            State::Reading => shown.settled && rows.clone().all(known),
            _ => true,
        };
        let mode = self.mode(self.tab().view, self.width.get());
        whole && (mode == Mode::Details || views::has_pictures(self, rows))
    }
}
