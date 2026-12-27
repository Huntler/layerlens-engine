//! The flow and the heat of the melt inside the hot end: a shear-thinning plastic that warms up on its way through the melt
//! zone, the cone and the bore.
//!
//! The flow is that of lubrication theory: at every station the pressure falls evenly over the cross-section, so the shear stress
//! is `τ(r) = r/2·(−dp/dz)`, the shear rate follows from the Cross-WLF law at the local temperature and the speed is its integral
//! from the wall, where the melt sticks. The heat is marched downstream, implicit across the radius: the plastic carries its
//! enthalpy along, conducts heat outwards and inwards and is warmed by its own shearing. The wall is at the nozzle's temperature
//! everywhere and the plastic enters at the feed temperature.
//!
//! The grid runs in `ξ = r/R(z)`. Where the profile changes, or the channel narrows, mass crosses from ring to ring; that
//! crossing is taken from the change of each ring's share of the flow and carries the enthalpy of the ring it comes from, so the
//! energy balance closes exactly.
//!
//! Left out: heat conducted along the channel (small unless the flow is tiny, and then the melt is as warm as the wall anyway),
//! the melting heat of crystals, the change of viscosity with pressure, and the elastic and stretching losses at the entry of
//! the cone (they need an extensional viscosity that is not known for filaments). The lubrication form is rough in a cone as
//! steep as a nozzle's.

use std::f64::consts::PI;

use crate::materials::MaterialProps;

/// Rings of the profile that leaves the tip, all of the same area.
pub(crate) const RINGS: usize = 8;

/// Rings of the radial grid.
const CELLS: usize = 28;
/// How much the radial grid crowds towards the wall: the faces are at `1 − (1 − i/N)^CROWD`.
const CROWD: f64 = 1.5;
/// Steps along the melt zone, the cone and the bore.
const STEPS: [usize; 3] = [36, 20, 16];
/// Viscosity of a plastic below its softening temperature, ln(Pa·s): 10¹² Pa·s, a glass (as in [`crate::polymer`]).
const GLASS: f64 = 12.0 * std::f64::consts::LN_10;

/// The channel from the cold filament to the tip: straight melt zone, cone, bore.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    /// Diameter of the melt zone, mm.
    pub channel_mm: f32,
    /// Heated length of the melt zone, mm.
    pub long_mm: f32,
    /// Length of the cone, mm.
    pub cone_mm: f32,
    /// Diameter of the bore, mm.
    pub bore_mm: f32,
    /// Length of the bore, mm.
    pub land_mm: f32,
}

/// A steady flow through it.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Melted {
    /// mm³/s, as cold filament volume.
    pub flow: f32,
    /// Pa, total from where the melt begins to the tip (exit pressure 0).
    pub pressure: f32,
    /// Mixing-cup (enthalpy-flux averaged) temperature at the tip, °C.
    pub exit_c: f32,
    /// Temperature of equal-area rings at the tip, centre first, averaged over what flows through each, °C.
    pub rings_c: [f32; RINGS],
    /// Their speed relative to the mean speed (area mean = 1).
    pub rings_v: [f32; RINGS],
    /// Heat made by shearing, W.
    pub friction_w: f32,
    /// Heat taken from the walls, W.
    pub heater_w: f32,
    /// Share of the bore's area at the tip that is colder than the softening temperature.
    pub cold: f32,
}

/// The flow of `flow` mm³/s of cold filament, fed at `feed_c`, through a hot end whose walls are at `nozzle_c`.
pub(crate) fn melt(material: &MaterialProps, shape: &Shape, nozzle_c: f32, feed_c: f32, flow: f32) -> Melted {
    solve(material, shape, [nozzle_c, feed_c], flow, 1)
}

/// One step along the channel. Lengths in m.
#[derive(Clone, Copy)]
struct Step {
    long: f64,
    /// The radius of a straight tube that loses as much pressure over this length as the narrowing piece does, for a melt
    /// that does not thin.
    radius: f64,
}

/// The steps from the inlet to the tip.
fn steps(shape: &Shape, fine: usize) -> Vec<Step> {
    let [wide, narrow] = [shape.channel_mm, shape.bore_mm].map(|d| 0.5e-3 * f64::from(d));
    let [long, cone, land] = [shape.long_mm, shape.cone_mm, shape.land_mm].map(|l| 1e-3 * f64::from(l.max(0.0)));
    let mut out = Vec::with_capacity(fine * STEPS.iter().sum::<usize>());
    // Short steps where the wall begins to warm the filament.
    straight(&mut out, long, wide, STEPS[0] * fine, 2.0);
    if cone > 0.0 {
        // Evenly in ln R: the pressure falls mostly at the narrow end.
        let n = STEPS[1] * fine;
        let at = |j: usize| wide * (narrow / wide).powf(j as f64 / n as f64);
        for j in 0..n {
            let (a, b) = (at(j), at(j + 1));
            let part = if (wide - narrow).abs() > 1e-9 { (a - b) / (wide - narrow) } else { 1.0 / n as f64 };
            let radius = (3.0 * (a * b).powi(3) / (a * a + a * b + b * b)).powf(0.25);
            out.push(Step { long: cone * part, radius });
        }
    }
    straight(&mut out, land, narrow, STEPS[2] * fine, 1.5);
    out
}

/// The steps of a straight piece, short at its beginning.
fn straight(out: &mut Vec<Step>, long: f64, radius: f64, n: usize, crowd: f64) {
    if long > 0.0 {
        let at = |j: usize| long * (j as f64 / n as f64).powf(crowd);
        out.extend((0..n).map(|j| Step { long: at(j + 1) - at(j), radius }));
    }
}

/// The rings of the radial grid, in `ξ = r/R`.
struct Grid {
    /// Area of each ring, as a share of the whole.
    area: Vec<f64>,
    /// Middle of each ring.
    middle: Vec<f64>,
    /// `ξₒ⁴ − ξᵢ⁴` of each ring.
    fourth: Vec<f64>,
    /// Heat through the inner face of each ring per length and kelvin, and at the end through the wall, W/(m·K).
    passes: Vec<f64>,
}

impl Grid {
    fn new(cells: usize, conducts: f64) -> Self {
        let face: Vec<f64> = (0..=cells).map(|i| 1.0 - (1.0 - i as f64 / cells as f64).powf(CROWD)).collect();
        let middle: Vec<f64> = face.windows(2).map(|f| 0.5 * (f[0] + f[1])).collect();
        let mut passes = vec![0.0; cells + 1];
        for i in 1..cells {
            passes[i] = 2.0 * PI * conducts * face[i] / (middle[i] - middle[i - 1]);
        }
        passes[cells] = 2.0 * PI * conducts / (1.0 - middle[cells - 1]);
        let area = face.windows(2).map(|f| f[1].powi(2) - f[0].powi(2)).collect();
        let fourth = face.windows(2).map(|f| f[1].powi(4) - f[0].powi(4)).collect();
        Grid { area, middle, fourth, passes }
    }
}

/// The shear rate under a stress, for the Cross law. With `u = ln(η₀·γ/τ*)` and `s = ln(τ/τ*)` the law `τ = η(γ)·γ` reads
/// `u − ln(1 + e^((1−n)·u)) = s`. The left side rises with a slope between n and 1 and is concave, so Newton's method always
/// arrives from the asymptote it starts on. Returns u and the slope there.
fn thinned(s: f64, n: f64) -> (f64, f64) {
    let m = 1.0 - n;
    let mut u = if s < 0.0 { s } else { s / n };
    let mut slope = 1.0;
    for _ in 0..20 {
        let grown = (m * u).min(500.0).exp();
        slope = 1.0 - m * grown / (1.0 + grown);
        let step = (u - grown.ln_1p() - s) / slope;
        u -= step;
        if step.abs() < 1e-3 {
            break;
        }
    }
    (u, slope)
}

/// The speed profile of one station.
struct Profile {
    /// `ln(η₀/τ*)` of each ring.
    stiff: Vec<f64>,
    /// Each ring's share of the flow.
    share: Vec<f64>,
    /// Heat made by shearing in each ring per length, W/m.
    heat: Vec<f64>,
    /// The part of the flow that each ring's shearing adds, m³/s.
    adds: Vec<f64>,
    /// `ln(−dp/dz)` in Pa/m and the radius it was found for, m: where the next search starts.
    last: Option<(f64, f64)>,
}

impl Profile {
    /// A plug: every part moves alike, as the cold filament does.
    fn plug(grid: &Grid) -> Self {
        let cells = grid.area.len();
        Profile { stiff: vec![0.0; cells], share: grid.area.clone(), heat: vec![0.0; cells], adds: vec![0.0; cells], last: None }
    }

    /// The viscosity of each ring at its temperature. The outermost one is sheared next to the wall, between its own
    /// temperature and that of the wall.
    fn warm(&mut self, material: &MaterialProps, temps: &[f64], wall: f64) {
        let tau = f64::from(material.polymer.tau_pa).ln();
        let outer = temps.len() - 1;
        for (i, (stiff, &temp)) in self.stiff.iter_mut().zip(temps).enumerate() {
            let temp = if i == outer { 0.5 * (temp + wall) } else { temp } as f32;
            let rest = f64::from(material.polymer.rest(temp, material.set_temp_c)) * std::f64::consts::LN_10;
            *stiff = if temp < material.set_temp_c { GLASS } else { rest } - tau;
        }
    }

    /// The flow that a pressure gradient drives, m³/s, and how its logarithm grows with that of the gradient.
    fn drive(&mut self, grid: &Grid, material: &MaterialProps, ln_g: f64, radius: f64) -> (f64, f64) {
        let n = f64::from(material.polymer.n);
        let stress = ln_g + (0.5 * radius / f64::from(material.polymer.tau_pa)).ln();
        let (mut flow, mut grows) = (0.0, 0.0);
        for i in 0..grid.area.len() {
            let (u, slope) = thinned(stress + grid.middle[i].ln(), n);
            let rate = (u - self.stiff[i]).exp();
            // Exact for a viscosity that is even across the ring: there the rate grows with r.
            self.adds[i] = 0.25 * PI * radius.powi(3) * rate * grid.fourth[i] / grid.middle[i];
            flow += self.adds[i];
            grows += self.adds[i] / slope;
        }
        (flow, grows / flow)
    }

    /// Finds the pressure gradient that drives `flow` m³/s and returns it, Pa/m; fills in the shares and the heat.
    /// `ln Q` is convex and rising in `ln(−dp/dz)`, so Newton's method finds it from anywhere.
    fn flow(&mut self, grid: &Grid, material: &MaterialProps, radius: f64, flow: f64) -> f64 {
        let mut ln_g = match self.last {
            Some((ln_g, last)) => ln_g + 3.0 * (last / radius).ln(),
            // As a melt at the wall's temperature that does not thin.
            None => (8.0 * flow / (PI * radius.powi(4))).ln() + self.stiff[grid.area.len() - 1] + f64::from(material.polymer.tau_pa).ln(),
        };
        let mut driven = 0.0;
        for _ in 0..40 {
            let (q, grows) = self.drive(grid, material, ln_g, radius);
            driven = q;
            let step = ((q / flow).ln() / grows).clamp(-10.0, 10.0);
            ln_g -= step;
            if step.abs() < 1e-4 {
                break;
            }
        }
        self.last = Some((ln_g, radius));
        self.shares(grid, radius, driven);
        let gradient = ln_g.exp();
        for (heat, adds) in self.heat.iter_mut().zip(&self.adds) {
            // τ·γ summed over the ring; together they are the gradient times the flow.
            *heat = gradient * adds * flow / driven;
        }
        gradient
    }

    /// Each ring's share of a flow of `total`, from the speeds: the integral of the shear rate from the wall inwards.
    fn shares(&mut self, grid: &Grid, radius: f64, total: f64) {
        let mut outer_speed = 0.0;
        for i in (0..grid.area.len()).rev() {
            // ∫ rate/r · r dr over the ring, and the ring's own part of the flow.
            let speeds = 2.0 * self.adds[i] / (PI * radius.powi(2) * grid.fourth[i]) * grid.area[i];
            self.share[i] = PI * radius.powi(2) * grid.area[i] * (outer_speed + 0.5 * speeds) / total;
            outer_speed += speeds;
        }
    }
}

/// The temperatures across one station and the heat they hold.
#[derive(Clone)]
struct Slice {
    /// °C.
    temps: Vec<f64>,
    /// J/g against the softening temperature.
    heat: Vec<f64>,
    /// Each ring's share of the flow that carries it.
    share: Vec<f64>,
}

/// What a step along the channel needs besides where it starts.
struct March<'a> {
    material: &'a MaterialProps,
    grid: &'a Grid,
    wall: f64,
    /// Mass flow, g/s.
    mass: f64,
    /// Scratch of the tridiagonal system.
    bands: Vec<[f64; 4]>,
}

impl March<'_> {
    /// The mixing-cup temperature.
    fn mean(&self, slice: &Slice) -> f32 {
        let heat: f64 = slice.heat.iter().zip(&slice.share).map(|(h, s)| h * s).sum();
        self.material.temp_of(heat as f32)
    }

    /// The slice `long` m further down: `share` is how the flow is spread there and `heat` what shearing makes, W/m. Implicit
    /// across the radius; Newton's method on the enthalpy.
    fn step(&mut self, from: &Slice, to: &mut Slice, long: f64, share: &[f64], heat: &[f64]) {
        to.temps.clone_from(&from.temps);
        to.share.clear();
        to.share.extend_from_slice(share);
        for _ in 0..12 {
            for (i, h) in to.heat.iter_mut().enumerate() {
                *h = f64::from(self.material.enthalpy(to.temps[i] as f32));
            }
            self.assemble(from, to, long, heat);
            let change = solve_bands(&mut self.bands);
            for (t, band) in to.temps.iter_mut().zip(&self.bands) {
                *t += band[3];
            }
            if change < 0.02 {
                break;
            }
        }
        for (h, &t) in to.heat.iter_mut().zip(&to.temps) {
            *h = f64::from(self.material.enthalpy(t as f32));
        }
    }

    /// The linear system for the change of the temperatures: what flows out of each ring less what comes into it, W.
    fn assemble(&mut self, from: &Slice, to: &Slice, long: f64, heat: &[f64]) {
        let cells = self.bands.len();
        let capacity = |i: usize| f64::from(self.material.heat_at(to.temps[i] as f32));
        for (i, band) in self.bands.iter_mut().enumerate() {
            let carried = self.mass * (to.share[i] * to.heat[i] - from.share[i] * from.heat[i]);
            let outer = if i + 1 < cells { to.temps[i + 1] } else { self.wall };
            let mut residual = carried + long * (self.grid.passes[i + 1] * (to.temps[i] - outer) - heat[i]);
            let mut diagonal = self.mass * to.share[i] * capacity(i) + long * self.grid.passes[i + 1];
            if i > 0 {
                residual += long * self.grid.passes[i] * (to.temps[i] - to.temps[i - 1]);
                diagonal += long * self.grid.passes[i];
            }
            *band = [0.0, diagonal, 0.0, -residual];
        }
        // Mass that crosses a face outwards: what the rings inside it lose of the flow.
        let mut across = 0.0;
        for i in 0..cells - 1 {
            across += from.share[i] - to.share[i];
            let gives = if across > 0.0 { i } else { i + 1 };
            let carried = self.mass * across * to.heat[gives];
            self.bands[i][3] -= carried;
            self.bands[i + 1][3] += carried;
            let slope = self.mass * across * capacity(gives);
            let conducted = long * self.grid.passes[i + 1];
            // Ring i loses it, ring i+1 gets it.
            if across > 0.0 {
                self.bands[i][1] += slope;
                self.bands[i + 1][0] = -slope - conducted;
                self.bands[i][2] = -conducted;
            } else {
                self.bands[i][2] = slope - conducted;
                self.bands[i + 1][1] -= slope;
                self.bands[i + 1][0] = -conducted;
            }
        }
    }
}

/// Solves a tridiagonal system of `[below, diagonal, above, right side]` rows in place; the answer is left in the right side.
/// Returns the largest of it.
fn solve_bands(bands: &mut [[f64; 4]]) -> f64 {
    for i in 1..bands.len() {
        let by = bands[i][0] / bands[i - 1][1];
        bands[i][1] -= by * bands[i - 1][2];
        bands[i][3] -= by * bands[i - 1][3];
    }
    let (mut next, mut most) = (0.0, 0.0f64);
    for band in bands.iter_mut().rev() {
        band[3] = (band[3] - band[2] * next) / band[1];
        next = band[3];
        most = most.max(next.abs());
    }
    most
}

/// [`melt`] on a grid `fine` times as dense.
fn solve(material: &MaterialProps, shape: &Shape, [nozzle_c, feed_c]: [f32; 2], flow: f32, fine: usize) -> Melted {
    let flow = if flow.is_finite() { flow.max(1e-4) } else { 1e-4 };
    let grid = Grid::new(CELLS * fine, f64::from(material.polymer.conducts));
    let cells = grid.area.len();
    let wall = f64::from(nozzle_c);
    // g/cm³ times mm³/s is mg/s.
    let mass = 1e-3 * f64::from(material.density_g_cm3 * flow);
    let mut march = March { material, grid: &grid, wall, mass, bands: vec![[0.0; 4]; cells] };
    let inlet = f64::from(material.enthalpy(feed_c));
    let mut here = Slice { temps: vec![f64::from(feed_c); cells], heat: vec![inlet; cells], share: grid.area.clone() };
    let mut next = here.clone();
    let mut profile = Profile::plug(&grid);
    let (mut pressure, mut friction, mut heater) = (0.0, 0.0, 0.0);
    for step in steps(shape, fine) {
        // The melt takes more room than the cold filament.
        let volume = 1e-9 * f64::from(flow * material.swollen(march.mean(&here)));
        // Where the temperatures will be, to find the viscosity of this step; then the step itself with the flow found there.
        march.step(&here, &mut next, step.long, &profile.share, &profile.heat);
        profile.warm(material, &next.temps, wall);
        pressure += step.long * profile.flow(&grid, material, step.radius, volume);
        march.step(&here, &mut next, step.long, &profile.share, &profile.heat);
        friction += step.long * profile.heat.iter().sum::<f64>();
        heater += step.long * grid.passes[cells] * (wall - next.temps[cells - 1]);
        std::mem::swap(&mut here, &mut next);
    }
    let [rings_c, rings_v] = rings(&grid, &here);
    let cold = here.temps.iter().zip(&grid.area).filter(|(t, _)| (**t as f32) < material.set_temp_c).map(|(_, a)| a).fold(0.0, |sum, a| sum + a);
    Melted {
        flow,
        pressure: pressure.min(f64::from(f32::MAX)) as f32,
        exit_c: march.mean(&here),
        rings_c,
        rings_v,
        friction_w: friction as f32,
        heater_w: heater as f32,
        cold: cold as f32,
    }
}

/// Temperature and relative speed of the rings of equal area.
fn rings(grid: &Grid, slice: &Slice) -> [[f32; RINGS]; 2] {
    let (mut share, mut warm) = ([0.0; RINGS], [0.0; RINGS]);
    let mut inside = 0.0;
    for (i, &area) in grid.area.iter().enumerate() {
        for (k, (share, warm)) in share.iter_mut().zip(&mut warm).enumerate() {
            let over = ((inside + area).min((k + 1) as f64 / RINGS as f64) - inside.max(k as f64 / RINGS as f64)).max(0.0);
            let part = slice.share[i] * over / area;
            *share += part;
            *warm += part * slice.temps[i];
        }
        inside += area;
    }
    [std::array::from_fn(|k| (warm[k] / share[k]) as f32), std::array::from_fn(|k| (share[k] * RINGS as f64) as f32)]
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::time::Instant;

    use super::*;
    use crate::materials::{ABS, BUILTIN, PETG, PLA, TPU};
    use crate::polymer::Polymer;

    /// A nozzle as most printers have it (typical).
    const V6: Shape = Shape { channel_mm: 2.0, long_mm: 10.0, cone_mm: 1.4, bore_mm: 0.4, land_mm: 0.6 };

    /// A plastic whose viscosity, heat capacity and volume do not change with the temperature, and which never sets.
    fn steady(tau_pa: f32, d1_pa_s: f32) -> MaterialProps {
        let polymer = Polymer { tau_pa, d1_pa_s, a1: 0.0, d2_c: 0.0, set_c: 0.0, cold_heat: 1.0, melt_expands: 0.0, ..PLA.polymer };
        MaterialProps { polymer, set_temp_c: 0.0, expansion_per_k: 0.0, ..PLA }
    }

    /// Only the named piece of a nozzle: melt zone, cone or bore.
    fn piece(which: usize) -> Shape {
        let only = |i: usize, long: f32| if which == i { long } else { 0.0 };
        Shape { long_mm: only(0, 10.0), cone_mm: only(1, 1.4), land_mm: only(2, 0.6), ..V6 }
    }

    #[test]
    fn an_isothermal_newtonian_melt_follows_hagen_and_poiseuille() {
        let m = steady(1e30, 100.0);
        let (eta, q) = (100.0, 1e-9);
        let tube = |long: f64, r: f64| 8.0 * eta * q * long / (PI * r.powi(4));
        let (a, b) = (1e-3f64, 0.2e-3f64);
        // ∫ dz/R⁴ over a cone whose radius goes evenly from a to b.
        let cone = 8.0 * eta * q / PI * 1.4e-3 * (a * a + a * b + b * b) / (3.0 * (a * b).powi(3));
        let known = [tube(10e-3, a), cone, tube(0.6e-3, b)];
        for (which, known) in known.into_iter().enumerate() {
            let p = f64::from(melt(&m, &piece(which), 215.0, 215.0, 1.0).pressure);
            println!("Hagen-Poiseuille, piece {which}: {p:.1} against {known:.1} Pa, error {:.2e}", p / known - 1.0);
            assert!((p / known - 1.0).abs() < 2e-3);
        }
        let whole = melt(&m, &V6, 215.0, 215.0, 1.0);
        let error = f64::from(whole.pressure) / known.iter().sum::<f64>() - 1.0;
        println!("Hagen-Poiseuille, whole: error {error:.2e}; rings_v {:?}", whole.rings_v);
        assert!(error.abs() < 2e-3);
        // A parabola: the speed over a ring of equal area is 2·(1 − ξ²) at its middle area.
        for (k, v) in whole.rings_v.into_iter().enumerate() {
            let known = 2.0 * (1.0 - (k as f32 + 0.5) / RINGS as f32);
            assert!((v - known).abs() < 0.01, "ring {k}: {v} against {known}");
        }
    }

    #[test]
    fn a_power_law_melt_follows_rabinowitsch() {
        // Far up the curve the Cross law is τ = τ*^(1−n)·η₀ⁿ·γⁿ.
        let (tau, eta) = (1e2f64, 1e9f64);
        let m = steady(tau as f32, eta as f32);
        let n = f64::from(m.polymer.n);
        let k = tau.powf(1.0 - n) * eta.powf(n);
        let shape = piece(2);
        let flows = [2.0f32, 8.0];
        let found = flows.map(|f| f64::from(melt(&m, &shape, 215.0, 215.0, f).pressure));
        for (flow, found) in flows.into_iter().zip(found) {
            let r = 0.2e-3f64;
            let rate = (3.0 * n + 1.0) / (4.0 * n) * 4.0 * f64::from(flow) * 1e-9 / (PI * r.powi(3));
            let known = 2.0 * k * rate.powf(n) * 0.6e-3 / r;
            println!("Rabinowitsch at {flow} mm³/s: {found:.0} against {known:.0} Pa, error {:.2e}", found / known - 1.0);
            assert!((found / known - 1.0).abs() < 0.01);
        }
        let exponent = (found[1] / found[0]).ln() / 4f64.ln();
        println!("power-law exponent {exponent:.4} against {n}");
        assert!((exponent - n).abs() < 0.003);
    }

    #[test]
    fn a_tube_warms_as_graetz_found() {
        let m = steady(1e30, 1.0);
        let alpha = f64::from(m.polymer.conducts) / (f64::from(m.density_g_cm3) * 1e3 * f64::from(m.heat_capacity_j_gk) * 1e3);
        let tube = Shape { channel_mm: 2.0, long_mm: 10.0, cone_mm: 0.0, bore_mm: 2.0, land_mm: 0.0 };
        // x* = α·L/(2·u·R²) = π·α·L/(2·Q).
        for x in [0.02f32, 0.05, 0.1, 0.2, 0.3] {
            let flow = (PI * alpha * 10e-3 / (2.0 * f64::from(x)) * 1e9) as f32;
            let known: f64 =
                [(0.8191, 7.313), (0.0975, 44.61), (0.0325, 113.9)].iter().map(|&(c, l): &(f64, f64)| c * (-l * f64::from(x)).exp()).sum();
            let found = f64::from(215.0 - melt(&m, &tube, 215.0, 25.0, flow).exit_c) / 190.0;
            println!("Graetz x* = {x}: {flow:.2} mm³/s, θ {found:.4} against {known:.4}, {:+.2} K", (known - found) * 190.0);
            // One percent of the temperature step; what is left is the length of the steps, so four times as many come much closer.
            assert!((found - known).abs() < 0.01, "x* = {x}");
            let fine = f64::from(215.0 - solve(&m, &tube, [215.0, 25.0], flow, 4).exit_c) / 190.0;
            println!("    four times as fine: {:+.2} K", (known - fine) * 190.0);
            assert!((fine - known).abs() < 0.002, "x* = {x}: {fine}");
        }
    }

    #[test]
    fn no_energy_gets_lost() {
        for (name, m) in BUILTIN {
            for flow in [1.0, 5.0, 15.0, 30.0] {
                let out = melt(&m, &V6, m.nozzle_c, 25.0, flow);
                let gained = 1e-3 * m.density_g_cm3 * flow * (m.enthalpy(out.exit_c) - m.enthalpy(25.0));
                let made = out.pressure * flow * m.swollen(out.exit_c) * 1e-9;
                let (balance, work) = ((out.heater_w + out.friction_w) / gained - 1.0, out.friction_w / made - 1.0);
                println!("{name} {flow}: gained {gained:.3} W, friction {:.3} W, balance {balance:+.2e}, p·Q {work:+.3}", out.friction_w);
                assert!(balance.abs() < 0.01, "{name} {flow}: {balance}");
                assert!(work.abs() < 0.05, "{name} {flow}: {work}");
                let mixed: f32 = out.rings_v.iter().zip(out.rings_c).map(|(v, t)| v * m.enthalpy(t) / RINGS as f32).sum();
                assert!((m.temp_of(mixed) - out.exit_c).abs() < 0.5);
                assert!((out.rings_v.iter().sum::<f32>() / RINGS as f32 - 1.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn a_finer_grid_changes_little() {
        for flow in [2.0, 5.0, 10.0, 20.0] {
            let [a, b] = [1, 4].map(|fine| solve(&PLA, &V6, [215.0, 25.0], flow, fine));
            let (p, t) = (a.pressure / b.pressure - 1.0, a.exit_c - b.exit_c);
            println!("grid at {flow} mm³/s: pressure {p:+.2e}, exit {t:+.3} K");
            assert!(p.abs() < 0.02 && t.abs() < 1.0, "{flow}: {p} {t}");
        }
    }

    #[test]
    fn faster_is_colder_and_harder_and_hotter_is_easier() {
        for (name, m) in [("PLA", PLA), ("PETG", PETG), ("ABS", ABS), ("TPU", TPU)] {
            let mut last: Option<Melted> = None;
            for flow in [2.0, 5.0, 10.0, 15.0, 20.0, 30.0] {
                let out = melt(&m, &V6, m.nozzle_c, 25.0, flow);
                let hot = melt(&m, &V6, m.nozzle_c + 20.0, 25.0, flow);
                println!(
                    "{name} {flow:>4} mm³/s: {:>6.1} bar, exit {:.1} °C, cold {:.2}; +20 K: {:>6.1} bar, exit {:.1} °C",
                    out.pressure * 1e-5,
                    out.exit_c,
                    out.cold,
                    hot.pressure * 1e-5,
                    hot.exit_c
                );
                assert!(hot.pressure < out.pressure && hot.exit_c > out.exit_c, "{name} {flow}");
                if let Some(last) = last {
                    assert!(out.pressure > last.pressure, "{name} {flow}");
                    assert!(out.exit_c < last.exit_c, "{name} {flow}");
                }
                last = Some(out);
            }
        }
    }

    #[test]
    fn every_nozzle_and_plastic_gives_numbers() {
        for (name, m) in BUILTIN {
            for bore in [0.1f32, 0.4, 1.2] {
                let shape = Shape { bore_mm: bore, land_mm: 1.5 * bore, ..V6 };
                for nozzle in [m.set_temp_c + 30.0, m.nozzle_c, 320.0] {
                    for flow in [0.05, 1.0, 10.0, 60.0] {
                        check(name, &m, &shape, nozzle, flow);
                    }
                }
            }
        }
    }

    fn check(name: &str, m: &MaterialProps, shape: &Shape, nozzle: f32, flow: f32) {
        let out = melt(m, shape, nozzle, 25.0, flow);
        let at = format!("{name} {} mm, {nozzle} °C, {flow} mm³/s: {out:?}", shape.bore_mm);
        let all = out.rings_c.iter().chain(&out.rings_v).chain([&out.pressure, &out.exit_c, &out.friction_w, &out.heater_w, &out.cold]);
        assert!(all.into_iter().all(|v| v.is_finite()), "{at}");
        assert!(out.pressure > 0.0 && out.friction_w >= 0.0 && (0.0..=1.0).contains(&out.cold), "{at}");
        // Not colder than it came, and not warmer than the wall and its own shearing can make it.
        let most = m.enthalpy(nozzle) + out.friction_w / (1e-3 * m.density_g_cm3 * flow);
        assert!(out.exit_c > 24.9 && m.enthalpy(out.exit_c) < most + 1.0, "{at}");
    }

    #[test]
    fn a_call_is_quick() {
        for flow in [0.5, 5.0, 30.0] {
            let start = Instant::now();
            for k in 0..200 {
                std::hint::black_box(melt(&PLA, &V6, 215.0, 25.0, flow + k as f32 * 1e-4));
            }
            println!("{:.3} ms per call at {flow} mm³/s", start.elapsed().as_secs_f64() * 1e3 / 200.0);
        }
    }
}

#[cfg(test)]
mod measured {
    use super::*;
    use crate::materials::{ABS, PLA};

    /// The melt zone of an E3D V6, which the measurements were made with, mm. ABS: Colón et al., Additive Manufacturing 2023, 73, 103700;
    /// PLA: read off a figure. ABS comes out a third too low: the melt is also stretched where the bore begins, which is left out.
    const V6: f32 = 20.0;

    #[test]
    fn pressures_and_exit_temperatures_are_near_the_measured_ones() {
        let shape = |bore: f32| Shape { channel_mm: 2.0, long_mm: V6, cone_mm: 2.0, bore_mm: bore, land_mm: 1.5 * bore };
        let mut off = Vec::new();
        for (name, material, set, rows) in [
            ("ABS", &ABS, 200.0, &[[0.9f32, 2.6], [2.5, 4.93], [4.1, 6.0], [7.0, 9.08], [10.0, 10.94]][..]),
            ("ABS", &ABS, 225.0, &[[0.9, 1.35], [5.0, 3.75], [10.0, 6.15]]),
            ("ABS", &ABS, 250.0, &[[0.9, 1.15], [2.5, 1.62], [7.0, 2.78], [10.0, 3.62]]),
            ("PLA", &PLA, 205.0, &[[1.0, 1.2], [2.0, 1.4], [2.9, 1.9], [4.2, 2.6], [6.6, 3.75]]),
        ] {
            for [flow, mpa] in rows {
                let m = melt(material, &shape(0.4), set, 25.0, *flow);
                println!("{name} {set} °C {flow:4.1} mm³/s: {:.2} MPa ({mpa}), leaves with {:.0} °C, cold {}", m.pressure * 1e-6, m.exit_c, m.cold);
                off.push((m.pressure * 1e-6 / mpa).ln());
                assert!(off.last().is_some_and(|o| o.abs() < 2f32.ln()), "{name} {set} °C {flow} mm³/s: {}", m.pressure);
                // Measured from outside: 222 to 226 °C at 225, 244 to 249 at 250, up to 10 mm³/s.
                assert!(m.exit_c > set - 14.0 && m.exit_c < set + 5.0, "{}", m.exit_c);
            }
        }
        let mean = off.iter().sum::<f32>() / off.len() as f32;
        println!(
            "mean factor {:.2}, spread {:.2}",
            mean.exp(),
            (off.iter().map(|o| (o - mean).powi(2)).sum::<f32>() / off.len() as f32).sqrt().exp()
        );
    }
}
