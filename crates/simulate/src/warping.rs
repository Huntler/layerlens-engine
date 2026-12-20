//! Warping: every layer shrinks on the cooler part under it and bends it like a bimetal strip. Where that pulls harder
//! than the bed holds, the corners lift.
//!
//! A layer of thickness `h` on a height `H` bends it by `Δκ = 6·ε·h·H / (H + h)³` (our own simplified beam model). The
//! nozzle lays each new layer down flat, so a layer only bends by what is printed above it and the top stays level.

use layerlens_beads::{Bead, BeadPrint, SEAM, STRING};
use layerlens_toolpath::Feature;
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::heat::Air;
use crate::materials::MaterialProps;

/// Cell of the footprint, mm.
const CELL: f32 = 2.0;
/// What is left of the stress once the plastic has crept (estimated).
const RELAX: f32 = 0.1;
/// Free lift the bed holds down at an adhesion of 1, mm, and what a brim adds as a factor (estimated, so that a 10 cm
/// plate of PLA on a warm bed just stays down).
const HOLD: f32 = 1.0;
const BRIM: f32 = 2.0;
/// Beyond this a print has come off the bed, which is not simulated, mm.
const MOST: f32 = 3.0;
/// Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance.
const LONGEST: f32 = 5.0;
const TOLERANCE: f32 = 0.005;

/// One connected thing on the bed.
#[derive(Clone, Copy, Debug)]
struct Body {
    centre: [f32; 2],
    /// Distance of its farthest contact with the bed from the centre, mm.
    reach: f32,
    /// It lifts from this distance on, by `scale` of the free bending.
    from: f32,
    scale: f32,
}

/// The print seen from above, in cells: 0 empty, else the number of the body plus one.
struct Footprint {
    low: [f32; 2],
    size: [usize; 2],
    body: Vec<u32>,
}

impl Footprint {
    fn cell(&self, x: f32, y: f32) -> usize {
        let at = |v: f32, k: usize| (((v - self.low[k]) / CELL).max(0.0) as usize).min(self.size[k] - 1);
        at(y, 1) * self.size[0] + at(x, 0)
    }

    /// The cells around one, itself included.
    fn around(&self, c: usize) -> impl Iterator<Item = usize> + use<> {
        let [nx, ny] = self.size;
        let (i, j) = (c % nx, c / nx);
        (j.saturating_sub(1)..(j + 2).min(ny)).flat_map(move |j| (i.saturating_sub(1)..(i + 2).min(nx)).map(move |i| j * nx + i))
    }

    /// The cells a bead passes.
    fn passes(&self, b: &Bead) -> impl Iterator<Item = usize> {
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let n = d[0].hypot(d[1]).ceil().max(1.0) as usize;
        (0..=n).map(move |k| k as f32 / n as f32).map(move |f| self.cell(b.a[0] + d[0] * f, b.a[1] + d[1] * f))
    }
}

/// Whether a bead belongs to something that can warp.
fn counts(b: &Bead) -> bool {
    b.flags & STRING == 0 && b.feature != Feature::WipeTower as u8 && b.feature != Feature::SkirtBrim as u8
}

/// Bends the print. `material` is what most of it is made of.
pub(crate) fn apply(print: &mut BeadPrint, cfg: &SimConfig, material: &MaterialProps, air: &Air) {
    let bend = curvatures(&print.layers, material, air, cfg.effects.warping);
    if bend.first().is_none_or(|k| *k <= 0.0) {
        return;
    }
    let Some((ground, bodies)) = bodies(print, bend[0], cfg.printer.bed_adhesion) else { return };
    if bodies.iter().all(|b| b.from >= b.reach) {
        return;
    }
    let lift = |body: &Body, l: usize, p: [f32; 3]| {
        let r = (p[0] - body.centre[0]).hypot(p[1] - body.centre[1]).min(body.reach);
        0.5 * bend[l] * body.scale * (r - body.from).max(0.0).powi(2)
    };
    let per_layer: Vec<Vec<Bead>> = (0..print.layers.len())
        .into_par_iter()
        .map(|l| {
            let beads = print.layer(l);
            let mut out = Vec::with_capacity(beads.len());
            for b in beads {
                let middle = ground.cell((b.a[0] + b.b[0]) * 0.5, (b.a[1] + b.b[1]) * 0.5);
                let still = b.feature == Feature::WipeTower as u8 || b.flags & STRING != 0;
                // A brim lies next to its body.
                let number = std::iter::once(middle).chain(ground.around(middle)).map(|c| ground.body[c]).find(|n| *n > 0);
                match number.map(|n| bodies[n as usize - 1]).filter(|body| !still && body.from < body.reach) {
                    Some(body) => raise(b, |p| lift(&body, l, p), &mut out),
                    None => out.push(*b),
                }
            }
            out
        })
        .collect();
    let mut beads = Vec::with_capacity(print.beads.len());
    let mut layer_starts = vec![0u32];
    for layer in per_layer {
        beads.extend(layer);
        layer_starts.push(beads.len() as u32);
    }
    print.beads = beads;
    print.layer_starts = layer_starts;
}

/// How much every layer ends up bent, 1/mm: by all that shrinks above it.
fn curvatures(layers: &[[f32; 2]], material: &MaterialProps, air: &Air, strength: f32) -> Vec<f32> {
    let mut out = vec![0.0; layers.len()];
    let mut sum = 0.0f32;
    for (i, [top, h]) in layers.iter().enumerate().rev() {
        out[i] = sum * strength;
        let below = top - h;
        if i > 0 && below > 0.0 {
            let colder = (material.set_temp_c - air.base(below)).max(0.0);
            let shrink = material.expansion_per_k * material.warp_tendency * colder * RELAX;
            sum += 6.0 * shrink * h * below / (below + h).powi(3);
        }
    }
    out
}

/// Finds what stands on the bed, through all layers so that a part and its supports are one, and how much of it the bed
/// cannot hold.
fn bodies(print: &BeadPrint, bend: f32, adhesion: f32) -> Option<(Footprint, Vec<Body>)> {
    let ends = || print.beads.iter().filter(|b| counts(b) || b.layer == 0).flat_map(|b| [b.a, b.b]);
    let low = ends().fold([f32::INFINITY; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
    let high = ends().fold([f32::NEG_INFINITY; 2], |m, p| [m[0].max(p[0]), m[1].max(p[1])]);
    if !(low[0].is_finite() && high[0].is_finite()) {
        return None;
    }
    let size = [0, 1].map(|k| ((high[k] - low[k]) / CELL) as usize + 1);
    let mut ground = Footprint { low, size, body: vec![0; size[0] * size[1]] };
    let mut filled = vec![false; ground.body.len()];
    for b in print.beads.iter().filter(|b| counts(b)) {
        ground.passes(b).for_each(|c| filled[c] = true);
    }
    let mut count = 0;
    let mut open = Vec::new();
    for c in 0..filled.len() {
        if filled[c] && ground.body[c] == 0 {
            count += 1;
            ground.body[c] = count;
            open.push(c);
            while let Some(c) = open.pop() {
                for n in ground.around(c) {
                    if filled[n] && ground.body[n] == 0 {
                        ground.body[n] = count;
                        open.push(n);
                    }
                }
            }
        }
    }
    // What touches the bed, and which bodies have a brim around them.
    let mut boxes = vec![[f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY]; count as usize];
    let mut brim = vec![false; count as usize];
    let body = |p: [f32; 3]| ground.body[ground.cell(p[0], p[1])] as usize;
    for b in print.layer(0) {
        if counts(b) {
            for p in [b.a, b.b] {
                let x = &mut boxes[body(p) - 1];
                *x = [x[0].min(p[0]), x[1].min(p[1]), x[2].max(p[0]), x[3].max(p[1])];
            }
        } else if b.feature == Feature::SkirtBrim as u8 {
            let beside = ground.passes(b).flat_map(|c| ground.around(c)).map(|c| ground.body[c]).find(|n| *n > 0);
            beside.into_iter().for_each(|n| brim[n as usize - 1] = true);
        }
    }
    let mut out: Vec<Body> =
        boxes.iter().map(|x| Body { centre: [(x[0] + x[2]) * 0.5, (x[1] + x[3]) * 0.5], reach: 0.0, from: 0.0, scale: 1.0 }).collect();
    for b in print.layer(0).iter().filter(|b| counts(b)) {
        for p in [b.a, b.b] {
            let o = &mut out[body(p) - 1];
            o.reach = o.reach.max((p[0] - o.centre[0]).hypot(p[1] - o.centre[1]));
        }
    }
    for (o, brim) in out.iter_mut().zip(brim) {
        let hold = HOLD * adhesion * if brim { BRIM } else { 1.0 };
        o.from = (2.0 * hold / bend).sqrt();
        let most = 0.5 * bend * (o.reach - o.from).max(0.0).powi(2);
        o.scale = if most > MOST { MOST / most } else { 1.0 };
    }
    Some((ground, out))
}

/// Raises a bead by `lift`, cut into pieces where it has to bend.
fn raise(b: &Bead, lift: impl Fn([f32; 3]) -> f32, out: &mut Vec<Bead>) {
    let mix = |u: f32, v: f32, f: f32| u + (v - u) * f;
    let point = |f: f32| [0, 1, 2].map(|k| mix(b.a[k], b.b[k], f));
    let len = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
    let (la, lb) = (lift(b.a), lift(b.b));
    let off = |f: f32| (lift(point(f)) - mix(la, lb, f)).abs() > TOLERANCE;
    let n = if len > LONGEST && [0.25, 0.5, 0.75].into_iter().any(off) { (len / LONGEST).ceil() as usize } else { 1 };
    for k in 0..n {
        let f = [k, k + 1].map(|k| k as f32 / n as f32);
        let end = |f: f32| {
            let p = point(f);
            [p[0], p[1], p[2] + lift(p)]
        };
        out.push(Bead {
            a: end(f[0]),
            b: end(f[1]),
            width: f.map(|f| mix(b.width[0], b.width[1], f)),
            height: f.map(|f| mix(b.height[0], b.height[1], f)),
            joint: [if k == 0 { b.joint[0] } else { 0.0 }, if k + 1 == n { b.joint[1] } else { 0.0 }],
            flags: if k == 0 { b.flags } else { b.flags & !SEAM },
            ..*b
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{ABS, PLA};

    /// Plates of `size` mm with their lower left corners at `at`, as lines 1 mm apart, 100 layers high.
    fn plates(size: f32, at: &[f32]) -> BeadPrint {
        let mut p = BeadPrint { layer_starts: vec![0], ..Default::default() };
        for l in 0..100u16 {
            let top = f32::from(l + 1) * 0.2;
            for x in at {
                for i in 0..=size as usize {
                    p.beads.push(Bead {
                        a: [*x, i as f32, top - 0.1],
                        b: [x + size, i as f32, top - 0.1],
                        width: [0.4; 2],
                        height: [0.2; 2],
                        joint: [0.0; 2],
                        layer: l,
                        filament: 0,
                        feature: Feature::Bottom as u8,
                        flags: 0,
                        gloss: 128,
                    });
                }
            }
            p.layer_starts.push(p.beads.len() as u32);
            p.layers.push([top, 0.2]);
            p.layer_time.push(30.0);
        }
        p
    }

    /// The bent print, and how far its first layer lifts.
    fn warp(mut print: BeadPrint, material: &MaterialProps, bed_c: f32, adhesion: f32) -> (BeadPrint, f32) {
        let mut cfg = SimConfig::default();
        cfg.printer.bed_adhesion = adhesion;
        apply(&mut print, &cfg, material, &Air { bed_c, air_c: 25.0, nozzle_c: None });
        let lift = print.layer(0).iter().flat_map(|b| [b.a[2], b.b[2]]).fold(0.0, f32::max) - 0.1;
        (print, lift)
    }

    #[test]
    fn abs_lifts_and_pla_stays() {
        let (abs, lift) = warp(plates(100.0, &[0.0]), &ABS, 100.0, 1.0);
        assert!(lift > 0.2 && lift <= MOST + 1e-3, "{lift}");
        assert!(warp(plates(100.0, &[0.0]), &PLA, 60.0, 1.0).0.beads == plates(100.0, &[0.0]).beads, "PLA moved");
        // Up at the corners only, never down, and flat on top.
        for b in abs.layer(0) {
            for p in [b.a, b.b] {
                assert!(p[2] >= 0.1 - 1e-5);
                assert!((p[0] - 50.0).hypot(p[1] - 50.0) > 10.0 || p[2] < 0.1 + 1e-5);
            }
        }
        assert!(abs.layer(99).iter().all(|b| (b.a[2] - 19.9).abs() < 1e-3));
        // No cracks within a line.
        assert!(abs.layer(0).windows(2).all(|w| w[0].b == w[1].a || w[0].a[1] != w[1].a[1]));
    }

    #[test]
    fn adhesion_size_and_shrinkage_decide() {
        let lift = |print, material: &MaterialProps, adhesion| warp(print, material, 100.0, adhesion).1;
        let usual = lift(plates(60.0, &[0.0]), &ABS, 1.0);
        assert!(lift(plates(60.0, &[0.0]), &ABS, 0.3) > usual + 0.05);
        assert!(lift(plates(100.0, &[0.0]), &ABS, 1.0) > usual);
        // Two small plates are two bodies, not a long one.
        assert!((lift(plates(60.0, &[0.0, 80.0]), &ABS, 1.0) - usual).abs() < 1e-3);
        assert!(lift(plates(60.0, &[0.0]), &MaterialProps { expansion_per_k: 0.0, ..ABS }, 0.0).abs() < 1e-5);
    }
}
