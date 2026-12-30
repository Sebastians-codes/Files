//! Copying and moving.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink};
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Mode, OFlags, RenameFlags, Timespec, Timestamps};
use rustix::io::Errno;

use super::job::Job;
use super::journal::Journal;
use super::{Answer, Kind, New, Step};

const CHUNK: usize = 4 << 20;
const NAME_MAX: usize = 255;

/// Where an item is to go, once anything in the way is dealt with.
enum Place {
    Free(PathBuf),
    Merge(PathBuf),
    Leave,
    /// It is there already.
    Arrived,
}

impl Job<'_> {
    pub(super) fn transfer(&mut self, sources: &[PathBuf], into: &Path, moving: bool) {
        self.record.label(if moving { "move" } else { "copy" }, sources.len());
        let real_into = match fs::canonicalize(into) {
            Ok(path) if path.is_dir() => path,
            Ok(_) => return self.fail(into, "not a folder"),
            Err(error) => return self.fail(into, error),
        };
        let mut items = Vec::new();
        for source in sources {
            let Some(name) = plain_name(source) else {
                self.fail(source, "not a file or folder that can be moved or copied");
                continue;
            };
            let meta = match fs::symlink_metadata(source) {
                Ok(meta) => meta,
                Err(error) => {
                    self.fail(source, error);
                    continue;
                }
            };
            if meta.is_dir()
                && fs::canonicalize(source).is_ok_and(|real| real_into.starts_with(real))
            {
                self.fail(source, "a folder can't go inside itself");
                continue;
            }
            // a move within a drive is one rename: nothing under it needs counting
            let renamed = moving && fs::metadata(into).is_ok_and(|into| into.dev() == meta.dev());
            if renamed {
                self.progress.items_total += 1;
            } else {
                self.count(source);
            }
            items.push((source, into.join(name)));
        }
        // a move by renaming is done at once: only what takes time can be cut off
        let lasting = !moving
            || items.iter().any(|(source, _)| {
                let drive = |path: &Path| fs::symlink_metadata(path).map(|meta| meta.dev()).ok();
                drive(source) != drive(&real_into)
            });
        let _journal =
            (lasting && !self.resuming).then(|| Journal::open(self.dirs, moving, sources, into));
        for (source, target) in items {
            if !self.control.go() {
                break;
            }
            if moving {
                self.move_item(source, &target);
            } else {
                self.copy_item(source, &target, true);
            }
        }
    }

    /// Settles what is at `target` before `source` goes there.
    fn place(&mut self, source: &Path, target: &Path, moving: bool) -> io::Result<Place> {
        let there = match fs::symlink_metadata(target) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Place::Free(target.to_owned()));
            }
            Err(error) => return Err(error),
        };
        let here = fs::symlink_metadata(source)?;
        if (here.dev(), here.ino()) == (there.dev(), there.ino()) {
            // onto itself: a copy duplicates, a move has nothing to do
            return Ok(if moving { Place::Leave } else { Place::Free(free_name(target)) });
        }
        if self.resuming && here.is_dir() && there.is_dir() {
            return Ok(Place::Merge(target.to_owned()));
        }
        if self.resuming && here.is_file() && there.is_file() && alike(&here, &there) {
            if moving {
                // the source goes only if every byte is over there
                let (mut a, mut b) = (File::open(source)?, File::open(target)?);
                if !same_start(&mut a, &mut b, here.len())? {
                    return self.settle(source, target, &here, &there);
                }
                b.sync_all()?;
                fs::remove_file(source)?;
                let from = source.to_owned();
                self.record.push(Step::Moved { from, to: target.to_owned() });
            }
            return Ok(Place::Arrived);
        }
        self.settle(source, target, &here, &there)
    }

    /// Asks about what is in the way, and does as told.
    fn settle(
        &mut self,
        source: &Path,
        target: &Path,
        here: &Metadata,
        there: &Metadata,
    ) -> io::Result<Place> {
        Ok(match self.ask(source, target)? {
            Answer::KeepBoth => Place::Free(free_name(target)),
            Answer::Merge if here.is_dir() && there.is_dir() => Place::Merge(target.to_owned()),
            // what holds the source can't be thrown away to make room for it
            Answer::Replace if holds(target, source) => Place::Free(free_name(target)),
            Answer::Replace => {
                self.trash_one(target)?;
                Place::Free(target.to_owned())
            }
            _ => Place::Leave,
        })
    }

    /// Copies `source` to `target`. True when all of it arrived. `note` records what is made:
    /// not inside a folder the job made, which is recorded as a whole.
    pub(super) fn copy_item(&mut self, source: &Path, target: &Path, note: bool) -> bool {
        self.at(source);
        let done = self.attempt(source, |job| {
            let meta = fs::symlink_metadata(source)?;
            let target = match job.place(source, target, false)? {
                Place::Free(target) => target,
                Place::Merge(target) => return Ok(job.copy_into(source, &target, true)),
                Place::Leave => return Ok(false),
                Place::Arrived => return Ok(true),
            };
            if meta.is_dir() {
                make_dir(&target)?;
                if note {
                    job.record.push(Step::Created(target.clone()));
                }
                let whole = job.copy_into(source, &target, false);
                finish_dir(&meta, &target)?;
                Ok(whole)
            } else {
                job.copy_leaf(source, &meta, &target)?;
                if note {
                    job.record.push(Step::Created(target));
                }
                Ok(true)
            }
        });
        self.progress.items_done += 1;
        done.unwrap_or(false)
    }

    fn copy_into(&mut self, source: &Path, target: &Path, note: bool) -> bool {
        let Some(names) = self.attempt(source, |_| names_in(source)) else { return false };
        let mut whole = true;
        for name in names {
            if !self.control.go() {
                return false;
            }
            whole &= self.copy_item(&source.join(&name), &target.join(&name), note);
        }
        whole
    }

    /// A file, a link or a pipe.
    fn copy_leaf(&mut self, source: &Path, meta: &Metadata, target: &Path) -> io::Result<()> {
        let kind = meta.file_type();
        if kind.is_symlink() {
            symlink(fs::read_link(source)?, target)?;
            let times = stamps(meta);
            rustix::fs::utimensat(CWD, target, &times, AtFlags::SYMLINK_NOFOLLOW)?;
        } else if kind.is_file() {
            self.copy_file(source, meta, target)?;
        } else if std::os::unix::fs::FileTypeExt::is_fifo(&kind) {
            rustix::fs::mkfifoat(CWD, target, Mode::from_raw_mode(meta.mode()))?;
        } else {
            return Err(io::Error::other("devices and sockets can't be copied"));
        }
        Ok(())
    }

    /// Writes beside the target and renames into place, so no half file ever has the final name.
    fn copy_file(&mut self, source: &Path, meta: &Metadata, target: &Path) -> io::Result<()> {
        let part = part_of(target);
        let before = self.progress.bytes_done;
        let result = self.fill(source, meta, &part).and_then(|()| rename_new(&part, target));
        if result.is_err() {
            self.progress.bytes_done = before;
            let _ = fs::remove_file(&part);
        }
        result
    }

    fn fill(&mut self, source: &Path, meta: &Metadata, part: &Path) -> io::Result<()> {
        let nofollow = OFlags::NOFOLLOW.bits() as i32;
        let mut from = OpenOptions::new().read(true).custom_flags(nofollow).open(source)?;
        let mut to = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(nofollow)
            .open(part)?;
        // a part left by a copy that was cut off is taken up where it stops
        let mut had = to.metadata()?.len();
        if had > 0 && (had > meta.len() || !same_start(&mut from, &mut to, had)?) {
            to.set_len(0)?;
            had = 0;
        }
        from.seek(SeekFrom::Start(had))?;
        to.seek(SeekFrom::Start(had))?;
        self.progress.bytes_done += had;
        if had == 0 && rustix::fs::ioctl_ficlone(&to, &from).is_ok() {
            self.progress.bytes_done += meta.len();
        } else {
            self.pour(&mut from, &mut to)?;
        }
        copy_attributes(&from, &to);
        to.set_permissions(meta.permissions())?;
        to.set_times(times(meta))?;
        Ok(())
    }

    fn pour(&mut self, from: &mut File, to: &mut File) -> io::Result<()> {
        let mut buffer = Vec::new();
        loop {
            if !self.control.go() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let copied = if buffer.is_empty() {
                match rustix::fs::copy_file_range(&*from, None, &*to, None, CHUNK) {
                    Ok(copied) => copied,
                    // the two drives can't: by way of a buffer
                    Err(Errno::XDEV | Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => {
                        buffer.resize(CHUNK / 4, 0);
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                }
            } else {
                let read = from.read(&mut buffer)?;
                to.write_all(&buffer[..read])?;
                read
            };
            if copied == 0 {
                return Ok(());
            }
            self.progress.bytes_done += copied as u64;
            self.tick();
        }
    }

    /// Moves `source` to `target`. True when all of it left.
    pub(super) fn move_item(&mut self, source: &Path, target: &Path) -> bool {
        self.at(source);
        let done = self.attempt(source, |job| {
            if source == target {
                return Ok(false);
            }
            loop {
                let target = match job.place(source, target, true)? {
                    Place::Free(target) => target,
                    Place::Merge(target) => return job.move_into(source, &target),
                    Place::Leave => return Ok(false),
                    Place::Arrived => return Ok(true),
                };
                match rename_new(source, &target) {
                    Ok(()) => {
                        let from = source.to_owned();
                        job.record.push(Step::Moved { from, to: target });
                        return Ok(true);
                    }
                    // something came there meanwhile: ask about it
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                        return job.carry(source, &target);
                    }
                    Err(error) => return Err(error),
                }
            }
        });
        self.progress.items_done += 1;
        done.unwrap_or(false)
    }

    /// Empties the folder `source` into the one at `target`.
    fn move_into(&mut self, source: &Path, target: &Path) -> io::Result<bool> {
        let mode = fs::symlink_metadata(source)?.mode();
        let mut whole = true;
        for name in names_in(source)? {
            if !self.control.go() {
                return Ok(false);
            }
            self.progress.items_total += 1;
            whole &= self.move_item(&source.join(&name), &target.join(&name));
        }
        if whole {
            fs::remove_dir(source)?;
            let path = source.to_owned();
            self.record.push(Step::Unmade { path, what: New::Folder, mode });
        }
        Ok(whole)
    }

    /// A move to another drive: each file is copied, checked, and only then deleted.
    fn carry(&mut self, source: &Path, target: &Path) -> io::Result<bool> {
        let meta = fs::symlink_metadata(source)?;
        if !meta.is_dir() {
            self.copy_leaf(source, &meta, target)?;
            let now = fs::symlink_metadata(source)?;
            if meta.is_file() {
                let written = File::open(target)?;
                written.sync_all()?;
                let same = written.metadata()?.len() == now.len()
                    && (now.mtime(), now.mtime_nsec()) == (meta.mtime(), meta.mtime_nsec());
                if !same {
                    fs::remove_file(target)?;
                    return Err(io::Error::other("changed while it was copied: it stays here"));
                }
                sync_parent(target)?;
            }
            fs::remove_file(source)?;
            let from = source.to_owned();
            self.record.push(Step::Moved { from, to: target.to_owned() });
            return Ok(true);
        }
        if meta.dev() != fs::symlink_metadata(parent_of(source))?.dev() {
            return Err(io::Error::other("a mounted drive can't be moved"));
        }
        make_dir(target)?;
        let mark = self.record.len();
        let path = target.to_owned();
        self.record.push(Step::Made { path, what: New::Folder, mode: meta.mode() });
        let mut whole = true;
        for name in names_in(source)? {
            if !self.control.go() {
                whole = false;
                break;
            }
            let (from, to) = (source.join(&name), target.join(&name));
            self.at(&from);
            whole &= self.attempt(&from, |job| job.carry(&from, &to)).unwrap_or(false);
            self.progress.items_done += 1;
        }
        finish_dir(&meta, target)?;
        if whole {
            fs::remove_dir(source)?;
            // all of it went: one step undoes it
            self.record.truncate(mark);
            let from = source.to_owned();
            self.record.push(Step::Moved { from, to: target.to_owned() });
        }
        Ok(whole)
    }
}

/// The last name of an absolute path that has no `..` in it.
pub(super) fn plain_name(path: &Path) -> Option<&OsStr> {
    let plain = path.is_absolute() && !path.components().any(|c| c == Component::ParentDir);
    path.file_name().filter(|_| plain)
}

pub(super) fn parent_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("/"))
}

/// Whether `inside` is `folder` or lies in it, by where the folders really are.
pub(super) fn holds(folder: &Path, inside: &Path) -> bool {
    let real = |path: &Path| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => fs::canonicalize(parent).map(|parent| parent.join(name)),
        _ => fs::canonicalize(path),
    };
    matches!((real(folder), real(inside)), (Ok(folder), Ok(inside)) if inside.starts_with(&folder))
}

pub(super) fn names_in(folder: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.file_name())).collect()
}

/// Renames without ever putting something over something else.
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // a file system that can't promise it: look first
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        Err(error) => Err(error.into()),
    }
}

/// The name a file has while it is written.
fn part_of(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().as_bytes();
    let mut part = b".".to_vec();
    part.extend_from_slice(&name[..name.len().min(NAME_MAX - 12)]);
    part.extend_from_slice(b".files-part");
    target.with_file_name(OsString::from_vec(part))
}

/// A name like `path`'s that nothing has: "name (2).ext", "name (3).ext", …
pub(super) fn free_name(path: &Path) -> PathBuf {
    let is_folder = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let name = path.file_name().unwrap_or_default().as_bytes();
    // a folder has no extension, nor has ".bashrc"
    let dot = name.iter().rposition(|&b| b == b'.').filter(|&dot| dot > 0 && !is_folder);
    let (stem, extension) = name.split_at(dot.unwrap_or(name.len()));
    let mut number = 2u32;
    loop {
        let tail = format!(" ({number})");
        let room = NAME_MAX.saturating_sub(tail.len() + extension.len());
        let mut next = stem[..stem.len().min(room)].to_vec();
        next.extend_from_slice(tail.as_bytes());
        next.extend_from_slice(extension);
        let next = path.with_file_name(OsString::from_vec(next));
        if fs::symlink_metadata(&next).is_err() {
            return next;
        }
        number += 1;
    }
}

/// The same length and written at the same moment: a copy keeps that.
fn alike(a: &Metadata, b: &Metadata) -> bool {
    (a.len(), a.mtime(), a.mtime_nsec()) == (b.len(), b.mtime(), b.mtime_nsec())
}

/// Writable until it is filled, whatever the original's permissions.
fn make_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)
}

fn finish_dir(meta: &Metadata, target: &Path) -> io::Result<()> {
    let from = File::open(target)?;
    from.set_permissions(meta.permissions())?;
    from.set_times(times(meta))
}

fn times(meta: &Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    times
}

fn stamps(meta: &Metadata) -> Timestamps {
    Timestamps {
        last_access: Timespec { tv_sec: meta.atime(), tv_nsec: meta.atime_nsec() as _ },
        last_modification: Timespec { tv_sec: meta.mtime(), tv_nsec: meta.mtime_nsec() as _ },
    }
}

/// Extended attributes, where the target takes them.
fn copy_attributes(from: &File, to: &File) {
    let mut names = vec![0u8; 64 << 10];
    let Ok(length) = rustix::fs::flistxattr(from, &mut names[..]) else { return };
    let mut value = vec![0u8; 64 << 10];
    for name in names[..length].split(|&b| b == 0).filter(|name| !name.is_empty()) {
        if let Ok(size) = rustix::fs::fgetxattr(from, name, &mut value[..]) {
            let _ =
                rustix::fs::fsetxattr(to, name, &value[..size], rustix::fs::XattrFlags::empty());
        }
    }
}

/// Whether the first `length` bytes of both are the same.
fn same_start(a: &mut File, b: &mut File, length: u64) -> io::Result<bool> {
    let (mut one, mut two) = (vec![0u8; CHUNK / 4], vec![0u8; CHUNK / 4]);
    let mut left = length;
    while left > 0 {
        let take = left.min(one.len() as u64) as usize;
        a.read_exact(&mut one[..take])?;
        b.read_exact(&mut two[..take])?;
        if one[..take] != two[..take] {
            return Ok(false);
        }
        left -= take as u64;
    }
    Ok(true)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(parent_of(path))?.sync_all()
}

pub(super) fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| super::job::kind_of(&meta) == Kind::Folder)
}

#[cfg(test)]
mod tests {
    use super::super::{Control, Dirs, History, run};
    use super::*;

    #[test]
    fn a_path_with_no_name_of_its_own_is_never_taken() {
        for bad in ["/", "relative", "/a/..", "/a/../b", ""] {
            assert_eq!(plain_name(Path::new(bad)), None, "{bad}");
        }
        assert_eq!(plain_name(Path::new("/a/b/")), Some(OsStr::new("b")));
    }

    /// The way to another drive, walked on one.
    #[test]
    fn what_is_carried_arrives_whole_and_can_be_carried_back() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-carry");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("d/sub")).unwrap();
        fs::write(root.join("d/sub/f"), "1").unwrap();
        symlink("nowhere", root.join("d/link")).unwrap();
        let dirs = Dirs { data: root.join("data"), mounts: Vec::new() };
        let control = Control::default();
        let mut notify = |_| {};
        let mut job = Job::new(&dirs, &control, &mut notify);
        assert!(job.carry(&root.join("d"), &root.join("e")).unwrap());
        assert!(!root.join("d").exists());
        assert_eq!(fs::read(root.join("e/sub/f")).unwrap(), b"1");
        assert_eq!(job.record.steps().len(), 1);
        let mut history = History::default();
        history.add(job.record);
        run(history.undo().unwrap(), &dirs, &control, |_| {});
        assert_eq!(fs::read(root.join("d/sub/f")).unwrap(), b"1");
        assert!(!root.join("e").exists());
    }
}
