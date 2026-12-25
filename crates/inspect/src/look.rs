//! Where to look from: a direction without plastic in the way.

use layerlens_beads::{Part, trace};
use rayon::prelude::*;

use crate::defects::{fallen, limits};
use crate::{Finding, Kind, Severity, v3};

/// Heights of the eye above the horizon to try, radians, and how many directions around.
const HEIGHTS: [f32; 6] = [0.3, 0.6, 0.05, 1.0, 1.3, -0.35];
const AROUND: usize = 16;
/// The ray starts this far from the spot, mm: the plastic of the finding itself must not be in its own way.
const START: f32 = 0.5;
/// About how far the eye is, mm: it stays above the plate.
const EYE: f32 = 40.0;

/// Whether nothing of the parts lies between a spot and the eye, but for what is within `skip` mm of the spot.
pub fn sees(parts: &[Part], spot: [f32; 3], eye: [f32; 3], skip: f32) -> bool {
    let way = v3::sub(eye, spot);
    let far = v3::dot(way, way).sqrt();
    let d = v3::unit(way);
    parts.iter().filter(|p| !p.bvh.nodes.is_empty()).all(|part| {
        let to = part.placement.inverse();
        trace(&part.bvh, to.apply(spot), to.turn(d), skip, far, |_| true).is_none()
    })
}

/// The directions to look from.
#[derive(Clone, Debug)]
pub struct Looks(Vec<[f32; 3]>);

impl Default for Looks {
    fn default() -> Self {
        let around = |h: f32| {
            (0..AROUND).map(move |k| {
                let a = (k as f32 + 0.5) / AROUND as f32 * std::f32::consts::TAU;
                [h.cos() * a.sin(), -h.cos() * a.cos(), h.sin()]
            })
        };
        Looks(HEIGHTS.into_iter().flat_map(around).collect())
    }
}

/// Sets [`Finding::view`] and [`Finding::hidden`] of a finding in the coordinates of `parts`, and moves it to the worst of its
/// spots that can be seen. What cannot be seen from anywhere is taken for less bad, unless a lot of plastic fell.
pub fn look(looks: &Looks, parts: &[Part], finding: &mut Finding) {
    let best = |at: [f32; 3]| {
        let mut best = (f32::NEG_INFINITY, [0.0, -1.0, 0.0], 0);
        for &d in looks.0.iter().filter(|d| at[2] + EYE * d[2] >= 1.0) {
            let side = v3::unit([-d[1], d[0], 1e-6]);
            let spots = [0.0, 0.7, -0.7].map(|s| v3::along(at, side, s));
            let open = |p: [f32; 3]| sees(parts, p, v3::along(p, d, 400.0), START);
            // The points beside it may lie on the other side of a wall already.
            let free = if open(at) { 1 + spots[1..].iter().filter(|p| open(**p)).count() } else { 0 };
            let score = free as f32 + 0.9 * v3::dot(d, finding.facing).abs();
            if score > best.0 {
                best = (score, d, free);
            }
        }
        best
    };
    let first = best(finding.at);
    (finding.view, finding.hidden) = (first.1, first.2 == 0);
    if finding.hidden {
        if let Some((at, (_, view, _))) = finding.spots.iter().map(|at| (*at, best(*at))).find(|(_, b)| b.2 > 0) {
            (finding.at, finding.view, finding.hidden) = (at, view, false);
        } else if !finding.kind.within() && (finding.kind != Kind::Fallen || finding.length < 200.0) {
            finding.severity = finding.severity.less();
        }
    }
    // Threads are one finding for the whole print, and fallen lines may lie in a hollow of the part: the share that is seen counts,
    // and it is never better than hidden. A lot of fallen plastic is bad wherever it lies.
    let shared = finding.kind == Kind::Strings || finding.kind == Kind::Fallen && finding.length < 200.0;
    if shared && !finding.hidden && !finding.spots.is_empty() {
        let seen = finding.spots.iter().filter(|at| best(**at).2 > 0).count() as f32 / finding.spots.len() as f32;
        let severity = if finding.kind == Kind::Fallen {
            fallen(finding.value, finding.length * seen)
        } else {
            Severity::of(finding.value * seen, limits(finding.kind))
        };
        let severity = severity.unwrap_or(Severity::Minor);
        finding.severity = finding.severity.min(severity.max(finding.severity.less()));
    }
}

/// [`look`] for every finding of a print.
pub fn look_all(parts: &[Part], findings: &mut [Finding]) {
    let looks = Looks::default();
    findings.par_iter_mut().for_each(|f| look(&looks, parts, f));
}

/// Finds where to look from once more, now that the parts are put together and stand in each other's way. A flaw stays as bad
/// as it was on its part alone.
pub fn look_again(parts: &[Part], findings: &mut [Finding]) {
    let looks = Looks::default();
    findings.par_iter_mut().for_each(|f| {
        let severity = f.severity;
        look(&looks, parts, f);
        f.severity = severity;
    });
}
