//! A folder that is open: read on threads of its own, then kept as the disk has it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::ops::Range;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::entry::{Entries, Entry, Id, Kind};
use super::key::Keys;
use super::look::{Filter, Look, Order};
use super::stat::{Names, Round, Seen, lock, look_at, open_folder, read_names};
use super::watch::{Change, Watch, watch};

/// Before this nobody has seen that nothing is there yet: what is complete by then comes at once
/// and whole.
const FIRST: Duration = Duration::from_millis(30);
/// Between two rounds of news that nobody asked for.
const GAP: Duration = Duration::from_millis(100);
/// Changes seldom come alone: a rename is two of them, an editor's save is more.
const MOMENT: Duration = Duration::from_millis(5);

#[derive(Clone, Debug)]
pub enum State {
    /// More is coming: names, or what the disk says of them.
    Reading,
    Ready,
    /// It was moved, deleted or its drive taken away. The rows are the last ones seen.
    Gone,
    Failed(Arc<io::Error>),
}

/// The rows of a folder at one moment. Cheap to clone and to drop.
#[derive(Clone)]
pub struct Shown {
    path: Arc<Path>,
    entries: Entries,
    rows: Arc<[u32]>,
    /// What the rows were made with.
    pub look: Look,
    pub state: State,
    /// Changes on the disk come by themselves; if not, [`Folder::refresh`] is the way.
    pub live: bool,
    /// Of the rows: how many are folders, how many are not, and the bytes in the latter.
    pub folders: usize,
    pub files: usize,
    pub bytes: u64,
    /// Entries left out for being hidden, and by the filter.
    pub hidden: usize,
    pub filtered: usize,
}

impl Shown {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, row: usize) -> Option<Entry<'_>> {
        self.rows.get(row).map(|&slot| self.entries.get(slot))
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Entry<'_>> {
        self.rows.iter().map(|&slot| self.entries.get(slot))
    }

    /// The entry, whether it has a row or not; None once it is gone.
    pub fn entry(&self, id: Id) -> Option<Entry<'_>> {
        self.entries.slot(id).map(|slot| self.entries.get(slot))
    }

    /// Looks through all rows: for when a new `Shown` came, not for every frame.
    pub fn row_of(&self, id: Id) -> Option<usize> {
        let slot = self.entries.slot(id)?;
        self.rows.iter().position(|&s| s == slot)
    }

    /// Looks through all rows, like [`row_of`](Self::row_of).
    pub fn row_named(&self, name: &OsStr) -> Option<usize> {
        self.rows.iter().position(|&slot| self.entries.name(slot) == name.as_bytes())
    }

    pub fn path_of(&self, entry: &Entry<'_>) -> PathBuf {
        self.path.join(entry.name)
    }
}

/// A folder kept open. Dropping it ends the reading and watching; news already posted may still
/// arrive, which [`sent`](Self::sent) tells from another folder's.
pub struct Folder(Arc<Shared>);

struct Shared {
    path: Arc<Path>,
    closed: AtomicBool,
    mail: Mutex<Mail>,
    wake: Condvar,
    model: Mutex<Model>,
    watch: Mutex<Option<Watch>>,
}

#[derive(Default)]
struct Mail {
    letters: Vec<Letter>,
    /// A thread is at it. Between news there is none, so an open folder costs only its memory.
    attended: bool,
}

enum Letter {
    Look(Look),
    Refresh,
    InView(Range<usize>),
    Live(bool),
    Names(Names),
    HiddenList(HashSet<Vec<u8>>),
    NamesDone(io::Result<OwnedFd>),
    Seen(Vec<(Id, Option<Seen>)>),
    SeenAll,
    Change(Change),
    Changed(Changed),
}

impl Folder {
    /// Returns at once. `send` is called on other threads, never two at a time.
    pub fn open(
        path: impl Into<PathBuf>,
        look: Look,
        send: impl Fn(Shown) + Send + 'static,
    ) -> Self {
        let path: Arc<Path> = path.into().into();
        let model = Model::new(path.clone(), look, Box::new(send));
        let shared = Arc::new(Shared {
            path,
            closed: AtomicBool::new(false),
            mail: Mutex::default(),
            wake: Condvar::new(),
            model: Mutex::new(model),
            watch: Mutex::new(None),
        });
        shared.clone().read();
        Self(shared)
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    pub fn sent(&self, shown: &Shown) -> bool {
        Arc::ptr_eq(&self.0.path, &shown.path)
    }

    /// Another order or filter. The rows come within a frame, also in a big folder.
    pub fn set_look(&self, look: Look) {
        self.0.post(Letter::Look(look));
    }

    /// The rows on the screen: on a slow disk they are looked at before the others.
    pub fn in_view(&self, rows: Range<usize>) {
        self.0.post(Letter::InView(rows));
    }

    /// Reads it again, also after it was gone or failed. Entries that are still there keep
    /// their [`Id`].
    pub fn refresh(&self) {
        self.0.post(Letter::Refresh);
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::SeqCst);
        *lock(&self.0.watch) = None;
        self.0.wake.notify_all();
    }
}

impl Shared {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn post(self: &Arc<Self>, letter: Letter) {
        let mut mail = lock(&self.mail);
        mail.letters.push(letter);
        if mail.attended {
            self.wake.notify_all();
        } else {
            mail.attended = true;
            let shared = self.clone();
            thread::spawn(move || shared.attend());
        }
    }

    /// Handles what comes, until nothing is left to do.
    fn attend(self: Arc<Self>) {
        let mut model = lock(&self.model);
        while let Some(letters) = self.letters(&model) {
            for letter in letters {
                model.take(letter, &self);
            }
            if model.due().is_some_and(|at| at <= Instant::now()) {
                model.act(&self);
            }
        }
    }

    /// What has come; nothing in it when something is due. None: there is nothing to wait for.
    fn letters(&self, model: &Model) -> Option<Vec<Letter>> {
        let mut mail = lock(&self.mail);
        loop {
            if self.is_closed() {
                mail.letters.clear();
                return None;
            }
            if !mail.letters.is_empty() {
                return Some(std::mem::take(&mut mail.letters));
            }
            let Some(due) = model.due() else {
                mail.attended = false;
                return None;
            };
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Some(Vec::new());
            }
            let woken = self.wake.wait_timeout(mail, left);
            mail = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Everything here can hang as long as a dead network drive likes: nobody waits for it.
    fn read(self: Arc<Self>) {
        thread::spawn(move || {
            // before the names, or what comes between the two would be missed
            let weak = Arc::downgrade(&self);
            let watching = watch(&self.path, move |change| {
                if let Some(shared) = weak.upgrade() {
                    shared.post(Letter::Change(change));
                }
            });
            self.post(Letter::Live(watching.is_ok()));
            {
                let mut watch = lock(&self.watch);
                if self.is_closed() {
                    return;
                }
                *watch = watching.ok();
            }
            let done = open_folder(&self.path).and_then(|dir| {
                let mut lists_hidden = false;
                read_names(&dir, |names| {
                    lists_hidden |= names.iter().any(|(name, ..)| name == HIDDEN_LIST);
                    self.post(Letter::Names(names));
                    !self.is_closed()
                })?;
                if lists_hidden {
                    self.post(Letter::HiddenList(hidden_list(&self.path)));
                }
                Ok(dir)
            });
            self.post(Letter::NamesDone(done));
        });
    }

    fn look_at_all(self: &Arc<Self>, dir: OwnedFd, round: Arc<Round>) {
        let shared = self.clone();
        thread::spawn(move || {
            round.run(&dir, |seen| {
                shared.post(Letter::Seen(seen));
                !shared.is_closed()
            });
            shared.post(Letter::SeenAll);
        });
    }
}

/// What the disk says of the names that changed.
struct Changed {
    changes: Changes,
    /// In the order of `changes.names`; None when the folder itself is gone.
    seen: Option<Vec<Option<Seen>>>,
    hidden_list: Option<HashSet<Vec<u8>>>,
}

impl Changed {
    fn look(changes: Changes, folder: &Path) -> Self {
        let seen = open_folder(folder).ok().map(|dir| {
            changes.names.iter().map(|name| look_at(dir.as_fd(), name)).collect::<Vec<_>>()
        });
        let hidden_list = changes.names.contains(HIDDEN_LIST).then(|| hidden_list(folder));
        Self { changes, seen, hidden_list }
    }
}

const HIDDEN_LIST: &[u8] = b".hidden";

/// Names, one a line, that the folder wants hidden: Nautilus and Dolphin heed it too.
fn hidden_list(folder: &Path) -> HashSet<Vec<u8>> {
    let path = folder.join(OsStr::from_bytes(HIDDEN_LIST));
    let is_file = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 1 << 20);
    let text = if is_file { std::fs::read(path).unwrap_or_default() } else { Vec::new() };
    text.split(|&b| b == b'\n').filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect()
}

/// Changes that have come and aren't in the entries yet.
#[derive(Default)]
struct Changes {
    names: BTreeSet<Vec<u8>>,
    leaving: HashMap<u32, Vec<u8>>,
    moves: HashMap<Vec<u8>, Vec<u8>>,
}

impl Changes {
    /// The name `name` ended up with.
    fn follow<'a>(&'a self, name: &'a [u8]) -> &'a [u8] {
        let mut at = name;
        for _ in 0..self.moves.len() {
            match self.moves.get(at) {
                Some(to) => at = to,
                None => break,
            }
        }
        at
    }
}

struct Model {
    path: Arc<Path>,
    send: Box<dyn Fn(Shown) + Send>,
    look: Look,
    filter: Filter,
    entries: Entries,
    keys: Keys,
    /// All entries in order.
    sorted: Vec<u32>,
    rows: Arc<[u32]>,
    /// Slots that came, went or need another place in `sorted`.
    misplaced: HashSet<u32>,
    unsorted: bool,
    hidden_list: HashSet<Vec<u8>>,
    state: State,
    live: bool,
    /// Names are being read; those of a second reading are gathered here to be compared.
    reading: bool,
    again: Option<HashMap<Vec<u8>, (Kind, bool)>>,
    read_again: bool,
    round: Option<Arc<Round>>,
    /// Looked at after the round began, so what it says of them may be older.
    newer: HashSet<Id>,
    changes: Changes,
    /// A thread is looking at names that changed; the next ones wait for it.
    looking: bool,
    /// There is news; `urgent` when somebody waits for it.
    news: bool,
    urgent: bool,
    next: Instant,
}

impl Model {
    fn new(path: Arc<Path>, look: Look, send: Box<dyn Fn(Shown) + Send>) -> Self {
        Self {
            path,
            send,
            filter: Filter::new(&look.filter),
            look,
            entries: Entries::default(),
            keys: Keys::default(),
            sorted: Vec::new(),
            rows: Arc::default(),
            misplaced: HashSet::new(),
            unsorted: false,
            hidden_list: HashSet::new(),
            state: State::Reading,
            live: false,
            reading: true,
            again: None,
            read_again: false,
            round: None,
            newer: HashSet::new(),
            changes: Changes::default(),
            looking: false,
            news: false,
            urgent: false,
            next: Instant::now() + FIRST,
        }
    }

    /// When something is to be done without a letter.
    fn due(&self) -> Option<Instant> {
        if self.news && self.urgent {
            return Some(Instant::now());
        }
        (self.news || self.can_look()).then_some(self.next)
    }

    fn can_look(&self) -> bool {
        !self.reading && !self.looking && !self.changes.names.is_empty()
    }

    fn act(&mut self, shared: &Arc<Shared>) {
        if self.can_look() && self.next <= Instant::now() {
            self.looking = true;
            let (changes, shared) = (std::mem::take(&mut self.changes), shared.clone());
            thread::spawn(move || {
                let changed = Changed::look(changes, &shared.path);
                shared.post(Letter::Changed(changed));
            });
        }
        if self.news {
            self.show(shared);
        }
    }

    fn take(&mut self, letter: Letter, shared: &Arc<Shared>) {
        match letter {
            Letter::Look(look) => self.set_look(look),
            Letter::InView(rows) => {
                if let Some(round) = &self.round {
                    let to = rows.end.min(self.rows.len());
                    round.look_first(&self.rows[rows.start.min(to)..to]);
                }
            }
            Letter::Refresh if self.reading || self.round.is_some() => self.read_again = true,
            Letter::Refresh => self.start_again(shared),
            Letter::Live(live) => self.live = live,
            Letter::Names(names) => self.add_names(&names),
            Letter::HiddenList(list) => self.hidden_list = list,
            Letter::NamesDone(Ok(dir)) => self.names_done(dir, shared),
            Letter::NamesDone(Err(error)) => {
                self.reading = false;
                self.again = None;
                let gone = error.kind() == io::ErrorKind::NotFound && !self.sorted.is_empty();
                self.state = if gone { State::Gone } else { State::Failed(error.into()) };
                (self.news, self.urgent) = (true, true);
            }
            Letter::Seen(seen) => self.learn(seen),
            Letter::SeenAll => {
                self.round = None;
                self.newer.clear();
                if !matches!(self.state, State::Gone) {
                    self.state = State::Ready;
                }
                (self.news, self.urgent) = (true, true);
                if std::mem::take(&mut self.read_again) {
                    self.start_again(shared);
                }
            }
            Letter::Change(change) => self.note(change, shared),
            Letter::Changed(changed) => {
                self.looking = false;
                self.apply(changed);
                (self.news, self.urgent) = (true, true);
            }
        }
    }

    fn start_again(&mut self, shared: &Arc<Shared>) {
        self.reading = true;
        self.again = Some(HashMap::new());
        shared.clone().read();
    }

    fn set_look(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        let order = |look: &Look| (look.sort, look.descending, look.folders_first);
        self.unsorted |= order(&look) != order(&self.look);
        self.filter = Filter::new(&look.filter);
        self.look = look;
        (self.news, self.urgent) = (true, true);
    }

    fn add(&mut self, name: &[u8], kind: Kind, link: bool) -> u32 {
        let slot = self.entries.add(name, kind, link);
        self.keys.set(slot, name);
        slot
    }

    fn add_names(&mut self, names: &Names) {
        if let Some(again) = &mut self.again {
            again.extend(names.iter().map(|(name, kind, link)| (name.to_vec(), (kind, link))));
            return;
        }
        for (name, kind, link) in names.iter() {
            self.add(name, kind, link);
        }
        (self.unsorted, self.news) = (true, true);
    }

    fn names_done(&mut self, dir: OwnedFd, shared: &Arc<Shared>) {
        self.reading = false;
        if let Some(mut again) = self.again.take() {
            let left: Vec<u32> = self
                .entries
                .live()
                .filter(|&slot| again.remove(self.entries.name(slot)).is_none())
                .collect();
            left.into_iter().for_each(|slot| self.entries.remove(slot));
            for (name, (kind, link)) in again {
                self.add(&name, kind, link);
            }
            self.unsorted = true;
        }
        // a folder that was gone or failed is there again
        if !matches!(self.state, State::Ready) {
            self.state = State::Reading;
        }
        self.settle();
        let mut slots = self.rows.to_vec();
        let shown: HashSet<u32> = slots.iter().copied().collect();
        slots.extend(self.sorted.iter().filter(|slot| !shown.contains(slot)));
        let round = Arc::new(Round::new(self.entries.clone(), slots));
        self.round = Some(round.clone());
        self.news = true;
        shared.look_at_all(dir, round);
    }

    fn learn(&mut self, seen: Vec<(Id, Option<Seen>)>) {
        for (id, seen) in seen {
            let Some(slot) = self.entries.slot(id) else { continue };
            if self.newer.contains(&id) {
                continue;
            }
            match seen {
                Some(seen) => self.entries.learn(slot, seen.kind, seen.link, seen.facts),
                None => self.entries.remove(slot),
            }
        }
        (self.unsorted, self.news) = (true, true);
    }

    fn note(&mut self, change: Change, shared: &Arc<Shared>) {
        let changes = &mut self.changes;
        if changes.names.is_empty() {
            self.next = self.next.max(Instant::now() + MOMENT);
        }
        match change {
            Change::Touched(name) => _ = changes.names.insert(name),
            Change::MovedFrom(number, name) => {
                changes.leaving.insert(number, name.clone());
                changes.names.insert(name);
            }
            Change::MovedTo(number, name) => {
                if let Some(from) = changes.leaving.remove(&number) {
                    changes.moves.insert(from, name.clone());
                }
                changes.names.insert(name);
            }
            Change::Gone => {
                self.state = State::Gone;
                (self.news, self.urgent) = (true, true);
            }
            Change::Lost => self.take(Letter::Refresh, shared),
        }
    }

    /// Makes the entries whose names were touched what they are on the disk now. The names
    /// decide, not the events: many of those cancel out, as when an editor saves by way of a
    /// second file.
    fn apply(&mut self, Changed { changes, seen, hidden_list }: Changed) {
        let Some(seen) = seen else {
            self.state = State::Gone;
            return;
        };
        if let Some(list) = hidden_list {
            self.hidden_list = list;
        }
        let mut slots: HashMap<&[u8], u32> = HashMap::new();
        for slot in self.entries.live() {
            if let Some(name) = changes.names.get(self.entries.name(slot)) {
                slots.insert(name, slot);
            }
        }
        let now: Vec<(&[u8], Option<Seen>)> =
            changes.names.iter().map(|name| &name[..]).zip(seen).collect();
        for &(name, _) in now.iter().filter(|(_, seen)| seen.is_none()) {
            let Some(slot) = slots.remove(name) else { continue };
            let to = changes.follow(name);
            let there = now.iter().any(|&(name, seen)| name == to && seen.is_some());
            if there && !slots.contains_key(to) {
                self.entries.rename(slot, to);
                self.keys.set(slot, to);
                slots.insert(to, slot);
            } else {
                self.entries.remove(slot);
            }
            self.misplaced.insert(slot);
        }
        for (name, seen) in now {
            let Some(seen) = seen else { continue };
            let slot = match slots.get(name) {
                Some(&slot) => slot,
                None => self.add(name, seen.kind, seen.link),
            };
            self.entries.learn(slot, seen.kind, seen.link, seen.facts);
            self.misplaced.insert(slot);
            if self.round.is_some() {
                self.newer.insert(self.entries.id(slot));
            }
        }
    }

    /// Brings `sorted` and `rows` up to date.
    fn settle(&mut self) {
        let order = Order { look: &self.look, entries: &self.entries, keys: &self.keys };
        if std::mem::take(&mut self.unsorted) {
            self.sorted = self.entries.live().collect();
            order.sort(&mut self.sorted);
        } else if !self.misplaced.is_empty() {
            self.sorted.retain(|slot| !self.misplaced.contains(slot));
            let new: Vec<u32> =
                self.misplaced.iter().copied().filter(|&s| self.entries.is_live(s)).collect();
            order.insert(&mut self.sorted, &new);
        }
        self.misplaced.clear();
        let mut folded = Vec::new();
        self.rows = (self.sorted.iter().copied())
            .filter(|&slot| {
                let name = self.entries.name(slot);
                (self.look.hidden || !self.is_hidden(name))
                    && (self.filter.is_empty() || self.filter.matches_in(name, &mut folded))
            })
            .collect();
    }

    fn is_hidden(&self, name: &[u8]) -> bool {
        name.first() == Some(&b'.')
            || (!self.hidden_list.is_empty() && self.hidden_list.contains(name))
    }

    fn show(&mut self, shared: &Shared) {
        let began = Instant::now();
        self.settle();
        let (mut folders, mut bytes) = (0, 0);
        for &slot in self.rows.iter() {
            let entry = self.entries.get(slot);
            match entry.facts {
                _ if entry.is_folder() => folders += 1,
                Some(facts) => bytes += facts.size,
                None => {}
            }
        }
        let hidden = match self.look.hidden {
            true => 0,
            false => self.sorted.iter().filter(|&&s| self.is_hidden(self.entries.name(s))).count(),
        };
        let shown = Shown {
            path: self.path.clone(),
            entries: self.entries.clone(),
            rows: self.rows.clone(),
            look: self.look.clone(),
            state: self.state.clone(),
            live: self.live,
            folders,
            files: self.rows.len() - folders,
            bytes,
            hidden,
            filtered: self.sorted.len() - hidden - self.rows.len(),
        };
        (self.news, self.urgent) = (false, false);
        if !shared.is_closed() {
            (self.send)(shown);
        }
        // a folder so big that this takes long gets its news less often
        self.next = Instant::now() + GAP.max(began.elapsed() * 8);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::{Receiver, channel};

    use super::super::place;
    use super::*;

    /// A folder nobody reads: the letters come from the test.
    fn unread(path: &Path) -> (Arc<Shared>, Model) {
        let path: Arc<Path> = path.into();
        let model = || Model::new(path.clone(), Look::default(), Box::new(|_| {}));
        let shared = Arc::new(Shared {
            path: path.clone(),
            closed: AtomicBool::new(false),
            // nobody attends, so that nothing happens but what the test does
            mail: Mutex::new(Mail { attended: true, ..Mail::default() }),
            wake: Condvar::new(),
            model: Mutex::new(model()),
            watch: Mutex::new(None),
        });
        (shared, model())
    }

    fn until(news: &Receiver<Shown>, names: &str) -> Shown {
        loop {
            let shown = news.recv_timeout(Duration::from_secs(10)).expect(names);
            let now: Vec<_> = shown.iter().map(|e| e.name.to_str().unwrap().to_owned()).collect();
            if matches!(shown.state, State::Ready) && now.join(" ") == names {
                return shown;
            }
        }
    }

    #[test]
    fn half_a_rename_waits_for_the_other_half() {
        let (shared, mut model) = unread(&place("half"));
        (model.reading, model.next) = (false, Instant::now());
        model.note(Change::MovedFrom(1, b"a".to_vec()), &shared);
        assert!(model.due().unwrap() > Instant::now() + MOMENT / 2);
    }

    #[test]
    fn a_round_that_looked_before_a_change_does_not_undo_it() {
        let place = place("older");
        fs::write(place.join("a"), "old").unwrap();
        let (shared, mut model) = unread(&place);
        let slot = model.add(b"a", Kind::File, false);
        let id = model.entries.id(slot);
        let dir = open_folder(&place).unwrap();
        let old = look_at(dir.as_fd(), b"a");
        model.names_done(dir, &shared);
        fs::write(place.join("a"), "longer").unwrap();
        let changes = Changes { names: [b"a".to_vec()].into(), ..Changes::default() };
        model.take(Letter::Changed(Changed::look(changes, &place)), &shared);
        model.take(Letter::Seen(vec![(id, old)]), &shared);
        assert_eq!(model.entries.get(slot).facts.unwrap().size, 6);
    }

    #[test]
    fn when_changes_were_lost_the_names_are_read_again() {
        let place = place("lost");
        for name in ["a", "b"] {
            fs::write(place.join(name), "").unwrap();
        }
        let (send, news) = channel();
        let folder = Folder::open(&place, Look::default(), move |shown| _ = send.send(shown));
        let b = until(&news, "a b").get(1).unwrap().id;
        *lock(&folder.0.watch) = None;
        fs::remove_file(place.join("a")).unwrap();
        fs::write(place.join("c"), "").unwrap();
        folder.0.post(Letter::Change(Change::Lost));
        assert_eq!(until(&news, "b c").row_of(b), Some(0));
    }

    #[test]
    fn a_folder_closed_while_it_is_read_leaves_no_watch() {
        let (shared, _) = unread(&place("closed"));
        shared.closed.store(true, Ordering::SeqCst);
        shared.clone().read();
        while Arc::strong_count(&shared) > 1 {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(lock(&shared.watch).is_none());
    }
}
