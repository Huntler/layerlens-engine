//! The hot end: how warm the melt leaves it, how much pressure a flow needs, and how much plastic that pressure stores.
//!
//! The melt runs through a melt zone, a cone and the short bore of the nozzle. Its viscosity follows Cross and WLF
//! ([`Polymer`](crate::polymer::Polymer)), so the pressure is found slice by slice from `ΔP = 4·τ·L/D` at the shear rate of the
//! wall. Everything between the drive gear and the tip gives way under that pressure: the melt is squeezed, the filament
//! shortens, and the tube of a Bowden drive widens. What they take in together is the pressure lag.

use std::collections::HashMap;

use layerlens_toolpath::Header;

use crate::channel::{self, RINGS, Shape};
use crate::config::Printer;
use crate::flow::FILAMENT;
use crate::materials::MaterialProps;

/// Length of the straight bore, in nozzle diameters (typical: 0.6 mm at 0.4 mm).
const BORE: f32 = 1.5;
/// Diameter of the melt channel, mm, and the length of the cone down to the bore (typical).
const CHANNEL: f32 = 2.0;
const CONE: f32 = 1.4;
/// Slices of the cone.
const SLICES: usize = 4;
/// Volume of melt in the hot end when the file does not say, mm³ (typical).
const VOLUME: f32 = 80.0;
/// How much of a melt's volume a pressure takes away, 1/Pa (typical of plastics at printing temperature).
const SQUEEZED: f32 = 1.0e-9;
/// Filament between the gear and the melt of a direct drive, mm (typical).
const DIRECT: f32 = 35.0;
/// A Bowden tube takes in this much per mm of its length and pressure, mm³/(mm·Pa): it widens, and the filament
/// snakes in it (estimated, so that half a metre lags by a few tenths of a second as published for such drives).
const TUBE: f32 = 6.0e-10;
/// The part of the melt's temperature still missing in the middle when it leaves, at the rated flow (estimated; the rating
/// is where prints begin to suffer).
const RATED: f32 = 0.15;
/// First term of Graetz's series for a round channel: what a melt that slips in as a plug is still short of.
const GRAETZ: f32 = 0.819;
/// What a hot end melts when the file does not say, mm³/s (typical).
const MELTS: f32 = 15.0;
/// Pushing force at which the drive gear loses its grip or the motor its step, N (typical).
const GRIP: f32 = 60.0;
/// It slips from this share of that force on, and at all of it loses that much (estimated).
const LIGHT: f32 = 0.4;
const SLIP: f32 = 0.03;
/// Of what the gear cannot push at most this share is missing: below that it grinds and catches again (estimated).
const GRINDS: f32 = 0.6;
/// Radius of the flat face around the bore, in nozzle diameters (typical).
pub(crate) const FACE: f32 = 1.25;

/// The slow part of the line that pressure advance is tuned with, as a share of the usual flow (typical).
pub(crate) const SLOW: f32 = 0.2;

/// The channel from the drive gear to the tip.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hotend {
    /// Diameter of the bore, mm.
    pub bore: f32,
    /// Flow it is rated for, mm³/s.
    pub melts: f32,
    /// Melt inside, mm³.
    pub volume: f32,
    /// Length of the Bowden tube, mm; 0 for a direct drive.
    pub tube: f32,
    /// Length of the melt zone, mm, when the flow in the hot end is solved ([`channel`](crate::channel)); without it one temperature
    /// stands for all of the melt.
    pub solved: Option<f32>,
}

/// How one melt runs through a hot end while it is as warm as it is: `P = pressure·(Q/flow)^thins`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Channel {
    pub flow: f32,
    /// Pa.
    pub pressure: f32,
    pub thins: f32,
    /// What it stores per pressure, mm³/Pa.
    pub gives: f32,
    /// How warm the melt leaves, °C.
    pub exit_c: f32,
    /// Temperature and relative speed of rings of the bore of the same area, the middle first.
    pub rings: [[f32; 2]; RINGS],
}

impl Channel {
    /// Pressure at another flow, Pa.
    pub fn at(&self, flow: f32) -> f32 {
        self.pressure * (flow / self.flow).powf(self.thins)
    }

    /// The same channel with `[slow, usual]` Pa to push against at its end.
    pub fn against(&self, [slow, usual]: [f32; 2]) -> Channel {
        let pressure = self.pressure + usual;
        let thins = (pressure / (self.at(SLOW * self.flow) + slow)).ln() / (1.0 / SLOW).ln();
        Channel { pressure, thins: thins.clamp(0.2, 1.0), ..*self }
    }
}

/// How long the melt that leaves now was in the hot end. That, and not how fast it leaves, decides how warm it is: a slow
/// corner of a few milliseconds changes nothing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stay {
    /// Melt in the hot end, mm³.
    volume: f32,
    seconds: f32,
}

impl Stay {
    /// Melt that ran through at `flow` mm³/s.
    pub fn at(flow: f32, volume: f32) -> Self {
        Stay { volume, seconds: volume / flow }
    }

    /// `dt` seconds in which `out` mm³ left and as much came in cold.
    pub fn pass(&mut self, out: f32, dt: f32) {
        let new = out.max(0.0) / self.volume;
        let old = (-new).exp();
        self.seconds = if new > 1e-6 { self.seconds * old + dt / new * (1.0 - old) } else { self.seconds + dt };
    }

    /// The flow at which it came through, mm³/s.
    pub fn mean(&self) -> f32 {
        self.volume / self.seconds
    }

    /// As if it had come through at `flow`.
    pub fn renew(&mut self, flow: f32) {
        *self = Stay::at(flow, self.volume);
    }
}

/// The first number of a header entry, if it is a sensible one.
fn first(header: &Header, key: &str, least: f32) -> Option<f32> {
    header.pairs.get(key).and_then(|v| v.split(',').next()?.trim().parse().ok()).filter(|v: &f32| v.is_finite() && *v > least)
}

impl Hotend {
    /// The same hot end with the flow in it solved over a melt zone of `long` mm, or as long as its volume makes it.
    pub fn solve(self, long: Option<f32>) -> Self {
        let channel = std::f32::consts::FRAC_PI_4 * CHANNEL * CHANNEL;
        Hotend { solved: Some(long.unwrap_or((self.volume / channel).clamp(8.0, 60.0))), ..self }
    }

    /// The hot end the file describes.
    pub fn new(header: &Header, printer: &Printer) -> Self {
        let volume = first(header, "nozzle_volume", 5.0).unwrap_or(VOLUME).min(400.0);
        Hotend {
            bore: if header.nozzle_diameter > 0.05 { header.nozzle_diameter } else { 0.4 },
            melts: first(header, "filament_max_volumetric_speed", 1.0).unwrap_or(MELTS).min(60.0),
            volume,
            tube: printer.bowden_mm,
            solved: None,
        }
    }

    /// How warm the melt leaves the tip, °C: the faster it runs, the less time it has to get as warm as the nozzle. With
    /// the friction in the bore, which warms it a little.
    pub fn exit_c(&self, nozzle_c: f32, air_c: f32, flow: f32) -> f32 {
        let short = GRAETZ * (-(GRAETZ / RATED).ln() * self.melts / flow.max(1e-3)).exp();
        nozzle_c - (nozzle_c - air_c) * short
    }

    /// Pressure that drives `flow` mm³/s of a melt of `temp` °C, Pa.
    pub fn pressure(&self, material: &MaterialProps, temp: f32, flow: f32) -> f32 {
        let part = |d: f32, long: f32| 4.0 * long / d * wall(material, temp, 32.0 * flow / (std::f32::consts::PI * d.powi(3)));
        let cone = |k: usize| self.bore + (CHANNEL - self.bore).max(0.0) * (k as f32 + 0.5) / SLICES as f32;
        part(self.bore, BORE * self.bore) + (0..SLICES).map(|k| part(cone(k), CONE / SLICES as f32)).sum::<f32>()
    }

    /// What a pressure stores between the gear and the tip, mm³/Pa.
    pub fn gives(&self, material: &MaterialProps) -> f32 {
        // The filament cannot get out sideways, so even rubber gives no more than this.
        let stiff = (material.stiffness_gpa * 1e9).max(1.5e8);
        self.volume * SQUEEZED + FILAMENT * (DIRECT + self.tube) / stiff + self.tube * TUBE
    }

    /// The channel for a melt from a nozzle of `nozzle_c` that ran through at `mean` mm³/s, for flows from [`SLOW`] of `flow` up
    /// to it. How warm the melt is depends on the time it spent inside, not on how fast it leaves now.
    pub fn channel(&self, material: &MaterialProps, [nozzle_c, air_c]: [f32; 2], flow: f32, mean: f32) -> Channel {
        let flow = flow.max(0.05);
        if let Some(long_mm) = self.solved {
            let shape = Shape { channel_mm: CHANNEL.max(self.bore), long_mm, cone_mm: CONE, bore_mm: self.bore, land_mm: BORE * self.bore };
            let run = channel::melt(material, &shape, nozzle_c, air_c, mean);
            // Another flow than the one that warmed the melt needs another pressure, but finds the same temperatures.
            let [low, high] = [SLOW, 1.0].map(|f| self.pressure(material, run.exit_c, f * flow));
            let thins = ((high / low).ln() / (1.0 / SLOW).ln()).clamp(0.2, 1.0);
            let pressure = run.pressure * (flow / run.flow).powf(thins);
            let rings = std::array::from_fn(|k| [run.rings_c[k], run.rings_v[k]]);
            return Channel { flow, pressure, thins, gives: self.gives(material), exit_c: run.exit_c, rings };
        }
        let exit_c = self.exit_c(nozzle_c, air_c, mean);
        let [low, pressure] = [SLOW, 1.0].map(|f| self.pressure(material, exit_c, f * flow));
        let thins = ((pressure / low).ln() / (1.0 / SLOW).ln()).clamp(0.2, 1.0);
        Channel { flow, pressure, thins, gives: self.gives(material), exit_c, rings: [[exit_c, 1.0]; RINGS] }
    }

    /// Share of the flow that the gear loses against `pressure`.
    pub fn slips(&self, pressure: f32) -> f32 {
        // Pa on mm² is 10⁻⁶ N.
        let load = pressure * FILAMENT * 1e-6 / GRIP;
        (SLIP * ((load - LIGHT) / (1.0 - LIGHT)).max(0.0).powi(2)).min(GRINDS)
    }

    /// Filament that melts while the nozzle stands still swells and runs out by itself: the plastic for `seconds` of it,
    /// mm³, after a flow of `flow`. It had come in cold and gets as warm as the rest.
    pub fn swells(&self, material: &MaterialProps, flow: f32, seconds: f32) -> f32 {
        /// Growth of a plastic from the glass to the melt (typical).
        const GROWS: f32 = 0.08;
        let short = self.exit_c(1.0, 0.0, flow.max(0.05 * self.melts));
        let takes = 0.766 / (5.78 * spreads(material));
        GROWS * self.volume * (1.0 - short) * (1.0 - (-seconds.max(0.0) / takes).exp())
    }

    /// Thickness of a strand that comes out into the air, mm: the melt springs back a little sideways (Tanner).
    pub fn strand(&self, material: &MaterialProps, temp: f32, flow: f32) -> f32 {
        let rate = 32.0 * flow.max(0.05) / (std::f32::consts::PI * self.bore.powi(3));
        let springs = wall(material, temp, rate) / material.polymer.plateau_pa;
        self.bore * (0.13 + (1.0 + 0.5 * springs * springs).powf(1.0 / 6.0))
    }

    /// Pressure under the nozzle's face that spreads a line `wide` mm wide into a gap of `gap` mm, Pa: a film between plates.
    pub fn film(&self, material: &MaterialProps, temp: f32, flow: f32, wide: f32, gap: f32) -> f32 {
        // It spreads to both sides, and the way out is about half the line.
        let rate = 6.0 * 0.5 * flow / (2.0 * FACE * self.bore * gap * gap);
        2.0 * stress(material, temp, rate) * 0.5 * wide / gap
    }
}

/// The channels seen so far: many lines run alike.
#[derive(Default)]
pub(crate) struct Channels {
    known: HashMap<Runs, Channel>,
    /// The last one: mostly the next is the same.
    last: Option<(Runs, Channel)>,
}

/// What a flow through the hot end depends on: the filament, the temperatures, the usual flow, and the mean one in steps.
type Runs = (u8, [u32; 3], i32);

impl Channels {
    /// The channel of `hotend` for the usual `flow` of a melt that ran through at `mean`, within a few percent.
    pub fn get(&mut self, hotend: &Hotend, filament: u8, material: &MaterialProps, temps: [f32; 2], [flow, mean]: [f32; 2]) -> Channel {
        const FINE: f32 = 25.0;
        let step = (mean.max(0.05).ln() * FINE).round();
        let key = (filament, [temps[0], temps[1], flow].map(f32::to_bits), step as i32);
        if let Some((_, last)) = self.last.filter(|(k, _)| *k == key) {
            return last;
        }
        let channel = *self.known.entry(key).or_insert_with(|| hotend.channel(material, temps, flow, (step / FINE).exp()));
        self.last = Some((key, channel));
        channel
    }
}

/// How fast heat spreads in a plastic, mm²/s.
pub(crate) fn spreads(material: &MaterialProps) -> f32 {
    material.polymer.conducts / (material.density_g_cm3 * material.heat_capacity_j_gk)
}

fn stress(material: &MaterialProps, temp: f32, rate: f32) -> f32 {
    material.polymer.sheared(temp, material.set_temp_c, rate) * rate
}

/// Stress at the wall of a round channel, Pa, for the rate a melt that does not thin would have there: one that thins runs
/// faster along the wall (Rabinowitsch).
fn wall(material: &MaterialProps, temp: f32, rate: f32) -> f32 {
    let (low, high) = (stress(material, temp, 0.9 * rate), stress(material, temp, 1.1 * rate));
    let slope = ((high / low).ln() / (1.1f32 / 0.9).ln()).clamp(0.05, 1.0);
    stress(material, temp, rate * (3.0 * slope + 1.0) / (4.0 * slope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{ABS, PETG, PLA, TPU};
    use crate::polymer::Polymer;

    const V6: Hotend = Hotend { bore: 0.4, melts: 15.0, volume: 80.0, tube: 0.0, solved: None };

    #[test]
    fn a_tube_follows_hagen_and_poiseuille_and_the_power_law() {
        // A melt that never thins: ΔP = 128·η·L·Q/(π·D⁴).
        let water = MaterialProps { polymer: Polymer { tau_pa: 1e30, ..PLA.polymer }, ..PLA };
        let eta = 10f32.powf(crate::melt::viscosity(&water, 215.0));
        let rate = 32.0 * 5.0 / (std::f32::consts::PI * 0.064);
        let known = 128.0 * eta * 0.6 * 5.0 / (std::f32::consts::PI * 0.4f32.powi(4));
        assert!((4.0 * 0.6 / 0.4 * wall(&water, 215.0, rate) / known - 1.0).abs() < 1e-3);
        // Far up the curve η = k·γ^(n−1), so twice the flow needs 2ⁿ times the pressure.
        let (one, two) = (wall(&PLA, 215.0, 1e6), wall(&PLA, 215.0, 2e6));
        assert!((two / one - 2f32.powf(PLA.polymer.n)).abs() < 0.02, "{}", two / one);
    }

    #[test]
    fn pressures_and_lags_are_those_of_real_printers() {
        for (name, m, bar, ms) in [
            ("PLA", PLA, [15.0, 90.0], [8.0, 60.0]),
            ("PETG", PETG, [15.0, 90.0], [8.0, 70.0]),
            ("ABS", ABS, [8.0, 80.0], [5.0, 60.0]),
            ("TPU", TPU, [15.0, 100.0], [20.0, 300.0]),
        ] {
            let c = V6.channel(&m, [m.nozzle_c, 25.0], 8.0, 8.0);
            let lag = 1e3 * c.gives * c.pressure / 8.0;
            println!(
                "{name}: {:.0} bar at 8 mm³/s, power {:.2}, lag {lag:.0} ms, leaves at {:.0} °C, strand {:.2} mm, film {:.0} bar",
                c.pressure * 1e-5,
                c.thins,
                c.exit_c,
                V6.strand(&m, c.exit_c, 8.0),
                V6.film(&m, c.exit_c, 8.0, 0.45, 0.2) * 1e-5
            );
            assert!(c.pressure * 1e-5 > bar[0] && c.pressure * 1e-5 < bar[1] && lag > ms[0] && lag < ms[1], "{name}");
        }
        // Published pressure advance of Bowden drives: 0.3 to 1 s.
        let long = Hotend { tube: 450.0, ..V6 };
        let c = long.channel(&PLA, [215.0, 25.0], 5.0, 5.0);
        let lag = c.gives * c.pressure / 5.0;
        assert!(lag > 0.2 && lag < 1.0, "{lag}");
    }

    #[test]
    fn a_fast_or_cold_melt_needs_more_and_slips() {
        assert!(V6.exit_c(215.0, 25.0, 2.0) > 214.0 && V6.exit_c(215.0, 25.0, 15.0) < 190.0);
        let slips = |nozzle, flow| V6.slips(V6.channel(&PLA, [nozzle, 25.0], flow, flow).pressure);
        println!("slips: {:?}", [(215.0, 5.0), (215.0, 15.0), (215.0, 25.0), (185.0, 15.0), (185.0, 25.0)].map(|(t, q)| slips(t, q)));
        assert_eq!(slips(215.0, 5.0), 0.0);
        assert!(slips(185.0, 25.0) > slips(215.0, 25.0));
        assert!(slips(170.0, 40.0) > 0.03);
    }
}
