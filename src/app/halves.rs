//! Two folders side by side in a tab. The tab in the strip is the half in use, and the other
//! waits inside it, so that whatever acts on "the tab" cannot act on the half not in use.
//! Going over to the other half swaps the two.

use std::path::PathBuf;

use qxtui::core::{Cx, Id, Ui, WidgetId};
use qxtui::widgets::Split;

use super::{Files, LEAST_BESIDE, Msg, Spot, Tab, views::Pane};
use crate::ops::Op;

impl Files {
    /// The tab's half in use; while the other is being drawn or scrolled, that one.
    pub(super) fn tab(&self) -> &Tab {
        let tab = &self.tabs[self.current];
        match &tab.other {
            Some(other) if self.aside.get() => other,
            _ => tab,
        }
    }

    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        let aside = self.aside.get();
        let tab = &mut self.tabs[self.current];
        if aside && tab.other.is_some() {
            return tab.other.as_mut().expect("just seen");
        }
        tab
    }

    /// Has `tab` and `listing` speak of the half on this side until it is set back.
    pub(super) fn look_at_side(&self, right: bool) {
        self.aside.set(self.tabs[self.current].right != right);
    }

    /// Every half of every tab.
    pub(super) fn halves(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().flat_map(|tab| std::iter::once(tab).chain(tab.other.as_deref()))
    }

    /// Makes the other half of the tab at `at` the one in `tabs`, if it has one.
    pub(super) fn swap_halves(&mut self, at: usize) -> bool {
        let tab = &mut self.tabs[at];
        let Some(mut other) = tab.other.take() else { return false };
        std::mem::swap(tab, &mut *other);
        tab.other = Some(other);
        true
    }

    /// Does `f` with every half in turn standing at its tab's place in `tabs`.
    pub(super) fn each_half(&mut self, mut f: impl FnMut(&mut Self, usize)) {
        for at in 0..self.tabs.len() {
            f(self, at);
            if self.swap_halves(at) {
                f(self, at);
                self.swap_halves(at);
            }
        }
    }

    /// The pane of the half in use.
    pub(super) fn pane(&self) -> Id<Pane> {
        self.panes.folder[usize::from(self.tabs[self.current].right)]
    }

    /// Goes over to the other half.
    pub(super) fn turn_half(&mut self, ui: &mut Ui<Self>) {
        if !self.swap_halves(self.current) {
            return;
        }
        self.pending = None;
        self.titles(ui);
        self.fit_halves(ui);
        self.sync_usage(ui);
        self.focus_folder(ui);
    }

    /// The keys go to what the half in use shows.
    pub(super) fn focus_folder(&mut self, ui: &mut Ui<Self>) {
        match self.viewing {
            Some(view) => ui.focus(view),
            None => ui.focus(self.pane()),
        }
    }

    /// A press in the half not in use takes it into use, and then does what it always does.
    pub(super) fn pressed_at(&mut self, ui: &mut Ui<Self>, x: i32, y: i32) {
        let tab = &self.tabs[self.current];
        if tab.other.is_none() {
            return;
        }
        let other = self.panes.column[usize::from(!tab.right)].raw();
        let mut at: Option<WidgetId> = ui.widget_at(self, x, y);
        while let Some(id) = at {
            if id == other {
                self.turn_half(ui);
                self.changed(ui);
                return;
            }
            at = ui.parent(id);
        }
    }

    /// Whether the window is wide enough for both halves of a tab that has two.
    fn both_fit(&self, width: i32) -> bool {
        width <= 0 || width > 2 * LEAST_BESIDE.0
    }

    /// Shows the sides the current tab has and there is room for.
    pub(super) fn fit_halves(&self, ui: &mut Ui<Self>) {
        let tab = &self.tabs[self.current];
        let both = tab.other.is_some() && self.both_fit(ui.rect(self.panes.halves).w);
        for right in [false, true] {
            let at = usize::from(right);
            ui.set_collapsed(self.panes.column[at], !both && tab.right != right);
            ui.set_collapsed(self.panes.path[at], !both);
        }
        ui.set_collapsed(self.panes.page_path, both);
    }

    /// The same from within a pane's frame.
    pub(super) fn fit_halves_in(&self, cx: &mut Cx<'_, Self, ()>) {
        let tab = &self.tabs[self.current];
        let both = tab.other.is_some() && self.both_fit(cx.ui.rect_of(self.panes.halves).w);
        for right in [false, true] {
            let at = usize::from(right);
            cx.ui.set_collapsed(self.panes.column[at], !both && tab.right != right);
            cx.ui.set_collapsed(self.panes.path[at], !both);
        }
        cx.ui.set_collapsed(self.panes.page_path, both);
    }

    /// Gives the current tab a second half on `path`, beside the one in use.
    pub(super) fn add_half(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let mut other = self.tab_on(ui, path);
        other.right = !self.tabs[self.current].right;
        self.tabs[self.current].other = Some(Box::new(other));
    }

    /// Opens or closes the second half; closing keeps the one in use.
    pub(super) fn show_two(&mut self, ui: &mut Ui<Self>, two: bool) {
        if two == self.tabs[self.current].other.is_some() {
            return;
        }
        if two {
            let path = self.tab().folder.path().to_owned();
            self.add_half(ui, path);
        } else if self.swap_halves(self.current) {
            self.drop_usage(ui, self.current);
            self.swap_halves(self.current);
            self.tabs[self.current].other = None;
        }
        self.fit_halves(ui);
        self.sync_usage(ui);
        self.focus_folder(ui);
    }

    pub(super) fn toggle_two(&mut self, ui: &mut Ui<Self>) {
        let two = self.tabs[self.current].other.is_some();
        self.show_two(ui, !two);
    }

    /// Opens `path` in the other half, which the tab is given if it has none.
    pub(super) fn open_beside(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        if self.tabs[self.current].other.is_none() {
            self.add_half(ui, path);
        } else {
            self.swap_halves(self.current);
            let usage = self.counts(&path);
            self.go_to(ui, Spot { path, usage });
            self.swap_halves(self.current);
            self.titles(ui);
        }
        self.fit_halves(ui);
        self.sync_usage(ui);
        self.focus_folder(ui);
    }

    /// Copies or moves what is chosen into the other half's folder.
    pub(super) fn to_other(&mut self, ui: &mut Ui<Self>, moving: bool) {
        let Some(other) = &self.tabs[self.current].other else {
            ui.toast("Open a second folder with F3 first");
            return;
        };
        let into = other.folder.path().to_owned();
        if other.find.is_some() || other.usage.is_some() {
            ui.toast("The other side shows no folder");
            return;
        }
        let sources = self.listing().targets();
        if sources.is_empty() {
            return;
        }
        if !moving {
            self.start(ui, Op::Copy { sources, into });
        } else if sources.iter().all(|path| path.parent() == Some(&into)) {
            ui.toast("Both sides show this folder");
        } else {
            self.listing_mut().clear();
            self.start(ui, Op::Move { sources, into });
        }
    }

    /// Remembers where the line between the halves was put.
    pub(super) fn keep_halves_size(&mut self, ui: &mut Ui<Self>) {
        let cells = ui.get(self.panes.halves).and_then(Split::held).unwrap_or(0);
        self.settings.split_width = u32::try_from(cells).unwrap_or(0);
        self.save();
    }
}

/// What the row menu of a folder and the menu of a half of two add.
pub(super) fn to_other_items() -> [(&'static str, &'static str, Msg); 2] {
    [
        ("Copy to the other side", "C", Msg::ToOther(false)),
        ("Move to the other side", "M", Msg::ToOther(true)),
    ]
}
