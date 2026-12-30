//! What a copy or move set out to do, on disk while it runs, so that one cut off by a crash or a
//! power cut can be taken up again.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{FlockOperation, flock};

use super::Dirs;

/// A copy or move that never came to its end. Give it to [`super::Op::Resume`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    pub moving: bool,
    pub sources: Vec<PathBuf>,
    pub into: PathBuf,
    pub(super) journal: PathBuf,
}

impl Unfinished {
    /// Forgets it without taking it up.
    pub fn forget(&self) {
        let _ = fs::remove_file(&self.journal);
    }
}

/// The note of a running job: locked while it runs, gone when it ends.
pub(super) struct Journal {
    path: PathBuf,
    _lock: File,
}

impl Journal {
    /// None when it can't be written: the job runs all the same.
    pub fn open(dirs: &Dirs, moving: bool, sources: &[PathBuf], into: &Path) -> Option<Journal> {
        let folder = folder(dirs);
        fs::create_dir_all(&folder).ok()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos();
        let path = folder.join(format!("{now}-{}", std::process::id()));
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
        flock(&file, FlockOperation::NonBlockingLockExclusive).ok()?;
        let mut text: Vec<u8> = if moving { b"move\0".to_vec() } else { b"copy\0".to_vec() };
        for path in std::iter::once(into).chain(sources.iter().map(PathBuf::as_path)) {
            text.extend_from_slice(path.as_os_str().as_bytes());
            text.push(0);
        }
        file.write_all(&text).ok()?;
        file.sync_data().ok()?;
        Some(Journal { path, _lock: file })
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn folder(dirs: &Dirs) -> PathBuf {
    dirs.data.join("files/jobs")
}

/// The copies and moves that were cut off. Those still running, here or in another window, are
/// not among them.
pub fn unfinished(dirs: &Dirs) -> Vec<Unfinished> {
    let mut found: Vec<Unfinished> = fs::read_dir(folder(dirs))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| read(&entry.path()))
        .collect();
    found.sort_by(|a, b| a.journal.cmp(&b.journal));
    found
}

fn read(journal: &Path) -> Option<Unfinished> {
    let file = File::open(journal).ok()?;
    flock(&file, FlockOperation::NonBlockingLockExclusive).ok()?;
    let text = fs::read(journal).ok()?;
    // cut off while it was written itself: nothing was copied yet
    let mut fields = text.strip_suffix(b"\0")?.split(|&b| b == 0);
    let moving = match fields.next()? {
        b"move" => true,
        b"copy" => false,
        _ => return None,
    };
    let mut paths = fields.map(|field| PathBuf::from(OsString::from_vec(field.to_vec())));
    let into = paths.next()?;
    let sources = paths.collect();
    Some(Unfinished { moving, sources, into, journal: journal.to_owned() })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::super::{Control, Event, Op, run};
    use super::*;

    #[test]
    fn a_job_cut_off_is_found_and_taken_up_without_asking_about_what_arrived() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-journal");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("d")).unwrap();
        fs::create_dir_all(root.join("into")).unwrap();
        for name in ["a", "b"] {
            fs::write(root.join("d").join(name), name).unwrap();
        }
        let dirs = Dirs { data: root.join("data"), mounts: Vec::new() };
        let control = Control::default();
        let sources = [root.join("d")];
        // as a move leaves it when the power goes: "a" is over there but not yet gone from here
        run(
            Op::Copy { sources: sources.to_vec(), into: root.join("into") },
            &dirs,
            &control,
            |_| {},
        );
        fs::remove_file(root.join("into/d/b")).unwrap();
        let journal = Journal::open(&dirs, true, &sources, &root.join("into")).unwrap();
        assert_eq!(unfinished(&dirs), [], "it is running");
        let Journal { path, _lock } = &journal;
        let text = fs::read(path).unwrap();
        let cut = path.with_file_name(OsStr::new("cut"));
        fs::write(&cut, text).unwrap();
        drop(journal);

        let found = unfinished(&dirs).remove(0);
        assert_eq!((found.moving, &found.sources[..]), (true, &sources[..]));
        let summary = run(Op::Resume(found), &dirs, &control, |event| {
            assert!(matches!(event, Event::Progress(_)), "{event:?}");
        });
        assert_eq!(summary.failed, []);
        assert!(!root.join("d").exists());
        assert_eq!(fs::read(root.join("into/d/a")).unwrap(), b"a");
        assert_eq!(fs::read(root.join("into/d/b")).unwrap(), b"b");
        assert_eq!(unfinished(&dirs), []);
    }
}
