//! The folders the user has marked: GTK's list, so the other file managers and file
//! choosers show the same.

use super::{Dirs, read_or_empty, replace, uri};
use std::io;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    /// Usually `file://`, but a network place keeps its own kind.
    pub uri: String,
    /// The name the user gave it; else show the folder's.
    pub label: Option<String>,
}

impl Bookmark {
    pub fn path(&self) -> Option<PathBuf> {
        uri::to_path(&self.uri)
    }
}

fn file(dirs: &Dirs) -> PathBuf {
    dirs.config_home.join("gtk-3.0/bookmarks")
}

/// The list, in the user's order.
pub fn load(dirs: &Dirs) -> io::Result<Vec<Bookmark>> {
    let bytes = read_or_empty(&file(dirs))?;
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let (uri, label) = match line.split_once(' ') {
                Some((u, l)) => (u, Some(l.to_string())),
                None => (line, None),
            };
            Bookmark { uri: uri.into(), label: label.filter(|l| !l.is_empty()) }
        })
        .collect())
}

/// Reads the list anew, lets `change` have it and writes it, so what another program
/// added meanwhile stays. Gives the list as written.
pub fn edit(dirs: &Dirs, change: impl FnOnce(&mut Vec<Bookmark>)) -> io::Result<Vec<Bookmark>> {
    let mut list = load(dirs)?;
    change(&mut list);
    let mut text = String::new();
    for b in &list {
        text.push_str(&b.uri);
        if let Some(label) = &b.label {
            text.push(' ');
            text.push_str(&label.replace(['\n', '\r'], " "));
        }
        text.push('\n');
    }
    replace(&file(dirs), text.as_bytes())?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::test::Folder;

    #[test]
    fn marks_are_kept_as_they_were() {
        let f = Folder::new();
        let dirs = f.dirs();
        assert_eq!(load(&dirs).unwrap(), []);
        f.write("config/gtk-3.0/bookmarks", "sftp://h/x My host\nfile:///a%20b\n");
        let list = edit(&dirs, |l| {
            l.push(Bookmark { uri: "file:///c".into(), label: Some("two\nlines".into()) })
        })
        .unwrap();
        assert_eq!(list[1].path().unwrap(), PathBuf::from("/a b"));
        assert_eq!(
            std::fs::read_to_string(dirs.config_home.join("gtk-3.0/bookmarks")).unwrap(),
            "sftp://h/x My host\nfile:///a%20b\nfile:///c two lines\n"
        );
    }
}
