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
        bonds: Vec::new(),
        notes: Vec::new(),
    }
}

/// The beads of one layer: one per segment, at the segment's own Z and height, so the sublayers of one layer stay
/// apart.
fn layer_beads(index: usize, layer: &Layer) -> Vec<Bead> {
    let flags = if index == 0 { FIRST } else { 0 };
    let mut beads: Vec<Bead> = layer
        .segments
        .iter()
        .filter(|s| s.length() >= MIN_LEN)
        .map(|s| {
            let zc = s.z_top - s.height * 0.5;
            Bead {
                a: [s.a[0], s.a[1], zc],
                b: [s.b[0], s.b[1], zc],
                width: [s.width, s.width],
                height: [s.height, s.height],
                joint: [0.0, 0.0],
                layer: index.min(u16::MAX as usize) as u16,
                filament: s.filament,
                feature: s.feature as u8,
                flags: flags | (SEAM * u8::from(s.seam_start)),
                gloss: GLOSS,
            }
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
        // Only ends at the same Z can meet: a bead of one sublayer does not join to one of the other.
        if cur.filament != next.filament || cur.feature != next.feature || cur.b[2] != next.a[2] {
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

#[cfg(test)]
mod tests {
    use super::nominal;
    use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Toolpaths};

    /// Two segments of one 0.2 mm layer, end to end, as two sublayer passes: different Z and height.
    #[test]
    fn sublayer_segments_give_beads_their_own() {
        let seg = |a: [f32; 2], b: [f32; 2], z_top: f32, height: f32| Segment {
            a,
            b,
            width: 0.45,
            z_top,
            height,
            filament: 0,
            feature: Feature::OuterWall,
            seam_start: false,
        };
        let layer = Layer {
            z_top: 0.4,
            height: 0.2,
            segments: vec![seg([0.0, 0.0], [10.0, 0.0], 0.302, 0.102), seg([10.0, 0.0], [0.0, 0.0], 0.4, 0.098)],
            ..Default::default()
        };
        let paths = Toolpaths {
            layers: vec![layer],
            tools: vec![],
            header: Header::default(),
            bounds: Bounds::EMPTY,
            model_bounds: Bounds::EMPTY,
            report: Report::default(),
            motion: None,
            objects: Vec::new(),
        };
        let print = nominal(&paths);
        assert_eq!(print.beads.len(), 2);
        let (lo, hi) = (&print.beads[0], &print.beads[1]);
        // Their own centre Z and their own height, not the layer's.
        assert!((lo.a[2] - (0.302 - 0.051)).abs() < 1e-6, "{lo:?}");
        assert!((hi.a[2] - (0.4 - 0.049)).abs() < 1e-6, "{hi:?}");
        assert!((lo.height[0] - 0.102).abs() < 1e-6 && (hi.height[0] - 0.098).abs() < 1e-6);
        // The shared end is not a joint: one sublayer does not join to the other.
        assert_eq!((lo.joint[1], hi.joint[0]), (0.0, 0.0));
    }
}
