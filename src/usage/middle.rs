//! Where the rings' middle tells of what is pointed at. Everything is placed from the rings'
//! centre, not from whole cells, so that it stands in the middle to the pixel.

use super::ink::{figures, width_of};
use qxtui::{Rect, Size};

/// The rows of the lines, counted from the centre; the large figures take the two after the
/// name's. The rings have an odd number of rows, so these are whole rows of the screen.
pub(super) const NAME: f64 = -2.5;
pub(super) const SHARE: f64 = 0.5;
pub(super) const FILES: f64 = 1.5;
const FIGURES: f64 = -0.5;
/// How much lower the last line stands: type sits high in its cell, so lines set evenly by
/// their cells would have their ink above the centre.
pub(super) const SETTLE: f64 = 1.0 / 12.0;

/// The cells a line `row` rows from the centre has inside a circle of `radius` pixels.
pub(super) fn room(radius: f64, cell: Size, row: f64) -> i32 {
    let edge = row.abs().max((row + 1.0).abs()) * f64::from(cell.h);
    let half = (radius * radius - edge * edge).max(0.0).sqrt();
    ((2.0 * half / f64::from(cell.w)) as i32 - 1).max(0)
}

/// The large figures, as a picture for the cells of `area`.
pub(super) struct Large {
    /// In cells from the picture of the rings' top left corner.
    pub area: Rect,
    pub size: Size,
    pub pixels: Vec<u8>,
}

/// `line` large, its ink centred on the middle two rows around `centre`, a point of the
/// rings' picture. None where the circle of `radius` leaves it too little room.
pub(super) fn large(
    line: &str,
    colour: [u8; 3],
    (cx, cy): (f64, f64),
    cell: Size,
    radius: f64,
) -> Option<Large> {
    let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
    let most = f64::from(room(radius, cell, FIGURES - 0.5)) * cw;
    let tall = ch * 1.36;
    let tall = tall.min(tall * most / width_of(line, tall));
    if tall < ch * 0.9 {
        return None;
    }
    let half = width_of(line, tall) / 2.0 + 1.0;
    let left = ((cx - half) / cw).floor() as i32;
    let right = ((cx + half) / cw).ceil() as i32;
    let top = (cy / ch + FIGURES - 1.0 + 0.01).floor() as i32;
    let end = (cy / ch + FIGURES + 1.0 - 0.01).ceil() as i32;
    let area = Rect::new(left, top, right - left, end - top);
    let size = Size::new(area.w * cell.w, area.h * cell.h);
    let at = (cx - f64::from(left * cell.w), cy + FIGURES * ch - f64::from(top * cell.h));
    let pixels = figures(line, tall, (size.w, size.h), at, colour);
    Some(Large { area, size, pixels })
}

/// `name` in at most `wide` cells, its cut end marked.
pub(super) fn fitted(name: &str, wide: i32) -> String {
    let columns = |c| qxtui::render::width::of(c);
    if name.chars().map(columns).sum::<i32>() <= wide {
        return name.to_owned();
    }
    let mut used = 1;
    let kept = name.chars().take_while(|&c| {
        used += columns(c);
        used <= wide
    });
    kept.chain(['…']).collect()
}

/// The parts of `whole` that no hole covers, to draw a picture around text.
pub(super) fn around(whole: Rect, holes: &[Rect]) -> Vec<Rect> {
    let mut parts: Vec<Rect> = Vec::new();
    // the parts of the row above, that the same gaps in this one make taller
    let mut above = 0;
    for y in whole.y..whole.y + whole.h {
        let mut taken: Vec<(i32, i32)> = holes
            .iter()
            .filter(|h| y >= h.y && y < h.y + h.h && h.w > 0)
            .map(|h| (h.x, h.x + h.w))
            .collect();
        taken.sort_unstable();
        let mut from = whole.x;
        let mut row = Vec::new();
        for (left, right) in taken.into_iter().chain([(whole.x + whole.w, i32::MAX)]) {
            if left > from {
                row.push(Rect::new(from, y, left.min(whole.x + whole.w) - from, 1));
            }
            from = from.max(right);
        }
        let start = parts.len() - above;
        let same = row.len() == above
            && parts[start..].iter().zip(&row).all(|(a, b)| (a.x, a.w) == (b.x, b.w));
        if same {
            parts[start..].iter_mut().for_each(|part| part.h += 1);
        } else {
            above = row.len();
            parts.append(&mut row);
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box of what is painted, in the rings' picture.
    fn ink(large: &Large, cell: Size) -> [f64; 4] {
        let mut found = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for (n, pixel) in large.pixels.chunks(4).enumerate() {
            if pixel[3] > 40 {
                let x = f64::from(large.area.x * cell.w + n as i32 % large.size.w);
                let y = f64::from(large.area.y * cell.h + n as i32 / large.size.w);
                let [left, top, right, bottom] = found;
                found = [left.min(x), top.min(y), right.max(x + 1.0), bottom.max(y + 1.0)];
            }
        }
        found
    }

    #[test]
    fn the_large_figures_ink_stands_on_the_rings_centre_to_the_pixel() {
        for cell in [Size::new(12, 24), Size::new(9, 18), Size::new(11, 23), Size::new(8, 17)] {
            for (wide, rows) in [(55, 27), (54, 29), (61, 33)] {
                let (cx, cy) = (f64::from(wide * cell.w) / 2.0, f64::from(rows * cell.h) / 2.0);
                let radius = cy * 0.4;
                for line in ["9.9 GB", "196 GB", "1 023 MB", "1.1 kB", "17 B"] {
                    let large = large(line, [255; 3], (cx, cy), cell, radius);
                    let large = large.expect("there is room");
                    let [left, top, right, bottom] = ink(&large, cell);
                    let level = cy - f64::from(cell.h) / 2.0;
                    let off = ((left + right) / 2.0 - cx, (top + bottom) / 2.0 - level);
                    assert!(off.0.abs() <= 1.0 && off.1.abs() <= 1.0, "{line} {cell:?} {off:?}");
                    // within the two rows that are left out of the rings' picture for it
                    assert_eq!(large.area.h, 2, "{line} {cell:?}");
                }
            }
        }
    }

    #[test]
    fn small_rings_have_no_large_figures_and_long_names_are_cut() {
        assert!(large("196 GB", [0; 3], (100.0, 100.0), Size::new(12, 24), 40.0).is_none());
        assert_eq!(fitted("holiday", 7), "holiday");
        assert_eq!(fitted("holiday", 5), "holi…");
        assert_eq!(fitted("写真写真", 6), "写真…");
    }

    #[test]
    fn a_picture_goes_around_the_text_in_it() {
        let whole = Rect::new(0, 0, 10, 5);
        let holes = [Rect::new(3, 1, 4, 1), Rect::new(2, 2, 6, 2)];
        let parts = around(whole, &holes);
        for y in 0..5 {
            for x in 0..10 {
                let held = |r: &Rect| r.contains(x, y);
                let drawn = parts.iter().filter(|r| held(r)).count();
                assert_eq!(drawn, usize::from(!holes.iter().any(held)), "{x} {y}");
            }
        }
    }
}
