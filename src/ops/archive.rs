//! Archives, read and written by `bsdtar`.
//!
//! What comes out is unpacked into a folder of its own first and moved from there like anything
//! else, so an archive overwrites nothing without a question.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Permissions};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Kind;
use super::copy::{names_in, parent_of, plain_name};
use super::job::Job;

/// One thing in an archive.
#[derive(Debug, PartialEq, Eq)]
pub struct Member {
    /// Its path in the archive.
    pub path: PathBuf,
    pub kind: Kind,
    pub len: u64,
    /// As `bsdtar` writes it: "Dec 30 12:34" or "Dec 30  2025".
    pub modified: String,
}

fn bsdtar() -> Command {
    let mut command = Command::new("bsdtar");
    // names as they are and months in English; nothing to ask a question on
    command.env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    command
}

fn missing(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::other("bsdtar is not installed")
    } else {
        error
    }
}

/// What the last line of a failed run said.
fn said(errors: &[u8]) -> io::Error {
    let text = String::from_utf8_lossy(errors);
    let line = text.lines().rfind(|line| !line.starts_with("bsdtar: Error exit"));
    io::Error::other(line.unwrap_or("bsdtar failed").to_owned())
}

/// What `archive` holds. Reads it through: not for the main thread.
pub fn list_archive(archive: &Path) -> io::Result<Vec<Member>> {
    // an encrypted one would ask for its passphrase on the terminal
    let output =
        // owners by number: a name with a space in it would shift every field after it
        bsdtar()
            .args(["--passphrase", "-", "--numeric-owner", "-tvf"])
            .arg(archive)
            .output()
            .map_err(missing)?;
    if !output.status.success() {
        return Err(said(&output.stderr));
    }
    let lines = output.stdout.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    let unread = || io::Error::other("bsdtar listed something that can't be read");
    lines.map(|line| member(line).ok_or_else(unread)).collect()
}

/// `-rw-r--r--  0 user group     12 Dec 30 12:34 a name -> its target`
fn member(line: &[u8]) -> Option<Member> {
    let mut rest = line;
    let mut fields: [&[u8]; 8] = [b""; 8];
    for field in &mut fields {
        rest = rest.trim_ascii_start();
        let end = rest.iter().position(|&b| b == b' ')?;
        (*field, rest) = rest.split_at(end);
    }
    let kind = match fields[0].first()? {
        b'd' => Kind::Folder,
        b'-' | b'h' => Kind::File,
        b'l' => Kind::Link,
        _ => Kind::Other,
    };
    let mut name = rest.get(1..)?;
    // "a -> where it points", and of a second name for a file "b link to a"
    let tail: Option<&[u8]> = match fields[0].first()? {
        b'l' => Some(b" -> "),
        b'h' => Some(b" link to "),
        _ => None,
    };
    if let Some(tail) = tail
        && let Some(at) = name.windows(tail.len()).position(|w| w == tail)
    {
        name = &name[..at];
    }
    // a device has "1,3" where the size is
    let len = match fields[0].first()? {
        b'b' | b'c' => 0,
        _ => std::str::from_utf8(fields[4]).ok()?.parse().ok()?,
    };
    Some(Member {
        path: PathBuf::from(OsString::from_vec(unescape(name))),
        kind,
        len,
        modified: String::from_utf8_lossy(&[fields[5], fields[6], fields[7]].join(&b' '))
            .into_owned(),
    })
}

/// The endings `bsdtar` can write: anything else it would quietly make a plain tar.
const ENDINGS: [&str; 12] = [
    ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".zip",
    ".7z", ".cpio",
];

/// `bsdtar` writes what can't be shown as `\n` or `\ooo`.
fn unescape(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut rest = name;
    while let Some((&first, mut tail)) = rest.split_first() {
        if first == b'\\' {
            let octal = tail.get(..3).filter(|d| d.iter().all(|b| (b'0'..=b'7').contains(b)));
            if let Some(d) = octal {
                out.push((d[0] - b'0') << 6 | (d[1] - b'0') << 3 | (d[2] - b'0'));
                rest = &tail[3..];
                continue;
            }
            let plain = tail.first().and_then(|b| match b {
                b'n' => Some(b'\n'),
                b't' => Some(b'\t'),
                b'r' => Some(b'\r'),
                b'\\' => Some(b'\\'),
                _ => None,
            });
            if let Some(byte) = plain {
                out.push(byte);
                tail = &tail[1..];
                rest = tail;
                continue;
            }
        }
        out.push(first);
        rest = tail;
    }
    out
}

/// A member's name as a pattern that means only itself.
fn literal(name: &Path) -> OsString {
    let mut out = Vec::new();
    let bytes = name.as_os_str().as_bytes();
    for (at, &byte) in bytes.iter().enumerate() {
        // "^" first and "$" last tie a pattern to the ends of the name
        let anchor = (byte == b'^' && at == 0) || (byte == b'$' && at + 1 == bytes.len());
        if anchor || b"*?[\\".contains(&byte) {
            out.push(b'\\');
        }
        out.push(byte);
    }
    OsString::from_vec(out)
}

/// A name `bsdtar` would take for an option or an archive to include.
fn operand(name: &OsStr) -> OsString {
    if matches!(name.as_bytes().first(), Some(b'-' | b'@')) {
        Path::new(".").join(name).into_os_string()
    } else {
        name.to_owned()
    }
}

/// A name nothing has beside `target`, ending as it does: `bsdtar` picks the format by that.
fn passing(folder: &Path, suffix: &OsStr) -> PathBuf {
    let mut number = 0u32;
    loop {
        let mut name = OsString::from(format!(".files-part-{}-{number}-", std::process::id()));
        name.push(suffix);
        let path = folder.join(name);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
        number += 1;
    }
}

impl Job<'_> {
    /// Runs `command` to its end, or until the job is cancelled.
    fn helper(&mut self, mut command: Command) -> io::Result<()> {
        let mut child =
            command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(missing)?;
        let mut pipe = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut errors = Vec::new();
            if let Some(pipe) = &mut pipe {
                let _ = pipe.read_to_end(&mut errors);
            }
            errors
        });
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if self.control.is_cancelled() {
                child.kill()?;
                child.wait()?;
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.tick();
            std::thread::sleep(Duration::from_millis(10));
        };
        let errors = reader.join().unwrap_or_default();
        if status.success() { Ok(()) } else { Err(said(&errors)) }
    }

    pub(super) fn extract(
        &mut self,
        archive: &Path,
        into: &Path,
        only: &[PathBuf],
        passphrase: Option<&OsStr>,
    ) {
        self.record.label("extraction", 1);
        self.progress.items_total += 1;
        self.at(archive);
        let unpacked = passing(into, OsStr::new("unpacked"));
        let done = self.attempt(archive, |job| {
            fs::create_dir(&unpacked)?;
            let mut command = bsdtar();
            // never none, or it asks on the terminal
            command.arg("--passphrase").arg(passphrase.unwrap_or(OsStr::new("-")));
            command.arg("-xf").arg(archive).arg("-C").arg(&unpacked);
            // past "--" a member called "-P" is a name, not an option
            command.arg("--").args(only.iter().map(|name| literal(name)));
            let result = job.helper(command);
            if result.is_err() {
                discard(&unpacked);
            }
            result
        });
        if done.is_some() {
            let mark = self.record.len();
            self.attempt(&unpacked, |job| {
                let names = names_in(&unpacked)?;
                match &names[..] {
                    [] => {}
                    [name] => {
                        job.move_item(&unpacked.join(name), &into.join(name));
                    }
                    // several go into a folder named after the archive
                    _ => {
                        let target = into.join(bare_name(archive));
                        job.move_item(&unpacked, &target);
                    }
                }
                Ok(())
            });
            self.record.moved_become_created(mark, &unpacked);
            discard(&unpacked);
        }
        self.progress.items_done += 1;
    }

    pub(super) fn compress(&mut self, sources: &[PathBuf], archive: &Path) {
        self.record.label("archive", sources.len());
        self.progress.items_total += 1;
        self.at(archive);
        let Some(name) = plain_name(archive) else {
            return self.fail(archive, "not a name a file can have");
        };
        if let Some(bad) = sources.iter().find(|source| plain_name(source).is_none()) {
            return self.fail(bad, "this can't be put in an archive");
        }
        if !ENDINGS.iter().any(|ending| name.as_bytes().ends_with(ending.as_bytes())) {
            let message = format!("no archive can be made with this ending: {}", ENDINGS.join(" "));
            return self.fail(archive, message);
        }
        // each goes in under its own name, so two of the same would be one
        let mut names = HashSet::new();
        if let Some(twice) = sources.iter().find(|source| !names.insert(source.file_name())) {
            return self.fail(twice, "two of these have the same name");
        }
        let part = passing(parent_of(archive), name);
        let done = self.attempt(archive, |job| {
            let mut command = bsdtar();
            command.arg("-a").arg("-cf").arg(&part);
            for source in sources {
                command.arg("-C").arg(parent_of(source));
                command.arg(operand(source.file_name().unwrap_or_default()));
            }
            let result = job.helper(command);
            if result.is_err() {
                let _ = fs::remove_file(&part);
            }
            result
        });
        if done.is_some() {
            let mark = self.record.len();
            self.move_item(&part, archive);
            self.record.moved_become_created(mark, &part);
            let _ = fs::remove_file(&part);
        }
        self.progress.items_done += 1;
    }
}

/// Removes the folder an archive was unpacked into, whatever permissions came with it.
fn discard(folder: &Path) {
    fn open_up(folder: &Path) {
        let Ok(meta) = fs::symlink_metadata(folder) else { return };
        if meta.is_dir() {
            let _ = fs::set_permissions(folder, Permissions::from_mode(meta.mode() | 0o700));
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                open_up(&entry.path());
            }
        }
    }
    open_up(folder);
    let _ = fs::remove_dir_all(folder);
}

/// `photos.tar.gz` without all that says it is an archive.
fn bare_name(archive: &Path) -> OsString {
    let name = archive.file_stem().unwrap_or(OsStr::new("archive"));
    let path = Path::new(name);
    match path.extension() {
        Some(extension) if extension == "tar" => path.file_stem().unwrap_or(name).to_owned(),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_line_gives_the_name_as_it_is() {
        let line = b"lrwxr-xr-x  0 a b      0 Dec 30  2025 two  spaces\\n\\303\\266 -> to";
        let member = member(line).unwrap();
        assert_eq!(member.path.as_os_str().as_bytes(), "two  spaces\n\u{f6}".as_bytes());
        assert_eq!((member.kind, member.len), (Kind::Link, 0));
        assert_eq!(member.modified, "Dec 30 2025");
    }

    #[test]
    fn a_device_and_a_second_name_are_read_too() {
        let device = member(b"crw-rw-rw-  0 0 0   1,3 Dec 30 12:34 dev/null").unwrap();
        assert_eq!((device.path, device.len), (PathBuf::from("dev/null"), 0));
        let second = member(b"hrw-r--r--  0 0 0     0 Dec 30 12:34 b link to a").unwrap();
        assert_eq!((second.path, second.kind), (PathBuf::from("b"), Kind::File));
    }

    #[test]
    fn names_are_passed_on_as_names() {
        assert_eq!(literal(Path::new("a*[1]?")), OsString::from("a\\*\\[1]\\?"));
        assert_eq!(operand(OsStr::new("@x")), OsString::from("./@x"));
        assert_eq!(operand(OsStr::new("x@")), OsString::from("x@"));
    }
}
