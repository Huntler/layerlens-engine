//! How even the outer walls are: lumps, ripples, steps from layer to layer and scars, in one number.
//!
//! What the eye sees on a wall is not where it is but where it changes. So every piece of outer wall is compared with the
//! wall around it: its face, which is the edge of the line on the outside, against the mean of the faces within a few
//! millimetres along the wall and up and down. A wall that is off as a whole, or a part that shrank, counts for nothing.

use std::collections::HashMap;

use layerlens_beads::{BeadPrint, Bvh, FALLEN, NoteKind, STRING};
use layerlens_toolpath::Feature;
use rayon::prelude::*;

use crate::Kind;
use crate::defects::{Flaw, grown, planned};

/// Half the size of what counts as around, mm: two of the cells whose means are taken together on each side.
const CELL: f32 = 1.5;
/// Directions a wall can face; two sides of a thin wall are not taken together.
const SIDES: f32 = 8.0;
/// Shorter pieces say nothing, mm.
const SHORT: f32 = 0.05;
/// A step is looked for over so many layers above and below, and over three cells of this size along the wall, mm.
const LAYERS: u32 = 3;
const ALONG: f32 = 2.5;
/// This share of a step has to be between two layers; what takes longer is a slope, which one does not see.
const SUDDEN: f32 = 0.5;
/// How many times larger a step is than the usual difference between two layers of the same wall (estimated: what one sees).
const STANDS_OUT: f32 = 3.0;
/// The wall around a step to tell the usual difference from: layers above and below.
const USUAL: u32 = 10;
/// What is further out of place than this is another flaw, mm.
const ASIDE: f32 = 0.3;

/// How even the outer walls of a print are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Walls {
    /// Root mean square of how far the face of a wall is from the wall around it, mm.
    pub rms: f32,
    /// What only a hundredth of the walls exceeds, mm.
    pub worst: f32,
    /// Length of outer wall that was looked at, mm.
    pub length: f32,
}

impl Walls {
    /// One number for both: the usual unevenness and that of the worst spots, mm.
    pub fn uneven(&self) -> f32 {
        // For chance alone the worst hundredth is 2.6 times the usual.
        0.5 * (self.rms + self.worst / 2.6)
    }
}

/// A piece of outer wall: where it is, which way it faces, how far its face is out of place, and its length.
struct Piece {
    at: [f32; 3],
    side: i8,
    off: f32,
    length: f32,
    out: [f32; 2],
    layer: u32,
    bead: u32,
}

/// The way a piece of wall faces, its cell from above, and its layer.
type Place = (i8, [i32; 2], u32);
type Key = (i8, [i32; 3]);

fn key(p: &Piece) -> Key {
    (p.side, p.at.map(|v| (v / CELL).floor() as i32))
}

/// The pieces of the outer walls that can be compared with the plan.
fn pieces(print: &BeadPrint, plan: &Bvh) -> Vec<Piece> {
    let shrunk = print.notes.iter().find(|n| n.kind == NoteKind::Shrunk);
    (0..print.layers.len())
        .into_par_iter()
        .flat_map_iter(|l| {
            print.layer(l).iter().zip(print.layer_starts[l]..).filter_map(move |(b, bead)| {
                if b.feature != Feature::OuterWall as u8 || b.flags & (STRING | FALLEN) != 0 {
                    return None;
                }
                let b = grown(b, shrunk);
                let (was, ..) = planned(&b, print.layers[l], plan)?;
                let d = [was.b[0] - was.a[0], was.b[1] - was.a[1]];
                let long = d[0].hypot(d[1]);
                let length = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
                if long < 1e-4 || length < SHORT {
                    return None;
                }
                // Slicers go around a part with its plastic on the left, and around a hole as well.
                let out = [d[1] / long, -d[0] / long];
                let at = [0, 1, 2].map(|k| 0.5 * (b.a[k] + b.b[k]));
                let aside = (at[0] - was.a[0]) * out[0] + (at[1] - was.a[1]) * out[1];
                let wider = 0.5 * (b.width[0] + b.width[1] - was.width[0] - was.width[1]);
                let side = (out[1].atan2(out[0]) / std::f32::consts::TAU * SIDES).round().rem_euclid(SIDES) as i8;
                Some(Piece { at, side, off: aside + 0.5 * wider, length, out, layer: l as u32, bead })
            })
        })
        .collect()
}

/// Where the face of an outer wall jumps from one layer to the next: the median of a few layers above against that of those below, over
/// a few millimetres of wall, so that the usual wobble of single lines does not count.
pub(crate) fn steps(print: &BeadPrint, plan: &Bvh) -> Vec<Flaw> {
    let mut pieces = pieces(print, plan);
    pieces.retain(|p| p.off.abs() < ASIDE);
    let cell = |p: &Piece| (p.side, [0, 1].map(|k| (p.at[k] / ALONG).floor() as i32), p.layer);
    let mut cells: HashMap<Place, [f32; 2]> = HashMap::new();
    for p in &pieces {
        let c = cells.entry(cell(p)).or_default();
        *c = [c[0] + p.off * p.length, c[1] + p.length];
    }
    // The mean of a layer around a cell.
    let face = |(side, c, _): Place, layer: u32| {
        let near = (0..9).filter_map(|k| cells.get(&(side, [c[0] + k % 3 - 1, c[1] + k / 3 - 1], layer)));
        let sum = near.fold([0.0f32; 2], |s, c| [s[0] + c[0], s[1] + c[1]]);
        (sum[1] > ALONG).then(|| sum[0] / sum[1])
    };
    let jumps: HashMap<Place, f32> = cells
        .par_iter()
        .filter(|(at, _)| at.2 >= LAYERS)
        .filter_map(|(&at, _)| {
            // One layer that is out of place alone is no step.
            let middle = |layers: std::ops::Range<u32>| {
                let mut all = layers.map(|l| face(at, l)).collect::<Option<Vec<f32>>>()?;
                all.sort_by(f32::total_cmp);
                all.get(all.len() / 2).copied()
            };
            let step = middle(at.2..at.2 + LAYERS)? - middle(at.2 - LAYERS..at.2)?;
            let sudden = face(at, at.2)? - face(at, at.2 - 1)?;
            // The median is not moved by the step itself.
            let mut usual: Vec<f32> =
                (at.2.saturating_sub(USUAL)..at.2 + USUAL).filter_map(|l| Some((face(at, l + 1)? - face(at, l)?).abs())).collect();
            usual.sort_by(f32::total_cmp);
            let usual = usual.get(usual.len() / 2).copied().unwrap_or(0.0);
            (sudden * step.signum() > SUDDEN * step.abs() && step.abs() > STANDS_OUT * usual).then_some((at, step.abs()))
        })
        .collect();
    let value = |p: &Piece| {
        let at = cell(p);
        let own = *jumps.get(&at)?;
        // The layers next to a step see a part of it.
        let more = (1..LAYERS)
            .any(|k| [at.2.checked_sub(k), Some(at.2 + k)].into_iter().flatten().any(|l| jumps.get(&(at.0, at.1, l)).is_some_and(|v| *v > own)));
        (!more).then_some(own)
    };
    let flaw = |p: &Piece| {
        let facing = [p.out[0], p.out[1], 0.0];
        value(p).map(|value| Flaw { kind: Kind::Step, value, bead: p.bead, layer: p.layer, at: p.at, length: p.length, facing })
    };
    pieces.iter().filter_map(flaw).filter(|f| f.value >= crate::defects::limits(Kind::Step)[0]).collect()
}

/// Measures the outer walls of `print` against the tree over the planned beads, both in the same coordinates.
pub fn walls(print: &BeadPrint, plan: &Bvh) -> Walls {
    let pieces = pieces(print, plan);
    let mut cells: HashMap<Key, [f64; 2]> = HashMap::new();
    for p in &pieces {
        let c = cells.entry(key(p)).or_default();
        c[0] += f64::from(p.off * p.length);
        c[1] += f64::from(p.length);
    }
    // Every cell with the ones around it, and with the directions next to its own: a round wall has no edges.
    let around: HashMap<Key, f32> = cells
        .par_iter()
        .map(|(&(side, c), _)| {
            let mut sum = [0.0f64; 2];
            for turn in [-1, 0, 1] {
                let side = (side + turn).rem_euclid(SIDES as i8);
                for k in 0..27 {
                    if let Some(s) = cells.get(&(side, [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])) {
                        (sum[0], sum[1]) = (sum[0] + s[0], sum[1] + s[1]);
                    }
                }
            }
            ((side, c), (sum[0] / sum[1].max(1e-9)) as f32)
        })
        .collect();
    let mut off: Vec<(f32, f32)> = pieces.iter().map(|p| ((p.off - around[&key(p)]).abs(), p.length)).collect();
    let length: f64 = off.iter().map(|o| f64::from(o.1)).sum();
    if length <= 0.0 {
        return Walls::default();
    }
    let square: f64 = off.iter().map(|(v, l)| f64::from(v * v * l)).sum();
    off.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut most = 0.0;
    let worst = off.iter().find(|(_, l)| {
        most += f64::from(*l);
        most >= 0.01 * length
    });
    Walls { rms: (square / length).sqrt() as f32, worst: worst.map_or(0.0, |w| w.0), length: length as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layerlens_beads::Bead;

    /// A straight wall, 40 mm long and 30 layers high, in pieces of half a millimetre; `off` gives how far each is out of place.
    fn wall(off: impl Fn(usize, usize) -> f32) -> BeadPrint {
        let mut print = BeadPrint { layer_starts: vec![0], ..Default::default() };
        for l in 0..30 {
            for k in 0..80 {
                let (x, y, z) = (k as f32 * 0.5, off(l, k), 0.1 + 0.2 * l as f32);
                print.beads.push(Bead {
                    a: [x, -y, z],
                    b: [x + 0.5, -y, z],
                    width: [0.42; 2],
                    height: [0.2; 2],
                    joint: [0.0; 2],
                    layer: l as u16,
                    filament: 0,
                    feature: Feature::OuterWall as u8,
                    flags: 0,
                    gloss: 128,
                });
            }
            print.layer_starts.push(print.beads.len() as u32);
            print.layers.push([0.2 * (l + 1) as f32, 0.2]);
            print.layer_time.push(1.0);
        }
        print
    }

    #[test]
    fn only_what_changes_along_or_up_the_wall_counts() {
        let plan = layerlens_beads::build(&wall(|_, _| 0.0), &Default::default(), &Default::default()).expect("a tree");
        let look = |off: &dyn Fn(usize, usize) -> f32| walls(&wall(off), &plan);
        assert!(look(&|_, _| 0.0).uneven() < 1e-4);
        assert!(look(&|_, _| 0.1).uneven() < 1e-4, "off as a whole");
        let steps = look(&|l, _| if l % 2 == 0 { 0.02 } else { -0.02 });
        assert!((steps.rms - 0.02).abs() < 0.002 && (steps.length - 1200.0).abs() < 1.0, "{steps:?}");
        let ripples = look(&|_, k| 0.05 * (k as f32 * 1.2).sin());
        assert!(ripples.rms > 0.025 && ripples.rms < 0.04, "{ripples:?}");
        // One lump hardly shows in the mean, but in the worst.
        let lump = look(&|l, k| if l.abs_diff(15) < 3 && k.abs_diff(40) < 3 { 0.15 } else { 0.0 });
        assert!(lump.rms < 0.02 && lump.worst > 0.05, "{lump:?}");
    }

    #[test]
    fn a_step_is_found_once_and_a_slope_is_none() {
        let plan = layerlens_beads::build(&wall(|_, _| 0.0), &Default::default(), &Default::default()).expect("a tree");
        let look = |off: &dyn Fn(usize, usize) -> f32| steps(&wall(off), &plan);
        let found = look(&|l, _| if l < 15 { 0.0 } else { 0.04 });
        assert!(!found.is_empty() && found.iter().all(|f| f.layer == 15 && (f.value - 0.04).abs() < 0.001), "{found:?}");
        assert!((found.iter().map(|f| f.length).sum::<f32>() - 40.0).abs() < 1.0);
        assert!(look(&|l, _| 0.004 * l as f32).is_empty(), "a slope is no step");
        assert!(look(&|l, k| 0.01 * ((l * 7 + k * 3) as f32).sin()).is_empty(), "the wobble of the lines is no step");
    }
}
