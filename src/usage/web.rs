//! Where the graph's dots lie: each folder's files on one circle around it, the folders in it
//! fanned out beyond, each in a slice of the way round that is its own, and so on down. So
//! nothing lies on anything else, and no line crosses a dot it does not end at.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// How far to either side of straight on a folder fans out those in it: what is left is for the
/// line to what holds it.
const FAN: f32 = TAU * 0.36;
/// How far one side is stretched, at most, to fill the room.
const STRETCH: f32 = 1.5;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    /// The one that holds it, which comes before it; the first holds itself.
    pub parent: u16,
    pub radius: f32,
    /// How far from its middle the files around it keep, for its name.
    pub clear: f32,
}

/// The circle around a dot and all that lies in it, its middle straight on from the dot.
#[derive(Clone, Copy, Default)]
struct Round {
    on: f32,
    radius: f32,
}

/// The place of every dot, the first at the origin, with `gap` left between them. The whole is
/// made about `aspect` times as wide as it is high.
pub fn pack(nodes: &[Node], gap: f32, aspect: f32) -> Vec<[f32; 2]> {
    let mut below = vec![Vec::new(); nodes.len()];
    for (n, node) in nodes.iter().enumerate().skip(1) {
        below[usize::from(node.parent)].push(n);
    }
    let mut rounds = vec![Round::default(); nodes.len()];
    // where each one is seen from what holds it, which looks away from its own holder
    let mut from = vec![[0.0f32; 2]; nodes.len()];
    for n in (0..nodes.len()).rev() {
        let own = nodes[n].radius;
        if below[n].is_empty() {
            rounds[n] = Round { on: 0.0, radius: own };
            continue;
        }
        let (mut folders, leaves): (Vec<usize>, Vec<usize>) =
            below[n].iter().partition(|&&c| !below[c].is_empty());
        folders.sort_by(|&a, &b| rounds[b].radius.total_cmp(&rounds[a].radius));
        let ways = slices(&folders, &rounds, n == 0, aspect);
        // the lines that leave this circle of files, which they keep clear of
        let mut lines: Vec<f32> = ways.iter().map(|&(angle, _)| angle).collect();
        if n != 0 {
            lines.push(PI);
        }
        let keep = (own + gap * 1.5).max(nodes[n].clear);
        let inner = circle(nodes, &leaves, keep, gap, &lines, &mut from);
        let mut all: Vec<([f32; 2], f32)> =
            leaves.iter().map(|&c| (from[c], nodes[c].radius)).collect();
        all.push(([0.0; 2], own));
        for (&folder, &(angle, half)) in folders.iter().zip(&ways) {
            let Round { on, radius } = rounds[folder];
            let far = (inner + radius + gap).max((radius + gap / 2.0) / half.sin());
            let (sin, cos) = angle.sin_cos();
            from[folder] = [(far - on) * cos, (far - on) * sin];
            all.push(([far * cos, far * sin], radius));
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
    stretch(&mut at, aspect);
    at
}

/// Spreads the places along the side the whole is short of. Nothing comes nearer for that, a dot
/// to a line neither.
fn stretch(at: &mut [[f32; 2]], aspect: f32) {
    let span = |axis: usize| {
        let all = at.iter().map(|at| at[axis]);
        all.clone().fold(f32::MIN, f32::max) - all.fold(f32::MAX, f32::min)
    };
    let (wide, high) = (span(0), span(1));
    if wide <= 0.0 || high <= 0.0 {
        return;
    }
    let by = (aspect * high / wide).clamp(1.0 / STRETCH, STRETCH);
    for at in at {
        at[0] *= by.max(1.0);
        at[1] *= (1.0 / by).max(1.0);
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
    lines: &[f32],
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
        // the ways left free between the lines, as stretches from the first line on
        let start = lines.first().copied().unwrap_or(-FRAC_PI_2);
        let mut shut: Vec<f32> = lines.iter().map(|l| (l - start).rem_euclid(TAU)).collect();
        shut.sort_by(f32::total_cmp);
        let half = wide(0.0) / 2.0 + gap / 2.0 / far;
        let mut free: Vec<(f32, f32)> = shut
            .iter()
            .zip(shut.iter().skip(1).copied().chain([TAU]))
            .map(|(&a, b)| (a + half, b - half))
            .filter(|(a, b)| b > a)
            .collect();
        if shut.is_empty() {
            free.push((0.0, TAU));
        }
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
        Node { parent, radius, clear: 0.0 }
    }

    #[test]
    fn nothing_lies_on_another_nor_on_a_line() {
        let mut nodes = vec![node(0, 9.0)];
        nodes.extend((0..6).map(|n| node(0, 2.0 + n as f32)));
        for folder in 1..6 {
            nodes.extend((0..folder * 7).map(|n| node(folder, 0.5 + (n % 3) as f32)));
        }
        // folders within folders, a chain and a crowd
        let deep = nodes.len() as u16;
        nodes.extend([2, deep, deep + 1, 2, 2].map(|parent| node(parent, 2.0)));
        for folder in deep..deep + 5 {
            nodes.extend((0..9).map(|_| node(folder, 0.7)));
        }
        for aspect in [0.5, 1.0, 2.0] {
            let at = pack(&nodes, 1.0, aspect);
            assert_eq!(at[0], [0.0; 2]);
            for (a, one) in nodes.iter().enumerate() {
                for (b, other) in nodes.iter().enumerate().skip(a + 1) {
                    let far = (at[a][0] - at[b][0]).hypot(at[a][1] - at[b][1]);
                    assert!(far >= one.radius + other.radius + 0.9, "{a} {b} {far}");
                }
                for (end, line) in nodes.iter().enumerate().skip(1) {
                    let start = usize::from(line.parent);
                    if a == end || a == start {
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
