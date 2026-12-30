//! Another folder, order or view comes in one frame: until its rows are there, with the pictures
//! that only have to be fetched, the window goes on showing what it did. Keys act on the new one
//! from the start. The same goes for a key that takes the cursor out of view among pictures.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qxtui::anim::AnimId;
use qxtui::core::{Id, Ui};

use super::model::Listing;
use super::views::{self, Mode};
use super::{Files, Msg};
use crate::read::State;
use crate::settings::FolderView;
use crate::usage::UsageView;

/// How long what was left may stay. After this the new one shows as far as it has come.
const LONGEST: Duration = Duration::from_millis(200);

/// The same where only the cursor went elsewhere: a key that is held must not stutter.
const MOVED: Duration = Duration::from_millis(100);

/// What the window goes on showing.
pub struct Before {
    path: PathBuf,
    listing: Listing,
    view: FolderView,
    step: i32,
    note: Option<String>,
    back: bool,
    forward: bool,
    /// Its disk use, where that showed, and whether the view goes with this.
    usage: Option<Id<UsageView>>,
    dropped: bool,
    /// Runs since the last thing done; not yet where that is new.
    limit: Option<AnimId>,
    new: bool,
    /// It is the same folder in the same view, only further up or down.
    moved: bool,
}

/// What is painted of a tab.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub path: &'a Path,
    pub listing: &'a Listing,
    pub view: FolderView,
    /// The rows from one line of the list to the next.
    pub step: i32,
    /// Its disk use, which is then painted in place of the listing.
    pub usage: Option<Id<UsageView>>,
    /// Whether there is a folder to go back to, and one to go forward to.
    pub back: bool,
    pub forward: bool,
}

impl Files {
    pub fn seen(&self) -> Seen<'_> {
        if let Some(before) = &self.before {
            return Seen {
                path: &before.path,
                listing: &before.listing,
                view: before.view,
                step: before.step,
                usage: before.usage,
                back: before.back,
                forward: before.forward,
            };
        }
        let tab = self.tab();
        Seen {
            path: tab.folder.path(),
            listing: &tab.listing,
            view: tab.view,
            step: self.step(),
            usage: self.usage_view(),
            back: !tab.back.is_empty(),
            forward: !tab.forward.is_empty(),
        }
    }

    /// What is said where there are no rows.
    pub fn note(&self) -> Option<String> {
        match &self.before {
            Some(before) => before.note.clone(),
            None => views::note(self.tab()),
        }
    }

    /// Called before something else is to show: what shows now stays until that is ready.
    pub fn leave(&mut self) {
        if let Some(before) = &mut self.before {
            (before.new, before.moved) = (true, false);
            return;
        }
        let Seen { path, listing, view, step, usage, back, forward } = self.seen();
        // nothing has shown yet
        if listing.shown.is_none() && usage.is_none() {
            return;
        }
        self.before = Some(Before {
            path: path.to_owned(),
            listing: listing.clone(),
            view,
            step,
            note: self.note(),
            back,
            forward,
            usage,
            dropped: false,
            limit: None,
            new: true,
            moved: false,
        });
    }

    /// The listing, for a key that moves the cursor. Further keys don't make the wait longer.
    pub fn moving(&mut self) -> &mut Listing {
        if self.is_grid() && self.before.is_none() {
            self.leave();
            if let Some(before) = &mut self.before {
                before.moved = true;
            }
        }
        self.listing_mut()
    }

    /// Whether a view of disk use that its tab has no more use for still shows, and goes later.
    pub fn keeps(&mut self, view: Id<UsageView>) -> bool {
        let before = self.before.as_mut().filter(|before| before.usage == Some(view));
        before.map(|before| before.dropped = true).is_some()
    }

    /// Goes over to what is to show if that is ready, else sees to what it needs.
    pub fn settle(&mut self, ui: &mut Ui<Self>) {
        let Some(before) = &mut self.before else { return };
        if std::mem::take(&mut before.new) {
            let longest = if before.moved { MOVED } else { LONGEST };
            let limit = ui.after(longest, || Msg::Late);
            if let Some(old) = before.limit.replace(limit) {
                ui.cancel(old);
            }
        }
        // disk use and the results of a search come as they are found, and without room for the
        // rows there is nothing to wait for
        let tab = self.tab();
        if tab.usage.is_some()
            || tab.find.is_some()
            || self.arrange(ui).is_none_or(|rows| self.is_ready(rows))
        {
            self.go_over(ui);
        }
    }

    pub fn go_over(&mut self, ui: &mut Ui<Self>) {
        if let Some(before) = self.before.take() {
            if let Some(limit) = before.limit {
                ui.cancel(limit);
            }
            if let Some(view) = before.usage {
                if before.dropped {
                    ui.remove(view);
                }
                // it had more room than the rows get beside the preview
                self.listing_mut().reveal = true;
            }
            self.titles(ui);
        }
    }

    /// Scrolls the current tab's folder to where it is to be, and asks for what is missing of
    /// the rows then in view. `None` while the pane has no room.
    pub fn arrange(&mut self, ui: &mut Ui<Self>) -> Option<Range<usize>> {
        // the pane has no room of its own while disk use has it
        let kept = self.before.as_ref().and_then(|before| before.usage);
        let room = kept.map_or_else(|| ui.rect(self.panes.folder), |view| ui.rect(view));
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
        // the rows of a search are not the folder's
        if self.tab().find.is_none() {
            self.tab().folder.in_view(shown.clone());
        }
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
        if let Some(before) = self.before.as_ref().filter(|before| before.moved) {
            return before.listing.offset == listing.offset || views::has_pictures(self, rows);
        }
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
