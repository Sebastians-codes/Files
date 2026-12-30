//! The small pictures of the grid: asked for by what is in view, made on threads of their own,
//! the last asked for first.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use qxtui::Size;
use qxtui::core::{Cancel, Picture};

use crate::preview::{Edge, Thumb, Thumbs, Types};

const WORKERS: usize = 2;
/// Past this many, those out of view are dropped, and made again from the cache when back.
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
        if self.edge.replace(edge).is_some_and(|before| before != edge) {
            self.forget();
        } else if self.held.len() > KEPT {
            self.keep(&files);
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

    /// Drops all but those of `files`. Never those: a view can show more than is kept, and
    /// would ask for them again at every frame.
    fn keep(&mut self, files: &[(PathBuf, i128)]) {
        let shown: HashSet<&Path> = files.iter().map(|(path, _)| path.as_path()).collect();
        self.held.retain(|path, _| shown.contains(path.as_path()));
        let mut wanted = self.queue.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.retain(|(path, ..)| shown.contains(path.as_path()));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_of_more_than_is_kept_asks_for_each_once() {
        let mut pictures = Pictures::default();
        let edge = Edge::filling(100);
        let files = |range: std::ops::Range<usize>| -> Vec<(PathBuf, i128)> {
            range.map(|n| (PathBuf::from(n.to_string()), 0)).collect()
        };
        let queued = |pictures: &Pictures| pictures.queue.wanted.lock().unwrap().len();
        for _ in 0..3 {
            pictures.want(files(0..KEPT + 100), edge);
            assert_eq!((pictures.held.len(), queued(&pictures)), (KEPT + 100, KEPT + 100));
        }
        // scrolled on: what is still in view stays, the rest goes
        pictures.want(files(KEPT..KEPT + 150), edge);
        assert_eq!((pictures.held.len(), queued(&pictures)), (150, 150));
    }
}
