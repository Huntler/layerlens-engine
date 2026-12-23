//! How printed parts fit: the gap between the surfaces of every two parts, as planned and as printed.
//!
//! From points on the outer surface of one part a ray goes to the other one, along the surface's own direction. It starts a
//! little inside, so parts that overlap give a negative gap. The points of a few millimetres make a [`Patch`], whose gap is a
//! low one of theirs: plastic touches at its ridges, not in its grooves.
//!
//! Two printed parts rarely sit exactly where the drawing has them: they give way until they touch. So the second part is
//! moved (not turned) to where no patch overlaps. What cannot be helped that way is the press of the joint.

use std::collections::BTreeMap;

use layerlens_beads::{Bead, Bvh, Part, STRING, bead_sdf, near, trace};
use layerlens_toolpath::{Bounds, Cancel, Feature, Progress};
use rayon::prelude::*;

use crate::{Severity, v3};

/// Surfaces farther apart do not meet, mm.
const REACH: f32 = 0.8;
/// Less of the faces than this is a spot (estimated).
const SPOT: f32 = 0.05;
/// Overlaps up to this are taken as they are measured, mm.
const SHALLOW: f32 = 0.05;
/// The deepest overlap that is measured, mm.
pub const DEEPEST: f32 = 0.6;
/// Distance of the points along a line, mm.
const APART: f32 = 1.5;
/// Size of a patch, mm.
const PATCH: f32 = 3.0;
/// The share of a patch's points that are closer than its gap.
const RIDGES: f32 = 0.1;
/// Fewer points make no patch.
const FEW: usize = 3;
/// Most lines of a part that are looked at for one joint; more are thinned out.
const LINES: usize = 300_000;
/// Two parts that meet over less than this are no joint, mm².
const LEAST: f32 = 4.0;

/// A part as planned and as printed.
#[derive(Clone, Debug)]
pub struct FitPart {
    /// The slicer's lines.
    pub plan: Part,
    /// The simulated ones, at the same place.
    pub print: Part,
    /// It is made of something soft, like TPU, that is meant to be squeezed.
    pub flexible: bool,
}

/// A few millimetres where two parts face each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    /// Its middle, between the two surfaces.
    pub at: [f32; 3],
    /// From the first part to the second.
    pub normal: [f32; 3],
    /// The gap as planned, mm; negative where the parts overlap, `None` where they are too far apart.
    pub plan: Option<f32>,
    /// The gap as printed.
    pub print: Option<f32>,
}

/// How two parts sit together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fit {
    /// What still overlaps when the second part has moved to its best place, mm.
    pub press: f32,
    /// How far it moved for that, mm.
    pub seat: [f32; 3],
    /// How far it can then slide along x, y and z, mm; `None` where nothing holds it on both sides.
    pub play: [Option<f32>; 3],
    /// The smallest and the median gap before it moved, mm.
    pub gap: [f32; 2],
}

/// Two parts that meet.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    /// The two parts.
    pub parts: [u32; 2],
    /// Where they face each other, mm² (roughly).
    pub area: f32,
    /// As planned.
    pub plan: Fit,
    /// As printed.
    pub print: Fit,
    /// The widest gap where the plan has them touch, mm.
    pub open: f32,
    /// One of them is soft.
    pub flexible: bool,
    /// The tightest spot, and the direction from the first part to the second there.
    pub at: [f32; 3],
    /// See `at`.
    pub normal: [f32; 3],
    /// Where the widest gap is that should be none.
    pub open_at: [f32; 3],
    /// All patches.
    pub patches: Vec<Patch>,
}

/// What is still a good fit, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerances {
    /// More press than this takes force.
    pub tight: f32,
    /// More press than this does not go together.
    pub clash: f32,
    /// More play than this rattles.
    pub loose: f32,
    /// A wider gap between faces that should touch shows.
    pub open: f32,
}

impl Default for Tolerances {
    fn default() -> Self {
        Tolerances { tight: 0.05, clash: 0.15, loose: 0.6, open: 0.3 }
    }
}

/// What a joint is like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Does not go together as printed, though the plan would.
    Clash,
    /// The parts overlap in the plan already.
    Overlap,
    /// Something small takes the room, as loose lines do; the rest goes together.
    Blocked,
    /// Goes together with force or some sanding.
    Tight,
    /// Faces that should touch stay apart.
    Open,
    /// Goes together and rattles.
    Loose,
    /// A soft part is squeezed, as it is meant to be.
    Squeezed,
    /// Goes together.
    Good,
}

impl Verdict {
    /// Upper-case display label.
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Clash => "DOES NOT FIT",
            Verdict::Overlap => "OVERLAPS IN THE MODEL",
            Verdict::Blocked => "SPOT IN THE WAY",
            Verdict::Tight => "TIGHT",
            Verdict::Open => "GAP",
            Verdict::Loose => "LOOSE",
            Verdict::Squeezed => "SQUEEZED",
            Verdict::Good => "FITS",
        }
    }

    /// How bad it is; `None` when it is fine.
    pub fn severity(self) -> Option<Severity> {
        match self {
            Verdict::Clash => Some(Severity::Severe),
            Verdict::Overlap | Verdict::Blocked | Verdict::Tight | Verdict::Open => Some(Severity::Moderate),
            Verdict::Loose => Some(Severity::Minor),
            Verdict::Squeezed | Verdict::Good => None,
        }
    }

    /// What it means and what helps, in a sentence each.
    pub fn advice(self) -> [&'static str; 2] {
        match self {
            Verdict::Clash => ["The printed parts take the room the plan left.", "Add clearance in the model, or fix the flaw at this spot."],
            Verdict::Overlap => ["The sliced parts already take the same room.", "Meant as a press fit? If not, add clearance in the model."],
            Verdict::Blocked => {
                ["Only a small spot is in the way; the rest fits.", "Clean it before putting the parts together, or fix the flaw there."]
            }
            Verdict::Tight => ["The parts touch on opposite sides at once.", "Expect to press or sand; a little more clearance helps."],
            Verdict::Open => ["The faces should touch but do not all the way.", "Look for warping or a blob that holds them apart."],
            Verdict::Loose => ["The second part can move between its stops.", "Fine for a cover or a hinge; else take clearance away."],
            Verdict::Squeezed => ["A soft part gives way here.", "Nothing to do if it is a seal."],
            Verdict::Good => ["The parts go together.", ""],
        }
    }
}

impl Joint {
    /// The share of the faces that overlap as printed, 0–1.
    pub fn blocked(&self, t: &Tolerances) -> f32 {
        let gaps = || self.patches.iter().filter_map(|p| p.print);
        gaps().filter(|g| *g < -t.tight).count() as f32 / gaps().count().max(1) as f32
    }

    /// Judges the joint.
    pub fn verdict(&self, t: &Tolerances) -> Verdict {
        let press = self.print.press;
        if self.flexible {
            return if press > t.tight { Verdict::Squeezed } else { Verdict::Good };
        }
        if press > t.clash {
            return match () {
                _ if self.plan.press > 0.6 * press => Verdict::Overlap,
                _ if self.blocked(t) < SPOT => Verdict::Blocked,
                _ => Verdict::Clash,
            };
        }
        if press > t.tight {
            return Verdict::Tight;
        }
        if self.open > t.open {
            return Verdict::Open;
        }
        let least = self.print.play.iter().flatten().copied().reduce(f32::min);
        if least.is_some_and(|p| p > t.loose) { Verdict::Loose } else { Verdict::Good }
    }
}

/// Measures every two parts that meet. `None` when cancelled.
pub fn measure(parts: &[FitPart], progress: &dyn Progress, cancel: &Cancel) -> Option<Vec<Joint>> {
    let boxes: Vec<Bounds> = parts.iter().map(|p| p.plan.bounds().union(&p.print.bounds())).collect();
    let mut pairs = Vec::new();
    for a in 0..parts.len() {
        for b in a + 1..parts.len() {
            if let Some(room) = common(&boxes[a], &boxes[b]) {
                pairs.push((a, b, room));
            }
        }
    }
    let mut out = Vec::new();
    for (n, (a, b, room)) in pairs.iter().enumerate() {
        progress.report("MEASURING THE FIT", n as f32 / pairs.len() as f32);
        if cancel.is_cancelled() {
            return None;
        }
        out.extend(joint([*a as u32, *b as u32], &parts[*a], &parts[*b], room));
    }
    Some(out)
}

/// Where two boxes come closer than [`REACH`].
fn common(a: &Bounds, b: &Bounds) -> Option<Bounds> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let min = [0, 1, 2].map(|i| a.min[i].max(b.min[i]) - REACH);
    let max = [0, 1, 2].map(|i| a.max[i].min(b.max[i]) + REACH);
    (0..3).all(|i| max[i] - min[i] > REACH).then_some(Bounds { min, max })
}

/// A point on one part and its gap to the other.
#[derive(Clone, Copy)]
struct Point {
    at: [f32; 3],
    normal: [f32; 3],
    gap: f32,
    area: f32,
}

type Key = ([i32; 3], [i8; 3]);

/// The points of both parts, by patch.
fn patches(a: &Part, b: &Part, room: &Bounds) -> BTreeMap<Key, (Point, f32)> {
    let mut sorted: BTreeMap<Key, Vec<Point>> = BTreeMap::new();
    for (from, to, sign) in [(a, b, 1.0), (b, a, -1.0)] {
        for mut p in points(from, to, room) {
            p.normal = p.normal.map(|v| v * sign);
            let key = (p.at.map(|v| (v / PATCH).floor() as i32), p.normal.map(|v| v.round() as i8));
            sorted.entry(key).or_default().push(p);
        }
    }
    let patch = |mut own: Vec<Point>| {
        own.sort_by(|a, b| a.gap.total_cmp(&b.gap));
        let normal = v3::unit(own.iter().map(|p| p.normal).fold([0.0; 3], v3::add));
        let Point { at, gap, .. } = own[(own.len() as f32 * RIDGES) as usize];
        // Both sides were measured.
        let area = 0.5 * own.iter().map(|p| p.area).sum::<f32>();
        (Point { at, normal, gap, area }, area)
    };
    sorted.into_iter().filter(|(_, own)| own.len() >= FEW).map(|(k, own)| (k, patch(own))).collect()
}

/// Points on the surface of `from` and their gaps to `to`.
fn points(from: &Part, to: &Part, room: &Bounds) -> Vec<Point> {
    let local = from.placement.inverse().bounds(room);
    let inside = |b: &Bead| (0..3).all(|i| b.a[i].min(b.b[i]) < local.max[i] + b.width[0] && b.a[i].max(b.b[i]) > local.min[i] - b.width[0]);
    let gone = |b: &Bead| b.flags & STRING != 0 || b.feature == Feature::SparseInfill as u8;
    let lines: Vec<Bead> = from.bvh.beads.par_iter().map(|g| g.unpack()).filter(|b| !gone(b) && inside(b)).collect();
    let every = lines.len().div_ceil(LINES).max(1);
    let (own, other) = (from, Side { part: to, back: to.placement.inverse() });
    lines
        .par_iter()
        .step_by(every)
        .flat_map_iter(|b| {
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let len = d[0].hypot(d[1]);
            let n = (len / APART).ceil().max(1.0) as usize;
            let across = if len > 1e-6 { [-d[1] / len, d[0] / len, 0.0] } else { [1.0, 0.0, 0.0] };
            let each = len.max(b.width[0]) / n as f32 * every as f32;
            let other = &other;
            (0..n).flat_map(move |k| {
                let f = (k as f32 + 0.5) / n as f32;
                let mix = |v: [f32; 2]| v[0] + (v[1] - v[0]) * f;
                let c = [0, 1, 2].map(|i| b.a[i] + (b.b[i] - b.a[i]) * f);
                let (w, h) = (mix(b.width), mix(b.height));
                let sides = [(across, 0.5 * w, h), (across.map(|v| -v), 0.5 * w, h), ([0.0, 0.0, 1.0], 0.5 * h, w), ([0.0, 0.0, -1.0], 0.5 * h, w)];
                sides.into_iter().filter_map(move |(n, out, size)| {
                    let p = v3::along(c, n, out);
                    let normal = own.placement.turn(n);
                    let at = own.placement.apply(p);
                    if (0..3).any(|i| at[i] < room.min[i] || at[i] > room.max[i]) {
                        return None;
                    }
                    let gap = other.gap(at, normal)?;
                    // Only the outside of the part: nothing of its own may lie in between.
                    let free = trace(&own.bvh, v3::along(p, n, 0.03), n, 0.0, gap.max(0.12), |g| g.unpack().flags & STRING == 0).is_none();
                    free.then_some(Point { at: v3::along(at, normal, 0.5 * gap), normal, gap, area: each * size })
                })
            })
        })
        .collect()
}

/// The part on the other side.
struct Side<'a> {
    part: &'a Part,
    /// From the world to the part.
    back: layerlens_beads::Placement,
}

impl Side<'_> {
    /// The gap from a surface point along its outward direction `n`.
    fn gap(&self, at: [f32; 3], n: [f32; 3]) -> Option<f32> {
        let bvh = &self.part.bvh;
        let (o, d) = (self.back.apply(v3::along(at, n, -DEEPEST)), self.back.turn(n));
        // A line that the start lies in is the far side of a thin wall, or the overlap is too deep to measure.
        let clear = |b: &Bead| b.flags & STRING == 0 && bead_sdf(b, o) > 0.0;
        let hit = trace(bvh, o, d, 0.0, DEEPEST + REACH, |g| clear(&g.unpack())).filter(|h| v3::dot(h.normal, d) < -0.5);
        if hit.is_none_or(|h| h.t < DEEPEST) && [0.0, 0.35, 0.7, 1.0].iter().all(|s| filled(bvh, v3::along(o, d, s * DEEPEST))) {
            return Some(-DEEPEST);
        }
        let gap = hit?.t - DEEPEST;
        // An overlap is full of this part. If not, the point is on the inner side of a shell that this part only touches.
        let full = |s: &&f32| filled(bvh, v3::along(o, d, DEEPEST + gap * **s));
        let real = gap > -SHALLOW || [0.1, 0.3, 0.5, 0.7, 0.9].iter().filter(full).count() >= 4;
        real.then_some(gap)
    }
}

/// Whether a point lies in plastic.
fn filled(bvh: &Bvh, p: [f32; 3]) -> bool {
    let mut yes = false;
    near(bvh, p, p, |g| {
        let b = g.unpack();
        yes = yes || b.flags & STRING == 0 && bead_sdf(&b, p) < 0.0;
    });
    yes
}

fn joint(parts: [u32; 2], a: &FitPart, b: &FitPart, room: &Bounds) -> Option<Joint> {
    let print = patches(&a.print, &b.print, room);
    let area: f32 = print.values().map(|p| p.1).sum();
    if area < LEAST {
        return None;
    }
    let plan = patches(&a.plan, &b.plan, room);
    let mut all: BTreeMap<Key, Patch> = BTreeMap::new();
    for (key, (p, _)) in &plan {
        all.insert(*key, Patch { at: p.at, normal: p.normal, plan: Some(p.gap), print: None });
    }
    for (key, (p, _)) in &print {
        let was = all.get(key).and_then(|q| q.plan);
        all.insert(*key, Patch { at: p.at, normal: p.normal, plan: was, print: Some(p.gap) });
    }
    let patches: Vec<Patch> = all.into_values().collect();
    let fit = |gap: &dyn Fn(&Patch) -> Option<f32>| Fit::of(&patches.iter().filter_map(|p| gap(p).map(|g| (p.normal, g))).collect::<Vec<_>>());
    let (planned, printed) = (fit(&|p| p.plan), fit(&|p| p.print));
    let left = |p: &Patch| p.print.map(|g| g + v3::dot(p.normal, printed.seat));
    let printed_ones = || patches.iter().filter_map(|p| left(p).map(|g| (p, g)));
    let tightest = printed_ones().min_by(|a, b| a.1.total_cmp(&b.1))?.0;
    // One patch in twenty may be an odd corner.
    let mut touch: Vec<(&Patch, f32)> = printed_ones().filter(|(p, _)| p.plan.is_some_and(|g| g.abs() < 0.1)).collect();
    touch.sort_by(|a, b| a.1.total_cmp(&b.1));
    let widest = touch.get((touch.len() as f32 * 0.95) as usize);
    Some(Joint {
        parts,
        area,
        plan: planned,
        print: printed,
        open: widest.map_or(0.0, |w| w.1.max(0.0)),
        flexible: a.flexible || b.flexible,
        at: tightest.at,
        normal: tightest.normal,
        open_at: widest.map_or(tightest.at, |w| w.0.at),
        patches,
    })
}

impl Fit {
    /// From the directions and gaps of the patches.
    fn of(patches: &[([f32; 3], f32)]) -> Fit {
        if patches.is_empty() {
            return Fit::default();
        }
        let mut gaps: Vec<f32> = patches.iter().map(|p| p.1).collect();
        gaps.sort_by(f32::total_cmp);
        let (seat, press) = seat(patches);
        let play = [0, 1, 2].map(|i| {
            // The way to the first stop, along and against the axis.
            let way = |sign: f32| {
                patches.iter().filter(|(n, _)| -n[i] * sign > 0.5).map(|(n, g)| (g + v3::dot(*n, seat)).max(0.0) / n[i].abs()).reduce(f32::min)
            };
            Some(way(1.0)? + way(-1.0)?)
        });
        Fit { press, seat, play, gap: [gaps[0], gaps[gaps.len() / 2]] }
    }
}

/// Moves the second part to where it overlaps least, as little as possible, and gives what is left of the overlap. Steps away
/// from the deepest overlap, shorter and shorter when it goes back and forth between two sides.
fn seat(patches: &[([f32; 3], f32)]) -> ([f32; 3], f32) {
    /// Too little to move for, mm.
    const FINE: f32 = 0.005;
    let deepest = |d: [f32; 3]| patches.iter().map(|(n, g)| (n, g + v3::dot(*n, d))).min_by(|a, b| a.1.total_cmp(&b.1));
    let mut d = [0.0; 3];
    let mut best = (d, f32::NEG_INFINITY);
    for k in 0..600 {
        let Some((n, gap)) = deepest(d) else { break };
        if gap > best.1 {
            best = (d, gap);
        }
        if gap >= -FINE {
            break;
        }
        let step = if k < 60 { 1.0 } else { 60.0 / k as f32 };
        d = v3::along(d, *n, -gap * step);
        if v3::dot(d, d) > 4.0 {
            break; // it only fits somewhere else
        }
    }
    let press = if best.1 >= -FINE { 0.0 } else { -best.1 };
    (best.0, press)
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: [f32; 3] = [1.0, 0.0, 0.0];
    const LEFT: [f32; 3] = [-1.0, 0.0, 0.0];

    #[test]
    fn an_overlap_on_one_side_moves_away() {
        let fit = Fit::of(&[(X, -0.2), (LEFT, 0.5)]);
        assert!(fit.press == 0.0 && (fit.seat[0] - 0.2).abs() < 0.01, "{fit:?}");
        assert!((fit.play[0].expect("held on both sides") - 0.3).abs() < 0.01 && fit.play[1].is_none());
    }

    #[test]
    fn an_overlap_on_both_sides_is_shared() {
        let fit = Fit::of(&[(X, -0.3), (LEFT, 0.1)]);
        assert!((fit.press - 0.1).abs() < 0.02 && (fit.seat[0] - 0.2).abs() < 0.03, "{fit:?}");
    }
}
