//! A count of folders as the pieces the view takes.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::read::{At, Count, Counted, FolderState};

use super::arcs::{LEVELS, Piece};

/// Turns a [`Count`] into pieces, and the view's keys back into paths. Clones are one.
#[derive(Clone)]
pub struct Scan {
    count: Count,
    known: Arc<Mutex<Known>>,
    /// Sizes by the files' lengths, not by the room they take on the disk.
    by_length: bool,
}

/// What the keys given out stand for: an even one a folder, an odd one a file.
#[derive(Default)]
struct Known {
    folders: Vec<At>,
    folder_keys: HashMap<At, u64>,
    files: Vec<(At, OsString)>,
    file_keys: HashMap<(At, OsString), u64>,
}

impl Known {
    fn folder(&mut self, at: At) -> u64 {
        *self.folder_keys.entry(at).or_insert_with(|| {
            self.folders.push(at);
            (self.folders.len() as u64 - 1) * 2
        })
    }

    fn file(&mut self, at: At, name: OsString) -> u64 {
        *self.file_keys.entry((at, name)).or_insert_with_key(|file| {
            self.files.push(file.clone());
            (self.files.len() as u64 - 1) * 2 + 1
        })
    }
}

impl Scan {
    pub fn new(count: Count, by_length: bool) -> Self {
        Self { count, known: Arc::default(), by_length }
    }

    /// The folder `keys` lead to from the root, as deep as the rings go.
    pub fn piece(&self, keys: &[u64]) -> Option<Piece> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let at = match keys.last() {
            None => Counted::ROOT,
            Some(&key) if key % 2 == 0 => *known.folders.get(key as usize / 2)?,
            Some(_) => return None,
        };
        let look = self.count.look();
        let folder = look.folder(at);
        if folder.state == FolderState::Gone {
            return None;
        }
        let total = if self.by_length { folder.size.bytes } else { folder.size.disk };
        // what is narrower than a ring piece can be is only summed, but for the list's rows
        let mut piece = self.build(&look, at, LEVELS, total / 180, &mut known);
        piece.key = keys.last().copied().unwrap_or(0);
        Some(piece)
    }

    /// Where the piece of the last of `keys` is on the disk.
    pub fn path(&self, keys: &[u64]) -> Option<PathBuf> {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(&key) = keys.last() else { return Some(self.count.root().to_path_buf()) };
        let index = key as usize / 2;
        if key % 2 == 0 {
            return Some(self.count.look().path(*known.folders.get(index)?));
        }
        let (at, name) = known.files.get(index)?;
        Some(self.count.look().path(*at).join(name))
    }

    fn build(
        &self,
        look: &Counted<'_>,
        at: At,
        depth: u32,
        least: u64,
        known: &mut Known,
    ) -> Piece {
        let folder = look.folder(at);
        let note = match folder.state {
            FolderState::Unreadable => Some("could not be read"),
            FolderState::Mount => Some("another drive, not counted"),
            _ if folder.size.unreadable > 0 => Some("some of it could not be read"),
            _ => None,
        };
        let mut piece = Piece {
            name: folder.name.to_string_lossy().into_owned(),
            size: if self.by_length { folder.size.bytes } else { folder.size.disk },
            files: folder.size.files,
            note,
            ..Piece::default()
        };
        if depth == 0 {
            return piece;
        }
        // the folder in the middle lists everything; further out only what a ring can show
        let all = depth == LEVELS;
        let mut rest = Piece::default();
        let mut gather = |size: u64, files: u64| {
            rest.smaller += 1;
            rest.size += size;
            rest.files += files;
        };
        for below in look.folders_in(at) {
            let size = if self.by_length { below.size.bytes } else { below.size.disk };
            if !all && size <= least {
                gather(size, below.size.files);
                continue;
            }
            let mut child = self.build(look, below.at, depth - 1, least, known);
            child.key = known.folder(below.at);
            piece.below.push(child);
        }
        for file in look.files_in(at) {
            let size = if self.by_length { file.bytes } else { file.disk };
            // another of its names counted it
            let size = if file.counted_elsewhere { 0 } else { size };
            if !all && size <= least {
                gather(size, 1);
                continue;
            }
            let mut child = Piece::file(file.name.to_string_lossy(), size);
            child.key = known.file(at, file.name.to_os_string());
            child.note = file.counted_elsewhere.then_some("counted under another name");
            piece.below.push(child);
        }
        piece.below.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        if rest.smaller > 0 {
            rest.name = format!("{} smaller", rest.smaller);
            rest.key = u64::MAX;
            piece.below.push(rest);
        }
        piece
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// A new empty folder beside the test program, in the build folder.
    fn place(name: &str) -> PathBuf {
        let program = std::env::current_exe().unwrap();
        let place = program.parent().unwrap().join(format!("usage-{name}"));
        let _ = fs::remove_dir_all(&place);
        fs::create_dir_all(&place).unwrap();
        place
    }

    fn counted(root: &Path) -> Scan {
        let (send, news) = mpsc::channel();
        let count = Count::files(root, move |p| {
            let _ = send.send(p.is_done());
        });
        while !news.recv_timeout(Duration::from_secs(20)).unwrap() {}
        Scan::new(count, false)
    }

    #[test]
    fn pieces_have_the_room_taken_and_lead_back_to_their_paths() {
        let root = place("pieces");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/large"), vec![1; 400_000]).unwrap();
        fs::write(root.join("a/small"), b"x").unwrap();
        fs::hard_link(root.join("a/b/large"), root.join("again")).unwrap();
        let scan = counted(&root);
        let top = scan.piece(&[]).unwrap();
        let taken: u64 = ["", "a", "a/b", "a/b/large", "a/small"]
            .map(|p| fs::metadata(root.join(p)).unwrap().blocks() * 512)
            .iter()
            .sum();
        assert_eq!(top.size, taken, "the file with two names once");
        assert_eq!(top.files, 3);
        let a = top.below.iter().find(|p| p.name == "a").unwrap();
        let in_a = scan.piece(&[a.key]).unwrap();
        assert_eq!((in_a.name.as_str(), in_a.size), ("a", a.size));
        assert_eq!(scan.path(&[a.key]).unwrap(), root.join("a"));
        let small = in_a.below.iter().find(|p| p.name == "small").unwrap();
        assert_eq!(scan.path(&[a.key, small.key]).unwrap(), root.join("a/small"));
    }
}
