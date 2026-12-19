//! One bead per extruded segment, straight from the [`Toolpaths`].

use layerlens_toolpath::{Layer, Toolpaths};
use rayon::prelude::*;

use crate::{Bead, BeadPrint, FIRST, SEAM};

/// Neutral gloss byte.
const GLOSS: u8 = 128;
/// Shorter segments produce no bead.
const MIN_LEN: f32 = 1e-5;
/// Two segments share an end only when this close.
const JOIN_EPS: f32 = 1e-4;
/// Neither of two joined segments may be shorter than this.
const JOIN_MIN_LEN: f32 = 1e-4;
/// Turns sharper than this are not joints (they are corners, and the GPU layout stops at ± 60°).
const MAX_TURN: f32 = std::f32::consts::FRAC_PI_3;

/// Turns a print into beads: one per segment of each layer, in print order, with the turn angle at every shared
/// end. Runs in parallel over layers and is deterministic.
pub fn nominal(paths: &Toolpaths) -> BeadPrint {
    let per_layer: Vec<Vec<Bead>> = paths.layers.par_iter().enumerate().map(|(i, l)| layer_beads(i, l)).collect();
    let total: usize = per_layer.iter().map(Vec::len).sum();
    let mut beads = Vec::with_capacity(total);
    let mut layer_starts = Vec::with_capacity(paths.layers.len() + 1);
    layer_starts.push(0u32);
    for layer in per_layer {
        beads.extend(layer);
        layer_starts.push(beads.len() as u32);
    }
    BeadPrint {
        beads,
        layer_starts,
        layers: paths.layers.iter().map(|l| [l.z_top, l.height]).collect(),
        layer_time: paths.layers.iter().map(|l| l.time_s).collect(),
    }
}

/// The beads of one layer.
fn layer_beads(index: usize, layer: &Layer) -> Vec<Bead> {
    let zc = layer.z_top - layer.height * 0.5;
    let flags = if index == 0 { FIRST } else { 0 };
    let mut beads: Vec<Bead> = layer
        .segments
        .iter()
        .filter(|s| s.length() >= MIN_LEN)
        .map(|s| Bead {
            a: [s.a[0], s.a[1], zc],
            b: [s.b[0], s.b[1], zc],
            width: [s.width, s.width],
            height: [layer.height, layer.height],
            joint: [0.0, 0.0],
            layer: index.min(u16::MAX as usize) as u16,
            filament: s.filament,
            feature: s.feature as u8,
            flags: flags | (SEAM * u8::from(s.seam_start)),
            gloss: GLOSS,
        })
        .collect();
    join(&mut beads);
    beads
}

/// Sets the joints of one layer's beads: half the signed turn angle at every shared end, the end of one bead and the
/// start of the next.
pub fn join(beads: &mut [Bead]) {
    for i in 0..beads.len().saturating_sub(1) {
        let (cur, next) = (&beads[i], &beads[i + 1]);
        if cur.filament != next.filament || cur.feature != next.feature {
            continue;
        }
        if length(cur) < JOIN_MIN_LEN || length(next) < JOIN_MIN_LEN {
            continue;
        }
        let gap = [cur.b[0] - next.a[0], cur.b[1] - next.a[1]];
        if (gap[0] * gap[0] + gap[1] * gap[1]).sqrt() > JOIN_EPS {
            continue;
        }
        let turn = turn(direction(cur), direction(next));
        if turn.abs() > MAX_TURN {
            continue;
        }
        let half = turn * 0.5;
        beads[i].joint[1] = half;
        beads[i + 1].joint[0] = half;
    }
}

/// Length of a bead's centre line in XY.
fn length(bead: &Bead) -> f32 {
    let d = direction(bead);
    (d[0] * d[0] + d[1] * d[1]).sqrt()
}

/// XY direction from `a` to `b`.
fn direction(bead: &Bead) -> [f32; 2] {
    [bead.b[0] - bead.a[0], bead.b[1] - bead.a[1]]
}

/// Signed angle from `a` to `b`, in radians. Both may be unnormalised: the angle does not care about their length.
fn turn(a: [f32; 2], b: [f32; 2]) -> f32 {
    let cross = a[0] * b[1] - a[1] * b[0];
    let dot = a[0] * b[0] + a[1] * b[1];
    cross.atan2(dot)
}
