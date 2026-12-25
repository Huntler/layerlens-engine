//! How hot plastic flows and gets stiff: one viscosity curve for the nozzle, the strings, the sagging and the falling.

use crate::materials::MaterialProps;

/// Heat a 0.4 mm wire loses to still air, and on top of it to the part fan at full speed, W/(m²·K) (Churchill-Bernstein
/// for a cylinder in air of about 3 m/s).
const WIRE: [f32; 2] = [45.0, 255.0];
/// How much a PLA line flows before it sets, at 215 °C with the fan in 25 °C air, 1/Pa: the neutral case.
const USUAL: f32 = 2.929e-5;

/// Viscosity at rest, Pa·s as a power of ten.
pub(crate) fn viscosity(material: &MaterialProps, temp: f32) -> f32 {
    material.polymer.rest(temp, material.set_temp_c)
}

/// How much easier the melt runs at this nozzle temperature than at the material's usual one.
pub(crate) fn runs(material: &MaterialProps, nozzle: f32) -> f32 {
    10f32.powf(viscosity(material, material.nozzle_c) - viscosity(material, nozzle))
}

/// How hot plastic gets stiff in the air.
#[derive(Clone, Copy)]
pub(crate) struct Melt {
    nozzle: f32,
    base: f32,
    /// Cooling time, s.
    tau: f32,
    material: MaterialProps,
}

impl Melt {
    pub fn new(material: &MaterialProps, nozzle: f32, base: f32, tau: f32) -> Self {
        Melt { nozzle, base, tau, material: *material }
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
