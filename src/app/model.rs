//! The folder a tab shows: its rows, their order and what is selected.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Row {
    pub name: OsString,
    pub dir: bool,
    /// Bytes of a file; items of a folder where they are known.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub picked: bool,
}

impl Row {
    pub fn kind(&self) -> &'static str {
        if self.dir {
            return "Folder";
        }
        match extension(self.name.as_bytes()).as_slice() {
            b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"svg" | b"avif" => "Image",
            b"mp4" | b"mkv" | b"webm" | b"mov" | b"avi" => "Video",
            b"mp3" | b"flac" | b"ogg" | b"opus" | b"wav" | b"m4a" => "Audio",
            b"zip" | b"tar" | b"gz" | b"xz" | b"zst" | b"7z" | b"rar" => "Archive",
            b"pdf" => "PDF",
            b"md" | b"txt" | b"log" => "Text",
            b"rs" | b"c" | b"h" | b"cs" | b"py" | b"js" | b"ts" | b"sh" => "Code",
            b"toml" | b"json" | b"yaml" | b"yml" | b"ini" | b"conf" => "Settings",
            _ => "File",
        }
    }
}

fn extension(name: &[u8]) -> Vec<u8> {
    match name.iter().rposition(|&b| b == b'.') {
        Some(at) if at > 0 => name[at + 1..].to_ascii_lowercase(),
        _ => Vec::new(),
    }
}

/// Letters without regard to case and runs of digits as the numbers they are.
pub fn natural(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (x, y) = (digits(a, &mut i), digits(b, &mut j));
            let by_value = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if by_value != Ordering::Equal {
                return by_value;
            }
        } else {
            let by_letter = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if by_letter != Ordering::Equal {
                return by_letter;
            }
            (i, j) = (i + 1, j + 1);
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

/// The run of digits at `at` without its leading noughts.
fn digits<'a>(of: &'a [u8], at: &mut usize) -> &'a [u8] {
    let start = *at;
    while *at < of.len() && of[*at].is_ascii_digit() {
        *at += 1;
    }
    let run = &of[start..*at];
    &run[run.iter().take_while(|&&b| b == b'0').count()..]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
    Modified,
    Kind,
}

/// How a row is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// It alone.
    One,
    /// It joins or leaves what is picked.
    Toggle,
    /// Everything from where the range began.
    Range,
}

#[derive(Debug)]
pub struct Listing {
    pub rows: Vec<Row>,
    pub column: Column,
    pub reversed: bool,
    pub cursor: usize,
    /// Where a range begins.
    anchor: usize,
    /// What is picked stays as the cursor moves: it was marked by key.
    sticky: bool,
    /// Moving extends the range: `V`.
    visual: bool,
    /// The first row shown.
    pub offset: i32,
    /// The cursor is to be scrolled to.
    pub reveal: bool,
}

impl Listing {
    pub fn new(rows: Vec<Row>) -> Listing {
        let mut listing = Listing {
            rows,
            column: Column::Name,
            reversed: false,
            cursor: 0,
            anchor: 0,
            sticky: false,
            visual: false,
            offset: 0,
            reveal: true,
        };
        listing.sort();
        listing.cursor = 0;
        listing
    }

    /// Sorts by `column`; the same one again turns the order round.
    pub fn sort_by(&mut self, column: Column) {
        self.reversed = self.column == column && !self.reversed;
        self.column = column;
        self.sort();
    }

    fn sort(&mut self) {
        let under = self.rows.get(self.cursor).map(|row| row.name.clone());
        let (column, reversed) = (self.column, self.reversed);
        self.rows.sort_by(|a, b| {
            let by_column = match column {
                Column::Name => Ordering::Equal,
                Column::Size => a.size.cmp(&b.size),
                Column::Modified => a.modified.cmp(&b.modified),
                Column::Kind => a.kind().cmp(b.kind()),
            };
            let by = by_column.then_with(|| natural(a.name.as_bytes(), b.name.as_bytes()));
            // folders lead whichever way the order runs
            b.dir.cmp(&a.dir).then(if reversed { by.reverse() } else { by })
        });
        if let Some(under) = under {
            self.cursor = self.rows.iter().position(|row| row.name == under).unwrap_or(0);
        }
        self.anchor = self.cursor;
        self.reveal = true;
    }

    /// Puts the cursor on `at`, taking it as `how` says.
    pub fn take(&mut self, at: usize, how: Take) {
        if at >= self.rows.len() {
            return;
        }
        self.cursor = at;
        self.reveal = true;
        match how {
            Take::One => {
                self.clear();
                self.anchor = at;
            }
            Take::Toggle => {
                self.rows[at].picked = !self.rows[at].picked;
                self.anchor = at;
                self.sticky = true;
            }
            Take::Range => self.pick_range(),
        }
    }

    /// Moves the cursor by key.
    pub fn step(&mut self, by: isize, extend: bool) {
        let last = self.rows.len().saturating_sub(1);
        let to = self.cursor.saturating_add_signed(by).min(last);
        self.cursor = to;
        self.reveal = true;
        if extend || self.visual {
            self.pick_range();
        } else {
            if !self.sticky {
                self.clear();
            }
            self.anchor = to;
        }
    }

    /// `m`: marks or unmarks the cursor's row and goes on to the next.
    pub fn mark(&mut self) {
        let Some(row) = self.rows.get_mut(self.cursor) else { return };
        row.picked = !row.picked;
        (self.sticky, self.visual) = (true, false);
        self.step(1, false);
    }

    pub fn toggle_visual(&mut self) {
        self.visual = !self.visual;
        if self.visual {
            self.anchor = self.cursor;
            self.pick_range();
        }
        self.sticky = true;
    }

    pub fn pick_all(&mut self) {
        self.rows.iter_mut().for_each(|row| row.picked = true);
        self.sticky = true;
    }

    pub fn clear(&mut self) {
        self.rows.iter_mut().for_each(|row| row.picked = false);
        (self.sticky, self.visual) = (false, false);
    }

    fn pick_range(&mut self) {
        let (from, to) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
        for (at, row) in self.rows.iter_mut().enumerate() {
            row.picked = (from..=to).contains(&at);
        }
    }

    pub fn picked(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, dir: bool, size: u64) -> Row {
        Row { name: name.into(), dir, size: Some(size), modified: None, picked: false }
    }

    fn listing() -> Listing {
        Listing::new(vec![
            row("b10", false, 1),
            row("B2", false, 3),
            row("zoo", true, 0),
            row("a", false, 2),
        ])
    }

    fn names(listing: &Listing) -> Vec<&str> {
        listing.rows.iter().filter_map(|row| row.name.to_str()).collect()
    }

    fn picked(listing: &Listing) -> Vec<&str> {
        listing.picked().filter_map(|row| row.name.to_str()).collect()
    }

    #[test]
    fn folders_lead_and_numbers_count() {
        let mut listing = listing();
        assert_eq!(names(&listing), ["zoo", "a", "B2", "b10"]);
        listing.sort_by(Column::Size);
        assert_eq!(names(&listing), ["zoo", "b10", "a", "B2"]);
        listing.sort_by(Column::Size);
        assert_eq!(names(&listing), ["zoo", "B2", "a", "b10"]);
    }

    #[test]
    fn the_cursor_stays_on_its_file_through_a_sort() {
        let mut listing = listing();
        listing.take(3, Take::One);
        listing.sort_by(Column::Size);
        assert_eq!(listing.rows[listing.cursor].name, "b10");
    }

    #[test]
    fn marks_stay_while_the_cursor_moves_and_a_range_does_not() {
        let mut listing = listing();
        listing.mark();
        listing.step(1, false);
        listing.mark();
        assert_eq!(picked(&listing), ["zoo", "B2"]);
        listing.clear();
        listing.take(1, Take::One);
        listing.take(3, Take::Range);
        assert_eq!(picked(&listing), ["a", "B2", "b10"]);
        listing.step(-1, false);
        assert!(picked(&listing).is_empty());
    }

    #[test]
    fn an_empty_folder_takes_any_key() {
        let mut listing = Listing::new(Vec::new());
        listing.step(1, true);
        listing.mark();
        listing.toggle_visual();
        listing.take(0, Take::One);
        assert!(picked(&listing).is_empty());
    }
}
