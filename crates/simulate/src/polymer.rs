//! What a plastic is made of, as far as printing asks: how it flows, how stiff it is at each temperature, how fast it forgets
//! a strain, how it crystallises and how two faces of it weld.
//!
//! One set of numbers feeds all of them. The time a chain needs to crawl out of its surroundings follows from the
//! viscosity and the plateau modulus (`η₀ = π²/12 · G·τ`, reptation), so relaxing and welding need no constants of their own.

/// The temperature part of the viscosity's WLF curve, K (universal value).
const WLF: f32 = 51.6;
/// Below this viscosity's power of ten nothing is a melt any more, Pa·s: a glass.
const GLASS: f32 = 12.0;
/// The glass gets soft over this range above its setting temperature, K (typical for amorphous plastics).
const SOFTENS: f32 = 20.0;
/// A seam takes so many times as long to heal as the viscosity alone says: 23 against 6 ms for a printed PLA at 190 °C (Lacambra-Andreu et
/// al., Rheol. Acta 2022).
const HEALS: f32 = 3.8;
/// How fast plastic is sheared that the nozzle ploughs through, 1/s (0.1 mm at 50 mm/s, estimated).
const PLOUGHED: f32 = 500.0;
/// Relaxation: shares of the stress and how many times the reptation time each lasts. Four modes, as reptation gives
/// them (`τ/p²` for odd p, with weights `8/π²p²`, the rest in the last).
const MODES: [[f32; 2]; 4] = [[0.811, 1.0], [0.090, 0.111], [0.032, 0.04], [0.067, 0.02]];

/// How a plastic crystallises, for those that do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crystals {
    /// Melting point of the crystals, °C.
    pub melts_c: f32,
    /// Temperature at which they grow fastest, °C.
    pub best_c: f32,
    /// Time until half of them are there at that temperature, s.
    pub half_s: f32,
    /// Share of the plastic that can crystallise.
    pub most: f32,
    /// Heat set free by a gram of crystals, J/g.
    pub heat_j_g: f32,
    /// How much shorter the plastic gets when it crystallises fully.
    pub shrinks: f32,
}

/// The numbers of one kind of plastic. Viscosity after Cross and WLF:
/// `η₀ = d1·exp(−a1·(T−d2)/(51.6+T−d2))`, `η = η₀/(1+(η₀·γ/τ*)^(1−n))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Polymer {
    /// Slope of the thinning.
    pub n: f32,
    /// Stress at which the thinning begins, Pa.
    pub tau_pa: f32,
    /// Viscosity at `d2_c`, Pa·s.
    pub d1_pa_s: f32,
    /// Reference temperature, °C.
    pub d2_c: f32,
    /// Slope with the temperature.
    pub a1: f32,
    /// The softening temperature these numbers belong to, °C: an own one moves the curve along.
    pub set_c: f32,
    /// Shear modulus of the rubbery melt, Pa.
    pub plateau_pa: f32,
    /// Heat conduction, W/(m·K).
    pub conducts: f32,
    /// Specific heat of the glass, as a share of that of the melt.
    pub cold_heat: f32,
    /// Growth of the melt's volume per kelvin, 1/K.
    pub melt_expands: f32,
    /// How it crystallises, if it does.
    pub crystals: Option<Crystals>,
    /// Stiffness along a line against across it; above 1 for short fibres.
    pub fibres: f32,
}

/// Polylactide, a filament grade. Viscosity put together from measurements: 3093 Pa·s for Ingeo 4043D at 190 °C (Nanomaterials 2023, 13,
/// 1476), its slope with the temperature from De Rosa et al. (Micromachines 2023, 14, 329), its thinning from Schuller et al.
/// (arXiv:2311.05158). Injection grades are ten times thinner. Heat: Pricci et al., Polymers 2025, 17, 2858.
pub const PLA: Polymer = Polymer {
    n: 0.24,
    tau_pa: 2.2e5,
    d1_pa_s: 1.03e9,
    d2_c: 100.0,
    a1: 20.0,
    set_c: 60.0,
    plateau_pa: 8.7e5, // Seppala et al., NIST 2019
    conducts: 0.18,    // sourced (Polymers 2025, 17, 2858)
    cold_heat: 0.66,   // sourced (Polymers 2025, 17, 2858)
    melt_expands: 7.4e-4,
    // Printed parts stay glassy: without nucleating agents the half time is more than an hour at 100 °C (92.7 min for neat
    // PLA 2003D, Polymers 2022, 14, 4305).
    crystals: Some(Crystals { melts_c: 155.0, best_c: 100.0, half_s: 5560.0, most: 0.35, heat_j_g: 93.0, shrinks: 0.02 }),
    fibres: 1.0,
};
/// Glycol-modified PET, which does not crystallise. Viscosity at 240 °C fitted to Schuller et al. (arXiv:2311.05158); its slope with the
/// temperature is estimated (70 kJ/mol).
pub const PETG: Polymer = Polymer {
    n: 0.49,
    tau_pa: 2.0e5,
    d1_pa_s: 4.3e11,
    d2_c: 80.0,
    a1: 27.0,
    set_c: 80.0,
    plateau_pa: 1.5e6,
    conducts: 0.20,
    cold_heat: 0.63,
    melt_expands: 6.5e-4,
    crystals: None,
    fibres: 1.0,
};
/// ABS, a filament measured in a capillary: Colón et al., Additive Manufacturing 2023, 73, 103700.
pub const ABS: Polymer = Polymer {
    n: 0.341,
    tau_pa: 4.107e4,
    d1_pa_s: 2.54e12,
    d2_c: 91.85,
    a1: 28.3,
    set_c: 100.0,
    plateau_pa: 3.0e5,
    conducts: 0.18,
    cold_heat: 0.64,
    melt_expands: 5.8e-4,
    crystals: None,
    fibres: 1.0,
};
/// ASA: as [`ABS`], a little stiffer when hot (estimated).
pub const ASA: Polymer = Polymer { d1_pa_s: 3.5e12, ..ABS };
/// TPU of 95 Shore A (estimated).
pub const TPU: Polymer = Polymer {
    n: 0.45,
    tau_pa: 1.0e5,
    d1_pa_s: 3.0e10,
    d2_c: 60.0,
    a1: 22.0,
    set_c: 45.0,
    plateau_pa: 5.0e6,
    conducts: 0.19,
    cold_heat: 0.80,
    melt_expands: 6.5e-4,
    crystals: None,
    fibres: 1.0,
};
/// Polycarbonate, a filament: viscosity fitted to Coogan and Kazmer, J. Rheol. 2019, 63, 141 (671, 296 and 149 Pa·s at 250, 270 and
/// 290 °C; Schuller et al. have 430 at 260 °C); plateau modulus and conduction as in McIlroy and Olmsted 2017.
pub const PC: Polymer = Polymer {
    n: 0.4,
    tau_pa: 6.5e5,
    d1_pa_s: 6.8e9,
    d2_c: 140.0,
    a1: 23.7,
    set_c: 140.0,
    plateau_pa: 2.6e6,
    conducts: 0.25,
    cold_heat: 0.63,
    melt_expands: 5.8e-4,
    crystals: None,
    fibres: 1.0,
};
/// Nylon, a copolymer as filament is: 1300 Pa·s at 243 °C (Schuller et al., arXiv:2311.05158), the rest estimated.
pub const PA: Polymer = Polymer {
    n: 0.45,
    tau_pa: 1.5e5,
    d1_pa_s: 4.0e11,
    d2_c: 60.0,
    a1: 25.0,
    set_c: 60.0,
    plateau_pa: 1.0e6,
    conducts: 0.25,
    cold_heat: 0.62,
    melt_expands: 7.0e-4,
    crystals: Some(Crystals { melts_c: 200.0, best_c: 130.0, half_s: 12.0, most: 0.30, heat_j_g: 230.0, shrinks: 0.03 }),
    fibres: 1.0,
};
/// Polypropylene, filled a little as filament is (estimated).
pub const PP: Polymer = Polymer {
    n: 0.30,
    tau_pa: 2.5e4,
    d1_pa_s: 2.0e13,
    d2_c: -10.0,
    a1: 28.5,
    set_c: 80.0,
    plateau_pa: 4.0e5,
    conducts: 0.20,
    cold_heat: 0.70,
    melt_expands: 8.0e-4,
    crystals: Some(Crystals { melts_c: 150.0, best_c: 80.0, half_s: 3.0, most: 0.45, heat_j_g: 207.0, shrinks: 0.045 }),
    fibres: 1.0,
};
/// Something like PLA and PETG (estimated).
pub const GENERIC: Polymer = Polymer { d1_pa_s: 5.0e10, d2_c: 90.0, a1: 23.0, set_c: 70.0, conducts: 0.18, crystals: None, ..PLA };

impl Polymer {
    /// Viscosity at rest, as a power of ten, Pa·s. `set_c`: the material's own softening temperature.
    pub(crate) fn rest(&self, temp: f32, set_c: f32) -> f32 {
        let above = temp - self.d2_c - (set_c - self.set_c);
        if above <= -0.8 * WLF {
            return GLASS;
        }
        (self.d1_pa_s.log10() - self.a1 * above / (WLF + above) * std::f32::consts::LOG10_E).min(GLASS)
    }

    /// Viscosity at a shear rate, Pa·s.
    pub(crate) fn sheared(&self, temp: f32, set_c: f32, rate: f32) -> f32 {
        let rest = 10f32.powf(self.rest(temp, set_c));
        rest / (1.0 + (rest * rate / self.tau_pa).powf(1.0 - self.n))
    }

    /// How hard it is to plough through at a temperature, against the plastic just when it sets, 0 to 1.
    pub(crate) fn firm(&self, temp: f32, set_c: f32) -> f32 {
        let stress = |t: f32| self.sheared(t, set_c, PLOUGHED);
        (stress(temp) / stress(set_c)).min(1.0)
    }

    /// How long a chain needs to crawl out of its surroundings, s.
    pub(crate) fn reptation_s(&self, temp: f32, set_c: f32) -> f32 {
        1.216 * 10f32.powf(self.rest(temp, set_c)) / self.plateau_pa
    }

    /// Young's modulus, Pa: that of the solid (`solid`), then rubber. `quick`: what is loaded for so many seconds only; the
    /// melt gives way in the meantime.
    pub(crate) fn stiffness(&self, temp: f32, set_c: f32, solid: f32, quick: f32) -> f32 {
        let rubber = 3.0 * self.plateau_pa;
        let above = ((temp - set_c) / SOFTENS).max(0.0);
        if above < 1.0 {
            return rubber.max(solid) * (rubber / solid.max(rubber)).powf(above);
        }
        rubber * left(quick / self.reptation_s(temp, set_c))
    }

    /// Share of its strength a seam gains per second at this temperature, as `degree⁴`: nothing in the glass.
    pub(crate) fn heals(&self, temp: f32, set_c: f32) -> f32 {
        if temp <= set_c { 0.0 } else { 1.0 / (HEALS * self.reptation_s(temp, set_c)) }
    }
}

/// Share of a stress that is left after `t` reptation times.
pub(crate) fn left(t: f32) -> f32 {
    MODES.iter().map(|[share, long]| share * (-t / long).exp()).sum()
}

impl Crystals {
    /// How much further the crystals are after `dt` seconds at `temp`, from the share `have` of what can crystallise.
    /// Nakamura's form of Avrami's law with the exponent 2; the growth over the temperature is a bell between the glass
    /// and the melting point.
    pub(crate) fn grow(&self, have: f32, temp: f32, set_c: f32, dt: f32) -> f32 {
        if temp <= set_c || temp >= self.melts_c {
            return have;
        }
        let wide = 0.35 * (self.melts_c - set_c);
        let rate = std::f32::consts::LN_2.sqrt() / self.half_s * (-((temp - self.best_c) / wide).powi(2) * 2.77).exp();
        let so_far = (-(1.0 - have.min(0.9999)).ln()).sqrt();
        1.0 - (-(so_far + rate * dt).powi(2)).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn melts_run_as_printing_needs_it() {
        for (name, p, nozzle) in [
            ("PLA", PLA, 215.0),
            ("PETG", PETG, 240.0),
            ("ABS", ABS, 245.0),
            ("TPU", TPU, 225.0),
            ("PC", PC, 270.0),
            ("PA", PA, 260.0),
            ("PP", PP, 230.0),
        ] {
            let (rest, fast) = (10f32.powf(p.rest(nozzle, p.set_c)), p.sheared(nozzle, p.set_c, 1000.0));
            println!("{name}: {rest:.0} Pa·s at rest, {fast:.0} at 1000/s, reptation {:.4} s", p.reptation_s(nozzle, p.set_c));
            assert!(rest > 200.0 && rest < 2e4 && fast > 20.0 && fast < 1200.0, "{name}: {rest} {fast}");
        }
    }

    /// McIlroy and Olmsted 2017, tables A.1 and A.2: `Z³·τₑ` with 37 entanglements and WLF 3 and 160 gives 0.033 s at 250 °C, for
    /// chains of 60 kDa. Filament is made of shorter ones, about 20 kDa (estimated), and the time grows with the length to
    /// the 3.4. Viscosity and modulus alone have to give the same within a factor of three.
    #[test]
    fn polycarbonate_reptates_as_published() {
        let published = 37f32.powi(3) * 3.3e-7 * 10f32.powf(3.0 * 10.0 / 150.0);
        let own = PC.reptation_s(250.0, 140.0) * (60f32 / 20.0).powf(3.4);
        assert!(own > published / 3.0 && own < 3.0 * published, "{own} against {published}");
    }

    #[test]
    fn stress_goes_and_seams_come_only_while_it_is_hot() {
        assert!((left(0.0) - 1.0).abs() < 1e-3 && left(3.0) < 0.05);
        assert_eq!(PLA.heals(55.0, 60.0), 0.0);
        assert!(PLA.heals(150.0, 60.0) > 100.0 * PLA.heals(100.0, 60.0));
        let stiff = |t: f32| PLA.stiffness(t, 60.0, 3.5e9, 0.01);
        assert!((stiff(25.0) - 3.5e9).abs() < 1.0 && stiff(70.0) < 5e8 && stiff(80.0) < 4e6 && stiff(200.0) < 1e6);
    }

    #[test]
    fn half_the_crystals_are_there_after_the_half_time() {
        let c = PA.crystals.expect("nylon crystallises");
        let mut have = 0.0;
        (0..120).for_each(|_| have = c.grow(have, c.best_c, PA.set_c, c.half_s / 120.0));
        assert!((have - 0.5).abs() < 0.01, "{have}");
        assert_eq!(c.grow(0.2, 40.0, PA.set_c, 100.0), 0.2);
        // Printed PLA stays glassy.
        assert!(PLA.crystals.expect("some").grow(0.0, 100.0, 60.0, 30.0) < 0.001);
    }
}
