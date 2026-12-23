//! Extrusion: how much plastic really comes out of the nozzle along each move.
//!
//! The pressure in the nozzle follows the feeder late: `K·dQ/dt + Q = Qc`, with `K` what pressure advance leaves over.
//! Integrated, the plastic that is missing or left over between two moments is exactly `K·ΔQ`: thin starts, thick
//! corners, and nothing lost. The drive gear's eccentricity and the filament's diameter follow the fed length. The nozzle
//! melts only so much: fast, cold or in cold air the melt stays stiff and the gear slips.

use layerlens_toolpath::{Motion, move_flags};

use crate::config::SimConfig;
use crate::heat::Air;
use crate::materials::{GENERIC, MaterialProps};
use crate::melt::viscosity;
use crate::plan::Planned;
use crate::rng;

/// Tag of the filament's diameter in the random hashes.
const DRIFT: u64 = 0xF10A;
/// Tag of the soft filament's jams, and how much filament passes between them, mm (estimated).
const JAMS: u64 = 0xF1AB;
const JAM_MM: f64 = 5.0;
/// The diameter drifts over about this much filament, mm (estimated).
const DRIFT_MM: f64 = 400.0;
/// Cross-section of 1.75 mm filament, mm².
pub(crate) const FILAMENT: f32 = 2.405;
/// What a hot end melts when the file does not say, mm³/s (typical).
const MELTS: f32 = 15.0;
/// At that flow the melt leaves the nozzle colder by this share of what separates the nozzle from the air (estimated).
const CORE: f32 = 0.1;
/// The melt thins as it is sheared: the pressure rises with this power of the viscosity (typical).
const SHEAR: f32 = 0.4;
/// Up to this share of the load at full flow the gear does not slip; at full flow it loses that much (estimated).
const LIGHT: f32 = 0.4;
const SLIP: f32 = 0.03;
/// In air this close below the softening temperature the filament gets soft before the nozzle, K, and what that costs at
/// most (estimated).
const CREEP_K: f32 = 10.0;
const CREEP: f32 = 0.4;
/// What comes out stays within these shares of what was asked for; more would be a blob or a gap of its own.
const SHARE: [f32; 2] = [0.3, 1.8];

/// The extrusion of a whole print. Flows are in mm of filament per second.
pub(crate) struct Flow<'a> {
    plan: &'a [Planned],
    /// Per move: the real flow at its start, the filament per mm of way, and the pressure lag in s.
    start: Vec<[f32; 3]>,
    /// Per move: filament fed before it, mm.
    fed: Vec<f64>,
    /// Per move: share of the flow that slips, and what filament gone soft early costs at most.
    lost: Vec<[f32; 2]>,
    cfg: &'a SimConfig,
}

/// Share of the flow that the gear loses when `flow` mm³/s are asked of a hot end that melts `most`.
fn slip(flow: f32, most: f32, nozzle: f32, air_c: f32, material: &MaterialProps) -> f32 {
    let full = flow / most;
    let melt = nozzle - CORE * (nozzle - air_c) * full;
    let usual = material.nozzle_c - CORE * (material.nozzle_c - 25.0);
    let load = full * 10f32.powf(SHEAR * (viscosity(material, melt) - viscosity(material, usual)));
    SLIP * ((load - LIGHT) / (1.0 - LIGHT)).max(0.0).powi(2)
}

/// The real flow `t` seconds on, when the wanted flow runs from `from` with the constant `slope`.
fn follow(flow: f32, from: f32, slope: f32, lag: f32, t: f32) -> f32 {
    let late = slope * lag;
    from + slope * t - late + (flow - from + late) * (-t / lag).exp()
}

/// The flow `dt` seconds into a move, from `[flow at the start, filament per mm, lag]`.
fn within(p: &Planned, [mut flow, per_mm, lag]: [f32; 3], dt: f32) -> f32 {
    if lag <= 0.0 {
        return p.speed_at(dt) * per_mm;
    }
    let ramp = p.accel * per_mm;
    let mut left = dt;
    for (time, from, slope) in p.phases().into_iter().zip([(p.v0, ramp), (p.vc, 0.0), (p.vc, -ramp)]).map(|(t, (v, s))| (t, v * per_mm, s)) {
        let t = left.min(time);
        if t > 0.0 {
            flow = follow(flow, from, slope, lag, t);
            left -= t;
        }
    }
    flow
}

impl<'a> Flow<'a> {
    /// Follows the pressure through the whole plan. `melts`: what the hot end melts, mm³/s, if it is known.
    pub fn new(motion: &Motion, plan: &'a [Planned], cfg: &'a SimConfig, materials: &[MaterialProps], air: &Air, melts: Option<f32>) -> Self {
        let melts = melts.unwrap_or(MELTS);
        let mut start = Vec::with_capacity(plan.len());
        let mut fed = Vec::with_capacity(plan.len());
        let mut lost = Vec::with_capacity(plan.len());
        let (mut flow, mut sum) = (0.0f32, 0.0f64);
        // Pressure that retractions took away, as flow; pushing the filament back returns it.
        let mut taken = 0.0f32;
        let mut before = 0.0f32;
        for (m, p) in motion.moves.iter().zip(plan) {
            let state = motion.states.get(m.state as usize);
            let material = materials.get(state.map_or(0, |s| s.tool as usize)).unwrap_or(&GENERIC);
            let nozzle = air.nozzle(state, material);
            let lag = cfg.printer.pressure_advance_error_s * material.pressure_lag;
            let moved = m.flags & (move_flags::WAIT | move_flags::JUMP) == 0;
            let per_mm = if p.len > 0.0 && moved { m.e.max(0.0) / p.len } else { 0.0 };
            start.push([flow, per_mm, lag]);
            fed.push(sum);
            let slips = if per_mm > 0.0 { slip(p.vc * per_mm * FILAMENT, melts, nozzle, air.air_c, material) } else { 0.0 };
            lost.push([slips, CREEP * 0.5 * ((air.air_c - material.set_temp_c) / CREEP_K + 1.0).clamp(0.0, 2.0)]);
            flow = within(p, [flow, per_mm, lag], p.time);
            if moved {
                sum += f64::from(m.e);
                if lag > 0.0 && p.len <= 0.0 && m.e > 0.0 {
                    let back = taken.min(m.e / lag);
                    flow += back;
                    taken -= back;
                } else if lag > 0.0 && m.e < 0.0 {
                    // The flow has died down by the end of the move; what counts is what it was.
                    taken = taken.max((-m.e / lag).min(before));
                    flow = (flow + m.e / lag).max(0.0);
                }
                if per_mm > 0.0 {
                    before = flow;
                    taken = 0.0;
                }
            }
        }
        Flow { plan, start, fed, lost, cfg }
    }

    /// Share of the wanted plastic that comes out around `s` mm into move `i`, averaged over a bead width.
    pub fn share(&self, i: usize, s: f32, width: f32) -> f32 {
        let p = &self.plan[i];
        let [_, per_mm, lag] = self.start[i];
        if per_mm <= 0.0 {
            return 1.0;
        }
        let (a, b) = ((s - width * 0.5).max(0.0), (s + width * 0.5).min(p.len));
        let at = |s: f32| within(p, self.start[i], p.time_at(s));
        // Short moves average over their own length only, so what they miss is not counted twice.
        let pressure = if b > a { -lag * (at(b) - at(a)) / (per_mm * (b - a)) } else { 0.0 };
        (1.0 + self.cfg.effects.flow * self.feeds(i, s, pressure)).clamp(SHARE[0], SHARE[1])
    }

    /// What the gear, the filament's diameter and slipping add to the share `more` that is too much `s` mm into move `i`.
    pub fn feeds(&self, i: usize, s: f32, more: f32) -> f32 {
        let fed = self.fed[i] + f64::from(self.start[i][1] * s);
        let printer = &self.cfg.printer;
        let turn = (fed / f64::from(printer.feeder_circumference_mm)).fract() as f32 * std::f32::consts::TAU;
        let feeder = printer.feeder_eccentricity * turn.sin();
        let drift = printer.filament_drift * (2.0 * rng::noise1(self.cfg.seed, DRIFT, fed / DRIFT_MM) - 1.0);
        let [slips, creep] = self.lost[i];
        let creep = if creep > 0.0 { creep * rng::noise1(self.cfg.seed, JAMS, fed / JAM_MM) } else { 0.0 };
        more + feeder + drift - slips - creep
    }

    /// Filament still under pressure at the end of move `i`, mm: what can ooze on the way to the next line.
    pub fn leftover(&self, i: usize) -> f32 {
        within(&self.plan[i], self.start[i], self.plan[i].time) * self.start[i][2]
    }
}

#[cfg(test)]
mod tests {
    use layerlens_toolpath::JunctionKind;

    use super::*;
    use crate::materials::PLA;
    use crate::plan::{plan, tests::log};

    const AIR: Air = Air { bed_c: 60.0, air_c: 25.0, nozzle_c: None };

    #[test]
    fn a_cold_nozzle_or_cold_air_costs_plastic_at_speed() {
        let at = |flow, nozzle, air| slip(flow, 21.0, nozzle, air, &PLA);
        assert_eq!(at(5.0, 215.0, 25.0), 0.0);
        assert!((at(21.0, 215.0, 25.0) - SLIP).abs() < 1e-4);
        assert!(at(21.0, 185.0, 25.0) > 0.08, "{}", at(21.0, 185.0, 25.0));
        assert!(at(21.0, 235.0, 25.0) < at(21.0, 215.0, 25.0));
        assert!(at(21.0, 215.0, -10.0) > at(21.0, 215.0, 50.0));
    }

    #[test]
    fn a_hot_chamber_jams_pla() {
        let cfg = config(0.0);
        let mut motion = log(&[[0.0, 0.0], [2000.0, 0.0]], 50.0, 2000.0, (JunctionKind::Jerk, 9.0));
        motion.moves[0].e = 60.0;
        let plan = plan(&motion, &cfg.printer);
        let least = |air_c| {
            let flow = Flow::new(&motion, &plan, &cfg, &[PLA], &Air { air_c, ..AIR }, None);
            (0..400).map(|k| flow.share(0, 5.0 + k as f32 * 4.9, 0.4)).fold(1.0, f32::min)
        };
        assert_eq!(least(45.0), 1.0);
        assert!(least(65.0) < 0.9);
    }

    fn config(lag: f32) -> SimConfig {
        let mut cfg = SimConfig::default();
        cfg.printer.pressure_advance_error_s = lag;
        cfg.printer.feeder_eccentricity = 0.0;
        cfg.printer.filament_drift = 0.0;
        cfg
    }

    #[test]
    fn starts_are_thin_and_ends_are_thick() {
        let cfg = config(0.002);
        let motion = log(&[[0.0, 0.0], [60.0, 0.0]], 100.0, 2000.0, (JunctionKind::Jerk, 9.0));
        let plan = plan(&motion, &cfg.printer);
        let flow = Flow::new(&motion, &plan, &cfg, &[PLA], &AIR, Some(500.0));
        assert!(flow.share(0, 1.0, 0.4) < 0.97);
        assert!((flow.share(0, 30.0, 0.4) - 1.0).abs() < 1e-3);
        assert!(flow.share(0, 59.0, 0.4) > 1.03);
    }

    #[test]
    fn the_plastic_adds_up() {
        let cfg = config(0.0005);
        let motion = log(&[[0.0, 0.0], [40.0, 0.0], [40.0, 40.0]], 80.0, 1000.0, (JunctionKind::Jerk, 9.0));
        let plan = plan(&motion, &cfg.printer);
        let flow = Flow::new(&motion, &plan, &cfg, &[PLA], &AIR, Some(500.0));
        // Windows side by side over both moves, plus what is still in the nozzle.
        let mut out = 0.0f64;
        for i in 0..2 {
            for k in 0..400 {
                out += f64::from(flow.share(i, (k as f32 + 0.5) * 0.1, 0.1)) * f64::from(flow.start[i][1]) * 0.1;
            }
        }
        out += f64::from(flow.leftover(1));
        assert!((out - 2.0).abs() < 0.002, "{out}");
    }

    #[test]
    fn perfect_advance_changes_nothing() {
        let cfg = config(0.0);
        let motion = log(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]], 100.0, 2000.0, (JunctionKind::Jerk, 9.0));
        let plan = plan(&motion, &cfg.printer);
        let flow = Flow::new(&motion, &plan, &cfg, &[PLA], &AIR, Some(500.0));
        assert!((0..50).all(|k| flow.share(1, k as f32 * 0.1, 0.4) == 1.0));
    }

    #[test]
    fn a_prime_brings_the_pressure_back() {
        let cfg = config(0.002);
        // Two lines with a travel between them, with and without a retraction around it.
        let start = |retract: f32| {
            let mut motion =
                log(&[[0.0, 0.0], [30.0, 0.0], [30.0, 0.0], [30.0, 9.0], [30.0, 9.0], [60.0, 9.0]], 60.0, 5000.0, (JunctionKind::Jerk, 9.0));
            for (i, e) in [(1, -retract), (2, 0.0), (3, retract)] {
                motion.moves[i].e = e;
            }
            let plan = plan(&motion, &cfg.printer);
            Flow::new(&motion, &plan, &cfg, &[PLA], &AIR, Some(500.0)).share(4, 0.2, 0.4)
        };
        assert!(start(0.8) > start(0.0) + 0.02, "{} {}", start(0.8), start(0.0));
    }

    #[test]
    fn the_gear_repeats_with_its_circumference() {
        let mut cfg = config(0.0);
        cfg.printer.feeder_eccentricity = 0.02;
        cfg.printer.feeder_circumference_mm = 0.5;
        // 1 mm of filament over 100 mm of way: two turns.
        let motion = log(&[[0.0, 0.0], [100.0, 0.0]], 100.0, 2000.0, (JunctionKind::Jerk, 9.0));
        let plan = plan(&motion, &cfg.printer);
        let flow = Flow::new(&motion, &plan, &cfg, &[PLA], &AIR, Some(500.0));
        assert!((flow.share(0, 12.5, 0.4) - 1.02).abs() < 1e-4);
        assert!((flow.share(0, 62.5, 0.4) - 1.02).abs() < 1e-4);
        assert!((flow.share(0, 37.5, 0.4) - 0.98).abs() < 1e-4);
    }
}
