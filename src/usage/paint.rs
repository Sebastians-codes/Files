//! The rings as pixels, with edges smoothed by how much of each pixel they cover.

use std::f64::consts::TAU;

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
}

impl Dial {
    /// The largest dial that a picture of this size holds.
    pub fn fit(width: i32, height: i32) -> Self {
        let outer = f64::from(width.min(height)) / 2.0 - 2.0;
        let middle = (outer * 0.28).max(0.0);
        Self { width, height, middle, ring: (outer - middle) / f64::from(LEVELS) }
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

fn turn(dx: f64, dy: f64) -> f64 {
    (dx.atan2(-dy) / TAU).rem_euclid(1.0)
}

/// Rows of RGBA, see-through where there is no piece. `colours` has one for each arc.
pub fn paint(arcs: &[Arc], colours: &[[u8; 3]], dial: Dial) -> Vec<u8> {
    let (width, height) = (dial.width.max(0) as usize, dial.height.max(0) as usize);
    let mut pixels = vec![0; width * height * 4];
    let outer = dial.middle + dial.ring * f64::from(LEVELS);
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    for (y, row) in pixels.chunks_exact_mut(width.max(1) * 4).enumerate() {
        let dy = y as f64 + 0.5 - cy;
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = x as f64 + 0.5 - cx;
            let square = dx * dx + dy * dy;
            if square >= outer * outer || square < (dial.middle - 1.0).max(0.0).powi(2) {
                continue;
            }
            let radius = square.sqrt();
            let ring = ((radius - dial.middle) / dial.ring).floor().max(0.0);
            let inner = dial.middle + ring * dial.ring;
            let across = (radius - inner + 0.5).clamp(0.0, 1.0)
                * (inner + dial.ring - RING_GAP - radius + 0.5).clamp(0.0, 1.0);
            if across <= 0.0 {
                continue;
            }
            let turn = turn(dx, dy);
            let Some(at) = under(arcs, ring as u32, turn) else { continue };
            let arc = &arcs[at];
            let along = if arc.to - arc.from > 0.999_999 {
                1.0
            } else {
                let from_edge = (turn - arc.from).min(arc.to - turn) * TAU * radius;
                (from_edge - PIECE_GAP / 2.0 + 0.5).clamp(0.0, 1.0)
            };
            let alpha = (across * along * 255.0).round() as u8;
            if alpha > 0 {
                pixel[..3].copy_from_slice(&colours[at]);
                pixel[3] = alpha;
            }
        }
    }
    pixels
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
        let pixels = paint(&arcs, &[[10, 20, 30]], dial);
        let at = |x: usize, y: usize| pixels[(y * 200 + x) * 4 + 3];
        assert_eq!(at(100, 100), 0);
        assert_eq!(at(1, 1), 0);
        let y = 100 - (dial.middle + dial.ring / 2.0) as usize;
        assert_eq!((at(99, y), at(100, y)), (255, 255), "the top, where the turn begins");
        assert_eq!(dial.at(100.0, y as f64).map(|(ring, _)| ring), Some(0));
        assert_eq!(dial.at(100.0, 100.0), None);
    }
}
