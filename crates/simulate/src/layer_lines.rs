//! Puts the layer lines into the beads: the nozzle wanders sideways as the lead screw turns, and it lands a little
//! higher or lower from one layer to the next, so every layer steps over the one below it.

use std::f32::consts::TAU;

use layerlens_beads::{Bead, BeadPrint};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::rng;

/// This stage's place in the random stream, so its numbers stay its own.
const TAG: u64 = 0x5A1E_7D3B_9240_C6F5;
/// How far the nozzle's height may be off at most, as a share of the layer's height.
const MAX_ERROR: f32 = 0.3;
/// The share of a layer's height its beads may lose at most; the width takes up the rest, so the volume stays.
const MIN_HEIGHT: f32 = 0.3;

/// What one layer does to its beads: the sideways shift of the nozzle, its height error, and its own Z.
#[derive(Clone, Copy)]
pub(crate) struct Step {
    /// The sideways shift of the whole layer, mm.
    pub shift: [f32; 2],
    /// How far the nozzle sits too high (or too low) on this layer, mm.
    pub error: f32,
    /// The layer's Z: its top and its height, mm.
    layer: [f32; 2],
}

/// Moves every bead onto the layer the machine really laid: sideways with the lead screw, and a little taller or
/// thinner where the nozzle's height was off. The layer table stays as it is. Independent of the thread count.
pub(crate) fn apply(print: &mut BeadPrint, cfg: &SimConfig) {
    let k = cfg.effects.layer_lines;
    if k == 0.0 || print.layers.is_empty() || print.layer_starts.len() < 2 {
        return;
    }
    let steps = steps(&print.layers, cfg, k);
    print.beads.par_iter_mut().for_each(|bead| {
        let i = bead.layer as usize;
        let Some(step) = steps.get(i) else { return };
        let below = if i > 0 { steps[i - 1].error } else { 0.0 };
        *bead = moved(bead, *step, below);
    });
}

/// What every layer does: the shift measured from the first layer, so that one stays put, and the height error of the
/// nozzle on that layer.
pub(crate) fn steps(layers: &[[f32; 2]], cfg: &SimConfig, k: f32) -> Vec<Step> {
    let shift = |z: f32| wobble(k * cfg.printer.z_wobble_mm, z, cfg.printer.z_pitch_mm);
    let base = shift(layers.first().map_or(0.0, |l| l[0]));
    layers
        .iter()
        .enumerate()
        .map(|(i, layer)| Step {
            shift: [shift(layer[0])[0] - base[0], shift(layer[0])[1] - base[1]],
            error: error(i, layer[1], cfg, k),
            layer: *layer,
        })
        .collect()
}

/// The sideways shift of the nozzle at `z`: `amplitude` mm around a circle of the lead screw's pitch.
fn wobble(amplitude: f32, z: f32, pitch: f32) -> [f32; 2] {
    if amplitude == 0.0 || pitch <= 0.0 {
        return [0.0; 2];
    }
    let p = TAU * z / pitch;
    [amplitude * p.cos(), amplitude * p.sin()]
}

/// The nozzle's height error on layer `i`: nothing at all on the first layer, and never more than 30 % of the height.
fn error(i: usize, height: f32, cfg: &SimConfig, k: f32) -> f32 {
    if i == 0 {
        return 0.0;
    }
    let e = k * cfg.printer.z_repeatability_mm * rng::gauss(cfg.seed, TAG, i as u64, 0);
    let limit = MAX_ERROR * height.max(0.0);
    e.clamp(-limit, limit)
}

/// A bead where the machine really put it: shifted sideways; its bottom moves by the height error of the layer below
/// and its top by this layer's, each in proportion to where that end sits in the layer, so the sublayers of one
/// layer still touch. A bead as high as its layer takes both errors in full.
fn moved(bead: &Bead, step: Step, below: f32) -> Bead {
    let full = (bead.height[0] - step.layer[1]).abs() < 1e-4;
    // A bead as high as its layer takes both errors in full.
    let (oa, ob) = if full {
        (below, step.error)
    } else {
        let off = |t: f32| below + (step.error - below) * t;
        (off(share_at(bead.a[2] - 0.5 * bead.height[0], step.layer)), off(share_at(bead.a[2] + 0.5 * bead.height[0], step.layer)))
    };
    let dz = 0.5 * (ob + oa);
    let end = |p: [f32; 3]| [p[0] + step.shift[0], p[1] + step.shift[1], p[2] + dz];
    let dh = ob - oa;
    let [wa, ha] = fit(bead.width[0], bead.height[0], dh);
    let [wb, hb] = fit(bead.width[1], bead.height[1], dh);
    Bead { a: end(bead.a), b: end(bead.b), width: [wa, wb], height: [ha, hb], ..*bead }
}

/// The share of the layer's height that `z` lies at, clamped to 0…1.
fn share_at(z: f32, layer: [f32; 2]) -> f32 {
    let [z_top, h] = layer;
    let t = (z - (z_top - h)) / h;
    if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
}

/// One end of a bead that grows or shrinks by `dh`: the height never falls below 30 % of what it was and the width
/// takes up the rest, so width times height, the volume of the bead, stays.
fn fit(width: f32, height: f32, dh: f32) -> [f32; 2] {
    if dh == 0.0 {
        return [width, height];
    }
    let tall = (height + dh).max(MIN_HEIGHT * height.max(0.0)).max(0.0);
    if !tall.is_finite() || tall <= 0.0 {
        return [width, 0.0];
    }
    [width * height / tall, tall]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Effects;
    use layerlens_beads::{FIRST, SEAM};

    const LAYERS: usize = 5;
    const HEIGHT: f32 = 0.2;

    /// A small print: five layers of 0.2 mm, three 10 mm beads side by side in each.
    fn small() -> BeadPrint {
        let (mut beads, mut layers) = (Vec::new(), Vec::new());
        for i in 0..LAYERS {
            let z_top = (i + 1) as f32 * HEIGHT;
            layers.push([z_top, HEIGHT]);
            for j in 0..3 {
                beads.push(Bead {
                    a: [0.0, 0.5 * j as f32, z_top - HEIGHT / 2.0],
                    b: [10.0, 0.5 * j as f32, z_top - HEIGHT / 2.0],
                    width: [0.45, 0.45],
                    height: [HEIGHT, HEIGHT],
                    joint: [0.0; 2],
                    layer: i as u16,
                    filament: 0,
                    feature: 0,
                    flags: if i == 0 && j == 0 { SEAM | FIRST } else { 0 },
                    gloss: 128,
                });
            }
        }
        let layer_starts = (0..=LAYERS).map(|i| (3 * i) as u32).collect();
        BeadPrint { beads, layer_starts, layers, layer_time: vec![0.2; LAYERS], ..Default::default() }
    }

    /// A config with the printer's own wobble and Z error and one strength.
    fn config(strength: f32, seed: u64) -> SimConfig {
        SimConfig { effects: Effects { layer_lines: strength, ..Effects::default() }, seed, ..SimConfig::default() }
    }

    /// The XY of a bead's start.
    fn xy(bead: &Bead) -> [f32; 2] {
        [bead.a[0], bead.a[1]]
    }

    /// How far the first bead of layer `i` stands from the first bead of layer 0.
    fn shift(print: &BeadPrint, i: usize) -> f32 {
        let (p, q) = (xy(&print.beads[3 * i]), xy(&print.beads[0]));
        (p[0] - q[0]).hypot(p[1] - q[1])
    }

    #[test]
    fn the_first_layer_stays_exactly_where_it_was() {
        let before = small();
        let mut after = small();
        apply(&mut after, &config(1.0, 7));
        assert_eq!(after.layer(0), before.layer(0), "layer 0 moved");
        // The layers above it do move, so the test is not passing on a print that never changed.
        assert!(after.layer(1) != before.layer(1));
        assert!(after.layer(4) != before.layer(4));
        // Nothing else of the print changes: the layer table and the layer times stay.
        assert_eq!(after.layers, before.layers);
        assert_eq!(after.layer_time, before.layer_time);
        assert_eq!(after.layer_starts, before.layer_starts);
    }

    #[test]
    fn the_layers_still_touch() {
        let mut print = small();
        apply(&mut print, &config(1.0, 7));
        for i in 0..LAYERS - 1 {
            let top = print.layer(i).iter().map(|b| b.a[2] + b.height[0] / 2.0).fold(f32::MIN, f32::max);
            let bottom = print.layer(i + 1).iter().map(|b| b.a[2] - b.height[0] / 2.0).fold(f32::MAX, f32::min);
            assert!((top - bottom).abs() < 1e-5, "layers {i} and {}: {top} vs {bottom}", i + 1);
        }
    }

    #[test]
    fn the_beads_keep_their_volume_and_their_floor() {
        let before = small();
        let mut print = small();
        // A Z error far beyond a real one, so the height floor of 30 % really binds.
        let mut cfg = config(3.0, 11);
        cfg.printer.z_repeatability_mm = 0.2;
        apply(&mut print, &cfg);
        for (was, now) in before.beads.iter().zip(&print.beads) {
            let old = was.width[0] * was.height[0];
            let new = now.width[0] * now.height[0];
            assert!((new - old).abs() < 1e-4 * old, "volume {old} -> {new}");
            assert!(now.height[0] >= MIN_HEIGHT * was.height[0] - 1e-6, "height {}", now.height[0]);
            assert!(now.width[0] > 0.0 && now.height[0] > 0.0 && now.a[2].is_finite());
        }
    }

    /// One layer of two 0.1 mm sublayer beads stacked over a 0.2 mm layer: they must still touch after `apply`.
    #[test]
    fn sublayers_of_one_layer_still_touch() {
        let bead = |y: f32, z: f32, height: f32, layer: u16| Bead {
            a: [0.0, y, z],
            b: [10.0, y, z],
            width: [0.45, 0.45],
            height: [height, height],
            joint: [0.0; 2],
            layer,
            filament: 0,
            feature: 0,
            flags: 0,
            gloss: 128,
        };
        let mut print = BeadPrint {
            beads: vec![bead(0.0, 0.1, HEIGHT, 0), bead(0.0, 0.25, HEIGHT / 2.0, 1), bead(0.0, 0.35, HEIGHT / 2.0, 1)],
            layer_starts: vec![0, 1, 3],
            layers: vec![[0.2, HEIGHT], [0.4, HEIGHT]],
            layer_time: vec![0.2; 2],
            bonds: Vec::new(),
            notes: Vec::new(),
        };
        apply(&mut print, &config(1.0, 7));
        let (lo, hi) = (&print.beads[1], &print.beads[2]);
        let top = lo.a[2] + lo.height[0] / 2.0;
        let bottom = hi.a[2] - hi.height[0] / 2.0;
        assert!((top - bottom).abs() < 1e-5, "the sublayers do not touch: {top} vs {bottom}");
    }

    #[test]
    fn no_strength_changes_nothing() {
        let before = small();
        let mut print = small();
        apply(&mut print, &config(0.0, 7));
        assert_eq!(print.beads, before.beads);
    }

    #[test]
    fn the_shift_follows_the_strength() {
        let mut one = small();
        let mut two = small();
        apply(&mut one, &config(1.0, 7));
        apply(&mut two, &config(2.0, 7));
        for i in 1..LAYERS {
            let (a, b) = (shift(&one, i), shift(&two, i));
            assert!((b - 2.0 * a).abs() < 1e-6, "layer {i}: {a} vs {b}");
            // The wobble goes around a circle of the lead screw's pitch: never more than twice its amplitude.
            let wobble = config(1.0, 7).printer.z_wobble_mm;
            assert!(a > 0.0 && a <= 2.0 * wobble + 1e-6, "layer {i}: {a}");
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_beads_and_another_does_not() {
        let mut a = small();
        let mut b = small();
        let mut c = small();
        apply(&mut a, &config(1.0, 42));
        apply(&mut b, &config(1.0, 42));
        apply(&mut c, &config(1.0, 43));
        assert_eq!(a.beads, b.beads, "the same seed gave another result");
        assert_ne!(a.beads, c.beads, "another seed gave the same result");
    }
}
