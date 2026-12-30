//! The view: the rings, or tiles of characters where there are no pictures, and the
//! same folder as a list beside them.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use qxtui::core::canvas::Canvas;
use qxtui::core::{App, Cx, Flags, Picture, View, Widget};
use qxtui::render::{Anchor, TextStyle, width};
use qxtui::terminal::pictures::{Colors, Format};
use qxtui::terminal::{Key, KeyEvent, MouseEvent, MouseKind};
use qxtui::text::syntax::TokenKind;
use qxtui::{Color, Point, Rect, Size};

use super::arcs::{Arc, GATHERED, Piece, lay, under};
use super::glide::{Change, GROW, LIGHT, Painter, Way};
use super::paint::{Dial, Slice};
use super::treemap::squarify;

/// What was done in the view, with pieces named by the keys on the way from the root.
#[derive(Clone, Debug, PartialEq)]
pub enum UsageEvent {
    /// Another folder is in the middle.
    Entered(Vec<u64>),
    /// Enter on something that has no pieces.
    Opened(Vec<u64>),
    /// A right click on a piece, at this cell of the screen.
    Menu(Vec<u64>, Point),
}

/// Where the view's pieces come from: the folder that the keys lead to from the root, with
/// what is below it as deep as the rings go. None where it is no longer there.
pub type Source = Box<dyn Fn(&[u64]) -> Option<Piece>>;

pub struct UsageView {
    source: Source,
    /// The way from the root to the folder in the middle: each step's key and name.
    way: Vec<(u64, String)>,
    root: String,
    middle: Piece,
    /// Counts the times the middle changed.
    version: u64,
    /// The folders still to be counted.
    left: u32,
    arcs: Vec<Arc>,
    /// The way from the middle to what the keyboard is on, once it was used; never empty.
    chosen: Option<Vec<u32>>,
    /// The list is to show the chosen row, however it was scrolled.
    follow: bool,
    /// The way from the middle to what the pointer is on.
    pointed: Option<Vec<u32>>,
    places: Places,
    /// Tiles also where rings could be drawn.
    blocks: bool,
    /// Whether pictures can be drawn, and so there is a choice.
    pictures: bool,
    rings: Option<Rings>,
    /// A way through a folder that the next frame starts.
    wanted: Option<Way>,
    /// The list's rows: pieces of the middle, and [`GATHERED`] for the row that holds the
    /// smallest until it is opened.
    rows: Vec<u32>,
    unfolded: bool,
    /// The hue each of the largest took, so it keeps it while they are counted.
    slots: HashMap<u64, usize>,
    /// When news of the count was last taken.
    told: Option<Instant>,
    /// The cell of the view the pointer is on.
    pointer: Option<Point>,
}

/// How many of the largest have a hue of their own.
const HUES: usize = 6;

/// A share under this is folded away in the list.
const TINY: f64 = 0.001;

/// Where the parts are, in cells of the view.
#[derive(Clone, Copy, Debug, Default)]
struct Places {
    chart: Rect,
    list: Rect,
    /// The list's first row shown.
    first: usize,
    cell: Size,
}

struct Rings {
    video: Picture,
    painter: Painter,
    /// What it shows.
    shown: Vec<Slice>,
    /// What that was made from: the folder, what stands out, where and in what colours.
    of: (u64, Vec<u32>, Dial, Colours),
}

impl Rings {
    fn dial(&self) -> Dial {
        self.of.2
    }
}

/// The theme's colours that the pieces take.
#[derive(Clone, PartialEq)]
struct Colours {
    hues: Vec<Color>,
    ground: Color,
    dull: Color,
}

impl UsageView {
    pub fn new(source: Source) -> Self {
        let middle = source(&[]).unwrap_or_default();
        let arcs = lay(&middle);
        let root = middle.name.clone();
        let (way, version, left, chosen, pointed) = Default::default();
        let follow = false;
        let (places, blocks, pictures, rings, wanted) = Default::default();
        let (rows, unfolded, slots, told, pointer) = Default::default();
        Self {
            source,
            way,
            root,
            middle,
            version,
            left,
            arcs,
            chosen,
            follow,
            pointed,
            places,
            blocks,
            pictures,
            rings,
            wanted,
            rows,
            unfolded,
            slots,
            told,
            pointer,
        }
        .listed()
    }

    fn listed(mut self) -> Self {
        self.list_rows();
        self
    }

    /// Which pieces have a row, and which hues the largest have.
    fn list_rows(&mut self) {
        let total = self.middle.size.max(1) as f64;
        let tiny = |p: &Piece| p.smaller == 0 && (p.size as f64) < total * TINY;
        let all = 0..self.middle.below.len() as u32;
        let fold = !self.unfolded && self.middle.below.iter().filter(|p| tiny(p)).count() > 1;
        self.rows = all.filter(|&n| !fold || !tiny(&self.middle.below[n as usize])).collect();
        if fold {
            self.rows.push(GATHERED);
        }
        let mut largest: Vec<&Piece> =
            self.middle.below.iter().filter(|p| p.smaller == 0).collect();
        largest.sort_by_key(|p| std::cmp::Reverse(p.size));
        largest.truncate(HUES);
        // one that stays among the largest keeps its hue, even as they pass each other
        self.slots.retain(|key, _| largest.iter().any(|p| p.key == *key));
        for piece in largest {
            let free = (0..HUES).find(|n| !self.slots.values().any(|taken| taken == n));
            if let Some(free) = free {
                self.slots.entry(piece.key).or_insert(free);
            }
        }
    }

    /// How many pieces the fold's row stands for, and their size.
    fn folded(&self) -> (usize, u64, u64) {
        let listed: std::collections::HashSet<u32> = self.rows.iter().copied().collect();
        let below = self.middle.below.iter().enumerate();
        let folded = below.filter(|(n, _)| !listed.contains(&(*n as u32)));
        folded.fold((0, 0, 0), |(n, size, files), (_, p)| (n + 1, size + p.size, files + p.files))
    }

    /// A view of a tree that is all there. Its pieces are named by where they are in it.
    pub fn of(tree: Piece) -> Self {
        fn number(piece: &mut Piece) {
            for (n, below) in piece.below.iter_mut().enumerate() {
                below.key = n as u64;
                number(below);
            }
        }
        let mut tree = tree;
        number(&mut tree);
        Self::new(Box::new(move |keys| {
            let path: Vec<u32> = keys.iter().map(|&k| k as u32).collect();
            tree.get(&path).cloned()
        }))
    }

    /// Takes what the source has now, with `left` folders still to be counted. Where the
    /// folder in the middle is gone, the nearest one above it takes its place.
    pub fn refresh(&mut self, left: u32) {
        // a few a second are seen, more only flicker and cost
        if left > 0 && self.told.is_some_and(|told| told.elapsed() < GROW) {
            return;
        }
        self.told = Some(Instant::now());
        self.left = left;
        loop {
            let keys = self.keys(&[]);
            match (self.source)(&keys) {
                Some(mut middle) => {
                    // while they are counted, the pieces keep their places
                    if left > 0 {
                        keep_order(&mut middle, &self.middle);
                    }
                    let chosen = self.chosen.as_ref().map(|path| {
                        let keys = &self.keys(path)[self.way.len()..];
                        let found = find(&middle, keys);
                        if found.is_empty() { vec![0] } else { found }
                    });
                    let pointed = self.pointed.take().map(|path| (self.keys(&path), path));
                    self.show(middle, chosen);
                    // what the pointer is on stays lit while it keeps its place
                    self.pointed =
                        pointed.filter(|(keys, path)| self.keys(path) == *keys).map(|p| p.1);
                    return;
                }
                None if self.way.pop().is_none() => return,
                None => {}
            }
        }
    }

    fn show(&mut self, middle: Piece, chosen: Option<Vec<u32>>) {
        self.arcs = lay(&middle);
        self.middle = middle;
        self.version += 1;
        (self.chosen, self.pointed, self.follow) = (chosen, None, true);
        self.list_rows();
    }

    fn keys(&self, path: &[u32]) -> Vec<u64> {
        let mut keys: Vec<u64> = self.way.iter().map(|(key, _)| *key).collect();
        let mut piece = &self.middle;
        for &n in path {
            let Some(below) = piece.below.get(n as usize) else { break };
            keys.push(below.key);
            piece = below;
        }
        keys
    }

    /// Looks at the piece `path` leads to from the folder in the middle, if it has pieces.
    fn enter(&mut self, path: &[u32]) -> Option<UsageEvent> {
        if path == [GATHERED] {
            self.unfold();
            return None;
        }
        let piece = self.middle.get(path)?;
        if piece.smaller > 0 {
            return None;
        }
        if !piece.folder {
            return Some(UsageEvent::Opened(self.keys(path)));
        }
        let keys = self.keys(path);
        let middle = (self.source)(&keys)?;
        let mut piece = &self.middle;
        for &n in path {
            piece = &piece.below[n as usize];
            self.way.push((piece.key, piece.name.clone()));
        }
        // the glide follows the arc that was taken, if it is one
        let taken = self.arcs.iter().find(|a| a.smaller == 0 && a.path == path).cloned();
        let slices = self.glide_from();
        self.start_over();
        self.show(middle, self.chosen.as_ref().map(|_| vec![0]));
        self.wanted = taken.map(|arc| Way { slices, arc, inwards: true });
        Some(UsageEvent::Entered(keys))
    }

    fn leave(&mut self) -> Option<UsageEvent> {
        let from = self.way.pop()?.0;
        let keys = self.keys(&[]);
        let Some(middle) = (self.source)(&keys) else {
            self.refresh(self.left);
            return Some(UsageEvent::Entered(self.keys(&[])));
        };
        let chosen = middle.below.iter().position(|p| p.key == from);
        self.start_over();
        self.show(middle, chosen.map(|n| vec![n as u32]));
        let came = chosen.map(|n| [n as u32]);
        let taken =
            self.arcs.iter().find(|a| a.smaller == 0 && came.is_some_and(|c| a.path == c)).cloned();
        let slices = self.glide_from();
        self.wanted = taken.map(|arc| Way { slices, arc, inwards: false });
        Some(UsageEvent::Entered(keys))
    }

    /// The pieces as they are painted now, for a glide to move.
    fn glide_from(&self) -> Vec<Slice> {
        self.rings.as_ref().map_or_else(Vec::new, |r| self.slices(&r.of.3, &[]))
    }

    /// Another folder: its own rows and hues.
    fn start_over(&mut self) {
        (self.unfolded, self.places.first) = (false, 0);
        self.slots.clear();
    }

    fn unfold(&mut self) {
        let first = self.rows.len().saturating_sub(1);
        self.unfolded = true;
        self.list_rows();
        self.chosen = self.rows.get(first).map(|&n| vec![n]);
        self.follow = true;
    }

    /// The pieces to paint, with the one `lit` leads to standing out and the way to it lit.
    fn slices(&self, colours: &Colours, lit: &[u32]) -> Vec<Slice> {
        let white = Color::rgb(255, 255, 255);
        // what has no arc of its own lies among the smaller ones beside it
        let hidden = !self.arcs.iter().any(|a| a.path == lit);
        self.arcs
            .iter()
            .map(|arc| {
                let mut piece = &self.middle;
                let mut id = DefaultHasher::new();
                let mut top = None;
                for &n in &arc.path {
                    let below = piece.below.get(n as usize);
                    below.map_or(u64::MAX, |p| p.key).hash(&mut id);
                    n.eq(&GATHERED).hash(&mut id);
                    let Some(below) = below else { break };
                    top.get_or_insert(below.key);
                    piece = below;
                }
                let slot = top.and_then(|key| self.slots.get(&key)).copied();
                let mut colour = match slot {
                    Some(slot) if arc.smaller == 0 => hue(&colours.hues, slot, colours.dull),
                    _ if arc.smaller > 0 => colours.dull.mix(colours.ground, 0.35),
                    _ => colours.dull,
                };
                colour = colour.mix(colours.ground, 0.13 * arc.ring as f32);
                if arc.path.last().is_some_and(|n| n % 2 == 1) && arc.ring > 0 {
                    colour = colour.mix(colours.ground, 0.18);
                }
                let parent = arc.path.len() - 1;
                let holds = hidden
                    && arc.smaller > 0
                    && lit.len() == arc.path.len()
                    && lit[..parent] == arc.path[..parent];
                let chosen = !lit.is_empty() && (arc.path == lit || holds);
                if chosen {
                    colour = colour.mix(white, 0.25);
                } else if lit.starts_with(&arc.path) {
                    colour = colour.mix(white, 0.12);
                } else if !lit.is_empty() && !arc.path.starts_with(lit) {
                    colour = colour.mix(colours.ground, 0.38);
                }
                Slice {
                    id: id.finish(),
                    ring: arc.ring,
                    from: arc.from,
                    to: arc.to,
                    colour: [colour.r(), colour.g(), colour.b()],
                    grow: f32::from(u8::from(chosen)),
                    edge: f32::from(u8::from(chosen)),
                }
            })
            .collect()
    }

    fn switch(&mut self) {
        self.rings = None;
        self.blocks = !self.blocks;
    }

    /// The way to what stands out: what is pointed at, or the row the keys are on. Empty
    /// where nothing does.
    fn lit(&self) -> Vec<u32> {
        let pointed = self.pointed.clone().filter(|p| !p.is_empty());
        pointed.or_else(|| self.chosen.clone()).unwrap_or_default()
    }

    /// The list's row of the piece the keys are on, or of the folder it is in.
    fn row(&self) -> Option<usize> {
        let top = self.chosen.as_ref()?[0];
        self.rows.iter().position(|&n| n == top)
    }

    /// Moves the keys' place `by` pieces along those beside it.
    fn step(&mut self, by: isize) {
        let Some(mut path) = self.chosen.take() else {
            self.chosen = self.rows.first().map(|&n| vec![n]);
            return;
        };
        let last = path.len() - 1;
        let beside = match last {
            0 => self.rows.len(),
            _ => self.middle.get(&path[..last]).map_or(0, |p| p.below.len()),
        };
        let now = match last {
            0 => self.rows.iter().position(|&n| n == path[0]).unwrap_or(0),
            _ => path[last] as usize,
        };
        let next = (now as isize).saturating_add(by).clamp(0, beside.saturating_sub(1) as isize);
        path[last] = match last {
            0 => self.rows.get(next as usize).copied().unwrap_or(0),
            _ => next as u32,
        };
        self.chosen = Some(path);
    }

    /// One ring further out: the largest piece of the chosen one, if it has an arc.
    fn outwards(&mut self) -> bool {
        let Some(mut path) = self.chosen.clone() else { return false };
        path.push(0);
        let drawn = self.arcs.iter().any(|a| a.path == path);
        if drawn {
            self.chosen = Some(path);
        }
        drawn
    }

    /// What is to be said of the piece `lit` leads to.
    fn about(&self, lit: &[u32]) -> Option<About> {
        if lit.is_empty() {
            return None;
        }
        if let Some(a) = self.arcs.iter().find(|a| a.smaller > 0 && a.path == lit) {
            let name = format!("{} smaller", a.smaller);
            return Some(About { name, size: a.size, files: a.files, note: None });
        }
        if lit == [GATHERED] {
            let (count, size, files) = self.folded();
            let name = format!("{count} more");
            return Some(About { name, size, files, note: None });
        }
        let p = self.middle.get(lit)?;
        Some(About { name: p.name.clone(), size: p.size, files: p.files, note: p.note })
    }

    fn clicked<A: App>(&mut self, cx: &mut Cx<'_, A, UsageEvent>, path: &[u32]) -> bool {
        if let Some(done) = self.enter(path) {
            cx.ui.emit(done);
        }
        cx.ui.repaint();
        true
    }

    /// The way from the middle to what lies at a cell, and at the pixel where one is known.
    fn hit(&self, at: Point, pixel: Option<(f64, f64)>) -> Option<Vec<u32>> {
        let Places { chart, list, first, cell } = self.places;
        if list.contains(at.x, at.y) {
            let row = first + (at.y - list.y) as usize;
            return self.rows.get(row).map(|&n| vec![n]);
        }
        if !chart.contains(at.x, at.y) {
            return None;
        }
        if let Some(rings) = &self.rings {
            let dial = rings.dial();
            let (x, y) = pixel.unwrap_or_else(|| {
                let half = |n: i32| f64::from(n) + 0.5;
                (half(at.x - chart.x) * f64::from(cell.w), half(at.y - chart.y) * f64::from(cell.h))
            });
            if dial.in_middle(x, y) {
                return Some(Vec::new());
            }
            let (ring, turn) = dial.at(x, y)?;
            return under(&self.arcs, ring, turn).map(|n| self.arcs[n].path.clone());
        }
        let sizes: Vec<u64> = self.middle.below.iter().map(|p| p.size).collect();
        let tiles = squarify(&sizes, chart);
        tiles.iter().position(|t| t.contains(at.x, at.y)).map(|n| vec![n as u32])
    }

    fn on_switch<A: App>(&self, cx: &Cx<'_, A, UsageEvent>, event: &MouseEvent) -> bool {
        let rect = cx.ui.rect();
        let switch = switch_at(Size::new(rect.w, rect.h));
        self.pictures && switch.contains(event.x - rect.x, event.y - rect.y)
    }

    fn pointer<'a, A: App>(
        &self,
        cx: &Cx<'a, A, UsageEvent>,
        event: &MouseEvent,
    ) -> Option<Vec<u32>> {
        let rect = cx.ui.rect();
        let Places { chart, cell, .. } = self.places;
        let pixel = (event.px >= 0 && cell.w > 0).then(|| {
            let x = event.px - (rect.x + chart.x) * cell.w;
            let y = event.py - (rect.y + chart.y) * cell.h;
            (f64::from(x) + 0.5, f64::from(y) + 0.5)
        });
        self.hit(Point::new(event.x - rect.x, event.y - rect.y), pixel)
    }

    fn places(&self, size: Size, cell: Size, pictures: bool) -> Places {
        let body = Rect::new(2, 2, size.w - 4, size.h - 4);
        let wide = if pictures {
            // as wide as it is tall, in pixels
            (body.h * cell.h / cell.w.max(1)).min(body.w * 55 / 100)
        } else {
            body.w * 55 / 100
        };
        let chart = if body.w >= 60 {
            Rect::new(body.x, body.y, wide, body.h)
        } else {
            Rect::new(body.x, body.y, 0, 0)
        };
        let left = if chart.w > 0 { chart.w + 3 } else { 0 };
        let list = Rect::new(body.x + left, body.y, body.w - left, body.h);
        let rows = list.h.max(1) as usize;
        let mut first = self.places.first.min(self.rows.len().saturating_sub(rows));
        if self.follow {
            let chosen = self.row().unwrap_or(0);
            first = first.min(chosen).max((chosen + 1).saturating_sub(rows));
        }
        Places { chart, list, first, cell }
    }
}

struct About {
    name: String,
    size: u64,
    files: u64,
    note: Option<&'static str>,
}

fn share_text(share: f64) -> String {
    if share > 0.0 && share < TINY {
        "<0.1 %".to_owned()
    } else {
        format!("{:.1} %", share * 100.0)
    }
}

fn files_text(files: u64) -> String {
    format!("{} {}", count_text(files), if files == 1 { "file" } else { "files" })
}

/// Puts the pieces of `new` where `old` had them; what it did not have comes after.
fn keep_order(new: &mut Piece, old: &Piece) {
    let was: HashMap<u64, usize> = old.below.iter().enumerate().map(|(n, p)| (p.key, n)).collect();
    // the gathered ones stay last
    new.below.sort_by_key(|p| (p.smaller > 0, was.get(&p.key).copied().unwrap_or(usize::MAX)));
    for below in &mut new.below {
        if let Some(&n) = was.get(&below.key) {
            keep_order(below, &old.below[n]);
        }
    }
}

/// Where "rings  blocks" stands in the title row.
fn switch_at(size: Size) -> Rect {
    Rect::new(size.w - 15, 0, 13, 1)
}

/// The cells of the chart that the middle's two lines may touch: the picture is left out there.
fn hole(chart: Rect, wide: i32) -> Rect {
    let x = f64::from(chart.x) + f64::from(chart.w - wide) / 2.0;
    let y = f64::from(chart.y) + f64::from(chart.h) / 2.0 - 1.0;
    let (left, top) = (x.floor() as i32, y.floor() as i32);
    let right = (x + f64::from(wide)).ceil() as i32;
    Rect::new(left, top, right - left, (y + 2.0).ceil() as i32 - top)
}

/// One of the middle's lines, centred on the circle to less than a cell; `row` counts from
/// the middle. Answers the cells it is in.
fn label(
    canvas: &mut Canvas<'_>,
    chart: Rect,
    row: f32,
    line: &str,
    wide: i32,
    style: TextStyle,
) -> Rect {
    let mut used = 0;
    let line: String = line
        .chars()
        .take_while(|&c| {
            used += width::of(c);
            used <= wide
        })
        .collect();
    let middle = |from: i32, length: i32| from as f32 + length as f32 / 2.0;
    let at = [middle(chart.x, chart.w), middle(chart.y, chart.h) + row];
    canvas.free_text(at, &line, style, Anchor::Middle)
}

/// The way down `tree` along `keys`, as far as they are still there.
fn find(tree: &Piece, keys: &[u64]) -> Vec<u32> {
    let mut piece = tree;
    let mut path = Vec::new();
    for &key in keys {
        let Some(n) = piece.below.iter().position(|p| p.key == key) else { break };
        path.push(n as u32);
        piece = &piece.below[n];
    }
    path
}

fn columns(text: &str) -> i32 {
    text.chars().map(width::of).sum()
}

/// The colour of the middle's piece `n`: each of the largest its own, the rest all `other`.
fn hue(hues: &[Color], n: usize, other: Color) -> Color {
    hues.get(n).copied().unwrap_or(other)
}

/// The hues the largest pieces of the middle take.
fn palette(theme: &qxtui::core::theme::Theme) -> Vec<Color> {
    use TokenKind as K;
    let mut hues = Vec::new();
    for kind in [K::Function, K::Keyword, K::Number, K::Type, K::String, K::Property] {
        let hue = theme.syntax_color(kind).to_rgb();
        if !hues.contains(&hue) && hue != theme.text.to_rgb() {
            hues.push(hue);
        }
    }
    if hues.is_empty() {
        hues.push(theme.accent.to_rgb());
    }
    hues
}

fn ground(panel: Color) -> Color {
    if panel.is_default() { Color::rgb(18, 18, 18) } else { panel.to_rgb() }
}

pub(super) fn size_text(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 999.5 && unit < 5 {
        size /= 1000.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && size < 9.95);
    format!("{size:.digits$} {}", ["B", "kB", "MB", "GB", "TB", "PB"][unit])
}

fn count_text(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// `share` of `columns` cells as blocks, to an eighth of a cell.
fn bar(share: f64, columns: i32) -> String {
    let eighths = (share * f64::from(columns) * 8.0).round().max(1.0) as usize;
    let mut bar = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        bar.push(['▏', '▎', '▍', '▌', '▋', '▊', '▉'][eighths % 8 - 1]);
    }
    bar
}

impl<A: App> Widget<A> for UsageView {
    type Event = UsageEvent;

    fn flags(&self) -> Flags {
        Flags { focusable: true, takes_right_button: true, ..Flags::default() }
    }

    fn watch(&self, cx: &View<'_, A>) -> u64 {
        let graphics = cx.graphics();
        let colors = u64::from(graphics.colors == Colors::Full);
        colors | (graphics.cell.w as u64) << 1 | (graphics.cell.h as u64) << 20
    }

    fn prepare(&mut self, cx: &mut Cx<'_, A, UsageEvent>) {
        let full = cx.ui.pictures_can().colors == Colors::Full;
        let cell = cx.ui.cell_pixels();
        let rect = cx.ui.rect();
        self.pictures = full && cell.w > 0 && cell.h > 0;
        let rings = self.pictures && !self.blocks;
        self.places = self.places(Size::new(rect.w, rect.h), cell, rings);
        self.follow = false;
        let chart = self.places.chart;
        if !rings || chart.w <= 0 || chart.h <= 0 {
            self.rings = None;
            return;
        }
        let dial = Dial::fit(chart.w * cell.w, chart.h * cell.h);
        let theme = cx.ui.theme();
        let (hues, ground, dull) = (palette(theme), ground(theme.panel_bg), theme.dim.to_rgb());
        let colours = Colours { hues, ground, dull };
        let lit = self.lit();
        let way = self.wanted.take();
        let of = (self.version, lit.clone(), dial, colours.clone());
        if way.is_none() && self.rings.as_ref().is_some_and(|r| r.of == of) {
            return;
        }
        let shown = self.slices(&colours, &lit);
        let Some(mut rings) = self.rings.take() else {
            let (video, frames) = cx.ui.video(Size::new(dial.width, dial.height), Format::Rgba);
            let painter = Painter::start(frames, shown.clone(), dial);
            self.rings = Some(Rings { video, painter, shown, of });
            return;
        };
        let change = match way {
            Some(way) => Change::Zoom(way),
            None => Change::Over(if rings.of.0 != of.0 { GROW } else { LIGHT }),
        };
        rings.painter.show(shown.clone(), dial, change);
        (rings.shown, rings.of) = (shown, of);
        self.rings = Some(rings);
    }

    fn paint(&mut self, _cx: &View<'_, A>, canvas: &mut Canvas<'_>) {
        let theme = canvas.theme();
        let (text, dim, title, panel) = (theme.text, theme.dim, theme.title, theme.panel_bg);
        let dull = dim.to_rgb();
        let hues = palette(theme);
        let ground = ground(panel);
        let plain = |fg| TextStyle { fg, bg: panel, bold: false };
        let strong = |fg| TextStyle { fg, bg: panel, bold: true };
        canvas.fill(panel);
        let size = canvas.size();
        let Places { chart, list, first, .. } = self.places;
        let middle = &self.middle;
        let total = middle.size.max(1) as f64;

        let mut way = self.root.clone();
        for (_, name) in &self.way {
            way.push_str(" › ");
            way.push_str(name);
        }
        canvas.text(2, 0, &way, strong(title));
        let mut sum = format!("{}  ·  {} files", size_text(middle.size), count_text(middle.files));
        if self.left > 0 {
            sum = format!("counting, {} folders to go  ·  {sum}", count_text(self.left.into()));
        }
        let mut right = 2;
        if self.pictures {
            let switch = switch_at(size);
            let style = |on: bool| if on { strong(title) } else { plain(dim) };
            canvas.text(switch.x, 0, "rings", style(!self.blocks));
            canvas.text(switch.x + 7, 0, "blocks", style(self.blocks));
            right = size.w - switch.x + 4;
        }
        canvas.text_right(0, &sum, plain(dim), right);

        let pointed_top = self.pointed.as_ref().and_then(|p| p.first()).copied();
        let lit = self.lit();
        let about = self.about(&lit);
        match &self.rings {
            Some(rings) if chart.w > 0 => {
                let wide = ((rings.dial().middle * 1.7) as i32 / self.places.cell.w).max(4);
                let hole = hole(chart, wide);
                let below = hole.y + hole.h;
                let after = hole.x + hole.w;
                for clip in [
                    Rect::new(chart.x, chart.y, chart.w, hole.y - chart.y),
                    Rect::new(chart.x, below, chart.w, chart.y + chart.h - below),
                    Rect::new(chart.x, hole.y, hole.x - chart.x, hole.h),
                    Rect::new(after, hole.y, chart.x + chart.w - after, hole.h),
                ] {
                    canvas.picture(chart, rings.video.id(), clip, panel);
                }
                // the middle tells of what is pointed at
                let (name, bytes) = match &about {
                    Some(a) if self.pointed.is_some() => (&a.name, a.size),
                    _ => (&middle.name, middle.size),
                };
                label(canvas, chart, -1.0, name, wide, plain(dim));
                label(canvas, chart, 0.0, &size_text(bytes), wide, strong(text));
            }
            _ => {
                let sizes: Vec<u64> = middle.below.iter().map(|p| p.size).collect();
                for (n, tile) in squarify(&sizes, chart).into_iter().enumerate() {
                    let piece = &middle.below[n];
                    let here = lit.first() == Some(&(n as u32));
                    let slot = self.slots.get(&piece.key).copied();
                    let hue = slot.map_or(dull, |slot| hue(&hues, slot, dull));
                    let fill = match () {
                        () if here => hue.mix(Color::rgb(255, 255, 255), 0.25),
                        () if !lit.is_empty() => hue.mix(ground, 0.38),
                        () => hue,
                    };
                    // a column of the ground between two tiles
                    let tile = Rect::new(tile.x, tile.y, tile.w - 1, tile.h);
                    if tile.w <= 0 || tile.h <= 0 {
                        continue;
                    }
                    canvas.fill_rect(tile, fill);
                    let ink = canvas.ink_on(fill);
                    let on = |bold| TextStyle { fg: ink, bg: fill, bold };
                    if tile.w >= 4 {
                        canvas.text_fit(tile.x + 1, tile.y, tile.w - 2, &piece.name, on(true));
                    }
                    if tile.h >= 2 && tile.w >= 8 {
                        canvas.text_fit(
                            tile.x + 1,
                            tile.y + 1,
                            tile.w - 2,
                            &size_text(piece.size),
                            on(false),
                        );
                    }
                    let inside = Rect::new(tile.x + 1, tile.y + 3, tile.w - 1, tile.h - 3);
                    if inside.w >= 10 && inside.h >= 3 {
                        let sizes: Vec<u64> = piece.below.iter().map(|p| p.size).collect();
                        for (m, small) in squarify(&sizes, inside).into_iter().enumerate() {
                            let small = Rect::new(small.x, small.y, small.w - 1, small.h);
                            if small.w <= 0 || small.h <= 0 {
                                continue;
                            }
                            let shade = fill.mix(ground, if m % 2 == 0 { 0.35 } else { 0.55 });
                            canvas.fill_rect(small, shade);
                            if small.w >= 6 {
                                let style =
                                    TextStyle { fg: canvas.ink_on(shade), bg: shade, bold: false };
                                canvas.text_fit(
                                    small.x + 1,
                                    small.y,
                                    small.w - 2,
                                    &piece.below[m].name,
                                    style,
                                );
                            }
                        }
                    }
                }
            }
        }

        // name, bar, size, share
        let tail = 9 + 7;
        // the largest has the whole bar; the shares are written beside it
        let largest = middle.below.iter().map(|p| p.size).max().unwrap_or(1).max(1) as f64;
        let shown = || self.rows.iter().skip(first).take(list.h.max(0) as usize);
        let piece = |n: u32| middle.below.get(n as usize);
        // a name that would be cut takes the bar's room
        let longest = shown().filter_map(|&n| piece(n)).map(|p| columns(&p.name) + 1).max();
        let bar_wide = (list.w - 3 - tail - longest.unwrap_or(0)).min(14);
        let bar_wide = if bar_wide < 4 { 0 } else { bar_wide };
        let name_wide = list.w - 2 - tail - bar_wide - 1;
        for (row, &n) in shown().enumerate() {
            let y = list.y + row as i32;
            let top = self.row().and_then(|row| self.rows.get(row));
            let here = top == Some(&n) || pointed_top == Some(n);
            let back = if here { ground.mix(Color::rgb(255, 255, 255), 0.12) } else { panel };
            let on = |fg, bold| TextStyle { fg, bg: back, bold };
            if here {
                canvas.fill_rect(Rect::new(list.x, y, list.w, 1), back);
            }
            let (name, size, hue) = match piece(n) {
                Some(p) => {
                    let slot = self.slots.get(&p.key).copied();
                    let hue = slot.map_or(dull, |slot| hue(&hues, slot, dull));
                    let name = if p.folder { format!("{}/", p.name) } else { p.name.clone() };
                    (name, p.size, hue)
                }
                None => {
                    let (count, size, _) = self.folded();
                    (format!("{} more, each under 0.1 %", count_text(count as u64)), size, dull)
                }
            };
            canvas.text(list.x, y, "▌", on(hue, false));
            canvas.text_fit(list.x + 2, y, name_wide, &name, on(text, here));
            let mut x = list.x + 2 + name_wide + 1;
            if bar_wide > 0 && piece(n).is_some() {
                canvas.text(x, y, &bar(size as f64 / largest, bar_wide - 1), on(hue, false));
            }
            x += bar_wide;
            canvas.text(x, y, &format!("{:>8}", size_text(size)), on(text, false));
            canvas.text(
                x + 9,
                y,
                &format!("{:>7}", share_text(size as f64 / total)),
                on(dim, false),
            );
        }

        if middle.below.is_empty() {
            let why = match middle.note {
                Some(note) => note,
                None if self.left > 0 => "counting",
                None => "nothing here",
            };
            canvas.text_fit(list.x, list.y, list.w, why, plain(dim));
        }
        let mut used = 0;
        if let Some(a) = &about {
            let mut line = format!(
                "{}  ·  {}  ·  {}  ·  {}",
                a.name,
                size_text(a.size),
                share_text(a.size as f64 / total),
                files_text(a.files),
            );
            if let Some(note) = a.note {
                line.push_str("  ·  ");
                line.push_str(note);
            }
            used = columns(&line) + 2;
            canvas.text_fit(2, size.h - 1, size.w - 4, &line, plain(text));
        }
        // a card at the pointer
        if let (Some(a), Some(at)) = (&about, self.pointer)
            && self.pointed.is_some()
            && chart.contains(at.x, at.y)
        {
            let mut lines = vec![
                a.name.clone(),
                format!("{}  ·  {}", size_text(a.size), share_text(a.size as f64 / total)),
                files_text(a.files),
            ];
            lines.extend(a.note.map(str::to_owned));
            let wide = lines.iter().map(|l| columns(l)).max().unwrap_or(0).min(40) + 2;
            let high = lines.len() as i32;
            let x = if at.x + 2 + wide <= size.w { at.x + 2 } else { (at.x - wide - 1).max(0) };
            let y = if at.y + 1 + high < size.h { at.y + 1 } else { (at.y - high).max(0) };
            let back = ground.mix(Color::rgb(255, 255, 255), 0.14);
            canvas.fill_rect(Rect::new(x, y, wide, high), back);
            for (n, line) in lines.iter().enumerate() {
                let style =
                    TextStyle { fg: if n == 0 { title } else { text }, bg: back, bold: n == 0 };
                canvas.text_fit(x + 1, y + n as i32, wide - 2, line, style);
            }
        }
        let keys = if self.pictures {
            "Enter in · Backspace out · t rings or blocks"
        } else {
            "Enter in · Backspace out"
        };
        // the keys give way to what is said about a piece
        if used + columns(keys) <= size.w - 4 {
            canvas.text_right(size.h - 1, keys, plain(dim), 2);
        }
    }

    fn key(&mut self, cx: &mut Cx<'_, A, UsageEvent>, key: &KeyEvent) -> bool {
        // those are the app's
        if key.ctrl || key.alt {
            return false;
        }
        let page = self.places.list.h.max(1) as isize;
        let done = match key.key {
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                self.step(match key.key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -page,
                    Key::PageDown => page,
                    Key::Home => isize::MIN,
                    _ => isize::MAX,
                });
                None
            }
            // outwards ring by ring; past the last one, into the folder
            Key::Right if self.chosen.is_none() => {
                self.step(0);
                None
            }
            Key::Right if self.outwards() => None,
            Key::Right | Key::Enter => {
                let path = self.chosen.clone().unwrap_or_else(|| vec![0]);
                self.enter(&path)
            }
            Key::Left if self.chosen.as_ref().is_some_and(|p| p.len() > 1) => {
                self.chosen.as_mut().and_then(Vec::pop);
                None
            }
            Key::Left | Key::Backspace => self.leave(),
            Key::Char if key.ch == 't' && self.pictures => {
                self.switch();
                None
            }
            _ => return false,
        };
        if let Some(event) = done {
            cx.ui.emit(event);
        }
        (self.pointed, self.follow) = (None, true);
        true
    }

    fn mouse(&mut self, cx: &mut Cx<'_, A, UsageEvent>, event: &MouseEvent) -> bool {
        let pointed = self.pointer(cx, event);
        match event.kind {
            MouseKind::Motion => {
                let rect = cx.ui.rect();
                let at = Some(Point::new(event.x - rect.x, event.y - rect.y));
                // the card goes with the pointer
                if pointed != self.pointed || (pointed.is_some() && at != self.pointer) {
                    (self.pointed, self.pointer) = (pointed, at);
                    cx.ui.repaint();
                }
            }
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let rows = self.places.list.h.max(1) as usize;
                let last = self.rows.len().saturating_sub(rows);
                self.places.first = match event.kind {
                    MouseKind::WheelUp => self.places.first.saturating_sub(3),
                    _ => (self.places.first + 3).min(last),
                };
                // the pointer is over another row now
                self.pointed = self.pointer(cx, event);
                cx.ui.repaint();
            }
            MouseKind::Press if event.button == 0 && self.on_switch(cx, event) => {
                self.switch();
                cx.ui.repaint();
            }
            MouseKind::Press if event.button == 0 => {
                let done = match pointed {
                    Some(path) if path.is_empty() => self.leave(),
                    // the smaller ones are listed in the folder they are in
                    Some(mut path) if path.last() == Some(&GATHERED) => {
                        path.pop();
                        match path.is_empty() {
                            true if self.rows.last() == Some(&GATHERED) => self.unfold(),
                            true => {}
                            false => return self.clicked(cx, &path),
                        }
                        cx.ui.repaint();
                        None
                    }
                    // a click on a file chooses it; only Enter opens one
                    Some(path) if self.middle.get(&path).is_some_and(|p| !p.folder) => {
                        self.chosen = Some(path);
                        cx.ui.repaint();
                        None
                    }
                    Some(path) => return self.clicked(cx, &path),
                    None => return false,
                };
                if let Some(done) = done {
                    cx.ui.emit(done);
                }
            }
            MouseKind::Press if event.button == 2 => {
                let piece = |p: &Vec<u32>| self.middle.get(p).is_some_and(|x| x.smaller == 0);
                let Some(path) = pointed.filter(|p| !p.is_empty() && piece(p)) else {
                    return false;
                };
                let keys = self.keys(&path);
                cx.ui.emit(UsageEvent::Menu(keys, Point::new(event.x, event.y)));
            }
            _ => return false,
        }
        true
    }

    fn pointer_left(&mut self, cx: &mut Cx<'_, A, UsageEvent>, _to: qxtui::core::WidgetId) {
        if self.pointed.take().is_some() {
            self.pointer = None;
            cx.ui.repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl App for Nothing {
        type Msg = ();

        fn update(&mut self, _ui: &mut qxtui::core::Ui<Self>, _msg: ()) {}
    }

    struct Labels {
        chart: Rect,
        name: &'static str,
        cells: Rect,
    }

    impl Widget<Nothing> for Labels {
        type Event = ();

        fn paint(&mut self, _cx: &View<'_, Nothing>, canvas: &mut Canvas<'_>) {
            self.cells = label(canvas, self.chart, -1.0, self.name, 12, TextStyle::default());
        }
    }

    #[test]
    fn the_middles_name_is_never_more_than_half_a_cell_off_the_circle() {
        for chart in [Rect::new(2, 2, 40, 20), Rect::new(2, 2, 41, 21)] {
            for (name, columns) in [("home", 4), ("Games", 5), ("写真", 4), ("写真a", 5)] {
                let mut ui = qxtui::core::Ui::new(60, 30);
                let id = ui.root(Labels { chart, name, cells: Rect::default() });
                ui.frame(&mut Nothing, &mut Vec::new());
                let cells = ui.get(id).map_or(Rect::default(), |w| w.cells);
                assert_eq!(cells.w, columns, "{name}");
                let off = |at: i32, len: i32, of: i32, within: i32| {
                    (f64::from(at) + f64::from(len) / 2.0 - f64::from(of) - f64::from(within) / 2.0)
                        .abs()
                };
                assert!(off(cells.x, cells.w, chart.x, chart.w) <= 0.5, "{name} {chart:?}");
                // two lines, the upper one a row above the middle
                assert!(off(cells.y, 2, chart.y, chart.h) <= 0.5, "{name} {chart:?}");
                let hole = hole(chart, 12);
                assert!(hole.x <= cells.x && cells.x + cells.w <= hole.x + hole.w);
                assert!(hole.y <= cells.y && cells.y < hole.y + hole.h);
            }
        }
    }

    #[test]
    fn going_in_and_out_asks_the_source_and_keeps_the_row_it_came_from() {
        let file = |n: &str, size| Piece::file(n, size);
        let inner = Piece::folder("in", vec![file("a", 5), file("b", 3)]);
        let tree = Piece::folder("r", vec![file("big", 17), inner]);
        let mut view = UsageView::of(tree);
        assert_eq!(view.enter(&[1]), Some(UsageEvent::Entered(vec![1])));
        assert_eq!(view.middle.name, "in");
        assert_eq!(view.enter(&[0]), Some(UsageEvent::Opened(vec![1, 0])));
        assert_eq!(view.leave(), Some(UsageEvent::Entered(vec![])));
        assert_eq!((view.middle.name.as_str(), view.row()), ("r", Some(1)));
        assert_eq!(view.leave(), None);
    }

    #[test]
    fn a_folder_that_is_gone_gives_way_to_the_one_above_it() {
        let there = std::rc::Rc::new(std::cell::Cell::new(true));
        let source = there.clone();
        let mut view = UsageView::new(Box::new(move |keys| {
            let inner = Piece::folder("in", vec![Piece::file("a", 1)]);
            match keys.len() {
                0 => Some(Piece::folder("r", vec![inner])),
                _ => source.get().then_some(inner),
            }
        }));
        view.enter(&[0]);
        there.set(false);
        view.refresh(0);
        assert_eq!((view.middle.name.as_str(), view.way.len()), ("r", 0));
    }

    #[test]
    fn sizes_and_counts_read_well() {
        let sizes = [0, 999, 1000, 4_200_000, 213_400_000_000].map(size_text);
        assert_eq!(sizes, ["0 B", "999 B", "1.0 kB", "4.2 MB", "213 GB"]);
        assert_eq!(count_text(1_234_567), "1 234 567");
        assert_eq!(bar(0.5, 3), "█▌");
    }

    #[test]
    fn the_keys_walk_around_and_between_the_rings() {
        let file = |n: &str, size| Piece::file(n, size);
        let inner = Piece::folder("in", vec![file("a", 50), file("b", 30)]);
        let mut view = UsageView::of(Piece::folder("r", vec![inner, file("big", 20)]));
        view.step(1);
        assert_eq!(view.chosen, Some(vec![0]), "the first press only shows where the keys are");
        assert!(view.outwards());
        view.step(1);
        assert_eq!(view.chosen, Some(vec![0, 1]));
        assert!(!view.outwards(), "a file has nothing further out");
        view.step(isize::MIN);
        assert_eq!((view.chosen.clone(), view.row()), (Some(vec![0, 0]), Some(0)));
    }

    #[test]
    fn a_folder_with_no_pieces_here_is_gone_into_all_the_same() {
        let empty = Piece::folder("empty", Vec::new());
        let mut view = UsageView::of(Piece::folder("r", vec![empty, Piece::file("a", 1)]));
        let at = view.middle.below.iter().position(|p| p.folder).unwrap() as u32;
        assert_eq!(view.enter(&[at]), Some(UsageEvent::Entered(vec![u64::from(at)])));
    }

    #[test]
    fn the_smallest_share_a_row_that_opens() {
        let mut below = vec![Piece::file("big", 1_000_000)];
        below.extend((0..5).map(|n| Piece::file(format!("tiny-{n}"), 1)));
        let mut view = UsageView::of(Piece::folder("r", below));
        assert_eq!(view.rows, [0, GATHERED]);
        assert_eq!(view.folded(), (5, 5, 5));
        assert_eq!(view.enter(&[GATHERED]), None);
        assert_eq!((view.rows.len(), view.row()), (6, Some(1)));
        let shares = [0.0, 0.0005, 0.001, 0.5].map(share_text);
        assert_eq!(shares, ["0.0 %", "<0.1 %", "0.1 %", "50.0 %"]);
    }

    #[test]
    fn pieces_keep_their_places_until_the_count_is_done() {
        let second = std::rc::Rc::new(std::cell::Cell::new(10));
        let size = second.clone();
        let mut view = UsageView::new(Box::new(move |_| {
            let file = |name: &str, key, size| Piece { key, ..Piece::file(name, size) };
            let below = vec![file("a", 1, 20), file("b", 2, size.get())];
            Some(Piece::folder("r", below))
        }));
        let names =
            |view: &UsageView| view.middle.below.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let hues = view.slots.clone();
        second.set(90);
        view.refresh(1);
        assert_eq!((names(&view), &view.slots), (vec!["a".into(), "b".into()], &hues));
        view.refresh(0);
        assert_eq!(names(&view), ["b", "a"]);
    }
}
