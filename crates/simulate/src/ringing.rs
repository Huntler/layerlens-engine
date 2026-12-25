//! Ghosting: the nozzle hangs on the frame like a weight on a spring, so every change of speed makes it ring.
//!
//! Per axis, with `e` the distance from where the firmware wants the nozzle: `e'' + 2ζω·e' + ω²·e = −a`. The damping
//! acts between the nozzle and its drive, so a steady speed leaves no offset. The acceleration is constant within
//! each ramp, so the solution is exact; a corner's jump in speed kicks `e'`.
//!
//! The input shaper splits every command into delayed impulses. As the spring is linear, the nozzle is at the weighted
//! mean of its plain positions at those times. That mean also rounds the path a little, which on curves outweighs the
//! outward swing. The delays are counted from their mean: a shaper makes everything late, the filament included.
//!
//! The guides rub: a constant force `F` against the way an axis moves, whatever its speed, so that the nozzle trails by `F/(m·ω²)`. An
//! axis that stops stays stuck where it trails, until it moves the other way.

use layerlens_toolpath::{Motion, move_flags};
use rayon::prelude::*;

use crate::config::{Axis, InputShaper, Printer, ShaperType};
use crate::plan::Planned;

/// Moves solved together. Fixed, so the result does not depend on the number of threads.
const CHUNK: usize = 1 << 14;
/// Ringing from before a chunk is followed back until this much of it is left.
const FORGOTTEN: f64 = 1e-5;

/// Cross-section of 1.75 mm filament, mm².
const FILAMENT: f32 = 2.405;

/// One axis as a damped spring.
#[derive(Clone, Copy, Debug)]
struct Spring {
    /// Natural frequency, rad/s.
    w: f64,
    zeta: f64,
    /// Damped frequency, rad/s.
    wd: f64,
}

impl Spring {
    /// `heavier`: by which factor the moving mass has grown.
    fn new(axis: Axis, heavier: f64) -> Self {
        let w = heavier.sqrt().recip() * f64::from(axis.frequency_hz.max(1.0)) * std::f64::consts::TAU;
        let zeta = f64::from(axis.damping.clamp(0.001, 0.95));
        Spring { w, zeta, wd: w * (1.0 - zeta * zeta).sqrt() }
    }

    /// Offset and its speed after `t` seconds of the constant command acceleration `a`.
    fn step(&self, [e, v]: [f64; 2], a: f64, t: f64) -> [f64; 2] {
        let rest = -a / (self.w * self.w);
        let (x, zw) = (e - rest, self.zeta * self.w);
        let (sin, cos) = (self.wd * t).sin_cos();
        let decay = (-zw * t).exp();
        let k = (v + zw * x) / self.wd;
        [rest + decay * (x * cos + k * sin), decay * (v * cos - (zw * k + x * self.wd) * sin)]
    }
}

/// The impulses of a shaper: `(weight, delay in s)`, the weights adding up to 1, the mean delay 0. Formulas as in Klipper's
/// `shaper_defs.py`.
fn impulses(shaper: &InputShaper, axis: Axis) -> Vec<(f64, f64)> {
    use std::f64::consts::{PI, SQRT_2};
    let zeta = f64::from(axis.damping.clamp(0.001, 0.95));
    let df = (1.0 - zeta * zeta).sqrt();
    // The frame rings at `frequency_hz`; the shaper was tuned for something a little off.
    let tuned = f64::from(axis.frequency_hz.max(1.0)) * (1.0 + f64::from(shaper.mistuning));
    let period = 1.0 / (tuned * df);
    let raw = match shaper.kind {
        ShaperType::None => vec![(1.0, 0.0)],
        ShaperType::Zv => {
            let k = (-zeta * PI / df).exp();
            vec![(1.0, 0.0), (k, 0.5 * period)]
        }
        ShaperType::Mzv => {
            let k = (-0.75 * zeta * PI / df).exp();
            let a1 = 1.0 - 1.0 / SQRT_2;
            vec![(a1, 0.0), ((SQRT_2 - 1.0) * k, 0.375 * period), (a1 * k * k, 0.75 * period)]
        }
    };
    let sum: f64 = raw.iter().map(|i| i.0).sum();
    let mean: f64 = raw.iter().map(|(a, t)| a * t).sum::<f64>() / sum;
    raw.into_iter().map(|(a, t)| (a / sum, t - mean)).collect()
}

/// Weight of the print at the start of every chunk of moves, g. `densities` in g/cm³ per tool.
pub(crate) fn loads(motion: &Motion, densities: &[f32]) -> Vec<f32> {
    let mut sum = 0.0f64;
    motion
        .moves
        .chunks(CHUNK)
        .map(|moves| {
            let before = sum as f32;
            for m in moves.iter().filter(|m| m.e > 0.0 && m.flags & (move_flags::WAIT | move_flags::JUMP) == 0) {
                let tool = motion.states.get(m.state as usize).map_or(0, |s| s.tool as usize);
                // Priming after a retraction counts too; next to the print it weighs nothing.
                sum += f64::from(m.e * FILAMENT * 1e-3 * densities.get(tool).copied().unwrap_or(1.24));
            }
            before
        })
        .collect()
}

/// Offset and speed of both axes at the start of a move, just before its corner kick.
type State = [[f32; 2]; 2];

/// The ringing of a whole print.
pub(crate) struct Ringing<'a> {
    plan: &'a [Planned],
    /// Per chunk of moves: the springs of X and Y.
    springs: Vec<[Spring; 2]>,
    shapers: [Vec<(f64, f64)>; 2],
    states: Vec<State>,
    /// Per move, which way each axis goes or went last, and what the friction would slow it by, mm/s².
    ways: Vec<[i8; 2]>,
    rubs: [f64; 2],
}

/// Which way each axis goes in every move; one that stands still keeps its last way.
fn ways(plan: &[Planned]) -> Vec<[i8; 2]> {
    let mut way = [0i8; 2];
    let one = |p: &Planned| {
        for (w, d) in way.iter_mut().zip(p.dir) {
            if p.len > 0.0 && d.abs() > 1e-3 {
                *w = if d > 0.0 { 1 } else { -1 };
            }
        }
        way
    };
    plan.iter().map(one).collect()
}

impl<'a> Ringing<'a> {
    /// Solves the springs over the whole plan. `loads`, from [`loads`], slows the Y axis where the bed moves along it.
    pub fn new(plan: &'a [Planned], printer: &Printer, loads: &[f32]) -> Self {
        let heavier = |c: usize| 1.0 + f64::from(loads.get(c).copied().unwrap_or(0.0) / printer.bed_mass_g.max(1.0));
        let springs: Vec<[Spring; 2]> =
            (0..plan.len().div_ceil(CHUNK)).map(|c| [Spring::new(printer.x, 1.0), Spring::new(printer.y, heavier(c))]).collect();
        let shapers = [impulses(&printer.input_shaper, printer.x), impulses(&printer.input_shaper, printer.y)];
        // N over g is 10⁶ mm/s². The bed moves along Y where it has a load.
        let rubs = [printer.head_mass_g, if loads.is_empty() { printer.head_mass_g } else { printer.bed_mass_g }]
            .map(|m| 1e6 * f64::from(printer.guide_friction_n / m.max(1.0)));
        let ways = ways(plan);
        let rub = |i: usize, axis: usize| rubs[axis] * f64::from(ways[i][axis]);
        let mut states = vec![State::default(); plan.len()];
        states.par_chunks_mut(CHUNK).enumerate().for_each(|(c, out)| {
            let first = c * CHUNK;
            let slowest = springs[c].iter().map(|s| s.zeta * s.w).fold(f64::INFINITY, f64::min);
            let memory = -FORGOTTEN.ln() / slowest;
            let since = plan[first].t0 - memory;
            let warm = plan[..first].partition_point(|p| p.t0 < since);
            let mut s = [[0.0f64; 2]; 2];
            for i in warm..first + out.len() {
                if i >= first {
                    out[i - first] = s.map(|axis| axis.map(|x| x as f32));
                }
                for (axis, spring) in springs[c].iter().enumerate() {
                    s[axis] = advance(plan, [i, axis], (spring, rub(i, axis)), s[axis], plan[i].time);
                }
            }
        });
        Ringing { plan, springs, shapers, states, ways, rubs }
    }

    /// Offset of the nozzle from its commanded XY, `dt` seconds into move `i`, mm.
    pub fn offset(&self, i: usize, dt: f32) -> [f32; 2] {
        [0, 1].map(|axis| {
            let sum: f64 = self.shapers[axis].iter().map(|&(weight, delay)| weight * self.unshaped(i, dt, -delay, axis)).sum();
            sum as f32
        })
    }

    /// Where the nozzle would be without a shaper, `shift` seconds before or after the moment `dt` into move `i`,
    /// seen from the commanded position at that moment.
    fn unshaped(&self, i: usize, dt: f32, shift: f64, axis: usize) -> f64 {
        let plan = self.plan;
        let along = |j: usize, dt: f32| f64::from(plan[j].travelled(dt) * plan[j].dir[axis]);
        let t = plan[i].t0 + f64::from(dt) + shift;
        // From the start of move i to the start of move j, which t lies in. Jumps have no length and do not count.
        let (mut j, mut way) = (i, 0.0f64);
        while j > 0 && plan[j].t0 > t {
            j -= 1;
            way -= f64::from(plan[j].len * plan[j].dir[axis]);
        }
        while j + 1 < plan.len() && plan[j + 1].t0 <= t && j >= i {
            way += f64::from(plan[j].len * plan[j].dir[axis]);
            j += 1;
        }
        let since = (t - plan[j].t0).max(0.0) as f32;
        let start = self.states[j][axis].map(f64::from);
        way + along(j, since) - along(i, dt)
            + advance(plan, [j, axis], (&self.springs[j / CHUNK][axis], self.rubs[axis] * f64::from(self.ways[j][axis])), start, since)[0]
    }
}

/// `state` of an axis at the start of move `i`, moved on by `dt` seconds within that move, against the friction `rub`.
fn advance(plan: &[Planned], [i, axis]: [usize; 2], (spring, rub): (&Spring, f64), mut state: [f64; 2], dt: f32) -> [f64; 2] {
    let p = &plan[i];
    let before = if i > 0 { plan[i - 1].v1 * plan[i - 1].dir[axis] } else { 0.0 };
    // The corner: the command's speed jumps, the nozzle's does not.
    state[1] -= f64::from(p.v0 * p.dir[axis] - before);
    let along = f64::from(p.accel * p.dir[axis]);
    let mut left = dt;
    for (time, a) in p.phases().into_iter().zip([along, 0.0, -along]) {
        let t = left.min(time);
        if t > 0.0 {
            state = spring.step(state, a + rub, f64::from(t));
            left -= t;
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use layerlens_toolpath::JunctionKind;

    use super::*;
    use crate::plan::{plan, tests::log};

    fn printer(kind: ShaperType, mistuning: f32) -> Printer {
        let axis = Axis { frequency_hz: 40.0, damping: 0.1 };
        Printer { x: axis, y: axis, input_shaper: InputShaper { kind, mistuning }, guide_friction_n: 0.0, ..Default::default() }
    }

    /// The largest sideways offset on the second leg of an L, from 3 mm after the corner on.
    fn ghost(printer: &Printer, accel: f32) -> f32 {
        let plan = plan(&log(&[[0.0, 0.0], [80.0, 0.0], [80.0, 80.0]], 200.0, accel, (JunctionKind::Jerk, 9.0)), printer);
        let ringing = Ringing::new(&plan, printer, &[]);
        (30..300).map(|i| ringing.offset(1, plan[1].time_at(i as f32 * 0.1))[0].abs()).fold(0.0, f32::max)
    }

    #[test]
    fn the_step_response_is_the_textbook_one() {
        let s = Spring::new(Axis { frequency_hz: 40.0, damping: 0.1 }, 1.0);
        // 12 000 mm/s² at 40 Hz: 0.19 mm at rest, and an overshoot of e^(−πζ/√(1−ζ²)).
        let rest = -12_000.0 / (s.w * s.w);
        assert!((rest.abs() - 0.19).abs() < 0.001);
        let peak = s.step([0.0; 2], 12_000.0, std::f64::consts::PI / s.wd)[0];
        let overshoot = (-std::f64::consts::PI * 0.1 / 0.99f64.sqrt()).exp();
        assert!((peak / rest - 1.0 - overshoot).abs() < 1e-6);
        // Two short steps are one long step.
        let half = s.step(s.step([0.01, 2.0], 500.0, 0.004), 500.0, 0.004);
        let whole = s.step([0.01, 2.0], 500.0, 0.008);
        assert!((half[0] - whole[0]).abs() < 1e-12 && (half[1] - whole[1]).abs() < 1e-9);
    }

    #[test]
    fn ghosts_are_one_period_of_travel_apart() {
        let p = printer(ShaperType::None, 0.0);
        let plan = plan(&log(&[[0.0, 0.0], [80.0, 0.0], [80.0, 200.0]], 200.0, 20_000.0, (JunctionKind::Jerk, 9.0)), &p);
        let ringing = Ringing::new(&plan, &p, &[]);
        // Upward zero crossings of the sideways offset, at full speed.
        let at = |y: f32| ringing.offset(1, plan[1].time_at(y))[0];
        let crossings: Vec<f32> = (200..3000).map(|i| i as f32 * 0.01).filter(|y| at(*y) < 0.0 && at(*y + 0.01) >= 0.0).collect();
        assert!(crossings.len() >= 3);
        for w in crossings.windows(2) {
            // 200 mm/s at 40 Hz, a little longer for the damping.
            assert!((w[1] - w[0] - 5.0 / 0.99f32.sqrt()).abs() < 0.05, "{crossings:?}");
        }
    }

    #[test]
    fn friction_makes_an_axis_trail_and_stick_there() {
        let p = Printer { guide_friction_n: 2.0, head_mass_g: 500.0, ..printer(ShaperType::None, 0.0) };
        let log = log(&[[0.0, 0.0], [80.0, 0.0], [80.0, 80.0], [0.0, 80.0]], 50.0, 5_000.0, (JunctionKind::Jerk, 9.0));
        let plan = plan(&log, &p);
        let ringing = Ringing::new(&plan, &p, &[]);
        let at = |i: usize, way: f32| ringing.offset(i, plan[i].time_at(way));
        // 4000 mm/s² against 40 Hz: 0.063 mm.
        let lag = 4000.0 / (40.0 * std::f32::consts::TAU).powi(2);
        assert!((at(0, 60.0)[0] + lag).abs() < 2e-3, "{:?}", at(0, 60.0));
        assert!((at(1, 60.0)[0] + lag).abs() < 2e-3 && (at(1, 60.0)[1] + lag).abs() < 2e-3, "X does not stay where it stopped");
        assert!((at(2, 60.0)[0] - lag).abs() < 2e-3, "{:?}", at(2, 60.0));
    }

    #[test]
    fn the_shaper_and_the_acceleration_matter() {
        let plain = ghost(&printer(ShaperType::None, 0.0), 10_000.0);
        assert!(plain > 0.01, "{plain}");
        for kind in [ShaperType::Zv, ShaperType::Mzv] {
            let tuned = ghost(&printer(kind, 0.0), 10_000.0);
            let off = ghost(&printer(kind, 0.2), 10_000.0);
            assert!(tuned < plain * 0.03, "{kind:?}: {tuned} of {plain}");
            assert!(off > tuned * 2.0 && off < plain, "{kind:?}: {off}, tuned {tuned}, plain {plain}");
        }
        assert!(plain > 1.5 * ghost(&printer(ShaperType::None, 0.0), 2_000.0));
    }

    #[test]
    fn a_circle_keeps_its_place_but_not_its_size() {
        // 20 mm radius at 100 mm/s, 40 Hz: the plain spring swings out by about v²/r/ω² = 8 µm; MZV pulls it in.
        let points: Vec<[f32; 2]> = (0..=720).map(|i| (i as f32).to_radians()).map(|a| [20.0 * a.cos(), 20.0 * a.sin()]).collect();
        let out = |kind| {
            let p = printer(kind, 0.0);
            let plan = plan(&log(&points, 100.0, 10_000.0, (JunctionKind::Jerk, 20.0)), &p);
            let ringing = Ringing::new(&plan, &p, &[]);
            let turn = 300..660;
            let n = turn.len() as f32;
            turn.map(|i| (ringing.offset(i, 0.0), points[i])).map(|(o, q)| (o[0] * q[0] + o[1] * q[1]) / 20.0).sum::<f32>() / n
        };
        let (plain, shaped) = (out(ShaperType::None), out(ShaperType::Mzv));
        assert!((plain - 0.0079).abs() < 0.001, "{plain}");
        assert!(shaped < 0.0 && shaped > -0.0079, "{shaped}");
    }

    #[test]
    fn a_heavy_print_detunes_the_shaper() {
        let p = printer(ShaperType::Mzv, 0.0);
        let plan = plan(&log(&[[0.0, 0.0], [0.0, 80.0], [80.0, 80.0]], 200.0, 10_000.0, (JunctionKind::Jerk, 9.0)), &p);
        // Along X after a corner that stopped Y: the offset in Y.
        let worst = |load: f32| {
            let ringing = Ringing::new(&plan, &p, &[load]);
            (30..300).map(|i| ringing.offset(1, plan[1].time_at(i as f32 * 0.1))[1].abs()).fold(0.0, f32::max)
        };
        assert!(worst(400.0) > 2.0 * worst(0.0), "{} {}", worst(400.0), worst(0.0));
    }

    #[test]
    fn chunks_do_not_show() {
        // A zigzag over several chunks, solved in chunks and in one go.
        let p = printer(ShaperType::None, 0.0);
        let points: Vec<[f32; 2]> = (0..CHUNK * 2 + 100).map(|i| [i as f32 * 0.3, (i % 2) as f32 * 0.4]).collect();
        let plan = plan(&log(&points, 100.0, 5000.0, (JunctionKind::Jerk, 9.0)), &p);
        let ringing = Ringing::new(&plan, &p, &[]);
        let mut s = [[0.0f64; 2]; 2];
        for (i, state) in ringing.states.iter().enumerate() {
            for axis in 0..2 {
                assert!((f64::from(state[axis][0]) - s[axis][0]).abs() < 2e-5, "move {i}");
                s[axis] = advance(&plan, [i, axis], (&ringing.springs[0][axis], 0.0), s[axis], plan[i].time);
            }
        }
    }
}
