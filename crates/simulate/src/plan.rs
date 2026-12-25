//! The firmware's motion planner: when every move starts and how fast it goes. Trapezoidal speeds with full
//! look-ahead, limited at the corners by jerk (Marlin, Bambu), square corner velocity (Klipper) or junction deviation.

use layerlens_toolpath::{JunctionKind, MachineState, Motion, Move, move_flags};

use crate::config::Printer;

/// Acceleration when neither the file nor the config names one, mm/s².
const ACCEL: f32 = 5_000.0;
/// XY jerk limit when the file names no corner limit, mm/s.
const JERK: f32 = 9.0;
/// Speed of a move that comes without one, mm/s.
const FEED: f32 = 50.0;
/// Shorter moves do not travel (mm).
const MIN_LEN: f32 = 1e-5;

/// One move as the machine runs it: speed up from `v0`, hold `vc`, slow down to `v1`, at the rate `accel`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Planned {
    /// When it starts, s.
    pub t0: f64,
    /// How long it takes, s.
    pub time: f32,
    /// Travelled length, mm; 0 for a move that stands still (wait, retraction, jump).
    pub len: f32,
    /// Direction in XYZ, unit length; 0 when standing still.
    pub dir: [f32; 3],
    /// Speeds at the start, in the middle and at the end, mm/s.
    pub v0: f32,
    pub vc: f32,
    pub v1: f32,
    /// Rate of both ramps, mm/s².
    pub accel: f32,
}

impl Planned {
    /// Durations of the ramp up, the cruise and the ramp down.
    pub fn phases(&self) -> [f32; 3] {
        if self.len <= 0.0 {
            return [0.0, self.time, 0.0];
        }
        let up = (self.vc - self.v0) / self.accel;
        let down = (self.vc - self.v1) / self.accel;
        [up, (self.time - up - down).max(0.0), down]
    }

    /// Speed `dt` seconds into the move, mm/s.
    pub fn speed_at(&self, dt: f32) -> f32 {
        (self.v0 + self.accel * dt.max(0.0)).min(self.vc).min(self.v1 + self.accel * (self.time - dt).max(0.0))
    }

    /// How far the move is after `dt` seconds, mm.
    pub fn travelled(&self, dt: f32) -> f32 {
        if self.len <= 0.0 || dt <= 0.0 {
            return 0.0;
        }
        let left = self.time - dt;
        if left <= 0.0 {
            return self.len;
        }
        let [up, _, down] = self.phases();
        if dt < up {
            self.v0 * dt + 0.5 * self.accel * dt * dt
        } else if left < down {
            self.len - self.v1 * left - 0.5 * self.accel * left * left
        } else {
            (self.vc * self.vc - self.v0 * self.v0) / (2.0 * self.accel) + self.vc * (dt - up)
        }
    }

    /// Time since the start at which `s` mm are travelled.
    pub fn time_at(&self, s: f32) -> f32 {
        if self.len <= 0.0 || s <= 0.0 {
            return 0.0;
        }
        if s >= self.len {
            return self.time;
        }
        let a = self.accel;
        let s_up = (self.vc * self.vc - self.v0 * self.v0) / (2.0 * a);
        if s < s_up {
            return ((self.v0 * self.v0 + 2.0 * a * s).sqrt() - self.v0) / a;
        }
        let s_down = (self.vc * self.vc - self.v1 * self.v1) / (2.0 * a);
        let left = self.len - s;
        if left < s_down {
            return self.time - ((self.v1 * self.v1 + 2.0 * a * left).sqrt() - self.v1) / a;
        }
        (self.vc - self.v0) / a + (s - s_up) / self.vc
    }
}

/// `limit` when it is known, else unlimited.
fn known(limit: f32) -> f32 {
    if limit > 0.0 { limit } else { f32::INFINITY }
}

/// The highest value along `dir` that keeps every axis within its own limit.
fn axis_limit(dir: [f32; 3], limits: [f32; 4]) -> f32 {
    (0..3).map(|i| if dir[i].abs() > 1e-6 { known(limits[i]) / dir[i].abs() } else { f32::INFINITY }).fold(f32::INFINITY, f32::min)
}

/// The move on its own: length, direction, acceleration and top speed. Corners and ramps come later.
fn alone(from: [f32; 3], m: &Move, s: &MachineState, printer: &Printer) -> Planned {
    if m.flags & move_flags::WAIT != 0 {
        return Planned { time: m.feed.max(0.0), ..Default::default() };
    }
    if m.flags & move_flags::JUMP != 0 {
        return Planned::default();
    }
    let feed = if m.feed > 0.0 { m.feed } else { FEED };
    let d = [m.to[0] - from[0], m.to[1] - from[1], m.to[2] - from[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let fallback = known(printer.acceleration.unwrap_or(0.0)).min(if s.accel_print > 0.0 { s.accel_print } else { ACCEL });
    if len < MIN_LEN {
        // Filament only: a ramp up and down of its own.
        let e = m.e.abs();
        let v = feed.min(known(s.max_speed[3]));
        let a = if s.accel_retract > 0.0 { s.accel_retract } else { fallback }.min(known(s.max_accel[3]));
        let time = if e * a < v * v { 2.0 * (e / a).sqrt() } else { e / v + v / a };
        return Planned { time, ..Default::default() };
    }
    let dir = d.map(|x| x / len);
    let own = if m.e > 0.0 { s.accel_print } else { s.accel_travel };
    let wanted = printer.acceleration.unwrap_or(if own > 0.0 { own } else { fallback });
    Planned { len, dir, vc: feed.min(axis_limit(dir, s.max_speed)), accel: wanted.min(axis_limit(dir, s.max_accel)), ..Default::default() }
}

/// The highest speed through the corner between two moves.
fn corner(a: &Planned, b: &Planned, s: &MachineState, printer: &Printer) -> f32 {
    let top = a.vc.min(b.vc);
    let (kind, value) = match printer.corner_velocity {
        Some(v) => (JunctionKind::SquareCorner, v),
        None if s.junction > 0.0 => (s.junction_kind, s.junction),
        None => (JunctionKind::Jerk, 0.0),
    };
    let accel = a.accel.min(b.accel);
    let deviation = match kind {
        JunctionKind::SquareCorner => value * value * (std::f32::consts::SQRT_2 - 1.0) / accel,
        JunctionKind::Deviation => value,
        JunctionKind::Jerk | JunctionKind::Unknown => {
            let step = [b.dir[0] - a.dir[0], b.dir[1] - a.dir[1], b.dir[2] - a.dir[2]];
            let xy = |j: f32| if j > 0.0 { j } else { JERK };
            return top.min(axis_limit(step, [xy(s.jerk[0]), xy(s.jerk[1]), s.jerk[2], 0.0]));
        }
    };
    // Klipper's cornering circle; θ is the angle between the two moves, π when they go straight on.
    let cos = -(a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1] + a.dir[2] * b.dir[2]).clamp(-1.0, 1.0);
    let half_sin = (0.5 * (1.0 - cos)).sqrt();
    if half_sin > 0.999_999 {
        return top;
    }
    let radius = deviation * half_sin / (1.0 - half_sin);
    // The circle must also fit into both moves.
    let half_tan = half_sin / (0.5 * (1.0 + cos)).sqrt().max(1e-6);
    let fit = 0.5 * a.len.min(b.len) * half_tan;
    top.min((accel * radius.min(fit)).sqrt())
}

/// Plans the whole print. Every move of `motion` gets one entry, in the same order.
pub(crate) fn plan(motion: &Motion, printer: &Printer) -> Vec<Planned> {
    let unknown = MachineState {
        accel_print: 0.0,
        accel_travel: 0.0,
        accel_retract: 0.0,
        jerk: [0.0; 4],
        junction: 0.0,
        junction_kind: JunctionKind::Unknown,
        max_accel: [0.0; 4],
        max_speed: [0.0; 4],
        fan: 0.0,
        aux_fan: 0.0,
        chamber_fan: 0.0,
        advance_s: None,
        nozzle_c: 0.0,
        bed_c: 0.0,
        chamber_c: 0.0,
        tool: 0,
        feature: 0,
    };
    let state = |m: &Move| motion.states.get(m.state as usize).unwrap_or(&unknown);
    let mut from = motion.start;
    let mut out: Vec<Planned> = Vec::with_capacity(motion.moves.len());
    for m in &motion.moves {
        let mut p = alone(from, m, state(m), printer);
        // The corner speed, as if both moves were long enough.
        if m.flags & move_flags::SYNC == 0
            && p.len > 0.0
            && let Some(before) = out.last().filter(|b| b.len > 0.0)
        {
            p.v0 = corner(before, &p, state(m), printer);
        }
        out.push(p);
        from = m.to;
    }
    // Backwards: never enter a move faster than its end can be braked to.
    let mut next = 0.0f32;
    for p in out.iter_mut().rev() {
        p.v1 = next;
        p.v0 = p.v0.min((next * next + 2.0 * p.accel * p.len).sqrt());
        next = p.v0;
    }
    // Forwards: never leave a move faster than it can speed up to. Then the top speed and the times follow.
    let mut t = 0.0f64;
    let mut entry = 0.0f32;
    for p in &mut out {
        p.t0 = t;
        if p.len > 0.0 {
            p.v0 = entry;
            let a2 = 2.0 * p.accel * p.len;
            p.v1 = p.v1.min((entry * entry + a2).sqrt());
            p.vc = p.vc.min((0.5 * (a2 + p.v0 * p.v0 + p.v1 * p.v1)).sqrt()).max(p.v0).max(p.v1);
            let ramps = (2.0 * p.vc * p.vc - p.v0 * p.v0 - p.v1 * p.v1) / (2.0 * p.accel);
            p.time = (2.0 * p.vc - p.v0 - p.v1) / p.accel + (p.len - ramps).max(0.0) / p.vc;
            entry = p.v1;
        } else {
            entry = 0.0;
        }
        t += f64::from(p.time);
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A log of extruding moves through `points` at `feed`, all with `accel` and a corner limit.
    pub(crate) fn log(points: &[[f32; 2]], feed: f32, accel: f32, junction: (JunctionKind, f32)) -> Motion {
        let state = MachineState {
            accel_print: accel,
            accel_travel: accel,
            accel_retract: 0.0,
            jerk: if junction.0 == JunctionKind::Jerk { [junction.1; 4] } else { [0.0; 4] },
            junction: if junction.0 == JunctionKind::Jerk { 0.0 } else { junction.1 },
            junction_kind: junction.0,
            max_accel: [0.0; 4],
            max_speed: [0.0; 4],
            fan: 1.0,
            nozzle_c: 220.0,
            bed_c: 60.0,
            aux_fan: 0.0,
            chamber_fan: 0.0,
            advance_s: None,
            chamber_c: 0.0,
            tool: 0,
            feature: 0,
        };
        let moves = points[1..].iter().map(|p| Move { to: [p[0], p[1], 0.2], e: 1.0, feed, state: 0, flags: 0 }).collect();
        Motion { moves, states: vec![state], segment_moves: Vec::new(), start: [points[0][0], points[0][1], 0.2] }
    }

    fn near(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "{a} is not {b}");
    }

    #[test]
    fn a_long_move_is_a_trapezoid() {
        let p = plan(&log(&[[0.0, 0.0], [100.0, 0.0]], 100.0, 1000.0, (JunctionKind::Jerk, 9.0)), &Printer::default());
        // 0.1 s and 5 mm per ramp, 90 mm at full speed.
        near(p[0].time, 1.1, 1e-4);
        near(p[0].vc, 100.0, 1e-3);
        near(p[0].time_at(5.0), 0.1, 1e-4);
        near(p[0].time_at(50.0), 0.55, 1e-4);
        near(p[0].time_at(95.0), 1.0, 1e-4);
        near(p[0].phases().iter().sum(), p[0].time, 1e-5);
        for s in [0.0, 2.0, 5.0, 50.0, 95.0, 98.0, 100.0] {
            near(p[0].travelled(p[0].time_at(s)), s, 1e-2);
        }
    }

    #[test]
    fn a_short_move_is_a_triangle() {
        let p = plan(&log(&[[0.0, 0.0], [1.0, 0.0]], 100.0, 1000.0, (JunctionKind::Jerk, 9.0)), &Printer::default());
        near(p[0].vc, 1000f32.sqrt(), 1e-2);
        near(p[0].time, 2.0 * (1.0f32 / 1000.0).sqrt(), 1e-4);
    }

    #[test]
    fn corners_follow_the_firmware() {
        let square = [[0.0, 0.0], [50.0, 0.0], [50.0, 50.0]];
        // Klipper: the square corner velocity is the speed through 90° by definition.
        let k = plan(&log(&square, 100.0, 3000.0, (JunctionKind::SquareCorner, 5.0)), &Printer::default());
        near(k[0].v1, 5.0, 1e-2);
        // Marlin: each axis may jump by its jerk.
        let m = plan(&log(&square, 100.0, 3000.0, (JunctionKind::Jerk, 9.0)), &Printer::default());
        near(m[0].v1, 9.0, 1e-3);
        let straight = plan(&log(&[[0.0, 0.0], [50.0, 0.0], [99.0, 0.0]], 100.0, 3000.0, (JunctionKind::SquareCorner, 5.0)), &Printer::default());
        near(straight[0].v1, 100.0, 1e-3);
        // The override wins over the file.
        let fixed = Printer { corner_velocity: Some(20.0), ..Default::default() };
        near(plan(&log(&square, 100.0, 3000.0, (JunctionKind::Jerk, 9.0)), &fixed)[0].v1, 20.0, 1e-2);
    }

    #[test]
    fn look_ahead_brakes_over_several_moves() {
        // Twenty pieces of 0.5 mm: the last ones must already slow down for the stop.
        let points: Vec<[f32; 2]> = (0..=20).map(|i| [i as f32 * 0.5, 0.0]).collect();
        let p = plan(&log(&points, 200.0, 1000.0, (JunctionKind::Jerk, 9.0)), &Printer::default());
        let whole = plan(&log(&[[0.0, 0.0], [10.0, 0.0]], 200.0, 1000.0, (JunctionKind::Jerk, 9.0)), &Printer::default());
        near(p.iter().map(|m| m.time).sum(), whole[0].time, 1e-3);
        for w in p.windows(2) {
            near(w[0].v1, w[1].v0, 1e-3);
            near((w[1].t0 - w[0].t0) as f32, w[0].time, 1e-5);
        }
        near(p[19].v1, 0.0, 1e-6);
    }
}
