//! What the simulation laid against what the slicer planned, line by line.

use std::collections::{BTreeMap, BTreeSet};

use layerlens_beads::{Bead, BeadPrint, Bvh, FALLEN, Note, NoteKind, SEAM, STRING, near};
use layerlens_toolpath::{Bounds, Cancel, Feature};
use rayon::prelude::*;

use crate::walls::steps;
use crate::{Finding, Kind, Severity};

/// Lines of one kind this close belong together, mm.
const CELL: f32 = 2.5;
/// How far a line is looked for from where it was planned, mm.
const AWAY: f32 = 1.2;
/// Lines of a closed surface run into each other while they are hot, and one has what another lacks: how much plastic there is counts over
/// patches of three cells of this size, mm (about nine lines).
const PATCH: f32 = 1.5;
/// Shorter pieces say nothing about a line's cross-section, mm.
const SHORT: f32 = 0.05;
/// Most findings of one kind.
const MOST: usize = 60;
/// Other spots of a finding to look at.
const SPOTS: usize = 10;
/// Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;

/// A strand in the air is drawn out unevenly while it is hot, though its plastic is all there: only one that is nearly gone is a
/// flaw, by the share that is missing (estimated).
const GONE: f32 = 0.9;
/// Plastic that lies less than this below its layer has not fallen, mm.
const DOWN: f32 = 0.2;
/// So much of a finding's line, as a share, is as bad as it says.
const SHARE: f32 = 0.03;

/// The limits of minor, moderate and severe, in what [`Kind::describe`] counts (estimated).
pub(crate) fn limits(kind: Kind) -> [f32; 3] {
    match kind {
        Kind::Fallen => [0.0, 0.3, 1.5],
        Kind::Lifted => [0.1, 0.3, 1.0],
        Kind::Sag => [0.12, 0.3, 0.8],
        Kind::Shift => [0.1, 0.2, 0.4],
        Kind::Step => [0.02, 0.04, 0.1],
        Kind::Thin => [0.3, 0.45, 0.65],
        Kind::Blob => [0.3, 0.5, 0.9],
        Kind::Seam => [0.3, 0.6, 1.0],
        Kind::Rough => [0.05, 0.09, 0.15],
        Kind::Knocked | Kind::Slipped => [0.0; 3],
        Kind::Cracked => [1.0, 1.3, 2.0],
        Kind::Weak => [0.7, 0.8, 0.9],
        Kind::Fused => [0.35, 0.6, f32::INFINITY],
        Kind::Bumped => [0.12, 0.25, 0.6],
        Kind::Shrunk => [0.003, 0.006, 0.02],
        Kind::Strings => [5.0, 40.0, 200.0],
    }
}

/// A finding needs this much line to be more than a speck, mm.
fn least(kind: Kind) -> f32 {
    match kind {
        Kind::Fallen => 0.0,
        Kind::Strings => 5.0,
        Kind::Seam => 0.3,
        Kind::Step => 10.0,
        _ => 0.8,
    }
}

/// What [`find`] found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// The worst first.
    pub findings: Vec<Finding>,
    /// Per bead of the print, how bad it is: 0, or a [`Severity`] as a number, for `Bead::mark`.
    pub marks: Vec<u8>,
}

/// Compares `print` with the tree over the planned beads, both in the same coordinates. `None` when cancelled.
pub fn find(print: &BeadPrint, plan: &Bvh, cancel: &Cancel) -> Option<Found> {
    let shrunk = print.notes.iter().find(|n| n.kind == NoteKind::Shrunk);
    let flaws: Vec<Vec<Flaw>> = (0..print.layers.len())
        .into_par_iter()
        .map(|l| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let first = print.layer_starts[l];
            let beads: Vec<Bead> = print.layer(l).iter().map(|b| grown(b, shrunk)).collect();
            let surface = Surface::of(&beads, print.layers[l], plan);
            beads.iter().zip(first..).filter_map(|(b, i)| flaw(b, i, print.layers[l], plan, &surface)).collect()
        })
        .collect();
    if cancel.is_cancelled() {
        return None;
    }
    let mut cells: BTreeMap<(Kind, [i32; 3]), Vec<Flaw>> = BTreeMap::new();
    for f in flaws.into_iter().flatten().chain(steps(print, plan)) {
        let mut cell = f.at.map(|v| (v / CELL).floor() as i32);
        if f.kind == Kind::Step {
            // It is between two layers, and the next one is another.
            cell[2] = f.layer as i32;
        }
        cells.entry((f.kind, cell)).or_default().push(f);
    }
    let mut out = Found { findings: Vec::new(), marks: vec![0; print.beads.len()] };
    let mut open: BTreeSet<(Kind, [i32; 3])> = cells.keys().copied().collect();
    let mut groups: Vec<(Finding, Vec<(u32, u8)>)> = Vec::new();
    while let Some(start) = open.pop_first() {
        let mut stack = vec![start];
        let mut own: Vec<&Flaw> = Vec::new();
        while let Some(cell) = stack.pop() {
            own.extend(&cells[&cell]);
            let (kind, c) = cell;
            for k in 0..27 {
                let next = (kind, [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1]);
                if open.remove(&next) {
                    stack.push(next);
                }
            }
        }
        own.sort_by_key(|f| f.bead); // not the order of the search
        groups.extend(gather(start.0, &own));
    }
    groups.extend(print.notes.iter().filter_map(|n| noted(n, print)).map(|f| (f, Vec::new())));
    groups.sort_by(|(a, _), (b, _)| b.severity.cmp(&a.severity).then(a.kind.cmp(&b.kind)).then(b.length.total_cmp(&a.length)));
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    for (finding, beads) in groups {
        beads.iter().for_each(|(i, mark)| out.marks[*i as usize] = out.marks[*i as usize].max(*mark));
        let n = counts.entry(finding.kind).or_default();
        *n += 1;
        if *n <= MOST {
            out.findings.push(finding);
        }
    }
    Some(out)
}

/// A bead before the whole part shrank: that is one finding, and not one of every wall.
pub(crate) fn grown(b: &Bead, shrunk: Option<&Note>) -> Bead {
    let Some(n) = shrunk else { return *b };
    let back = |p: [f32; 3]| [0, 1, 2].map(|k| n.at[k] + (p[k] - n.at[k]) / (1.0 - n.value));
    Bead { a: back(b.a), b: back(b.b), ..*b }
}

/// What the simulation noticed itself, if it is bad enough.
fn noted(n: &Note, print: &BeadPrint) -> Option<Finding> {
    let kind = match n.kind {
        NoteKind::Weak => Kind::Weak,
        NoteKind::Crack => Kind::Cracked,
        NoteKind::Knocked => Kind::Knocked,
        NoteKind::Bump => Kind::Bumped,
        NoteKind::Slip => Kind::Slipped,
        NoteKind::Shrunk => Kind::Shrunk,
        NoteKind::Support => Kind::Fused,
        // How high it lifts is measured on the lines.
        NoteKind::Loose => return None,
        // How large the cells had to be says nothing about the part.
        NoteKind::CoarseHeat | NoteKind::CoarseStress => return None,
    };
    let severity = Severity::of(n.value, limits(kind))?;
    let mut bounds = Bounds::EMPTY;
    bounds.add(n.at);
    if matches!(kind, Kind::Weak | Kind::Cracked | Kind::Slipped | Kind::Shrunk | Kind::Fused) {
        // The whole of these layers, up to the top where everything after it is concerned.
        let to = if kind == Kind::Slipped { print.layers.len() } else { (n.layers[1] as usize + 1).min(print.layers.len()) };
        let solid = (n.layers[0] as usize..to).flat_map(|l| print.layer(l)).filter(|b| b.flags & STRING == 0);
        solid.for_each(|b| bounds.add(b.a));
    }
    Some(Finding {
        kind,
        severity,
        value: n.value,
        at: n.at,
        spots: Vec::new(),
        bounds,
        layers: n.layers,
        length: 0.0,
        facing: [1.0, 0.0, 0.0],
        view: [0.0, -1.0, 0.0],
        hidden: false,
        part: None,
    })
}

/// A bead that is not as planned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Flaw {
    pub kind: Kind,
    pub value: f32,
    pub bead: u32,
    pub layer: u32,
    pub at: [f32; 3],
    pub length: f32,
    pub facing: [f32; 3],
}

/// Puts the flaws of one place together, with the mark of every bead.
fn gather(kind: Kind, own: &[&Flaw]) -> Option<(Finding, Vec<(u32, u8)>)> {
    let length: f32 = own.iter().map(|f| f.length).sum();
    let mut sorted = own.to_vec();
    sorted.sort_by(|a, b| b.value.total_cmp(&a.value));
    let worst = *sorted.first()?;
    // A single short piece is no measure: at least a millimetre of line is this bad, and of a long one a share.
    let enough = length.min(1.0).max(SHARE * length);
    let mut sum = 0.0;
    let peak = sorted.iter().find(|f| {
        sum += f.length;
        sum >= enough - 1e-4
    });
    let value = if kind == Kind::Strings { length } else { peak.unwrap_or(&worst).value };
    let severity = match kind {
        Kind::Fallen => fallen(value, length)?,
        _ => Severity::of(value, limits(kind))?,
    };
    if length < least(kind) {
        return None;
    }
    let mut bounds = Bounds::EMPTY;
    let mut layers = [u32::MAX, 0];
    for f in own {
        bounds.add(f.at);
        layers = [layers[0].min(f.layer), layers[1].max(f.layer)];
    }
    let whole = matches!(kind, Kind::Fallen | Kind::Strings);
    let mark = |f: &Flaw| if whole { severity } else { Severity::of(f.value, limits(kind)).unwrap_or(Severity::Minor) } as u8;
    let marks = own.iter().map(|f| (f.bead, mark(f))).collect();
    let finding = Finding {
        kind,
        severity,
        value,
        at: worst.at,
        spots: (1..=SPOTS).map(|k| sorted[k * (sorted.len() - 1) / SPOTS].at).collect(),
        bounds,
        layers,
        length,
        facing: worst.facing,
        view: [0.0, -1.0, 0.0],
        hidden: false,
        part: None,
    };
    Some((finding, marks))
}

/// Middle, length and the direction across a bead.
fn axis(b: &Bead) -> ([f32; 3], f32, [f32; 3]) {
    let d = [b.b[0] - b.a[0], b.b[1] - b.a[1], b.b[2] - b.a[2]];
    let flat = d[0].hypot(d[1]);
    let across = if flat > 1e-6 { [-d[1] / flat, d[0] / flat, 0.0] } else { [1.0, 0.0, 0.0] };
    ([0, 1, 2].map(|i| 0.5 * (b.a[i] + b.b[i])), flat.hypot(d[2]), across)
}

/// Its cross-section, mm².
pub(crate) fn area(b: &Bead) -> f32 {
    let (w, h) = (0.5 * (b.width[0] + b.width[1]), 0.5 * (b.height[0] + b.height[1]));
    (w - ROUND * h).max(0.1 * w) * h
}

/// Whether it set as a free filament and was pressed onto nothing.
fn is_round(b: &Bead) -> bool {
    (0..2).all(|k| (b.width[k] / b.height[k] - 1.0).abs() < 0.1)
}

/// The planned line a bead was meant to be: its bead, how far away its middle is seen from above, and whether a loop starts
/// close by.
pub(crate) fn planned(b: &Bead, [top, height]: [f32; 2], plan: &Bvh) -> Option<(Bead, f32, bool)> {
    let (p, ..) = axis(b);
    let z = top - 0.5 * height;
    let mut best: Option<(Bead, f32, f32)> = None;
    let mut seam = false;
    near(plan, [p[0] - AWAY, p[1] - AWAY, z - 0.45 * height], [p[0] + AWAY, p[1] + AWAY, z + 0.45 * height], |g| {
        let q = g.unpack();
        if q.layer != b.layer || q.feature != b.feature {
            return;
        }
        let d = [q.b[0] - q.a[0], q.b[1] - q.a[1]];
        let r = [p[0] - q.a[0], p[1] - q.a[1]];
        let f = ((r[0] * d[0] + r[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-12)).clamp(0.0, 1.0);
        let away = (r[0] - d[0] * f).hypot(r[1] - d[1] * f);
        seam |= q.flags & SEAM != 0 && r[0].hypot(r[1]) < AWAY;
        // Of the passes on top of each other the one at the same height.
        let far = away + 0.2 * (0.5 * (q.a[2] + q.b[2]) - p[2]).abs().min(height);
        if away < AWAY && best.is_none_or(|(.., f)| far < f) {
            best = Some((q, away, far));
        }
    });
    best.map(|(q, away, _)| (q, away, seam))
}

/// The plastic laid and planned in the closed surfaces of a layer, mm³, by cells of [`PATCH`].
struct Surface(BTreeMap<(u8, [i32; 2]), [f32; 2]>);

impl Surface {
    fn cell(b: &Bead) -> [i32; 2] {
        [0, 1].map(|k| (0.5 * (b.a[k] + b.b[k]) / PATCH).floor() as i32)
    }

    fn of(beads: &[Bead], layer: [f32; 2], plan: &Bvh) -> Self {
        let mut cells: BTreeMap<_, [f32; 2]> = BTreeMap::new();
        let closed = |b: &&Bead| matches!(Feature::from_id(b.feature), Feature::Top | Feature::Bottom) && b.flags & (STRING | FALLEN) == 0;
        for b in beads.iter().filter(closed) {
            let Some((was, ..)) = planned(b, layer, plan) else { continue };
            let length = axis(b).1;
            let sum = cells.entry((b.feature, Self::cell(b))).or_default();
            sum[0] += area(b) * length;
            sum[1] += area(&was) * length;
        }
        Self(cells)
    }

    /// How much too much there is around a bead, as a share. `None` where there is no closed surface.
    fn flow(&self, b: &Bead) -> Option<f32> {
        let c = Self::cell(b);
        let around = (0..9).filter_map(|k| self.0.get(&(b.feature, [c[0] + k % 3 - 1, c[1] + k / 3 - 1])));
        let [laid, planned] = around.fold([0.0; 2], |s, v| [s[0] + v[0], s[1] + v[1]]);
        (planned > 0.0).then(|| laid / planned - 1.0)
    }
}

fn flaw(b: &Bead, bead: u32, layer: [f32; 2], plan: &Bvh, surface: &Surface) -> Option<Flaw> {
    let feature = Feature::from_id(b.feature);
    let (at, length, across) = axis(b);
    let make = |kind, value, facing| Some(Flaw { kind, value, bead, layer: b.layer.into(), at, length, facing });
    if b.flags & FALLEN != 0 {
        // What the nozzle drew along to its next line and what lies where it belongs is a thread and has not come down.
        let down = layer[0] - 0.5 * layer[1] - at[2];
        return if down >= DOWN { make(Kind::Fallen, down, across) } else { make(Kind::Strings, length, across) };
    }
    if b.flags & STRING != 0 {
        // Threads to the wipe tower and the supports come off with them.
        return if feature == Feature::Other { make(Kind::Strings, length, across) } else { None };
    }
    // What is not seen on the finished part.
    if !matches!(feature, Feature::OuterWall | Feature::Top | Feature::Bottom | Feature::Bridge | Feature::Ironing | Feature::Other) || length < SHORT
    {
        return None;
    }
    let (was, away, seam) = planned(b, layer, plan)?;
    let up = at[2] - 0.5 * (was.a[2] + was.b[2]);
    let flow = surface.flow(b).unwrap_or_else(|| area(b) / area(&was).max(1e-6) - 1.0);
    // Free filament is round.
    let hangs = feature == Feature::Bridge || is_round(b) && was.width[0] > 1.2 * was.height[0];
    let is_top = matches!(feature, Feature::Top | Feature::Ironing);
    let raised = if is_top && up < limits(Kind::Rough)[2] * 1.5 { Kind::Rough } else { Kind::Lifted };
    let less = if seam { Kind::Seam } else { Kind::Thin };
    let more = if seam { Kind::Seam } else { Kind::Blob };
    let aside = if feature == Feature::OuterWall { away } else { 0.0 };
    let (kind, value, _) = [(Kind::Sag, -up), (raised, up), (Kind::Shift, aside), (less, -flow), (more, flow)]
        .into_iter()
        .filter(|(k, v)| !hangs || *k != Kind::Blob && (*k != Kind::Thin || *v > GONE))
        .filter_map(|(k, v)| Severity::of(v, limits(k)).map(|s| (k, v, s)))
        .reduce(|a, b| if b.2 > a.2 { b } else { a })?;
    make(kind, value, if kind == Kind::Rough { [0.0, 0.0, 1.0] } else { across })
}

/// How bad it is that `length` mm of plastic lie `down` mm below their place: how much came down counts as well as how deep.
/// `None` when they lie where they belong.
pub(crate) fn fallen(down: f32, length: f32) -> Option<Severity> {
    let [_, some, far] = limits(Kind::Fallen);
    if down > far && length > 15.0 || length > 60.0 {
        Some(Severity::Severe)
    } else if down > some && length > 2.0 || length > 15.0 {
        Some(Severity::Moderate)
    } else {
        (down >= DOWN).then_some(Severity::Minor)
    }
}
