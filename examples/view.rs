//! Shows the files it is given, one at a time: the preview on its own.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use files::preview::{Thumbs, view};

/// `file` stands in for the desktop's own table of types, and takes markdown for plain text.
fn mime(path: &Path) -> String {
    if path.extension().is_some_and(|end| end == "md") {
        return "text/markdown".to_owned();
    }
    let said = Command::new("file").args(["--brief", "--mime-type", "--"]).arg(path).output();
    said.map_or_else(|_| String::new(), |s| String::from_utf8_lossy(&s.stdout).trim().to_owned())
}

fn main() -> std::io::Result<()> {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let Some(cache) = arguments.next() else {
        eprintln!("view <folder for thumbnails> <file>…");
        return Ok(());
    };
    let paths = arguments.map(std::path::absolute).collect::<Result<_, _>>()?;
    view(paths, Arc::new(mime), Thumbs::new(&cache))
}
