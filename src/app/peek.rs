//! What peeks out of a folder: its newest pictures and videos, looked for on threads of their
//! own, only for the folders in view, and forgotten when those are scrolled away.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use qxtui::Size;
use qxtui::core::{Cancel, Picture};

use super::folder_art::{Image, Tones};
use crate::desktop::places::PlaceKind;
use crate::preview::{Edge, Thumbs, Types, media};
use crate::settings::FolderPictures;

const WORKERS: usize = 2;
/// Entries looked at in a folder; the newest among these are good enough.
const LOOKED: usize = 4000;
/// Pictures a folder shows.
const SHOWN: usize = 3;
/// Files tried for them, past which broken ones leave the folder with fewer.
const TRIED: usize = 8;

/// How the pictures inside are to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    pub size: Size,
    pub hidden: bool,
    /// Larger files are passed over; 0 for no limit.
    pub limit: u64,
    pub shown: FolderPictures,
}

/// A folder as it was when asked about.
#[derive(Clone, Debug)]
pub struct Of {
    pub path: PathBuf,
    time: i64,
    wish: Wish,
}

/// What a folder's own picture was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub known: Option<PlaceKind>,
    pub size: Size,
    pub tones: Tones,
    pub step: u8,
}

pub struct Held {
    time: i64,
    wish: Wish,
    pub photos: Arc<[Image]>,
    /// How far up they have come.
    pub rise: f32,
    pub made: Option<(Look, Picture)>,
}

#[derive(Default)]
struct Queue {
    wanted: Mutex<Vec<Of>>,
    more: Condvar,
}

#[derive(Default)]
pub struct Peeks {
    pub held: HashMap<PathBuf, Held>,
    queue: Arc<Queue>,
    /// The pictures of folders with nothing to show, which all look the same.
    pub plain: HashMap<Look, Picture>,
}

impl Peeks {
    /// Starts the threads that look; `done` is told each, on one of them.
    pub fn start(
        &self,
        cache: &Path,
        types: &Types,
        done: impl Fn(Of, Vec<Image>) + Clone + Send + 'static,
    ) {
        let thumbs = Thumbs::new(cache);
        for _ in 0..WORKERS {
            let (queue, thumbs) = (Arc::clone(&self.queue), thumbs.clone());
            let (types, done) = (Arc::clone(types), done.clone());
            // they sleep until the program ends
            std::thread::spawn(move || {
                loop {
                    let of = queue.next();
                    let photos = look(&of, &thumbs, &types);
                    done(of, photos);
                }
            });
        }
    }

    /// Asks about those of `folders`, each with its time of change, that are new or changed, the
    /// first of them first. All but these and `near` are forgotten.
    pub fn want(&mut self, folders: Vec<(PathBuf, i64)>, near: &HashSet<PathBuf>, wish: Wish) {
        self.held.retain(|path, _| near.contains(path));
        let mut missing = Vec::new();
        for (path, time) in folders {
            match self.held.get_mut(&path) {
                Some(held) if held.time == time && held.wish == wish => continue,
                // what it shows stays until the new has been found
                Some(held) => (held.time, held.wish) = (time, wish),
                None => {
                    let held = Held { time, wish, photos: [].into(), rise: 1.0, made: None };
                    self.held.insert(path.clone(), held);
                }
            }
            missing.push(Of { path, time, wish });
        }
        let mut wanted = self.queue.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.retain(|of| near.contains(&of.path));
        if !missing.is_empty() {
            missing.reverse();
            wanted.append(&mut missing);
            self.queue.more.notify_all();
        }
    }

    /// Takes in what was found, and says whether the folder had nothing to show before.
    pub fn made(&mut self, of: &Of, photos: Vec<Image>) -> bool {
        let Some(held) = self.held.get_mut(&of.path) else { return false };
        if held.time != of.time || held.wish != of.wish {
            return false;
        }
        let first = held.photos.is_empty() && !photos.is_empty();
        held.photos = photos.into();
        held.made = None;
        first
    }

    pub fn forget(&mut self) {
        self.queue.wanted.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.held.clear();
    }
}

impl Queue {
    fn next(&self) -> Of {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(of) = wanted.pop() {
                return of;
            }
            wanted = self.more.wait(wanted).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// What the folder shows. No access, or a picture that can't be read, is nothing to show.
fn look(of: &Of, thumbs: &Thumbs, types: &Types) -> Vec<Image> {
    let Wish { size, hidden, limit, shown } = of.wish;
    let far = || {
        let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        remote(&mounts, &of.path)
    };
    if shown == FolderPictures::Never || shown == FolderPictures::Local && far() {
        return Vec::new();
    }
    let cancel = Cancel::default();
    let mut photos = Vec::new();
    for (file, mime) in newest(&of.path, hidden, limit, types).unwrap_or_default() {
        if photos.len() == SHOWN {
            break;
        }
        let edge = Edge::filling(size.w.max(size.h));
        let Ok(thumb) = thumbs.get(&file, &mime, edge, &cancel) else { continue };
        let Ok(rgba) = media::cover(thumb.png, size, &cancel) else { continue };
        photos.push(Image { w: size.w as usize, h: size.h as usize, rgba });
    }
    photos
}

/// The pictures and videos directly in `folder`, the lately changed first, with their types.
/// Links are passed over: what they lead to is not the folder's own.
fn newest(
    folder: &Path,
    hidden: bool,
    limit: u64,
    types: &Types,
) -> io::Result<Vec<(PathBuf, String)>> {
    let unlisted = if hidden { Vec::new() } else { listed_hidden(folder) };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)?.take(LOOKED) {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if !hidden && (name.as_bytes().starts_with(b".") || unlisted.contains(&name)) {
            continue;
        }
        let path = entry.path();
        let mime = types(&path);
        if !mime.starts_with("image/") && !mime.starts_with("video/") {
            continue;
        }
        let Ok(about) = entry.metadata() else { continue };
        if about.is_file() && (limit == 0 || about.len() <= limit) {
            found.push(((about.mtime(), about.mtime_nsec()), path, mime));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Ok(found.into_iter().take(TRIED).map(|(_, path, mime)| (path, mime)).collect())
}

/// The names the folder's `.hidden` file lists.
fn listed_hidden(folder: &Path) -> Vec<OsString> {
    let path = folder.join(".hidden");
    let small = path.metadata().is_ok_and(|about| about.is_file() && about.len() < 1 << 16);
    let text = if small { std::fs::read(path).unwrap_or_default() } else { Vec::new() };
    let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    lines.map(|line| OsString::from_vec(line.to_vec())).collect()
}

/// Whether `path` lies on a network or a phone, by the mount that holds it.
fn remote(mountinfo: &[u8], path: &Path) -> bool {
    let mut held: Option<(usize, bool)> = None;
    for line in mountinfo.split(|&b| b == b'\n') {
        let mut parts = line.split(|&b| b == b' ');
        let Some(at) = parts.nth(4) else { continue };
        let Some(kind) = parts.skip_while(|&part| part != b"-").nth(1) else { continue };
        let at = PathBuf::from(OsString::from_vec(unescaped(at)));
        let length = at.as_os_str().len();
        // of two on the same place the later lies on top
        if path.starts_with(&at) && held.is_none_or(|(most, _)| length >= most) {
            held = Some((length, far_kind(kind)));
        }
    }
    held.is_some_and(|(_, far)| far)
}

fn far_kind(kind: &[u8]) -> bool {
    const FAR: &[&str] = &[
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "smbfs",
        "davfs",
        "ceph",
        "glusterfs",
        "afs",
        "9p",
        "fuse.sshfs",
        "fuse.gvfsd-fuse",
        "fuse.rclone",
        "fuse.davfs2",
        "fuse.curlftpfs",
        "fuse.jmtpfs",
        "fuse.simple-mtpfs",
        "fuse.aft-mtp-mount",
        "fuse.ifuse",
        "fuse.kio-fuse",
    ];
    FAR.iter().any(|far| far.as_bytes() == kind)
}

/// A mount point as the table writes it, with a blank and its like as three octal digits.
fn unescaped(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&first, after)) = rest.split_first() {
        let code = (first == b'\\')
            .then(|| after.get(..3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match code {
            Some(byte) => {
                out.push(byte);
                rest = &after[3..];
            }
            None => {
                out.push(first);
                rest = after;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::test::Folder;
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};

    fn types() -> Types {
        Arc::new(|path: &Path| {
            match path.extension().and_then(|e| e.to_str()) {
                Some("jpg") => "image/jpeg",
                Some("mp4") => "video/mp4",
                _ => "text/plain",
            }
            .to_owned()
        })
    }

    fn file(folder: &Folder, name: &str, age: u64) {
        let path = folder.0.join(name);
        std::fs::write(&path, b"x").unwrap();
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age);
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_times(FileTimes::new().set_modified(then)).unwrap();
    }

    fn names(folder: &Path, hidden: bool, limit: u64) -> Vec<String> {
        let found = newest(folder, hidden, limit, &types()).unwrap();
        found
            .into_iter()
            .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_newest_pictures_and_videos_directly_inside() {
        let f = Folder::new();
        for (name, age) in
            [("old.jpg", 50), ("new.jpg", 1), ("film.mp4", 2), ("note.txt", 0), (".dot.jpg", 0)]
        {
            file(&f, name, age);
        }
        file(&f, "listed.jpg", 3);
        std::fs::write(f.0.join(".hidden"), "listed.jpg\n").unwrap();
        std::fs::create_dir(f.0.join("folder.jpg")).unwrap();
        std::os::unix::fs::symlink(f.0.join("new.jpg"), f.0.join("link.jpg")).unwrap();
        assert_eq!(names(&f.0, false, 0), ["new.jpg", "film.mp4", "old.jpg"]);
        let all = [".dot.jpg", "new.jpg", "film.mp4", "listed.jpg", "old.jpg"];
        assert_eq!(names(&f.0, true, 0), all);
        std::fs::write(f.0.join("large.jpg"), vec![0; 100]).unwrap();
        assert!(!names(&f.0, false, 50).contains(&"large.jpg".to_owned()));
        for n in 0..TRIED + 3 {
            file(&f, &format!("more{n}.jpg"), 100);
        }
        assert_eq!(names(&f.0, false, 1).len(), TRIED);
        assert!(newest(&f.0.join("gone"), false, 0, &types()).is_err());
    }

    #[test]
    fn what_lies_on_a_network_or_a_phone() {
        let mounts = b"22 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
            30 22 0:40 / /run/user/1000/gvfs rw shared:1 - fuse.gvfsd-fuse gvfsd-fuse rw\n\
            31 22 0:41 / /mnt/nas\\040box rw - nfs4 nas:/a rw\n\
            32 31 8:2 / /mnt/nas\\040box/usb rw - vfat /dev/sdb1 rw\n\
            33 22 0:42 / /mnt/n rw - fuse.sshfs me@n: rw\n";
        let far = |path: &str| remote(mounts, Path::new(path));
        assert!(far("/run/user/1000/gvfs/mtp:host=phone/DCIM"));
        assert!(far("/mnt/nas box/films"));
        assert!(far("/mnt/n"));
        assert!(!far("/mnt/nas box/usb/a"));
        assert!(!far("/mnt/nas"));
        assert!(!far("/home/me/Pictures"));
    }

    #[test]
    fn only_folders_near_the_view_are_held_and_a_changed_one_is_asked_again() {
        let mut peeks = Peeks::default();
        let wish =
            Wish { size: Size::new(40, 30), hidden: false, limit: 0, shown: FolderPictures::Local };
        let path = |name: &str| PathBuf::from(name);
        let near = |names: &[&str]| names.iter().map(|n| path(n)).collect::<HashSet<_>>();
        let queued = |peeks: &Peeks| -> Vec<PathBuf> {
            peeks.queue.wanted.lock().unwrap().iter().map(|of| of.path.clone()).collect()
        };
        peeks.want(vec![(path("a"), 1), (path("b"), 1)], &near(&["a", "b"]), wish);
        // the first is taken first
        assert_eq!(queued(&peeks), [path("b"), path("a")]);
        let first = peeks.queue.next();
        assert_eq!(first.path, path("a"));
        let image = || vec![Image::new(1, 1)];
        assert!(peeks.made(&first, image()));
        peeks.want(vec![(path("a"), 1)], &near(&["a"]), wish);
        assert_eq!((queued(&peeks), peeks.held.len()), (Vec::new(), 1));
        // changed: asked again, and what it showed stays meanwhile
        peeks.want(vec![(path("a"), 2)], &near(&["a"]), wish);
        assert_eq!((queued(&peeks), peeks.held[&path("a")].photos.len()), (vec![path("a")], 1));
        assert!(!peeks.made(&first, Vec::new()), "an old answer");
        assert_eq!(peeks.held[&path("a")].photos.len(), 1);
        peeks.want(Vec::new(), &near(&[]), wish);
        assert_eq!((queued(&peeks), peeks.held.len()), (Vec::new(), 0));
        assert!(!peeks.made(&first, image()), "forgotten");
    }
}
