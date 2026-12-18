//! Closed lines of equal depth (marching squares).

use crate::field::Field;

const NONE: u32 = u32::MAX;

/// The loops where the depth is `level` (positive), counter-clockwise round what is deeper. Points that move a loop by
/// less than `tolerance` mm are dropped.
pub(crate) fn loops(field: &Field, level: f32, tolerance: f32) -> Vec<Vec<[f32; 2]>> {
    let mut next = crossings(field, level);
    let mut out = Vec::new();
    for start in 0..next.len() {
        let mut points = Vec::new();
        let mut e = start;
        while next[e] != NONE {
            points.push(crossing(field, level, e));
            e = std::mem::replace(&mut next[e], NONE) as usize;
        }
        if points.len() > 2 {
            out.push(simplify(&points, tolerance));
        }
    }
    out
}

/// For every lattice edge the contour crosses, the edge it crosses next. Edge 2i runs from sample i along x, 2i + 1 along
/// y. The outermost samples are never inside, so every contour closes.
fn crossings(field: &Field, level: f32) -> Vec<u32> {
    let [w, h] = field.size;
    let mut next = vec![NONE; 2 * w * h];
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let i = y * w + x;
            let inside = |i: usize| usize::from(field.depth[i] >= level);
            let case = inside(i) | inside(i + 1) << 1 | inside(i + w + 1) << 2 | inside(i + w) << 3;
            let (bottom, right, top, left) = (2 * i, 2 * (i + 1) + 1, 2 * (i + w), 2 * i + 1);
            // Each step keeps the deeper side on its left. Where two opposite corners are inside, they stay apart.
            let mut go = |from: usize, to: usize| next[from] = to as u32;
            match case {
                1 => go(bottom, left),
                2 => go(right, bottom),
                3 => go(right, left),
                4 => go(top, right),
                5 => {
                    go(bottom, left);
                    go(top, right);
                }
                6 => go(top, bottom),
                7 => go(top, left),
                8 => go(left, top),
                9 => go(bottom, top),
                10 => {
                    go(right, bottom);
                    go(left, top);
                }
                11 => go(right, top),
                12 => go(left, right),
                13 => go(bottom, right),
                14 => go(left, bottom),
                _ => {}
            }
        }
    }
    next
}

/// Where the contour crosses a lattice edge.
fn crossing(field: &Field, level: f32, edge: usize) -> [f32; 2] {
    let (i, w) = (edge / 2, field.size[0]);
    let axis = edge % 2;
    let (a, b) = (field.depth[i], field.depth[if axis == 0 { i + 1 } else { i + w }]);
    let mut p = field.point(i % w, i / w);
    p[axis] += field.step[axis] * (level - a) / (b - a);
    p
}

/// Drops points of a closed loop that lie within `tolerance` of the line between the points kept (Douglas–Peucker).
fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    let far = (0..points.len()).max_by(|&a, &b| distance(points[a], points[0], points[0]).total_cmp(&distance(points[b], points[0], points[0])));
    let far = far.unwrap_or(0);
    let closed: Vec<[f32; 2]> = points.iter().copied().chain([points[0]]).collect();
    let mut keep = vec![false; points.len()];
    (keep[0], keep[far]) = (true, true);
    let mut todo = vec![(0, far), (far, points.len())];
    while let Some((a, b)) = todo.pop() {
        let off = |i: usize| distance(closed[i], closed[a], closed[b]);
        let Some(worst) = (a + 1..b).max_by(|&i, &j| off(i).total_cmp(&off(j))) else { continue };
        if off(worst) > tolerance {
            keep[worst] = true;
            todo.extend([(a, worst), (worst, b)]);
        }
    }
    points.iter().zip(keep).filter_map(|(&p, k)| k.then_some(p)).collect()
}

/// Distance from `p` to the line piece `ab`.
fn distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let len2 = d[0] * d[0] + d[1] * d[1];
    let t = if len2 > 0.0 { ((q[0] * d[0] + q[1] * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (q[0] - d[0] * t).hypot(q[1] - d[1] * t)
}
