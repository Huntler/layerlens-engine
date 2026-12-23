//! Every number and every switch of [`SimConfig`](crate::SimConfig) in one table: where it lives, what it means,
//! what range it may take and what its default is. The tables drive the JSON reader (type checks, clamping, unknown
//! keys), [`SimConfig::sanitized`](crate::SimConfig::sanitized) and the settings UI of the application.

/// One number of the config.
#[derive(Clone, Copy, Debug)]
pub struct Parameter {
    /// Where the number lives, dotted: `"printer.x.frequency_hz"`.
    pub path: &'static str,
    /// Name for a settings window.
    pub label: &'static str,
    /// Unit, or `""` for a plain factor.
    pub unit: &'static str,
    /// Smallest sensible value; smaller is clamped to this.
    pub min: f32,
    /// Largest sensible value; larger is clamped to this.
    pub max: f32,
    /// The default, and the value a missing or broken JSON field falls back to.
    pub default: f32,
    /// One sentence of plain English.
    pub help: &'static str,
}

/// One switch or enum of the config, as a set of named choices.
#[derive(Clone, Copy, Debug)]
pub struct Choice {
    /// Where the switch lives, dotted: `"printer.kinematics"`.
    pub path: &'static str,
    /// Name for a settings window.
    pub label: &'static str,
    /// The values it accepts, in the spelling the JSON uses (plus `"off"`/`"on"` for a boolean).
    pub options: &'static [&'static str],
    /// One sentence of plain English.
    pub help: &'static str,
}

/// Every number of the config, in JSON order.
pub const PARAMETERS: &[Parameter] = &[
    Parameter {
        path: "version",
        label: "Config format version",
        unit: "",
        min: 1.0,
        max: 1.0,
        default: 1.0,
        help: "The version of the config format; this build writes 1.",
    },
    Parameter {
        path: "seed",
        label: "Random seed",
        unit: "",
        min: 0.0,
        max: 4_294_967_295.0,
        default: 1.0,
        help: "Every random detail is a hash of this seed, so the same print and seed always look the same.",
    },
    Parameter {
        path: "printer.x.frequency_hz",
        label: "X resonance",
        unit: "Hz",
        min: 10.0,
        max: 200.0,
        default: 45.0,
        help: "How fast the X axis rocks after a change of direction; low gives ringing on the walls.",
    },
    Parameter {
        path: "printer.x.damping",
        label: "X damping",
        unit: "",
        min: 0.01,
        max: 0.7,
        default: 0.1,
        help: "How fast the X ringing dies out; a low value rings for many waves, a high one hardly rings.",
    },
    Parameter {
        path: "printer.y.frequency_hz",
        label: "Y resonance",
        unit: "Hz",
        min: 10.0,
        max: 200.0,
        default: 38.0,
        help: "How fast the Y axis rocks after a change of direction.",
    },
    Parameter {
        path: "printer.y.damping",
        label: "Y damping",
        unit: "",
        min: 0.01,
        max: 0.7,
        default: 0.1,
        help: "How fast the Y ringing dies out.",
    },
    Parameter {
        path: "printer.input_shaper.mistuning",
        label: "Input shaper mistuning",
        unit: "",
        min: -0.5,
        max: 0.5,
        default: 0.05,
        help: "How far the real resonance sits from the one the shaper was tuned for; a mismatch leaves some ringing.",
    },
    Parameter {
        path: "printer.bed_mass_g",
        label: "Bed mass",
        unit: "g",
        min: 50.0,
        max: 10_000.0,
        default: 900.0,
        help: "What a moving bed weighs; the lighter it is, the more a heavy print lowers the frequency of the Y axis.",
    },
    Parameter {
        path: "printer.pressure_advance_error_s",
        label: "Pressure advance error",
        unit: "s",
        min: 0.0,
        max: 0.1,
        default: 0.001,
        help: "How far the firmware's pressure advance is off; too little bulges the corners, too much thins them.",
    },
    Parameter {
        path: "printer.feeder_eccentricity",
        label: "Feeder eccentricity",
        unit: "",
        min: 0.0,
        max: 0.05,
        default: 0.004,
        help: "Wobble of the drive gear around the motor shaft, as a fraction of the flow, which ripples the extrusion.",
    },
    Parameter {
        path: "printer.feeder_circumference_mm",
        label: "Feeder circumference",
        unit: "mm",
        min: 1.0,
        max: 200.0,
        default: 23.0,
        help: "Circumference of the drive gear, which sets how often the extrusion ripples.",
    },
    Parameter {
        path: "printer.filament_drift",
        label: "Filament diameter drift",
        unit: "",
        min: 0.0,
        max: 0.05,
        default: 0.006,
        help: "How much the filament diameter varies along its length, which flows more or less plastic.",
    },
    Parameter {
        path: "printer.z_wobble_mm",
        label: "Z wobble",
        unit: "mm",
        min: 0.0,
        max: 0.2,
        default: 0.01,
        help: "Slow wandering of the nozzle height, which shows up as banding on tall walls.",
    },
    Parameter {
        path: "printer.z_pitch_mm",
        label: "Z lead screw pitch",
        unit: "mm",
        min: 0.5,
        max: 20.0,
        default: 8.0,
        help: "Distance the bed travels per turn of the lead screw; a short pitch wobbles faster.",
    },
    Parameter {
        path: "printer.z_repeatability_mm",
        label: "Z repeatability",
        unit: "mm",
        min: 0.0,
        max: 0.2,
        default: 0.005,
        help: "How far the nozzle height is off from one layer to the next.",
    },
    Parameter {
        path: "printer.ambient_c",
        label: "Room temperature",
        unit: "°C",
        min: -20.0,
        max: 60.0,
        default: 25.0,
        help: "Air temperature around the print; cold air sets plastic sooner, makes it curl and cools the melt at speed.",
    },
    Parameter {
        path: "printer.chamber_c",
        label: "Chamber temperature",
        unit: "°C",
        min: -20.0,
        max: 120.0,
        default: 25.0,
        help: "Air temperature inside an enclosure; null takes the file's, or the room temperature. Warm air \
               stops curling but lets overhangs sag; near the softening temperature the filament jams.",
    },
    Parameter {
        path: "printer.nozzle_c",
        label: "Nozzle temperature",
        unit: "°C",
        min: 150.0,
        max: 400.0,
        default: 215.0,
        help: "Nozzle temperature to use instead of the one in the G-code, for every tool; null takes the file's. Hotter \
               runs easier: more strings and deeper sagging. Colder under-extrudes at speed.",
    },
    Parameter {
        path: "printer.bed_adhesion",
        label: "Bed adhesion",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "How hard the first layer grips; 0 lifts the corners, 3 squeezes the bottom outwards.",
    },
    Parameter {
        path: "printer.acceleration",
        label: "Acceleration override",
        unit: "mm/s²",
        min: 100.0,
        max: 50_000.0,
        default: 5_000.0,
        help: "Acceleration to use instead of the one in the G-code; null takes the file's value, or this one when \
               the file has none.",
    },
    Parameter {
        path: "printer.corner_velocity",
        label: "Corner velocity override",
        unit: "mm/s",
        min: 1.0,
        max: 500.0,
        default: 10.0,
        help: "Speed the printer keeps through a corner instead of the file's; null takes the file's value.",
    },
    Parameter {
        path: "effects.ghosting",
        label: "Ghosting",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "The ringing of the last moves left in the wall's texture; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.flow",
        label: "Flow errors",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Under- and over-extrusion from pressure lag and feeder wobble; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.layer_lines",
        label: "Layer lines",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "The steps where each layer overhangs the one below; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.top_surface",
        label: "Top surface",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Gaps and ripples on the solid top layers; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.seams",
        label: "Seams",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "The scar where each perimeter loop starts and ends; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.sagging",
        label: "Sagging",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Fresh plastic drooping on overhangs and bridges; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.collapse",
        label: "Print failure",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Plastic that nothing holds droops until it is cold, or falls; 0 off, 1 true, 3 fails much sooner.",
    },
    Parameter {
        path: "effects.stringing",
        label: "Stringing",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Thin threads left across travels; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.warping",
        label: "Warping",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "The whole print curling off the bed as it cools; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.gloss",
        label: "Gloss",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Shine and its variation over the surface; 0 off (flat), 1 true, 3 exaggerated.",
    },
];

/// Every switch and enum of the config.
pub const CHOICES: &[Choice] = &[
    Choice {
        path: "method",
        label: "Method",
        options: &["process", "fast"],
        help: "Process follows the printer move by move, and each line reacts to what was really printed before it. Fast adds the effects to the finished print.",
    },
    Choice {
        path: "enabled",
        label: "Simulation",
        options: &["off", "on"],
        help: "Whether the simulation runs at all; off gives the plain beads of the toolpath.",
    },
    Choice {
        path: "printer.kinematics",
        label: "Kinematics",
        options: &["bedslinger", "corexy", "cartesian"],
        help: "How the toolhead moves, which decides how it rings; null guesses it from the file's printer model.",
    },
    Choice {
        path: "printer.input_shaper.type",
        label: "Input shaper",
        options: &["none", "zv", "mzv"],
        help: "Which vibration filter the firmware runs; MZV tolerates a mistuned resonance best.",
    },
];

/// Every field of a [`MaterialOverride`](crate::MaterialOverride). The path of one in a config is
/// `materials.<name>.<field>`; the default is the PLA value, the neutral case.
pub const MATERIAL_FIELDS: &[Parameter] = &[
    Parameter {
        path: "density_g_cm3",
        label: "Density",
        unit: "g/cm³",
        min: 0.5,
        max: 3.0,
        default: 1.24,
        help: "Mass per volume; it decides how much a shrinking bead pulls.",
    },
    Parameter {
        path: "heat_capacity_j_gk",
        label: "Heat capacity",
        unit: "J/(g·K)",
        min: 0.5,
        max: 4.0,
        default: 1.8,
        help: "Energy needed to warm a gram; more keeps the heat in the layer longer.",
    },
    Parameter {
        path: "expansion_per_k",
        label: "Thermal expansion",
        unit: "1/K",
        min: 0.000_001,
        max: 0.000_5,
        default: 0.000_068,
        help: "How much the plastic grows per kelvin, the reason prints shrink and curl.",
    },
    Parameter {
        path: "set_temp_c",
        label: "Softening temperature",
        unit: "°C",
        min: 20.0,
        max: 200.0,
        default: 60.0,
        help: "Temperature above which the plastic is soft enough to move under its own weight.",
    },
    Parameter {
        path: "nozzle_c",
        label: "Nozzle temperature",
        unit: "°C",
        min: 150.0,
        max: 400.0,
        default: 215.0,
        help: "The temperature the filament is usually printed at.",
    },
    Parameter {
        path: "pressure_lag",
        label: "Pressure lag",
        unit: "",
        min: 0.0,
        max: 5.0,
        default: 1.0,
        help: "Multiplier on the pressure advance error; PETG and TPU push later than PLA.",
    },
    Parameter {
        path: "oozing",
        label: "Oozing",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "How much plastic leaks out of an open nozzle, which leaves strings and blobs.",
    },
    Parameter {
        path: "gloss",
        label: "Gloss",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Surface shine; PETG is glossy and matte PLA is not.",
    },
    Parameter {
        path: "stiffness_gpa",
        label: "Stiffness",
        unit: "GPa",
        min: 0.01,
        max: 10.0,
        default: 3.5,
        help: "How little the fresh bead sags before it has set.",
    },
    Parameter {
        path: "warp_tendency",
        label: "Warp tendency",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "How strongly the part curls off the bed as it cools; ABS and ASA are worst, TPU hardly moves.",
    },
];

/// The paths of the JSON objects that hold other parameters: the top level, the printer, its axes, its input shaper,
/// the effects and the materials. Anything else is a number or a switch.
pub(crate) const OBJECTS: &[&str] = &["", "printer", "printer.x", "printer.y", "printer.input_shaper", "effects", "materials"];

/// Whether the field must hold a whole number.
pub(crate) fn is_integer(p: &Parameter) -> bool {
    p.path == "version" || p.path == "seed"
}

/// The path of the object that holds `path`, `""` at the top level.
pub(crate) fn parent_of(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |head| head.0)
}

/// The last part of a dotted path.
pub(crate) fn field_of(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |tail| tail.1)
}

/// The parameter at `path`, if there is one.
pub(crate) fn find_number(path: &str) -> Option<&'static Parameter> {
    PARAMETERS.iter().find(|p| p.path == path)
}

/// The parameter for one field of a material override, if there is one.
pub(crate) fn find_material_field(field: &str) -> Option<&'static Parameter> {
    MATERIAL_FIELDS.iter().find(|p| p.path == field)
}

/// The choice at `path`, if there is one.
pub(crate) fn find_choice(path: &str) -> Option<&'static Choice> {
    CHOICES.iter().find(|c| c.path == path)
}

/// Whether `path` is the name of an object that holds more settings.
pub(crate) fn is_object(path: &str) -> bool {
    OBJECTS.contains(&path)
}
