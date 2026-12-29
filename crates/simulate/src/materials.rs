//! The plastic: the few numbers that describe how a filament behaves when it is melted, and the partial overrides a
//! config can put on top of them.
//!
//! Every value is either from a typical data sheet or estimated (see the comments). Only the frame of the simulator
//! is here: the physics that reads these numbers comes later.

use serde::{Deserialize, Serialize};

use crate::config::clamp;
use crate::lanes::{F8, WIDE};
use crate::params;
use crate::polymer::{self, Polymer};

/// How one filament behaves, in the units the stages use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialProps {
    /// Density at room temperature, g/cm³.
    pub density_g_cm3: f32,
    /// Specific heat capacity of the melt, J/(g·K).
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
    /// How much stress shrinking leaves, 1 = PLA. ABS and ASA: from the lift of ABS cuboids (Ramian et al. 2021, see the tests of
    /// `stress`); the others are estimated.
    pub warp_tendency: f32,
    /// How it flows, sets, relaxes and welds.
    pub polymer: Polymer,
}

/// The step in the heat capacity at the glass transition is spread over this range to both sides, K (typical of DSC curves).
const STEPS: f32 = 6.0;
/// Room temperature, at which filament is measured and fed, °C.
pub(crate) const ROOM_C: f32 = 25.0;

impl MaterialProps {
    /// Specific heat at a temperature, J/(g·K): it steps up where the glass softens.
    pub(crate) fn heat_at(&self, temp: f32) -> f32 {
        let melt = ((temp - self.set_temp_c) / (2.0 * STEPS) + 0.5).clamp(0.0, 1.0);
        self.heat_capacity_j_gk * (self.polymer.cold_heat + (1.0 - self.polymer.cold_heat) * melt)
    }

    /// [`Self::heat_at`] for eight at a time.
    #[inline(always)]
    pub(crate) fn heat_at_all(&self, temp: F8) -> F8 {
        let (all, one) = (F8::all, F8::all(1.0));
        let melt = ((temp - all(self.set_temp_c)) / all(2.0 * STEPS) + all(0.5)).max(F8::ZERO).min(one);
        all(self.heat_capacity_j_gk) * (all(self.polymer.cold_heat) + all(1.0 - self.polymer.cold_heat) * melt)
    }

    /// [`Self::across`] for eight at a time.
    #[inline(always)]
    pub(crate) fn across_all(&self, temp: F8, to: F8, capacity: F8) -> F8 {
        let (set, steps) = (F8::all(self.set_temp_c), F8::all(STEPS));
        let (was, is) = (temp - set, to - set);
        let on = was.min(is).lt(steps).and(was.max(is).gt(-steps));
        let mut out = to;
        if on.any() {
            for k in 0..WIDE {
                out.0[k] = self.across(temp.0[k], to.0[k], capacity.0[k]);
            }
        }
        out
    }

    /// Heat in a gram against that at the softening temperature, J/g.
    pub(crate) fn enthalpy(&self, temp: f32) -> f32 {
        let (cold, x) = (self.polymer.cold_heat, (temp - self.set_temp_c).clamp(-STEPS, STEPS));
        // The integral of `heat_at` over the ramp, and the even parts beside it.
        let ramp = |x: f32| cold * x + (1.0 - cold) * (x + STEPS).powi(2) / (4.0 * STEPS);
        let even = if temp > self.set_temp_c { 1.0 } else { cold };
        self.heat_capacity_j_gk * (ramp(x) - ramp(0.0) + even * (temp - self.set_temp_c - x))
    }

    /// Temperature at which a gram holds this much heat against the softening temperature, °C: [`Self::enthalpy`] turned round.
    pub(crate) fn temp_of(&self, enthalpy: f32) -> f32 {
        let (cold, h) = (self.polymer.cold_heat, enthalpy / self.heat_capacity_j_gk);
        // Where the ramp ends, and in it `a·x² + b·x`.
        let (low, high) = (-STEPS * (1.0 + 3.0 * cold) / 4.0, STEPS * (3.0 + cold) / 4.0);
        let above = if h >= high {
            STEPS + h - high
        } else if h <= low {
            -STEPS + (h - low) / cold
        } else {
            let (a, b) = ((1.0 - cold) / (4.0 * STEPS), (1.0 + cold) / 2.0);
            2.0 * h / (b + (b * b + 4.0 * a * h).max(0.0).sqrt())
        };
        self.set_temp_c + above
    }

    /// Temperature of a gram of `temp` °C that takes up `joules`, J/g.
    pub(crate) fn warmed(&self, temp: f32, joules: f32) -> f32 {
        let capacity = self.heat_at(temp);
        self.across(temp, temp + joules / capacity, capacity)
    }

    /// Where a gram of `temp` °C ends up that would reach `to` if its heat capacity stayed `capacity`, that at `temp`.
    #[inline]
    pub(crate) fn across(&self, temp: f32, to: f32, capacity: f32) -> f32 {
        // Clear of the ramp the capacity is constant, and nothing is lost to rounding on the way there and back.
        let (was, is) = (temp - self.set_temp_c, to - self.set_temp_c);
        if was.min(is) >= STEPS || was.max(is) <= -STEPS { to } else { self.temp_of(self.enthalpy(temp) + capacity * (to - temp)) }
    }

    /// Volume at a temperature against that at room temperature: the glass grows slowly, the melt faster.
    pub(crate) fn swollen(&self, temp: f32) -> f32 {
        let glass = 3.0 * self.expansion_per_k * (temp.min(self.set_temp_c) - ROOM_C);
        1.0 + glass + self.polymer.melt_expands * (temp - self.set_temp_c).max(0.0)
    }
}

/// PLA: the reference material and the source of the neutral values.
pub const PLA: MaterialProps = MaterialProps {
    density_g_cm3: 1.24,      // sourced (typical data sheet)
    heat_capacity_j_gk: 2.14, // sourced (Polymers 2025, 17, 2858)
    expansion_per_k: 68e-6,   // sourced (typical data sheet)
    set_temp_c: 60.0,         // sourced (typical data sheet)
    nozzle_c: 215.0,          // sourced (typical data sheet)
    pressure_lag: 1.0,        // estimated (PLA is the neutral case)
    oozing: 1.0,              // estimated (PLA is the neutral case)
    gloss: 1.0,               // estimated (satin PLA)
    stiffness_gpa: 3.5,       // sourced (typical data sheet)
    warp_tendency: 1.0,
    polymer: polymer::PLA,
};

/// PETG: pushes late, oozes, and stays shiny.
pub const PETG: MaterialProps = MaterialProps {
    density_g_cm3: 1.27,     // sourced (typical data sheet)
    heat_capacity_j_gk: 1.9, // typical of the melt
    expansion_per_k: 60e-6,  // sourced (typical data sheet)
    set_temp_c: 80.0,        // sourced (typical data sheet)
    nozzle_c: 240.0,         // sourced (typical data sheet)
    pressure_lag: 1.3,       // estimated
    oozing: 1.4,             // estimated (PETG strings easily)
    gloss: 1.8,              // estimated (glossy by nature)
    stiffness_gpa: 2.0,      // sourced (typical data sheet)
    warp_tendency: 1.0,
    polymer: polymer::PETG,
};

/// ABS: the classic warmer.
pub const ABS: MaterialProps = MaterialProps {
    density_g_cm3: 1.04,     // sourced (typical data sheet)
    heat_capacity_j_gk: 2.2, // typical of the melt
    expansion_per_k: 90e-6,  // sourced (typical data sheet)
    set_temp_c: 100.0,       // sourced (typical data sheet)
    nozzle_c: 245.0,         // sourced (typical data sheet)
    pressure_lag: 1.0,       // estimated
    oozing: 1.0,             // estimated
    gloss: 1.1,              // estimated (satin, often vapour-smoothed)
    stiffness_gpa: 2.3,      // sourced (typical data sheet)
    warp_tendency: 2.3,
    polymer: polymer::ABS,
};

/// ASA: ABS for outdoors, warps about as much.
pub const ASA: MaterialProps = MaterialProps {
    density_g_cm3: 1.07,     // sourced (typical data sheet)
    heat_capacity_j_gk: 2.1, // typical of the melt
    expansion_per_k: 95e-6,  // sourced (typical data sheet)
    set_temp_c: 100.0,       // sourced (typical data sheet)
    nozzle_c: 250.0,         // sourced (typical data sheet)
    pressure_lag: 1.0,       // estimated
    oozing: 1.0,             // estimated
    gloss: 1.1,              // estimated
    stiffness_gpa: 2.2,      // sourced (typical data sheet)
    warp_tendency: 2.3,
    polymer: polymer::ASA,
};

/// TPU: soft, so it hardly sags, hardly warps, but pushes very late and oozes.
pub const TPU: MaterialProps = MaterialProps {
    density_g_cm3: 1.21,     // sourced (typical data sheet)
    heat_capacity_j_gk: 2.0, // typical of the melt
    expansion_per_k: 150e-6, // sourced (typical data sheet)
    set_temp_c: 45.0,        // sourced (typical data sheet)
    nozzle_c: 225.0,         // sourced (typical data sheet)
    pressure_lag: 1.8,       // estimated
    oozing: 1.3,             // estimated (flexibles are slow and stringy)
    gloss: 0.8,              // estimated (matte, slightly rough surface)
    stiffness_gpa: 0.05,     // sourced (typical data sheet, Shore 95A)
    warp_tendency: 1.0,
    polymer: polymer::TPU,
};

/// Polycarbonate: hot, stiff, and warps as much as ABS.
pub const PC: MaterialProps = MaterialProps {
    density_g_cm3: 1.20,      // sourced (typical data sheet)
    heat_capacity_j_gk: 1.92, // sourced (Polymers 2023, 15, 3147)
    expansion_per_k: 68e-6,   // sourced (typical data sheet)
    set_temp_c: 140.0,        // sourced (Polymers 2023, 15, 3147)
    nozzle_c: 270.0,          // sourced (typical data sheet)
    pressure_lag: 1.0,        // estimated
    oozing: 0.8,              // estimated
    gloss: 1.4,               // estimated
    stiffness_gpa: 2.3,       // sourced (typical data sheet)
    warp_tendency: 1.0,
    polymer: polymer::PC,
};

/// Nylon: crystallises, shrinks and oozes.
pub const PA: MaterialProps = MaterialProps {
    density_g_cm3: 1.12,     // sourced (typical data sheet)
    heat_capacity_j_gk: 2.6, // typical of the melt
    expansion_per_k: 90e-6,  // sourced (typical data sheet)
    set_temp_c: 60.0,        // sourced (typical data sheet)
    nozzle_c: 260.0,         // sourced (typical data sheet)
    pressure_lag: 1.2,       // estimated
    oozing: 1.5,             // estimated
    gloss: 1.2,              // estimated
    stiffness_gpa: 1.8,      // sourced (typical data sheet)
    warp_tendency: 1.0,
    polymer: polymer::PA,
};

/// Polypropylene: light, soft, and lets go of nearly every plate.
pub const PP: MaterialProps = MaterialProps {
    density_g_cm3: 0.90,     // sourced (typical data sheet)
    heat_capacity_j_gk: 2.6, // typical of the melt
    expansion_per_k: 110e-6, // sourced (typical data sheet)
    set_temp_c: 80.0,        // where it is solid enough: it has no glass above room temperature (estimated)
    nozzle_c: 230.0,         // sourced (typical data sheet)
    pressure_lag: 1.2,       // estimated
    oozing: 1.3,             // estimated
    gloss: 1.1,              // estimated
    stiffness_gpa: 1.2,      // sourced (typical data sheet)
    warp_tendency: 1.0,
    polymer: polymer::PP,
};

/// Anything not recognised: a PLA-like middle ground.
pub const GENERIC: MaterialProps = MaterialProps {
    density_g_cm3: 1.15,     // estimated
    heat_capacity_j_gk: 2.0, // estimated
    expansion_per_k: 80e-6,  // estimated
    set_temp_c: 70.0,        // estimated
    nozzle_c: 235.0,         // estimated
    pressure_lag: 1.1,       // estimated
    oozing: 1.1,             // estimated
    gloss: 1.1,              // estimated
    stiffness_gpa: 2.0,      // estimated
    warp_tendency: 1.0,
    polymer: polymer::GENERIC,
};

/// The built-in materials, in the order they are offered.
pub const BUILTIN: [(&str, MaterialProps); 8] =
    [("PLA", PLA), ("PETG", PETG), ("ABS", ABS), ("ASA", ASA), ("TPU", TPU), ("PC", PC), ("PA", PA), ("PP", PP)];

/// The properties of a filament by name, matched loosely: "PLA-CF", "PLA Silk", "PET-G" and "Nylon" all find their base
/// material, and what is mixed in changes it. Unknown names give [`GENERIC`].
pub fn for_kind(kind: &str) -> MaterialProps {
    let name = normalise(kind);
    let names = [("PET", PETG), ("NYLON", PA)].into_iter().chain(BUILTIN);
    // The longest name that fits: "PETG" before "PET", "PAHT" is nylon, "PLA" is not "PA".
    let found = names.filter(|(key, _)| name.starts_with(key)).max_by_key(|(key, _)| key.len());
    let props = found.map_or(GENERIC, |f| f.1);
    mixed(&name[found.map_or(0, |f| f.0.len()).min(name.len())..], props)
}

/// What is mixed into a filament (all estimated from data sheets of filled filaments): short fibres make it stiffer along
/// the line, let it shrink less and make it dull, silk is glossy and bonds worse, foam is light and thick, wood is soft and dull.
fn mixed(rest: &str, p: MaterialProps) -> MaterialProps {
    let has = |words: &[&str]| words.iter().any(|w| rest.contains(w));
    if has(&["CF", "GF", "CARBON", "GLASS"]) {
        let carbon = has(&["CF", "CARBON"]);
        let polymer =
            Polymer { fibres: if carbon { 2.5 } else { 1.8 }, d1_pa_s: 1.5 * p.polymer.d1_pa_s, conducts: 1.5 * p.polymer.conducts, ..p.polymer };
        return MaterialProps {
            density_g_cm3: p.density_g_cm3 * if carbon { 1.03 } else { 1.08 },
            expansion_per_k: 0.45 * p.expansion_per_k,
            stiffness_gpa: 1.4 * p.stiffness_gpa,
            gloss: 0.45,
            warp_tendency: 0.5 * p.warp_tendency,
            polymer,
            ..p
        };
    }
    if has(&["SILK"]) {
        return MaterialProps { gloss: 1.9, oozing: 1.2 * p.oozing, polymer: Polymer { tau_pa: 0.8 * p.polymer.tau_pa, ..p.polymer }, ..p };
    }
    if has(&["WOOD"]) {
        return MaterialProps {
            density_g_cm3: 0.95 * p.density_g_cm3,
            gloss: 0.4,
            stiffness_gpa: 0.7 * p.stiffness_gpa,
            oozing: 1.4 * p.oozing,
            ..p
        };
    }
    if has(&["AERO", "LW", "FOAM"]) {
        return MaterialProps { density_g_cm3: 0.6 * p.density_g_cm3, gloss: 0.4, stiffness_gpa: 0.4 * p.stiffness_gpa, oozing: 2.0 * p.oozing, ..p };
    }
    p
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
            polymer: base.polymer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_and_volume_grow_with_the_temperature() {
        for (name, m) in BUILTIN {
            let mut sum = 0.0;
            for k in 0..220 {
                let t = 20.0 + k as f32;
                sum += m.heat_at(t + 0.5);
                assert!(((m.enthalpy(t + 1.0) - m.enthalpy(20.0)) - sum).abs() < 0.02 * sum + 0.05, "{name} at {t}");
                assert!((m.temp_of(m.enthalpy(t)) - t).abs() < 0.05, "{name}: {} is not {t}", m.temp_of(m.enthalpy(t)));
            }
            let melt = m.swollen(m.nozzle_c);
            assert!(m.swollen(ROOM_C) == 1.0 && melt > 1.05 && melt < 1.2, "{name}: {melt}");
        }
    }

    #[test]
    fn kinds_match_loosely() {
        for kind in ["PLA", "PLA Basic", "PLA +"] {
            assert_eq!(for_kind(kind), PLA, "{kind}");
        }
        for kind in ["PETG", "PET-G", "PETG HF"] {
            assert_eq!(for_kind(kind), PETG, "{kind}");
        }
        for kind in ["ABS", "abs "] {
            assert_eq!(for_kind(kind), ABS, "{kind}");
        }
        assert_eq!(for_kind("ASA"), ASA);
        assert_eq!(for_kind("TPU 95A"), TPU);
        assert_eq!(for_kind("Nylon"), PA);
        assert_eq!(for_kind("PAHT").set_temp_c, PA.set_temp_c);
        assert_eq!(for_kind("PC Blend"), PC);
        let carbon = for_kind("PLA-CF");
        assert!(carbon.stiffness_gpa > PLA.stiffness_gpa && carbon.expansion_per_k < PLA.expansion_per_k && carbon.set_temp_c == PLA.set_temp_c);
        assert!(for_kind("PLA Silk").gloss > PLA.gloss);
        assert_eq!(for_kind("PVA"), GENERIC);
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
