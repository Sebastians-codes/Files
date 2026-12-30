//! Searching below the open folder. While it lasts the tab's listing is that of the results, so
//! that every view and action works on them as on a folder's rows; the folder's own listing waits
//! behind it.

use std::path::{Path, PathBuf};

use qxtui::Size;
use qxtui::core::canvas::Canvas;
use qxtui::core::{Cx, Flags, Id, Styled, Ui, View, Widget, WidgetId};
use qxtui::render::width;
use qxtui::terminal::{MouseEvent, MouseKind};
use qxtui::widgets::{Container, Label, TextEvent, TextField};

use super::model::Listing;
use super::paint::ink;
use super::views::excerpt;
use super::{Files, Msg, Spot, Tab};
use crate::read::{Found, LIMIT, Look, Results, Search, Sort, Within};

pub struct Find {
    search: Search,
    /// Tells its news from that of an earlier search.
    pub(super) number: u64,
    pub within: Within,
    /// What is typed.
    pub text: String,
    results: Results,
    /// What the rows shown were found for.
    of: Option<(String, Within)>,
    /// The folder's listing, shown again when the search ends.
    pub behind: Listing,
    /// The disk was changed by this window: the next news replaces the rows only when whole.
    stale: bool,
    /// How many were found, and names or files looked through.
    pub total: usize,
    pub seen: usize,
    pub unreadable: usize,
}

impl Find {
    pub fn shown(&self, look: &Look) -> crate::read::Shown {
        self.results.shown(look)
    }

    /// Whether the rows shown are all there is for what is typed.
    pub fn done(&self, listing: &Listing) -> bool {
        self.asked_shown()
            && listing.shown.as_ref().is_some_and(|s| matches!(s.state, crate::read::State::Ready))
    }

    fn asked_shown(&self) -> bool {
        self.of.as_ref().is_some_and(|(text, within)| *text == self.text && *within == self.within)
    }

    fn ask(&self) {
        self.search.ask(crate::read::Query { text: self.text.clone(), within: self.within });
    }
}

/// The fewest columns the search field keeps.
const FIELD: i32 = 16;

/// The row above the folder that a search is typed into.
#[derive(Clone, Copy)]
pub struct Bar {
    row: Id<Container>,
    label: Id<Label>,
    pub field: Id<TextField>,
}

impl Bar {
    pub fn new(ui: &mut Ui<Files>, page: Id<Container>) -> Bar {
        // a blank row keeps the bar apart from what it found
        let under = ui.add(page, Container::column().height(2));
        let row = ui.add(under, Container::row().height(1));
        let label = ui.add(row, Label::new(""));
        let field =
            ui.add(row, TextField::new().placeholder("name, part of it or *.jpg").grow(1.0));
        if let Some(style) = ui.style_mut(field) {
            // it starts from its least width and takes what is over, so only the label gives way
            (style.width, style.shrink) = (Some(FIELD), 0.0);
        }
        ui.on(field, |event| match event {
            TextEvent::Changed(text) => Some(Msg::FindText(text.clone())),
            TextEvent::Submitted(_) => Some(Msg::FindEnter),
        });
        let modes = ui.add(row, Modes::default());
        // the label gives way, never a word to click
        if let Some(style) = ui.style_mut(modes) {
            style.shrink = 0.0;
        }
        ui.set_collapsed(under, true);
        Bar { row: under, label, field }
    }
}

/// The choice between names and contents, and the way back to the best first.
#[derive(Default)]
struct Modes {
    /// Where each word begins and ends.
    spots: Vec<(i32, i32, Choice)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Within(Within),
    BestFirst,
}

const WORDS: [(&str, Choice); 3] = [
    (" Names ", Choice::Within(Within::Names)),
    (" Contents ", Choice::Within(Within::Contents)),
    (" Best first ", Choice::BestFirst),
];

impl Styled for Modes {}

impl Modes {
    fn wide(app: &Files) -> i32 {
        let sorted = app.listing().look.sort != Sort::Found;
        let shown = WORDS.iter().filter(|(_, choice)| sorted || *choice != Choice::BestFirst);
        shown.map(|(word, _)| word.len() as i32 + 1).sum()
    }
}

impl Widget<Files> for Modes {
    type Event = ();

    fn flags(&self) -> Flags {
        Flags { clickable: true, as_painted: true, ..Flags::default() }
    }

    fn measure(&mut self, cx: &View<'_, Files>, _: Size) -> Size {
        Size::new(Self::wide(cx.app), 1)
    }

    fn watch(&self, cx: &View<'_, Files>) -> u64 {
        Self::wide(cx.app) as u64
    }

    // what `measure` says is only asked again with a layout, and sorting brings none
    fn prepare(&mut self, cx: &mut Cx<'_, Files, ()>) {
        let wide = Some(Self::wide(cx.app));
        let me = cx.ui.me();
        if cx.ui.style(me).is_some_and(|s| s.width != wide)
            && let Some(style) = cx.ui.style_mut(me)
        {
            style.width = wide;
        }
    }

    fn paint(&mut self, cx: &View<'_, Files>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        canvas.fill(theme.panel_bg);
        self.spots.clear();
        let Some(find) = &cx.app.tab().find else { return };
        let sorted = cx.app.listing().look.sort != Sort::Found;
        let mut x = 1;
        for (word, choice) in WORDS {
            let on = match choice {
                Choice::Within(within) => within == find.within,
                Choice::BestFirst if !sorted => continue,
                Choice::BestFirst => false,
            };
            let style = match on {
                true => ink(theme.panel_bg, theme.accent),
                false => ink(theme.dim, theme.panel_bg),
            };
            let end = x + canvas.text(x, 0, word, style);
            self.spots.push((x, end, choice));
            x = end + 1;
        }
    }

    fn mouse(&mut self, cx: &mut Cx<'_, Files, ()>, event: &MouseEvent) -> bool {
        if event.kind != MouseKind::Press || event.button != 0 {
            return false;
        }
        let x = event.x - cx.ui.rect().x;
        let Some(&(.., choice)) = self.spots.iter().find(|&&(from, to, _)| (from..to).contains(&x))
        else {
            return false;
        };
        match choice {
            Choice::Within(within) => cx.app.open_find(&mut cx.ui, within),
            Choice::BestFirst => cx.app.best_first(),
        }
        cx.app.changed(&mut cx.ui);
        true
    }

    fn pointer_left(&mut self, _: &mut Cx<'_, Files, ()>, _: WidgetId) {}
}

/// The widest a hint over a hit gets.
const HINT: i32 = 60;

/// `text` in `room` columns, losing its end.
fn start_of(text: &str, room: i32) -> String {
    if width::of_text(text) <= room {
        return text.to_owned();
    }
    let mut used = 1;
    let kept = text.chars().take_while(|&c| {
        used += width::of(c);
        used <= room
    });
    kept.chain(['…']).collect()
}

pub(super) fn end_of(text: &str, room: i32) -> String {
    if width::of_text(text) <= room {
        return text.to_owned();
    }
    let mut used = 1;
    let mut from = text.len();
    for (at, c) in text.char_indices().rev() {
        used += width::of(c);
        if used > room {
            break;
        }
        from = at;
    }
    format!("…{}", &text[from..])
}

impl Files {
    /// Searches below the open folder, or goes back to what is typed, looking in `within`.
    pub fn open_find(&mut self, ui: &mut Ui<Self>, within: Within) {
        // results are shown as rows, in the folder's place
        if self.tab().usage.is_some() {
            self.leave_usage(ui);
        }
        if self.tab().find.is_none() {
            let root = self.tab().folder.path().to_owned();
            let (search, number) = self.start_search(ui, &root);
            let look = Look {
                sort: Sort::Found,
                descending: false,
                filter: String::new(),
                ..self.listing().look.clone()
            };
            let tab = &mut self.tabs[self.current];
            let behind = std::mem::replace(&mut tab.listing, Listing::new(look));
            tab.find = Some(Find {
                search,
                number,
                within,
                text: String::new(),
                results: Results::new(&root),
                of: None,
                behind,
                stale: false,
                total: 0,
                seen: 0,
                unreadable: 0,
            });
            self.pictures.forget();
            self.show_results();
        }
        let tab = &mut self.tabs[self.current];
        if let Some(find) = &mut tab.find {
            find.stale &= find.within == within;
            find.within = within;
            find.ask();
        }
        self.sync_bar(ui);
        ui.focus(self.bar.field);
    }

    fn start_search(&mut self, ui: &Ui<Self>, root: &Path) -> (Search, u64) {
        self.searches += 1;
        let number = self.searches;
        let sender = ui.sender();
        let send = move |found| sender.post(Msg::Found(number, found));
        (Search::open(root, self.hidden, send), number)
    }

    /// Ends the search of the current tab, which shows its folder again.
    pub fn close_find(&mut self, ui: &mut Ui<Self>) {
        let tab = &mut self.tabs[self.current];
        let Some(find) = tab.find.take() else { return };
        tab.listing = find.behind;
        tab.listing.reveal = true;
        self.pictures.forget();
        self.sync_bar(ui);
        ui.focus(self.pane());
    }

    /// Words were typed: the search before them is over.
    pub fn find_text(&mut self, text: String) {
        if let Some(find) = &mut self.tabs[self.current].find {
            find.stale &= find.text == text;
            find.text = text;
            find.ask();
        }
    }

    pub fn found(&mut self, number: u64, found: Found) {
        let mut found = Some(found);
        self.each_half(|app, at| {
            let asked = app.tabs[at].find.as_ref().is_some_and(|find| find.number == number);
            if asked && let Some(found) = found.take() {
                app.tabs[at].take_found(found);
            }
        });
    }
}

impl Tab {
    fn take_found(&mut self, found: Found) {
        let tab = self;
        let Some(find) = &mut tab.find else { return };
        let of = (found.query.text.clone(), found.query.within);
        if of.0 != find.text || of.1 != find.within || (find.stale && !found.done) {
            return;
        }
        find.stale = false;
        if find.of.as_ref() != Some(&of) {
            // other words: the cursor is back on the first, and nothing is selected
            tab.listing = Listing::new(tab.listing.look.clone());
            find.of = Some(of);
        }
        (find.total, find.seen, find.unreadable) = (found.total, found.seen, found.unreadable);
        find.results.take(&found.hits, found.done);
        tab.listing.update(find.results.shown(&tab.listing.look));
    }
}

impl Files {
    /// Shows the results again, sorted and filtered as the listing now says.
    pub fn show_results(&mut self) {
        let tab = &mut self.tabs[self.current];
        if let Some(find) = &tab.find {
            tab.listing.update(find.results.shown(&tab.listing.look));
        }
    }

    pub fn best_first(&mut self) {
        let listing = self.listing_mut();
        (listing.look.sort, listing.look.descending, listing.reveal) = (Sort::Found, false, true);
        self.show_results();
    }

    /// The window changed files: what was renamed is followed at once, and the folder is read
    /// for the search anew.
    pub fn find_changed(&mut self, ui: &Ui<Self>, moved: &[(PathBuf, PathBuf)]) {
        self.each_half(|app, at| {
            let Some(root) = app.tabs[at].find.as_ref().map(|_| app.tabs[at].folder.path()) else {
                return;
            };
            let root = root.to_owned();
            let (search, number) = app.start_search(ui, &root);
            let tab = &mut app.tabs[at];
            if let Some(find) = &mut tab.find {
                for (from, to) in moved {
                    find.results.moved(from, to);
                }
                (find.search, find.number, find.stale) = (search, number, true);
                find.ask();
                tab.listing.update(find.results.shown(&tab.listing.look));
            }
        });
    }

    /// The bar says what the current tab searches, or is put away.
    pub fn sync_bar(&mut self, ui: &mut Ui<Self>) {
        let bar = self.bar;
        let Some(find) = &self.tabs[self.current].find else {
            ui.set_collapsed(bar.row, true);
            return;
        };
        let text = find.text.clone();
        let said = format!(" Search below {}: ", self.tabs[self.current].title(self.home()));
        ui.set_collapsed(bar.row, false);
        if let Some(label) = ui.get_mut(bar.label) {
            label.set_text(&said);
        }
        // new words are another width, which only a layout gives them
        let _ = ui.style_mut(bar.label);
        if let Some(field) = ui.get_mut(bar.field)
            && field.text() != text
        {
            field.set_text(&text);
        }
    }

    /// Where the hit on row `at` lives and, of a search in contents, its line: what a tile
    /// has no room for and a row of the list shows by itself.
    pub fn hit_hint(&self, at: usize, width: i32) -> Option<String> {
        let tab = self.tab();
        if !self.is_grid() || tab.find.is_none() {
            return None;
        }
        let shown = tab.listing.shown.as_ref()?;
        let hit = shown.hit(&tab.listing.entry(at)?)?;
        let room = width.clamp(16, HINT);
        let below = hit.folder_below(shown.path());
        let folder = if below.as_os_str().is_empty() {
            shown.path().file_name().map_or_else(|| "/".into(), |name| name.to_string_lossy())
        } else {
            below.to_string_lossy()
        };
        let mut said = end_of(&folder, room);
        if let Some(line) = hit.lines.first() {
            let (head, text, from) = excerpt(line, hit.line_count);
            said.push('\n');
            said += &start_of(&(head + &text[from..]), room);
        }
        Some(said)
    }

    /// Goes to the folder the file under the cursor is in, with the cursor on it.
    pub fn reveal_in_folder(&mut self, ui: &mut Ui<Self>) {
        let Some((path, _)) = self.here() else { return };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return };
        let (folder, name) = (folder.to_owned(), name.to_owned());
        self.close_find(ui);
        // the list, though the folder may have been counted for disk use
        self.go_to(ui, Spot { path: folder, usage: false });
        self.listing_mut().await_name(name);
    }

    /// What the status line says of the search, ahead of the count of rows.
    pub fn find_said(&self) -> Option<String> {
        let tab = self.tab();
        let find = tab.find.as_ref()?;
        if find.text.is_empty() {
            return Some(" Type to search".to_owned());
        }
        let shown = tab.listing.len();
        let mut said = match find.total {
            total if find.within == Within::Contents && total >= LIMIT => {
                format!(" {shown} of the first {total} found")
            }
            total if total > LIMIT => format!(" {shown} of {total} found"),
            _ => format!(" {shown} found"),
        };
        if !find.done(&tab.listing) {
            said += " · searching…";
        }
        if find.unreadable > 0 {
            said += &format!(" · {} can't be read", find.unreadable);
        }
        // the folder of the file under the cursor, which a tile has no room for
        if let Some(shown) = &tab.listing.shown
            && let Some(entry) = tab.listing.cursor_row().and_then(|row| tab.listing.entry(row))
            && let Some(hit) = shown.hit(&entry)
        {
            let below = hit.folder_below(shown.path());
            if !below.as_os_str().is_empty() && tab.listing.picked_count() == 0 {
                said += &format!(" · {} is in {}", entry.name.to_string_lossy(), below.display());
            }
        }
        Some(said)
    }
}
