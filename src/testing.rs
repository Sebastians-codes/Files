//! What tests of several parts need.

use std::collections::HashSet;

use qxtui::core::Picture;
use qxtui::render::cell::Cell;
use qxtui::terminal::HeadlessHandle;

/// What a terminal says first that keeps pictures, in cells of 10 by 20 pixels.
const HELLO: &[u8] = b"\x1bP>|kitty(0.40)\x1b\\\x1b[6;20;10t";

/// A terminal that keeps the pictures it is sent.
pub struct Keeper {
    handle: HeadlessHandle,
    /// Those it has been sent whole and not been told to delete.
    pub there: HashSet<u32>,
    /// The one that comes in pieces.
    coming: Option<u32>,
    /// The beginning of an order whose end has yet to come.
    unread: Vec<u8>,
}

impl Keeper {
    pub fn new(handle: HeadlessHandle) -> Self {
        handle.input(HELLO);
        Self { handle, there: HashSet::new(), coming: None, unread: Vec::new() }
    }

    /// Takes in what was written to the terminal, and answers it.
    pub fn hear(&mut self) {
        self.unread.extend(self.handle.take_output());
        let mut answers = String::new();
        while let Some(from) = self.unread.iter().position(|&byte| byte == 0x1b) {
            let is_order = self.unread[from..].starts_with(b"\x1b_G");
            let end = self.unread[from..].windows(2).position(|two| two == b"\x1b\\");
            if is_order && let Some(end) = end {
                let order = String::from_utf8_lossy(&self.unread[from + 3..from + end]);
                let order = order.split(';').next().unwrap_or_default().to_owned();
                self.unread.drain(..from + end + 2);
                answers.extend(self.obey(&order).map(|id| format!("\x1b_Gi={id};OK\x1b\\")));
                continue;
            }
            // another two bytes may make it one
            if is_order || self.unread.len() < from + 3 {
                break;
            }
            if self.unread[from..].starts_with(b"\x1b[c") {
                answers.push_str("\x1b[?62c");
            }
            self.unread.drain(..=from);
        }
        self.handle.input(answers.as_bytes());
    }

    /// Does as it is told, and names the picture or question that wants an answer.
    fn obey(&mut self, order: &str) -> Option<u32> {
        let word = |name: &str| {
            order.split(',').find_map(|word| word.strip_prefix(name)?.strip_prefix('='))
        };
        let id = word("i").and_then(|id| id.parse().ok());
        match word("a") {
            Some("d") => _ = self.there.remove(&id?),
            Some("q") => return id.filter(|_| word("t") == Some("d")),
            Some("t" | "T") => self.coming = id,
            _ => {}
        }
        if word("m") == Some("1") {
            return None;
        }
        let whole = self.coming.take()?;
        self.there.insert(whole);
        Some(whole)
    }
}

/// The picture a cell shows a piece of, in a terminal that keeps them.
pub fn pictured(cell: &Cell) -> Option<u32> {
    let color = cell.fg;
    cell.place().map(|_| u32::from_be_bytes([0, color.r(), color.g(), color.b()]))
}

/// The number the terminal knows a picture by.
pub fn number(picture: &Picture) -> u32 {
    let said = format!("{:?}", picture.id());
    said.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap()
}
