//! Lays the beads where and as thick as the machine really does: moved sideways by the ringing, wider or thinner by
//! the flow, with a scar at every seam, and cut wherever a straight, even piece would not do.

use layerlens_beads::{Bead, BeadPrint, SEAM, join};
use layerlens_toolpath::{Motion, Segment, Toolpaths};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::flow::Flow;
use crate::plan::Planned;
use crate::ringing::Ringing;
use crate::rng;

/// A cut bead may miss the nozzle's real path by this much, mm.
const TOLERANCE: f32 = 0.005;
/// A cut bead may be this much too wide or too narrow, mm.
const WIDTH_TOLERANCE: f32 = 0.012;
/// The ringing is looked at this often per period.
const PER_PERIOD: f32 = 16.0;
/// Where the flow changes, it is looked at this often, mm.
const FLOW_STEP: f32 = 0.25;
/// Segments shorter than this have no bead, as in [`layerlens_beads::nominal`].
const MIN_LEN: f32 = 1e-5;
/// Part of a bead's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;
/// Tag of the seams in the random hashes.
pub(crate) const SCAR: u64 = 0x5EA3;
/// Extra plastic where a loop starts and missing plastic where it ends, and how far that reaches in mm (estimated).
pub(crate) const SCAR_START: f32 = 0.22;
pub(crate) const SCAR_END: f32 = 0.12;
pub(crate) const SCAR_MM: f32 = 0.35;

/// A look at a bead: how far along it (0 to 1), where the nozzle is off to, and the width there.
#[derive(Clone, Copy)]
struct Sample {
    f: f32,
    off: [f32; 2],
    width: f32,
}

/// When and how fast a bead was laid, for the stages that follow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Laid {
    /// Moment of its middle since the start of the print, s.
    pub time: f32,
    /// Nozzle speed, mm/s.
    pub speed: f32,
    /// Index of the move that laid it.
    pub by: u32,
    /// How well it is welded to what is below, 0 to 1.
    pub bond: f32,
}

/// What laying needs besides the toolpath.
pub(crate) struct Job<'a> {
    pub motion: &'a Motion,
    pub plan: &'a [Planned],
    pub cfg: &'a SimConfig,
    pub flow: Option<Flow<'a>>,
    pub ringing: Option<Ringing<'a>>,
}

/// Lays the nominal beads `print` of `paths`. The second list has one entry per bead.
pub(crate) fn apply(paths: &Toolpaths, job: &Job, print: BeadPrint) -> (BeadPrint, Vec<Laid>) {
    let per_layer: Vec<(Vec<Bead>, Vec<Laid>)> = (0..paths.layers.len()).into_par_iter().map(|l| job.layer(paths, l, print.layer(l))).collect();
    let total = per_layer.iter().map(|l| l.0.len()).sum();
    let (mut beads, mut laid) = (Vec::with_capacity(total), Vec::with_capacity(total));
    let mut layer_starts = Vec::with_capacity(per_layer.len() + 1);
    layer_starts.push(0u32);
    for (b, t) in per_layer {
        beads.extend(b);
        laid.extend(t);
        layer_starts.push(beads.len() as u32);
    }
    (BeadPrint { beads, layer_starts, ..print }, laid)
}

/// Distance of each bead's start from the seam its loop began at, and of its end from the loop's end, mm.
fn loops(beads: &[Bead]) -> Vec<[f32; 2]> {
    let length = |b: &Bead| (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
    let follows = |i: usize| {
        i > 0 && beads[i].flags & SEAM == 0 && beads[i].feature == beads[i - 1].feature && {
            let (p, q) = (beads[i - 1].b, beads[i].a);
            (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-3
        }
    };
    let mut out = vec![[f32::INFINITY; 2]; beads.len()];
    for i in 0..beads.len() {
        if beads[i].flags & SEAM != 0 {
            out[i][0] = 0.0;
        } else if follows(i) {
            out[i][0] = out[i - 1][0] + length(&beads[i - 1]);
        }
    }
    for i in (0..beads.len()).rev() {
        if out[i][0].is_finite() {
            out[i][1] = if i + 1 < beads.len() && follows(i + 1) { out[i + 1][1] + length(&beads[i + 1]) } else { 0.0 };
        }
    }
    out
}

impl Job<'_> {
    fn layer(&self, paths: &Toolpaths, l: usize, beads: &[Bead]) -> (Vec<Bead>, Vec<Laid>) {
        let Some(moves) = self.motion.segment_moves.get(l) else { return (beads.to_vec(), vec![Laid::default(); beads.len()]) };
        let deposited = paths.layers[l].segments.iter().zip(moves).filter(|(s, _)| s.length() >= MIN_LEN);
        let scars = if self.cfg.effects.seams > 0.0 { loops(beads) } else { Vec::new() };
        let mut out = Vec::with_capacity(beads.len() * 3 / 2);
        let mut laid = Vec::with_capacity(beads.len() * 3 / 2);
        let mut samples = Vec::new();
        // How pronounced the scar of the current loop is.
        let mut scar = 1.0;
        for (i, (bead, (segment, &m))) in beads.iter().zip(deposited).enumerate() {
            if bead.flags & SEAM != 0 {
                scar = (1.0 + 0.35 * rng::gauss(self.cfg.seed, SCAR, l as u64, i as u64)).max(0.0) * self.cfg.effects.seams;
            }
            let from = out.len();
            let Some(along) = self.along(segment, m as usize) else {
                out.push(*bead);
                laid.push(Laid { time: self.plan.get(m as usize).map_or(0.0, |p| p.t0 as f32), speed: 0.0, by: m, bond: 1.0 });
                continue;
            };
            self.look(bead, m as usize, along, scars.get(i).map(|s| (*s, scar)), &mut samples);
            cut(bead, &samples, &mut out, |f| {
                let p = &self.plan[m as usize];
                let t = p.time_at(along[0] + (along[1] - along[0]) * f);
                laid.push(Laid { time: (p.t0 + f64::from(t)) as f32, speed: p.speed_at(t), by: m, bond: 1.0 });
            });
            debug_assert_eq!(out.len() - from, laid.len() - from);
        }
        join(&mut out);
        (out, laid)
    }

    /// Where on its move a segment lies, mm from the move's start: normally all of it.
    fn along(&self, segment: &Segment, m: usize) -> Option<[f32; 2]> {
        let p = self.plan.get(m).filter(|p| p.len > 0.0)?;
        let from = if m > 0 { self.motion.moves[m - 1].to } else { self.motion.start };
        Some([segment.a, segment.b].map(|q| ((q[0] - from[0]) * p.dir[0] + (q[1] - from[1]) * p.dir[1]).clamp(0.0, p.len)))
    }

    /// Looks at one bead, both ends included. `scar`: the distances to the loop's ends, and how strong its scar is.
    fn look(&self, bead: &Bead, m: usize, [a, b]: [f32; 2], scar: Option<([f32; 2], f32)>, out: &mut Vec<Sample>) {
        out.clear();
        let p = &self.plan[m];
        let len = (b - a).abs();
        let ringing = self.ringing.as_ref().map_or(0.0, |_| {
            let printer = &self.cfg.printer;
            PER_PERIOD * printer.x.frequency_hz.max(printer.y.frequency_hz) / p.vc.max(1.0)
        });
        let scarred = scar.filter(|(d, _)| d[0] < 4.0 * SCAR_MM || d[1] < 4.0 * SCAR_MM);
        let flow = if self.flow.is_some() || scarred.is_some() { 1.0 / FLOW_STEP } else { 0.0 };
        let n = (len * ringing.max(flow)).ceil().max(1.0) as usize;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let s = a + (b - a) * f;
            let off = self.ringing.as_ref().map_or([0.0; 2], |r| r.offset(m, p.time_at(s)).map(|x| x * self.cfg.effects.ghosting));
            let (w, h) = (bead.width[0], bead.height[0]);
            let mut share = self.flow.as_ref().map_or(1.0, |q| q.share(m, s, w));
            if let Some((d, strength)) = scarred {
                let fade = |d: f32| (-d / SCAR_MM).exp();
                share += strength * (SCAR_START * fade(d[0] + len * f) - SCAR_END * fade(d[1] + len * (1.0 - f)));
            }
            let width = if share == 1.0 { w } else { (share * (w - ROUND * h) + ROUND * h).max(0.25 * w) };
            out.push(Sample { f, off, width });
        }
    }
}

/// The slopes of all lines from one sample that pass the later ones closely enough.
pub(crate) struct Funnel {
    from: f32,
    low: f32,
    high: f32,
    tolerance: f32,
}

impl Funnel {
    pub fn new(from: f32, tolerance: f32) -> Self {
        Funnel { from, low: f32::NEG_INFINITY, high: f32::INFINITY, tolerance }
    }

    /// Whether a line to `to`, `df` further on, passes everything so far. Then `to` narrows the funnel too.
    pub fn reaches(&mut self, to: f32, df: f32) -> bool {
        let d = to - self.from;
        let ok = (self.low..=self.high).contains(&(d / df));
        self.low = self.low.max((d - self.tolerance) / df);
        self.high = self.high.min((d + self.tolerance) / df);
        ok
    }

    pub fn closed(&self) -> bool {
        self.low > self.high
    }
}

/// Cuts `bead` into as few straight, evenly tapered pieces as follow the samples within the tolerances. `each` gets
/// the middle of every piece, 0 to 1 along the bead.
fn cut(bead: &Bead, samples: &[Sample], out: &mut Vec<Bead>, mut each: impl FnMut(f32)) {
    let d = [bead.b[0] - bead.a[0], bead.b[1] - bead.a[1]];
    let len = d[0].hypot(d[1]).max(MIN_LEN);
    // Only the sideways part bends a bead.
    let side = |o: [f32; 2]| (o[1] * d[0] - o[0] * d[1]) / len;
    let point = |s: Sample| {
        let z = bead.a[2] + (bead.b[2] - bead.a[2]) * s.f;
        [bead.a[0] + d[0] * s.f + s.off[0], bead.a[1] + d[1] * s.f + s.off[1], z]
    };
    let mut from = 0;
    while from + 1 < samples.len() {
        let a = samples[from];
        let (mut path, mut width) = (Funnel::new(side(a.off), TOLERANCE), Funnel::new(a.width, WIDTH_TOLERANCE));
        let mut to = from + 1;
        for (k, s) in samples.iter().enumerate().skip(from + 1) {
            let df = s.f - a.f;
            // Both, always: each has to see every sample.
            if path.reaches(side(s.off), df) & width.reaches(s.width, df) {
                to = k;
            }
            if path.closed() || width.closed() {
                break;
            }
        }
        let b = samples[to];
        each((a.f + b.f) * 0.5);
        out.push(Bead {
            a: point(a),
            b: point(b),
            width: [a.width, b.width],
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

    fn cut_all(samples: &[Sample]) -> Vec<Bead> {
        let mut out = Vec::new();
        let mut count = 0;
        cut(&BEAD, samples, &mut out, |_| count += 1);
        assert_eq!(count, out.len());
        out
    }

    #[test]
    fn cuts_follow_a_wave_within_the_tolerance() {
        let wave = |f: f32| 0.05 * (f * 12.0).sin();
        let wide = |f: f32| 0.4 + 0.05 * (f * 9.0).cos();
        let samples: Vec<Sample> = (0..=200).map(|i| i as f32 / 200.0).map(|f| Sample { f, off: [0.0, wave(f)], width: wide(f) }).collect();
        let out = cut_all(&samples);
        assert!(out.len() > 4 && out.len() < 60, "{}", out.len());
        assert!(out.windows(2).all(|w| w[0].b == w[1].a && w[0].width[1] == w[1].width[0]));
        assert_eq!((out[0].flags, out[1].flags), (SEAM, 0));
        for s in &samples {
            let x = s.f * 10.0;
            let b = out.iter().find(|b| x <= b.b[0] + 1e-4).expect("covered");
            let t = (x - b.a[0]) / (b.b[0] - b.a[0]);
            assert!((b.a[1] + (b.b[1] - b.a[1]) * t - s.off[1]).abs() < TOLERANCE * 1.05);
            assert!((b.width[0] + (b.width[1] - b.width[0]) * t - s.width).abs() < WIDTH_TOLERANCE * 1.05);
        }
    }

    #[test]
    fn a_steady_offset_needs_no_cut() {
        let samples: Vec<Sample> = (0..=50).map(|i| Sample { f: i as f32 / 50.0, off: [0.03, -0.02], width: 0.4 }).collect();
        let out = cut_all(&samples);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].a, out[0].b), ([0.03, -0.02, 0.1], [10.03, -0.02, 0.1]));
    }

    #[test]
    fn loops_know_their_ends() {
        let at = |a: [f32; 2], b: [f32; 2], flags| Bead { a: [a[0], a[1], 0.1], b: [b[0], b[1], 0.1], flags, ..BEAD };
        let beads = [at([0.0, 0.0], [3.0, 0.0], SEAM), at([3.0, 0.0], [3.0, 4.0], 0), at([3.0, 4.0], [0.0, 0.0], 0), at([9.0, 9.0], [10.0, 9.0], 0)];
        assert_eq!(loops(&beads), [[0.0, 9.0], [3.0, 5.0], [7.0, 0.0], [f32::INFINITY; 2]]);
    }
}
