//! The small pictures of the grid: only of what is in view, the first there first. Those in the
//! cache are fetched on threads of their own, and never wait for one that has to be made.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use qxtui::Size;
use qxtui::core::{Cancel, Picture};

use super::lanes::{Lanes, Work};
use crate::preview::{Edge, Failed, Thumb, Thumbs, Types};

/// Past this many, those out of view are dropped, and fetched from the cache when back.
const KEPT: usize = 600;

/// A file as it was when its picture was asked for, and how large it is to be.
pub type Of = (PathBuf, i128, Edge);

impl Work for Of {
    type Thing = (PathBuf, Edge);

    fn thing(&self) -> Self::Thing {
        (self.0.clone(), self.2)
    }
}

struct Held {
    time: i128,
    edge: Edge,
    /// `None`: there is no picture of it.
    made: Option<(Picture, Size)>,
}

#[derive(Default)]
pub struct Pictures {
    held: HashMap<PathBuf, Held>,
    lanes: Arc<Lanes<Of>>,
}

impl Pictures {
    /// Starts the threads that fetch and make pictures; `done` is told each, on one of them.
    pub fn start(
        &self,
        thumbs: &Thumbs,
        types: &Types,
        done: impl Fn(Of, Option<Thumb>) + Clone + Send + 'static,
    ) {
        let cache = thumbs.clone();
        let quick = move |of: &Of| cache.cached(&of.0, of.2).map(Some);
        let (thumbs, types) = (thumbs.clone(), Arc::clone(types));
        let at_once = thumbs.at_once();
        let slow = move |of: &Of, cancel: &Cancel| {
            let made = thumbs.get(&of.0, &types(&of.0), of.2, cancel);
            (!matches!(made, Err(Failed::Cancelled))).then(|| made.ok())
        };
        self.lanes.start(at_once, quick, slow, done);
    }

    /// The picture of `path`; while a new one is made, the one there was.
    pub fn of(&self, path: &Path) -> Option<&(Picture, Size)> {
        self.held.get(path)?.made.as_ref()
    }

    /// Asks for those of `files` that there are none of, the first of them first. What was asked
    /// for before and is not among them is given up, also when it is being made.
    pub fn want(&mut self, files: Vec<(PathBuf, i128)>, edge: Edge) {
        if self.held.len() > KEPT {
            // never those in view: they can be more than is kept, and would be asked for again
            // at every frame
            let shown: HashSet<&Path> = files.iter().map(|(path, _)| path.as_path()).collect();
            self.held.retain(|path, _| shown.contains(path.as_path()));
        }
        let missing = |(path, time): &(PathBuf, i128)| {
            self.held.get(path).is_none_or(|held| held.time != *time || held.edge < edge)
        };
        let waiting = files.into_iter().filter(missing).map(|(path, time)| (path, time, edge));
        self.lanes.want(&waiting.collect::<Vec<Of>>());
    }

    pub fn made(&mut self, (path, time, edge): Of, made: Option<(Picture, Size)>) {
        self.held.insert(path, Held { time, edge, made });
    }

    /// Gives up what was asked for.
    pub fn rest(&self) {
        self.lanes.want(&[]);
    }

    /// Drops all, too.
    pub fn forget(&mut self) {
        self.rest();
        self.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(range: std::ops::Range<usize>) -> Vec<(PathBuf, i128)> {
        range.map(|n| (PathBuf::from(n.to_string()), 0)).collect()
    }

    #[test]
    fn a_view_of_more_than_is_kept_asks_for_each_once() {
        let mut pictures = Pictures::default();
        let edge = Edge::filling(100);
        pictures.want(files(0..KEPT + 100), edge);
        assert_eq!(pictures.lanes.all().len(), KEPT + 100);
        for of in pictures.lanes.all() {
            pictures.made(of, None);
        }
        for _ in 0..3 {
            pictures.want(files(0..KEPT + 100), edge);
            assert_eq!((pictures.held.len(), pictures.lanes.all().len()), (KEPT + 100, 0));
        }
        // scrolled on: what is still in view stays, the rest goes
        pictures.want(files(KEPT..KEPT + 150), edge);
        assert_eq!((pictures.held.len(), pictures.lanes.all().len()), (100, 50));
    }

    #[test]
    fn a_changed_file_and_a_larger_picture_are_asked_for_a_smaller_one_is_not() {
        let mut pictures = Pictures::default();
        let (small, large) = (Edge::filling(100), Edge::filling(400));
        assert!(small < large);
        let asked = |pictures: &mut Pictures, time, edge| {
            pictures.want(vec![(PathBuf::from("a"), time)], edge);
            pictures.lanes.all().len()
        };
        assert_eq!(asked(&mut pictures, 1, large), 1);
        pictures.made((PathBuf::from("a"), 1, large), None);
        assert_eq!(asked(&mut pictures, 1, small), 0);
        assert_eq!(asked(&mut pictures, 2, small), 1, "it changed");
        pictures.made((PathBuf::from("a"), 2, small), None);
        assert_eq!(asked(&mut pictures, 2, large), 1, "too small now");
        pictures.forget();
        assert!(pictures.lanes.all().is_empty());
    }
}
