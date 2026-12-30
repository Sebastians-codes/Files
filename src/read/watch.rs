//! Changes in the folders that are open, from inotify. One instance serves the whole program: a
//! user has only 128 of them.

use std::collections::HashMap;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};

use super::stat::lock;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Change {
    /// Something of this name came, went or is another now.
    Touched(Vec<u8>),
    /// The two halves of a rename bear the same number.
    MovedFrom(u32, Vec<u8>),
    MovedTo(u32, Vec<u8>),
    /// The folder isn't at its place any more.
    Gone,
    /// More changed than could be told.
    Lost,
}

type Call = Arc<dyn Fn(Change) + Send + Sync>;

struct Watcher {
    fd: OwnedFd,
    calls: Mutex<Calls>,
}

#[derive(Default)]
struct Calls {
    by_watch: HashMap<i32, Vec<(u64, Call)>>,
    /// How many watches were ended.
    ended: u64,
    number: u64,
}

/// Ends the calls when dropped.
pub(crate) struct Watch {
    watcher: &'static Watcher,
    wd: i32,
    number: u64,
}

fn watcher() -> io::Result<&'static Watcher> {
    static WATCHER: OnceLock<Option<Watcher>> = OnceLock::new();
    let mut new = false;
    let watcher = WATCHER.get_or_init(|| {
        new = true;
        let fd = inotify::init(CreateFlags::CLOEXEC).ok()?;
        Some(Watcher { fd, calls: Mutex::default() })
    });
    let watcher = watcher.as_ref().ok_or_else(|| io::Error::other("no more inotify instances"))?;
    if new {
        thread::spawn(|| watcher.listen());
    }
    Ok(watcher)
}

/// `call` hears of every change among the names in `folder` from when this returns, on another
/// thread.
pub(crate) fn watch(
    folder: &Path,
    call: impl Fn(Change) + Send + Sync + 'static,
) -> io::Result<Watch> {
    let watcher = watcher()?;
    let what = WatchFlags::CREATE
        | WatchFlags::DELETE
        | WatchFlags::MOVED_FROM
        | WatchFlags::MOVED_TO
        | WatchFlags::MODIFY
        | WatchFlags::ATTRIB
        | WatchFlags::DELETE_SELF
        | WatchFlags::MOVE_SELF
        | WatchFlags::EXCL_UNLINK
        | WatchFlags::ONLYDIR;
    loop {
        let ended = lock(&watcher.calls).ended;
        // Without the lock: on a dead network drive this never comes back, and everybody needs
        // the lock. What happens before the call is known is told to nobody.
        let wd = inotify::add_watch(&watcher.fd, folder, what)?;
        let mut calls = lock(&watcher.calls);
        // the same folder has the same watch, which may just have been ended for another pane
        if calls.ended != ended {
            continue;
        }
        calls.number += 1;
        let number = calls.number;
        calls.by_watch.entry(wd).or_default().push((number, Arc::new(call)));
        return Ok(Watch { watcher, wd, number });
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut calls = lock(&self.watcher.calls);
        let Some(of) = calls.by_watch.get_mut(&self.wd) else { return };
        of.retain(|&(number, _)| number != self.number);
        if of.is_empty() {
            calls.by_watch.remove(&self.wd);
            calls.ended += 1;
            // fails when the folder went first, which ends the watch as well
            let _ = inotify::remove_watch(&self.watcher.fd, self.wd);
        }
    }
}

impl Watcher {
    fn listen(&self) {
        let mut buffer = [MaybeUninit::uninit(); 16 << 10];
        let mut reader = inotify::Reader::new(&self.fd, &mut buffer);
        loop {
            let event = match reader.next() {
                Ok(event) => event,
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return,
            };
            let (what, wd) = (event.events(), event.wd());
            if what.contains(ReadFlags::QUEUE_OVERFLOW) {
                let all: Vec<Call> = {
                    let calls = lock(&self.calls);
                    calls.by_watch.values().flatten().map(|(_, call)| call.clone()).collect()
                };
                all.iter().for_each(|call| call(Change::Lost));
                continue;
            }
            let ended = ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::UNMOUNT;
            let change = match event.file_name().map(|name| name.to_bytes().to_vec()) {
                _ if what.intersects(ended) => Change::Gone,
                Some(name) if what.contains(ReadFlags::MOVED_FROM) => {
                    Change::MovedFrom(event.cookie(), name)
                }
                Some(name) if what.contains(ReadFlags::MOVED_TO) => {
                    Change::MovedTo(event.cookie(), name)
                }
                Some(name) => Change::Touched(name),
                // the folder's own times and mode, or the end of the watch
                None => continue,
            };
            let calls: Vec<Call> = {
                let calls = lock(&self.calls);
                calls
                    .by_watch
                    .get(&wd)
                    .into_iter()
                    .flatten()
                    .map(|(_, call)| call.clone())
                    .collect()
            };
            calls.iter().for_each(|call| call(change.clone()));
        }
    }
}
