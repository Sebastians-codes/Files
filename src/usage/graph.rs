//! The folder as a web of dots, each as large in area as what it stands for: a folder a ring
//! with a filled middle, a file a plain disc, the smaller ones of a folder together a ring of
//! three dots. A line leads from each folder to what it holds.

use std::collections::{BinaryHeap, HashMap};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use qxtui::anim::{AnimId, Easing, Transition};
use qxtui::core::canvas::Canvas;
use qxtui::core::{App, Cx, Tree};
use qxtui::render::drawing::{Camera, Mark, Marks, Measure, Points};
use qxtui::render::{TextStyle, width};
use qxtui::{Color, Point, Rect};

use super::arcs::{GATHERED, Piece};
use super::web::{Node, Packed, pack};

/// What a drawing of so fine or so coarse dots can show.
struct Grain {
    /// The most dots, but for what is opened, the fewest, and the cells of the chart one takes.
    most: usize,
    fewest: usize,
    cells: usize,
    /// The most of one folder's pieces drawn by themselves: the middle's, and another's.
    of_middle: usize,
    of_folder: usize,
    /// The most folders of the middle drawn by themselves.
    top: usize,
    /// How far a dot reaches on the screen at least, in units, by [`Shape`]: a folder's ring
    /// needs room for the hole inside it.
    least: [f32; 3],
    /// What is left between dots on the screen at least, in units.
    gap: f32,
    /// How far a dot reaches that stands for all there is, in units, with all of it in view.
    radius: f32,
    /// What is left of a dot while another is pointed at.
    rest: f32,
}

/// No limit, with room to be shifted left by what a gathered dot adds.
const ALL: usize = usize::MAX >> 20;
/// The dots one drawing takes, with a line each, and the drawings a screen shows.
const CHUNK: usize = 8_000;
const DRAWINGS: usize = 8;
/// More dots than this are placed beside the window only.
const MANY: usize = 40_000;
/// About the screen's pixels in a unit: smaller dots that share one are drawn as one.
const PIXELS: f32 = 6.0;
/// Where the terminal draws at its pixels.
const FINE: Grain = Grain {
    most: ALL,
    fewest: ALL,
    cells: 1,
    of_middle: ALL,
    of_folder: ALL,
    top: ALL,
    least: [1.2, 0.45, 1.5],
    gap: 1.6,
    radius: 9.0,
    rest: 0.4,
};
/// In braille, where dots near each other run into one cloud.
const COARSE: Grain = Grain {
    most: 48,
    fewest: 20,
    cells: 60,
    of_middle: 10,
    of_folder: 3,
    top: TOP,
    least: [3.6, 1.2, 2.0],
    gap: 2.5,
    radius: 14.0,
    rest: 0.6,
};
/// How many of the largest are named in braille, where zooming in shows little more.
const NAMED: usize = 8;
/// The most folders of the middle drawn by themselves in braille.
const TOP: usize = 16;
/// All of it is never shown nearer than this, however little there is.
const NEAREST_WHOLE: f32 = 2.5;
const MOST_ZOOM: f32 = 12.0;
const WHEEL: f32 = 1.2;
/// A gathered dot seen this large is opened as the wheel comes nearer.
const OPENS: f32 = 10.0;

/// The keys of the view's timer and transitions.
pub(super) const MOVE: u32 = 0;
pub(super) const GLIDE: u32 = 1;
pub(super) const FADE: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    Folder,
    File,
    /// The smaller ones of a folder together.
    Rest,
}

#[derive(Clone, Debug)]
pub(super) struct Dot {
    /// The way to it from the middle; a gathered one's ends in [`GATHERED`].
    pub path: Vec<u32>,
    /// The same for the same piece, whatever is in the middle.
    id: u64,
    parent: u32,
    pub shape: Shape,
    pub size: u64,
    pub files: u64,
    /// How many a gathered one stands for.
    pub smaller: u32,
    name: String,
    /// A folder at the last level shown, with more in it.
    pub more: bool,
}

fn joined(id: u64, key: u64) -> u64 {
    let mut hash = DefaultHasher::new();
    (id, key).hash(&mut hash);
    hash.finish()
}

/// The dots of `middle`, reached by the keys of `way`: the largest first, each folder's own
/// largest and the rest of it in one, until there are enough. `opened` says how often a
/// folder was asked for more.
fn cut(
    middle: &Piece,
    way: &[u64],
    opened: &HashMap<u64, u32>,
    (grain, mut most): (&Grain, usize),
    depth: u32,
) -> Vec<Dot> {
    let shows = |level: usize| depth == 0 || level < depth as usize;
    let dot = |piece: &Piece, path, id, parent, shape| Dot {
        path,
        id,
        parent,
        shape,
        size: piece.size,
        files: piece.files,
        smaller: piece.smaller,
        name: match shape {
            Shape::Folder if !piece.name.ends_with('/') => format!("{}/", piece.name),
            _ => piece.name.clone(),
        },
        more: false,
    };
    let root = way.iter().fold(0, |id, &key| joined(id, key));
    let mut dots = vec![dot(middle, Vec::new(), root, 0, Shape::Folder)];
    // a folder that was opened is cut open however small it is
    let mut open = BinaryHeap::from([(true, middle.size, 0u32, middle)].map(Sized));
    while let Some(Sized((asked, _, at, piece))) = open.pop() {
        if !asked && dots.len() >= most {
            // what there is no room to open says that it holds more, as at the last level
            for Sized((.., left, _)) in open.into_iter().chain([Sized((asked, 0, at, piece))]) {
                dots[left as usize].more = true;
            }
            break;
        }
        let (id, path) = (dots[at as usize].id, dots[at as usize].path.clone());
        let more = opened.get(&id).copied().unwrap_or(0).min(8);
        let cap = if at == 0 { grain.of_middle } else { grain.of_folder } << (2 * more);
        most += (cap - cap.min(grain.of_folder)) * usize::from(more > 0);
        let own: Vec<(u32, &Piece)> =
            (0..).zip(&piece.below).filter(|(_, p)| p.smaller == 0).collect();
        let mut rest = Piece::default();
        for gathered in piece.below.iter().filter(|p| p.smaller > 0) {
            rest.size += gathered.size;
            rest.files += gathered.files;
            rest.smaller += gathered.smaller;
        }
        // the middle's folders are counted by themselves, whatever the grain shows of files
        let (mut folders, mut files) = match at {
            0 => own.into_iter().partition(|(_, p)| p.folder),
            _ => (Vec::new(), own),
        };
        for (kind, cap) in [(&mut folders, grain.top << (2 * more)), (&mut files, cap)] {
            // one left over alone is drawn as itself, not as "1 smaller"
            if kind.len() > cap + usize::from(rest.smaller == 0) {
                kind.select_nth_unstable_by(cap, |a, b| b.1.size.cmp(&a.1.size));
                for (_, p) in kind.drain(cap..) {
                    rest.size += p.size;
                    rest.files += p.files;
                    rest.smaller += 1;
                }
            }
        }
        let mut own = folders;
        own.append(&mut files);
        own.sort_by_key(|&(n, _)| n);
        for (n, below) in own {
            let Ok(number) = u32::try_from(dots.len()) else { return dots };
            let mut path = path.clone();
            path.push(n);
            let shape = if below.folder { Shape::Folder } else { Shape::File };
            let id = joined(id, below.key);
            let inside = shows(path.len());
            let holds = below.files > 0 || below.folders > 0 || !below.below.is_empty();
            let more = shape == Shape::Folder && holds && (!inside || below.below.is_empty());
            dots.push(Dot { more, ..dot(below, path, id, at, shape) });
            if inside && !below.below.is_empty() {
                open.push(Sized((opened.contains_key(&id), below.size, number, below)));
            }
        }
        if rest.smaller > 0 {
            rest.name = format!("{} smaller", super::view::count_text(rest.smaller.into()));
            let mut path = path.clone();
            path.push(GATHERED);
            dots.push(dot(&rest, path, joined(id, u64::MAX), at, Shape::Rest));
        }
    }
    dots
}

/// A folder waiting to be cut open, ordered by whether it was asked for and by its size.
struct Sized<'a>((bool, u64, u32, &'a Piece));

impl PartialEq for Sized<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Sized<'_> {}

impl PartialOrd for Sized<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Sized<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let key = |s: &Self| (s.0.0, s.0.1, std::cmp::Reverse(s.0.2));
        key(self).cmp(&key(other))
    }
}

/// The colours the graph is drawn in; `of` is each dot's own.
pub(super) struct Inks {
    /// What text stands on, which may be see-through, and the colour to paint it over with.
    pub panel: Color,
    pub ground: Color,
    pub text: Color,
    pub dim: Color,
    pub title: Color,
    pub accent: Color,
    pub faint: Color,
    pub of: Vec<Color>,
}

/// What a press took hold of, and where.
#[derive(Clone, Copy)]
struct Press {
    dot: Option<u32>,
    at: [f32; 2],
    camera: Camera,
    /// It went far enough to be a drag and no click.
    moved: bool,
}

/// A name and where it goes.
struct Label {
    dot: u32,
    at: Point,
    columns: i32,
    style: TextStyle,
}

/// The part of the line from `a` to `b` that lies in the box from `low` to `high`, as shares of
/// the way.
fn crosses(a: [f32; 2], b: [f32; 2], low: [f32; 2], high: [f32; 2]) -> Option<(f32, f32)> {
    let (mut enters, mut leaves) = (0.0f32, 1.0f32);
    for axis in 0..2 {
        let way = b[axis] - a[axis];
        if way == 0.0 {
            if a[axis] < low[axis] || a[axis] > high[axis] {
                return None;
            }
            continue;
        }
        let [one, two] = [low[axis], high[axis]].map(|side| (side - a[axis]) / way);
        (enters, leaves) = (enters.max(one.min(two)), leaves.min(one.max(two)));
    }
    (enters < leaves).then_some((enters, leaves))
}

/// A dot on the screen: how far it reaches in the drawing, and where it is.
#[derive(Clone, Copy)]
struct Body {
    /// The square root of its part of the whole: as far across as its area asks.
    share: f32,
    radius: f32,
    at: [f32; 2],
    /// Whether the line from its folder reaches it without crossing another.
    lined: bool,
    crowded: bool,
}

/// A line, or what names have left of it.
#[derive(Clone, Copy)]
struct Line {
    /// The place in what is in view of the dot it leads to.
    of: u32,
    ends: [[f32; 2]; 2],
    /// It crosses others.
    faint: bool,
}

/// How wide the lines are.
fn line() -> Measure {
    Measure::zoomed(0.18, 0.9, 3.0)
}

/// Dots on their way to new places, and the camera with them.
struct Shift {
    id: AnimId,
    from: Vec<[f32; 2]>,
    to: Vec<[f32; 2]>,
    camera: Option<[Camera; 2]>,
}

#[derive(Default)]
pub(super) struct Graph {
    pub dots: Vec<Dot>,
    bodies: Vec<Body>,
    /// What is in view, and the lines from each to what holds it.
    seen: Vec<u32>,
    lines: Vec<Line>,
    /// Which dots had a name at the last look: they keep it while they can.
    named: Vec<bool>,
    /// Kept for cutting the lines at the names.
    cut: Vec<Line>,
    /// The pixels that have a dot.
    pixels: Vec<bool>,
    layers: Vec<(Points, Marks)>,
    camera: Option<Camera>,
    /// The chart's size in units, and how high a row is.
    room: [f32; 2],
    row: f32,
    /// How wide a column is, in units.
    column: f32,
    /// The camera moved by the user; until then all of it is to be seen.
    moved: bool,
    /// The count of the middle the dots were cut from.
    version: Option<u64>,
    /// The folders asked for more, and how often.
    opened: HashMap<u64, u32>,
    /// The dots are new and have no places of their own yet.
    loose: bool,
    /// The camera that shows all of it.
    all: Option<Camera>,
    shift: Option<Shift>,
    press: Option<Press>,
    glide: Option<(AnimId, [Camera; 2])>,
    /// The dot all but its own fade for: the pointed one, and the last one while the others
    /// are on their way back.
    near: Option<u32>,
    pointed: Option<u32>,
    fade: f32,
    fading: Option<AnimId>,
    /// Drawn in braille, as the last paint found, and what the dots were cut for.
    coarse: bool,
    cut_coarse: bool,
    /// The levels shown below the middle, 0 for all there are.
    depth: u32,
}

impl Graph {
    /// Cuts the dots anew where the middle changed. What was there keeps its place until the
    /// new ones are found.
    pub(super) fn sync(&mut self, middle: &Piece, way: &[u64], version: u64, cells: usize) {
        if self.version == Some(version) && self.cut_coarse == self.coarse {
            return;
        }
        // another grain is another web
        if self.cut_coarse != self.coarse {
            self.cut_coarse = self.coarse;
            self.dots.clear();
        }
        self.version = Some(version);
        let mut was: HashMap<u64, [f32; 2]> =
            self.dots.iter().zip(&self.bodies).map(|(d, b)| (d.id, b.at)).collect();
        let grain = self.grain();
        let most = (cells / grain.cells).clamp(grain.fewest, grain.most);
        self.dots = cut(middle, way, &self.opened, (grain, most), self.depth);
        (self.press, self.near, self.pointed, self.fade) = (None, None, None, 0.0);
        self.named.clear();
        // what goes to the middle takes the others along, and the camera keeps them in place
        let [x, y] = was.get(&self.dots[0].id).copied().unwrap_or_default();
        was.values_mut().for_each(|at| *at = [at[0] - x, at[1] - y]);
        let held = was.contains_key(&self.dots[0].id);
        if let Some(camera) = &mut self.camera {
            (camera.x, camera.y) = (camera.x + x * camera.zoom, camera.y + y * camera.zoom);
        }
        if !held {
            was.clear();
            (self.camera, self.moved) = (None, false);
        }
        let total = middle.size.max(1) as f64;
        let mut bodies: Vec<Body> = Vec::with_capacity(self.dots.len());
        for dot in &self.dots {
            let mut share = (dot.size as f64 / total).sqrt() as f32;
            // the smaller ones together are three dots, which need no more room than this
            if dot.shape == Shape::Rest {
                share = share.min(0.12);
            }
            let radius = share * grain.radius / self.camera.map_or(1.0, |c| c.zoom);
            // a new one comes out of the folder that holds it
            let by = bodies.get(dot.parent as usize).map(|b: &Body| b.at);
            let at = was.get(&dot.id).copied().or(by).unwrap_or_default();
            bodies.push(Body { share, radius, at, lined: true, crowded: false });
        }
        self.bodies = bodies;
        (self.loose, self.shift) = (true, None);
        self.glide = None;
    }

    /// Which way each folder of the middle stands, the largest at the top and the others on
    /// clockwise, each with room by its size. It goes by the folders and their sizes alone, so
    /// that one is on the same side in braille, in pixels and at any depth.
    fn ways(&self) -> Vec<(usize, f32)> {
        let mut folders: Vec<usize> = (1..self.dots.len())
            .filter(|&n| self.dots[n].parent == 0 && self.dots[n].shape == Shape::Folder)
            .collect();
        folders.sort_by_key(|&n| (std::cmp::Reverse(self.dots[n].size), self.dots[n].id));
        let room = |n: usize| 0.15 + self.bodies[n].share;
        let all: f32 = folders.iter().map(|&n| room(n)).sum();
        let first = folders.first().map_or(0.0, |&n| room(n));
        let mut at = -FRAC_PI_2 - first / all.max(f32::MIN_POSITIVE) * PI;
        folders
            .into_iter()
            .map(|n| {
                let wide = room(n) / all * TAU;
                at += wide;
                (n, at - wide / 2.0)
            })
            .collect()
    }

    /// The places the dots belong at in a chart of this size, and the camera that shows them
    /// all. Dots are sized for the screen, but the room names take does not shrink with them,
    /// so how small the dots must be for all to fit is found by trying.
    fn places(&self) -> (Packed, Vec<f32>, Camera) {
        let grain = self.grain();
        let [w, h] = self.room.map(|side| (side - 6.0).max(1.0));
        let mut scale = 1.0f32;
        let mut found = None;
        let ways = self.ways();
        let pad = |shape| if shape == Shape::Folder { grain.gap * 0.8 } else { 0.0 };
        for _ in 0..if self.dots.len() > 100_000 { 4 } else { 10 } {
            let nodes: Vec<Node> = self
                .dots
                .iter()
                .zip(&self.bodies)
                .map(|(dot, body)| {
                    let least = grain.least[dot.shape as usize] * scale.max(0.6);
                    let radius = (body.share * grain.radius * scale).max(least) + pad(dot.shape);
                    Node { parent: dot.parent, radius, toward: None }
                })
                .collect();
            let mut nodes = nodes;
            for &(n, angle) in &ways {
                nodes[n].toward = Some(angle);
            }
            let packed = pack(&nodes, grain.gap * scale, w / h);
            let drawn: Vec<f32> =
                self.dots.iter().zip(&nodes).map(|(d, n)| n.radius - pad(d.shape)).collect();
            let reach = |axis: usize, sign: f32| {
                let all = packed.at.iter().zip(&drawn).map(|(at, r)| sign * at[axis] + r);
                all.fold(0.1, f32::max)
            };
            let [left, right, top, bottom] =
                [reach(0, -1.0), reach(0, 1.0), reach(1, -1.0), reach(1, 1.0)];
            let fits = (w / (left + right)).min(h / (top + bottom));
            // never nearer than fits, so that nothing of it is cut off
            let radii = drawn;
            let middle = [(right - left) / 2.0, (bottom - top) / 2.0];
            found = Some((packed, radii, middle, fits.min(1.0)));
            scale = (scale * fits.sqrt()).clamp(0.3, NEAREST_WHOLE);
        }
        let (packed, radii, middle, zoom) = found.expect("tried more than once");
        (packed, radii, Camera::with(middle, self.room.map(|side| side / 2.0), zoom))
    }

    /// Puts every dot where it belongs at once.
    pub(super) fn settle(&mut self) {
        let (to, radii, camera) = self.places();
        let found = to.at.into_iter().zip(to.lined).zip(to.crowded).zip(radii);
        for (body, (((at, lined), crowded), radius)) in self.bodies.iter_mut().zip(found) {
            (body.at, body.radius) = (at, radius);
            (body.lined, body.crowded) = (lined, crowded);
        }
        self.all = Some(camera);
        if !self.moved {
            self.camera = Some(camera);
        }
        (self.loose, self.shift) = (false, None);
        self.lay(None);
    }

    /// Learns the chart's size, for a graph made beside the window.
    pub(super) fn measure(&mut self, canvas: &Canvas<'_>, area: Rect) {
        let units = canvas.units();
        if self.dots.is_empty() && area.w > 0 && area.h > 0 {
            self.room = units.of(area.w, area.h);
            (self.row, self.column) = (units.row, units.of(1, 0)[0]);
        }
    }

    /// An empty graph for the same chart, once its size is known.
    pub(super) fn afresh(&self) -> Option<Self> {
        let (room, row, column) = (self.room, self.row, self.column);
        let (coarse, opened, depth) = (self.coarse, self.opened.clone(), self.depth);
        (room[0] > 0.0).then(|| Self {
            room,
            row,
            column,
            coarse,
            opened,
            depth,
            ..Self::default()
        })
    }

    /// Keeps the user's look at `old` where they moved it.
    pub(super) fn take_look(&mut self, old: &Self) {
        if old.moved && !old.dots.is_empty() {
            (self.camera, self.moved) = (old.camera, true);
        }
    }

    /// Says which count of the view's middle these dots are.
    pub(super) fn of(&mut self, version: u64) {
        self.version = Some(version);
    }

    /// Lets the dots go, the chart's size staying.
    pub(super) fn clear(&mut self) {
        if !self.dots.is_empty() {
            let opened = std::mem::take(&mut self.opened);
            let fresh = self.afresh().unwrap_or(Self { depth: self.depth, ..Self::default() });
            *self = Self { opened, ..fresh };
        }
    }

    pub(super) fn set_depth(&mut self, depth: u32) {
        self.depth = depth;
    }

    /// Whether it is drawn in braille, which the next cut takes into account.
    pub(super) fn set_coarse(&mut self, coarse: bool) {
        self.coarse = coarse;
    }

    fn grain(&self) -> &'static Grain {
        if self.cut_coarse { &COARSE } else { &FINE }
    }

    /// Picks the dots that are in view, one to a pixel where they are smaller than that, and
    /// lays the line of each, and of those whose line alone is in view: from the outer edge of
    /// what each dot takes up to the other's, so that no line shows inside a circle.
    fn lay(&mut self, lit: Option<u32>) {
        let camera = self.camera.unwrap_or(Camera::with([0.0; 2], [0.0; 2], 1.0));
        let zoom = camera.zoom;
        let [w, h] = self.room;
        let mut seen = std::mem::take(&mut self.seen);
        let mut pixels = std::mem::take(&mut self.pixels);
        seen.clear();
        pixels.clear();
        let columns = (w * PIXELS) as usize + 1;
        pixels.resize(columns * ((h * PIXELS) as usize + 1), false);
        // the folders first, so that a pixel they share with files is theirs
        for folders in [true, false] {
            for (n, (dot, body)) in self.dots.iter().zip(&self.bodies).enumerate() {
                if (dot.shape == Shape::Folder) != folders {
                    continue;
                }
                let [x, y] = camera.units_of(body.at);
                let radius = self.size(n as u32).at(zoom);
                let inside =
                    x + radius >= 0.0 && x - radius <= w && y + radius >= 0.0 && y - radius <= h;
                let held = || {
                    let by = camera.units_of(self.bodies[dot.parent as usize].at);
                    crosses(by, [x, y], [0.0; 2], [w, h]).is_some()
                };
                if n != 0 && lit != Some(n as u32) {
                    if !inside && !held() {
                        continue;
                    }
                    if inside && radius * PIXELS < 1.0 {
                        let pixel = (y.clamp(0.0, h) * PIXELS) as usize * columns
                            + (x.clamp(0.0, w) * PIXELS) as usize;
                        if std::mem::replace(&mut pixels[pixel], true) {
                            continue;
                        }
                    }
                }
                seen.push(n as u32);
            }
        }
        let most = CHUNK * DRAWINGS;
        if seen.len() > most {
            // more than a screen takes: the folders and the largest
            let key = |&n: &u32| {
                let dot = &self.dots[n as usize];
                (n != 0, dot.shape != Shape::Folder, std::cmp::Reverse(dot.size))
            };
            seen.select_nth_unstable_by_key(most, key);
            seen.truncate(most);
        }
        let mut lines = std::mem::take(&mut self.lines);
        let wide = line().at(zoom) / 2.0;
        // braille's dots are coarse
        let spare = if self.cut_coarse { 0.8 } else { 0.1 };
        let rim = |n: u32| {
            let ring = if lit == Some(n) { 1.8 } else { 0.0 };
            (self.size(n).at(zoom) + ring + wide + spare) / zoom
        };
        lines.clear();
        lines.extend((0..).zip(&seen).filter_map(|(of, &n)| {
            let (dot, body) = (&self.dots[n as usize], &self.bodies[n as usize]);
            if n == 0 {
                return None;
            }
            let by = &self.bodies[dot.parent as usize];
            let [dx, dy] = [body.at[0] - by.at[0], body.at[1] - by.at[1]];
            let far = dx.hypot(dy).max(0.01);
            let from = (rim(dot.parent) / far).min(1.0);
            let to = 1.0 - rim(n) / far;
            // where the two all but touch there is no line to draw: its round ends would show
            let ends = [from, to].map(|t| [by.at[0] + dx * t, by.at[1] + dy * t]);
            (from < to).then_some(Line { of, ends, faint: !body.lined })
        }));
        (self.seen, self.lines, self.pixels) = (seen, lines, pixels);
    }

    /// The dot of the piece `path` leads to, or the gathered one it lies in.
    pub(super) fn dot_of(&self, path: &[u32]) -> Option<u32> {
        let find = |path: &[u32]| self.dots.iter().position(|d| d.path == path);
        let found = find(path).or_else(|| {
            let mut gathered = path.to_vec();
            *gathered.last_mut()? = GATHERED;
            find(&gathered)
        });
        found.filter(|&n| n > 0).map(|n| n as u32)
    }

    fn size(&self, dot: u32) -> Measure {
        let body = &self.bodies[dot as usize];
        let shape = self.dots[dot as usize].shape;
        let radius = body.radius.max(0.1);
        // among many there is no least size: they would run into one lump
        if body.crowded && !self.cut_coarse {
            let part = if shape == Shape::File { 0.5 } else { 0.75 };
            let drawn = radius * part;
            return Measure::zoomed(drawn, (0.14 / drawn).min(200.0), f32::INFINITY);
        }
        let least = self.grain().least[shape as usize];
        Measure::zoomed(radius, (least / radius).min(200.0), f32::INFINITY)
    }

    /// Whether a dot stays while the others fade: the pointed one, what holds it and what lies
    /// in it.
    fn stays(&self, mut dot: u32) -> bool {
        let Some(near) = self.near else { return true };
        let (path, other) = (&self.dots[near as usize].path, &self.dots[dot as usize].path);
        if other.starts_with(path) {
            return true;
        }
        dot = near;
        while dot != 0 {
            dot = self.dots[dot as usize].parent;
            if self.dots[dot as usize].path == *other {
                return true;
            }
        }
        false
    }

    /// The drawings of what is in view, as many as it takes.
    fn mark(&mut self, inks: &Inks, lit: Option<u32>) {
        let zoom = self.camera.map_or(1.0, |c| c.zoom);
        let mut layers = std::mem::take(&mut self.layers);
        layers.resize_with(self.seen.len().div_ceil(CHUNK), Default::default);
        let coarse = self.cut_coarse;
        let left = self.grain().rest;
        let apart = if coarse { 1.0 } else { 0.6 };
        let fade = self.fade;
        let faded = |alpha: f32, stays: bool| {
            // braille leaves out what is fainter than a quarter
            let to = if stays { alpha } else { (alpha * left).max(alpha.min(70.0)) };
            (alpha + (to - alpha) * fade) as u8
        };
        let mut rest = &self.lines[..];
        for (chunk, ((points, marks), seen)) in
            layers.iter_mut().zip(self.seen.chunks(CHUNK)).enumerate()
        {
            let below = ((chunk + 1) * CHUNK) as u32;
            let (lines, after) = rest.split_at(rest.partition_point(|line| line.of < below));
            rest = after;
            let (points, list) = (points.edit(), marks.edit());
            points.clear();
            list.clear();
            points.extend(seen.iter().map(|&n| self.bodies[n as usize].at));
            let stays: Vec<bool> = seen.iter().map(|&n| self.stays(n)).collect();
            // those that cross others first, so that they lie underneath
            for faint in [true, false] {
                for found in lines.iter().filter(|line| line.faint == faint) {
                    let k = found.of as usize % CHUNK;
                    let n = seen[k];
                    let color = inks.of[n as usize].mix(inks.ground, 0.2);
                    // braille has no fainter: what is under a quarter is left out
                    let alpha = match (coarse, faint) {
                        (true, _) => 220.0,
                        (false, false) => 120.0,
                        // a crowd's are so many that they add up
                        (false, true) if self.bodies[n as usize].crowded => 30.0,
                        (false, true) => 60.0,
                    };
                    let alpha = faded(alpha, stays[k]);
                    let end = points.len() as u32;
                    points.extend(found.ends);
                    list.push(Mark { alpha, ..Mark::line(end, end + 1, line(), color) });
                }
            }
            for (k, &n) in seen.iter().enumerate() {
                let at = k as u32;
                let size = self.size(n);
                let seen = size.at(zoom);
                let mut color = inks.of[n as usize];
                if lit == Some(n) {
                    color = color.mix(inks.text, 0.35);
                }
                let alpha = faded(255.0, stays[k]);
                match self.dots[n as usize].shape {
                    Shape::File => list.push(Mark { alpha, ..Mark::disc(at, size, color) }),
                    Shape::Folder => {
                        // thin, with no more than a breath of its colour inside
                        let wide = (seen * 0.14).clamp(0.3, 1.0);
                        let ring = Mark::ring(at, size.plus(-wide / 2.0), wide, color);
                        if !coarse && seen > 1.5 {
                            let alpha = (u16::from(alpha) / 6) as u8;
                            list.push(Mark { alpha, ..Mark::disc(at, size.plus(-wide), color) });
                        }
                        list.push(Mark { alpha, ..ring });
                        // a centre says there is more in it
                        if self.dots[n as usize].more {
                            let core = Measure::fixed(seen * 0.35);
                            list.push(Mark { alpha, ..Mark::disc(at, core, color) });
                        }
                    }
                    Shape::Rest => {
                        // three loose dots in a row: a ring around them would be a folder's
                        let small = if coarse { 0.8 } else { (seen * 0.24).max(0.3) };
                        let small = Measure::fixed(small);
                        let body = &self.bodies[n as usize];
                        let ([x, y], by) = (body.at, body.radius * apart);
                        let beside = points.len() as u32;
                        points.extend([[x - by, y], [x + by, y]]);
                        for at in [at, beside, beside + 1] {
                            list.push(Mark { alpha, ..Mark::disc(at, small, color) });
                        }
                    }
                }
                if lit == Some(n) {
                    list.push(Mark::ring(at, size.plus(1.5), 0.6, inks.accent));
                }
            }
        }
        self.layers = layers;
    }

    /// The camera that shows all of it.
    fn whole(&self) -> Camera {
        // kept from the placing: a great many take seconds to place
        self.all.unwrap_or_else(|| self.places().2)
    }

    /// Takes the chart's size, placing the dots for it where that is quick or not done yet.
    fn shape_to(&mut self, room: [f32; 2]) {
        let first = self.camera.is_none();
        if first || room != self.room {
            let was = std::mem::replace(&mut self.room, room);
            // another shape of chart is another shape of web, but placing a great many again
            // would hold the window: they are only looked at from nearer or further
            if first || self.dots.len() <= MANY || was.iter().any(|&side| side <= 0.0) {
                self.settle();
            } else {
                for camera in self.camera.iter_mut().chain(self.all.iter_mut()) {
                    let by = (room[0] / was[0]).min(room[1] / was[1]);
                    let [x, y] = [0, 1].map(|axis| room[axis] / 2.0);
                    camera.x = x + (camera.x - was[0] / 2.0) * by;
                    camera.y = y + (camera.y - was[1] / 2.0) * by;
                    camera.zoom *= by;
                }
            }
        }
    }

    pub(super) fn paint(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        inks: &Inks,
        lit: Option<u32>,
    ) {
        if self.dots.is_empty() || area.w <= 0 || area.h <= 0 {
            return;
        }
        let units = canvas.units();
        (self.row, self.column) = (units.row, units.of(1, 0)[0]);
        self.shape_to(units.of(area.w, area.h));
        let Some(camera) = self.camera else { return };
        self.lay(lit);
        let labels = self.names(canvas, area, inks, camera, lit);
        let units = canvas.units();
        let under: Vec<_> = labels
            .iter()
            .map(|label| {
                let low = units.of(label.at.x, label.at.y);
                (low, units.of(label.at.x + label.columns, label.at.y + 1))
            })
            .collect();
        self.cut_lines(camera, &under);
        self.mark(inks, lit);
        for (points, marks) in &self.layers {
            canvas.drawing(area, (points, marks), camera, inks.panel);
        }
        for label in labels {
            let name = &self.dots[label.dot as usize].name;
            canvas.text(area.x + label.at.x, area.y + label.at.y, name, label.style);
        }
    }

    /// Leaves a gap in each line where a name lies on it.
    fn cut_lines(&mut self, camera: Camera, under: &[([f32; 2], [f32; 2])]) {
        let mut cut = std::mem::take(&mut self.cut);
        cut.clear();
        for &line in &self.lines {
            let first = cut.len();
            cut.push(line);
            for &(low, high) in under {
                for piece in first..cut.len() {
                    let [p, q] = cut[piece].ends;
                    let [a, b] = [camera.units_of(p), camera.units_of(q)];
                    let Some((enters, leaves)) = crosses(a, b, low, high) else { continue };
                    let at = |t: f32| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                    match (enters > 0.0, leaves < 1.0) {
                        (true, true) => {
                            cut[piece].ends = [p, at(enters)];
                            cut.push(Line { ends: [at(leaves), q], ..line });
                        }
                        (true, false) => cut[piece].ends = [p, at(enters)],
                        (false, true) => cut[piece].ends = [at(leaves), q],
                        // all of it lies under the name
                        (false, false) => cut[piece].ends = [p, p],
                    }
                }
            }
        }
        cut.retain(|line| line.ends[0] != line.ends[1]);
        self.cut = std::mem::replace(&mut self.lines, cut);
    }

    /// The names there is room for, each under its dot: the middle's and the pointed one's
    /// always, the others as one comes nearer, the largest first.
    fn names(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        inks: &Inks,
        camera: Camera,
        lit: Option<u32>,
    ) -> Vec<Label> {
        let mut labels = Vec::new();
        let units = canvas.units();
        let mut taken = Taken::new(area.w, area.h);
        let mut had = std::mem::take(&mut self.named);
        had.resize(self.dots.len(), false);
        let place = |n: u32| {
            let at = camera.units_of(self.bodies[n as usize].at);
            (at, self.size(n).at(camera.zoom))
        };
        for &n in &self.seen {
            let ([x, y], radius) = place(n);
            let first = units.cell([x - radius, y - radius]);
            // the top of a cell has no ink, so a dot may reach a little into it
            let last = units.cell([x + radius, (y + radius - 0.6).max(y)]);
            for row in first.y..=last.y {
                taken.fill(first.x, row, last.x.saturating_sub(first.x).saturating_add(1), DOT);
            }
        }
        // nor over a line, where that can be helped
        // the faint ones lie everywhere, and a name may well lie on those
        for line in self.lines.iter().filter(|line| !line.faint) {
            let [a, b] = [camera.units_of(line.ends[0]), camera.units_of(line.ends[1])];
            let steps = ((a[0] - b[0]).hypot(a[1] - b[1]).ceil() as u32).min(512);
            for step in 0..=steps {
                let t = step as f32 / steps.max(1) as f32;
                let cell = units.cell([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                taken.line(cell.x, cell.y);
            }
        }
        // most of a great many are far too small for a name
        let named = |&n: &u32| {
            let dot = &self.dots[n as usize];
            Some(n) == lit
                || n == 0
                || self.near == Some(dot.parent)
                || self.cut_coarse
                || dot.path.len() == 1 && dot.shape == Shape::Folder
                || place(n).1 >= 3.0
        };
        let mut order: Vec<u32> = self.seen.iter().copied().filter(named).collect();
        order.sort_by_key(|&n| {
            let dot = &self.dots[n as usize];
            let large = dot.path.len() == 1 && dot.shape == Shape::Folder;
            (Some(n) != lit, n != 0, !had[n as usize], !large, std::cmp::Reverse(dot.size))
        });
        for (rank, n) in order.into_iter().enumerate() {
            // no more names than the chart could hold
            if labels.len() >= area.h as usize * 3 {
                break;
            }
            let ([x, y], radius) = place(n);
            let must = Some(n) == lit || n == 0;
            let mut shown = ((radius - 3.0) / 1.4).clamp(0.0, 1.0);
            // what the middle holds itself is named where there is room
            let dot = &self.dots[n as usize];
            let top = if self.cut_coarse {
                rank <= NAMED
            } else {
                dot.path.len() == 1 && (dot.shape == Shape::Folder || radius >= 1.5)
            };
            let top = top && dot.shape != Shape::Rest;
            if top {
                shown = 1.0;
            }
            if must {
                shown = 1.0;
            } else if self.near.is_some_and(|near| self.dots[n as usize].parent == near) {
                shown = shown.max(self.fade);
            }
            // at rest a name can be read or is left out
            if shown < 0.5 {
                continue;
            }
            shown = shown.max(0.85);
            if !must && !self.stays(n) {
                shown *= 1.0 - 0.6 * self.fade;
            }
            let name = &self.dots[n as usize].name;
            let columns = width::of_text(name);
            let middle = units.cell([x, y]).x;
            let start = middle - columns / 2;
            let under = units.cell([x, y + radius - 0.6]).y + 1;
            let over = units.cell([x, y - radius]).y - 1;
            // on the side the line to its folder leaves free
            let held_below = n > 0 && place(dot.parent).0[1] > y + radius;
            let (row, other) = if held_below { (over, under) } else { (under, over) };
            // else beside it, or off to one side of those two rows
            let level = units.cell([x, y]).y;
            let right = units.cell([x + radius, y]).x + 1;
            let left = units.cell([x - radius, y]).x - columns;
            let tries = [
                (start, row),
                (start, other),
                (right, level),
                (left, level),
                (middle, row),
                (middle - columns + 1, row),
                (middle, other),
                (middle - columns + 1, other),
                // beside a line that comes in or leaves straight, or cornerwise
                (middle + 1, row),
                (middle - columns, row),
                (middle + 1, other),
                (middle - columns, other),
                (right - 1, row),
                (left + 1, row),
                (right - 1, other),
                (left + 1, other),
            ];
            // a dot at the edge of the chart has its name moved in from there
            let inside = (0.0..=self.room[0]).contains(&x) && (0.0..=self.room[1]).contains(&y);
            // further from the dot, where all close by is taken
            let further = [
                (start, under + 1),
                (start, over - 1),
                (right + 2, level),
                (left - 2, level),
                (start, under + 2),
                (start, over - 2),
                (start, under + 3),
                (start, over - 3),
                (start, under + 4),
                (start, over - 4),
            ];
            // the last of these are to get out of a crowd of its own, which the middle has
            // none of: its name would seem another's so far off
            let further = &further[..if n == 0 { 6 } else { further.len() }];
            let mut free = |tries: &[(i32, i32)], over| {
                tries.iter().find_map(|&(x, y)| {
                    let x = if inside { x.min(area.w - columns).max(0) } else { x };
                    taken.place(Point::new(x, y), columns, over)
                })
            };
            // what was named stays so: coming nearer only adds
            let keeps = must || top || had[n as usize];
            // a large one's name may cut lines, and one that must be there lies where it can
            let clear = free(&tries, FREE)
                .or_else(|| if keeps { free(further, FREE) } else { None })
                .map(|at| (at, false));
            let at = clear
                .or_else(|| {
                    if keeps { free(&tries, LINE).map(|at| (at, false)) } else { None }
                })
                .or_else(|| if keeps { free(&tries, NAME).map(|at| (at, true)) } else { None });
            let Some((at, covers)) = at else { continue };
            let ink = if Some(n) == lit {
                inks.title
            } else if must || top {
                inks.text
            } else {
                inks.dim
            };
            let fg = inks.faint.faded(ink, shown);
            // one that lies on dots has a ground of its own, so that they don't show through
            let bg = match covers {
                true => inks.ground.mix(inks.text.to_rgb(), 0.08),
                false => inks.panel,
            };
            let style = TextStyle { fg, bg, bold: must };
            labels.push(Label { dot: n, at, columns, style });
        }
        had.fill(false);
        labels.iter().for_each(|label| had[label.dot as usize] = true);
        self.named = had;
        labels
    }

    /// The dot under a place of the chart, in units.
    pub(super) fn at(&self, units: [f32; 2]) -> Option<u32> {
        let camera = self.camera?;
        let far = |n: u32| {
            let [x, y] = camera.units_of(self.bodies[n as usize].at);
            (x - units[0]).hypot(y - units[1]) - self.size(n).at(camera.zoom)
        };
        let near = self.seen.iter().map(|&n| (n, far(n)));
        let near = near.filter(|&(_, far)| far <= 0.8);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(n, _)| n)
    }

    /// Looks to see whether anything moves or fades, and starts what has to.
    pub(super) fn prepare<A: App, E: 'static>(
        &mut self,
        cx: &mut Tree<'_, A, E>,
        pointed: Option<u32>,
    ) {
        if self.loose && self.camera.is_some() {
            self.loose = false;
            let (Packed { at: to, lined, crowded }, radii, camera) = self.places();
            let found = radii.into_iter().zip(lined).zip(crowded);
            for (body, ((radius, lined), crowded)) in self.bodies.iter_mut().zip(found) {
                (body.radius, body.lined, body.crowded) = (radius, lined, crowded);
            }
            let from = self.bodies.iter().map(|b| b.at).collect();
            let camera = self.camera.filter(|_| !self.moved).map(|now| [now, camera]);
            let duration = Duration::from_millis(350);
            let along = Transition { duration, easing: Easing::OutCubic, ..Transition::default() };
            let id = cx.animate(MOVE, 0.0, 1.0, along);
            self.shift = Some(Shift { id, from, to, camera });
        }
        if pointed != self.pointed {
            self.pointed = pointed;
            self.near = pointed.or(self.near);
            if let Some(id) = self.fading.take() {
                cx.cancel(id);
            }
            let duration = Duration::from_millis(140);
            let to = if pointed.is_some() { 1.0 } else { 0.0 };
            let along = Transition { duration, ..Transition::default() };
            self.fading = Some(cx.animate(FADE, self.fade, to, along));
        }
    }

    pub(super) fn animate(&mut self, key: u32, value: f32) {
        let between = |a: f32, b: f32| a + (b - a) * value;
        let camera = |from: Camera, to: Camera| Camera {
            x: between(from.x, to.x),
            y: between(from.y, to.y),
            zoom: between(from.zoom, to.zoom),
        };
        if key == FADE {
            self.fade = value;
            if value == 0.0 && self.pointed.is_none() {
                self.near = None;
            }
        } else if key == MOVE {
            let Some(shift) = &self.shift else { return };
            for ((body, from), to) in self.bodies.iter_mut().zip(&shift.from).zip(&shift.to) {
                body.at = [between(from[0], to[0]), between(from[1], to[1])];
            }
            if let Some([from, to]) = shift.camera.filter(|_| !self.moved) {
                self.camera = Some(camera(from, to));
            }
            if value >= 1.0 {
                self.shift = None;
            }
        } else if let Some((_, [from, to])) = self.glide {
            self.camera = Some(camera(from, to));
            if value >= 1.0 {
                self.glide = None;
            }
        }
    }

    fn look<A: App, E: 'static>(&mut self, cx: &mut Cx<'_, A, E>, to: Camera, over: u64) {
        let Some(from) = self.camera else { return };
        if let Some((id, _)) = self.glide.take() {
            cx.ui.cancel(id);
        }
        let duration = Duration::from_millis(over);
        let along = Transition { duration, easing: Easing::OutCubic, ..Transition::default() };
        let id = cx.ui.animate(GLIDE, 0.0, 1.0, along);
        self.glide = Some((id, [from, to]));
    }

    /// Nearer or further, what is at `at` staying there. True where that opened a gathered
    /// dot, and the dots are to be cut anew.
    pub(super) fn zoom<A: App, E: 'static>(
        &mut self,
        cx: &mut Cx<'_, A, E>,
        nearer: bool,
        at: [f32; 2],
    ) -> bool {
        let Some(camera) = self.camera else { return false };
        self.moved = true;
        let goal = self.glide.map_or(camera, |(_, [_, to])| to);
        let by = if nearer { WHEEL } else { 1.0 / WHEEL };
        let zoom = (goal.zoom * by).clamp(self.whole().zoom.min(0.05), MOST_ZOOM);
        self.look(cx, camera.zoomed(zoom, at), 160);
        let gathered = self.at(at).filter(|&n| self.size(n).at(zoom) >= OPENS);
        nearer && gathered.is_some_and(|n| self.open(n))
    }

    pub(super) fn zoom_middle<A: App, E: 'static>(
        &mut self,
        cx: &mut Cx<'_, A, E>,
        nearer: bool,
    ) -> bool {
        let middle = self.room.map(|side| side / 2.0);
        self.zoom(cx, nearer, middle)
    }

    pub(super) fn see_all<A: App, E: 'static>(&mut self, cx: &mut Cx<'_, A, E>) {
        let whole = self.whole();
        self.look(cx, whole, 350);
        self.moved = false;
    }

    /// Asks for more of the folder a gathered dot stands in. False where it has none to give:
    /// what is left was never listed.
    pub(super) fn open(&mut self, dot: u32) -> bool {
        let of = &self.dots[dot as usize];
        if of.shape != Shape::Rest {
            return false;
        }
        let parent = &self.dots[of.parent as usize];
        let (id, at) = (parent.id, of.parent);
        let drawn = self.dots.iter().filter(|d| d.parent == at && d.shape != Shape::Rest).count();
        let more = self.opened.get(&id).copied().unwrap_or(0);
        // what was cut off by the cap can be had; less than it was drawn
        let grain = self.grain();
        let cap = if at == 0 { grain.of_middle } else { grain.of_folder };
        if drawn < cap << (2 * more.min(8)) {
            return false;
        }
        self.opened.insert(id, more + 1);
        self.version = None;
        true
    }

    pub(super) fn press(&mut self, at: [f32; 2]) {
        let Some(camera) = self.camera else { return };
        self.press = Some(Press { dot: self.at(at), at, camera, moved: false });
    }

    /// Takes the page or the dot along. False where no press is being held.
    pub(super) fn drag<A: App, E: 'static>(&mut self, cx: &mut Cx<'_, A, E>, at: [f32; 2]) -> bool {
        let Some(press) = &mut self.press else { return false };
        let by = [at[0] - press.at[0], at[1] - press.at[1]];
        press.moved |= by[0].hypot(by[1]) > 1.5;
        let press = *press;
        if !press.moved {
            return true;
        }
        if let Some((id, _)) = self.glide.take() {
            cx.ui.cancel(id);
        }
        self.moved = true;
        // the middle stays where it is: taking it takes the page
        match press.dot.filter(|&n| n > 0) {
            None => {
                let from = press.camera;
                self.camera = Some(Camera { x: from.x + by[0], y: from.y + by[1], ..from });
            }
            Some(dot) => {
                if let Some(camera) = self.camera {
                    // what lies in it goes along
                    if let Some(shift) = self.shift.take() {
                        cx.ui.cancel(shift.id);
                    }
                    let to = camera.point_at(at);
                    let was = self.bodies[dot as usize].at;
                    let mut along = vec![false; self.dots.len()];
                    for n in dot as usize..self.dots.len() {
                        along[n] = n == dot as usize || along[self.dots[n].parent as usize];
                        if along[n] {
                            let at = &mut self.bodies[n].at;
                            *at = [at[0] + to[0] - was[0], at[1] + to[1] - was[1]];
                        }
                    }
                }
            }
        }
        cx.ui.repaint();
        true
    }

    /// The dot a press and release took, if that was a click and no drag.
    pub(super) fn release(&mut self) -> Option<u32> {
        let press = self.press.take()?;
        press.dot.filter(|_| !press.moved)
    }

    /// How high a row of the chart was when last painted, in units.
    pub(super) fn row(&self) -> f32 {
        self.row
    }

    pub(super) fn is_pressed(&self) -> bool {
        self.press.is_some()
    }
}

// what a cell has: nothing, a dot, or a name
const FREE: u8 = 0;
const LINE: u8 = 1;
const DOT: u8 = 2;
const NAME: u8 = 3;

/// Which cells have a name or a dot already.
struct Taken {
    cells: Vec<u8>,
    width: i32,
}

impl Taken {
    fn new(width: i32, height: i32) -> Self {
        Self { cells: vec![FREE; (width * height).max(0) as usize], width }
    }

    /// The cells of a row from `x` on, as many as lie inside: any numbers will do.
    fn row(&mut self, x: i32, y: i32, columns: i32) -> &mut [u8] {
        let rows = self.cells.len() as i32 / self.width.max(1);
        if !(0..rows).contains(&y) {
            return &mut [];
        }
        let from = x.clamp(0, self.width);
        let to = x.saturating_add(columns).clamp(from, self.width);
        &mut self.cells[(y * self.width + from) as usize..(y * self.width + to) as usize]
    }

    fn fill(&mut self, x: i32, y: i32, columns: i32, with: u8) {
        self.row(x, y, columns).fill(with);
    }

    fn line(&mut self, x: i32, y: i32) {
        for cell in self.row(x, y, 1) {
            *cell = (*cell).max(LINE);
        }
    }

    /// Takes the cells for a name at `at` where there is nothing worse than `over`: free cells
    /// only, lines too, or dots as well. Never another name.
    fn place(&mut self, at: Point, columns: i32, over: u8) -> Option<Point> {
        if at.x < 0 || at.x.saturating_add(columns) > self.width {
            return None;
        }
        let apart =
            self.row(at.x - 1, at.y, columns.saturating_add(2)).iter().all(|&has| has != NAME);
        let fits = |has: u8| match over {
            FREE => has == FREE,
            LINE => has == FREE || has == LINE,
            _ => has != NAME,
        };
        let cells = self.row(at.x, at.y, columns);
        if apart && !cells.is_empty() && cells.iter().all(|&has| fits(has)) {
            cells.fill(NAME);
            return Some(at);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qxtui::core::{App, View, Widget};

    fn folder(name: &str, files: u32) -> Piece {
        let mut below: Vec<Piece> =
            (0..files).map(|n| Piece::file(format!("{name}{n}"), u64::from(files - n))).collect();
        for (key, piece) in (0..).zip(&mut below) {
            piece.key = key;
        }
        Piece::folder(name, below)
    }

    #[test]
    fn a_folder_draws_its_largest_and_the_rest_in_one_and_opens_more() {
        let middle = Piece::folder("r", vec![folder("f", 500)]);
        let mut opened = HashMap::new();
        let dots = cut(&middle, &[], &opened, (&COARSE, COARSE.most), 0);
        assert_eq!(dots.len(), 1 + 1 + COARSE.of_folder + 1);
        let rest = dots.last().unwrap();
        assert_eq!((rest.shape, rest.smaller as usize), (Shape::Rest, 500 - COARSE.of_folder));
        assert_eq!(rest.path, [0, GATHERED]);
        assert_eq!(
            rest.size + dots[2..dots.len() - 1].iter().map(|d| d.size).sum::<u64>(),
            middle.size
        );
        opened.insert(dots[1].id, 1);
        assert_eq!(
            cut(&middle, &[], &opened, (&COARSE, COARSE.most), 0).len(),
            1 + 1 + COARSE.of_folder * 4 + 1
        );
    }

    #[test]
    fn where_there_are_pixels_every_file_is_a_dot() {
        let middle = Piece::folder("r", vec![folder("f", 3000), folder("g", 40)]);
        let dots = cut(&middle, &[], &HashMap::new(), (&FINE, FINE.most), 0);
        assert_eq!(dots.len(), 1 + 2 + 3040);
        assert!(dots.iter().all(|d| d.shape != Shape::Rest));
    }

    #[test]
    fn only_so_many_levels_are_shown_and_a_folder_at_the_edge_says_it_holds_more() {
        let deep = Piece::folder("b", vec![folder("c", 2)]);
        let empty = Piece::folder("e", Vec::new());
        let middle = Piece::folder("r", vec![Piece::folder("a", vec![deep, empty])]);
        let at = |depth| cut(&middle, &[], &HashMap::new(), (&FINE, FINE.most), depth);
        let seen: Vec<(String, bool)> = at(2).into_iter().map(|dot| (dot.name, dot.more)).collect();
        let want = [("r/", false), ("a/", false), ("b/", true), ("e/", false)];
        assert_eq!(seen, want.map(|(name, more)| (name.to_owned(), more)));
        assert_eq!(at(1).len(), 2);
        assert!(at(1)[1].more);
        let all = at(0);
        assert_eq!(all.len(), 7);
        assert!(all.iter().all(|dot| !dot.more));
        // the same dot whatever the depth, so that it keeps its place
        assert_eq!(at(2)[2].id, all[2].id);
    }

    #[test]
    fn a_great_many_keep_the_charts_size_while_placed_beside_the_window_and_after() {
        let folders = (0..25).map(|n| folder(&format!("f{n}"), 2_000));
        let middle = Piece::folder("r", folders.collect());
        let seen = Graph { room: [92.0, 104.0], row: 4.0, column: 2.0, ..Graph::default() };
        // as the thread beside the window makes it
        let mut graph = seen.afresh().expect("the size is known");
        graph.sync(&middle, &[], 0, 46 * 26);
        graph.settle();
        assert!(graph.dots.len() > MANY);
        assert_eq!(graph.room, seen.room);
        for room in [[92.0, 104.0], [240.0, 224.0], [20.0, 16.0], [92.0, 104.0]] {
            graph.shape_to(room);
            let c = graph.camera.expect("placed");
            assert!([c.x, c.y].iter().all(|v| v.abs() < 1e6), "{room:?} {c:?}");
            assert!((0.001..=MOST_ZOOM).contains(&c.zoom), "{room:?} {c:?}");
            assert_eq!(graph.room, room);
        }
    }

    #[test]
    fn the_whole_disk_is_named_with_one_stroke() {
        let mut graph = Graph { room: [92.0, 104.0], row: 4.0, column: 2.0, ..Graph::default() };
        graph.sync(&Piece::folder("/", vec![folder("home", 3)]), &[], 0, 46 * 26);
        let names: Vec<&str> = graph.dots.iter().map(|dot| dot.name.as_str()).collect();
        assert!(names.contains(&"/") && names.contains(&"home/"), "{names:?}");
    }

    #[test]
    fn a_name_far_outside_takes_no_cells() {
        let mut taken = Taken::new(46, 4);
        for x in [i32::MIN, -5, 46, i32::MAX - 2, i32::MAX] {
            for y in [i32::MIN, 0, 2, i32::MAX] {
                assert_eq!(taken.place(Point::new(x, y), 7, NAME), None);
                taken.fill(x, y, 7, DOT);
                taken.line(x, y);
            }
        }
        assert!(taken.place(Point::new(3, 1), 7, FREE).is_some());
    }

    #[test]
    fn a_dot_keeps_its_name_when_its_folder_goes_to_the_middle() {
        let mut inner = folder("in", 3);
        inner.key = 7;
        let middle = Piece::folder("r", vec![inner.clone()]);
        let outer = cut(&middle, &[], &HashMap::new(), (&FINE, FINE.most), 0);
        let entered = cut(&inner, &[7], &HashMap::new(), (&FINE, FINE.most), 0);
        let ids = |dots: &[Dot]| dots.iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(&outer)[1..], ids(&entered));
    }

    /// Paints nothing but looks at a graph from nearer and nearer, holding what each look shows
    /// against the one before.
    struct Nearer {
        graph: Graph,
        faint: usize,
        wrong: Vec<String>,
    }

    struct Nothing;

    impl App for Nothing {
        type Msg = ();

        fn update(&mut self, _ui: &mut qxtui::core::Ui<Self>, _msg: ()) {}
    }

    impl Widget<Nothing> for Nearer {
        type Event = ();

        fn paint(&mut self, _cx: &View<'_, Nothing>, canvas: &mut Canvas<'_>) {
            let area = Rect::new(0, 0, 100, 40);
            let ink = Color::rgb(200, 200, 200);
            let of = vec![ink; self.graph.dots.len()];
            let [panel, ground, text, dim, title, accent, faint] = [ink; 7];
            let inks = Inks { panel, ground, text, dim, title, accent, faint, of };
            self.graph.measure(canvas, area);
            let units = canvas.units();
            self.graph.room = units.of(area.w, area.h);
            self.graph.settle();
            let whole = self.graph.camera.expect("placed");
            let [w, h] = self.graph.room;
            // toward the middle, toward a corner and toward a branch
            let branch = whole.units_of(self.graph.bodies[1].at);
            for toward in [[w / 2.0, h / 2.0], [w * 0.1, h * 0.2], branch] {
                let held = whole.point_at(toward);
                let mut before: (Vec<u32>, Vec<u32>) = Default::default();
                for step in 0..24 {
                    let zoom = whole.zoom * 1.15f32.powi(step);
                    let camera = Camera::with(held, toward, zoom);
                    self.graph.camera = Some(camera);
                    self.graph.lay(None);
                    let shown: Vec<bool> = (self.graph.bodies.iter())
                        .map(|body| {
                            let [x, y] = camera.units_of(body.at);
                            (0.0..=w).contains(&x) && (0.0..=h).contains(&y)
                        })
                        .collect();
                    let inside = |n: u32| shown[n as usize];
                    let mut lined: Vec<u32> =
                        self.graph.lines.iter().map(|l| self.graph.seen[l.of as usize]).collect();
                    lined.sort_unstable();
                    self.faint += self.graph.lines.iter().filter(|l| l.faint).count();
                    for n in 1..self.graph.dots.len() as u32 {
                        // a dot lies clear of its folder, so it has a line to show
                        if self.graph.seen.contains(&n) && inside(n) && !lined.contains(&n) {
                            self.wrong.push(format!("zoom {step}: {n} has no line"));
                        }
                    }
                    let mut named: Vec<u32> = self
                        .graph
                        .names(canvas, area, &inks, camera, None)
                        .iter()
                        .map(|label| label.dot)
                        .collect();
                    named.sort_unstable();
                    for (what, was, is) in
                        [("line", &before.0, &lined), ("name", &before.1, &named)]
                    {
                        for &n in was.iter().filter(|&&n| inside(n)) {
                            if !is.contains(&n) {
                                let name = &self.graph.dots[n as usize].name;
                                self.wrong.push(format!("zoom {step}: the {what} of {name} left"));
                            }
                        }
                    }
                    before = (lined, named);
                }
            }
        }
    }

    #[test]
    fn coming_nearer_only_adds_and_every_dot_in_view_has_its_line() {
        // more folders in the middle than stand around it on their own, and folders in them
        let many = (0..40).map(|n| {
            let below = (0..n % 7).map(|m| folder(&format!("s{n}-{m}"), 1 + m * 5)).collect();
            Piece::folder(&format!("folder {n}"), below)
        });
        let mut below: Vec<Piece> = many.chain([folder("files", 200)]).collect();
        for (key, piece) in (0..).zip(&mut below) {
            piece.key = key;
        }
        let tree = Piece::folder("r", below);
        for coarse in [false, true] {
            let mut graph = Graph { coarse, cut_coarse: coarse, ..Graph::default() };
            graph.sync(&tree, &[], 0, 100 * 40);
            let mut ui = qxtui::core::Ui::new(100, 40);
            let id = ui.root(Nearer { graph, faint: 0, wrong: Vec::new() });
            ui.frame(&mut Nothing, &mut Vec::new());
            let found = ui.get(id).expect("the root");
            assert!(coarse || found.faint > 0, "nothing crosses");
            let few = &found.wrong[..found.wrong.len().min(20)];
            assert!(few.is_empty(), "{} {few:#?}", found.wrong.len());
        }
    }

    #[test]
    fn a_name_on_a_line_makes_a_gap_and_both_sides_stay() {
        let line = Line { of: 0, ends: [[0.0, 0.0], [10.0, 0.0]], faint: false };
        let mut graph = Graph { lines: vec![line], ..Graph::default() };
        let camera = Camera::with([0.0; 2], [0.0; 2], 1.0);
        let under = [([2.0, -1.0], [3.0, 1.0]), ([6.0, -1.0], [8.0, 1.0])];
        graph.cut_lines(camera, &under);
        let mut ends: Vec<[f32; 2]> =
            graph.lines.iter().map(|line| [line.ends[0][0], line.ends[1][0]]).collect();
        ends.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(ends, [[0.0, 2.0], [3.0, 6.0], [8.0, 10.0]]);
    }
}
