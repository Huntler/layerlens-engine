//! Builds the optional motion log ([`Motion`]) while the interpreter walks the commands. The interpreter holds
//! one of these only when `Options::motion_log` is on; with the log off none of this runs and the parse is the
//! same as without it.

use std::collections::BTreeMap;

use layerlens_toolpath::{Feature, Header, JunctionKind, MachineState, Motion, Move};

/// Klipper's default square corner velocity, used until the file says otherwise.
const KLIPPER_CORNER: f32 = 5.0;

/// Collects the moves in print order and interns the machine states.
///
/// The state in effect is edited through [`MotionLog::set`]: a change only rewrites the current state, and a
/// new entry appears in [`Motion::states`] when the next move is pushed (and only if it differs from the last
/// one). Nothing here touches the parser's own results.
pub(crate) struct MotionLog {
    moves: Vec<Move>,
    states: Vec<MachineState>,
    /// The state in effect now.
    cur: MachineState,
    /// The state entry of the last pushed move; the interning compares against it.
    last: Option<MachineState>,
    start: [f32; 3],
}

impl MotionLog {
    /// A fresh log: the machine starts at `start` (machine axes, mm) in the state read from the header.
    pub(crate) fn new(start: [f32; 3], state: MachineState) -> Self {
        Self { moves: Vec::new(), states: Vec::with_capacity(64), cur: state, last: None, start }
    }

    /// Applies one change of the machine state; the new state is interned with the next move.
    pub(crate) fn set(&mut self, f: impl FnOnce(&mut MachineState)) {
        f(&mut self.cur);
    }

    /// Appends one move to its target `to` (mm) and returns its index.
    pub(crate) fn push(&mut self, to: [f64; 3], e: f32, feed: f32, flags: u8) -> u32 {
        let unchanged = matches!(&self.last, Some(s) if *s == self.cur);
        let state = if unchanged {
            self.states.len() as u32 - 1
        } else {
            self.states.push(self.cur);
            self.last = Some(self.cur);
            (self.states.len() - 1) as u32
        };
        self.moves.push(Move { to: [to[0] as f32, to[1] as f32, to[2] as f32], e, feed, state, flags });
        (self.moves.len() - 1) as u32
    }

    /// The finished log; `segment_moves` are the per-layer move indices the interpreter collected.
    pub(crate) fn into_motion(self, segment_moves: Vec<Vec<u32>>) -> Motion {
        Motion { moves: self.moves, states: self.states, segment_moves, start: self.start }
    }
}

/// The first entry of a header key's list as a number (`"220,220"` → 220), `None` when absent or not a number.
fn num_one(pairs: &BTreeMap<String, String>, key: &str) -> Option<f32> {
    for part in pairs.get(key)?.split([',', ';']) {
        if let Ok(x) = part.trim().trim_matches('"').parse::<f32>() {
            return Some(x);
        }
    }
    None
}

/// The first of `keys` that the header carries, as a number.
fn num(pairs: &BTreeMap<String, String>, keys: &[&str]) -> Option<f32> {
    keys.iter().find_map(|k| num_one(pairs, k))
}

/// `machine_max_speed_x/y/z/e`: one number per axis letter suffix, 0 when the header has none.
fn xyz_e(pairs: &BTreeMap<String, String>, key: &str) -> [f32; 4] {
    let mut v = [0.0f32; 4];
    for (i, suffix) in ["_x", "_y", "_z", "_e"].into_iter().enumerate() {
        v[i] = num_one(pairs, &format!("{key}{suffix}")).unwrap_or(0.0);
    }
    v
}

/// Whether the header says the file came from Klipper (`gcode_flavor: klipper`).
fn is_klipper(pairs: &BTreeMap<String, String>) -> bool {
    pairs.get("gcode_flavor").is_some_and(|v| v.trim().eq_ignore_ascii_case("klipper"))
}

/// The machine state at the start of the file, from the header's settings pairs. Whatever the header does not
/// carry stays 0 ("unknown"): the simulation has its own fallbacks.
pub(crate) fn initial_state(header: &Header) -> MachineState {
    let p = &header.pairs;
    let mut s = MachineState {
        // Marlin's `default_acceleration` and Cura's `acceleration_print` are what the slicer asks for;
        // `machine_max_acceleration_*` is only the machine's limit and comes last.
        accel_print: num(p, &["default_acceleration", "acceleration_print", "machine_max_acceleration_extruding"]).unwrap_or(0.0),
        accel_travel: num(p, &["travel_acceleration", "acceleration_travel", "machine_max_acceleration_travel"]).unwrap_or(0.0),
        accel_retract: num(p, &["machine_max_acceleration_retracting", "retract_acceleration"]).unwrap_or(0.0),
        jerk: xyz_e(p, "machine_max_jerk"),
        junction: 0.0,
        junction_kind: JunctionKind::Unknown,
        max_accel: xyz_e(p, "machine_max_acceleration"),
        max_speed: xyz_e(p, "machine_max_speed"),
        fan: 0.0,
        aux_fan: 0.0,
        chamber_fan: 0.0,
        advance_s: num(p, &["pressure_advance"]).filter(|_| num(p, &["enable_pressure_advance"]) == Some(1.0)),
        nozzle_c: num(p, &["nozzle_temperature", "temperature", "first_layer_temperature", "material_print_temperature"]).unwrap_or(0.0),
        bed_c: 0.0,
        chamber_c: 0.0,
        tool: 0,
        feature: Feature::Other as u8,
    };
    // Cura's `jerk_print` is the XY jerk limit, when the header names no machine jerk limits.
    if s.jerk[0] == 0.0
        && s.jerk[1] == 0.0
        && let Some(v) = num(p, &["jerk_print"])
    {
        s.jerk[0] = v;
        s.jerk[1] = v;
    }
    // Corner speed: a Marlin junction deviation (mm), a Klipper square corner velocity (mm/s) or a jerk limit.
    if let Some(v) = num(p, &["machine_max_junction_deviation", "junction_deviation"]).filter(|v| *v > 0.0) {
        s.junction = v;
        s.junction_kind = JunctionKind::Deviation;
    }
    if let Some(v) = num(p, &["square_corner_velocity"]).filter(|v| *v > 0.0) {
        s.junction = v;
        s.junction_kind = JunctionKind::SquareCorner;
    } else if s.junction_kind == JunctionKind::Unknown && is_klipper(p) {
        s.junction = KLIPPER_CORNER;
        s.junction_kind = JunctionKind::SquareCorner;
    }
    if s.junction_kind == JunctionKind::Unknown && s.jerk != [0.0; 4] {
        s.junction_kind = JunctionKind::Jerk;
    }
    s
}

/// Firmware retraction length in mm: `retraction_length`/`retract_length` (first entry), else 0.8.
pub(crate) fn retract_length(header: &Header) -> f32 {
    num(&header.pairs, &["retraction_length", "retract_length"]).filter(|x| *x > 0.0).unwrap_or(0.8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(pairs: &[(&str, &str)]) -> Header {
        let mut h = Header::default();
        for (k, v) in pairs {
            h.pairs.insert((*k).to_string(), (*v).to_string());
        }
        h
    }

    #[test]
    fn states_from_the_header() {
        let h = header(&[
            ("machine_max_acceleration_x", "12000,12000"),
            ("machine_max_acceleration_z", "1500"),
            ("machine_max_acceleration_extruding", "9000"),
            ("machine_max_speed_x", "500,200"),
            ("machine_max_jerk_x", "9"),
            ("machine_max_jerk_z", "3"),
            ("nozzle_temperature", "220,220"),
            ("gcode_flavor", "marlin"),
        ]);
        let s = initial_state(&h);
        assert_eq!(s.max_accel, [12000.0, 0.0, 1500.0, 0.0]);
        assert_eq!(s.max_speed, [500.0, 0.0, 0.0, 0.0]);
        assert_eq!(s.jerk, [9.0, 0.0, 3.0, 0.0]);
        assert_eq!(s.accel_print, 9000.0);
        assert!((s.nozzle_c - 220.0).abs() < 1e-6);
        assert_eq!(s.junction_kind, JunctionKind::Jerk);
        // Klipper without a corner velocity gets the default.
        let k = header(&[("gcode_flavor", "Klipper")]);
        let s = initial_state(&k);
        assert_eq!((s.junction, s.junction_kind), (KLIPPER_CORNER, JunctionKind::SquareCorner));
        // An empty header is all unknown.
        let s = initial_state(&Header::default());
        assert_eq!(s.max_accel, [0.0; 4]);
        assert_eq!(s.junction_kind, JunctionKind::Unknown);
        // What the slicer asks for wins over the machine's limit, and Cura's `jerk_print` fills the XY jerk.
        let c = header(&[
            ("default_acceleration", "1000"),
            ("acceleration_print", "1500"),
            ("machine_max_acceleration_extruding", "9000"),
            ("jerk_print", "8"),
        ]);
        let s = initial_state(&c);
        assert_eq!(s.accel_print, 1000.0);
        assert_eq!(s.jerk[0..2], [8.0, 8.0]);
        let d = header(&[("acceleration_print", "1500"), ("machine_max_acceleration_extruding", "9000")]);
        assert_eq!(initial_state(&d).accel_print, 1500.0);
        let t = header(&[("travel_acceleration", "3000"), ("machine_max_acceleration_travel", "9000")]);
        assert_eq!(initial_state(&t).accel_travel, 3000.0);
    }

    #[test]
    fn retract_length_from_the_header() {
        assert!((retract_length(&Header::default()) - 0.8).abs() < 1e-6);
        let h = header(&[("retraction_length", "1.2,1.2")]);
        assert!((retract_length(&h) - 1.2).abs() < 1e-6);
    }

    #[test]
    fn states_are_interned() {
        let mut lg = MotionLog::new([0.0; 3], initial_state(&Header::default()));
        let a = lg.push([1.0, 0.0, 0.0], 0.5, 60.0, 0);
        let b = lg.push([2.0, 0.0, 0.0], 0.5, 60.0, 0);
        assert_eq!((a, b), (0, 1));
        lg.set(|s| s.fan = 1.0);
        let c = lg.push([3.0, 0.0, 0.0], 0.5, 60.0, 0);
        assert_eq!(c, 2);
        assert_eq!(lg.into_motion(vec![]).states.len(), 2);
    }
}
