//! # layerlens-beads
//!
//! Print beads: short swept pieces of extruded plastic, each with its own position, width, height and material.
//! [`nominal`] turns [`Toolpaths`] into one bead per extruded segment, [`GpuBead`] is the 40-byte GPU layout of a
//! bead, and [`bead_sdf`], [`bead_normal`] and [`bead_hit`] are the exact shape maths that the WGSL port copies.
//!
//! [`build`] puts them into a [`Bvh`] and [`trace`] is the reference ray tracer over it. Pure CPU: no wgpu.
#![deny(missing_docs)]

mod bvh;
mod near;
mod nominal;
mod part;
mod shape;
mod trace;

use layerlens_toolpath::{Bounds, Feature};
use rayon::prelude::*;

pub use bvh::{BuildOptions, Bvh, GpuNode, Group, assemble, build, build_group, top_tree};
pub use near::near;
pub use nominal::{join, nominal};
pub use part::{Part, Placement};
pub use shape::{bead_hit, bead_normal, bead_sdf};
pub use trace::{BeadHit, Cost, trace, trace_counted};

/// The bead starts at a seam point.
pub const SEAM: u8 = 1;
/// A string: plastic in the air where no plastic is meant to flow.
pub const STRING: u8 = 2;
/// The bead belongs to layer 0, on the plate.
pub const FIRST: u8 = 4;
/// Plastic that nothing held and that came down; always together with [`STRING`].
pub const FALLEN: u8 = 8;
/// Where the mark of an inspection starts in the flags: two bits, see [`Bead::mark`].
const MARK_SHIFT: u8 = 4;

/// One extruded piece of plastic: a straight sweep from `a` to `b` whose width, height and centre line can differ
/// at the two ends. `a` and `b` carry the middle of the bead's height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bead {
    /// Start of the centre line (z = middle of the bead's height), mm.
    pub a: [f32; 3],
    /// End of the centre line, mm.
    pub b: [f32; 3],
    /// Width at `a` and at `b`, mm.
    pub width: [f32; 2],
    /// Height at `a` and at `b`, mm.
    pub height: [f32; 2],
    /// Turn of the path at `a` and at `b`, radians: half the signed angle between this bead's XY direction and its
    /// neighbour's (0 = none).
    pub joint: [f32; 2],
    /// Layer index, 0 at the bottom.
    pub layer: u16,
    /// Filament (tool) index, 0…15.
    pub filament: u8,
    /// [`Feature`](layerlens_toolpath::Feature) as u8, 0…11.
    pub feature: u8,
    /// Flags, low 6 bits: [`SEAM`], [`STRING`], [`FIRST`]; the rest reserved.
    pub flags: u8,
    /// Surface gloss, 128 = neutral.
    pub gloss: u8,
}

/// All beads of a print, grouped by layer.
#[derive(Clone, Debug, Default)]
pub struct BeadPrint {
    /// All beads, sorted by layer (and within a layer in print order).
    pub beads: Vec<Bead>,
    /// `layers.len() + 1` bead indices: the beads of layer `i` are `beads[layer_starts[i]..layer_starts[i + 1]]`.
    pub layer_starts: Vec<u32>,
    /// Per layer: `[z_top, height]`, mm.
    pub layers: Vec<[f32; 2]>,
    /// Per layer: estimated print time in seconds.
    pub layer_time: Vec<f32>,
    /// Per layer: how well it is welded to the one below, 0 to 1; empty where nobody knows, as for a plan.
    pub bonds: Vec<f32>,
    /// What went wrong that the beads alone do not show; empty for a plan.
    pub notes: Vec<Note>,
}

/// Something a simulation noticed about a print.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    /// What.
    pub kind: NoteKind,
    /// Where, mm.
    pub at: [f32; 3],
    /// First and last layer.
    pub layers: [u32; 2],
    /// How much; its kind says of what.
    pub value: f32,
}

/// What a [`Note`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoteKind {
    /// Layers that hardly weld to each other; the value is the strength of the seam that is missing, 0 to 1.
    Weak,
    /// The shrinking pulls layers apart; the value is the pull as a share of what the seam holds.
    Crack,
    /// The part comes off the bed; the value is the share of its contact.
    Loose,
    /// The nozzle knocks a part over; the value is the height at which it does, mm.
    Knocked,
    /// The nozzle runs into plastic that stands up; the value is by how much, mm.
    Bump,
    /// The part is smaller all over, about a middle; the value is by what share.
    Shrunk,
    /// The motor loses steps and everything after it is out of line; the value is by how much, mm.
    Slip,
    /// The part and its supports hold on to each other; the value is how firmly, as a share of solid plastic.
    Support,
    /// The print is so large that heat was followed in larger cells than asked for; the value is their size, mm.
    CoarseHeat,
    /// The print is so large that stress was solved in larger cells than usual; the value is their size, mm.
    CoarseStress,
}

impl BeadPrint {
    /// The beads of layer `i`, empty when the index is out of range.
    pub fn layer(&self, i: usize) -> &[Bead] {
        if self.layer_starts.len() < 2 || i + 1 >= self.layer_starts.len() {
            return &[];
        }
        let from = self.layer_starts[i] as usize;
        let to = self.layer_starts[i + 1] as usize;
        if from > to || to > self.beads.len() {
            return &[];
        }
        &self.beads[from..to]
    }

    /// Turns every bead about the vertical axis through `center` (x, y) by `angle_rad` radians, positive =
    /// counter-clockwise seen from above, the way [`Toolpaths::rotate_z`](layerlens_toolpath::Toolpaths::rotate_z)
    /// turns the toolpath. z, widths, heights, joints and every other field stay as they are: a turn about the
    /// vertical axis changes none of them. An angle that is not finite or a whole number of turns changes nothing.
    pub fn rotate_z(&mut self, center: [f32; 2], angle_rad: f32) {
        if !angle_rad.is_finite() || angle_rad.rem_euclid(std::f32::consts::TAU) == 0.0 {
            return;
        }
        let [cx, cy] = center;
        let (s, c) = angle_rad.sin_cos();
        let rot = |p: [f32; 2]| {
            let (x, y) = (p[0] - cx, p[1] - cy);
            [cx + c * x - s * y, cy + s * x + c * y]
        };
        self.beads.par_iter_mut().for_each(|bead| {
            let a = rot([bead.a[0], bead.a[1]]);
            let b = rot([bead.b[0], bead.b[1]]);
            bead.a = [a[0], a[1], bead.a[2]];
            bead.b = [b[0], b[1], bead.b[2]];
        });
        for note in &mut self.notes {
            let p = rot([note.at[0], note.at[1]]);
            note.at = [p[0], p[1], note.at[2]];
        }
    }
}

impl BeadPrint {
    /// The objects of a plate as prints of their own, one per box (see `Toolpaths::objects`): the beads whose middle lies
    /// inside, seen from above, and in the smallest box where several overlap. What is taken off a print before it is
    /// put together is left out: strings (but not what fell, which is part of the part), wipe tower, skirt, brim and support.
    pub fn split(&self, boxes: &[Bounds]) -> Vec<BeadPrint> {
        /// Room for what the simulation moved, mm.
        const MARGIN: f32 = 0.5;
        let mut order: Vec<usize> = (0..boxes.len()).filter(|&i| !boxes[i].is_empty()).collect();
        let area = |i: usize| boxes[i].size()[0] * boxes[i].size()[1];
        order.sort_by(|&a, &b| area(a).total_cmp(&area(b)));
        let owner = |bead: &Bead| {
            let gone = matches!(Feature::from_id(bead.feature), Feature::WipeTower | Feature::SkirtBrim | Feature::Support);
            if gone || bead.flags & (STRING | FALLEN) == STRING {
                return None;
            }
            let inside = |i: usize, k: usize| {
                let mid = (bead.a[k] + bead.b[k]) * 0.5;
                mid >= boxes[i].min[k] - MARGIN && mid <= boxes[i].max[k] + MARGIN
            };
            order.iter().copied().find(|&i| inside(i, 0) && inside(i, 1))
        };
        let empty = BeadPrint { layer_starts: vec![0], layers: self.layers.clone(), layer_time: self.layer_time.clone(), ..Default::default() };
        let mut parts = vec![empty; boxes.len()];
        for layer in 0..self.layer_starts.len().saturating_sub(1) {
            for bead in self.layer(layer) {
                if let Some(i) = owner(bead) {
                    parts[i].beads.push(*bead);
                }
            }
            parts.iter_mut().for_each(|p| p.layer_starts.push(p.beads.len() as u32));
        }
        for note in &self.notes {
            let inside = |i: &usize| (0..2).all(|k| note.at[k] >= boxes[*i].min[k] - MARGIN && note.at[k] <= boxes[*i].max[k] + MARGIN);
            if let Some(i) = order.iter().find(|i| inside(i)) {
                parts[*i].notes.push(*note);
            }
        }
        parts
    }
}

impl Bead {
    /// Marks the bead for [`GpuBead`] viewers that colour what an inspection found: 0 for nothing, 1 to 3 for how bad.
    pub fn mark(&mut self, mark: u8) {
        self.flags = self.flags & !(3 << MARK_SHIFT) | mark.min(3) << MARK_SHIFT;
    }

    /// The mark of an inspection, 0 to 3.
    pub fn marked(&self) -> u8 {
        self.flags >> MARK_SHIFT & 3
    }
}

/// A [`Bead`] in 40 bytes, laid out the way the GPU shader reads it. See [`GpuBead::pack`].
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuBead([u32; 10]);

/// Quantisation step of the width and height: 1/8192 mm.
const MM8192: f32 = 8192.0;
/// Quantised joint angle that means "no turn".
const JOINT_ZERO: f32 = 511.0;
/// Joint angle range in radians, ± 60°.
const JOINT_RANGE: f32 = std::f32::consts::FRAC_PI_3;
/// Quantised joint angle that means "no turn", as an integer.
const JOINT_MID: u32 = 511;

impl GpuBead {
    /// Packs a bead, rounding and clamping what does not fit: widths and heights to 1/8192 mm steps up to 8 mm,
    /// joint angles to 10 bits over ± 60° (511 = 0 exactly), flags to 6 bits, layers to 16 bits.
    pub fn pack(bead: &Bead) -> Self {
        let mut w = [0u32; 10];
        for i in 0..3 {
            w[i] = bead.a[i].to_bits();
            w[3 + i] = bead.b[i].to_bits();
        }
        w[6] = quant(bead.width[0]) as u32 | (quant(bead.width[1]) as u32) << 16;
        w[7] = quant(bead.height[0]) as u32 | (quant(bead.height[1]) as u32) << 16;
        let layer = bead.layer as u32;
        w[8] = u32::from(bead.filament & 15)
            | u32::from(bead.feature & 15) << 4
            | u32::from(bead.flags & 63) << 8
            | u32::from(bead.gloss) << 14
            | (layer & 0x3FF) << 22;
        w[9] = joint_code(bead.joint[0]) | joint_code(bead.joint[1]) << 10 | (layer >> 10 & 0x3F) << 20;
        Self(w)
    }

    /// Unpacks. Widths, heights and joint angles are what the quantisation left of the original.
    pub fn unpack(&self) -> Bead {
        let mut w = [0f32; 3];
        let mut b = [0f32; 3];
        for i in 0..3 {
            w[i] = f32::from_bits(self.0[i]);
            b[i] = f32::from_bits(self.0[3 + i]);
        }
        let layer = (self.0[8] >> 22 | (self.0[9] >> 20 & 0x3F) << 10) as u16;
        Bead {
            a: w,
            b,
            width: [dequant(self.0[6]), dequant(self.0[6] >> 16)],
            height: [dequant(self.0[7]), dequant(self.0[7] >> 16)],
            joint: [dejoint(self.0[9]), dejoint(self.0[9] >> 10)],
            layer,
            filament: (self.0[8] & 15) as u8,
            feature: (self.0[8] >> 4 & 15) as u8,
            flags: (self.0[8] >> 8 & 63) as u8,
            gloss: (self.0[8] >> 14 & 0xFF) as u8,
        }
    }
}

/// Millimetres to the 1/8192 mm step, clamped to what `u16` holds.
fn quant(mm: f32) -> u16 {
    if !mm.is_finite() {
        return 0;
    }
    (mm * MM8192).round().clamp(0.0, u16::MAX as f32) as u16
}

/// The 1/8192 mm step back to millimetres.
fn dequant(step: u32) -> f32 {
    (step & 0xFFFF) as f32 / MM8192
}

/// Joint angle in radians to a 10-bit code: ± 60° maps to 0…1022, 511 = 0.
fn joint_code(rad: f32) -> u32 {
    if !rad.is_finite() {
        return JOINT_MID;
    }
    let k = JOINT_ZERO / JOINT_RANGE;
    ((rad * k).round() + JOINT_ZERO).clamp(0.0, 1022.0) as u32
}

/// A 10-bit joint code back to radians.
fn dejoint(code: u32) -> f32 {
    let k = JOINT_ZERO / JOINT_RANGE;
    let v = code & 0x3FF;
    (v as f32 - JOINT_ZERO) / k
}

#[cfg(test)]
mod tests {
    use super::*;
    use layerlens_gcode::{Cancel, Options, read_bytes, synth};
    use layerlens_toolpath::Toolpaths;

    /// `a` and `b` within `tol` of each other.
    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn pack_unpack_round_trip() {
        // Exact values: multiples of 1/8192 mm and f32 positions that pack to their own bits.
        let exact = Bead {
            a: [1.0, -2.5, 0.375],
            b: [4.25, 3.0, -16.0],
            width: [0.25, 0.5],
            height: [0.21875, 0.3125],
            joint: [0.0, 0.0],
            layer: 700,
            filament: 9,
            feature: 5,
            flags: SEAM | FIRST,
            gloss: 128,
        };
        assert_eq!(GpuBead::pack(&exact).unpack(), exact);

        // Everything else has to survive the quantisation within half a step.
        let messy = Bead {
            a: [0.123, 45.678, -1.5],
            b: [-7.9, 0.001, 0.2],
            width: [0.42, 0.431],
            height: [0.2, 0.205],
            joint: [0.35, -0.9],
            layer: u16::MAX,
            filament: 15,
            feature: 11,
            flags: SEAM | STRING | FIRST,
            gloss: 255,
        };
        let back = GpuBead::pack(&messy).unpack();
        assert_eq!(&back.a, &messy.a);
        assert_eq!(&back.b, &messy.b);
        assert_eq!(back.layer, u16::MAX);
        assert_eq!(back.filament, 15);
        assert_eq!(back.feature, 11);
        assert_eq!(back.flags, SEAM | STRING | FIRST);
        assert_eq!(back.gloss, 255);
        for i in 0..2 {
            assert!(close(back.width[i], messy.width[i], 1e-4), "width {i}: {}", back.width[i]);
            assert!(close(back.height[i], messy.height[i], 1e-4), "height {i}: {}", back.height[i]);
            // Half of one 10-bit step over ± 60°.
            assert!(close(back.joint[i], messy.joint[i], 0.004), "joint {i}: {}", back.joint[i]);
        }

        // Out of range values clamp instead of wrapping.
        let wild = Bead { width: [100.0, -3.0], height: [f32::NAN, 9.0], joint: [10.0, -10.0], ..exact };
        let back = GpuBead::pack(&wild).unpack();
        assert!(close(back.width[0], 8.0, 1e-3), "wide: {}", back.width[0]);
        assert_eq!(back.width[1], 0.0);
        assert_eq!(back.height[0], 0.0);
        assert!(close(back.height[1], 8.0, 1e-3), "tall: {}", back.height[1]);
        assert!(close(back.joint[0], JOINT_RANGE, 0.01), "joint hi: {}", back.joint[0]);
        assert!(close(back.joint[1], -JOINT_RANGE, 0.01), "joint lo: {}", back.joint[1]);
        assert_eq!(GpuBead::pack(&Bead { flags: 255, ..exact }).unpack().flags, 63);
        assert_eq!(GpuBead::pack(&Bead { filament: 250, ..exact }).unpack().filament, 250 & 15);
    }

    #[test]
    fn a_mark_survives_packing_and_leaves_the_flags() {
        let mut bead = Bead { flags: SEAM | STRING | FALLEN, ..cylinder().1.beads[0] };
        bead.mark(3);
        bead.mark(2);
        let back = GpuBead::pack(&bead).unpack();
        assert_eq!((back.marked(), back.flags & 15), (2, SEAM | STRING | FALLEN));
    }

    /// A small cylinder as toolpaths and as its plain beads.
    fn cylinder() -> (Toolpaths, BeadPrint) {
        let g = synth::cylinder(20.0, 4.0, [100.0, 100.0]);
        let opts = Options { motion_log: true, ..Default::default() };
        let paths = read_bytes(g.as_bytes(), &opts, &(), &Cancel::new()).expect("parses");
        (paths.clone(), nominal(&paths))
    }

    /// Turning the beads is turning the toolpath: the same answer as `Toolpaths::rotate_z`, bead for bead.
    #[test]
    fn rotate_z_matches_the_rotated_toolpath() {
        let (paths, _plain) = cylinder();
        let [cx, cy, _] = paths.model_bounds.center();
        for angle in [0.0, 0.7, std::f32::consts::FRAC_PI_2, -2.5] {
            let want = nominal(&paths.rotated_z(angle));
            let mut got = nominal(&paths);
            got.rotate_z([cx, cy], angle);
            assert_eq!(got.beads.len(), want.beads.len());
            for (i, (g, w)) in got.beads.iter().zip(&want.beads).enumerate() {
                for k in 0..3 {
                    assert!(close(g.a[k], w.a[k], 1e-3), "bead {i} a[{k}]: {} vs {}", g.a[k], w.a[k]);
                    assert!(close(g.b[k], w.b[k], 1e-3), "bead {i} b[{k}]: {} vs {}", g.b[k], w.b[k]);
                }
                for k in 0..2 {
                    assert!(close(g.joint[k], w.joint[k], 1e-3), "bead {i} joint[{k}]: {} vs {}", g.joint[k], w.joint[k]);
                    assert_eq!(g.width, w.width, "bead {i} width");
                    assert_eq!(g.height, w.height, "bead {i} height");
                }
                assert_eq!((g.layer, g.filament, g.feature, g.flags, g.gloss), (w.layer, w.filament, w.feature, w.flags, w.gloss));
            }
        }
        // Nothing else moves: the layer table stays as it is.
        let plain = nominal(&paths);
        let mut spun = nominal(&paths);
        spun.rotate_z([cx, cy], 1.0);
        assert_eq!(spun.layer_starts, plain.layer_starts);
        assert_eq!(spun.layers, plain.layers);
        assert_eq!(spun.layer_time, plain.layer_time);
    }

    #[test]
    fn a_plate_splits_into_its_objects() {
        let bead = |x: f32, layer: u16, feature: Feature, flags: u8| Bead {
            a: [x, 5.0, 0.1],
            b: [x + 1.0, 5.0, 0.1],
            width: [0.4; 2],
            height: [0.2; 2],
            joint: [0.0; 2],
            layer,
            filament: 0,
            feature: feature as u8,
            flags,
            gloss: 128,
        };
        let wall = Feature::OuterWall;
        let beads = vec![
            bead(1.0, 0, wall, 0),
            bead(5.0, 0, wall, 0), // in the small box inside the first
            bead(5.0, 0, wall, STRING),
            bead(5.0, 0, wall, STRING | FALLEN),
            bead(30.0, 0, wall, 0),
            bead(1.0, 1, Feature::WipeTower, 0),
            bead(60.0, 1, wall, 0), // in no box
            bead(30.0, 1, wall, 0),
        ];
        let print =
            BeadPrint { beads, layer_starts: vec![0, 5, 8], layers: vec![[0.2, 0.2], [0.4, 0.2]], layer_time: vec![1.0; 2], ..Default::default() };
        let square = |x0: f32, x1: f32| Bounds { min: [x0, 0.0, 0.0], max: [x1, 10.0, 1.0] };
        let parts = print.split(&[square(0.0, 20.0), square(4.0, 8.0), square(28.0, 35.0), Bounds::EMPTY]);
        let counts: Vec<[usize; 2]> = parts.iter().map(|p| [p.layer(0).len(), p.layer(1).len()]).collect();
        assert_eq!(counts, [[1, 0], [2, 0], [1, 1], [0, 0]]);
        assert!(parts.iter().all(|p| p.layers == print.layers));
    }

    /// An angle of zero, a whole number of turns or not a number leaves the beads untouched.
    #[test]
    fn rotate_z_keeps_the_beads_for_no_angle() {
        let (paths, plain) = cylinder();
        let [cx, cy, _] = paths.model_bounds.center();
        for angle in [0.0, f32::NAN, f32::INFINITY, -f32::INFINITY] {
            let mut got = nominal(&paths);
            got.rotate_z([cx, cy], angle);
            assert_eq!(got.beads, plain.beads, "angle {angle}");
        }
    }
}
