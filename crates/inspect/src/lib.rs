//! # layerlens-inspect
//!
//! Looks a simulated print over, the way one does with a calliper and a lamp:
//!
//! - [`find`] compares the beads the simulation laid with the ones the slicer planned and gathers what is wrong into
//!   [`Finding`]s: fallen plastic, weak layers, a part that comes loose, sagging, lifted corners, strings, gaps, blobs, seams, walls out of place, rough tops.
//! - [`measure`] takes printed parts that are put together and measures the gap between every two of them, as planned and
//!   as printed: [`Joint`].
//! - [`look`] gives every finding a direction it can be seen from.
//! - [`probe`] measures the one line at a spot.
//! - [`walls`] says how even the outer walls are.
//!
//! It only sees what the simulation knows. Without a simulation the print is the plan, and only the fit has a meaning.
//! Pure CPU, and the same input always gives the same result.
#![deny(missing_docs)]

mod defects;
mod fit;
mod look;
mod probe;
mod walls;

pub use defects::{Found, find};
pub use fit::{DEEPEST, Fit, FitPart, Joint, Patch, Tolerances, Verdict, measure};
pub use look::{Looks, look, look_again, look_all, sees};
pub use probe::{Planned, Probe, probe};
pub use walls::{Walls, walls};

use layerlens_beads::Placement;
use layerlens_toolpath::Bounds;

/// How bad something is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Severity {
    /// Visible when one looks for it.
    Minor = 1,
    /// Clearly visible, or it needs rework.
    Moderate = 2,
    /// The print or the joint fails.
    Severe = 3,
}

impl Severity {
    /// All, the worst first.
    pub const ALL: [Severity; 3] = [Severity::Severe, Severity::Moderate, Severity::Minor];

    /// Upper-case display label.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Minor => "MINOR",
            Severity::Moderate => "MODERATE",
            Severity::Severe => "SEVERE",
        }
    }

    /// One step better.
    pub(crate) fn less(self) -> Severity {
        if self == Severity::Severe { Severity::Moderate } else { Severity::Minor }
    }

    /// The severity of `value` with the limits of minor, moderate and severe.
    pub(crate) fn of(value: f32, limits: [f32; 3]) -> Option<Severity> {
        Severity::ALL.into_iter().find(|s| value >= limits[*s as usize - 1])
    }
}

/// What is wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Plastic that nothing held came down.
    Fallen,
    /// The part bends up from the bed.
    Lifted,
    /// The nozzle knocked a part over.
    Knocked,
    /// The printer lost steps: everything after it is out of line.
    Slipped,
    /// Shrinking pulls layers apart.
    Cracked,
    /// Layers that hardly weld to each other.
    Weak,
    /// Lines hang below where they belong.
    Sag,
    /// A wall is beside its place: ringing, a rounded corner, shrinkage.
    Shift,
    /// The face of a wall jumps from one layer to the next.
    Step,
    /// Too little plastic.
    Thin,
    /// Too much plastic.
    Blob,
    /// Too much or too little plastic where a loop starts.
    Seam,
    /// A top surface that is not level.
    Rough,
    /// The nozzle ran into plastic that stood up.
    Bumped,
    /// The supports are welded to the part.
    Fused,
    /// The whole part is smaller than planned.
    Shrunk,
    /// Threads across travels.
    Strings,
}

impl Kind {
    /// All kinds, the ones that ruin a print first.
    pub const ALL: [Kind; 17] = [
        Kind::Fallen,
        Kind::Lifted,
        Kind::Knocked,
        Kind::Slipped,
        Kind::Cracked,
        Kind::Weak,
        Kind::Sag,
        Kind::Shift,
        Kind::Step,
        Kind::Thin,
        Kind::Blob,
        Kind::Seam,
        Kind::Rough,
        Kind::Bumped,
        Kind::Fused,
        Kind::Shrunk,
        Kind::Strings,
    ];

    /// It says something about the inside or the whole of the print, so that nothing depends on whether it can be seen.
    pub(crate) fn within(self) -> bool {
        matches!(self, Kind::Knocked | Kind::Slipped | Kind::Cracked | Kind::Weak | Kind::Bumped | Kind::Fused | Kind::Shrunk)
    }

    /// Upper-case display label.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Fallen => "FALLEN PLASTIC",
            Kind::Lifted => "LIFTED OFF",
            Kind::Sag => "SAGGING",
            Kind::Shift => "WALL OUT OF PLACE",
            Kind::Step => "STEP IN WALL",
            Kind::Thin => "TOO LITTLE PLASTIC",
            Kind::Blob => "TOO MUCH PLASTIC",
            Kind::Seam => "SEAM SCAR",
            Kind::Rough => "ROUGH TOP",
            Kind::Knocked => "KNOCKED OVER",
            Kind::Slipped => "LAYER SHIFT",
            Kind::Cracked => "LAYERS SPLIT",
            Kind::Weak => "WEAK LAYERS",
            Kind::Bumped => "NOZZLE HITS PART",
            Kind::Fused => "SUPPORT STICKS",
            Kind::Shrunk => "SMALLER",
            Kind::Strings => "STRINGS",
        }
    }

    /// Why it happens and what helps, in a sentence each.
    pub fn advice(self) -> [&'static str; 2] {
        match self {
            Kind::Fallen => ["Nothing below or beside these lines held them.", "Add supports here, or turn the part."],
            Kind::Lifted => {
                ["The upper layers shrink and pull the edge up.", "Use a brim, a warmer bed or chamber, or round the corners of the footprint."]
            }
            Kind::Sag => {
                ["The lines hang free, or by an edge only, until they set.", "Add supports, turn the part, or cool more and print this slower."]
            }
            Kind::Shift => ["Vibration after a corner, or shrinkage, moved the line.", "Lower the acceleration, or calibrate the input shaper."],
            Kind::Step => [
                "A hole, a floor or a thin part begins or ends here, so the wall shrinks or gives way differently.",
                "Print the outer wall slower and all layers about equally long.",
            ],
            Kind::Thin => ["The pressure in the nozzle lagged behind, or the line lies on air.", "Calibrate pressure advance and flow."],
            Kind::Blob => ["More plastic came out than there was room for.", "Calibrate pressure advance and flow."],
            Kind::Seam => ["Every loop starts and ends here.", "Move the seam to a corner or the back, or tune retraction and pressure advance."],
            Kind::Rough => ["Too much plastic had to go up between its neighbours.", "Lower the flow of the top surface, or iron it."],
            Kind::Knocked => {
                ["The part is tall and stands on little, and the nozzle pushed it over.", "Add a brim or supports, or lay the part down."]
            }
            Kind::Slipped => [
                "The nozzle hit plastic so hard that the motor lost steps.",
                "Add supports below steep edges, cool more, or lift the nozzle on travels.",
            ],
            Kind::Cracked => ["Shrinking pulls harder than the layers hold on to each other.", "Print hotter, cool less, or warm the chamber."],
            Kind::Weak => ["The layer below was too cold to weld.", "Print hotter, cool less, or print so that layers take less time."],
            Kind::Bumped => ["An edge below curled up or stood too high.", "Cool steep overhangs more, print them slower, or add supports."],
            Kind::Fused => [
                "The support lies so close and so warm that it welds to the part.",
                "Raise the Z distance of the supports by a little, or use another material for their top.",
            ],
            Kind::Shrunk => ["The plastic shrinks as it cools.", "Set the shrinkage compensation of the slicer to this value."],
            Kind::Strings => ["The nozzle oozed while it crossed a gap.", "Dry the filament, print cooler, or retract more."],
        }
    }

    /// The value as text: what it means depends on the kind.
    pub fn describe(self, value: f32) -> String {
        match self {
            Kind::Fallen => format!("{value:.1} mm down"),
            Kind::Lifted => format!("{value:.2} mm up"),
            Kind::Sag => format!("{value:.2} mm low"),
            Kind::Shift => format!("{value:.2} mm aside"),
            Kind::Step => format!("{value:.3} mm from layer to layer"),
            Kind::Thin => format!("{:.0} % missing", value * 100.0),
            Kind::Blob => format!("{:.0} % too much", value * 100.0),
            Kind::Seam => format!("{:.0} % off", value * 100.0),
            Kind::Rough => format!("{value:.2} mm high"),
            Kind::Knocked => format!("at {value:.0} mm height"),
            Kind::Slipped => format!("{value:.1} mm off"),
            Kind::Cracked => format!("{:.0} % of the strength", value * 100.0),
            Kind::Weak => format!("{:.0} % of the strength missing", value * 100.0),
            Kind::Bumped => format!("{value:.2} mm too high"),
            Kind::Fused => format!("holds by {:.0} % of solid plastic", value * 100.0),
            Kind::Shrunk => format!("{:.2} % smaller", value * 100.0),
            Kind::Strings => format!("{value:.0} mm of thread"),
        }
    }
}

/// One thing that is wrong, in one place.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// What.
    pub kind: Kind,
    /// How bad.
    pub severity: Severity,
    /// Its worst value; [`Kind::describe`] says what that means.
    pub value: f32,
    /// Where it is worst, mm; [`look`] prefers a spot that can be seen.
    pub at: [f32; 3],
    /// Other bad spots of it, the worst first.
    pub spots: Vec<[f32; 3]>,
    /// Everything that belongs to it.
    pub bounds: Bounds,
    /// First and last layer.
    pub layers: [u32; 2],
    /// Length of the lines concerned, mm.
    pub length: f32,
    /// The axis one best looks along to see it.
    pub facing: [f32; 3],
    /// Towards the eye, from [`look`].
    pub view: [f32; 3],
    /// It lies inside: from no direction can it be seen without a cut. [`look`] then takes it for less bad.
    pub hidden: bool,
    /// The part it is on, in an assembly.
    pub part: Option<u32>,
}

impl Finding {
    /// The same on a part that is placed somewhere.
    pub fn placed(mut self, part: u32, placement: &Placement) -> Finding {
        self.at = placement.apply(self.at);
        self.spots.iter_mut().for_each(|p| *p = placement.apply(*p));
        self.bounds = placement.bounds(&self.bounds);
        self.facing = placement.turn(self.facing);
        self.view = placement.turn(self.view);
        self.part = Some(part);
        self
    }
}

/// What an inspection found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The worst first.
    pub findings: Vec<Finding>,
    /// Every two parts that meet, in the order of the parts.
    pub joints: Vec<Joint>,
}

impl Report {
    /// How many findings are this bad.
    pub fn count(&self, severity: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == severity).count()
    }

    /// Sorts the findings, the worst first.
    pub fn sort(&mut self) {
        self.findings.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.kind.cmp(&b.kind)).then(b.length.total_cmp(&a.length)));
    }
}

pub(crate) mod v3 {
    pub fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }
    pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    /// `a + b · s`.
    pub fn along(a: [f32; 3], b: [f32; 3], s: f32) -> [f32; 3] {
        [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
    }
    pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    pub fn unit(a: [f32; 3]) -> [f32; 3] {
        let l = dot(a, a).sqrt().max(1e-12);
        a.map(|v| v / l)
    }
}
