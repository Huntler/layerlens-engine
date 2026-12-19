//! The reference ray tracer over the tree; the WGSL traversal follows it step by step.

use crate::bvh::EXP_BIAS;
use crate::{Bvh, GpuBead, GpuNode, bead_hit, bead_normal};

/// Where a ray meets a bead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeadHit {
    /// Distance along the ray.
    pub t: f32,
    /// Index into [`Bvh::beads`].
    pub bead: u32,
    /// Surface normal.
    pub normal: [f32; 3],
}

/// What a ray cost.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cost {
    /// Nodes visited.
    pub nodes: u64,
    /// Beads tested.
    pub beads: u64,
}

/// Slots of the node whose box the ray meets before `tmax`.
fn hit_slots(n: &GpuNode, ro: [f32; 3], inv: [f32; 3], tmin: f32, tmax: f32) -> u32 {
    let w = &n.0;
    let byte = |at: usize, s: usize| (w[at + s / 4] >> (8 * (s % 4)) & 255) as f32;
    let mut mask = 0;
    for s in 0..8 {
        let (mut a, mut b) = (tmin, tmax);
        for i in 0..3 {
            let step = 2f32.powi((w[3] >> (8 * i) & 255) as i32 - EXP_BIAS);
            let p = f32::from_bits(w[i]) - ro[i];
            let (l, h) = ((p + byte(8 + 2 * i, s) * step) * inv[i], (p + byte(14 + 2 * i, s) * step) * inv[i]);
            a = a.max(l.min(h));
            b = b.min(l.max(h));
        }
        // An empty slot has its low side above its high side, which min/max would turn around: skip it by its meta.
        let used = w[3] >> (24 + s) & 1 == 1 || w[6 + s / 4] >> (8 * (s % 4)) & 255 != 0;
        if used && a <= b * (1.0 + 4e-7) {
            mask |= 1 << s;
        }
    }
    mask
}

/// The closest accepted hit between `tmin` and `tmax`; `rd` is a unit vector.
pub fn trace(bvh: &Bvh, ro: [f32; 3], rd: [f32; 3], tmin: f32, tmax: f32, accept: impl Fn(&GpuBead) -> bool) -> Option<BeadHit> {
    trace_counted(bvh, ro, rd, [tmin, tmax], accept, &mut Cost::default())
}

/// [`trace`] with the cost of the ray.
#[doc(hidden)]
pub fn trace_counted(
    bvh: &Bvh,
    ro: [f32; 3],
    rd: [f32; 3],
    [tmin, tmax]: [f32; 2],
    accept: impl Fn(&GpuBead) -> bool,
    cost: &mut Cost,
) -> Option<BeadHit> {
    let inv = rd.map(|d| if d.abs() < 1e-12 { 1e12f32.copysign(d) } else { 1.0 / d });
    let oct = (0..3).fold(0u32, |o, i| o | u32::from(rd[i] < 0.0) << i);
    let mut best: Option<(f32, u32)> = None;
    let mut far = tmax;
    // Groups of siblings still to visit: (first child, hit slots | inner slots << 8).
    let mut stack: Vec<(u32, u32)> = vec![(0, 1 | 1 << 8)];
    while let Some((base, masks)) = stack.pop() {
        // The next slot in the ray's order.
        let slot = (0..8u32).map(|k| k ^ oct).find(|s| masks >> s & 1 == 1).unwrap_or(0);
        let left = masks & !(1 << slot);
        if left & 255 != 0 {
            stack.push((base, left));
        }
        let inner = masks >> 8 & 255;
        let node = &bvh.nodes[(base + (inner & ((1 << slot) - 1)).count_ones()) as usize];
        cost.nodes += 1;
        let hits = hit_slots(node, ro, inv, tmin, far);
        let imask = node.0[3] >> 24;
        for slot in (0..8u32).filter(|s| hits & !imask & (1 << s) != 0) {
            let meta = node.0[6 + slot as usize / 4] >> (8 * (slot % 4)) & 255;
            let first = node.0[5] + (meta & 31);
            for i in first..=first + (meta >> 5 & 3) {
                let b = &bvh.beads[i as usize];
                cost.beads += 1;
                if accept(b)
                    && let Some(t) = bead_hit(&b.unpack(), ro, rd, tmin, far)
                    && (best.is_none() || t < far)
                {
                    far = t;
                    best = Some((t, i));
                }
            }
        }
        if hits & imask != 0 {
            stack.push((node.0[4], hits & imask | imask << 8));
        }
        debug_assert!(stack.len() < 24);
    }
    best.map(|(t, bead)| {
        let p = [0, 1, 2].map(|i| ro[i] + rd[i] * t);
        BeadHit { t, bead, normal: bead_normal(&bvh.beads[bead as usize].unpack(), p) }
    })
}
