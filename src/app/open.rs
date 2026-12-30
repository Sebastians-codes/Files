//! Opening a file with the program the desktop has for it.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use qxtui::core::Ui;

use super::{Files, Msg};
use crate::desktop::apps::{self, Apps, Target};
use crate::desktop::mime::MimeDb;
use crate::desktop::{self, recent, run};

fn start(dirs: &desktop::Dirs, path: PathBuf) -> Result<(), String> {
    let types = MimeDb::load(dirs);
    let programs = Apps::load(dirs);
    let mime = types.of(&path);
    let program = *programs
        .for_mime(&types, &mime)
        .first()
        .ok_or_else(|| format!("No program opens {mime}"))?;
    let path_kept = path.clone();
    let commands = apps::commands(dirs, program, &[Target::Path(path)])
        .ok_or_else(|| "No terminal found".to_owned())?;
    for command in &commands {
        run::detached(dirs, command).map_err(|e| e.to_string())?;
    }
    note(dirs, &types, &path_kept);
    Ok(())
}

/// Puts the file among the recent ones; that it opened matters more than that it is listed.
fn note(dirs: &desktop::Dirs, types: &MimeDb, path: &Path) {
    if path.is_file() {
        let now = SystemTime::now();
        let _ = recent::add(dirs, path, &types.of(path), "files", "files %u", now);
    }
}

/// Opens the files with one program, by its id.
pub fn with(dirs: &desktop::Dirs, id: &str, paths: Vec<PathBuf>) -> Result<(), String> {
    let programs = Apps::load(dirs);
    let program = programs.get(id).ok_or_else(|| format!("{id} is gone"))?;
    let kept = paths.clone();
    let targets: Vec<_> = paths.into_iter().map(Target::Path).collect();
    let commands =
        apps::commands(dirs, program, &targets).ok_or_else(|| "No terminal found".to_owned())?;
    for command in &commands {
        run::detached(dirs, command).map_err(|e| e.to_string())?;
    }
    let types = MimeDb::load(dirs);
    for path in &kept {
        note(dirs, &types, path);
    }
    Ok(())
}

impl Files {
    pub fn open_file(&mut self, ui: &mut Ui<Self>, path: PathBuf) {
        let (dirs, sender) = (self.env.desktop.clone(), ui.sender());
        // the programs' files are many: read off the frame thread
        std::thread::spawn(move || {
            if let Err(error) = start(&dirs, path) {
                sender.post(Msg::Say(error));
            }
        });
    }
}
