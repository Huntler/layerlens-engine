//! What the simulation laid against what the slicer planned, line by line.

use std::collections::{BTreeMap, BTreeSet};

use layerlens_beads::{Bead, BeadPrint, Bvh, FALLEN, SEAM, STRING, near};
use layerlens_toolpath::{Bounds, Cancel, Feature};
use rayon::prelude::*;

use crate::{Finding, Kind, Severity};

/// Lines of one kind this close belong together, mm.
const CELL: f32 = 2.5;
/// How far a line is looked for from where it was planned, mm.
const AWAY: f32 = 1.2;
/// Shorter pieces say nothing about a line's cross-section, mm.
const SHORT: f32 = 0.05;
/// Most findings of one kind.
const MOST: usize = 60;
/// Other spots of a finding to look at.
const SPOTS: usize = 10;
/// Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;

/// The limits of minor, moderate and severe, in what [`Kind::describe`] counts (estimated).
pub(crate) fn limits(kind: Kind) -> [f32; 3] {
    match kind {
        Kind::Fallen => [0.0, 0.3, 1.5],
        Kind::Lifted => [0.1, 0.3, 1.0],
        Kind::Sag => [0.12, 0.3, 0.8],
        Kind::Shift => [0.1, 0.2, 0.4],
        Kind::Thin => [0.3, 0.45, 0.65],
        Kind::Blob => [0.3, 0.5, 0.9],
        Kind::Seam => [0.3, 0.6, 1.0],
        Kind::Rough => [0.05, 0.09, 0.15],
        Kind::Strings => [5.0, 40.0, 200.0],
    }
}

/// A finding needs this much line to be more than a speck, mm.
fn least(kind: Kind) -> f32 {
    match kind {
        Kind::Fallen => 0.0,
        Kind::Strings => 5.0,
        Kind::Seam => 0.3,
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
    let flaws: Vec<Vec<Flaw>> = (0..print.layers.len())
        .into_par_iter()
        .map(|l| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let first = print.layer_starts[l];
            print.layer(l).iter().zip(first..).filter_map(|(b, i)| flaw(b, i, print.layers[l], plan)).collect()
        })
        .collect();
    if cancel.is_cancelled() {
        return None;
    }
    let mut cells: BTreeMap<(Kind, [i32; 3]), Vec<Flaw>> = BTreeMap::new();
    for f in flaws.into_iter().flatten() {
        cells.entry((f.kind, f.at.map(|v| (v / CELL).floor() as i32))).or_default().push(f);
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
    groups.sort_by(|(a, _), (b, _)| b.severity.cmp(&a.severity).then(a.kind.cmp(&b.kind)).then(b.length.total_cmp(&a.length)));
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    for (finding, beads) in groups {
        beads.iter().for_each(|(i, mark)| out.marks[*i as usize] = *mark);
        let n = counts.entry(finding.kind).or_default();
        *n += 1;
        if *n <= MOST {
            out.findings.push(finding);
        }
    }
    Some(out)
}

/// A bead that is not as planned.
#[derive(Clone, Copy, Debug)]
struct Flaw {
    kind: Kind,
    value: f32,
    bead: u32,
    layer: u32,
    at: [f32; 3],
    length: f32,
    facing: [f32; 3],
}

/// Puts the flaws of one place together, with the mark of every bead.
fn gather(kind: Kind, own: &[&Flaw]) -> Option<(Finding, Vec<(u32, u8)>)> {
    let length: f32 = own.iter().map(|f| f.length).sum();
    let mut sorted = own.to_vec();
    sorted.sort_by(|a, b| b.value.total_cmp(&a.value));
    let worst = *sorted.first()?;
    // A single short piece is no measure: at least a millimetre of line is this bad.
    let mut sum = 0.0;
    let peak = sorted.iter().find(|f| {
        sum += f.length;
        sum >= length.min(1.0) - 1e-4
    });
    let value = if kind == Kind::Strings { length } else { peak.unwrap_or(&worst).value };
    let severity = match kind {
        // How much came down counts as well as how deep.
        Kind::Fallen if value > limits(kind)[2] && length > 15.0 || length > 60.0 => Severity::Severe,
        Kind::Fallen if value > limits(kind)[1] && length > 2.0 || length > 15.0 => Severity::Moderate,
        Kind::Fallen if value < 0.2 => return None, // it lies where it belongs
        Kind::Fallen => Severity::Minor,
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

fn flaw(b: &Bead, bead: u32, layer: [f32; 2], plan: &Bvh) -> Option<Flaw> {
    let feature = Feature::from_id(b.feature);
    let (at, length, across) = axis(b);
    let make = |kind, value, facing| Some(Flaw { kind, value, bead, layer: b.layer.into(), at, length, facing });
    if b.flags & FALLEN != 0 {
        return make(Kind::Fallen, (layer[0] - 0.5 * layer[1] - at[2]).max(0.0), across);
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
    let flow = area(b) / area(&was).max(1e-6) - 1.0;
    let is_top = matches!(feature, Feature::Top | Feature::Ironing);
    let raised = if is_top && up < limits(Kind::Rough)[2] * 1.5 { Kind::Rough } else { Kind::Lifted };
    let less = if seam { Kind::Seam } else { Kind::Thin };
    let more = if seam { Kind::Seam } else { Kind::Blob };
    let aside = if feature == Feature::OuterWall { away } else { 0.0 };
    let (kind, value, _) = [(Kind::Sag, -up), (raised, up), (Kind::Shift, aside), (less, -flow), (more, flow)]
        .into_iter()
        .filter_map(|(k, v)| Severity::of(v, limits(k)).map(|s| (k, v, s)))
        .reduce(|a, b| if b.2 > a.2 { b } else { a })?;
    make(kind, value, if kind == Kind::Rough { [0.0, 0.0, 1.0] } else { across })
}
