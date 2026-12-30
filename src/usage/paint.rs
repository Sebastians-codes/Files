//! The rings as pixels, with edges smoothed by how much of each pixel they cover.

use std::f64::consts::TAU;
use std::sync::{Mutex, PoisonError};

use super::arcs::{Arc, LEVELS};
use super::ink::over;

/// Pixels left open between two rings, and between two pieces of one.
const RING_GAP: f64 = 2.0;
const PIECE_GAP: f64 = 1.5;
/// How far the shadow of a raised piece falls, and how far down it lies.
const SHADOW: f64 = 12.0;
const FALL: f64 = 4.0;
/// What is left free around the rings for what stands out, in pixels.
const ROOM: f64 = 16.0;
/// The open middle's share of the radius: it has to hold five rows of text.
const HOLLOW: f64 = 0.4;

/// A piece of a ring as it is painted.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    /// The same for the same piece in another picture.
    pub id: u64,
    pub ring: u32,
    pub from: f64,
    pub to: f64,
    pub colour: [u8; 3],
    /// How many pixels its inner and outer edge lie beyond the ring's.
    pub push: [f32; 2],
    /// How far it is lifted off the rings, from 0 to 1; its shadow says so.
    pub raised: f32,
}

impl Slice {
    /// `part` of the way to `new`.
    pub(super) fn towards(&self, new: &Slice, part: f32) -> Slice {
        let at = |a: f64, b: f64| a + (b - a) * f64::from(part);
        let soft = |a: f32, b: f32| a + (b - a) * part;
        let mix = |n: usize| soft(self.colour[n].into(), new.colour[n].into()).round() as u8;
        Slice {
            from: at(self.from, new.from),
            to: at(self.to, new.to),
            colour: [mix(0), mix(1), mix(2)],
            push: [soft(self.push[0], new.push[0]), soft(self.push[1], new.push[1])],
            raised: soft(self.raised, new.raised),
            ..new.clone()
        }
    }
}

/// The slice at `turn` in `ring`, of slices ordered ring by ring and clockwise.
fn under<S: std::borrow::Borrow<Slice>>(slices: &[S], ring: u32, turn: f64) -> Option<&Slice> {
    let after = slices.partition_point(|s| (s.borrow().ring, s.borrow().from) <= (ring, turn));
    let slice: &Slice = slices[after.checked_sub(1)?].borrow();
    (slice.ring == ring && turn < slice.to).then_some(slice)
}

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
    /// What is left free around the rings, for what stands out.
    pub room: f64,
}

impl Dial {
    /// The largest dial that a picture of this size holds.
    pub fn fit(width: i32, height: i32) -> Self {
        let outer = f64::from(width.min(height)) / 2.0 - ROOM - 1.0;
        let middle = (outer * HOLLOW).max(0.0);
        let ring = (outer - middle) / f64::from(LEVELS);
        Self { width, height, middle, ring, scale: 1.0, room: ROOM }
    }

    /// The radius of the rings' outer edge.
    pub fn outer(&self) -> f64 {
        self.middle + self.ring * f64::from(LEVELS)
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

/// Rows of RGBA, see-through where there is no piece.
pub fn paint(slices: &[Slice], dial: Dial, window: Window) -> Vec<u8> {
    let (width, height) = (dial.width.max(0) as usize, dial.height.max(0) as usize);
    let mut pixels = vec![0; width * height * 4];
    let (raised, flat): (Vec<&Slice>, Vec<&Slice>) = slices.iter().partition(|s| s.raised > 0.01);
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
                        paint_row(row, n * band + y, (&flat, &raised), dial, window);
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
    (flat, raised): (&[&Slice], &[&Slice]),
    dial: Dial,
    window: Window,
) {
    let outer = dial.outer() + dial.room * dial.scale;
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
        let at = turn(dx, dy);
        let turned = window.from + at * wide;
        let ring =
            ((radius - dial.middle) / dial.ring + window.down).floor().max(window.down.floor());
        if let Some((colour, solid)) =
            under(flat, ring as u32, turned).and_then(|s| covered(s, radius, turned, dial, window))
        {
            over(pixel, colour, solid);
        }
        if raised.is_empty() {
            continue;
        }
        // the shadow is that of what lies a little higher up
        let (above, up) = (dx.hypot(dy - FALL), turn(dx, dy - FALL));
        let shade = (0..LEVELS).map(|k| shade(raised, k, above, up, dial)).fold(0.0, f64::max);
        if shade > 0.0 {
            over(pixel, [0, 0, 0], shade);
        }
        for k in 0..LEVELS {
            if let Some((colour, solid)) =
                under(raised, k, at).and_then(|s| covered(s, radius, at, dial, Window::WHOLE))
            {
                over(pixel, colour, solid);
            }
        }
    }
}

/// The inner and outer radius of a slice.
fn edges(slice: &Slice, dial: Dial, down: f64) -> (f64, f64) {
    let inner = dial.middle + (f64::from(slice.ring) - down) * dial.ring;
    let [near, far] = slice.push.map(|p| f64::from(p) * dial.scale);
    (inner + near, inner + dial.ring - RING_GAP * dial.scale + far)
}

/// The colour a slice gives a pixel at `radius` and `turn`, and how solid, from 0 to 1.
fn covered(
    slice: &Slice,
    radius: f64,
    turn: f64,
    dial: Dial,
    window: Window,
) -> Option<([u8; 3], f64)> {
    let (inner, ends) = edges(slice, dial, window.down);
    // a ring on its way into the middle ends at the middle's edge
    let begins = inner.max(dial.middle);
    let across = (radius - begins + 0.5).clamp(0.0, 1.0) * (ends - radius + 0.5).clamp(0.0, 1.0);
    if across <= 0.0 {
        return None;
    }
    let wide = window.to - window.from;
    let from_edge = (turn - slice.from).min(slice.to - turn) / wide * TAU * radius;
    let whole = (slice.to - slice.from) / wide > 0.999_999;
    let along =
        if whole { 1.0 } else { (from_edge - PIECE_GAP * dial.scale / 2.0 + 0.5).clamp(0.0, 1.0) };
    Some((slice.colour, across * along))
}

/// How dark the raised pieces of `ring` make a pixel that they don't cover.
fn shade(raised: &[&Slice], ring: u32, radius: f64, turn: f64, dial: Dial) -> f64 {
    let after = raised.partition_point(|s| (s.ring, s.from) <= (ring, turn));
    let near = [after.checked_sub(1), Some(after)].into_iter().flatten();
    near.filter_map(|n| raised.get(n))
        .filter(|s| s.ring == ring)
        .map(|s| {
            let (inner, ends) = edges(s, dial, 0.0);
            let across = (inner - radius).max(radius - ends).max(0.0);
            let along = (s.from - turn).max(turn - s.to).max(0.0) * TAU * radius;
            let away = across.hypot(along);
            let fade = (1.0 - away / SHADOW).clamp(0.0, 1.0);
            0.6 * fade * fade * f64::from(s.raised)
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Piece, lay};

    fn slices(arcs: &[Arc], colour: [u8; 3]) -> Vec<Slice> {
        arcs.iter()
            .enumerate()
            .map(|(n, a)| {
                let id = n as u64;
                Slice {
                    id,
                    ring: a.ring,
                    from: a.from,
                    to: a.to,
                    colour,
                    push: [0.0; 2],
                    raised: 0.0,
                }
            })
            .collect()
    }

    #[test]
    fn the_middle_and_the_corners_stay_open_and_a_lone_piece_has_no_seam() {
        let tree = Piece::folder("r", vec![Piece::file("a", 1)]);
        let arcs = lay(&tree);
        let dial = Dial::fit(200, 200);
        let pixels = paint(&slices(&arcs, [10, 20, 30]), dial, Window::WHOLE);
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
        let colour = |arcs: &[Arc]| slices(arcs, [9, 9, 9]);
        let end = paint(&colour(&old), dial, Window::towards(into, 1.0));
        let there = paint(&colour(&new), dial, Window::WHOLE);
        let apart = end.iter().zip(&there).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(apart, 0);
        let start = paint(&colour(&old), dial, Window::towards(into, 0.0));
        assert_eq!(start, paint(&colour(&old), dial, Window::WHOLE));
        assert_ne!(start, end);
    }

    #[test]
    fn a_raised_piece_reaches_beyond_its_ring_and_casts_a_shadow() {
        let dial = Dial::fit(400, 400);
        let slice = |push, raised| Slice {
            id: 0,
            ring: 3,
            from: 0.0,
            to: 1.0,
            colour: [10, 20, 30],
            push: [0.0, push],
            raised,
        };
        let pixel = |slices: &[Slice], out: f64| {
            let pixels = paint(slices, dial, Window::WHOLE);
            let y = 200 - (dial.outer() + out) as usize;
            pixels[(y * 400 + 200) * 4..][..4].to_vec()
        };
        assert_eq!(pixel(&[slice(0.0, 0.0)], 4.0)[3], 0);
        assert_eq!(pixel(&[slice(8.0, 1.0)], 3.0), [10, 20, 30, 255]);
        let shadow = pixel(&[slice(8.0, 1.0)], 11.0);
        assert!(shadow[3] > 0 && shadow[..3] == [0, 0, 0], "{shadow:?}");
    }
}
