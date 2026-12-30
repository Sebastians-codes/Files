//! Renaming, making new things, permissions and owners.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, lchown, symlink};
use std::path::{Path, PathBuf};

use super::copy::{names_in, plain_name, rename_new};
use super::job::Job;
use super::{New, Step};

/// How many names become others: "rename many".
#[derive(Clone, Debug, Default)]
pub struct Rule {
    /// Replaced by `replace` wherever it is in the name before the extension.
    pub find: String,
    pub replace: String,
    /// `{name}`, `{ext}` (with its dot), `{n}` and `{n:3}` (padded). Empty: the name as it is.
    pub template: String,
    /// The number of the first.
    pub start: u64,
    pub case: Case,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Case {
    #[default]
    Kept,
    Lower,
    Upper,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Renaming {
    pub from: PathBuf,
    pub to: OsString,
    pub problem: Option<Problem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No file can be called this.
    Name,
    /// Another of these gets the same name.
    Twice,
    /// Something else has it.
    Taken,
}

/// What [`super::Op::Rename`] would do, for showing before it is done. Reads the disk.
pub fn plan_rename(paths: &[PathBuf], rule: &Rule) -> Vec<Renaming> {
    let mut plan: Vec<Renaming> = paths
        .iter()
        .zip(rule.start..)
        .map(|(path, number)| Renaming {
            from: path.clone(),
            to: apply(path, rule, number),
            problem: None,
        })
        .collect();
    let mut wanted = HashMap::new();
    for item in &plan {
        *wanted.entry(item.from.with_file_name(&item.to)).or_insert(0u32) += 1;
    }
    let leaving: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
    for item in &mut plan {
        let to = item.from.with_file_name(&item.to);
        item.problem = if !is_name(&item.to) {
            Some(Problem::Name)
        } else if wanted[&to] > 1 {
            Some(Problem::Twice)
        } else if !leaving.contains(to.as_path()) && fs::symlink_metadata(&to).is_ok() {
            Some(Problem::Taken)
        } else {
            None
        };
    }
    plan
}

fn apply(path: &Path, rule: &Rule, number: u64) -> OsString {
    let name = path.file_name().unwrap_or_default().as_bytes();
    let folder = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let dot = name.iter().rposition(|&b| b == b'.').filter(|&dot| dot > 0 && !folder);
    let (stem, extension) = name.split_at(dot.unwrap_or(name.len()));
    let stem = replaced(stem, rule.find.as_bytes(), rule.replace.as_bytes());

    let mut out = Vec::new();
    let mut template = match rule.template.as_str() {
        "" => "{name}{ext}",
        template => template,
    };
    while !template.is_empty() {
        let tag = template.strip_prefix('{').and_then(|rest| rest.split_once('}'));
        let filled = tag.is_some_and(|(tag, _)| match tag {
            "name" => {
                out.extend_from_slice(&stem);
                true
            }
            "ext" => {
                out.extend_from_slice(extension);
                true
            }
            "n" => {
                out.extend_from_slice(number.to_string().as_bytes());
                true
            }
            _ => tag.strip_prefix("n:").and_then(|w| w.parse::<usize>().ok()).is_some_and(|w| {
                out.extend_from_slice(format!("{number:0w$}", w = w.min(20)).as_bytes());
                true
            }),
        });
        match tag {
            Some((_, rest)) if filled => template = rest,
            _ => {
                let first = template.chars().next().map_or(1, char::len_utf8);
                out.extend_from_slice(&template.as_bytes()[..first]);
                template = &template[first..];
            }
        }
    }
    match (rule.case, std::str::from_utf8(&out)) {
        (Case::Kept, _) => {}
        (Case::Lower, Ok(text)) => out = text.to_lowercase().into_bytes(),
        (Case::Upper, Ok(text)) => out = text.to_uppercase().into_bytes(),
        (Case::Lower, Err(_)) => out.make_ascii_lowercase(),
        (Case::Upper, Err(_)) => out.make_ascii_uppercase(),
    }
    OsString::from_vec(out)
}

fn replaced(text: &[u8], find: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&first, tail)) = rest.split_first() {
        match rest.strip_prefix(find).filter(|_| !find.is_empty()) {
            Some(after) => {
                out.extend_from_slice(with);
                rest = after;
            }
            None => {
                out.push(first);
                rest = tail;
            }
        }
    }
    out
}

fn is_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    !matches!(bytes, b"" | b"." | b"..")
        && bytes.len() <= 255
        && !bytes.iter().any(|&b| b == b'/' || b == 0)
}

impl Job<'_> {
    pub(super) fn rename_all(&mut self, renames: &[(PathBuf, OsString)]) {
        self.record.label("rename", renames.len());
        let mut wanted = HashSet::new();
        let mut work = Vec::new();
        for (from, name) in renames {
            let to = from.with_file_name(name);
            if plain_name(from).is_none() || !is_name(name) {
                self.fail(from, "not a name a file can have");
            } else if !wanted.insert(to.clone()) {
                self.fail(from, "two of these would get the same name");
            } else if *from != to {
                work.push((from.clone(), to));
            }
        }
        self.progress.items_total += work.len() as u64;
        // a name one of these still has is freed by way of a passing one
        let leaving: HashSet<PathBuf> = work.iter().map(|(from, _)| from.clone()).collect();
        let mut waiting = Vec::new();
        for (number, (from, to)) in work.into_iter().enumerate() {
            if !self.control.go() {
                break;
            }
            let case_only = same_file(&from, &to);
            if leaving.contains(&to) || case_only {
                let passing = from.with_file_name(format!(".files-rename-{number}"));
                if self.move_item(&from, &passing) {
                    self.progress.items_done -= 1;
                    waiting.push((passing, to, from));
                }
            } else {
                self.move_item(&from, &to);
            }
        }
        // also when cancelled: nothing is left under a passing name
        for (passing, to, from) in waiting {
            if !self.move_item(&passing, &to)
                && fs::symlink_metadata(&passing).is_ok()
                && rename_new(&passing, &from).is_ok()
            {
                self.record.push(Step::Moved { from: passing, to: from });
            }
        }
    }

    pub(super) fn make(&mut self, path: &Path, what: &New) {
        self.record.label("new", 1);
        if plain_name(path).is_none() {
            return self.fail(path, "not a name a file can have");
        }
        if fs::symlink_metadata(path).is_ok() {
            return self.fail(path, "already exists");
        }
        let mut missing: Vec<&Path> = path
            .ancestors()
            .skip(1)
            .take_while(|folder| fs::symlink_metadata(folder).is_err())
            .collect();
        while let Some(folder) = missing.pop() {
            if self.attempt(folder, |job| job.make_one(folder, &New::Folder, None)).is_none() {
                return;
            }
        }
        self.attempt(path, |job| job.make_one(path, what, None));
    }

    pub(super) fn make_one(
        &mut self,
        path: &Path,
        what: &New,
        mode: Option<u32>,
    ) -> io::Result<()> {
        match what {
            New::File => drop(OpenOptions::new().write(true).create_new(true).open(path)?),
            New::Folder => fs::create_dir(path)?,
            New::Link(target) => symlink(target, path)?,
        }
        if let Some(mode) = mode.filter(|_| !matches!(what, New::Link(_))) {
            fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o7777))?;
        }
        let mode = fs::symlink_metadata(path)?.mode();
        self.record.push(Step::Made { path: path.to_owned(), what: what.clone(), mode });
        Ok(())
    }

    pub(super) fn set_mode(&mut self, paths: &[PathBuf], set: u32, clear: u32, recursive: bool) {
        self.record.label("permissions", paths.len());
        for path in paths {
            self.each(path, recursive, &mut |job, path, meta| {
                if meta.is_symlink() {
                    return Ok(());
                }
                let before = meta.mode() & 0o7777;
                let after = (before | set & 0o7777) & !clear;
                if before != after {
                    fs::set_permissions(path, fs::Permissions::from_mode(after))?;
                    job.record.push(Step::Mode { path: path.to_owned(), before, after });
                }
                Ok(())
            });
        }
    }

    pub(super) fn set_owner(
        &mut self,
        paths: &[PathBuf],
        user: Option<u32>,
        group: Option<u32>,
        recursive: bool,
    ) {
        self.record.label("owner", paths.len());
        for path in paths {
            self.each(path, recursive, &mut |job, path, meta| {
                let before = (meta.uid(), meta.gid());
                let after = (user.unwrap_or(before.0), group.unwrap_or(before.1));
                if before != after {
                    lchown(path, Some(after.0), Some(after.1))?;
                    job.record.push(Step::Owner { path: path.to_owned(), before, after });
                }
                Ok(())
            });
        }
    }

    /// `change` for `path`, and first for what is in it when `recursive`.
    fn each(
        &mut self,
        path: &Path,
        recursive: bool,
        change: &mut dyn FnMut(&mut Self, &Path, &fs::Metadata) -> io::Result<()>,
    ) {
        let Some(meta) = self.attempt(path, |_| fs::symlink_metadata(path)) else { return };
        if recursive && meta.is_dir() {
            // a folder closed to its owner has to be opened before it can be gone through
            let closed = meta.mode() & 0o500 != 0o500;
            if closed {
                self.attempt(path, |job| change(job, path, &meta));
            }
            for name in self.attempt(path, |_| names_in(path)).unwrap_or_default() {
                self.each(&path.join(name), recursive, change);
            }
            if closed {
                return;
            }
        }
        self.at(path);
        self.attempt(path, |job| change(job, path, &meta));
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}
