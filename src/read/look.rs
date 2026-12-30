//! Which entries of a folder are shown, and in what order.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::thread;

use super::entry::{Entries, Facts, Kind, extension};
use super::key::{Keys, fold, fold_char};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Sort {
    #[default]
    Name,
    Extension,
    Size,
    Modified,
    Accessed,
    Created,
    Owner,
    Mode,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Look {
    pub sort: Sort,
    /// Biggest, newest or last in the alphabet first. What isn't known stays at the end.
    pub descending: bool,
    pub folders_first: bool,
    /// Also names that start with a dot and those listed in the folder's `.hidden`.
    pub hidden: bool,
    /// What [`Filter`] makes of it; empty shows everything.
    pub filter: String,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            sort: Sort::Name,
            descending: false,
            folders_first: true,
            hidden: false,
            filter: String::new(),
        }
    }
}

/// Words that must all stand somewhere in the name, whatever their order, letter size and
/// accents. A word with `*` or `?` is a pattern for the whole name: `*.jpg`.
#[derive(Clone, Default, Debug)]
pub struct Filter {
    words: Vec<Vec<u8>>,
    patterns: Vec<Vec<char>>,
}

impl Filter {
    pub fn new(text: &str) -> Self {
        let mut filter = Self::default();
        for word in text.split_whitespace() {
            let mut folded = Vec::new();
            fold(word.as_bytes(), &mut folded);
            if word.contains(['*', '?']) {
                filter.patterns.push(String::from_utf8_lossy(&folded).chars().collect());
            } else if !folded.is_empty() {
                filter.words.push(folded);
            }
        }
        filter
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.patterns.is_empty()
    }

    pub fn matches(&self, name: &OsStr) -> bool {
        self.matches_in(name.as_bytes(), &mut Vec::new())
    }

    /// `folded` is a scratch.
    pub(super) fn matches_in(&self, name: &[u8], folded: &mut Vec<u8>) -> bool {
        folded.clear();
        fold(name, folded);
        self.words.iter().all(|word| find(folded, word).is_some()) && self.fits_patterns(folded)
    }

    /// The parts of `name` the words were found in, as byte ranges in order, to be marked.
    pub fn spots(&self, name: &str) -> Vec<Range<usize>> {
        let words: Vec<&[u8]> = self.words.iter().map(|word| &word[..]).collect();
        spots(name, &words, false)
    }

    pub(super) fn words(&self) -> &[Vec<u8>] {
        &self.words
    }

    pub(super) fn has_patterns(&self) -> bool {
        !self.patterns.is_empty()
    }

    /// `name` is folded already.
    pub(super) fn fits_patterns(&self, name: &[u8]) -> bool {
        self.patterns.is_empty() || {
            let name: Vec<char> = String::from_utf8_lossy(name).chars().collect();
            self.patterns.iter().all(|pattern| glob(pattern, &name))
        }
    }
}

/// `text` folded, and for each byte of that the letter of `text` it comes from.
pub(super) fn fold_with_places(text: &str) -> (Vec<u8>, Vec<Range<usize>>) {
    let (mut folded, mut from) = (Vec::new(), Vec::new());
    for (at, c) in text.char_indices() {
        fold_char(c, &mut folded);
        from.resize(folded.len(), at..at + c.len_utf8());
    }
    (folded, from)
}

/// Where the folded `words` stand in `text`: the first place of each, or all of them.
pub(super) fn spots(text: &str, words: &[&[u8]], all: bool) -> Vec<Range<usize>> {
    let (folded, from) = fold_with_places(text);
    let mut spots = Vec::new();
    for word in words {
        let mut at = 0;
        while let Some(found) = find(&folded[at..], word) {
            let first = at + found;
            at = first + word.len();
            spots.push(from[first].start..from[at - 1].end);
            if !all {
                break;
            }
        }
    }
    join(&mut spots);
    spots
}

/// In order, and those that touch as one.
pub(super) fn join(spots: &mut Vec<Range<usize>>) {
    spots.sort_by_key(|spot| spot.start);
    spots.dedup_by(|next, spot| {
        let touch = next.start <= spot.end;
        if touch {
            spot.end = spot.end.max(next.end);
        }
        touch
    });
}

/// Where `word` first stands in `text`; nowhere if it is empty.
pub(super) fn find(text: &[u8], word: &[u8]) -> Option<usize> {
    if word.is_empty() {
        return None;
    }
    // SAFETY: both are read within their lengths only, and the answer is null or inside `text`.
    unsafe {
        let at = libc::memmem(text.as_ptr().cast(), text.len(), word.as_ptr().cast(), word.len());
        (!at.is_null()).then(|| at.cast::<u8>().offset_from(text.as_ptr()) as usize)
    }
}

fn glob(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // where to go on when the text after the last star didn't fit: one further
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => (p, n) = (p + 1, n + 1),
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    (p, n) = (at + 1, from + 1);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Below this one thread sorts as fast as many.
const MANY: usize = 16_384;

/// The order `look` gives the entries. Total: no two are alike, so it is the same every time.
pub(super) struct Order<'a> {
    pub look: &'a Look,
    pub entries: &'a Entries,
    pub keys: &'a Keys,
}

/// An entry with the first of what it is sorted by, so that few comparisons look further.
#[derive(Clone, Copy)]
struct Place {
    group: u8,
    rank: u64,
    slot: u32,
}

impl Order<'_> {
    fn place(&self, slot: u32, shared: usize) -> Place {
        let entry = self.entries.get(slot);
        let rank = match self.look.sort {
            Sort::Name => {
                let mut first = [0; 8];
                let key = &self.keys.get(slot)[shared..];
                let len = key.len().min(8);
                first[..len].copy_from_slice(&key[..len]);
                Some(u64::from_be_bytes(first))
            }
            // a folder's own size says nothing
            Sort::Size if entry.is_folder() => None,
            Sort::Extension => Some(0),
            _ => entry.facts.and_then(|facts| self.rank(facts)),
        };
        let group = u8::from(self.look.folders_first && entry.kind != Kind::Folder) * 2
            + u8::from(rank.is_none());
        let rank = rank.unwrap_or(0);
        Place { group, rank: if self.look.descending { !rank } else { rank }, slot }
    }

    fn rank(&self, facts: &Facts) -> Option<u64> {
        let time = |at: i64| at as u64 ^ (1 << 63);
        Some(match self.look.sort {
            Sort::Size => facts.size,
            Sort::Modified => time(facts.modified),
            Sort::Accessed => time(facts.accessed),
            Sort::Created => time(facts.created?),
            Sort::Owner => u64::from(facts.uid) << 32 | u64::from(facts.gid),
            Sort::Mode => facts.mode.into(),
            Sort::Name | Sort::Extension => 0,
        })
    }

    fn compare(&self, a: &Place, b: &Place) -> Ordering {
        let ranks = (a.group, a.rank).cmp(&(b.group, b.rank));
        ranks.then_with(|| {
            let (a, b) = (a.slot, b.slot);
            let turned = |order: Ordering| match self.look.descending {
                true => order.reverse(),
                false => order,
            };
            let names = || {
                (self.keys.get(a).cmp(self.keys.get(b)))
                    .then_with(|| self.entries.name(a).cmp(self.entries.name(b)))
            };
            match self.look.sort {
                Sort::Name => turned(names()),
                Sort::Extension => turned(self.extensions(a, b)).then_with(names),
                _ => names(),
            }
        })
    }

    fn extensions(&self, a: u32, b: u32) -> Ordering {
        let of = |slot| {
            let entry = self.entries.get(slot);
            let name = if entry.is_folder() { b"" } else { extension(self.entries.name(slot)) };
            name.iter().map(u8::to_ascii_lowercase)
        };
        of(a).cmp(of(b))
    }

    /// Sorts all of `slots`.
    pub fn sort(&self, slots: &mut [u32]) {
        let shared = self.shared(slots);
        let mut places: Vec<Place> = slots.iter().map(|&s| self.place(s, shared)).collect();
        if places.len() > MANY {
            let threads = thread::available_parallelism().map_or(1, |n| n.get().min(8));
            let share = places.len().div_ceil(threads);
            thread::scope(|scope| {
                for part in places.chunks_mut(share) {
                    scope.spawn(|| part.sort_unstable_by(|a, b| self.compare(a, b)));
                }
            });
        }
        // the parts, each in order, are only merged by this one
        places.sort_by(|a, b| self.compare(a, b));
        for (slot, place) in slots.iter_mut().zip(places) {
            *slot = place.slot;
        }
    }

    /// Bytes all keys start with, which would make every rank the same.
    fn shared(&self, slots: &[u32]) -> usize {
        let Some((&first, rest)) = slots.split_first() else { return 0 };
        if self.look.sort != Sort::Name {
            return 0;
        }
        let first = self.keys.get(first);
        rest.iter().fold(first.len(), |shared, &slot| {
            let both = first[..shared].iter().zip(self.keys.get(slot));
            both.take_while(|(a, b)| a == b).count()
        })
    }

    /// Puts `new` where they belong in `sorted`, which is in order.
    pub fn insert(&self, sorted: &mut Vec<u32>, new: &[u32]) {
        if new.len() > 64 + sorted.len() / 64 {
            sorted.extend_from_slice(new);
            return self.sort(sorted);
        }
        for &slot in new {
            let place = self.place(slot, 0);
            let at = sorted
                .partition_point(|&other| self.compare(&self.place(other, 0), &place).is_lt());
            sorted.insert(at, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(look: &Look, files: &[(&str, Kind, Option<Facts>)]) -> Vec<String> {
        let (mut entries, mut keys) = (Entries::default(), Keys::default());
        for &(name, kind, facts) in files {
            let slot = entries.add(name.as_bytes(), kind, false);
            entries.learn(slot, kind, false, facts);
            keys.set(slot, name.as_bytes());
        }
        let order = Order { look, entries: &entries, keys: &keys };
        let mut slots: Vec<u32> = entries.live().collect();
        order.sort(&mut slots);
        let mut one_by_one = Vec::new();
        entries.live().for_each(|slot| order.insert(&mut one_by_one, &[slot]));
        assert_eq!(slots, one_by_one);
        slots.iter().map(|&s| String::from_utf8(entries.name(s).to_vec()).unwrap()).collect()
    }

    fn sized(size: u64) -> Option<Facts> {
        Some(Facts { size, modified: -(size as i64), ..Facts::default() })
    }

    #[test]
    fn each_column_both_ways() {
        let files = [
            ("b.txt", Kind::File, sized(3)),
            ("a.zip", Kind::File, sized(3)),
            ("c", Kind::File, sized(10)),
            ("lost", Kind::File, None),
            ("z", Kind::Folder, sized(4096)),
            ("Music", Kind::Folder, sized(4096)),
        ];
        let check = |sort, descending, folders_first, expected: &str| {
            let look = Look { sort, descending, folders_first, ..Look::default() };
            assert_eq!(sorted(&look, &files).join(" "), expected, "{look:?}");
        };
        check(Sort::Name, false, true, "Music z a.zip b.txt c lost");
        check(Sort::Name, true, true, "z Music lost c b.txt a.zip");
        check(Sort::Name, false, false, "a.zip b.txt c lost Music z");
        check(Sort::Size, false, true, "Music z a.zip b.txt c lost");
        check(Sort::Size, true, true, "Music z c a.zip b.txt lost");
        check(Sort::Size, true, false, "c a.zip b.txt lost Music z");
        check(Sort::Modified, false, true, "Music z c a.zip b.txt lost");
        check(Sort::Extension, false, true, "Music z c lost b.txt a.zip");
        check(Sort::Extension, true, true, "Music z a.zip b.txt c lost");
        check(Sort::Created, true, true, "Music z a.zip b.txt c lost");
    }

    #[test]
    fn many_are_sorted_like_few() {
        let names: Vec<String> = (0..40_000u32)
            .map(|n| format!("IMG {}", n.wrapping_mul(2_654_435_761) % 7919))
            .collect();
        let (mut entries, mut keys) = (Entries::default(), Keys::default());
        for (n, name) in names.iter().enumerate() {
            let name = format!("{name} {n}");
            let slot = entries.add(name.as_bytes(), Kind::File, false);
            keys.set(slot, name.as_bytes());
        }
        let look = Look::default();
        let order = Order { look: &look, entries: &entries, keys: &keys };
        let mut slots: Vec<u32> = entries.live().collect();
        order.sort(&mut slots);
        let mut slow: Vec<u32> = entries.live().collect();
        slow.sort_by(|&a, &b| keys.get(a).cmp(keys.get(b)));
        assert_eq!(slots, slow);
    }

    #[test]
    fn a_filter_finds_words_and_patterns() {
        let check = |text: &str, name: &str| Filter::new(text).matches(OsStr::new(name));
        assert!(check("", "anything"));
        assert!(check("rep 20", "2024 Report.pdf"));
        assert!(!check("rep 21", "2024 Report.pdf"));
        assert!(check("arger", "Ärger.txt"));
        assert!(check("ÄRGER", "arger.txt"));
        assert!(check("*.JPG", "photo.jpg"));
        assert!(!check("*.jpg", "photo.jpg.part"));
        assert!(check("p?oto*", "Photo"));
        assert!(check("*a*b*", "xxaxxabxx"));
        assert!(!check("*a*b", "ab a"));
        assert!(check("*.jpg pho", "photo.jpg"));
        assert!(Filter::new("  ").is_empty());
    }

    #[test]
    fn spots_are_where_the_reader_sees_the_words() {
        let spots = |text: &str, name: &str| -> Vec<String> {
            Filter::new(text).spots(name).into_iter().map(|s| name[s].to_owned()).collect()
        };
        assert_eq!(spots("port 24", "2024 Report.pdf"), ["24", "port"]);
        assert_eq!(spots("arg", "xÄrger"), ["Ärg"]);
        assert_eq!(spots("rep epo", "Report"), ["Repo"]);
        assert_eq!(spots("ss", "Straße"), ["ß"]);
        assert!(spots("zzz", "Report").is_empty());
    }
}
