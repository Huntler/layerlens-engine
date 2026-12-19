//! The plastic: the few numbers that describe how a filament behaves when it is melted, and the partial overrides a
//! config can put on top of them.
//!
//! Every value is either from a typical data sheet or estimated (see the comments). Only the frame of the simulator
//! is here: the physics that reads these numbers comes later.

use serde::{Deserialize, Serialize};

use crate::config::clamp;
use crate::params;

/// How one filament behaves, in the units the stages use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialProps {
    /// Density of the melt, g/cm³.
    pub density_g_cm3: f32,
    /// Specific heat capacity, J/(g·K).
    pub heat_capacity_j_gk: f32,
    /// Linear thermal expansion, 1/K.
    pub expansion_per_k: f32,
    /// Glass transition ("softening") temperature, °C.
    pub set_temp_c: f32,
    /// Usual printing temperature, °C.
    pub nozzle_c: f32,
    /// Factor on [`pressure_advance_error_s`](crate::Printer::pressure_advance_error_s): how much later this
    /// filament pushes than the firmware assumes.
    pub pressure_lag: f32,
    /// Factor on how much plastic leaks from an open nozzle (strings, blobs).
    pub oozing: f32,
    /// Surface gloss factor, 1 = the neutral look.
    pub gloss: f32,
    /// Stiffness, GPa: how little the fresh bead sags under its own weight.
    pub stiffness_gpa: f32,
    /// How strongly the part curls off the bed as it cools, 1 = PLA.
    pub warp_tendency: f32,
}

/// PLA: the reference material and the source of the neutral values.
pub const PLA: MaterialProps = MaterialProps {
    density_g_cm3: 1.24,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.8, // sourced (typical data sheet)
    expansion_per_k: 68e-6,  // sourced (typical data sheet)
    set_temp_c: 60.0,        // sourced (typical data sheet)
    nozzle_c: 215.0,         // sourced (typical data sheet)
    pressure_lag: 1.0,       // estimated (PLA is the neutral case)
    oozing: 1.0,             // estimated (PLA is the neutral case)
    gloss: 1.0,              // estimated (satin PLA)
    stiffness_gpa: 3.5,      // sourced (typical data sheet)
    warp_tendency: 1.0,      // sourced (PLA is the reference)
};

/// PETG: pushes late, oozes, and stays shiny.
pub const PETG: MaterialProps = MaterialProps {
    density_g_cm3: 1.27,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.2, // sourced (typical data sheet)
    expansion_per_k: 60e-6,  // sourced (typical data sheet)
    set_temp_c: 80.0,        // sourced (typical data sheet)
    nozzle_c: 240.0,         // sourced (typical data sheet)
    pressure_lag: 1.3,       // estimated
    oozing: 1.4,             // estimated (PETG strings easily)
    gloss: 1.8,              // estimated (glossy by nature)
    stiffness_gpa: 2.0,      // sourced (typical data sheet)
    warp_tendency: 0.5,      // estimated
};

/// ABS: the classic warmer.
pub const ABS: MaterialProps = MaterialProps {
    density_g_cm3: 1.04,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.4, // sourced (typical data sheet)
    expansion_per_k: 90e-6,  // sourced (typical data sheet)
    set_temp_c: 100.0,       // sourced (typical data sheet)
    nozzle_c: 245.0,         // sourced (typical data sheet)
    pressure_lag: 1.0,       // estimated
    oozing: 1.0,             // estimated
    gloss: 1.1,              // estimated (satin, often vapour-smoothed)
    stiffness_gpa: 2.3,      // sourced (typical data sheet)
    warp_tendency: 2.5,      // estimated (worst of the common filaments)
};

/// ASA: ABS for outdoors, warps about as much.
pub const ASA: MaterialProps = MaterialProps {
    density_g_cm3: 1.07,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.3, // sourced (typical data sheet)
    expansion_per_k: 95e-6,  // sourced (typical data sheet)
    set_temp_c: 100.0,       // sourced (typical data sheet)
    nozzle_c: 250.0,         // sourced (typical data sheet)
    pressure_lag: 1.0,       // estimated
    oozing: 1.0,             // estimated
    gloss: 1.1,              // estimated
    stiffness_gpa: 2.2,      // sourced (typical data sheet)
    warp_tendency: 2.2,      // estimated
};

/// TPU: soft, so it hardly sags, hardly warps, but pushes very late and oozes.
pub const TPU: MaterialProps = MaterialProps {
    density_g_cm3: 1.21,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.7, // sourced (typical data sheet)
    expansion_per_k: 150e-6, // sourced (typical data sheet)
    set_temp_c: 45.0,        // sourced (typical data sheet)
    nozzle_c: 225.0,         // sourced (typical data sheet)
    pressure_lag: 1.8,       // estimated
    oozing: 1.3,             // estimated (flexibles are slow and stringy)
    gloss: 0.8,              // estimated (matte, slightly rough surface)
    stiffness_gpa: 0.05,     // sourced (typical data sheet, Shore 95A)
    warp_tendency: 0.1,      // estimated (soft, it just follows the bed)
};

/// Anything not recognised: a PLA-like middle ground.
pub const GENERIC: MaterialProps = MaterialProps {
    density_g_cm3: 1.15,     // estimated
    heat_capacity_j_gk: 1.5, // estimated
    expansion_per_k: 80e-6,  // estimated
    set_temp_c: 70.0,        // estimated
    nozzle_c: 235.0,         // estimated
    pressure_lag: 1.1,       // estimated
    oozing: 1.1,             // estimated
    gloss: 1.1,              // estimated
    stiffness_gpa: 2.0,      // estimated
    warp_tendency: 1.0,      // estimated
};

/// The built-in materials, in the order they are offered.
pub const BUILTIN: [(&str, MaterialProps); 5] = [("PLA", PLA), ("PETG", PETG), ("ABS", ABS), ("ASA", ASA), ("TPU", TPU)];

/// The properties of a filament by name, matched loosely: "PLA-CF", "PLA Silk", "PET-G" and "ABS-GF" all find their
/// base material. Unknown names give [`GENERIC`].
pub fn for_kind(kind: &str) -> MaterialProps {
    let name = normalise(kind);
    for (key, props) in BUILTIN {
        if name.starts_with(key) {
            return props;
        }
    }
    GENERIC
}

/// The name for matching: upper case, letters and digits only.
pub(crate) fn normalise(kind: &str) -> String {
    kind.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(char::to_uppercase).collect()
}

/// What a config may change about a material: every field optional, so `{"PLA": {"oozing": 1.4}}` only touches the
/// oozing. Names are free; unknown materials just get these numbers on top of [`GENERIC`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialOverride {
    /// See [`MaterialProps::density_g_cm3`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density_g_cm3: Option<f32>,
    /// See [`MaterialProps::heat_capacity_j_gk`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heat_capacity_j_gk: Option<f32>,
    /// See [`MaterialProps::expansion_per_k`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expansion_per_k: Option<f32>,
    /// See [`MaterialProps::set_temp_c`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_temp_c: Option<f32>,
    /// See [`MaterialProps::nozzle_c`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nozzle_c: Option<f32>,
    /// See [`MaterialProps::pressure_lag`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure_lag: Option<f32>,
    /// See [`MaterialProps::oozing`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oozing: Option<f32>,
    /// See [`MaterialProps::gloss`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gloss: Option<f32>,
    /// See [`MaterialProps::stiffness_gpa`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stiffness_gpa: Option<f32>,
    /// See [`MaterialProps::warp_tendency`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warp_tendency: Option<f32>,
}

impl MaterialOverride {
    /// The number at `field`, if this override sets one.
    pub fn get(&self, field: &str) -> Option<f32> {
        match field {
            "density_g_cm3" => self.density_g_cm3,
            "heat_capacity_j_gk" => self.heat_capacity_j_gk,
            "expansion_per_k" => self.expansion_per_k,
            "set_temp_c" => self.set_temp_c,
            "nozzle_c" => self.nozzle_c,
            "pressure_lag" => self.pressure_lag,
            "oozing" => self.oozing,
            "gloss" => self.gloss,
            "stiffness_gpa" => self.stiffness_gpa,
            "warp_tendency" => self.warp_tendency,
            _ => None,
        }
    }

    /// Writes one field of the override, clamped to its range, and says whether the field exists.
    pub fn set(&mut self, field: &str, value: f32) -> bool {
        let Some(p) = params::find_material_field(field) else { return false };
        let v = clamp(value, p);
        let slot = match field {
            "density_g_cm3" => &mut self.density_g_cm3,
            "heat_capacity_j_gk" => &mut self.heat_capacity_j_gk,
            "expansion_per_k" => &mut self.expansion_per_k,
            "set_temp_c" => &mut self.set_temp_c,
            "nozzle_c" => &mut self.nozzle_c,
            "pressure_lag" => &mut self.pressure_lag,
            "oozing" => &mut self.oozing,
            "gloss" => &mut self.gloss,
            "stiffness_gpa" => &mut self.stiffness_gpa,
            "warp_tendency" => &mut self.warp_tendency,
            _ => return false,
        };
        *slot = Some(v);
        true
    }
    /// The range and the meaning of every overridable field; the path in a config is `materials.<name>.<field>`.
    pub fn parameters() -> &'static [params::Parameter] {
        params::MATERIAL_FIELDS
    }

    /// This override on top of `base`: every field that is set replaces the base value.
    pub fn apply(self, base: &MaterialProps) -> MaterialProps {
        let pick = |own: Option<f32>, fallback: f32| own.unwrap_or(fallback);
        MaterialProps {
            density_g_cm3: pick(self.density_g_cm3, base.density_g_cm3),
            heat_capacity_j_gk: pick(self.heat_capacity_j_gk, base.heat_capacity_j_gk),
            expansion_per_k: pick(self.expansion_per_k, base.expansion_per_k),
            set_temp_c: pick(self.set_temp_c, base.set_temp_c),
            nozzle_c: pick(self.nozzle_c, base.nozzle_c),
            pressure_lag: pick(self.pressure_lag, base.pressure_lag),
            oozing: pick(self.oozing, base.oozing),
            gloss: pick(self.gloss, base.gloss),
            stiffness_gpa: pick(self.stiffness_gpa, base.stiffness_gpa),
            warp_tendency: pick(self.warp_tendency, base.warp_tendency),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_match_loosely() {
        for kind in ["PLA", "PLA-CF", "pla silk", "PLA +"] {
            assert_eq!(for_kind(kind), PLA, "{kind}");
        }
        for kind in ["PETG", "PET-G", "PETG HF"] {
            assert_eq!(for_kind(kind), PETG, "{kind}");
        }
        for kind in ["ABS", "ABS-GF", "abs "] {
            assert_eq!(for_kind(kind), ABS, "{kind}");
        }
        assert_eq!(for_kind("ASA"), ASA);
        assert_eq!(for_kind("TPU 95A"), TPU);
        assert_eq!(for_kind("Nylon"), GENERIC);
        assert_eq!(for_kind(""), GENERIC);
    }

    #[test]
    fn overrides_replace_only_what_they_set() {
        let base = for_kind("PLA");
        let over = MaterialOverride { oozing: Some(2.0), ..Default::default() };
        assert_eq!(over.apply(&base), MaterialProps { oozing: 2.0, ..base });
        assert_eq!(MaterialOverride::default().apply(&base), base);
    }
}
