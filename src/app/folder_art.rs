//! The folder of the grid and the list: two leaves in two tones, a known folder's sign on the
//! front, and the newest pictures inside peeking out between them. Drawn into pixels of any size,
//! or from half and quarter blocks where the terminal draws cells only.

use qxtui::core::canvas::Canvas;
use qxtui::core::theme::Theme;
use qxtui::render::TextStyle;
use qxtui::{Color, Rect, Size};

use crate::desktop::places::PlaceKind;

pub type Rgb = [u8; 3];

/// A picture, four bytes a pixel.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Those of the user's folders that carry a sign.
pub fn signed(kind: PlaceKind) -> bool {
    use PlaceKind::*;
    matches!(kind, Documents | Music | Pictures | Downloads | Videos)
}

fn accent_ground(theme: &Theme) -> Color {
    match theme.panel_bg.is_rgb() {
        true => theme.panel_bg,
        false => theme.overlay_ground(),
    }
}

fn rgb(c: Color) -> Rgb {
    let c = c.to_rgb();
    [c.r(), c.g(), c.b()]
}

/// The folder's colours: the accent, held back over the theme's ground.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Tones {
    pub front: Color,
    pub back: Color,
}

impl Tones {
    pub fn of(theme: &Theme) -> Self {
        let ground = accent_ground(theme);
        Self { front: ground.mix(theme.accent, 0.72), back: ground.mix(theme.accent, 0.46) }
    }

    fn line(self) -> Rgb {
        rgb(self.front.mix(Color::rgb(255, 255, 255), 0.32))
    }

    fn light(self) -> Rgb {
        rgb(self.front.mix(Color::rgb(255, 255, 255), 0.24))
    }

    /// Darker than the front it is pressed into.
    fn sign(self) -> Color {
        self.front.mix(self.back, 0.4).mix(Color::rgb(0, 0, 0), 0.3)
    }
}

type Point = (f32, f32);

/// Rows of the picture each row of pixels is sampled at.
const SUBROWS: usize = 4;

impl Image {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, rgba: vec![0; w * h * 4] }
    }

    /// Lays `colour` where the outlines hold the picture, an outline inside another a hole in it,
    /// and nothing at or below the row `floor`.
    fn fill(&mut self, outlines: &[&[Point]], floor: f32, colour: impl Fn(f32, f32) -> Rgb) {
        let mut cover = vec![0f32; self.w];
        let mut cuts = Vec::new();
        let points = || outlines.iter().flat_map(|outline| outline.iter());
        let top = points().map(|p| p.1).fold(f32::MAX, f32::min).max(0.0) as usize;
        let low = points().map(|p| p.1).fold(0.0, f32::max).min(floor).ceil() as usize;
        for y in top..low.min(self.h) {
            cover.fill(0.0);
            let (mut left, mut right) = (self.w, 0);
            for sub in 0..SUBROWS {
                let at = y as f32 + (sub as f32 + 0.5) / SUBROWS as f32;
                if at >= floor {
                    continue;
                }
                cuts.clear();
                for outline in outlines {
                    let mut last = outline[outline.len() - 1];
                    for &p in *outline {
                        if (p.1 > at) != (last.1 > at) {
                            cuts.push(p.0 + (at - p.1) / (last.1 - p.1) * (last.0 - p.0));
                        }
                        last = p;
                    }
                }
                cuts.sort_by(f32::total_cmp);
                for pair in cuts.as_chunks::<2>().0 {
                    let (from, to) = (pair[0].max(0.0), pair[1].min(self.w as f32));
                    if to <= from {
                        continue;
                    }
                    let (first, end) = (from as usize, (to.ceil() as usize).min(self.w));
                    (left, right) = (left.min(first), right.max(end));
                    for (x, share) in (first..end).zip(&mut cover[first..end]) {
                        let held = to.min(x as f32 + 1.0) - from.max(x as f32);
                        *share += held / SUBROWS as f32;
                    }
                }
            }
            for (x, share) in (left..).zip(cover.get(left..right).unwrap_or_default()) {
                let a = share.min(1.0);
                if a <= 0.0 {
                    continue;
                }
                let c = colour(x as f32 + 0.5, y as f32 + 0.5);
                let at = (y * self.w + x) * 4;
                let pixel = &mut self.rgba[at..at + 4];
                let under = f32::from(pixel[3]) / 255.0;
                let out = a + under * (1.0 - a);
                for k in 0..3 {
                    let now = f32::from(c[k]) * a + f32::from(pixel[k]) * under * (1.0 - a);
                    pixel[k] = (now / out).round() as u8;
                }
                pixel[3] = (out * 255.0).round() as u8;
            }
        }
    }

    fn lay(&mut self, outline: &[Point], colour: Rgb) {
        self.fill(&[outline], f32::MAX, |_, _| colour);
    }
}

/// The outline through `corners`, each with its corner rounded by its radius.
fn rounded(corners: &[(f32, f32, f32)]) -> Vec<Point> {
    let n = corners.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (x, y, r) = corners[i];
        let toward = |(px, py, _): (f32, f32, f32)| {
            let long = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
            let cut = r.min(long / 2.0) / long.max(1e-3);
            (x + (px - x) * cut, y + (py - y) * cut)
        };
        let (from, to) = (toward(corners[(i + n - 1) % n]), toward(corners[(i + 1) % n]));
        for k in 0..=8 {
            let t = k as f32 / 8.0;
            let u = 1.0 - t;
            out.push((
                u * u * from.0 + 2.0 * u * t * x + t * t * to.0,
                u * u * from.1 + 2.0 * u * t * y + t * t * to.1,
            ));
        }
    }
    out
}

fn circle(x: f32, y: f32, r: f32) -> Vec<Point> {
    (0..24)
        .map(|i| {
            let a = i as f32 / 24.0 * std::f32::consts::TAU;
            (x + r * a.cos(), y + r * a.sin())
        })
        .collect()
}

/// Where the folder lies in its picture, in whole pixels so its straight edges are sharp.
struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Pictures this low have no room for fine lines.
const SMALL: usize = 32;

impl Frame {
    /// Five wide to four high, standing near the bottom of a room of `w` x `h` pixels.
    fn in_room(w: usize, h: usize) -> Self {
        let small = h <= SMALL;
        let edge = if small { 1.0 } else { (h as f32 * 0.04).round() };
        let most_w = w as f32 - 2.0 * if small { 1.0 } else { (w as f32 * 0.07).round() };
        let most_h = h as f32 - 2.0 * edge;
        let fh = most_h.min(most_w * 0.8).round().max(1.0);
        let fw = (fh * 1.25).min(most_w).round().max(1.0);
        Self { x: ((w as f32 - fw) / 2.0).round(), y: (h as f32 - edge - fh).round(), w: fw, h: fh }
    }

    fn silhouette(&self) -> Vec<Point> {
        let Self { x, y, w, h } = *self;
        let tab = (h * 0.14).round().max(2.0);
        let wide = (w * 0.38).round();
        let r = (h * 0.075).max(1.5);
        rounded(&[
            (x, y, r),
            (x + wide, y, r * 0.8),
            (x + wide + tab * 1.1, y + tab, r * 0.8),
            (x + w, y + tab, r),
            (x + w, y + h, r),
            (x, y + h, r),
        ])
    }

    /// The front leaf, from `top` pixels under the folder's own.
    fn front(&self, top: f32) -> Vec<Point> {
        let Self { x, y, w, h } = *self;
        let r = (h * 0.075).max(1.5);
        let t = y + top;
        rounded(&[(x, t, r), (x + w, t, r), (x + w, y + h, r), (x, y + h, r)])
    }
}

/// The pixels a picture inside is wanted at, for a folder of `w` x `h` pixels.
pub fn photo_size(w: i32, h: i32) -> Size {
    let frame = Frame::in_room(w.max(1) as usize, h.max(1) as usize);
    let wide = (frame.w * 0.44).round().max(8.0) as i32;
    Size::new(wide, (wide * 3 / 4).max(6))
}

/// One shape in one colour, for a row of the list.
pub fn flat(w: usize, h: usize, colour: Color) -> Image {
    let mut image = Image::new(w, h);
    image.lay(&Frame::in_room(w, h).silhouette(), rgb(colour));
    image
}

/// The folder in `w` x `h` pixels. `photos` stand `rise` of the way up, 1 where they rest.
pub fn folder(
    known: Option<PlaceKind>,
    photos: &[Image],
    rise: f32,
    w: usize,
    h: usize,
    tones: Tones,
) -> Image {
    let mut image = Image::new(w, h);
    let f = Frame::in_room(w, h);
    let small = h <= SMALL;
    image.lay(&f.silhouette(), rgb(tones.back));
    let filled = !photos.is_empty();
    let part = match (filled, small && known.is_some()) {
        (true, _) => 0.42,
        // in a row the front takes nearly all of it, so that the sign has room
        (false, true) => 0.2,
        (false, false) => 0.27,
    };
    let top = (f.h * part).round();
    if filled {
        peek(&mut image, &f, photos, rise, top);
    }
    let front = f.front(top);
    image.lay(&front, rgb(tones.front));
    // the light on the front's top edge
    let line = if small { 1.0 } else { (f.h / 90.0).round().max(1.0) };
    image.fill(&[&front], f.y + top + line, |_, _| tones.line());
    if let Some(known) = known {
        let room = f.h - top;
        let side = if small { room - 2.0 } else { (room * 0.62).round() };
        let cx = f.x + (f.w / 2.0).round();
        let cy = f.y + top + (room / 2.0 + line / 2.0).round();
        // pressed in: a light lower edge under the dark sign
        if !small {
            let drop = (side / 24.0).round().max(1.0);
            sign(&mut image, known, (cx, cy + drop), side, tones.light());
        }
        sign(&mut image, known, (cx, cy), side, rgb(tones.sign()));
    }
    image
}

fn sign(image: &mut Image, known: PlaceKind, (cx, cy): Point, s: f32, colour: Rgb) {
    let at = |(x, y): Point| (cx + x * s, cy + y * s);
    let shape = |points: &[Point]| points.iter().map(|&p| at(p)).collect::<Vec<_>>();
    let bar = |x0: f32, y0: f32, x1: f32, y1: f32| shape(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
    let disc = |p: Point, r: f32| {
        let (x, y) = at(p);
        circle(x, y, r * s)
    };
    let shapes = match known {
        PlaceKind::Documents => {
            // a page with its corner folded and lines cut out of it
            let page =
                shape(&[(-0.36, -0.5), (0.12, -0.5), (0.36, -0.26), (0.36, 0.5), (-0.36, 0.5)]);
            let lines = [-0.1, 0.09, 0.28].map(|l| bar(-0.2, l - 0.045, 0.2, l + 0.045));
            image.fill(&[&page, &lines[0], &lines[1], &lines[2]], f32::MAX, |_, _| colour);
            return;
        }
        PlaceKind::Music => vec![
            shape(&[(-0.2, -0.36), (0.42, -0.5), (0.42, -0.28), (-0.2, -0.14)]),
            bar(-0.2, -0.3, -0.08, 0.3),
            bar(0.3, -0.42, 0.42, 0.18),
            disc((-0.23, 0.31), 0.17),
            disc((0.27, 0.19), 0.17),
        ],
        PlaceKind::Pictures => vec![
            shape(&[(-0.55, 0.42), (-0.18, -0.12), (0.04, 0.18), (0.2, 0.0), (0.55, 0.42)]),
            disc((0.24, -0.3), 0.14),
        ],
        PlaceKind::Downloads => vec![
            bar(-0.09, -0.5, 0.09, 0.02),
            shape(&[(-0.3, -0.06), (0.3, -0.06), (0.0, 0.27)]),
            bar(-0.42, 0.36, 0.42, 0.5),
        ],
        PlaceKind::Videos => vec![shape(&[(-0.28, -0.45), (0.46, 0.0), (-0.28, 0.45)])],
        _ => return,
    };
    for one in &shapes {
        image.lay(one, colour);
    }
}

/// The pictures inside, fanned, their lower parts hidden by the front.
fn peek(image: &mut Image, f: &Frame, photos: &[Image], rise: f32, top: f32) {
    let count = photos.len().min(3);
    // where each stands: across the folder, its turn, and down from the folder's top
    let places: &[(f32, f32, f32)] = match count {
        1 => &[(0.5, -0.03, 0.17)],
        2 => &[(0.38, -0.09, 0.20), (0.66, 0.11, 0.17)],
        _ => &[(0.27, -0.12, 0.23), (0.73, 0.12, 0.21), (0.5, 0.0, 0.15)],
    };
    let pw = f.w * 0.44;
    let ph = pw * 0.75;
    let border = if f.h < 60.0 { 1.0 } else { (f.h / 64.0).round().max(1.0) };
    let under = (1.0 - rise) * f.h * 0.3;
    // never below the front's edge
    let floor = f.y + top + 1.0;
    // the newest is laid last, on top of the others
    let order = photos.iter().take(count).zip(places).rev();
    for (photo, &(px, turn, down)) in order {
        let (cx, cy) = (f.x + f.w * px, f.y + f.h * down + ph / 2.0 + under);
        let (sin, cos) = f32::sin_cos(turn);
        let quad = |w: f32, h: f32| {
            [(-w, -h), (w, -h), (w, h), (-w, h)]
                .map(|(x, y)| (cx + x * cos - y * sin, cy + x * sin + y * cos))
        };
        image.fill(&[&quad(pw / 2.0, ph / 2.0)], floor, |_, _| [232, 232, 236]);
        let (iw, ih) = (pw - 2.0 * border, ph - 2.0 * border);
        image.fill(&[&quad(iw / 2.0, ih / 2.0)], floor, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let u = ((dx * cos + dy * sin) / iw + 0.5).clamp(0.0, 0.999);
            let v = ((dy * cos - dx * sin) / ih + 0.5).clamp(0.0, 0.999);
            let at = ((v * photo.h as f32) as usize * photo.w + (u * photo.w as f32) as usize) * 4;
            [photo.rgba[at], photo.rgba[at + 1], photo.rgba[at + 2]]
        });
    }
}

/// The mean of the part of `photo` from (u0, v0) to (u1, v1), all of them parts of its sides.
fn mean(photo: &Image, (u0, v0): Point, (u1, v1): Point) -> Color {
    let span = |from: f32, to: f32, long: usize| {
        let first = ((from * long as f32) as usize).min(long.saturating_sub(1));
        first..((to * long as f32) as usize).clamp(first + 1, long)
    };
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for y in span(v0, v1, photo.h) {
        for x in span(u0, u1, photo.w) {
            let at = (y * photo.w + x) * 4;
            for (sum, &part) in sum.iter_mut().zip(&photo.rgba[at..at + 3]) {
                *sum += u32::from(part);
            }
            n += 1;
        }
    }
    let [r, g, b] = sum.map(|sum| (sum / n.max(1)) as u8);
    Color::rgb(r, g, b)
}

/// Indexed by the quarters that are inked: top left 1, top right 2, bottom left 4, right 8.
const QUARTERS: [&str; 16] =
    [" ", "▘", "▝", "▀", "▖", "▌", "▞", "▛", "▗", "▚", "▐", "▜", "▄", "▙", "▟", "█"];

/// The same folder where only cells are drawn: two samples a cell each way, and the pictures
/// inside as half blocks in the gap between the leaves.
pub fn blocks(
    canvas: &mut Canvas<'_>,
    area: Rect,
    known: Option<PlaceKind>,
    photos: &[Image],
    rise: f32,
    ground: Color,
) {
    let tones = Tones::of(canvas.theme());
    let (w, h) = (area.w * 2, area.h * 2);
    // an odd number of cells, so that the sign has a middle
    let (left, wide) = match area.w % 2 {
        0 => (0, w - 2),
        _ => (2, w - 4),
    };
    let high = h - i32::from(area.h > 4);
    let top = h - high;
    let tab = if area.h >= 8 { 2 } else { 1 };
    let tab_wide = wide * 2 / 5;
    let filled = !photos.is_empty();
    let front_from = match filled {
        true => top + (high * 9 / 20).max(tab + 3),
        false => top + tab + if area.h >= 8 { 2 } else { 1 },
    };
    let count = photos.len().min(3) as i32;
    let each = if count > 0 { (wide - 4) / count } else { 0 };
    let (gap_from, gap_high) = (tab + 1, front_from - top - tab - 1);
    let sample = |x: i32, y: i32| -> Color {
        let (x, y) = (x - left, y - top);
        if x < 0 || y < 0 || x >= wide || (y < tab && x >= tab_wide) {
            return ground;
        }
        // the slope at the tab's end
        if tab > 1 && y == 0 && x == tab_wide - 1 {
            return ground;
        }
        if y + top >= front_from {
            return tones.front;
        }
        if each > 0 && y >= gap_from && x >= 2 && x < 2 + each * count {
            // a cell is one colour across, so that it holds no more than two
            let across = (x - 2) / 2 * 2;
            let photo = &photos[(across / each).min(count - 1) as usize];
            let u = (across % each) as f32 / each as f32;
            let v = (y - gap_from) as f32 / gap_high as f32 - (1.0 - rise);
            if v >= 0.0 {
                let step = (2.0 / each as f32, 1.0 / gap_high as f32);
                return mean(photo, (u, v), (u + step.0, v + step.1));
            }
        }
        tones.back
    };
    for cy in 0..area.h {
        for cx in 0..area.w {
            let four =
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| sample(cx * 2 + i, cy * 2 + j));
            let first = four[0];
            let (mut mask, mut fg, mut bg) = (0, first, first);
            if let Some(other) = four.into_iter().find(|&c| c != first) {
                // the ground stays behind, so a cell's gaps are the tile's own
                (fg, bg) = if first == ground { (other, first) } else { (first, other) };
                for (bit, c) in four.into_iter().enumerate() {
                    mask |= usize::from(c == fg) << bit;
                }
            }
            let style = TextStyle { fg, bg, bold: false };
            canvas.text(area.x + cx, area.y + cy, QUARTERS[mask], style);
        }
    }
    let Some(known) = known else { return };
    let y = area.y + (front_from / 2 + area.h) / 2;
    let x = area.x + (area.w - 1) / 2;
    let style = TextStyle { fg: tones.sign(), bg: tones.front, bold: true };
    canvas.text(x, y.min(area.y + area.h - 1), letter(known), style);
}

/// A known folder's sign as one character.
pub fn letter(known: PlaceKind) -> &'static str {
    match known {
        PlaceKind::Documents => "≡",
        PlaceKind::Music => "♫",
        PlaceKind::Pictures => "▲",
        PlaceKind::Downloads => "↓",
        PlaceKind::Videos => "►",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones() -> Tones {
        Tones { front: Color::rgb(100, 120, 200), back: Color::rgb(70, 90, 150) }
    }

    fn pixel(image: &Image, x: usize, y: usize) -> [u8; 4] {
        let at = (y * image.w + x) * 4;
        image.rgba[at..at + 4].try_into().unwrap()
    }

    fn red() -> Image {
        let rgba = [200, 0, 0, 255].repeat(40 * 30);
        Image { w: 40, h: 30, rgba }
    }

    fn holds(image: &Image, rgb: Rgb) -> bool {
        image.rgba.as_chunks::<4>().0.iter().any(|p| p[..3] == rgb && p[3] == 255)
    }

    #[test]
    fn a_picture_inside_shows_above_the_front_and_never_on_it() {
        let photos = [red()];
        let image = folder(None, &photos, 1.0, 130, 100, tones());
        assert!(holds(&image, [200, 0, 0]));
        let frame = Frame::in_room(130, 100);
        let under = (frame.y + frame.h * 0.42) as usize + 3;
        for y in under..100 {
            for x in 0..130 {
                assert_ne!(pixel(&image, x, y)[..3], [200, 0, 0], "{x} {y}");
            }
        }
        // not yet risen, and a plain folder: none of it
        assert!(!holds(&folder(None, &photos, 0.0, 130, 100, tones()), [200, 0, 0]));
        assert!(!holds(&folder(None, &[], 1.0, 130, 100, tones()), [200, 0, 0]));
    }

    #[test]
    fn a_known_folder_carries_its_sign_in_its_front() {
        use PlaceKind::*;
        let plain = folder(None, &[], 1.0, 130, 100, tones());
        let dark = rgb(tones().sign());
        assert!(!holds(&plain, dark));
        for known in [Documents, Music, Pictures, Downloads, Videos] {
            assert!(signed(known));
            assert!(holds(&folder(Some(known), &[], 1.0, 130, 100, tones()), dark), "{known:?}");
            assert!(holds(&folder(Some(known), &[red()], 1.0, 130, 100, tones()), dark));
        }
        assert!(!signed(Home) && !signed(Desktop));
    }

    #[test]
    fn a_hole_stays_open_and_no_size_is_too_small() {
        let mut image = Image::new(10, 10);
        let outer = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let inner = [(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)];
        image.fill(&[&outer, &inner], f32::MAX, |_, _| [9, 9, 9]);
        assert_eq!((pixel(&image, 1, 1), pixel(&image, 5, 5)), ([9, 9, 9, 255], [0; 4]));
        for (w, h) in [(0, 0), (1, 1), (3, 2), (16, 16), (360, 288)] {
            let image = folder(Some(PlaceKind::Music), &[red()], 0.5, w, h, tones());
            assert_eq!(image.rgba.len(), w * h * 4);
            flat(w, h, tones().front);
        }
    }
}
