//! Files dropped on the window from other programs.

use std::path::{Path, PathBuf};

use qxtui::core::{Drag, DropEffect, Offer, Ui};

use super::Files;
use super::carry::Carried;

impl Files {
    /// What a drop of `drag` on the folder `into` would do. Another program's files are
    /// copied, never moved: it may delete what it hears was moved while the job is still
    /// reading it.
    pub fn drop_effect(&self, drag: &Drag, into: &Path) -> DropEffect {
        if let Some(carried) = drag.payload().downcast_ref::<Carried>() {
            return self.carried_effect(carried, drag, into);
        }
        // among search results a paste is meant for the words
        let files =
            drag.offer().is_some_and(|offer| offer.has_files() && offer.allows(DropEffect::Copy));
        if files && self.tab().find.is_none() { DropEffect::Copy } else { DropEffect::None }
    }

    /// The same, and has the drag say so where `into` can't have what is dragged.
    pub fn drop_answer(&self, drag: &mut Drag, into: &Path) -> DropEffect {
        let effect = self.drop_effect(drag, into);
        let carried = drag.payload().downcast_ref::<Carried>();
        let refuses = |carried: &Carried| into == self.recent_file() || carried.holds(into);
        drag.refused |= effect == DropEffect::None && carried.is_some_and(refuses);
        effect
    }

    pub fn take_drop(&mut self, ui: &mut Ui<Self>, drag: &Drag, into: PathBuf) {
        if let Some(carried) = drag.payload().downcast_ref::<Carried>() {
            return self.put_carried(ui, carried, drag, into);
        }
        let pasted = drag.offer().is_some_and(Offer::is_pasted);
        let sources = drag.offer().map(Offer::paths).unwrap_or_default();
        self.take_files(ui, sources, into, pasted);
    }

    /// Another program's files, dropped on `into`.
    pub fn take_files(
        &mut self,
        ui: &mut Ui<Self>,
        mut sources: Vec<PathBuf>,
        into: PathBuf,
        pasted: bool,
    ) {
        // the list of recent files is a place with no folder behind it
        if into == self.recent_file() {
            ui.toast(if pasted { "Paste into a folder" } else { "Drop into a folder" });
            return;
        }
        if super::inside::within(&into) {
            ui.toast(super::inside::ONLY_LOOKED_INTO);
            return;
        }
        // dropped where it already is
        sources.retain(|source| source.parent() != Some(&into));
        let all = sources.len();
        sources.retain(|source| !into.starts_with(source));
        if sources.len() < all {
            ui.toast("A folder can't be dropped into itself");
        }
        // a path pasted with the trash open may not have been meant for it
        self.put(ui, sources, into, false, pasted || self.settings.ask_trash);
    }
}
