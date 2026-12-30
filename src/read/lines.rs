//! The lines of a file that have a text in them.

use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;

use super::key::fold;
use super::look::{find, spots};

/// Most files are smaller than this and read in one go.
const BLOCK: usize = 256 << 10;
/// Of one file, more lines than this are only counted.
const KEEP: usize = 50;
/// The longest a line is shown, in characters, and how many of them stand before what was found.
const WIDTH: usize = 240;
const BEFORE: usize = 40;

/// A line of a file, cut to what is worth showing: without the spaces before it, and of a very
/// long one the part around what was found, with `…` where something is left out.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Line {
    /// Counted from 1.
    pub number: u32,
    pub text: String,
    /// What was found, as byte ranges in `text`.
    pub spots: Vec<Range<usize>>,
}

/// What is looked for: the text as it is, but for letter size and accents.
pub(super) struct Needle(Vec<u8>);

impl Needle {
    /// None for a text so short that every file has it.
    pub fn new(text: &str) -> Option<Self> {
        let mut folded = Vec::new();
        fold(text.trim().as_bytes(), &mut folded);
        (folded.len() >= 2).then_some(Self(folded))
    }
}

#[derive(Default)]
pub(super) struct Scratch {
    block: Vec<u8>,
    small: Vec<u8>,
    folded: Vec<u8>,
}

/// The first lines that have the needle, and how many have it. None for a file that isn't text
/// and when `stop` says so.
pub(super) fn lines_with(
    file: &mut File,
    needle: &Needle,
    scratch: &mut Scratch,
    stop: impl Fn() -> bool,
) -> io::Result<Option<(Vec<Line>, usize)>> {
    let mut block = std::mem::take(&mut scratch.block);
    block.resize(BLOCK, 0);
    let mut search = Lines { needle, scratch, number: 1, lines: Vec::new(), count: 0 };
    let (mut kept, mut first) = (0, true);
    let whole = loop {
        if stop() {
            break Ok(false);
        }
        let new = match file.read(&mut block[kept..]) {
            Ok(new) => new,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(error),
        };
        let filled = kept + new;
        if std::mem::take(&mut first) && block[..filled.min(8 << 10)].contains(&0) {
            break Ok(false);
        }
        let end = match block[kept..filled].iter().rposition(|&b| b == b'\n') {
            _ if new == 0 => filled,
            Some(at) => kept + at + 1,
            // a line longer than the block is taken in pieces
            None if filled == block.len() => filled,
            None => {
                kept = filled;
                continue;
            }
        };
        search.look_through(&block[..end]);
        block.copy_within(end..filled, 0);
        kept = filled - end;
        if new == 0 {
            break Ok(true);
        }
    };
    let found = (search.lines, search.count);
    scratch.block = block;
    whole.map(|whole| whole.then_some(found))
}

struct Lines<'a> {
    needle: &'a Needle,
    scratch: &'a mut Scratch,
    number: u32,
    lines: Vec<Line>,
    count: usize,
}

impl Lines<'_> {
    fn look_through(&mut self, text: &[u8]) {
        let line_at = |at: usize| {
            let from = text[..at].iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
            let to = text[at..].iter().position(|&b| b == b'\n').map_or(text.len(), |n| at + n);
            from..to
        };
        let Scratch { small, folded, .. } = &mut *self.scratch;
        small.clear();
        small.extend(text.iter().map(u8::to_ascii_lowercase));
        let mut lines: Vec<Range<usize>> = Vec::new();
        let mut at = 0;
        while let Some(found) = find(&small[at..], &self.needle.0) {
            let line = line_at(at + found);
            at = line.end;
            lines.push(line);
        }
        // only a line with other letters can have it in another spelling
        if !text.is_ascii() {
            let mut at = 0;
            while let Some(other) = text[at..].iter().position(|b| !b.is_ascii()) {
                let line = line_at(at + other);
                at = line.end;
                folded.clear();
                fold(&text[line.clone()], folded);
                if find(folded, &self.needle.0).is_some() {
                    lines.push(line);
                }
            }
            lines.sort_unstable_by_key(|line| line.start);
            lines.dedup();
        }
        self.count += lines.len();
        let newlines = |text: &[u8]| text.iter().filter(|&&b| b == b'\n').count() as u32;
        let mut counted = 0;
        for line in lines {
            if self.lines.len() == KEEP {
                return;
            }
            self.number += newlines(&text[counted..line.start]);
            counted = line.start;
            self.lines.push(self.needle.line(self.number, &text[line]));
        }
        self.number += newlines(&text[counted..]);
    }
}

impl Needle {
    fn line(&self, number: u32, line: &[u8]) -> Line {
        let text = String::from_utf8_lossy(self.piece(line));
        let text = text.trim();
        let found = spots(text, &[&self.0], true);
        let first = found.first().map_or(0, |spot| spot.start);
        let chars_before = text[..first].chars().count();
        if text.chars().count() <= WIDTH {
            return Line { number, text: text.to_owned(), spots: found };
        }
        let mut places = text.char_indices().map(|(at, _)| at);
        let from = match chars_before.checked_sub(BEFORE) {
            Some(skip) if skip > 0 => places.nth(skip).unwrap_or(0),
            _ => 0,
        };
        let to = text[from..].char_indices().nth(WIDTH).map_or(text.len(), |(at, _)| from + at);
        let mark = |cut: bool| if cut { "…" } else { "" };
        let before = mark(from > 0);
        let spots = found
            .into_iter()
            .filter(|spot| spot.start < to)
            .map(|spot| {
                let shift = |at: usize| at.min(to) - from + before.len();
                shift(spot.start)..shift(spot.end)
            })
            .collect();
        let text = format!("{before}{}{}", &text[from..to], mark(to < text.len()));
        Line { number, text, spots }
    }

    /// Of a line of a megabyte, a few thousand bytes with the needle.
    fn piece<'a>(&self, line: &'a [u8]) -> &'a [u8] {
        const PIECE: usize = 4096;
        if line.len() <= PIECE {
            return line;
        }
        let mut folded = Vec::new();
        (0..line.len())
            .step_by(PIECE / 2)
            .map(|from| &line[from..line.len().min(from + PIECE)])
            .find(|piece| {
                folded.clear();
                fold(piece, &mut folded);
                find(&folded, &self.0).is_some()
            })
            .unwrap_or(&line[..PIECE])
    }
}
