//! Puts the ringing into the beads: each bead is moved sideways with the nozzle and cut where it bends.

use layerlens_beads::{Bead, BeadPrint, SEAM, join};
use layerlens_toolpath::{Motion, Segment, Toolpaths};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::plan::Planned;
use crate::ringing::Ringing;

/// A cut bead may miss the nozzle's real path by this much, mm.
const TOLERANCE: f32 = 0.005;
/// The ringing is looked at this often per period.
const PER_PERIOD: f32 = 16.0;
/// Segments shorter than this have no bead, as in [`layerlens_beads::nominal`].
const MIN_LEN: f32 = 1e-5;

/// A look at a bead: how far along it (0 to 1) and where the nozzle is off to.
type Sample = (f32, [f32; 2]);

/// Moves the nominal beads of `paths` to where the ringing nozzle puts them.
pub(crate) fn apply(paths: &Toolpaths, motion: &Motion, plan: &[Planned], cfg: &SimConfig, print: BeadPrint) -> BeadPrint {
    let ringing = Ringing::new(plan, &cfg.printer);
    let rate = PER_PERIOD * cfg.printer.x.frequency_hz.max(cfg.printer.y.frequency_hz);
    let per_layer: Vec<Vec<Bead>> = paths
        .layers
        .par_iter()
        .enumerate()
        .map(|(l, layer)| {
            let beads = print.layer(l);
            let mut out = Vec::with_capacity(beads.len() * 3 / 2);
            let Some(moves) = motion.segment_moves.get(l) else { return beads.to_vec() };
            let deposited = layer.segments.iter().zip(moves).filter(|(s, _)| s.length() >= MIN_LEN);
            let mut samples = Vec::new();
            for (bead, (segment, &m)) in beads.iter().zip(deposited) {
                look(&ringing, motion, plan, (segment, m as usize), rate, &mut samples);
                samples.iter_mut().for_each(|s| s.1 = s.1.map(|x| x * cfg.effects.ghosting));
                cut(bead, &samples, &mut out);
            }
            join(&mut out);
            out
        })
        .collect();
    let mut layer_starts = Vec::with_capacity(per_layer.len() + 1);
    layer_starts.push(0u32);
    let mut beads = Vec::with_capacity(per_layer.iter().map(Vec::len).sum());
    for layer in per_layer {
        beads.extend(layer);
        layer_starts.push(beads.len() as u32);
    }
    BeadPrint { beads, layer_starts, ..print }
}

/// Samples the ringing along one segment, both ends included.
fn look(ringing: &Ringing, motion: &Motion, plan: &[Planned], (segment, m): (&Segment, usize), rate: f32, out: &mut Vec<Sample>) {
    out.clear();
    let Some(p) = plan.get(m).filter(|p| p.len > 0.0) else {
        out.extend([(0.0, [0.0; 2]), (1.0, [0.0; 2])]);
        return;
    };
    let from = if m > 0 { motion.moves[m - 1].to } else { motion.start };
    // Where on its move the segment lies: normally all of it.
    let along = |q: [f32; 2]| ((q[0] - from[0]) * p.dir[0] + (q[1] - from[1]) * p.dir[1]).clamp(0.0, p.len);
    let (a, b) = (along(segment.a), along(segment.b));
    let n = ((b - a).abs() * rate / p.vc.max(1.0)).ceil().max(1.0) as usize;
    for k in 0..=n {
        let f = k as f32 / n as f32;
        out.push((f, ringing.offset(m, p.time_at(a + (b - a) * f))));
    }
}

/// Cuts `bead` into as few straight pieces as follow the samples within the tolerance.
fn cut(bead: &Bead, samples: &[Sample], out: &mut Vec<Bead>) {
    let d = [bead.b[0] - bead.a[0], bead.b[1] - bead.a[1]];
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt().max(MIN_LEN);
    // Only the sideways part bends a bead.
    let side = |o: [f32; 2]| (o[1] * d[0] - o[0] * d[1]) / len;
    let mix = |v: [f32; 2], f: f32| v[0] + (v[1] - v[0]) * f;
    let point = |(f, o): Sample| [bead.a[0] + d[0] * f + o[0], bead.a[1] + d[1] * f + o[1], bead.a[2] + (bead.b[2] - bead.a[2]) * f];
    let mut from = 0;
    while from + 1 < samples.len() {
        let (f0, s0) = (samples[from].0, side(samples[from].1));
        // The slopes of all lines from here that pass every sample so far closely enough.
        let (mut low, mut high) = (f32::NEG_INFINITY, f32::INFINITY);
        let mut to = from + 1;
        for (k, sample) in samples.iter().enumerate().skip(from + 1) {
            let (df, ds) = (sample.0 - f0, side(sample.1) - s0);
            if (low..=high).contains(&(ds / df)) {
                to = k;
            }
            low = low.max((ds - TOLERANCE) / df);
            high = high.min((ds + TOLERANCE) / df);
            if low > high {
                break;
            }
        }
        let (a, b) = (samples[from], samples[to]);
        out.push(Bead {
            a: point(a),
            b: point(b),
            width: [mix(bead.width, a.0), mix(bead.width, b.0)],
            height: [mix(bead.height, a.0), mix(bead.height, b.0)],
            joint: [0.0; 2],
            flags: if from == 0 { bead.flags } else { bead.flags & !SEAM },
            ..*bead
        });
        from = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEAD: Bead = Bead {
        a: [0.0, 0.0, 0.1],
        b: [10.0, 0.0, 0.1],
        width: [0.4, 0.4],
        height: [0.2, 0.2],
        joint: [0.0; 2],
        layer: 3,
        filament: 1,
        feature: 0,
        flags: SEAM,
        gloss: 128,
    };

    #[test]
    fn cuts_follow_a_wave_within_the_tolerance() {
        let wave = |f: f32| 0.05 * (f * 12.0).sin();
        let samples: Vec<Sample> = (0..=200).map(|i| i as f32 / 200.0).map(|f| (f, [0.0, wave(f)])).collect();
        let mut out = Vec::new();
        cut(&BEAD, &samples, &mut out);
        assert!(out.len() > 4 && out.len() < 60, "{}", out.len());
        assert!(out.windows(2).all(|w| w[0].b == w[1].a));
        assert_eq!((out[0].flags, out[1].flags), (SEAM, 0));
        for (f, o) in &samples {
            let x = f * 10.0;
            let b = out.iter().find(|b| x <= b.b[0] + 1e-4).expect("covered");
            let y = b.a[1] + (b.b[1] - b.a[1]) * (x - b.a[0]) / (b.b[0] - b.a[0]);
            assert!((y - o[1]).abs() < TOLERANCE * 1.05, "{y} {}", o[1]);
        }
    }

    #[test]
    fn a_steady_offset_needs_no_cut() {
        let samples: Vec<Sample> = (0..=50).map(|i| (i as f32 / 50.0, [0.03, -0.02])).collect();
        let mut out = Vec::new();
        cut(&BEAD, &samples, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].a, out[0].b), ([0.03, -0.02, 0.1], [10.03, -0.02, 0.1]));
    }
}
