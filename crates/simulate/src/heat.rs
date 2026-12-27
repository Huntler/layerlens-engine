//! Heat: how warm the plastic below still is when a bead lands on it. Short layers and a slow fan leave it soft, which
//! shows as gloss and as layers that shrink more than their neighbours.
//!
//! One bead cools like a lump: `T = Tb + (Tn − Tb)·e^(−t/τ)`, `τ = ρ·c·(A/P)/h`. The base `Tb` runs from the bed's
//! temperature to the air's over the first centimetre or two.

use layerlens_beads::BeadPrint;
use layerlens_toolpath::{MachineState, Motion, Toolpaths};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::lay::Laid;
use crate::materials::MaterialProps;
use crate::melt::Melt;

/// Cell of the grid that remembers when plastic last landed, mm.
const CELL: f32 = 2.0;
/// The bed's warmth fades over this height, mm (estimated).
pub(crate) const BED_REACH: f32 = 10.0;
/// Heat carried off by still air and by radiation, W/(m²·K) (fitted to measured PLA, arXiv:2305.04307), and what a full part fan adds
/// (from the cooling of a line of PLA seen by an infrared camera, Herder et al., Smart Mater. Struct. 2026, 35, 065039).
pub(crate) const STILL: f32 = 25.0;
pub(crate) const FAN: f32 = 135.0;
/// Speed at which a surface has its neutral gloss, mm/s (estimated).
const NEUTRAL_SPEED: f32 = 120.0;
/// How far in from its edge a layer still shrinks against the one it is fused to, mm (estimated).
const REACH: f32 = 10.0;
/// Temperatures to take when the file names none, °C.
const BED_C: f32 = 60.0;

/// The temperatures around the print and, if the config sets one, in the nozzle, °C.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Air {
    pub bed_c: f32,
    pub air_c: f32,
    pub nozzle_c: Option<f32>,
}

impl Air {
    /// From the config and the temperatures the print sets: the warmest bed while it lays plastic.
    pub fn new(motion: &Motion, cfg: &SimConfig) -> Self {
        let bed = motion.states.iter().map(|s| s.bed_c).fold(0.0, f32::max);
        let chamber = motion.states.iter().map(|s| s.chamber_c).fold(0.0, f32::max);
        let air_c = cfg.printer.chamber_c.unwrap_or(if chamber > 0.0 { chamber } else { cfg.printer.ambient_c });
        Air { bed_c: if bed > 0.0 { bed } else { BED_C }, air_c, nozzle_c: cfg.printer.nozzle_c }
    }

    /// Temperature of the nozzle: the config's, else the file's, else the material's usual one.
    pub fn nozzle(&self, state: Option<&MachineState>, material: &MaterialProps) -> f32 {
        self.nozzle_c.or_else(|| state.map(|s| s.nozzle_c).filter(|t| *t > 0.0)).unwrap_or(material.nozzle_c)
    }

    /// What a bead at height `z` cools down to.
    pub fn base(&self, z: f32) -> f32 {
        self.air_c + (self.bed_c - self.air_c) * (-z.max(0.0) / BED_REACH).exp()
    }
}

/// Cooling time of a `width` × `height` bead, s.
pub(crate) fn cooling_s(material: &MaterialProps, width: f32, height: f32, fan: f32) -> f32 {
    // g/cm³ · J/(g·K) is 10⁶ J/(m³·K), and A/P comes in mm.
    let area_by_rim = width * height / (2.0 * (width + height));
    material.density_g_cm3 * material.heat_capacity_j_gk * area_by_rim * 1e3 / (STILL + FAN * fan.clamp(0.0, 1.0))
}

/// Per bead: how soft the plastic under it still is, 0 (cold or just set) to 1 (as hot as the nozzle), and how far it
/// is above the temperature it ends at, K, counted from where the plastic sets: softer plastic builds up no strain. `sinks`: how far the bead itself would sink before it sets if it hung in the
/// air, 1 for PLA at its usual temperature with the fan.
pub(crate) struct Warmth {
    pub soft: Vec<f32>,
    pub above: Vec<f32>,
    pub sinks: Vec<f32>,
}

/// Follows the print through time. One pass over all beads: every layer needs the one before.
pub(crate) fn warmth(print: &BeadPrint, laid: &[Laid], motion: &Motion, materials: &[MaterialProps], air: &Air) -> Warmth {
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for b in &print.beads {
        for p in [b.a, b.b] {
            for k in 0..2 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
    }
    let mut out = Warmth { soft: vec![0.0; print.beads.len()], above: vec![0.0; print.beads.len()], sinks: vec![1.0; print.beads.len()] };
    if print.beads.is_empty() {
        return out;
    }
    let columns = ((high[0] - low[0]) / CELL) as usize + 1;
    let rows = ((high[1] - low[1]) / CELL) as usize + 1;
    let cell = |x: f32, y: f32| {
        let (i, j) = (((x - low[0]) / CELL).max(0.0) as usize, ((y - low[1]) / CELL).max(0.0) as usize);
        j.min(rows - 1) * columns + i.min(columns - 1)
    };
    let mut last = vec![f32::NEG_INFINITY; columns * rows];
    let unknown = crate::materials::GENERIC;
    for l in 0..print.layers.len() {
        let range = print.layer_starts[l] as usize..print.layer_starts[l + 1] as usize;
        let base = air.base(print.layers[l][0]);
        // The same for all lines of one state, but for their width.
        let mut known: Option<((u32, u8), f32)> = None;
        for i in range.clone() {
            let b = &print.beads[i];
            let ago = laid[i].time - last[cell((b.a[0] + b.b[0]) * 0.5, (b.a[1] + b.b[1]) * 0.5)];
            let state = motion.moves.get(laid[i].by as usize).and_then(|m| motion.states.get(m.state as usize));
            let material = materials.get(b.filament as usize).unwrap_or(&unknown);
            let nozzle = air.nozzle(state, material);
            let tau = cooling_s(material, b.width[0], b.height[0], state.map_or(1.0, |s| s.fan));
            let above = (nozzle - base) * (-ago.max(0.0) / tau).exp();
            let key = (motion.moves.get(laid[i].by as usize).map_or(u32::MAX, |m| m.state), b.filament);
            let sinks = match known.filter(|k| k.0 == key) {
                Some(k) => k.1,
                None => Melt::strand(material, nozzle, base, 0.9 * b.width[0].min(b.width[1]).max(0.2), state.map_or(1.0, |s| s.fan)).sinks(),
            };
            known = Some((key, sinks));
            out.sinks[i] = sinks;
            out.above[i] = above.min((material.set_temp_c - base).max(0.0));
            out.soft[i] = ((base + above - material.set_temp_c) / (nozzle - material.set_temp_c).max(1.0)).clamp(0.0, 1.0);
        }
        for i in range {
            let b = &print.beads[i];
            let n = ((b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]) / CELL).ceil().max(1.0);
            for k in 0..=n as usize {
                let f = k as f32 / n;
                let c = cell(b.a[0] + (b.b[0] - b.a[0]) * f, b.a[1] + (b.b[1] - b.a[1]) * f);
                last[c] = last[c].max(laid[i].time);
            }
        }
    }
    out
}

/// Gloss: a slow nozzle and a soft ground leave a smooth, shiny skin, a fast one tears it dull.
pub(crate) fn gloss(print: &mut BeadPrint, laid: &[Laid], warmth: &Warmth, materials: &[MaterialProps], strength: f32) {
    print.beads.par_iter_mut().zip(laid).zip(&warmth.soft).for_each(|((b, l), soft)| {
        let material = materials.get(b.filament as usize).map_or(1.0, |m| m.gloss);
        let slow = if l.speed > 0.0 { (NEUTRAL_SPEED / l.speed.max(10.0)).log2() } else { 0.0 };
        let change = (material - 1.0) + 0.12 * slow + 0.6 * soft;
        b.gloss = (128.0 * (1.0 + strength * change).clamp(0.3, 1.99)) as u8;
    });
}

/// Hot layers shrink more once they cool, so a layer that had less time than its neighbours ends up narrower: the line
/// where Benchy's hull becomes its cabin. The layer is fused to the one below, so only the last [`REACH`] at its edges
/// gives way: the step stays a few hundredths of a millimetre, however long the part is.
pub(crate) fn shrink(print: &mut BeadPrint, warmth: &Warmth, materials: &[MaterialProps], paths: &Toolpaths, strength: f32) {
    let [cx, cy, _] = paths.model_bounds.center();
    let starts = print.layer_starts.clone();
    let mut layers = Vec::with_capacity(starts.len());
    let mut rest = print.beads.as_mut_slice();
    for w in starts.windows(2) {
        let (layer, tail) = rest.split_at_mut((w[1] - w[0]) as usize);
        layers.push((w[0] as usize, layer));
        rest = tail;
    }
    layers.into_par_iter().for_each(|(first, beads)| {
        let (mut sum, mut length) = (0.0f64, 0.0f64);
        for (i, b) in beads.iter().enumerate() {
            let len = f64::from((b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]));
            let expansion = materials.get(b.filament as usize).map_or(0.0, |m| m.expansion_per_k);
            sum += len * f64::from(warmth.above[first + i] * expansion);
            length += len;
        }
        let strain = strength * (sum / length.max(1e-9)) as f32;
        for b in beads {
            for p in [&mut b.a, &mut b.b] {
                p[0] -= strain * (p[0] - cx).clamp(-REACH, REACH);
                p[1] -= strain * (p[1] - cy).clamp(-REACH, REACH);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::PLA;
    use layerlens_beads::Bead;
    use layerlens_toolpath::Bounds;

    /// Two layers of one bead each along X, from the centre to `x`.
    fn wall(x: f32) -> (BeadPrint, Toolpaths) {
        let bead = |layer: u16| {
            let z = 0.2 * f32::from(layer) + 0.1;
            Bead {
                a: [0.0, 0.0, z],
                b: [x, 0.0, z],
                width: [0.42; 2],
                height: [0.2; 2],
                joint: [0.0; 2],
                layer,
                filament: 0,
                feature: 0,
                flags: 0,
                gloss: 128,
            }
        };
        let print = BeadPrint {
            beads: vec![bead(0), bead(1)],
            layer_starts: vec![0, 1, 2],
            layers: vec![[0.2, 0.2], [0.4, 0.2]],
            layer_time: vec![1.0; 2],
            ..Default::default()
        };
        let bounds = Bounds { min: [-x, -1.0, 0.0], max: [x, 1.0, 0.4] };
        let paths = Toolpaths {
            layers: Vec::new(),
            tools: Vec::new(),
            header: Default::default(),
            bounds,
            model_bounds: bounds,
            report: Default::default(),
            motion: None,
            objects: Vec::new(),
        };
        (print, paths)
    }

    /// How far the ends of a cold and of a warm layer move in when they reach `x` mm from the centre.
    fn moves_in(x: f32) -> [f32; 2] {
        let (mut print, paths) = wall(x);
        let warmth = Warmth { soft: vec![0.0; 2], above: vec![0.0, 35.0], sinks: vec![1.0; 2] };
        shrink(&mut print, &warmth, &[PLA], &paths, 1.0);
        [x - print.beads[0].b[0], x - print.beads[1].b[0]]
    }

    #[test]
    fn a_warm_layer_steps_in_only_a_little_however_long_the_part() {
        let strain = 35.0 * PLA.expansion_per_k;
        for (x, gives) in [(5.0, 5.0), (30.0, REACH), (100.0, REACH)] {
            let [cold, warm] = moves_in(x);
            assert_eq!(cold, 0.0);
            assert!((warm - strain * gives).abs() < 2e-5, "{x} mm: {warm}");
            assert!(warm > 0.0 && warm < 0.03, "{x} mm: {warm}");
        }
    }

    #[test]
    fn plastic_above_its_setting_temperature_builds_up_no_strain() {
        let (print, _) = wall(20.0);
        let air = Air { bed_c: 25.0, air_c: 25.0, nozzle_c: Some(215.0) };
        // The second layer lands at once, on plastic as hot as the nozzle.
        let warmth = warmth(&print, &[Laid::default(); 2], &Motion::default(), &[PLA], &air);
        assert_eq!(warmth.above[0], 0.0);
        assert!((warmth.above[1] - (PLA.set_temp_c - 25.0)).abs() < 1e-3, "{}", warmth.above[1]);
        assert!((warmth.soft[1] - 1.0).abs() < 1e-3, "{}", warmth.soft[1]);
    }

    #[test]
    fn pla_cools_in_seconds() {
        // Expected: about a second with the fan, 7 s without.
        assert!((cooling_s(&PLA, 0.42, 0.2, 1.0) - 1.11).abs() < 0.05);
        assert!((cooling_s(&PLA, 0.42, 0.2, 0.0) - 7.1).abs() < 0.2);
    }

    #[test]
    fn the_bed_warms_the_bottom_only() {
        let air = Air { bed_c: 60.0, air_c: 25.0, nozzle_c: None };
        assert!((air.base(0.0) - 60.0).abs() < 1e-3);
        assert!(air.base(50.0) < 26.0);
    }
}
