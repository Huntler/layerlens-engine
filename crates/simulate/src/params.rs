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
        path: "printer.head_mass_g",
        label: "Head mass",
        unit: "g",
        min: 50.0,
        max: 5000.0,
        default: 400.0,
        help: "What the print head weighs with all that moves along with it; the friction of the guides slows a light one more.",
    },
    Parameter {
        path: "printer.guide_friction_n",
        label: "Friction of the guides",
        unit: "N",
        min: 0.0,
        max: 10.0,
        default: 0.5,
        help: "The nozzle trails behind by it, and stays behind where an axis stops. Clean, oiled rails have some 0.5 N, dry ones \
               several.",
    },
    Parameter {
        path: "printer.pressure_advance_error_s",
        label: "Pressure advance error",
        unit: "s",
        min: 0.0,
        max: 0.1,
        default: 0.003,
        help: "How far the firmware's pressure advance is off; too little bulges the corners, too much thins them.",
    },
    Parameter {
        path: "printer.advance_curve",
        label: "Pressure advance curve",
        unit: "×",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        help: "How well pressure advance follows the melt from slow to fast; null takes the printer's. 0 is one number for all \
               speeds (Klipper, Marlin): corners bulge a little even when tuned. 1 follows the whole curve (Bambu Lab).",
    },
    Parameter {
        path: "printer.bowden_mm",
        label: "Bowden tube",
        unit: "mm",
        min: 0.0,
        max: 1500.0,
        default: 0.0,
        help: "Length of the tube between the drive gear and the hot end; 0 for a direct drive. A long one lags and strings.",
    },
    Parameter {
        path: "printer.backlash_mm",
        label: "Belt play",
        unit: "mm",
        min: 0.0,
        max: 0.2,
        default: 0.008,
        help: "Lost way when an axis turns round; it flattens circles and shifts the ends of lines.",
    },
    Parameter {
        path: "printer.z_stiffness_n_mm",
        label: "Z stiffness",
        unit: "N/mm",
        min: 10.0,
        max: 5000.0,
        default: 200.0,
        help: "Force that lifts the nozzle by a millimetre against the bed; a soft printer rides up where too much plastic comes out.",
    },
    Parameter {
        path: "printer.feeds",
        label: "Filament fed",
        unit: "",
        min: 0.7,
        max: 1.3,
        default: 1.0,
        help: "Share of the filament the G-code asks for that really arrives. A printer that needs a flow ratio of 1.1 in the slicer brings about 0.9.",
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
        path: "printer.gear_ripple",
        label: "Gear teeth",
        unit: "",
        min: 0.0,
        max: 0.05,
        default: 0.003,
        help: "How much the teeth of the drive gear ripple the flow; a worn or dirty gear makes a fine pattern on walls.",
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
        path: "printer.filament_wetness",
        label: "Wet filament",
        unit: "",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        help: "Water in the filament boils in the nozzle: bubbles, rough lines and many strings; 0 dry, 1 after weeks in the open.",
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
        path: "printer.bed_unevenness_mm",
        label: "Bed unevenness",
        unit: "mm",
        min: 0.0,
        max: 0.3,
        default: 0.02,
        help: "How far the hot bed bends up and down where the bed levelling misses it; it shows in the first layer.",
    },
    Parameter {
        path: "printer.first_layer_offset_mm",
        label: "First layer offset",
        unit: "mm",
        min: -0.15,
        max: 0.2,
        default: -0.01,
        help: "How far above the planned height the nozzle starts; below 0 it squeezes the first layer, above 0 it leaves gaps.",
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
        path: "walls.softness",
        label: "Wall softness",
        unit: "",
        min: 0.0,
        max: 5.0,
        default: 1.0,
        help: "Factor on how far a thin, warm wall gives way under the nozzle; 0 is stiff, 1 follows from its thickness and temperature.",
    },
    Parameter {
        path: "walls.nozzle_push_n_mm",
        label: "Nozzle push",
        unit: "N/mm",
        min: 0.5,
        max: 50.0,
        default: 15.0,
        help: "Force of the nozzle on set plastic that stands in its way, per mm of its height; warmer plastic pushes less; more bends soft walls further, so lumps grow sooner.",
    },
    Parameter {
        path: "walls.tears_at",
        label: "Lump tears off at",
        unit: "",
        min: 0.05,
        max: 1.0,
        default: 0.25,
        help: "How far plastic may stand up before the nozzle tears it off into a lump, as a share of the layer height; low gives many small lumps, high few large ones.",
    },
    Parameter {
        path: "walls.end_bulge",
        label: "Bulge at line ends",
        unit: "",
        min: 0.0,
        max: 1.0,
        default: 0.5,
        help: "Share of the surplus plastic that runs out past the end of a line or a sharp turn instead of to its sides.",
    },
    Parameter {
        path: "walls.melt_shrink",
        label: "Shrinking melt",
        unit: "",
        min: 0.0,
        max: 0.2,
        default: 0.08,
        help: "Volume a line loses while it draws on the lines beside it, as a fraction; null takes it from the plastic and how each line cools. \
               More draws wall lines further in where the lines beside them are still hot.",
    },
    Parameter {
        path: "walls.pull_share",
        label: "Sideways share",
        unit: "",
        min: 0.0,
        max: 1.0,
        default: 0.5,
        help: "Share of the shrinking that draws the next wall line sideways instead of lowering the top; a soft layer below lets it move further.",
    },
    Parameter {
        path: "walls.heat_cell_mm",
        label: "Heat cell size",
        unit: "mm",
        min: 0.4,
        max: 2.0,
        default: 0.6,
        help: "Size of the cells in which heat is followed; small ones show thin walls better but take longer. Large prints get larger cells by themselves.",
    },
    Parameter {
        path: "air.part_fan_m_s",
        label: "Part fan air",
        unit: "m/s",
        min: 0.0,
        max: 20.0,
        default: 3.0,
        help: "Speed of the air at the nozzle with the part fan at full speed; it cools a filament that hangs free, and blows it aside.",
    },
    Parameter {
        path: "air.side_fan_m_s",
        label: "Side fan air",
        unit: "m/s",
        min: 0.0,
        max: 10.0,
        default: 1.5,
        help: "Speed of the air over the plate with the auxiliary fan at full speed; it only matters in prints that switch this fan on.",
    },
    Parameter {
        path: "air.chamber_fan_m_s",
        label: "Chamber fan air",
        unit: "m/s",
        min: 0.0,
        max: 3.0,
        default: 0.2,
        help: "How much the fan of the chamber stirs the air at full speed.",
    },
    Parameter {
        path: "air.holds_from",
        label: "Line held from",
        unit: "",
        min: 0.1,
        max: 0.9,
        default: 0.3,
        help: "Share of a line's width that must lie on plastic for the nozzle to press it on; high makes steep overhangs come loose.",
    },
    Parameter {
        path: "air.link_mm",
        label: "Filament piece",
        unit: "mm",
        min: 0.2,
        max: 2.0,
        default: 0.5,
        help: "Length of the pieces in which a filament in the air is followed; short ones bend finer but take longer.",
    },
    Parameter {
        path: "fluid.face",
        label: "Nozzle face",
        unit: "×",
        min: 1.2,
        max: 6.0,
        default: 2.5,
        help: "Diameter of the flat face around the hole of the nozzle, in hole diameters; a wide face presses lines flat further to the side.",
    },
    Parameter {
        path: "fluid.melt_zone_mm",
        label: "Melt zone",
        unit: "mm",
        min: 5.0,
        max: 80.0,
        default: 25.0,
        help: "Length of the hot end in which the filament melts; null takes it from the volume in the file. A short one lets fast melt out cold.",
    },
    Parameter {
        path: "fluid.cells",
        label: "Flow cells",
        unit: "",
        min: 4.0,
        max: 24.0,
        default: 4.0,
        help: "Cells across the hole of the nozzle in which the flow of the melt is solved; with 8 it is a little more exact and takes about six times the work.",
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
        path: "effects.curling",
        label: "Curling",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Edges of steep overhangs that bend up as they cool, so that the nozzle hits them; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.soft_walls",
        label: "Soft walls",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Thin walls that are still warm give way under the nozzle, so that lumps grow at their ends; 0 off, 1 true, 3 exaggerated.",
    },
    Parameter {
        path: "effects.wall_pull",
        label: "Wall pull",
        unit: "",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        help: "Hot lines shrink as they set and draw the wall line beside them in, which leaves bands where holes begin and end; 0 off, 1 true, 3 exaggerated.",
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
        options: &["fluid", "process", "fast"],
        help: "Fluid follows the printer move by move and solves how the melt flows in the nozzle and below it. Process does the same with lines and rules instead of a fluid, which is much faster. Fast adds the effects to the finished print.",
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
        default: 2.14,
        help: "Energy needed to warm a gram of the melt; more keeps the heat in the layer longer.",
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
        help: "Factor on the stress that shrinking leaves; how much a material shrinks follows from its expansion and setting temperature.",
    },
];

/// The paths of the JSON objects that hold other parameters: the top level, the printer, its axes, its input shaper,
/// the walls, the effects and the materials. Anything else is a number or a switch.
pub(crate) const OBJECTS: &[&str] =
    &["", "printer", "printer.x", "printer.y", "printer.input_shaper", "walls", "air", "fluid", "effects", "materials"];

/// Whether the field must hold a whole number.
pub(crate) fn is_integer(p: &Parameter) -> bool {
    ["version", "seed", "fluid.cells"].contains(&p.path)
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
