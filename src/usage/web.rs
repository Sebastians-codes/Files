//! Where the graph's dots lie: each folder's files on one circle around it, the folders in it
//! fanned out beyond, each in a slice of the way round that is its own, and so on down. So
//! nothing lies on anything else, and no line crosses a dot it does not end at.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// How far to either side of straight on a folder fans out those in it: what is left is for the
/// line to what holds it.
const FAN: f32 = TAU * 0.36;
/// How far one side is stretched, at most, to fill the room.
const STRETCH: f32 = 1.5;
/// More files than this in one folder lie packed in ring upon ring around it.
const CROWD: usize = 16;
/// How often the files of a folder are laid again for folders that had to turn.
const TURNS: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    /// The one that holds it, which comes before it; the first holds itself.
    pub parent: u16,
    pub radius: f32,
    /// How far from its middle the files around it keep, for its name.
    pub clear: f32,
    /// The way it lies from the first, and half the angle that is its own, where it is told.
    pub way: Option<(f32, f32)>,
    /// A way from it that nothing is set nor led on, and half how wide that is.
    pub shut: Option<(f32, f32)>,
}

/// The circle around a dot and all that lies in it, its middle straight on from the dot.
#[derive(Clone, Copy, Default)]
struct Round {
    on: f32,
    radius: f32,
}

/// The places, the first at the origin, and whether a line to each can be drawn: of the files
/// packed around a folder only the innermost ring can be reached without crossing another.
pub struct Packed {
    pub at: Vec<[f32; 2]>,
    pub lined: Vec<bool>,
    /// Which lie packed among many, or hold such a crowd: drawn smaller than their places, so
    /// that there is dark between them however far off one looks.
    pub crowded: Vec<bool>,
}

/// The place of every dot, with `gap` left between them. The whole is made about `aspect` times
/// as wide as it is high.
pub fn pack(nodes: &[Node], gap: f32, aspect: f32) -> Packed {
    let mut lined = vec![true; nodes.len()];
    let mut packed = vec![false; nodes.len()];
    let mut holds = vec![false; nodes.len()];
    let mut below = vec![Vec::new(); nodes.len()];
    for (n, node) in nodes.iter().enumerate().skip(1) {
        below[usize::from(node.parent)].push(n);
    }
    let mut rounds = vec![Round::default(); nodes.len()];
    // where each one is seen from what holds it, which looks away from its own holder
    let mut from = vec![[0.0f32; 2]; nodes.len()];
    for n in (0..nodes.len()).rev() {
        let own = nodes[n].radius;
        // the first's told ones go their own way even with nothing in them
        if below[n].is_empty() {
            rounds[n] = Round { on: 0.0, radius: own };
            continue;
        }
        let keep = (own + gap * 1.5).max(nodes[n].clear);
        let shut = nodes[n].shut;
        // many folders on one circle would make it huge: past the first, whose folders go the
        // ways told, all of a crowd is packed alike, each as large as all that lies in it
        if n != 0 && below[n].len() > CROWD {
            disc(&rounds, &below[n], keep, gap, (&[PI], shut), &mut from, &mut lined);
            holds[n] = true;
            below[n].iter().for_each(|&c| packed[c] = true);
            let mut all = vec![([0.0; 2], own)];
            all.extend(below[n].iter().map(|&c| {
                let ([x, y], Round { on, radius }) = (from[c], rounds[c]);
                let (sin, cos) = y.atan2(x).sin_cos();
                // `from` is where its circle is, so far; its dot lies short of that
                from[c] = [x - on * cos, y - on * sin];
                ([x, y], radius)
            }));
            rounds[n] = around(&all);
            continue;
        }
        let (mut folders, leaves): (Vec<usize>, Vec<usize>) =
            below[n].iter().partition(|&&c| !below[c].is_empty() || nodes[c].way.is_some());
        folders.sort_by(|&a, &b| rounds[b].radius.total_cmp(&rounds[a].radius));
        let ways = slices(&folders, &rounds, n == 0, aspect);
        let mut ways: Vec<(f32, f32)> =
            folders.iter().zip(ways).map(|(&f, way)| nodes[f].way.unwrap_or(way)).collect();
        let mut all: Vec<([f32; 2], f32)> = Vec::new();
        if leaves.len() > CROWD {
            holds[n] = true;
            leaves.iter().for_each(|&c| packed[c] = true);
        }
        // the files keep clear of the lines that leave their folder, so where a folder has to
        // turn they are laid again
        for _ in 0..TURNS {
            let mut lines: Vec<f32> = ways.iter().map(|&(angle, _)| angle).collect();
            if n != 0 {
                lines.push(PI);
            }
            let inner = if leaves.len() > CROWD {
                let held = (&lines[..], shut);
                disc(&rounds, &leaves, keep, gap, held, &mut from, &mut lined)
            } else {
                circle(nodes, &leaves, keep, gap, (&lines, shut), &mut from)
            };
            all = leaves.iter().map(|&c| (from[c], nodes[c].radius)).collect();
            all.push(([0.0; 2], own));
            // the told ways are not moved, so each goes out only as far as the others make it
            let mut placed: Vec<([f32; 2], f32)> = Vec::new();
            let mut turned = false;
            for (&folder, way) in folders.iter().zip(&mut ways) {
                let Round { on, radius } = rounds[folder];
                let told = nodes[folder].way.is_some();
                if told {
                    let angle = past(way.0, &placed, gap);
                    turned |= angle != way.0;
                    way.0 = angle;
                }
                let (angle, half) = *way;
                let (sin, cos) = angle.sin_cos();
                let far = if told {
                    let mut far = inner + radius + gap;
                    while placed
                        .iter()
                        .any(|&other| meets(([far * cos, far * sin], radius), other, gap))
                    {
                        far += (radius / 4.0).max(gap);
                    }
                    placed.push(([far * cos, far * sin], radius));
                    far
                } else {
                    (inner + radius + gap).max((radius + gap / 2.0) / half.sin())
                };
                from[folder] = [(far - on) * cos, (far - on) * sin];
                all.push(([far * cos, far * sin], radius));
            }
            if !turned {
                break;
            }
        }
        rounds[n] = around(&all);
    }
    let mut at = vec![[0.0f32; 2]; nodes.len()];
    let mut heading = vec![0.0f32; nodes.len()];
    for n in 1..nodes.len() {
        let parent = usize::from(nodes[n].parent);
        let (sin, cos) = heading[parent].sin_cos();
        let [x, y] = from[n];
        at[n] = [at[parent][0] + x * cos - y * sin, at[parent][1] + x * sin + y * cos];
        heading[n] = heading[parent] + y.atan2(x);
    }
    stretch(&mut at, nodes, &below, aspect);
    // all that a packed folder holds is as small as it is, what holds a crowd only itself
    for n in 1..nodes.len() {
        packed[n] |= packed[usize::from(nodes[n].parent)];
    }
    let crowded = packed.iter().zip(holds).map(|(&p, h)| p || h).collect();
    Packed { at, lined, crowded }
}

/// `angle`, or where the way there runs through one of the circles `placed`, the first way past
/// all of them: however far out, what lies behind a circle stays behind it.
fn past(angle: f32, placed: &[([f32; 2], f32)], gap: f32) -> f32 {
    let mut at = angle;
    let mut side = None;
    // each turn leaves one more circle behind
    for _ in 0..=placed.len() {
        let through = placed.iter().find_map(|&([x, y], radius)| {
            let far = x.hypot(y);
            let half = ((radius + gap / 2.0) / far).min(1.0).asin();
            let off = (at - y.atan2(x) + PI).rem_euclid(TAU) - PI;
            (off.abs() < half).then_some((y.atan2(x), half, off))
        });
        let Some((middle, half, off)) = through else { return at };
        let side = *side.get_or_insert(1.0f32.copysign(off));
        at = middle + side * (half + 0.01);
    }
    at
}

/// Whether two circles around branches come too near each other, or one of them the line from
/// the middle of all to the other.
fn meets(one: ([f32; 2], f32), other: ([f32; 2], f32), gap: f32) -> bool {
    let apart = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let off_line = |end: [f32; 2], at: [f32; 2]| {
        let long = (end[0] * end[0] + end[1] * end[1]).max(f32::MIN_POSITIVE);
        let t = ((at[0] * end[0] + at[1] * end[1]) / long).clamp(0.0, 1.0);
        apart(at, [end[0] * t, end[1] * t])
    };
    apart(one.0, other.0) < one.1 + other.1 + gap
        || off_line(one.0, other.0) < other.1 + gap / 2.0
        || off_line(other.0, one.0) < one.1 + gap / 2.0
}

/// Moves the branches of the first apart along the side the whole is short of, each as one, so
/// that what is round stays round. What lies around the first itself stays.
fn stretch(at: &mut [[f32; 2]], nodes: &[Node], below: &[Vec<usize>], aspect: f32) {
    let span = |axis: usize| {
        let all = at.iter().map(|at| at[axis]);
        all.clone().fold(f32::MIN, f32::max) - all.fold(f32::MAX, f32::min)
    };
    let (wide, high) = (span(0), span(1));
    if wide <= 0.0 || high <= 0.0 {
        return;
    }
    let by = (aspect * high / wide).clamp(1.0 / STRETCH, STRETCH);
    let grown = [by.max(1.0) - 1.0, (1.0 / by).max(1.0) - 1.0];
    // how far each goes is how far the branch it is in goes
    let mut shift = vec![[0.0f32; 2]; at.len()];
    for n in 1..nodes.len() {
        let parent = usize::from(nodes[n].parent);
        shift[n] = match parent {
            0 if below[n].is_empty() => [0.0; 2],
            // straight on out, so that its line stays on the way it was given
            0 => {
                let [x, y] = at[n];
                let long = (x * x + y * y).max(f32::MIN_POSITIVE);
                let more = (grown[0] * x * x + grown[1] * y * y) / long;
                [x * more, y * more]
            }
            _ => shift[parent],
        };
    }
    for (at, shift) in at.iter_mut().zip(shift) {
        *at = [at[0] + shift[0], at[1] + shift[1]];
    }
}

/// The way to each of `folders` and half the angle that is its own: the whole way round for the
/// first of all, else a fan straight on. Each gets as much as it is large.
fn slices(folders: &[usize], rounds: &[Round], first: bool, aspect: f32) -> Vec<(f32, f32)> {
    let sum: f32 = folders.iter().map(|&f| rounds[f].radius).sum();
    let span = if first { TAU } else { 2.0 * FAN };
    // the largest to the side that has the most room
    let mut angle = match () {
        () if !first => -FAN,
        () if aspect >= 1.0 => {
            -PI * rounds.get(folders.first().copied().unwrap_or(0)).map_or(0.0, |r| r.radius)
                / sum.max(0.1)
        }
        () => FRAC_PI_2,
    };
    let ways = folders.iter().map(|&folder| {
        let wide = span * rounds[folder].radius / sum.max(0.1);
        let way = (angle + wide / 2.0, (wide / 2.0).min(FRAC_PI_2));
        angle += wide;
        way
    });
    ways.collect()
}

/// Sets `leaves` evenly on one circle around a dot, no nearer to it than `keep` and clear of the
/// `lines` that leave it, and returns how far out they reach.
fn circle(
    nodes: &[Node],
    leaves: &[usize],
    keep: f32,
    gap: f32,
    (lines, held): (&[f32], Option<(f32, f32)>),
    from: &mut [[f32; 2]],
) -> f32 {
    if leaves.is_empty() {
        return keep;
    }
    let large = leaves.iter().map(|&l| nodes[l].radius).fold(0.0f32, f32::max);
    let mut far = keep + large;
    loop {
        let wide = |r: f32| 2.0 * ((r + gap / 2.0) / far).min(1.0).asin();
        let all: f32 = leaves.iter().map(|&l| wide(nodes[l].radius)).sum();
        let line = wide(0.0) / 2.0 + gap / 2.0 / far;
        let (start, free) = free(lines, held, line);
        let room: f32 = free.iter().map(|(a, b)| b - a).sum();
        if all <= room {
            let spare = (room - all) / leaves.len() as f32;
            let (mut stretch, mut used) = (0, 0.0);
            let fits = leaves.iter().all(|&leaf| {
                let wide = wide(nodes[leaf].radius);
                while let Some(&(a, b)) = free.get(stretch) {
                    // the spare after it may run over the end, the leaf itself not
                    if a + used + wide <= b + 1e-4 {
                        let angle =
                            start + a + used + wide / 2.0 + spare.min(b - a - used - wide) / 2.0;
                        from[leaf] = [far * angle.cos(), far * angle.sin()];
                        used += wide + spare;
                        return true;
                    }
                    (stretch, used) = (stretch + 1, 0.0);
                }
                false
            });
            if fits {
                return far + large;
            }
        }
        far *= (all / room.max(0.1)).clamp(1.06, 2.0);
    }
}

/// The ways round a dot left free between the `lines`, each `line` wide to either side, and
/// what else is held: stretches of angle counted on from the first given one.
fn free(lines: &[f32], held: Option<(f32, f32)>, line: f32) -> (f32, Vec<(f32, f32)>) {
    let shut = lines.iter().map(|&l| (l, line)).chain(held);
    let start = shut.clone().next().map_or(-FRAC_PI_2, |(at, half)| at - half);
    let mut shut: Vec<(f32, f32)> = shut
        .map(|(at, half)| {
            let from = (at - half - start).rem_euclid(TAU);
            (from, from + 2.0 * half)
        })
        .collect();
    shut.sort_by(|a, b| a.0.total_cmp(&b.0));
    // what reaches round past the start shuts the start as well
    let mut up_to = shut.iter().map(|s| s.1 - TAU).fold(0.0f32, f32::max);
    let mut free = Vec::new();
    for (from, to) in shut.into_iter().chain([(TAU, TAU)]) {
        if from > up_to {
            free.push((up_to, from));
        }
        up_to = up_to.max(to);
    }
    (start, free)
}

/// Packs the circles of `these` close around a dot, the largest innermost, ring upon ring,
/// leaving the ways of the `lines` open all the way out, and returns how far out they reach.
fn disc(
    rounds: &[Round],
    these: &[usize],
    keep: f32,
    gap: f32,
    (lines, held): (&[f32], Option<(f32, f32)>),
    from: &mut [[f32; 2]],
    lined: &mut [bool],
) -> f32 {
    let mut order = these.to_vec();
    order.sort_by(|&a, &b| rounds[b].radius.total_cmp(&rounds[a].radius));
    let close = gap * 0.35;
    // a great crowd's lines would be one fan of light: it is its closeness that says whose
    let few = these.len() <= 2 * CROWD;
    let mut next = order.into_iter().peekable();
    let (mut edge, mut ring) = (keep, 0);
    while let Some(&largest) = next.peek() {
        let large = rounds[largest].radius;
        let far = edge + large;
        let (start, free) = free(lines, held, ((gap * 0.6) / far).min(1.0).asin());
        for (a, b) in free {
            let mut used = a;
            while let Some(&leaf) = next.peek() {
                let wide = 2.0 * ((rounds[leaf].radius + close / 2.0) / far).min(1.0).asin();
                if used + wide > b {
                    break;
                }
                let angle = start + used + wide / 2.0;
                from[leaf] = [far * angle.cos(), far * angle.sin()];
                lined[leaf] = few && ring == 0;
                used += wide;
                next.next();
            }
        }
        edge = far + large + close;
        ring += 1;
    }
    edge
}

/// A circle around all of these, with its middle straight on from the dot.
fn around(all: &[([f32; 2], f32)]) -> Round {
    let edge = |sign: f32| all.iter().map(|(at, r)| sign * at[0] + r).fold(f32::MIN, f32::max);
    let on = (edge(1.0) - edge(-1.0)) / 2.0;
    let reach = all.iter().map(|(at, r)| (at[0] - on).hypot(at[1]) + r);
    Round { on, radius: reach.fold(0.0, f32::max) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(parent: u16, radius: f32) -> Node {
        Node { parent, radius, clear: 0.0, way: None, shut: None }
    }

    #[test]
    fn nothing_lies_on_another_nor_on_a_line() {
        let mut nodes = vec![node(0, 9.0)];
        nodes.extend((0..6).map(|n| node(0, 2.0 + n as f32)));
        for folder in 1..6 {
            nodes.extend((0..folder * 7).map(|n| node(folder, 0.5 + (n % 3) as f32)));
        }
        nodes.extend((0..600).map(|n| node(3, 0.3 + (n % 7) as f32 / 10.0)));
        // and a folder of many small ones
        for n in 0..40 {
            let folder = nodes.len() as u16;
            nodes.push(node(4, 1.0));
            nodes.extend((0..n % 5).map(|_| node(folder, 0.5)));
        }
        // folders within folders, a chain and a crowd
        let deep = nodes.len() as u16;
        nodes.extend([2, deep, deep + 1, 2, 2].map(|parent| node(parent, 2.0)));
        for folder in deep..deep + 5 {
            nodes.extend((0..9).map(|_| node(folder, 0.7)));
        }
        // with the ways of the first's folders told as well
        let mut told = nodes.clone();
        for (n, node) in (0..6).zip(&mut told[1..]) {
            node.way = Some((n as f32 * TAU / 6.0, TAU / 12.0));
        }
        // and told nearly alike, the small ones behind the large
        let mut alike = nodes.clone();
        for (n, node) in (0..6).zip(&mut alike[1..]) {
            node.way = Some((n as f32 * 0.001, 0.001));
        }
        for (nodes, aspect) in
            [&nodes, &told, &alike].into_iter().flat_map(|n| [0.5, 1.0, 2.0].map(|a| (n, a)))
        {
            let Packed { at, lined, .. } = pack(nodes, 1.0, aspect);
            assert_eq!(at[0], [0.0; 2]);
            for (a, one) in nodes.iter().enumerate() {
                for (b, other) in nodes.iter().enumerate().skip(a + 1) {
                    let far = (at[a][0] - at[b][0]).hypot(at[a][1] - at[b][1]);
                    assert!(far >= one.radius + other.radius + 0.3, "{a} {b} {far}");
                }
                for (end, line) in nodes.iter().enumerate().skip(1) {
                    let start = usize::from(line.parent);
                    if a == end || a == start || !lined[end] {
                        continue;
                    }
                    let [p, q] = [at[start], at[end]];
                    let along = [q[0] - p[0], q[1] - p[1]];
                    let off = [at[a][0] - p[0], at[a][1] - p[1]];
                    let t = (off[0] * along[0] + off[1] * along[1])
                        / (along[0] * along[0] + along[1] * along[1]);
                    let t = t.clamp(0.0, 1.0);
                    let far = (off[0] - along[0] * t).hypot(off[1] - along[1] * t);
                    assert!(far >= one.radius, "{a} on the line {start} {end}: {far}");
                }
            }
        }
    }
}
