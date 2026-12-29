//! Heat in the whole part: a grid that fills as the plastic is laid. Heat flows between full cells, goes off at every free
//! face into the air, which the fans move, and into the plate below. A cell keeps its heat content, as the heat capacity
//! steps where the plastic softens. Explicit steps, a few seconds long; slabs in which nothing changes any more rest until
//! something does.
//!
//! A line is far smaller than a cell. How it cools on its own, on top of what the cell does, is up to the one who lays it.

use layerlens_toolpath::MachineState;
use rayon::prelude::*;

use crate::cooling::{self, Cooled, FILM, Fresh};
use crate::heat::{FAN, STILL};
use crate::lanes::{F8, WIDE, fast};
use crate::materials::MaterialProps;
use crate::nozzle::spreads;

/// Large prints get larger cells than the config asks for, so that there are never more than so many.
const MOST: usize = 6_000_000;
/// Longest step, s, and the share of the stable one that is taken.
const LONGEST: f32 = 2.5;
const SAFE: f32 = 0.85;
/// A cell with less plastic than this is air.
const EMPTY: f32 = 0.05;
/// A slab rests once nothing in it changes faster than this, K/s.
const QUIET: f32 = 5e-4;
/// How far the part fan's air reaches along the part and down its sides, mm (estimated).
const JET: f32 = 18.0;
const DOWN: f32 = 12.0;
/// What a face that looks away from the jet still gets of it (estimated).
const BEHIND: f32 = 0.35;
/// What the big fan at the side adds on faces that look at it, on top, and on the others (estimated from its size).
const SIDE: [f32; 3] = [25.0, 12.0, 5.0];
/// What the chamber's fan adds everywhere (estimated).
const CHAMBER: f32 = 3.0;
/// Heat the plate gives to the plastic on it, W/(m²·K) (typical of a pressed contact).
const PLATE: f32 = 800.0;
/// A fan needs this long to change its speed, s (typical).
const SPINS: f32 = 1.0;
/// A plate follows its setting this slowly, s, and the air in a closed printer this slowly (typical).
const BED_LAG: f32 = 60.0;
const AIR_LAG: f32 = 1800.0;
/// How far down a wall bends under the nozzle, and how far to the side it is looked at, mm: below and beyond it hardly matters.
const BENDS: f32 = 10.0;
/// The nozzle pushes on one spot for about so long, s (a face of 1 mm at 100 mm/s).
const QUICK: f32 = 0.01;
/// Contraction across a pull (typical of plastics).
const POISSON: f32 = 0.35;
/// Rows that one thread works on at a time.
const BAND: usize = 24;
/// How much of the plate's warmth above the room the air in a closed printer takes on, and by how much its fan cuts that
/// (estimated: a plate of 100 °C makes 45 to 50 °C).
const HOLDS: f32 = 0.28;
const VENTS: f32 = 2.0;

/// What is around the print.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Around {
    pub bed_c: f32,
    /// The room, or the air the config or the file sets.
    pub air_c: f32,
    /// The air warms up with the plate.
    pub closed: bool,
}

/// The grid.
pub(crate) struct Thermal {
    low: [f32; 2],
    cell: f32,
    /// What `cell` was asked to be, mm.
    fine: f32,
    size: [usize; 3],
    /// Temperature, °C, and share of the cell that is plastic.
    temp: Vec<f32>,
    full: Vec<f32>,
    next: Vec<f32>,
    /// Largest change per second of each slab, K/s; a slab that got plastic counts as changing.
    stirs: Vec<f32>,
    /// First and last cell with plastic in every row, to skip the rest.
    rows: Vec<[u32; 2]>,
    /// Slabs with plastic.
    tall: usize,
    dt: f32,
    time: f64,
    pub around: Around,
    fans: [f32; 3],
    material: MaterialProps,
    /// Heat in a volume of the melt, J/(cm³·K): the flows are reckoned with it, and each cell then warms as its own heat
    /// capacity lets it.
    holds: f32,
    /// Share that has crystallised, for a plastic that does so while it is printed.
    crystals: Option<Vec<f32>>,
}

/// The temperatures in a part of the grid at one moment.
#[derive(Clone)]
pub(crate) struct Patch {
    low: [f32; 3],
    cell: f32,
    size: [usize; 3],
    temps: Vec<f32>,
}

impl Patch {
    /// Changes the temperature at a point, if it is inside.
    pub fn set(&mut self, p: [f32; 3], temp: f32) {
        let [x, y, z] = [0, 1, 2].map(|k| ((p[k] - self.low[k]) / self.cell).floor());
        let within = [x, y, z].iter().zip(self.size).all(|(c, size)| *c >= 0.0 && *c < size as f32);
        if within {
            self.temps[(z as usize * self.size[1] + y as usize) * self.size[0] + x as usize] = temp;
        }
    }

    /// As [`Thermal::at`]; past its edge as at the edge.
    pub fn at(&self, p: [f32; 3]) -> f32 {
        let [x, y, z] = [0, 1, 2].map(|k| (((p[k] - self.low[k]) / self.cell).max(0.0) as usize).min(self.size[k] - 1));
        self.temps[(z * self.size[1] + y) * self.size[0] + x]
    }
}

/// What a step needs to know about the air.
#[derive(Clone, Copy)]
struct Wind {
    jet: [f32; 3],
    fans: [f32; 3],
}

/// What is the same for all cells of a row: its number, what the plate, the air and the fans take, and where the jet is.
struct Row {
    row: usize,
    plate: f32,
    still: f32,
    side: f32,
    blows: f32,
    falls: f32,
    dy: f32,
    jet: f32,
    conduct: f32,
    lose: f32,
}

impl Thermal {
    /// An empty grid with cells of `fine` mm over a box, for a print mostly of `material`.
    pub fn new(low: [f32; 2], high: [f32; 3], fine: f32, material: &MaterialProps, around: Around) -> Self {
        let mut cell = fine;
        let size = loop {
            let size = [high[0] - low[0], high[1] - low[1], high[2]].map(|l| (l.max(0.0) / cell).ceil() as usize + 1);
            if size.iter().product::<usize>() <= MOST {
                break size;
            }
            cell *= 1.1;
        };
        let count = size.iter().product();
        if cell > fine {
            log::info!("the print is large: heat is followed in cells of {cell:.1} mm");
        }
        let holds = material.density_g_cm3 * material.heat_capacity_j_gk;
        // Six ways to conduct; what goes off at the faces is reckoned with the new temperature, so it sets no limit. The glass
        // holds the least heat and changes the fastest.
        let rate = 6.0 * spreads(material) / material.polymer.cold_heat.min(1.0) / (cell * cell);
        let quick = material.polymer.crystals.filter(|c| c.half_s < 600.0);
        Thermal {
            low,
            cell,
            fine,
            size,
            temp: vec![around.air_c; count],
            full: vec![0.0; count],
            next: vec![around.air_c; count],
            stirs: vec![0.0; size[2]],
            rows: vec![[u32::MAX, 0]; size[1] * size[2]],
            tall: 0,
            dt: (SAFE / rate).min(LONGEST),
            time: 0.0,
            around,
            fans: [0.0; 3],
            material: *material,
            holds,
            crystals: quick.map(|_| vec![0.0; count]),
        }
    }

    /// Size of the cells, mm, when they are larger than asked for.
    pub fn coarser(&self) -> Option<f32> {
        (self.cell > self.fine * 1.001).then_some(self.cell)
    }

    /// How soon a line that cools in `tau` seconds is no warmer than its cell any more, s: heat spreads through the cell, too.
    pub fn evens(&self, tau: f32) -> f32 {
        let spread = self.material.polymer.conducts / self.holds * (std::f32::consts::PI / (2.0 * self.cell)).powi(2);
        1.0 / (1.0 / tau + spread)
    }

    fn index(&self, p: [f32; 3]) -> usize {
        let at = |v: f32, k: usize| ((v / self.cell).max(0.0) as usize).min(self.size[k] - 1);
        (at(p[2], 2) * self.size[1] + at(p[1] - self.low[1], 1)) * self.size[0] + at(p[0] - self.low[0], 0)
    }

    /// Temperature of the plastic around a point; where there is none, that of the air.
    pub fn at(&self, p: [f32; 3]) -> f32 {
        let i = self.index(p);
        if self.full[i] > EMPTY { self.temp[i] } else { self.around.air_c }
    }

    /// The temperatures in a box as they are now.
    pub fn patch(&self, low: [f32; 3], high: [f32; 3]) -> Patch {
        let at = |p: [f32; 3]| {
            let i = self.index(p);
            [i % self.size[0], i / self.size[0] % self.size[1], i / (self.size[0] * self.size[1])]
        };
        let (from, to) = (at(low), at(high));
        let size = [0, 1, 2].map(|k| to[k] - from[k] + 1);
        let mut temps = Vec::with_capacity(size.iter().product());
        for z in from[2]..=to[2] {
            for y in from[1]..=to[1] {
                let row = (z * self.size[1] + y) * self.size[0];
                temps.extend((from[0]..=to[0]).map(|x| if self.full[row + x] > EMPTY { self.temp[row + x] } else { self.around.air_c }));
            }
        }
        let low = [self.low[0], self.low[1], 0.0];
        Patch { low: [0, 1, 2].map(|k| low[k] + from[k] as f32 * self.cell), cell: self.cell, size, temps }
    }

    /// How far the wall below a point leans away sideways, along x and along y, mm/N. It bends as a stack of slabs, each as
    /// thick as the plastic beside the point and as stiff as its temperature leaves it; the load spreads by as much as it goes
    /// down, but only as far as there is wall, so an end gives way more than the middle. That the top itself is smeared by the
    /// nozzle is left out: it only gets smoother.
    pub fn gives(&self, p: [f32; 3], material: &MaterialProps) -> [f32; 2] {
        let slab = self.size[0] * self.size[1];
        let top = self.index(p);
        let solid = material.stiffness_gpa * 1e9;
        let mut out = [0.0f32; 2];
        for k in 0..=(BENDS / self.cell) as usize {
            let Some(i) = top.checked_sub(k * slab).filter(|i| self.full[*i] > EMPTY) else { break };
            let deep = (k as f32 + 0.5) * self.cell;
            let runs = [self.run(i, 0), self.run(i, 1)];
            for (axis, gives) in out.iter_mut().enumerate() {
                let ([before, after], temp) = runs[axis];
                let thick = before + self.cell + after;
                let [left, right] = runs[1 - axis].0;
                let wide = self.cell + left.min(deep) + right.min(deep);
                // N/mm².
                let stiff = material.polymer.stiffness(temp, material.set_temp_c, solid, QUICK) * 1e-6;
                let bends = 12.0 * (1.0 - POISSON * POISSON) * deep * deep / (thick * thick * thick);
                *gives += self.cell * bends / (stiff.max(1e-3) * wide);
            }
        }
        out
    }

    /// The plastic before and after cell `i` along x (0) or y (1), mm, up to the next gap, and its mean temperature. A row at the
    /// rim of a part is only partly full all along, so all counts against the fullest cell; what `i` lacks is taken off its sides.
    fn run(&self, i: usize, axis: usize) -> ([f32; 2], f32) {
        let (step, at) = if axis == 0 { (1, i % self.size[0]) } else { (self.size[0], i / self.size[0] % self.size[1]) };
        let far = (BENDS / self.cell) as usize;
        let (mut sum, mut heat, mut most) = (self.full[i], self.full[i] * self.temp[i], self.full[i]);
        let mut side = |cells: usize, up: bool| {
            let mut long = 0.0;
            for n in 1..=cells.min(far) {
                let j = if up { i + n * step } else { i - n * step };
                if self.full[j] <= EMPTY {
                    break;
                }
                long += self.full[j] * self.cell;
                most = most.max(self.full[j]);
                sum += self.full[j];
                heat += self.full[j] * self.temp[j];
            }
            long
        };
        let long = [side(at, false), side(self.size[axis] - 1 - at, true)];
        let lacks = 0.5 * self.cell * (1.0 - self.full[i] / most);
        (long.map(|l| l / most - lacks), heat / sum)
    }

    /// Lays `volume` mm³ of plastic of `temp` °C at a point.
    pub fn add(&mut self, p: [f32; 3], volume: f32, temp: f32) {
        let i = self.index(p);
        let more = volume / self.cell.powi(3);
        let full = self.full[i];
        // Mixing keeps the heat, not the temperature.
        if full <= 0.0 && more > 0.0 {
            self.temp[i] = temp;
        } else if more > 0.0 {
            let m = &self.material;
            self.temp[i] = m.temp_of((m.enthalpy(self.temp[i]) * full + m.enthalpy(temp) * more) / (full + more));
        }
        // What is squeezed in beyond a full cell brings its heat, but the cell holds no more than it can.
        self.full[i] = (full + more).min(1.0);
        let (row, x) = (i / self.size[0], (i % self.size[0]) as u32);
        self.rows[row] = [self.rows[row][0].min(x), self.rows[row][1].max(x + 1)];
        let z = row / self.size[1];
        self.stirs[z] = f32::INFINITY;
        self.tall = self.tall.max(z + 1);
    }

    /// Lets the time pass up to `until`, s, with the nozzle around `jet` and the machine in `state`.
    pub fn advance(&mut self, until: f64, jet: [f32; 3], state: Option<&MachineState>, room_c: f32) {
        while self.time + f64::from(self.dt) <= until {
            self.time += f64::from(self.dt);
            if let Some(s) = state {
                let toward = |now: &mut f32, to: f32, lag: f32| *now += (to - *now) * (1.0 - (-self.dt / lag).exp());
                for (now, to) in self.fans.iter_mut().zip([s.fan, s.aux_fan, s.chamber_fan]) {
                    toward(now, to, SPINS);
                }
                if s.bed_c > 0.0 {
                    toward(&mut self.around.bed_c, s.bed_c, BED_LAG);
                }
                if self.around.closed {
                    let to = room_c + HOLDS * (self.around.bed_c - room_c).max(0.0) / (1.0 + VENTS * s.chamber_fan);
                    toward(&mut self.around.air_c, to, AIR_LAG);
                }
            }
            self.step(Wind { jet, fans: self.fans });
        }
    }

    fn step(&mut self, wind: Wind) {
        let (tall, slab) = (self.tall, self.size[0] * self.size[1]);
        if tall == 0 {
            return;
        }
        let busy = |z: usize| self.stirs[z] > QUIET;
        let awake: Vec<bool> = (0..tall).map(|z| busy(z) || z > 0 && busy(z - 1) || z + 1 < tall && busy(z + 1)).collect();
        let mut next = std::mem::take(&mut self.next);
        let this = &*self;
        let (nx, ny) = (self.size[0], self.size[1]);
        // The jet fades along x and y by themselves, so one table does for all rows.
        let fades: Vec<f32> = (0..nx).map(|x| fade(self.low[0] + (x as f32 + 0.5) * self.cell - wind.jet[0])).collect();
        // Bands of rows, so that few slabs still keep all threads busy.
        let stirs: Vec<f32> = next[..tall * slab]
            .par_chunks_mut(BAND * nx)
            .enumerate()
            .map(|(b, out)| {
                // The last band of a slab is cut at its end, as the bands count through all rows.
                let rows = b * BAND..((b + 1) * BAND).min(tall * ny);
                rows.zip(out.chunks_mut(nx))
                    .filter(|(row, _)| awake[row / ny])
                    .map(|(row, out)| this.row(row, out, (wind, true), &fades))
                    .fold(0.0, f32::max)
            })
            .collect();
        for z in (0..tall).filter(|z| awake[*z]) {
            // A band may reach into the next slab: that one just rests a little later.
            self.stirs[z] = stirs[z * ny / BAND..=((z + 1) * ny - 1) / BAND].iter().copied().fold(0.0, f32::max);
        }
        let temp = &mut self.temp[..tall * slab];
        let rows = &self.rows;
        temp.par_chunks_mut(slab).zip(next.par_chunks(slab)).enumerate().filter(|(z, _)| awake[*z]).for_each(|(z, (to, from))| {
            for (y, [first, last]) in rows[z * ny..(z + 1) * ny].iter().enumerate().filter(|(_, [first, last])| first < last) {
                let own = y * nx + *first as usize..y * nx + *last as usize;
                to[own.clone()].copy_from_slice(&from[own]);
            }
        });
        self.next = next;
        self.crystallise(slab, &awake);
    }

    /// One row one step on. Gives its largest change, K/s. `lanes`: eight cells at a time where that goes, which changes nothing.
    fn row(&self, row: usize, out: &mut [f32], (wind, lanes): (Wind, bool), fades: &[f32]) -> f32 {
        let [nx, ny, nz] = self.size;
        let (slab, z, y) = (nx * ny, row / ny, row % ny);
        let conducts = self.material.polymer.conducts;
        let (conduct, lose) = (conducts / (self.holds * self.cell * self.cell), 1.0 / (self.holds * 1e3 * self.cell));
        // Through half a cell of plastic and the contact.
        let plate = lose / (0.5e-3 * self.cell / conducts + 1.0 / PLATE);
        let deep = (wind.jet[2] - (z as f32 + 0.5) * self.cell).max(0.0);
        let [part, side, chamber] = wind.fans;
        let still = STILL + CHAMBER * chamber;
        let mut most = 0.0f32;
        let dy = self.low[1] + (y as f32 + 0.5) * self.cell - wind.jet[1];
        let (blows, falls) = (part * FAN * fade(dy), (-deep / DOWN).exp());
        let [first, last] = self.rows[row].map(|x| x as usize);
        // Eight at a time as far as all have neighbours in the row, and the rest one by one.
        let mut wide = first..first;
        if lanes && first < last {
            let from = first.max(1);
            wide = from..from + last.min(nx - 1).saturating_sub(from) / WIDE * WIDE;
            let air = Row { row, plate, still, side, blows, falls, dy, jet: wind.jet[0], conduct, lose };
            most = fast(
                #[inline(always)]
                || self.eights(wide.clone(), out, &air, fades),
            );
        }
        for x in (first..wide.start).chain(wide.end..last) {
            let i = row * nx + x;
            let full = self.full[i];
            if full <= 0.0 {
                continue;
            }
            let dx = self.low[0] + (x as f32 + 0.5) * self.cell - wind.jet[0];
            let temp = self.temp[i];
            // What neighbours bring, and what goes off: per kelvin, and per kelvin times the temperature there.
            let (mut flows, mut loses, mut to) = (0.0, 0.0, 0.0);
            let blow = blows * fades[x];
            // Neighbours: does it exist, where is it, and does its face look at the jet and at the side fan (at −x)?
            let beside = [
                (x > 0, i.wrapping_sub(1), dx > 0.0, 0),
                (x + 1 < nx, i + 1, dx < 0.0, 2),
                (y > 0, i.wrapping_sub(nx), dy > 0.0, 2),
                (y + 1 < ny, i + nx, dy < 0.0, 2),
                (z + 1 < nz, i + slab, true, 1),
            ];
            for (k, (inside, j, sees, blown)) in beside.into_iter().enumerate() {
                let other = if inside { self.full[j] } else { 0.0 };
                if other > EMPTY {
                    flows += conduct * full.min(other) * (self.temp[j] - temp);
                    continue;
                }
                let reaches = if k == 4 { 1.0 } else { falls * if sees { 1.0 } else { BEHIND } };
                loses += lose * (still + blow * reaches + side * SIDE[blown]);
            }
            if z == 0 {
                to = plate * full;
            } else if self.full[i - slab] > EMPTY {
                flows += conduct * full.min(self.full[i - slab]) * (self.temp[i - slab] - temp);
            } else {
                loses += lose * still;
            }
            // The flows are reckoned as if the cell were all melt; a colder one holds less, and so changes more.
            let capacity = self.material.heat_at(temp);
            let quicker = self.material.heat_capacity_j_gk / capacity;
            let dt = self.dt / full.max(0.2) * quicker;
            let reckoned = (temp + dt * (flows + loses * self.around.air_c + to * self.around.bed_c)) / (1.0 + dt * (loses + to));
            let new = self.material.across(temp, reckoned, capacity);
            most = most.max((new - temp).abs() / self.dt);
            out[x] = new;
        }
        most
    }

    /// The cells of `xs` in a row, eight at a time: the same as in [`Self::row`], in the same order.
    #[inline(always)]
    fn eights(&self, xs: std::ops::Range<usize>, out: &mut [f32], air: &Row, fades: &[f32]) -> f32 {
        let [nx, ny, nz] = self.size;
        let (slab, z, y, m) = (nx * ny, air.row / ny, air.row % ny, &self.material);
        let (zero, one, empty) = (F8::ZERO, F8::all(1.0), F8::all(EMPTY));
        let sides = [(true, -1, 0), (true, 1, 2), (y > 0, -(nx as isize), 2), (y + 1 < ny, nx as isize, 2), (z + 1 < nz, slab as isize, 1)];
        let [conduct, lose, still] = [air.conduct, air.lose, air.still].map(F8::all);
        let mut most = zero;
        for x in xs.step_by(WIDE) {
            let i = air.row * nx + x;
            let full = F8::load(&self.full, i);
            let some = full.gt(zero);
            if !some.any() {
                continue;
            }
            let mut dx = [0.0; WIDE];
            for (k, dx) in dx.iter_mut().enumerate() {
                *dx = self.low[0] + ((x + k) as f32 + 0.5) * self.cell - air.jet;
            }
            let (dx, dy) = (F8(dx), F8::all(air.dy));
            let sees = [dx.gt(zero), dx.lt(zero), dy.gt(zero), dy.lt(zero)];
            let temp = F8::load(&self.temp, i);
            let blow = F8::all(air.blows) * F8::load(fades, x);
            let (mut flows, mut loses, mut to) = (zero, zero, zero);
            for (k, (inside, step, blown)) in sides.into_iter().enumerate() {
                let j = i.wrapping_add_signed(step);
                let (other, warm) = if inside { (F8::load(&self.full, j), F8::load(&self.temp, j)) } else { (zero, zero) };
                let there = other.gt(empty);
                flows = flows + there.pick(conduct * full.min(other) * (warm - temp), zero);
                let reaches = if k == 4 { one } else { F8::all(air.falls) * sees[k].pick(one, F8::all(BEHIND)) };
                loses = loses + there.pick(zero, lose * (still + blow * reaches + F8::all(air.side * SIDE[blown])));
            }
            if z == 0 {
                to = F8::all(air.plate) * full;
            } else {
                let (other, warm) = (F8::load(&self.full, i - slab), F8::load(&self.temp, i - slab));
                let there = other.gt(empty);
                flows = flows + there.pick(conduct * full.min(other) * (warm - temp), zero);
                loses = loses + there.pick(zero, lose * still);
            }
            let capacity = m.heat_at_all(temp);
            let quicker = F8::all(m.heat_capacity_j_gk) / capacity;
            let dt = F8::all(self.dt) / full.max(F8::all(0.2)) * quicker;
            let gets = flows + loses * F8::all(self.around.air_c) + to * F8::all(self.around.bed_c);
            let reckoned = (temp + dt * gets) / (one + dt * (loses + to));
            let new = m.across_all(temp, reckoned, capacity);
            most = most.max(some.pick((new - temp).abs() / F8::all(self.dt), zero));
            some.pick(new, F8::load(out, x)).store(out, x);
        }
        most.most()
    }

    /// Crystals grow in what is warm, and warm it further.
    fn crystallise(&mut self, slab: usize, awake: &[bool]) {
        let Some(have) = &mut self.crystals else { return };
        let material = &self.material;
        let Some(c) = material.polymer.crystals else { return };
        let dt = self.dt;
        let cells = self.temp.par_chunks_mut(slab).zip(have.par_chunks_mut(slab)).zip(self.full.par_chunks(slab)).zip(&mut self.stirs);
        cells.zip(awake).filter(|(_, awake)| **awake).for_each(|((((temp, have), full), stirs), _)| {
            for ((t, h), _) in temp.iter_mut().zip(have).zip(full).filter(|(_, f)| **f > 0.0) {
                let new = c.grow(*h, *t, material.set_temp_c, dt);
                if new > *h {
                    *t = material.warmed(*t, c.most * c.heat_j_g * (new - *h));
                    // As long as crystals grow, nothing rests.
                    *stirs = stirs.max((new - *h) / dt);
                    *h = new;
                }
            }
        });
    }

    /// Share of what can crystallise that has done so around a point.
    #[cfg(test)]
    fn crystal(&self, p: [f32; 3]) -> f32 {
        self.crystals.as_ref().map_or(0.0, |have| have[self.index(p)])
    }
}

/// How much of the fan's jet is left so far beside its middle, along one axis.
fn fade(d: f32) -> f32 {
    (-d * d / (2.0 * JET * JET)).exp()
}

/// How well a line welds onto what is below it: a table over the temperature it is laid on, for one material, height, melt
/// temperature and cooling. Two hot faces grow together with the fourth root of the time the chains get, counted in the time
/// they need to crawl out of their place ([`Polymer::heals`](crate::polymer::Polymer)).
pub(crate) struct Seam {
    from: f32,
    step: f32,
    /// Degree of welding, 0 to 1.
    bonds: [f32; Seam::POINTS],
    /// Volume the line loses from where strain begins to freeze in ([`cooling::Cooled::relaxes_c`]) until it sets, as a share, with what
    /// crystals add. What it loses before that is made up for by the melt, which still flows.
    shrinks: [f32; Seam::POINTS],
}

impl Seam {
    const POINTS: usize = 17;

    /// `tau`: how fast the whole line cools, s.
    pub fn new(material: &MaterialProps, melt_c: f32, air_c: f32, height: f32, tau: f32) -> Self {
        let step = (melt_c - air_c).max(1.0) / (Self::POINTS - 1) as f32;
        let cooled: [Cooled; Self::POINTS] = std::array::from_fn(|k| cool(material, melt_c, air_c + step * k as f32, air_c, height, tau));
        let lost = |c: &Cooled| {
            let crystals = material.polymer.crystals.map_or(0.0, |x| 3.0 * x.shrinks * c.crystals);
            (1.0 - material.swollen(material.set_temp_c) / material.swollen(c.relaxes_c) + crystals).max(0.0)
        };
        Seam { from: air_c, step, bonds: cooled.map(|c| c.bond), shrinks: cooled.map(|c| lost(&c)) }
    }

    pub fn bond(&self, below_c: f32) -> f32 {
        self.of(&self.bonds, below_c)
    }

    pub fn shrinks(&self, below_c: f32) -> f32 {
        self.of(&self.shrinks, below_c)
    }

    fn of(&self, table: &[f32; Self::POINTS], below_c: f32) -> f32 {
        let at = ((below_c - self.from) / self.step).clamp(0.0, (Self::POINTS - 1) as f32);
        let k = (at as usize).min(Self::POINTS - 2);
        table[k] + (table[k + 1] - table[k]) * (at - k as f32)
    }
}

/// Follows a line of `melt_c` on plastic of `below_c` through its height ([`cooling::cool`]). The
/// line as a whole cools in `tau` seconds, which is taken off evenly across it: as a loss at its sides.
fn cool(material: &MaterialProps, melt_c: f32, below_c: f32, air_c: f32, height: f32, tau: f32) -> Cooled {
    // Any width gives the same, as the loss at the sides is taken to match it.
    let width = 2.0 * height;
    // ρ·c·w/(2τ), with g/cm³ · J/(g·K) · mm as 10³ J/(m²·K).
    let side_w = material.density_g_cm3 * material.heat_capacity_j_gk * width * 1e3 / (2.0 * tau);
    let line = Fresh { film_c: [melt_c; FILM], below_c, height_mm: height, width_mm: width, air_c, top_w: 0.0, side_w, buried_s: f32::INFINITY };
    cooling::cool(material, &line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{ABS, PA, PLA};

    const COLD: Around = Around { bed_c: 25.0, air_c: 25.0, closed: false };

    #[test]
    fn a_line_shrinks_as_its_melt_does() {
        for (name, m) in [("PLA", PLA), ("ABS", ABS), ("PA", PA)] {
            let seam = Seam::new(&m, m.nozzle_c, 25.0, 0.2, 1.0);
            let [cold, hot] = [25.0, m.set_temp_c].map(|t| seam.shrinks(t));
            let all = 1.0 - m.swollen(m.set_temp_c) / m.swollen(m.nozzle_c) + m.polymer.crystals.map_or(0.0, |c| 3.0 * c.shrinks);
            println!("{name}: {cold:.3} on cold plastic, {hot:.3} on soft plastic, at most {all:.3}");
            assert!(cold > 0.04 && cold < all && hot > 0.04 && hot < all, "{name}: {cold} {hot} {all}");
        }
    }

    /// The complementary error function (Abramowitz and Stegun 7.1.26).
    fn erfc(x: f32) -> f32 {
        let t = 1.0 / (1.0 + 0.3275911 * x);
        t * (0.254_829_6 + t * (-0.284_496_72 + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4)))) * (-x * x).exp()
    }

    fn block(size: [usize; 3], temp: f32) -> Thermal {
        block_of(&PLA, size, temp)
    }

    fn block_of(material: &MaterialProps, size: [usize; 3], temp: f32) -> Thermal {
        let mut g = Thermal::new([0.0; 2], [size[0] as f32 - 1.0, size[1] as f32 - 1.0, size[2] as f32 - 1.0], 1.0, material, COLD);
        for i in 0..size[0] * size[1] * size[2] {
            let p = [i % size[0], i / size[0] % size[1], i / size[0] / size[1]].map(|k| k as f32 + 0.5);
            g.add(p, 1.0, temp);
        }
        g
    }

    #[test]
    fn a_half_space_cools_like_the_error_function() {
        // A tall block, insulated by its size, on a plate that is suddenly cold. The plate's contact is as a layer of its own.
        // With one heat capacity, for which the solution is known.
        let even = MaterialProps { polymer: crate::polymer::Polymer { cold_heat: 1.0, ..PLA.polymer }, ..PLA };
        let mut g = block_of(&even, [31, 31, 60], 100.0);
        g.around.air_c = 100.0;
        g.advance(200.0, [0.0, 0.0, 1e3], None, 100.0);
        let long = (4.0 * spreads(&PLA) * 200.0).sqrt();
        let contact = PLA.polymer.conducts * 1e3 / PLATE;
        for z in [1, 3, 5, 8, 12] {
            let depth = z as f32 + 0.5 + contact;
            let known = 25.0 + 75.0 * (1.0 - erfc(depth / long));
            let got = g.at([15.5, 15.5, z as f32 + 0.5]);
            assert!((got - known).abs() < 1.5, "{z} mm: {got} instead of {known}");
        }
    }

    /// A rugged part with holes, up to all edges of the grid, some of it just softening.
    #[test]
    fn eight_cells_at_a_time_are_the_same_as_one() {
        let mut g = Thermal::new([0.0; 2], [36.0, 9.0, 7.0], 1.0, &PLA, COLD);
        let [nx, ny, nz] = g.size;
        for i in 0..nx * ny * nz {
            let share = (i * 7919 % 13) as f32 / 10.0 - 0.1;
            if share > 0.0 {
                g.add([i % nx, i / nx % ny, i / nx / ny].map(|k| k as f32 + 0.5), share, 25.0 + (i * 104_729 % 190) as f32);
            }
        }
        let wind = Wind { jet: [14.0, 4.0, 6.0], fans: [0.8, 0.4, 0.3] };
        let fades: Vec<f32> = (0..nx).map(|x| fade(x as f32 + 0.5 - 14.0)).collect();
        for row in 0..ny * nz {
            let [(one, a), (eight, b)] = [false, true].map(|lanes| {
                let mut out = vec![-1.0; nx];
                let most = g.row(row, &mut out, (wind, lanes), &fades);
                (out, most)
            });
            assert_eq!(one, eight, "row {row}");
            assert_eq!(a, b, "row {row}");
        }
    }

    #[test]
    fn heat_is_kept_but_for_what_goes_off() {
        let mut g = block([12, 12, 12], 80.0);
        let heat = |g: &Thermal| g.temp.iter().zip(&g.full).map(|(t, f)| f64::from(t * f)).sum::<f64>();
        // Nowhere to go: air and plate are as warm, and only a hot spot spreads.
        g.around = Around { bed_c: 80.0, air_c: 80.0, closed: false };
        g.add([6.5, 6.5, 6.5], 0.0, 80.0);
        let i = g.index([6.5, 6.5, 6.5]);
        g.temp[i] = 200.0;
        let before = heat(&g);
        // Before it reaches a face.
        g.advance(10.0, [0.0; 3], None, 80.0);
        assert!((heat(&g) - before).abs() < 0.02 * 120.0, "{} of {before}", heat(&g));
        assert!(g.at([6.5, 6.5, 6.5]) < 150.0 && g.at([7.5, 6.5, 6.5]) > 82.0);
    }

    /// The heat in the grid against that at the softening temperature, J/g times cells.
    fn content(g: &Thermal) -> f64 {
        g.temp.iter().zip(&g.full).map(|(t, f)| f64::from(g.material.enthalpy(*t) * f)).sum()
    }

    #[test]
    fn heat_is_kept_while_a_hot_block_melts_through_the_softening_range() {
        for material in [PLA, ABS, PA] {
            let cold = material.set_temp_c - 30.0;
            let mut g = block_of(&material, [28, 28, 28], cold);
            g.around = Around { bed_c: cold, air_c: cold, closed: false };
            // No crystals: their heat is new.
            g.crystals = None;
            let hot: Vec<usize> = (0..216).map(|k| g.index([k % 6, k / 6 % 6, k / 36].map(|v| v as f32 + 11.5))).collect();
            hot.iter().for_each(|i| g.temp[*i] = material.set_temp_c + 120.0);
            let (before, base) = (content(&g), f64::from(material.enthalpy(cold)) * f64::from(28u32.pow(3)));
            g.advance(30.0, [0.0; 3], None, cold);
            let off = (content(&g) - before).abs() / (before - base);
            // Cells around the block have crossed the softening range on the way up.
            let beside = g.at([10.5, 14.5, 14.5]);
            println!("set at {} °C: {:.4} % off, {beside:.1} °C beside the block", material.set_temp_c, 100.0 * off);
            assert!(off < 0.005 && beside > material.set_temp_c - 20.0, "{off}, {beside}");
        }
    }

    #[test]
    fn melt_on_cold_plastic_mixes_by_its_heat() {
        let mut g = Thermal::new([0.0; 2], [3.0; 3], 1.0, &ABS, COLD);
        g.add([1.5; 3], 0.5, 25.0);
        g.add([1.5; 3], 0.5, 245.0);
        let mixed = g.at([1.5; 3]);
        // The cold half holds less per kelvin, so the mix is warmer than half way.
        assert!(mixed > 140.0 && mixed < 160.0, "{mixed}");
        assert!((2.0 * ABS.enthalpy(mixed) - ABS.enthalpy(25.0) - ABS.enthalpy(245.0)).abs() < 0.01);
    }

    #[test]
    fn a_large_print_is_followed_in_coarser_cells() {
        // 400 mm of box have far more than MOST cells of 0.6 mm, so they grow; 10 mm do not.
        let big = Thermal::new([0.0; 2], [400.0; 3], 0.6, &PLA, COLD);
        let small = Thermal::new([0.0; 2], [10.0; 3], 0.6, &PLA, COLD);
        println!("{} mm instead of 0.6", big.cell);
        assert!(big.coarser().is_some_and(|cell| cell > 0.6));
        assert_eq!(small.coarser(), None);
    }

    #[test]
    fn a_small_part_cools_like_a_lump_and_the_fan_helps() {
        let after = |fan: f32| {
            let mut g = block([4, 4, 4], 60.0);
            g.around.bed_c = 60.0;
            g.fans = [fan, 0.0, 0.0];
            g.advance(60.0, [2.0, 2.0, 4.0], None, 25.0);
            g.at([1.5, 1.5, 3.5])
        };
        println!("still {:.1}, fan {:.1}", after(0.0), after(1.0));
        assert!(after(1.0) < after(0.0) - 5.0);
        // A single column on an insulating plate would lose 4·h·t/(ρ·c·L) — here just that all stays between air and start.
        assert!(after(1.0) > 25.0 && after(0.0) < 60.0);
    }

    #[test]
    fn a_long_print_is_the_same_whether_slabs_rest_or_not() {
        let mut g = block([6, 6, 30], 60.0);
        g.around.bed_c = 60.0;
        g.advance(4000.0, [3.0, 3.0, 30.0], None, 25.0);
        // At the end the column is a cooling fin: warm below, as the air on top.
        assert!(g.at([3.5, 3.5, 0.5]) > 50.0 && g.at([3.5, 3.5, 29.5]) < 26.0);
        assert!(g.stirs.iter().all(|s| *s <= 2.0 * QUIET));
    }

    /// A wall along y, `thick` cells of 1 mm wide, whose top 2 mm are `hot` °C.
    fn wall(thick: usize, hot: f32) -> Thermal {
        let mut g = Thermal::new([0.0; 2], [9.0, 39.0, 14.0], 1.0, &PLA, COLD);
        for i in 0..thick * 30 * 12 {
            let (x, y, z) = (i % thick, i / thick % 30, i / thick / 30);
            g.add([x as f32 + 3.5, y as f32 + 0.5, z as f32 + 0.5], 1.0, if z > 9 { hot } else { 25.0 });
        }
        g
    }

    #[test]
    fn thin_warm_ends_give_way_most() {
        let gives = |thick: usize, hot: f32, y: f32| wall(thick, hot).gives([3.5, y, 11.5], &PLA);
        let (cold, warm) = (gives(1, 25.0, 0.5), gives(1, 85.0, 0.5));
        assert!(warm[0] > 5.0 * cold[0], "{warm:?} and {cold:?}");
        assert!(gives(1, 85.0, 15.5)[0] < 0.7 * warm[0]);
        assert!(gives(2, 85.0, 0.5)[0] < 0.5 * warm[0]);
        // Along itself the wall is stiff.
        assert!(cold[1] < 0.2 * cold[0], "{cold:?}");
        assert_eq!(wall(1, 85.0).gives([8.5, 0.5, 11.5], &PLA), [0.0; 2]);
    }

    #[test]
    fn welds_are_better_on_warm_plastic_and_cold_plates_break() {
        let seam = Seam::new(&PLA, 210.0, 25.0, 0.2, 3.0);
        println!("PLA {:?}", [25.0, 40.0, 60.0, 90.0, 120.0].map(|t| seam.bond(t)));
        let abs = Seam::new(&ABS, 240.0, 25.0, 0.2, 15.0);
        println!("ABS {:?}", [25.0, 50.0, 80.0, 100.0].map(|t| abs.bond(t)));
        assert!(seam.bond(60.0) > seam.bond(25.0) && seam.bond(25.0) > 0.1 && seam.bond(150.0) > 0.95);
        let cold = Seam::new(&PLA, 180.0, 25.0, 0.2, 3.0);
        assert!(cold.bond(40.0) < seam.bond(40.0));
    }

    #[test]
    fn nylon_crystallises_and_warms_itself() {
        let mut g = Thermal::new([0.0; 2], [9.0; 3], 1.0, &PA, Around { bed_c: 120.0, air_c: 120.0, closed: false });
        (0..1000).for_each(|i| g.add([i % 10, i / 10 % 10, i / 100].map(|k| k as f32 + 0.5), 1.0, 120.0));
        g.advance(30.0, [0.0; 3], None, 120.0);
        let p = [5.5; 3];
        assert!(g.crystal(p) > 0.8 && g.at(p) > 130.0, "{} at {}", g.crystal(p), g.at(p));
    }
}
