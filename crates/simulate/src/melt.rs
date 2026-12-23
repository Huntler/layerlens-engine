//! How hot plastic flows and gets stiff: one viscosity curve for the nozzle, the strings, the sagging and the falling.

use crate::materials::MaterialProps;

/// Viscosity of the melt at the material's own nozzle temperature and at the one where it sets, Pa·s as a power of ten,
/// and the WLF constant in between, K (universal value; the two ends are typical for printing plastics).
const THIN: f32 = 3.0;
const THICK: f32 = 12.0;
const WLF: f32 = 51.6;
/// From here on, as a power of ten, a strand no longer bends under its own weight while it cools.
const FREEZES: f32 = 6.5;
/// Heat a 0.4 mm wire loses to still air, and on top of it to the part fan at full speed, W/(m²·K) (Churchill-Bernstein
/// for a cylinder in air of about 3 m/s).
const WIRE: [f32; 2] = [45.0, 255.0];
/// How hard the melt springs back, Pa: with the viscosity it says how soon a bend stays (typical rubbery plateau).
const SPRING: f32 = 3e5;
/// The way from the rubbery to the solid state on cooling, K above the setting temperature (typical).
const GLASSY: f32 = 20.0;
/// How much a PLA line flows before it sets, at 215 °C with the fan in 25 °C air, 1/Pa: the neutral case.
const USUAL: f32 = 9.95e-5;

/// Fall of the viscosity with the temperature (WLF), fitted to [`THIN`] and [`THICK`].
fn slope(material: &MaterialProps) -> f32 {
    let range = (material.nozzle_c - material.set_temp_c).max(1.0);
    (THICK - THIN) * (WLF + range) / range
}

/// Viscosity at a temperature, Pa·s as a power of ten.
pub(crate) fn viscosity(material: &MaterialProps, temp: f32) -> f32 {
    let above = (temp - material.set_temp_c).max(0.0);
    THICK - slope(material) * above / (WLF + above)
}

/// How much easier the melt runs at this nozzle temperature than at the material's usual one.
pub(crate) fn runs(material: &MaterialProps, nozzle: f32) -> f32 {
    10f32.powf(THIN - viscosity(material, nozzle))
}

/// How hot plastic gets stiff in the air.
#[derive(Clone, Copy)]
pub(crate) struct Melt {
    nozzle: f32,
    base: f32,
    /// Cooling time, s.
    tau: f32,
    material: MaterialProps,
    /// Age at which it is frozen, s.
    pub frozen: f32,
}

impl Melt {
    pub fn new(material: &MaterialProps, nozzle: f32, base: f32, tau: f32) -> Self {
        // Where the viscosity reaches `FREEZES`, and how long the way there takes.
        let above = (THICK - FREEZES) * WLF / (slope(material) - (THICK - FREEZES));
        let frozen = tau * ((nozzle - base) / (material.set_temp_c + above - base)).max(1.0).ln();
        Melt { nozzle, base, tau, material: *material, frozen }
    }

    /// A strand `d` mm thick with air of `air_c` all around: it loses heat much faster than a line on the part.
    pub fn strand(material: &MaterialProps, nozzle: f32, air_c: f32, d: f32, fan: f32) -> Self {
        let loses = WIRE[0] + WIRE[1] * fan.clamp(0.0, 1.0);
        let tau = material.density_g_cm3 * material.heat_capacity_j_gk * d * 0.25 * 1e3 / loses;
        Melt::new(material, nozzle, air_c.min(material.set_temp_c - 1.0), tau)
    }

    fn temp(&self, age: f32) -> f32 {
        self.base + (self.nozzle - self.base) * (-age / self.tau).exp()
    }

    /// How long a bend takes to become the new shape at this age, s.
    pub fn forgets(&self, age: f32) -> f32 {
        3.0 * 10f32.powf(viscosity(&self.material, self.temp(age))) / SPRING
    }

    /// How hard it springs back at this age, Pa: like rubber while it can still flow, and like the solid once it has set.
    pub fn springs(&self, age: f32) -> f32 {
        let above = (self.temp(age) - self.material.set_temp_c) / GLASSY;
        if above >= 1.0 {
            return SPRING;
        }
        let solid = (self.material.stiffness_gpa * 1e9).max(SPRING);
        SPRING * (solid / SPRING).powf(1.0 - above.max(0.0))
    }

    pub fn density(&self) -> f32 {
        self.material.density_g_cm3
    }

    /// How fast the melt at the nozzle is drawn out by the weight of `long` mm of strand as thick as itself, 1/s: three times
    /// the viscosity resists being drawn.
    pub fn creeps(&self, long: f32) -> f32 {
        let pull = self.material.density_g_cm3 * 9.81 * long;
        pull / (3.0 * 10f32.powf(viscosity(&self.material, self.nozzle)))
    }

    /// How far it sinks before it sets, 1 in the neutral case. A thread that only its own flow resists sinks by
    /// `s³ ∝ L⁴·∫dt/η`.
    pub fn sinks(&self) -> f32 {
        const STEPS: usize = 48;
        let end = self.tau * ((self.nozzle - self.base) / (self.material.set_temp_c - self.base)).max(1.0).ln();
        let dt = end / STEPS as f32;
        let flows: f32 = (0..STEPS).map(|k| dt * 10f32.powf(-viscosity(&self.material, self.temp((k as f32 + 0.5) * dt)))).sum();
        (flows / USUAL).cbrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::PLA;

    fn sinks(nozzle: f32, air: f32, fan: f32) -> f32 {
        Melt::strand(&PLA, nozzle, air, 0.38, fan).sinks()
    }

    #[test]
    fn heat_makes_it_sink_further() {
        let usual = sinks(215.0, 25.0, 1.0);
        println!("usual {usual}, 240 °C {}, chamber {}, no fan {}", sinks(240.0, 25.0, 1.0), sinks(215.0, 55.0, 1.0), sinks(215.0, 25.0, 0.0));
        assert!((usual - 1.0).abs() < 0.03, "{usual}");
        assert!(sinks(240.0, 25.0, 1.0) > 1.15 * usual);
        assert!(sinks(215.0, 55.0, 1.0) > 1.03 * usual);
        assert!(sinks(215.0, 5.0, 1.0) < 0.98 * usual);
        assert!(sinks(215.0, 25.0, 0.0) > 1.5 * usual);
        assert!(sinks(170.0, 120.0, 0.0).is_finite());
    }

    #[test]
    fn a_hotter_melt_runs_easier() {
        assert!((runs(&PLA, 215.0) - 1.0).abs() < 1e-3);
        assert!(runs(&PLA, 235.0) > 1.4 && runs(&PLA, 195.0) < 0.6);
    }
}
