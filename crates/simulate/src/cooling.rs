//! What becomes of one line after the nozzle has laid it: it cools through its height into the plastic below and into the air,
//! its viscosity rises until it sets, its two faces weld onto what is below, and some plastics crystallise on the way.
//!
//! Heat flows in one dimension, through the height: the line in equal slices on slices of the plastic below that widen
//! downwards. Each slice keeps its heat content, so none is lost where the heat capacity steps. The steps in time are
//! implicit and grow with the time since the line was laid.

// Only the welding is used so far; the rest of what a line becomes waits for the stages that lay the lines.
#![allow(dead_code)]

use crate::materials::MaterialProps;

/// Layers of the melt film a line starts with, from the plastic below up.
pub(crate) const FILM: usize = 6;
/// Points of the cooling curve, and the first and the last of their times, s.
const POINTS: usize = 12;
const CURVE_S: [f32; 2] = [1e-3, 20.0];
/// The plastic below is followed down to here at least, mm: within [`CURVE_S`] the heat gets about 2 mm far.
const DEPTH: f32 = 4.0;
/// A line that has not set by now is taken never to do so, s.
const LONGEST_S: f32 = 600.0;
/// Steps after a change at a face that are fully implicit, to damp the jump, and the weight of the new temperature after
/// them: a little over a half, second order in time but for this.
const DAMPED: u32 = 6;
const WEIGHT: f32 = 0.55;

/// A line as the nozzle leaves it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fresh {
    /// Temperature of the layers of the melt, from the bottom up, °C.
    pub film_c: [f32; FILM],
    /// Temperature of the plastic below, °C.
    pub below_c: f32,
    pub height_mm: f32,
    pub width_mm: f32,
    pub air_c: f32,
    /// Heat lost at the free top, W/(m²·K).
    pub top_w: f32,
    /// The same at the free sides, averaged over both: 0 where a neighbour touches.
    pub side_w: f32,
    /// Time until the next layer covers it, infinite if never, s. From then on nothing goes off at the top.
    pub buried_s: f32,
}

/// What becomes of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cooled {
    /// Healing degree of the seam below, 0 to 1: `min(1, (∫dt/t_rep(T_seam))^(1/4))`.
    pub bond: f32,
    /// Temperature of the seam right after contact, °C.
    pub seam_c: f32,
    /// Time until the mean temperature of the line is below the softening temperature, s; infinite if it never is.
    pub sets_s: f32,
    /// `∫dt/η₀(T_top)` until then, 1/Pa: how far surface tension can smooth the top before it sets.
    pub levels: f32,
    /// Where strain begins to freeze in, °C: the mean temperature from which on the line has only one relaxation time left,
    /// `∫dt/t_rep = 1` over the rest of its cooling. For smooth cooling that is where the Deborah number
    /// `|dT/dt|·|d ln t_rep/dT|·t_rep` is 1; unlike it, this is not thrown off by the jump at contact. The softening
    /// temperature for a line that never sets.
    pub relaxes_c: f32,
    /// Share of what can crystallise that has done so when the line has set.
    pub crystals: f32,
    /// Time, s, mean temperature of the line and temperature of the seam, °C, at log-spaced times.
    pub curve: [(f32, f32, f32); POINTS],
}

/// How finely a line is followed.
#[derive(Clone, Copy)]
struct Fine {
    /// Slices per layer of the film.
    slices: usize,
    /// Each slice below is this much thicker than the one above it.
    widens: f32,
    /// The first step, s, and each later one as a share of the time since the last change.
    first_s: f32,
    share: f32,
    /// Plastic below; without it the bottom of the line lets no heat through.
    below: bool,
}

const FINE: Fine = Fine { slices: 2, widens: 1.35, first_s: 2e-4, share: 0.04, below: true };

/// One slice, and the plain numbers of a step.
#[derive(Clone, Copy, Default)]
struct Slice {
    thick_mm: f32,
    /// Mass under a square metre, g/m².
    mass: f32,
    /// Conductance to the slice below, or from the lowest to the plastic held at its temperature, W/(m²·K).
    down: f32,
    temp: f32,
    /// Heat in a gram, J/g ([`MaterialProps::enthalpy`]).
    heat: f32,
    crystals: f32,
    /// Scratch of the solver.
    upper: f32,
    change: f32,
}

/// The line and what is below it, from the top down.
struct Column<'a> {
    material: &'a MaterialProps,
    line: &'a Fresh,
    slices: Vec<Slice>,
    /// Slices of the line.
    own: usize,
}

impl<'a> Column<'a> {
    fn new(material: &'a MaterialProps, line: &'a Fresh, fine: &Fine) -> Self {
        let own = FILM * fine.slices;
        let thin = line.height_mm.max(0.02) / own as f32;
        let k = material.polymer.conducts;
        let slice = |thick_mm: f32, temp: f32| Slice {
            thick_mm,
            mass: material.density_g_cm3 * thick_mm * 1e3,
            temp,
            heat: material.enthalpy(temp),
            ..Slice::default()
        };
        let mut slices = Vec::with_capacity(own + 40);
        slices.extend((0..own).map(|i| slice(thin, line.film_c[FILM - 1 - i / fine.slices])));
        let (mut thick, mut depth) = (thin, 0.0);
        while fine.below && depth < DEPTH {
            slices.push(slice(thick, line.below_c));
            depth += thick;
            thick *= fine.widens;
        }
        for i in 0..slices.len() {
            let next = slices.get(i + 1).map(|s| s.thick_mm);
            let across = next.map_or_else(|| if fine.below { 0.5 * slices[i].thick_mm } else { f32::INFINITY }, |n| 0.5 * (slices[i].thick_mm + n));
            slices[i].down = k / (across * 1e-3);
        }
        Column { material, line, slices, own }
    }

    /// From the top slice into the air through its upper half, W/(m²·K).
    fn top(&self, top_w: f32) -> f32 {
        if top_w <= 0.0 {
            return 0.0;
        }
        1.0 / (0.5e-3 * self.slices[0].thick_mm / self.material.polymer.conducts + 1.0 / top_w)
    }

    /// Conducts and loses heat for `dt` seconds. `weight`: of the new temperatures against the old, 0.5 to 1.
    fn step(&mut self, dt: f32, weight: f32, top_w: f32) {
        let (air, below) = (self.line.air_c, self.line.below_c);
        let top = self.top(top_w);
        // Both sides, per slice: its thickness over half the width of the line.
        let sides = 2.0 * self.line.side_w.max(0.0) / self.line.width_mm.max(0.05);
        let count = self.slices.len();
        let (mut above, mut above_temp, mut upper, mut change) = (0.0, 0.0, 0.0, 0.0);
        for i in 0..count {
            let next = if i + 1 < count { self.slices[i + 1].temp } else { below };
            let s = &mut self.slices[i];
            let off = if i < self.own { sides * s.thick_mm } else { 0.0 } + if i == 0 { top } else { 0.0 };
            let flows = above * (above_temp - s.temp) + s.down * (next - s.temp) + off * (air - s.temp);
            // Thomas' way through the three diagonals.
            let lower = -weight * above;
            let pivot = s.mass * self.material.heat_at(s.temp) / dt + weight * (above + s.down + off) - lower * upper;
            upper = -weight * s.down / pivot;
            change = (flows - lower * change) / pivot;
            (s.upper, s.change) = (upper, change);
            (above, above_temp) = (s.down, s.temp);
        }
        let mut deeper = 0.0;
        for s in self.slices.iter_mut().rev() {
            deeper = s.change - s.upper * deeper;
            s.heat += self.material.heat_at(s.temp) * deeper;
            s.temp = self.material.temp_of(s.heat);
        }
    }

    /// Crystals grow in the line, and warm it.
    fn crystallise(&mut self, dt: f32) {
        let Some(c) = self.material.polymer.crystals else { return };
        for s in &mut self.slices[..self.own] {
            let new = c.grow(s.crystals, s.temp, self.material.set_temp_c, dt);
            if new > s.crystals {
                s.heat += c.most * c.heat_j_g * (new - s.crystals);
                s.temp = self.material.temp_of(s.heat);
                s.crystals = new;
            }
        }
    }

    /// Mean temperature of the line, °C, and share that has crystallised.
    fn means(&self) -> [f32; 2] {
        let sum = self.slices[..self.own].iter().fold([0.0; 2], |a, s| [a[0] + s.temp, a[1] + s.crystals]);
        sum.map(|v| v / self.own as f32)
    }

    /// What is seen of the line now: its mean, its seam and its top surface, °C.
    fn seen(&self, top_w: f32) -> Seen {
        let last = &self.slices[self.own - 1];
        // Where the two half slices meet: each counts by the other's thickness.
        let seam = self.slices.get(self.own).map_or(last.temp, |b| (last.temp * b.thick_mm + b.temp * last.thick_mm) / (last.thick_mm + b.thick_mm));
        let first = &self.slices[0];
        let drop = if top_w > 0.0 { self.top(top_w) / top_w } else { 0.0 };
        let surface = self.line.air_c + (first.temp - self.line.air_c) * if top_w > 0.0 { drop } else { 1.0 };
        Seen { mean: self.means()[0], seam, surface }
    }
}

#[derive(Clone, Copy)]
struct Seen {
    mean: f32,
    seam: f32,
    surface: f32,
}

/// Temperature of two bodies of one plastic the moment they touch, °C: each pulls by its effusivity, `√(k·ρ·c)`, with `c` the
/// mean capacity between where it is and where it goes.
fn contact(material: &MaterialProps, a: f32, b: f32) -> f32 {
    let mut at = 0.5 * (a + b);
    if (a - b).abs() < 0.1 {
        return at;
    }
    for _ in 0..4 {
        let pull = |t: f32| ((material.enthalpy(t) - material.enthalpy(at)) / (t - at)).max(0.0).sqrt();
        let (of_a, of_b) = (pull(a), pull(b));
        at = (of_a * a + of_b * b) / (of_a + of_b);
    }
    at
}

/// What the integrals and marks of one line have come to.
struct Marks {
    healed: f32,
    levels: f32,
    sets_s: f32,
    crystals: f32,
    /// After every step: relaxation times passed so far, and the mean temperature.
    relaxed: Vec<(f32, f32)>,
}

impl Marks {
    /// Takes in the step from `was` to `is`, which ended at `t` and took `dt`.
    fn take(&mut self, column: &Column, [was, is]: [Seen; 2], t: f32, dt: f32) {
        let (material, set) = (column.material, column.material.set_temp_c);
        let polymer = &material.polymer;
        self.healed += 0.5 * dt * (polymer.heals(was.seam, set) + polymer.heals(is.seam, set));
        let passed = self.relaxed.last().map_or(0.0, |r| r.0);
        self.relaxed.push((
            passed + 0.5 * dt * (1.0 / polymer.reptation_s(was.mean.max(set), set) + 1.0 / polymer.reptation_s(is.mean.max(set), set)),
            is.mean,
        ));
        if self.sets_s < f32::INFINITY {
            return;
        }
        let runs = |temp: f32| if temp > set { 10f32.powf(-polymer.rest(temp, set)) } else { 0.0 };
        let mut part = 1.0;
        if is.mean < set {
            part = ((was.mean - set) / (was.mean - is.mean).max(1e-6)).clamp(0.0, 1.0);
            self.sets_s = t - dt * (1.0 - part);
            self.crystals = column.means()[1];
        }
        self.levels += 0.5 * part * dt * (runs(was.surface) + runs(is.surface));
    }

    /// See [`Cooled::relaxes_c`]. `from`: the mean temperature at the start.
    fn relaxes_c(&self, from: f32, set_c: f32) -> f32 {
        if self.sets_s == f32::INFINITY {
            return set_c;
        }
        let left = self.relaxed.last().map_or(0.0, |r| r.0) - 1.0;
        let k = self.relaxed.partition_point(|r| r.0 < left);
        let (before, at) = (k.checked_sub(1).map_or((0.0, from), |j| self.relaxed[j]), self.relaxed.get(k).copied().unwrap_or((0.0, from)));
        let part = ((left - before.0) / (at.0 - before.0).max(1e-9)).clamp(0.0, 1.0);
        (before.1 + (at.1 - before.1) * part).max(set_c)
    }
}

/// Follows a line from the moment it is laid until it has set and its seam has, too.
pub(crate) fn cool(material: &MaterialProps, line: &Fresh) -> Cooled {
    follow(material, line, &FINE)
}

fn follow(material: &MaterialProps, line: &Fresh, fine: &Fine) -> Cooled {
    let mut column = Column::new(material, line, fine);
    let set = material.set_temp_c;
    let seam_c = if fine.below { contact(material, line.film_c[0], line.below_c) } else { line.film_c[0] };
    let top_at = |t: f32| if t < line.buried_s { line.top_w.max(0.0) } else { 0.0 };
    let mut was = column.seen(top_at(0.0));
    let mut marks =
        Marks { healed: 0.0, levels: 0.0, sets_s: if was.mean < set { 0.0 } else { f32::INFINITY }, crystals: 0.0, relaxed: Vec::with_capacity(400) };
    let start_c = was.mean;
    let ratio = (CURVE_S[1] / CURVE_S[0]).powf(1.0 / (POINTS - 1) as f32);
    let mut curve: [(f32, f32, f32); POINTS] = std::array::from_fn(|k| (CURVE_S[0] * ratio.powi(k as i32), 0.0, 0.0));
    let (mut t, mut since, mut steps, mut point) = (0.0f32, 0.0f32, 0u32, 0);
    // The curve is done, and nothing more will happen to the seam or the line.
    let done = |point: usize, m: &Marks, seam: f32, t: f32| point == POINTS && (t >= LONGEST_S || m.sets_s < t && (seam <= set || m.healed >= 1.0));
    while !done(point, &marks, was.seam, t) {
        let mut dt = fine.first_s.max(fine.share * since);
        let covers = t < line.buried_s && t + dt >= line.buried_s;
        if covers {
            dt = line.buried_s - t;
        }
        let top_w = top_at(t);
        column.step(dt, if steps < DAMPED { 1.0 } else { WEIGHT }, top_w);
        column.crystallise(dt);
        t = if covers { line.buried_s } else { t + dt };
        (since, steps) = if covers { (0.0, 0) } else { (since + dt, steps + 1) };
        let is = column.seen(top_w);
        marks.take(&column, [was, is], t, dt);
        // The last time may be missed by rounding.
        while point < POINTS && curve[point].0 <= t * 1.000_01 {
            let part = (1.0 - (t - curve[point].0) / dt).clamp(0.0, 1.0);
            curve[point] = (curve[point].0, was.mean + (is.mean - was.mean) * part, was.seam + (is.seam - was.seam) * part);
            point += 1;
        }
        was = is;
    }
    Cooled {
        bond: marks.healed.min(1.0).powf(0.25),
        seam_c,
        sets_s: marks.sets_s,
        levels: marks.levels,
        relaxes_c: marks.relaxes_c(start_c, set),
        crystals: if marks.sets_s < f32::INFINITY { marks.crystals } else { column.means()[1] },
        curve,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{ABS, PA, PETG, PLA, PP};

    /// A plastic with one heat capacity, so that the known solutions hold.
    const EVEN: MaterialProps = MaterialProps { polymer: crate::polymer::Polymer { cold_heat: 1.0, crystals: None, ..PLA.polymer }, ..PLA };

    fn fresh(melt: f32, below: f32, height: f32, top_w: f32) -> Fresh {
        Fresh { film_c: [melt; FILM], below_c: below, height_mm: height, width_mm: 0.6, air_c: 25.0, top_w, side_w: 0.0, buried_s: f32::INFINITY }
    }

    /// Far finer in space and time than [`FINE`].
    const EXACT: Fine = Fine { slices: 8, widens: 1.1, first_s: 2e-5, share: 0.005, below: true };

    /// The error function (Abramowitz and Stegun 7.1.26).
    fn erf(x: f32) -> f32 {
        let t = 1.0 / (1.0 + 0.3275911 * x.abs());
        let poly = t * (0.254_829_6 + t * (-0.284_496_72 + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4))));
        (1.0 - poly * (-x * x).exp()).copysign(x)
    }

    #[test]
    fn two_half_spaces_meet_in_the_middle() {
        // 3 mm of melt on plastic: for a second neither the top nor the bottom is felt.
        let line = fresh(220.0, 60.0, 3.0, 0.0);
        let cooled = follow(&EVEN, &line, &EXACT);
        assert!((cooled.seam_c - 140.0).abs() < 0.01);
        let mut worst = 0.0f32;
        for (t, _, seam) in cooled.curve.iter().filter(|c| c.0 < 1.0) {
            worst = worst.max((seam - 140.0).abs());
            assert!((seam - 140.0).abs() < 0.3, "{seam} at {t}");
        }
        let mut column = Column::new(&EVEN, &line, &EXACT);
        let (mut t, dt) = (0.0, 0.002);
        for step in 0..500 {
            column.step(dt, if step < DAMPED { 1.0 } else { WEIGHT }, 0.0);
            t += dt;
        }
        let long = (4.0 * crate::nozzle::spreads(&EVEN) * t).sqrt();
        let mut deep = -line.height_mm;
        for s in &column.slices {
            let middle = deep + 0.5 * s.thick_mm;
            deep += s.thick_mm;
            if middle.abs() < 1.0 {
                let known = 140.0 - 80.0 * erf(middle / long);
                assert!((s.temp - known).abs() < 1.0, "{middle} mm: {} instead of {known}", s.temp);
            }
        }
        println!("seam off the contact temperature by at most {worst:.3} K");
        // With the step in the heat capacity, the colder and lighter side gives way.
        let seam = contact(&PLA, 220.0, 25.0);
        assert!(seam > 122.5 && seam < 135.0, "{seam}");
    }

    /// Mean and bottom temperature, as shares of the start, of a slab that loses heat at one face only, `biot = h·L/k`, after
    /// the Fourier number `fo = a·t/L²` (series solution, Carslaw and Jaeger).
    fn slab(biot: f64, fo: f64) -> [f64; 2] {
        let mut sum = [0.0; 2];
        for n in 0..40 {
            // λ·tan λ = Bi has one root in every half period.
            let (mut low, mut high) = (n as f64 * std::f64::consts::PI, (n as f64 + 0.5) * std::f64::consts::PI);
            for _ in 0..60 {
                let mid = 0.5 * (low + high);
                if mid * mid.tan() > biot { high = mid } else { low = mid }
            }
            let l = 0.5 * (low + high);
            let c = 4.0 * l.sin() / (2.0 * l + (2.0 * l).sin()) * (-l * l * fo).exp();
            sum[0] += c * l.sin() / l;
            sum[1] += c;
        }
        sum
    }

    #[test]
    fn a_slab_cools_like_the_series_and_a_thin_one_like_a_lump() {
        let alone = Fine { below: false, ..FINE };
        let height = 0.3;
        let spread = crate::nozzle::spreads(&EVEN);
        let biot = 1.0;
        let top_w = biot * EVEN.polymer.conducts / (height * 1e-3);
        let cooled = follow(&EVEN, &fresh(225.0, 25.0, height, top_w), &alone);
        let mut worst = 0.0f64;
        for (t, mean, bottom) in cooled.curve.iter().filter(|c| c.0 > 0.05) {
            let known = slab(f64::from(biot), f64::from(spread * t / (height * height))).map(|v| 25.0 + 200.0 * v);
            for (got, known) in [*mean, *bottom].into_iter().zip(known) {
                worst = worst.max((f64::from(got) - known).abs());
            }
        }
        println!("slab with Bi 1: off by at most {worst:.2} K of 200 K");
        assert!(worst < 1.5, "{worst}");
        // Losses at the sides only: nothing flows through the height, so it is a lump with one time.
        let line = Fresh { side_w: 30.0, ..fresh(225.0, 25.0, height, 0.0) };
        let tau = EVEN.density_g_cm3 * EVEN.heat_capacity_j_gk * line.width_mm * 1e3 / (2.0 * line.side_w);
        let cooled = follow(&EVEN, &line, &alone);
        let worst = cooled.curve.iter().map(|(t, mean, _)| (mean - (25.0 + 200.0 * (-t / tau).exp())).abs()).fold(0.0, f32::max);
        let sets = tau * (200.0f32 / 35.0).ln();
        println!("lump of {tau:.2} s: off by at most {worst:.2} K, sets after {:.3} s instead of {sets:.3} s", cooled.sets_s);
        assert!(worst < 0.5 && (cooled.sets_s / sets - 1.0).abs() < 0.005, "{worst}, {}", cooled.sets_s);
    }

    #[test]
    fn heat_is_kept_while_the_capacity_steps() {
        // Nothing goes off, and in 3 s nothing reaches the depth; melt and plastic below cross the softening range.
        for material in [PLA, ABS, PETG] {
            let line = fresh(material.nozzle_c, 25.0, 0.3, 0.0);
            let mut column = Column::new(&material, &line, &FINE);
            let heat = |c: &Column| c.slices.iter().map(|s| f64::from(s.mass * material.enthalpy(s.temp))).sum::<f64>();
            let given = |c: &Column| c.slices[..c.own].iter().map(|s| f64::from(s.mass * material.enthalpy(s.temp))).sum::<f64>();
            let (before, own) = (heat(&column), given(&column));
            let mut t: f32 = 0.0;
            while t < 3.0 {
                let dt = 2e-4f32.max(0.04 * t);
                column.step(dt, WEIGHT, 0.0);
                t += dt;
            }
            let off = (heat(&column) - before).abs() / (own - given(&column));
            println!("set at {} °C: {:.4} % of the heat that moved is lost", material.set_temp_c, 100.0 * off);
            assert!(off < 1e-3, "{off}");
        }
    }

    /// Cases whose seam welds only partly, so that the bond shows errors.
    fn cases() -> [(&'static str, MaterialProps, Fresh); 6] {
        let line = |melt: f32, below: f32, height: f32| Fresh { side_w: 30.0, ..fresh(melt, below, height, 40.0) };
        [
            ("PLA 210 on 25", PLA, line(210.0, 25.0, 0.2)),
            ("PLA 190 on 60", PLA, line(190.0, 60.0, 0.1)),
            ("ABS 220 on 60", ABS, line(220.0, 60.0, 0.3)),
            ("ABS 220 on 90", ABS, line(220.0, 90.0, 0.3)),
            ("PETG 240 on 40", PETG, line(240.0, 40.0, 0.6)),
            ("PP 230 on 40", PP, line(230.0, 40.0, 0.2)),
        ]
    }

    #[test]
    fn finer_slices_and_steps_change_little() {
        for (name, material, line) in cases() {
            let (got, exact) = (cool(&material, &line), follow(&material, &line, &EXACT));
            let off = |a: f32, b: f32| if a == b { 0.0 } else { 100.0 * (a / b - 1.0).abs() };
            println!(
                "{name}: bond {:.4} ({:.2} %), sets {:.3} s ({:.2} %), levels {:.3e} ({:.2} %), relaxes {:.1} °C ({:+.1} K), crystals {:.3}",
                got.bond,
                off(got.bond, exact.bond),
                got.sets_s,
                off(got.sets_s, exact.sets_s),
                got.levels,
                off(got.levels, exact.levels),
                got.relaxes_c,
                got.relaxes_c - exact.relaxes_c,
                got.crystals,
            );
            assert!(off(got.bond, exact.bond) < 2.0 && off(got.sets_s, exact.sets_s) < 2.0, "{name}");
        }
    }

    #[test]
    fn warmth_below_welds_and_cover_keeps_warm() {
        for material in [PLA, ABS] {
            let on = |below: f32| cool(&material, &fresh(material.nozzle_c - 20.0, below, 0.2, 40.0));
            let found = [25.0, 45.0, 65.0, 85.0].map(on);
            println!("set at {} °C: bond {:.3?}, sets {:.2?} s", material.set_temp_c, found.map(|c| c.bond), found.map(|c| c.sets_s));
            assert!(found.windows(2).all(|w| w[1].bond >= w[0].bond && w[1].seam_c > w[0].seam_c && w[1].sets_s >= w[0].sets_s));
            assert!(found[3].bond > found[0].bond && found[0].levels > 0.0);
            assert!(found[0].relaxes_c > material.set_temp_c && found[0].relaxes_c < material.nozzle_c);
        }
        let open = fresh(220.0, 60.0, 0.3, 100.0);
        let covered = Fresh { buried_s: 0.2, ..open };
        assert!(cool(&ABS, &covered).sets_s > 1.05 * cool(&ABS, &open).sets_s);
        // On a plate above the softening temperature it never sets, and welds fully.
        let never = cool(&PLA, &fresh(210.0, 80.0, 0.2, 0.0));
        assert!(never.sets_s == f32::INFINITY && never.bond == 1.0, "{never:?}");
        // Nylon crystallises on the way down.
        assert!(cool(&PA, &fresh(260.0, 100.0, 0.3, 30.0)).crystals > 0.1);
    }

    #[test]
    fn abs_on_a_plate() {
        for below in [60.0, 90.0] {
            let line = fresh(220.0, below, 0.3, 30.0);
            let c = cool(&ABS, &line);
            println!("ABS 220 °C on {below} °C, 0.3 × 0.6 mm, air 25 °C, top 30 W/(m²·K):");
            println!(
                "  seam {:.1} °C, bond {:.3}, sets {:.3} s, levels {:.3e} 1/Pa, relaxes {:.1} °C, crystals {}",
                c.seam_c, c.bond, c.sets_s, c.levels, c.relaxes_c, c.crystals
            );
            println!("      time s   mean °C   seam °C");
            c.curve.iter().for_each(|(t, mean, seam)| println!("  {t:10.4} {mean:9.1} {seam:9.1}"));
            assert!(c.curve.windows(2).all(|w| w[1].1 <= w[0].1) && c.curve[11].0 > 19.9);
        }
    }

    #[test]
    #[ignore = "a timing, for release builds"]
    fn time_per_call() {
        let cases = cases();
        let start = std::time::Instant::now();
        let n = 2000;
        for k in 0..n {
            for (_, material, line) in &cases {
                let line = Fresh { below_c: line.below_c + 1e-3 * k as f32, ..*line };
                std::hint::black_box(cool(material, &line));
            }
        }
        println!("{:.0} µs per call", start.elapsed().as_secs_f64() * 1e6 / f64::from(n * cases.len() as i32));
        for (name, material, line) in &cases {
            let start = std::time::Instant::now();
            (0..n).for_each(|_| {
                std::hint::black_box(cool(material, std::hint::black_box(line)));
            });
            println!("  {name}: {:.0} µs", start.elapsed().as_secs_f64() * 1e6 / f64::from(n));
        }
    }
}

#[cfg(test)]
mod measured {
    use super::*;
    use crate::materials::ABS;

    /// Temperature of the seam or of the mean at `t` s, between the points of the curve.
    fn at(c: &Cooled, t: f32, seam: bool) -> f32 {
        let v = |p: &(f32, f32, f32)| if seam { p.2 } else { p.1 };
        let k = c.curve.iter().position(|p| p.0 >= t).unwrap_or(POINTS - 1).max(1);
        let (a, b) = (&c.curve[k - 1], &c.curve[k]);
        v(a) + (v(b) - v(a)) * ((t / a.0).ln() / (b.0 / a.0).ln()).clamp(0.0, 1.0)
    }

    /// Seppala and Migler, Additive Manufacturing 2016, 12, 71: a wall of ABS one line thick, seen from the side by an infrared
    /// camera. Nozzle 230 °C, plate 110 °C, lines of 0.4 by 0.3 mm.
    #[test]
    fn a_wall_of_abs_cools_as_seen_by_the_camera() {
        // The head that comes by stirs the air: more than the 25 W/(m²·K) of still air, fitted here.
        let w = 60.0;
        let line =
            Fresh { film_c: [205.0; FILM], below_c: 91.0, height_mm: 0.3, width_mm: 0.4, air_c: 30.0, top_w: w, side_w: w, buried_s: f32::INFINITY };
        let c = cool(&ABS, &line);
        for (t, seam, own) in
            [(0.1, 147.0, 187.0), (0.2, 141.0, 171.0), (0.5, 129.0, 141.0), (1.0, 117.0, 120.0), (2.0, 105.0, 105.0), (3.0, 98.0, 98.0)]
        {
            let (s, l) = (at(&c, t, true), at(&c, t, false));
            println!("{t} s: seam {s:.0} °C ({seam}), line {l:.0} °C ({own})");
            assert!((s - seam).abs() < 13.0 && (l - own).abs() < 13.0, "after {t} s: {s} and {l}");
        }
    }
}
