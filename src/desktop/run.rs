//! Starting programs. Arguments go as they are, never through a shell.

use super::Dirs;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A program to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cmd {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

/// Starts `cmd` and lets it go: it gets no input, prints nowhere and, where `setsid`
/// is there, is in a session of its own, so it outlives our window.
pub fn detached(dirs: &Dirs, cmd: &Cmd) -> io::Result<()> {
    let program = dirs.which(&cmd.program).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not installed", cmd.program.display()),
        )
    })?;
    let setsid = dirs.which("setsid");
    let mut command = match &setsid {
        Some(setsid) => {
            let mut c = Command::new(setsid);
            c.arg("-f");
            // a terminal ends all that was started in it when its tab closes: a
            // scope of its own keeps the program
            if let Some(scope) = dirs.which("systemd-run") {
                c.arg(scope).args(["--user", "--scope", "--quiet", "--collect", "--"]);
            }
            c.arg(&program);
            c
        }
        None => Command::new(&program),
    };
    command.args(&cmd.args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(cwd) = &cmd.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn()?;
    // waited for on a thread of its own, so none is left a zombie
    std::thread::spawn(move || child.wait());
    Ok(())
}
