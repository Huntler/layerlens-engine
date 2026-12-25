//! The motion log: every move of the print in print order with the speed and acceleration limits, the fan and
//! the temperatures in effect. Optional: only present when the parser was asked for it
//! ([`crate::Toolpaths::motion`]). The log holds travels, retractions and waits too, not only extrusions, and
//! keeps the machine axes: rotating the print does not touch it.

/// One move in print order. The start of the move is the previous move's [`Move::to`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    /// Target position (x, y, z) in mm, machine axes.
    pub to: [f32; 3],
    /// Filament fed during the move, in mm, signed (negative = retracted).
    pub e: f32,
    /// Requested speed in mm/s; for a wait ([`move_flags::WAIT`]): its duration in seconds.
    pub feed: f32,
    /// Index into [`Motion::states`]: the machine state in effect during this move.
    pub state: u32,
    /// Bit flags from [`move_flags`].
    pub flags: u8,
}

/// Bit values of [`Move::flags`]. Several bits may be set at once.
pub mod move_flags {
    /// The machine stands still for `feed` seconds (G4).
    pub const WAIT: u8 = 1;
    /// The move lies between wipe markers (a wipe or purging move).
    pub const WIPE: u8 = 2;
    /// The position was redefined or homed (G92, G28), not travelled to.
    pub const JUMP: u8 = 4;
    /// Inner piece of a tessellated arc (every piece but the last).
    pub const ARC: u8 = 8;
    /// The machine stops before this move (M400, G28): nothing overlaps it.
    pub const SYNC: u8 = 16;
}

/// How to read [`MachineState::junction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JunctionKind {
    /// Not known.
    #[default]
    Unknown,
    /// A Marlin-style jerk limit (mm/s).
    Jerk,
    /// A Klipper square corner velocity (mm/s).
    SquareCorner,
    /// A Marlin junction deviation (mm).
    Deviation,
}

/// Machine state that rarely changes. States are interned: only changes become new entries in
/// [`Motion::states`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MachineState {
    /// Acceleration for printing, mm/s² (M204 P/S); <= 0 when unknown.
    pub accel_print: f32,
    /// Acceleration for travels, mm/s² (M204 T/S); <= 0 when unknown.
    pub accel_travel: f32,
    /// Acceleration for retractions, mm/s² (M204 R); <= 0 when unknown.
    pub accel_retract: f32,
    /// Jerk limits x y z e in mm/s (M205); 0 = unknown.
    pub jerk: [f32; 4],
    /// Klipper square corner velocity or Marlin junction deviation, see [`JunctionKind`]; 0 = unknown.
    pub junction: f32,
    /// How to read [`MachineState::junction`].
    pub junction_kind: JunctionKind,
    /// Maximum accelerations x y z e in mm/s² (M201); 0 = unknown.
    pub max_accel: [f32; 4],
    /// Maximum speeds x y z e in mm/s (M203); 0 = unknown.
    pub max_speed: [f32; 4],
    /// Part cooling fan, 0…1 (M106/M107).
    pub fan: f32,
    /// The big fan at the side of the print, 0…1 (M106 P2 on Bambu printers).
    pub aux_fan: f32,
    /// The fan that takes air out of the chamber, 0…1 (M106 P3 on Bambu printers).
    pub chamber_fan: f32,
    /// Pressure advance the file sets, s (M900 K, Klipper's SET_PRESSURE_ADVANCE); `None` leaves it to the printer.
    pub advance_s: Option<f32>,
    /// Set nozzle temperature in °C (M104/M109); 0 = unknown or off.
    pub nozzle_c: f32,
    /// Set bed temperature in °C (M140/M190); 0 = unknown or off.
    pub bed_c: f32,
    /// Set chamber temperature in °C (M141/M191); 0 = unknown or off.
    pub chamber_c: f32,
    /// Current tool (filament slot).
    pub tool: u8,
    /// Current feature as [`crate::Feature`] cast to `u8` (meaningful for extruding moves only).
    pub feature: u8,
}

/// The whole motion log of a print.
#[derive(Clone, Debug, Default)]
pub struct Motion {
    /// All moves in print order, from the first line on (start G-code included).
    pub moves: Vec<Move>,
    /// Interned machine states; [`Move::state`] indexes into this.
    pub states: Vec<MachineState>,
    /// `[layer][segment]` → index into [`Motion::moves`], so every deposited segment finds its move.
    pub segment_moves: Vec<Vec<u32>>,
    /// Position before the first move, in machine axes: the start of the first move.
    pub start: [f32; 3],
}
