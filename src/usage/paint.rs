//! The rings as pixels, with edges smoothed by how much of each pixel they cover.

use std::f64::consts::TAU;
use std::sync::{Mutex, PoisonError};

use super::arcs::{Arc, LEVELS, under};

/// Pixels left open between two rings, and between two pieces of one.
const RING_GAP: f64 = 2.0;
const PIECE_GAP: f64 = 1.5;

/// Where the rings are in a picture of some size, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dial {
    pub width: i32,
    pub height: i32,
    /// The radius of the open middle, and of each ring.
    pub middle: f64,
    pub ring: f64,
    /// What the gaps between pieces are measured by: 1 but for a picture that is shown larger.
    pub scale: f64,
}

impl Dial {
    /// The largest dial that a picture of this size holds.
    pub fn fit(width: i32, height: i32) -> Self {
        let outer = f64::from(width.min(height)) / 2.0 - 2.0;
        let middle = (outer * 0.28).max(0.0);
        let ring = (outer - middle) / f64::from(LEVELS);
        Self { width, height, middle, ring, scale: 1.0 }
    }

    /// The ring and turn of a point of the picture; None in the middle and beyond the rings.
    pub fn at(&self, x: f64, y: f64) -> Option<(u32, f64)> {
        let (dx, dy) = (x - f64::from(self.width) / 2.0, y - f64::from(self.height) / 2.0);
        let out = dx.hypot(dy) - self.middle;
        let ring = (out / self.ring).floor();
        (out >= 0.0 && ring < f64::from(LEVELS)).then(|| (ring as u32, turn(dx, dy)))
    }

    pub fn in_middle(&self, x: f64, y: f64) -> bool {
        let (dx, dy) = (x - f64::from(self.width) / 2.0, y - f64::from(self.height) / 2.0);
        dx.hypot(dy) < self.middle
    }
}

/// What of a layout fills the circle: the turns from `from` to `to`, and the rings from
/// `down` outwards. A glide goes from one window to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub from: f64,
    pub to: f64,
    pub down: f64,
}

impl Window {
    pub const WHOLE: Window = Window { from: 0.0, to: 1.0, down: 0.0 };

    /// `part` of the way from the whole layout to the pieces below `arc`.
    pub fn towards(arc: &Arc, part: f64) -> Window {
        let from = arc.from * part;
        let to = 1.0 - (1.0 - arc.to) * part;
        Window { from, to, down: f64::from(arc.ring + 1) * part }
    }
}

fn turn(dx: f64, dy: f64) -> f64 {
    (dx.atan2(-dy) / TAU).rem_euclid(1.0)
}

/// Rows of RGBA, see-through where there is no piece. `colours` has one for each arc.
pub fn paint(arcs: &[Arc], colours: &[[u8; 3]], dial: Dial, window: Window) -> Vec<u8> {
    let (width, height) = (dial.width.max(0) as usize, dial.height.max(0) as usize);
    let mut pixels = vec![0; width * height * 4];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
    // many thin bands, so a thread with the empty top takes more of them
    let band = (height / (threads * 8)).max(8);
    let bands = Mutex::new(pixels.chunks_mut(width.max(1) * 4 * band).enumerate());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let next = bands.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some((n, rows)) = next else { break };
                    for (y, row) in rows.chunks_mut(width.max(1) * 4).enumerate() {
                        paint_row(row, n * band + y, arcs, colours, dial, window);
                    }
                }
            });
        }
    });
    pixels
}

fn paint_row(
    row: &mut [u8],
    y: usize,
    arcs: &[Arc],
    colours: &[[u8; 3]],
    dial: Dial,
    window: Window,
) {
    let outer = dial.middle + dial.ring * f64::from(LEVELS);
    let open = (dial.middle - 1.0).max(0.0);
    let (cx, cy) = (f64::from(dial.width) / 2.0, f64::from(dial.height) / 2.0);
    let dy = y as f64 + 0.5 - cy;
    if dy.abs() >= outer {
        return;
    }
    let half = (outer * outer - dy * dy).sqrt();
    let wide = window.to - window.from;
    let pixels = row.as_chunks_mut::<4>().0;
    let first = (cx - half).floor().max(0.0) as usize;
    let end = ((cx + half).ceil() as usize).min(pixels.len());
    for (x, pixel) in pixels.iter_mut().enumerate().take(end).skip(first) {
        let dx = x as f64 + 0.5 - cx;
        let square = dx * dx + dy * dy;
        if square >= outer * outer || square < open * open {
            continue;
        }
        let radius = square.sqrt();
        let ring =
            ((radius - dial.middle) / dial.ring + window.down).floor().max(window.down.floor());
        let inner = dial.middle + (ring - window.down) * dial.ring;
        // a ring on its way into the middle ends at the middle's edge
        let begins = inner.max(dial.middle);
        let across = (radius - begins + 0.5).clamp(0.0, 1.0)
            * (inner + dial.ring - RING_GAP * dial.scale - radius + 0.5).clamp(0.0, 1.0);
        if across <= 0.0 {
            continue;
        }
        let turn = window.from + turn(dx, dy) * wide;
        let Some(at) = under(arcs, ring as u32, turn) else { continue };
        let arc = &arcs[at];
        let along = if (arc.to - arc.from) / wide > 0.999_999 {
            1.0
        } else {
            let from_edge = (turn - arc.from).min(arc.to - turn) / wide * TAU * radius;
            (from_edge - PIECE_GAP * dial.scale / 2.0 + 0.5).clamp(0.0, 1.0)
        };
        let alpha = (across * along * 255.0).round() as u8;
        if alpha > 0 {
            pixel[..3].copy_from_slice(&colours[at]);
            pixel[3] = alpha;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Piece, lay};

    #[test]
    fn the_middle_and_the_corners_stay_open_and_a_lone_piece_has_no_seam() {
        let tree = Piece::folder("r", vec![Piece::file("a", 1)]);
        let arcs = lay(&tree);
        let dial = Dial::fit(200, 200);
        let pixels = paint(&arcs, &[[10, 20, 30]], dial, Window::WHOLE);
        let at = |x: usize, y: usize| pixels[(y * 200 + x) * 4 + 3];
        assert_eq!(at(100, 100), 0);
        assert_eq!(at(1, 1), 0);
        let y = 100 - (dial.middle + dial.ring / 2.0) as usize;
        assert_eq!((at(99, y), at(100, y)), (255, 255), "the top, where the turn begins");
        assert_eq!(dial.at(100.0, y as f64).map(|(ring, _)| ring), Some(0));
        assert_eq!(dial.at(100.0, 100.0), None);
    }

    #[test]
    fn a_glide_ends_on_the_picture_of_the_folder_it_went_into() {
        let file = |n: &str, size| Piece::file(n, size);
        let inner = Piece::folder("in", vec![file("a", 5), file("b", 3), file("c", 2)]);
        let tree = Piece::folder("r", vec![file("big", 17), inner.clone()]);
        let (old, new) = (lay(&tree), lay(&inner));
        let into = old.iter().find(|a| a.path == [1]).unwrap();
        let dial = Dial::fit(300, 300);
        let colour = |arcs: &[Arc]| vec![[9, 9, 9]; arcs.len()];
        let end = paint(&old, &colour(&old), dial, Window::towards(into, 1.0));
        let there = paint(&new, &colour(&new), dial, Window::WHOLE);
        let apart = end.iter().zip(&there).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(apart, 0);
        let start = paint(&old, &colour(&old), dial, Window::towards(into, 0.0));
        assert_eq!(start, paint(&old, &colour(&old), dial, Window::WHOLE));
        assert_ne!(start, end);
    }
}
