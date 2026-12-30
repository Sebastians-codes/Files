//! Work for what is in view, done by threads in two steps: a quick one, which is mostly enough,
//! and a slow one. What needs only the first never waits for another's second.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use qxtui::core::Cancel;

/// Threads for the quick step: it reads a small file or two.
const QUICK: usize = 4;
/// How far the slow step stands back behind the window, which must go on moving.
const NICE: i32 = 10;

/// How far one has come.
enum Stage {
    New,
    /// A thread has its quick step, or its answer is on the way.
    Quick,
    /// That was not enough.
    Unmade,
    Slow(Cancel),
}

/// What is wanted and not there yet, the first wanted first.
pub struct Lanes<T> {
    wanted: Mutex<Vec<(T, Stage)>>,
    new: Condvar,
    unmade: Condvar,
}

impl<T> Default for Lanes<T> {
    fn default() -> Self {
        Self { wanted: Mutex::default(), new: Condvar::new(), unmade: Condvar::new() }
    }
}

impl<T: Clone + Eq + Hash + Send + 'static> Lanes<T> {
    /// Starts the threads, `slow_ones` of them for the slow step. `quick` says whether it was
    /// enough; `slow` is told when nobody wants it any more.
    pub fn start(
        self: &Arc<Self>,
        slow_ones: usize,
        quick: impl Fn(&T) -> bool + Clone + Send + 'static,
        slow: impl Fn(T, &Cancel) + Clone + Send + 'static,
    ) {
        // they sleep until the program ends
        for _ in 0..QUICK {
            let (lanes, quick) = (Arc::clone(self), quick.clone());
            std::thread::spawn(move || {
                loop {
                    let one = lanes.quick();
                    if !quick(&one) {
                        lanes.unmade(&one);
                    }
                }
            });
        }
        for _ in 0..slow_ones {
            let (lanes, slow) = (Arc::clone(self), slow.clone());
            std::thread::spawn(move || {
                // Linux takes this for the thread alone, and the programs it starts inherit it
                _ = rustix::process::setpriority_process(None, NICE);
                loop {
                    let (one, cancel) = lanes.slow();
                    slow(one, &cancel);
                }
            });
        }
    }

    fn wanted(&self) -> MutexGuard<'_, Vec<(T, Stage)>> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `now` is all that is wanted from here on. What is under way and among it goes on, the
    /// rest is given up. Something stays wanted until it is left out of `now`: whoever got it
    /// says so by that.
    pub fn want(&self, now: &[T]) {
        let mut wanted = self.wanted();
        if wanted.iter().map(|(one, _)| one).eq(now) {
            return;
        }
        let mut before: HashMap<T, Stage> = wanted.drain(..).collect();
        wanted.extend(now.iter().map(|one| {
            let stage = before.remove(one).unwrap_or(Stage::New);
            (one.clone(), stage)
        }));
        for stage in before.into_values() {
            if let Stage::Slow(cancel) = stage {
                cancel.cancel();
            }
        }
        self.new.notify_all();
    }

    /// The first nobody has begun with, once there is one.
    fn quick(&self) -> T {
        let take = |stage: &Stage| matches!(stage, Stage::New).then_some((Stage::Quick, ()));
        self.next(&self.new, take).0
    }

    /// The quick step was not enough for `one`.
    fn unmade(&self, one: &T) {
        // one that is not wanted any more is let be, and one that left the view and came back
        // may be a step ahead already
        if let Some((_, stage)) = self.wanted().iter_mut().find(|(other, _)| other == one)
            && !matches!(stage, Stage::Slow(_))
        {
            *stage = Stage::Unmade;
            self.unmade.notify_one();
        }
    }

    /// The first the quick step was not enough for, once there is one, and what tells that it is
    /// given up.
    fn slow(&self) -> (T, Cancel) {
        self.next(&self.unmade, |stage| {
            let cancel = Cancel::default();
            matches!(stage, Stage::Unmade).then(|| (Stage::Slow(cancel.clone()), cancel))
        })
    }

    /// What is wanted now, the first first.
    #[cfg(test)]
    pub fn all(&self) -> Vec<T> {
        self.wanted().iter().map(|(one, _)| one.clone()).collect()
    }

    fn next<W>(&self, more: &Condvar, take: impl Fn(&Stage) -> Option<(Stage, W)>) -> (T, W) {
        let mut wanted = self.wanted();
        loop {
            for (one, stage) in wanted.iter_mut() {
                if let Some((taken, with)) = take(stage) {
                    *stage = taken;
                    return (one.clone(), with);
                }
            }
            wanted = more.wait(wanted).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_first_wanted_comes_first_also_when_the_view_moves_on() {
        let lanes = Lanes::default();
        lanes.want(&[1, 2, 3]);
        assert_eq!((lanes.quick(), lanes.quick()), (1, 2));
        lanes.want(&[9, 2, 3]);
        assert_eq!((lanes.quick(), lanes.quick()), (9, 3), "2 is under way");
    }

    #[test]
    fn what_needs_the_slow_step_holds_up_no_quick_one() {
        let lanes = Lanes::default();
        lanes.want(&[1, 2, 3]);
        assert_eq!(lanes.quick(), 1);
        lanes.unmade(&1);
        let (slow, cancel) = lanes.slow();
        assert_eq!((slow, lanes.quick()), (1, 2));
        lanes.unmade(&2);
        assert_eq!(lanes.quick(), 3);
        assert_eq!(lanes.slow().0, 2);
        assert!(!cancel.is_cancelled());
    }

    #[test]
    fn those_with_a_quick_answer_come_while_all_slow_threads_are_busy() {
        let lanes = Arc::new(Lanes::default());
        let (told, heard) = std::sync::mpsc::channel();
        let tell = told.clone();
        let quick = move |one: &i32| one % 2 == 0 && tell.send((*one, "there")).is_ok();
        lanes.start(2, quick, move |one, cancel| {
            told.send((one, "begun")).unwrap();
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            told.send((one, "given up")).unwrap();
        });
        let next = |count: usize| {
            let next = |_| heard.recv_timeout(Duration::from_secs(10)).unwrap();
            let mut came: Vec<(i32, &str)> = (0..count).map(next).collect();
            came.sort_unstable();
            came
        };
        lanes.want(&[1, 3, 5, 6, 7, 8]);
        let came = next(4);
        assert_eq!(came.iter().filter(|one| one.1 == "begun").count(), 2);
        assert_eq!(came[2..], [(6, "there"), (8, "there")]);
        // given up, the threads are free for what is in view now
        lanes.want(&[21, 22, 23]);
        let came = next(5);
        assert_eq!(came.iter().filter(|one| one.1 == "given up").count(), 2);
        assert_eq!(came[2..], [(21, "begun"), (22, "there"), (23, "begun")]);
        lanes.want(&[]);
        assert_eq!(next(2), [(21, "given up"), (23, "given up")]);
    }

    #[test]
    fn what_left_the_view_is_given_up_and_what_stayed_goes_on() {
        let lanes = Lanes::default();
        lanes.want(&[1, 2, 3, 4]);
        for one in 1..=3 {
            assert_eq!(lanes.quick(), one);
            lanes.unmade(&one);
        }
        let (first, second) = (lanes.slow().1, lanes.slow().1);
        lanes.want(&[2, 5]);
        assert!(first.is_cancelled() && !second.is_cancelled());
        // 3 waited for its slow step and 4 for its quick one: both are gone
        assert_eq!(lanes.quick(), 5);
        lanes.unmade(&3);
        lanes.unmade(&5);
        assert_eq!(lanes.slow().0, 5);
        // back in view it begins anew
        lanes.want(&[1, 2]);
        assert_eq!(lanes.quick(), 1);
    }
}
