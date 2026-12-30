//! The small pictures of the grid: asked for by what is in view, made on threads of their own,
//! the last asked for first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use qxtui::Size;
use qxtui::core::{Cancel, Picture};

use crate::preview::{Edge, Thumb, Thumbs, Types};

const WORKERS: usize = 2;
/// Past this many the pictures are dropped, and made again from the cache when in view.
const KEPT: usize = 600;

/// A file as it was when its picture was asked for, and how large it was to be.
pub type Of = (PathBuf, i128, Edge);

pub enum State {
    Asked,
    /// `None`: there is no picture of it.
    Made(Option<(Picture, Size)>),
}

#[derive(Default)]
struct Queue {
    wanted: Mutex<Vec<Of>>,
    more: Condvar,
}

#[derive(Default)]
pub struct Pictures {
    held: HashMap<PathBuf, (i128, State)>,
    queue: Arc<Queue>,
    edge: Option<Edge>,
}

impl Pictures {
    /// Starts the threads that make pictures; `done` is told each, on one of them.
    pub fn start(
        &self,
        cache: &Path,
        types: &Types,
        done: impl Fn(Of, Option<Thumb>) + Clone + Send + 'static,
    ) {
        let thumbs = Thumbs::new(cache);
        for _ in 0..WORKERS {
            let (queue, thumbs) = (Arc::clone(&self.queue), thumbs.clone());
            let (types, done) = (Arc::clone(types), done.clone());
            // they sleep until the program ends
            std::thread::spawn(move || {
                loop {
                    let of = queue.next();
                    let mime = types(&of.0);
                    let made = thumbs.get(&of.0, &mime, of.2, &Cancel::default());
                    done(of, made.ok());
                }
            });
        }
    }

    pub fn of(&self, path: &Path) -> Option<&(Picture, Size)> {
        match self.held.get(path) {
            Some((_, State::Made(made))) => made.as_ref(),
            _ => None,
        }
    }

    /// Asks for those of `files` that there are none of, the first of them first.
    pub fn want(&mut self, files: Vec<(PathBuf, i128)>, edge: Edge) {
        if self.edge.replace(edge).is_some_and(|before| before != edge) || self.held.len() > KEPT {
            self.forget();
        }
        let new = |(path, time): &(PathBuf, i128)| {
            self.held.get(path).is_none_or(|(held, _)| held != time)
        };
        let missing: Vec<(PathBuf, i128)> = files.into_iter().filter(new).collect();
        if missing.is_empty() {
            return;
        }
        for (path, time) in &missing {
            self.held.insert(path.clone(), (*time, State::Asked));
        }
        let mut wanted = self.queue.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.extend(missing.into_iter().rev().map(|(path, time)| (path, time, edge)));
        self.queue.more.notify_all();
    }

    pub fn made(&mut self, (path, time, edge): Of, picture: Option<(Picture, Size)>) {
        // one that was forgotten meanwhile is not wanted any more
        if let Some(held) = self.held.get_mut(&path)
            && held.0 == time
            && self.edge == Some(edge)
        {
            held.1 = State::Made(picture);
        }
    }

    /// Drops all, and what was not yet begun.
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
