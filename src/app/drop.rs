//! Files dropped on the window from other programs.

use std::path::PathBuf;

use qxtui::core::{Drag, DropEffect, Offer, Ui};

use super::Files;
use crate::ops::Op;

impl Files {
    /// What a drop of `drag` on a folder would do. Another program's files are copied, never
    /// moved: it may delete what it hears was moved while the job is still reading it.
    pub fn drop_effect(&self, drag: &Drag) -> DropEffect {
        // among search results a paste is meant for the words
        let files =
            drag.offer().is_some_and(|offer| offer.has_files() && offer.allows(DropEffect::Copy));
        if files && self.tab().find.is_none() { DropEffect::Copy } else { DropEffect::None }
    }

    pub fn take_drop(&mut self, ui: &mut Ui<Self>, drag: &Drag, into: PathBuf) {
        let pasted = drag.offer().is_some_and(Offer::is_pasted);
        // the list of recent files is a place with no folder behind it
        if into == self.recent_file() {
            ui.toast(if pasted { "Paste into a folder" } else { "Drop into a folder" });
            return;
        }
        if super::inside::split(&into).is_some() {
            ui.toast("An archive is only looked into");
            return;
        }
        let mut sources = drag.offer().map(Offer::paths).unwrap_or_default();
        // dropped where it already is
        sources.retain(|source| source.parent() != Some(&into));
        let all = sources.len();
        sources.retain(|source| !into.starts_with(source));
        if sources.len() < all {
            ui.toast("A folder can't be dropped into itself");
        }
        if sources.is_empty() {
            return;
        }
        // what is copied into the trash's folder could never be restored
        if into.starts_with(self.env.ops.data.join("Trash")) {
            // a path pasted with the trash open may not have been meant for it
            self.trash_these(ui, sources, pasted || self.settings.ask_trash);
        } else {
            self.start(ui, Op::Copy { sources, into });
        }
        self.changed(ui);
    }
}
