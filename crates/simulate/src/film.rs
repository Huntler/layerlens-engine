//! The melt between the nozzle and the part: a thin film that is dragged, pressed, cooled and that ends where it ends.
//!
//! The gap below the nozzle (0.1 to 0.3 mm) is much thinner than the nozzle's flat face is wide (1 mm), so the flow of the
//! melt is that of a lubricant in a bearing. On every spot the melt sticks to the part below and to the face above, which moves,
//! and pressure drives it from where there is much to where there is little (Reynolds' equation, in Dowson's form of 1962 for a
//! viscosity that changes through the film):
//!
//! `∂v/∂t + ∇·(θ·U·C − S·∇p) = q`, with `S = F₂ − F₁²/F₀`, `C = h − F₁/F₀`, `Fₙ = ∫ zⁿ/η dz`
//!
//! The melt, `v` thick, has edges that move. Where it does not fill the gap `h` there is no pressure, and where there is pressure it
//! fills the gap. That is found with the pressure, in rounds as Ausas, Jai and Buscaglia (2009) do for bearings. Other than oil in a
//! bearing the melt stays on the part once it has come off the face: only what touches the face is dragged along (`θ`). Nothing says how wide
//! a line gets, how far it is pushed to the side by its neighbours, or what becomes of a surplus: all of that is the flow.
//!
//! Through the film the temperature is followed in layers: the melt carries heat along, cools on the part, is kept warm by the
//! nozzle and warms itself by its friction. Every layer has the viscosity of its temperature and shear rate, so the film gets a stiff
//! skin on cold plastic.
//!
//! Left out: the pull of the surface and gravity (both a thousand times weaker than the pressure, as the tests show), the
//! elasticity of the melt, and the rounding of the free edge, which is as high as the gap. The film lies on what is below as on
//! a landscape: a hollow below an overhanging edge counts as if it was open to the top.

#![allow(clippy::needless_range_loop)] // a layer is a place in several lists at once

use crate::lanes::{F8, Mask, WIDE, fast};
use crate::materials::MaterialProps;

/// Layers of the film, from the part up to the nozzle.
pub(crate) const LAYERS: usize = 6;
/// The window reaches so far past the nozzle's face, in bores. No melt gets further in a step, and every cell more costs time.
const RIM: f32 = 0.5;
/// The nozzle outside its flat face goes up by this much per mm (a cone of 90°, typical): what stands higher it melts and pushes away.
const CONE: f32 = 1.0;
/// Melt that comes out from below the face goes on to the side, and its surface rises by this much per mm (fitted to the heights and
/// widths of the full flow solutions in the tests).
const RISES: f32 = 0.25;
/// What stands higher than this below the nozzle's face, in bores, the hot metal melts and pushes away: heat goes 0.06 mm deep into plastic
/// in the 10 ms the face takes to pass.
const MELTS: f32 = 0.1;
/// The nozzle runs into what stands higher than this above its face, mm, and does not get through.
const BLOCKS: f32 = 0.6;
/// Above the bore there is no face but melt that moves along: it acts like a face this much further up, in radii of the bore, in the
/// middle (estimated; the pressure there is nearly even in any case).
const MOUTH: f32 = 0.5;
/// More pressure than this the plastic around does not hold, Pa: it yields, and the nozzle and the part give way (yield strength of warm
/// plastics, typical). The melt that then does not fit stays where it is, thicker than the gap.
const YIELDS: f32 = 2e7;
/// More shear stress than this a melt does not carry, Pa: it slips on the wall (from 0.1 to 0.5 MPa on, Hatzikiriakos 2012; higher here
/// because the thinning of the viscosity has part of it already).
const SLIPS: f32 = 1e6;
/// Rounds of the pressure solver in a step, and the share of the flow by which it may be wrong.
const ROUNDS: usize = 100;
const EXACT: f32 = 2e-3;
/// How much of an error in the pressure is left after a plain round, squared: it takes many to reach the edges of the face. Sets by how much the
/// rounds overdo their steps.
const REACH: f32 = 0.985;
/// Rounds of the solver for the heat in a step, and the change of a temperature in a round, K, below which it is done.
const HEATS: usize = 8;
const STILL: f32 = 1.0;
/// Slowest shear the viscosity is looked up for, 1/s, and the stiffest a skin gets, Pa·s: more changes nothing.
const SLOWEST: f32 = 0.1;
const STIFFEST: f32 = 1e8;
/// Shear rate from which the viscosity is found where a path begins, 1/s.
const RATE: f32 = 100.0;
/// Coldest and hottest temperature of the table of viscosities, °C.
const TABLE: [f32; 2] = [0.0, 420.0];

/// The viscosity of one melt, looked up quickly.
#[derive(Clone, Debug)]
pub(crate) struct Curve {
    /// Logarithm to the base of 2 of the viscosity at rest over the stress where thinning begins, 1/s, per kelvin from [`TABLE`] on, each with
    /// the next one.
    rest: Vec<[f32; 2]>,
    tau: f32,
    thins: f32,
    /// Heat in a volume of melt, J/(mm³·K), and its conduction, W/(mm·K).
    holds: f32,
    conducts: f32,
}

impl Curve {
    pub fn new(material: &MaterialProps) -> Self {
        let p = &material.polymer;
        let at = |k: usize| p.rest(TABLE[0] + k as f32, material.set_temp_c).min(STIFFEST.log10()) * std::f32::consts::LOG2_10 - p.tau_pa.log2();
        let rest = (0..(TABLE[1] - TABLE[0]) as usize).map(|k| [at(k), at(k + 1)]).collect();
        Curve {
            rest,
            tau: p.tau_pa,
            thins: 1.0 - p.n,
            holds: material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3,
            conducts: p.conducts * 1e-3,
        }
    }

    /// Viscosity, Pa·s, at a temperature and a shear rate (Cross).
    #[inline(always)]
    fn at(&self, temp: F8, rate: F8) -> F8 {
        let t = (temp - F8::all(TABLE[0])).max(F8::ZERO).min(F8::all(TABLE[1] - TABLE[0] - 1.0));
        let (whole, part) = t.split();
        let (mut low, mut high) = (F8::ZERO, F8::ZERO);
        for i in 0..WIDE {
            [low.0[i], high.0[i]] = self.rest[(whole[i] as usize).min(self.rest.len() - 1)];
        }
        let rest = low + (high - low) * part;
        let thin = F8::all(1.0) + (F8::all(self.thins) * (rest + rate.log())).power();
        F8::all(self.tau) * (rest.power() / thin)
    }

    /// How fast heat spreads, mm²/s.
    fn spreads(&self) -> f32 {
        self.conducts / self.holds
    }
}

/// The nozzle's tip.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Face {
    /// Radius of the bore and of the flat face around it, mm.
    pub bore: f32,
    pub flat: f32,
    /// Temperature of the metal, °C.
    pub metal_c: f32,
}

/// What the part looks like at a spot.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ground {
    /// Height of its top, mm.
    pub top: f32,
    /// How warm that is, °C.
    pub temp: f32,
}

/// A small step of the nozzle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Push<'a> {
    /// Where the nozzle ends up, mm, and the height of its face.
    pub to: [f32; 2],
    pub height: f32,
    /// How long the step takes, s, and the speed of the face, mm/s.
    pub dt: f32,
    pub speed: [f32; 2],
    /// Melt that comes out in it, mm³.
    pub volume: f32,
    /// Temperature of rings of the bore of the same area, the middle first, and their speed against the mean.
    pub rings: &'a [[f32; 2]],
    /// Ground further down than this below the face does not hold the melt, mm.
    pub deep: f32,
}

/// What the melt does to the nozzle and the part in a step.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Feels {
    /// Pressure at the mouth of the bore, Pa.
    pub pressure: f32,
    /// Force on the part along x and y, and down, N.
    pub force: [f32; 3],
    /// Heat the face and the friction gave to the melt, J.
    pub warms: f32,
    /// Melt that found no way out of the bore, mm³.
    pub stuck: f32,
}

/// Melt that the nozzle has left behind in a cell.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Left {
    /// Cell of the landscape.
    pub cell: [i32; 2],
    /// Height of what was there before, mm.
    pub ground: f32,
    /// Thickness of the melt, mm, and of the room there was for it below the face.
    pub thick: f32,
    pub room: f32,
    /// Nothing holds it from below.
    pub hangs: bool,
    /// How much of it was there before and has been melted again, mm.
    pub dug: f32,
    pub temps: [f32; LAYERS],
}

/// Rows of empty cells above and below the window, so that every cell has neighbours.
const PAD: usize = 2;

/// The melt around the nozzle. The numbers lie row by row in lists of their own, eight of which are worked on at a time.
pub(crate) struct Film {
    pub face: Face,
    pub cell: f32,
    /// Cells along a side, and from one row to the next.
    n: usize,
    wide: usize,
    /// Cell of the landscape in the middle of the window.
    mid: [i32; 2],
    cells: Cells,
    flows: Flows,
    /// Viscosity of every layer, Pa·s, and its shear rate in the last step, 1/s.
    eta: Layers,
    rates: Layers,
    /// Heat the friction makes in every layer, W/m³, and the shares of a layer in what pressure pushes and the face drags.
    rubs: Layers,
    pushed: Layers,
    dragged: Layers,
    /// Melt that goes through every layer to the next cell along x and along y in a step, mm³.
    goes: [Layers; 2],
    /// Room to work in.
    solver: Solver,
    work: Vec<Work>,
    /// Melt that has come out and has been left behind so far, mm³.
    pub came: f64,
    pub went: f64,
}

/// A number per layer and cell.
type Layers = [Vec<f32>; LAYERS];

/// What is in the cells of the window. They stay where they are on the part.
struct Cells {
    /// Height of the part, mm, and how warm it is.
    top: Vec<f32>,
    ground: Vec<f32>,
    /// Thickness of the melt, mm, and how long it has been there, s.
    thick: Vec<f32>,
    since: Vec<f32>,
    /// How much of the melt was part of the ground, mm.
    dug: Vec<f32>,
    /// The gap up to the nozzle's height, mm, and 1 where there is nothing to hold the melt.
    room: Vec<f32>,
    hangs: Vec<f32>,
    temps: Layers,
}

/// How the melt can move at the places below the nozzle. They stay with the nozzle.
struct Flows {
    /// Pa.
    pressure: Vec<f32>,
    /// How far the melt touches the face, which then drags it along: 1 below pressure, 0 where the gap is not full.
    fills: Vec<f32>,
    /// `S` in mm³/(Pa·s), and `C` in mm.
    slides: Vec<f32>,
    drags: Vec<f32>,
    /// Up to the face, mm, and with the melt above the bore, which acts like a face further up.
    gap: Vec<f32>,
    high: Vec<f32>,
    /// `F₀`, and `F₁/F₀`.
    eases: Vec<f32>,
    turns: Vec<f32>,
    /// Melt that comes out of the bore here, mm³/s.
    source: Vec<f32>,
    /// 1 between the face and the part, and 1 where there is no room. Elsewhere melt lies free: away from the nozzle, or with nothing below.
    film: Vec<f32>,
    shut: Vec<f32>,
    /// 1 below the flat face.
    under: Vec<f32>,
    /// How far from the middle of the bore, mm.
    away: Vec<f32>,
    /// 1 but at the edge of the window.
    inner: Vec<f32>,
    /// What lets melt through to the next cell along x and along y, mm³/(Pa·s), and how far the face drags it there, mm.
    lets: [Vec<f32>; 2],
    pulls: [Vec<f32>; 2],
}

/// Eight cells in the solver for the pressure, every second one of a row. The others lie at the same place in lists of their own.
#[derive(Clone, Copy)]
struct Block {
    at: u32,
    /// Where the neighbours before and behind them in the row are, and those from which the face drags melt here.
    beside: [u32; 2],
    from: [u32; 2],
    takes: Mask,
    /// What the four sides let through, mm³/s per Pa, and what comes from the two cells if they are full, mm³/s.
    lets: [F8; 4],
    comes: [F8; 2],
    /// What is there already and comes out of the bore, less what the cells hold.
    brings: F8,
    /// All that is let through and dragged out, and one over it.
    all: F8,
    drags: F8,
    per_all: F8,
    per_drags: F8,
}

/// The pressures of the cells, taken apart as the colours of a chessboard: the cells of one need only those of the other.
#[derive(Default)]
struct Solver {
    blocks: [Vec<Block>; 2],
    pressure: [Vec<f32>; 2],
    fills: [Vec<f32>; 2],
}

/// Eight cells in the solver for the heat. All in mm³ of melt that takes part.
#[derive(Clone, Copy)]
struct Work {
    at: u32,
    wet: Mask,
    /// What comes in from the sides.
    into: [[F8; LAYERS]; 4],
    /// The heat that does not change in the rounds, in mm³·K, and what comes from the layer below.
    own: [F8; LAYERS],
    below: [F8; LAYERS],
    /// The equations across the layers, solved beforehand.
    per: [F8; LAYERS],
    above: [F8; LAYERS],
    metal: F8,
}

fn layers(count: usize, v: f32) -> Layers {
    std::array::from_fn(|_| vec![v; count])
}

impl Film {
    /// A nozzle that is not anywhere yet. `cell`: size of the cells, mm.
    pub fn new(face: Face, cell: f32) -> Self {
        let n = 2 * Self::half(face, cell) + 1;
        let wide = n.next_multiple_of(2 * WIDE);
        let count = wide * (n + 2 * PAD);
        let zero = || vec![0.0; count];
        let mut inner = zero();
        for y in 1..n - 1 {
            inner[(y + PAD) * wide + 1..(y + PAD) * wide + n - 1].fill(1.0);
        }
        Film {
            face,
            cell,
            n,
            wide,
            mid: [0; 2],
            cells: Cells {
                top: vec![f32::NEG_INFINITY; count],
                ground: zero(),
                thick: zero(),
                since: zero(),
                dug: zero(),
                room: zero(),
                hangs: zero(),
                temps: layers(count, 0.0),
            },
            flows: Flows {
                pressure: zero(),
                fills: zero(),
                slides: zero(),
                drags: zero(),
                gap: zero(),
                high: zero(),
                eases: vec![1.0; count],
                turns: zero(),
                source: zero(),
                film: zero(),
                shut: zero(),
                under: zero(),
                away: zero(),
                inner,
                lets: [zero(), zero()],
                pulls: [zero(), zero()],
            },
            eta: layers(count, 1e3),
            rates: layers(count, RATE),
            rubs: layers(count, 0.0),
            pushed: layers(count, 1.0 / LAYERS as f32),
            dragged: layers(count, 1.0 / LAYERS as f32),
            goes: [layers(count, 0.0), layers(count, 0.0)],
            solver: Solver { pressure: [zero(), zero()], fills: [zero(), zero()], ..Solver::default() },
            work: Vec::new(),
            came: 0.0,
            went: 0.0,
        }
    }

    /// Cells from the middle of the window to its edge.
    fn half(face: Face, cell: f32) -> usize {
        // A hair less, so that a whole number of cells stays that number.
        ((face.flat + RIM * 2.0 * face.bore) / cell - 1e-3).ceil().max(3.0) as usize
    }

    /// How far from the nozzle the window ends at most, mm.
    pub fn reach(face: Face, cell: f32) -> f32 {
        (Self::half(face, cell) + 1) as f32 * cell
    }

    /// The cell of the landscape a point lies in.
    pub fn cell_of(&self, p: [f32; 2]) -> [i32; 2] {
        p.map(|v| (v / self.cell).floor() as i32)
    }

    /// Middle of a cell of the landscape, mm.
    pub fn middle(&self, cell: [i32; 2]) -> [f32; 2] {
        cell.map(|c| (c as f32 + 0.5) * self.cell)
    }

    fn global(&self, x: usize, y: usize) -> [i32; 2] {
        let half = (self.n / 2) as i32;
        [self.mid[0] + x as i32 - half, self.mid[1] + y as i32 - half]
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y + PAD) * self.wide + x
    }

    /// Where the lanes of the window begin.
    #[inline(always)]
    fn blocks(&self) -> std::iter::StepBy<std::ops::Range<usize>> {
        (PAD * self.wide..(self.n + PAD) * self.wide).step_by(WIDE)
    }

    /// Sets the nozzle down at a point, with no melt below it.
    pub fn start(&mut self, at: [f32; 2], ground: &dyn Fn([i32; 2]) -> Ground) {
        self.mid = self.cell_of(at);
        (self.came, self.went) = (0.0, 0.0);
        self.rates.iter_mut().for_each(|r| r.fill(RATE));
        let f = &mut self.flows;
        for list in [&mut f.pressure, &mut f.fills, &mut f.slides, &mut f.drags] {
            list.fill(0.0);
        }
        for y in 0..self.n {
            for x in 0..self.n {
                self.fresh(x, y, ground);
            }
        }
    }

    /// A cell comes into the window.
    fn fresh(&mut self, x: usize, y: usize, ground: &dyn Fn([i32; 2]) -> Ground) {
        let (i, g, c) = (self.at(x, y), ground(self.global(x, y)), &mut self.cells);
        (c.top[i], c.ground[i]) = (g.top, g.temp);
        (c.thick[i], c.since[i], c.dug[i], c.room[i], c.hangs[i]) = (0.0, 0.0, 0.0, 0.0, 0.0);
        c.temps.iter_mut().for_each(|t| t[i] = 0.0);
    }

    /// Looks at the melt that is in the window now.
    pub fn holds(&self, each: &mut dyn FnMut(Left)) {
        for y in 0..self.n {
            for x in 0..self.n {
                self.look(x, y).into_iter().for_each(&mut *each);
            }
        }
    }

    /// Lifts the nozzle off: all melt stays where it is.
    pub fn end(&mut self, left: &mut dyn FnMut(Left)) {
        for y in 0..self.n {
            for x in 0..self.n {
                self.leave(x, y, left);
            }
        }
        self.cells.thick.fill(0.0);
        self.cells.dug.fill(0.0);
    }

    fn leave(&mut self, x: usize, y: usize, left: &mut dyn FnMut(Left)) {
        if let Some(l) = self.look(x, y) {
            self.went += f64::from(l.thick * self.cell * self.cell);
            left(l);
        }
    }

    /// The melt in a cell, if there is any.
    fn look(&self, x: usize, y: usize) -> Option<Left> {
        let (i, c) = (self.at(x, y), &self.cells);
        (c.thick[i] > 0.0).then(|| Left {
            cell: self.global(x, y),
            ground: c.top[i],
            thick: c.thick[i],
            room: c.room[i],
            hangs: c.hangs[i] > 0.0,
            dug: c.dug[i],
            temps: std::array::from_fn(|k| c.temps[k][i]),
        })
    }

    /// Moves the window along with the nozzle.
    fn follow(&mut self, to: [i32; 2], ground: &dyn Fn([i32; 2]) -> Ground, left: &mut dyn FnMut(Left)) {
        let by = [to[0] - self.mid[0], to[1] - self.mid[1]];
        if by == [0, 0] {
            return;
        }
        let n = self.n as i32;
        // The cells of a row that have no place in the window once it has moved by so much, from left to right.
        let goes = |y: usize, by: [i32; 2]| {
            let stays = if (0..n).contains(&(y as i32 + by[1])) { (-by[0]).clamp(0, n)..(n - by[0]).clamp(0, n) } else { 0..0 };
            (0..stays.start).chain(stays.end..n).map(|x| x as usize)
        };
        for y in 0..self.n {
            goes(y, by.map(|b| -b)).for_each(|x| self.leave(x, y, left));
        }
        self.mid = to;
        if by.iter().all(|b| b.abs() < n) {
            self.shift(by);
        }
        for y in 0..self.n {
            goes(y, by).for_each(|x| self.fresh(x, y, ground));
        }
    }

    /// Moves what is in the cells against the way of the window.
    fn shift(&mut self, by: [i32; 2]) {
        let (n, wide, c) = (self.n, self.wide, &mut self.cells);
        let (from, to) = (by[0].max(0) as usize, (-by[0]).max(0) as usize);
        let long = n - by[0].unsigned_abs() as usize;
        let rows = n - by[1].unsigned_abs() as usize;
        let own = [&mut c.top, &mut c.ground, &mut c.thick, &mut c.since, &mut c.dug, &mut c.room, &mut c.hangs];
        for list in own.into_iter().chain(&mut c.temps) {
            for k in 0..rows {
                // From the side it moves to, so that nothing is overwritten before it is read.
                let y = if by[1] >= 0 { k } else { n - 1 - k };
                let row = (y as i32 + by[1]) as usize;
                let read = (row + PAD) * wide + from;
                list.copy_within(read..read + long, (y + PAD) * wide + to);
            }
        }
    }

    /// One step of the nozzle, not much longer than a cell.
    pub fn step(&mut self, push: &Push, curve: &Curve, ground: &dyn Fn([i32; 2]) -> Ground, left: &mut dyn FnMut(Left)) -> Feels {
        self.follow(self.cell_of(push.to), ground, left);
        fast(
            #[inline(always)]
            || self.flow(push, curve),
        )
    }

    #[inline(always)]
    fn flow(&mut self, push: &Push, curve: &Curve) -> Feels {
        let stuck = if self.shape(push) { 0.0 } else { push.volume };
        self.came += f64::from(push.volume - stuck);
        // The viscosity depends on the flow and the flow on the viscosity: that of the step before is nearly the same.
        self.thin(push, curve);
        self.join();
        self.press(push);
        let force = self.shear(push);
        let warms = self.carry(push, curve);
        let (mut sum, mut weight) = (0.0, 0.0);
        for i in self.blocks() {
            let source = F8::load(&self.flows.source, i);
            sum += (F8::load(&self.flows.pressure, i) * source).sum();
            weight += source.sum();
        }
        Feels { pressure: if weight > 0.0 { sum / weight } else { 0.0 }, force, warms, stuck }
    }

    /// What is below the nozzle now, and where the melt comes out. False if it cannot.
    #[inline(always)]
    fn shape(&mut self, push: &Push) -> bool {
        let (face, dx, wide) = (self.face, self.cell, self.wide);
        let from = self.middle(self.global(0, 0));
        let least = MELTS * 2.0 * face.bore;
        let (f, c) = (&mut self.flows, &mut self.cells);
        let one = F8::all(1.0);
        let (mut sum, mut dug_up) = (0.0, 0.0f64);
        for y in 0..self.n {
            let dy = from[1] + y as f32 * dx - push.to[1];
            for b in (0..wide).step_by(WIDE) {
                let i = (y + PAD) * wide + b;
                let mut far = [0.0; WIDE];
                for (k, far) in far.iter_mut().enumerate() {
                    *far = from[0] + (b + k) as f32 * dx - push.to[0];
                }
                let far = F8(far);
                let r = (far * far + F8::all(dy * dy)).sqrt();
                let (height, inner) = (F8::all(push.height), F8::load(&f.inner, i).gt(F8::ZERO));
                let mut top = F8::load(&c.top, i);
                let room = height - top;
                let out = (r - F8::all(face.flat)).max(F8::ZERO);
                let touches = room + F8::all(CONE) * out;
                let passes = touches.gt(F8::all(-BLOCKS));
                let digs = touches.lt(F8::all(least)).and(passes).and(inner);
                if digs.any() {
                    let thick = F8::load(&c.thick, i);
                    let dug = digs.pick(F8::all(least) - touches, F8::ZERO);
                    let share = digs.pick(dug / (dug + thick), F8::ZERO);
                    let ground = F8::load(&c.ground, i);
                    for t in &mut c.temps {
                        let was = F8::load(t, i);
                        (was + (ground - was) * share).store(t, i);
                    }
                    (thick + dug).store(&mut c.thick, i);
                    (F8::load(&c.dug, i) + dug).store(&mut c.dug, i);
                    top = top - dug;
                    top.store(&mut c.top, i);
                    dug_up += f64::from(dug.sum());
                }
                let gap = (height - top + F8::all(RISES) * out).max(passes.pick(F8::all(least), F8::ZERO));
                let deep = F8::all(push.deep);
                let free = inner.not().or(room.gt(deep));
                let shut = gap.lt(F8::all(0.99 * least)).and(free.not());
                let film = free.or(shut).not();
                gap.store(&mut f.gap, i);
                r.store(&mut f.away, i);
                film.pick(one, F8::ZERO).store(&mut f.film, i);
                shut.pick(one, F8::ZERO).store(&mut f.shut, i);
                r.gt(F8::all(face.flat)).pick(F8::ZERO, one).store(&mut f.under, i);
                film.pick(F8::load(&f.pressure, i), F8::ZERO).store(&mut f.pressure, i);
                (height - top).max(F8::ZERO).min(deep).store(&mut c.room, i);
                room.gt(deep).pick(one, F8::ZERO).store(&mut c.hangs, i);
                // Part of the cell that is below the bore, and how fast the melt comes out there: where there is room, as what a gap lets
                // through grows with its cube.
                let covers = ((F8::all(face.bore) - r) / F8::all(dx) + F8::all(0.5)).max(F8::ZERO).min(one);
                let open = covers.gt(F8::ZERO).and(shut.not());
                let mut source = F8::ZERO;
                if open.any() {
                    let mut fast = F8::ZERO;
                    for k in 0..WIDE {
                        fast.0[k] = ring(push.rings, r.0[k] / face.bore)[1];
                    }
                    let share = gap.min(deep) / deep;
                    source = open.pick(covers * fast * share * share * share, F8::ZERO);
                    sum += source.sum();
                }
                source.store(&mut f.source, i);
            }
        }
        self.came += dug_up * f64::from(dx * dx);
        let flow = push.volume / push.dt;
        let share = F8::all(if sum > 0.0 { flow / sum } else { 0.0 });
        for i in self.blocks() {
            let source = F8::load(&self.flows.source, i);
            (source * share).store(&mut self.flows.source, i);
        }
        sum > 0.0
    }

    /// Works out the viscosities from the shear rates of the last step, and from them how easily the melt moves.
    #[inline(always)]
    fn thin(&mut self, push: &Push, curve: &Curve) {
        let hot = F8::all(push.rings.first().map_or(self.face.metal_c, |r| r[0]));
        let bore = F8::all(self.face.bore * self.face.bore);
        let (f, c, w) = (&mut self.flows, &self.cells, self.wide);
        for i in (PAD * w..(self.n + PAD) * w).step_by(WIDE) {
            let thick = F8::load(&c.thick, i);
            // Where there is no melt and none within two cells, none can come.
            let near = [i - 2 * w, i - w, i - 2, i - 1, i + 1, i + 2, i + w, i + 2 * w];
            let near = near.into_iter().fold(thick + F8::load(&f.source, i), |sum, j| sum + F8::load(&c.thick, j));
            let live = F8::load(&f.film, i).gt(F8::ZERO).and(near.gt(F8::ZERO));
            if !live.any() {
                F8::ZERO.store(&mut f.slides, i);
                F8::ZERO.store(&mut f.drags, i);
                continue;
            }
            // Above the bore there is no face but melt that moves along.
            let r = F8::load(&f.away, i);
            let h = live.pick(F8::load(&f.gap, i), F8::all(1.0)) + F8::all(MOUTH) * (bore - r * r).max(F8::ZERO).sqrt();
            let d = h / F8::all(LAYERS as f32);
            let wet = thick.gt(F8::ZERO);
            let mut eases = [F8::ZERO; LAYERS];
            let mut sums = [F8::ZERO; 3];
            for k in 0..LAYERS {
                // Where there is no melt yet, what comes next is as warm as the nozzle's.
                let temp = wet.pick(F8::load(&c.temps[k], i), hot);
                let rate = F8::load(&self.rates[k], i).max(F8::all(SLOWEST));
                let eta = curve.at(temp, rate).min(F8::all(SLIPS) / rate);
                eta.store(&mut self.eta[k], i);
                let z = F8::all(k as f32 + 0.5) * d;
                eases[k] = d / eta;
                sums[0] = sums[0] + eases[k];
                sums[1] = sums[1] + eases[k] * z;
                sums[2] = sums[2] + eases[k] * (z * z + d * d * F8::all(1.0 / 12.0));
            }
            let turns = sums[1] / sums[0];
            let under = F8::load(&f.under, i).gt(F8::ZERO);
            // Outside the face nothing holds the melt from above: a film with a free surface carries four times as much, and nothing drags it.
            let slides = (sums[2] - sums[1] * turns) * under.pick(F8::all(1.0), F8::all(4.0));
            live.pick(slides, F8::ZERO).store(&mut f.slides, i);
            live.and(under).pick(h - turns, F8::ZERO).store(&mut f.drags, i);
            h.store(&mut f.high, i);
            sums[0].store(&mut f.eases, i);
            turns.store(&mut f.turns, i);
            // The shares of each layer in what pressure pushes and in what the face drags along.
            let (mut low, mut all) = ([F8::ZERO; 2], [F8::all(1e-30); 2]);
            let (mut flows, mut first) = (F8::ZERO, F8::ZERO);
            let mut shares = [[F8::ZERO; LAYERS]; 2];
            for k in 0..LAYERS {
                flows = flows + eases[k];
                first = first + eases[k] * F8::all(k as f32 + 0.5) * d;
                let top = [(turns * flows - first).max(F8::ZERO), flows / sums[0]];
                for a in 0..2 {
                    shares[a][k] = low[a] + top[a];
                    all[a] = all[a] + shares[a][k];
                }
                low = top;
            }
            let per = all.map(
                #[inline(always)]
                |a| F8::all(1.0) / a,
            );
            for k in 0..LAYERS {
                (shares[0][k] * per[0]).store(&mut self.pushed[k], i);
                (shares[1][k] * per[1]).store(&mut self.dragged[k], i);
            }
        }
    }

    /// What lets melt through between the cells, and how far the face drags it there.
    #[inline(always)]
    fn join(&mut self) {
        let f = &mut self.flows;
        let (half, two) = (F8::all(0.5), F8::all(2.0));
        for i in (PAD * self.wide..(self.n + PAD) * self.wide).step_by(WIDE) {
            let (sa, da) = (F8::load(&f.slides, i), F8::load(&f.drags, i));
            let (film, shut) = (F8::load(&f.film, i).gt(F8::ZERO), F8::load(&f.shut, i).gt(F8::ZERO));
            for (axis, j) in [i + 1, i + self.wide].into_iter().enumerate() {
                let (sb, db) = (F8::load(&f.slides, j), F8::load(&f.drags, j));
                let (next, blocked) = (F8::load(&f.film, j).gt(F8::ZERO), F8::load(&f.shut, j).gt(F8::ZERO).or(shut));
                // Half a cell of each, one after the other. The drag of a step in the ground counts by the side that lets less through.
                let sum = sa + sb;
                let some = sum.gt(F8::ZERO);
                let per = some.pick(F8::all(1.0) / sum, F8::ZERO);
                let both = film.and(next);
                // Next to a free cell only the other one counts: the free one has neither.
                let lets = both.pick(two * sa * sb * per, blocked.pick(F8::ZERO, sum));
                let pulls = both.pick((sb * da + sa * db) * per, blocked.pick(F8::ZERO, half * (da + db)));
                lets.store(&mut f.lets[axis], i);
                pulls.store(&mut f.pulls[axis], i);
            }
        }
    }

    /// Finds pressure and filling together, in rounds over all cells below the face.
    #[inline(always)]
    fn press(&mut self, push: &Push) {
        self.gather(push);
        let s = &mut self.solver;
        let exact = EXACT * (push.volume / push.dt).max(1e-3);
        let (zero, one, most) = (F8::ZERO, F8::all(1.0), F8::all(YIELDS));
        let mut over = 1.0;
        for round in 0..ROUNDS {
            let mut wrong = zero;
            for colour in 0..2 {
                let ([p0, p1], [f0, f1]) = (&mut s.pressure, &mut s.fills);
                let (own, other, fills, others) = if colour == 0 { (p0, &*p1, f0, &*f1) } else { (p1, &*p0, f1, &*f0) };
                let by = F8::all(over);
                for b in &s.blocks[colour] {
                    let (at, row) = (b.at as usize, self.wide / 2);
                    let near = [b.beside[0] as usize, b.beside[1] as usize, at - row, at + row];
                    let mut comes = b.brings;
                    for k in 0..4 {
                        comes = comes + b.lets[k] * F8::load(other, near[k]);
                    }
                    for k in 0..2 {
                        comes = comes + b.comes[k] * F8::load(others, b.from[k] as usize);
                    }
                    let (before, filled) = (F8::load(own, at), F8::load(fills, at));
                    let surplus = comes - b.drags;
                    let full = surplus.gt(zero);
                    let new = (surplus * b.per_all).min(most);
                    let pressed = (before + by * (new - before)).max(zero).min(most);
                    // Without pressure the face only takes along what is more than the gap holds: the rest stays on the part.
                    let takes = (comes * b.per_drags).max(zero);
                    let off = full.pick((new - before).abs() * b.all, ((takes - filled).abs() * b.drags).max(before * b.all));
                    wrong = wrong.max(b.takes.pick(off, zero));
                    b.takes.and(full).pick(pressed, zero).store(own, at);
                    b.takes.pick(full.pick(one, takes), zero).store(fills, at);
                }
                // From even steps to the best for many rounds (Chebyshev).
                over = if round == 0 && colour == 0 { 1.0 / (1.0 - 0.5 * REACH) } else { 1.0 / (1.0 - 0.25 * REACH * over) };
            }
            if wrong.most() < exact && round > 1 {
                break;
            }
        }
        self.scatter();
    }

    /// Sets the equations of the cells up, sorted by colour.
    #[inline(always)]
    fn gather(&mut self, push: &Push) {
        let (dx, w, half) = (self.cell, self.wide, self.wide / 2);
        let area = dx * dx / push.dt;
        let (f, c, s) = (&self.flows, &self.cells, &mut self.solver);
        let speed = push.speed.map(|v| v * dx);
        for colour in 0..2 {
            s.blocks[colour].clear();
            for y in PAD..self.n + PAD {
                let first = (y + colour) & 1;
                for b in (0..half).step_by(WIDE) {
                    let (i, at) = (y * w + 2 * b + first, y * half + b);
                    // Every second cell from the one before `i` or `i` itself on.
                    let slides = second(&f.slides, i);
                    let takes = second(&f.film, i).gt(F8::ZERO).and(slides.gt(F8::ZERO));
                    let before = takes.pick(second(&f.pressure, i), F8::ZERO);
                    before.store(&mut s.pressure[colour], at);
                    let fills = before.gt(F8::ZERO).pick(F8::all(1.0), takes.pick(second(&f.fills, i), F8::ZERO));
                    fills.store(&mut s.fills[colour], at);
                    if !takes.any() {
                        continue;
                    }
                    let beside = [at - 1 + first, at + first];
                    let lets = [second(&f.lets[0], i - 1), second(&f.lets[0], i), second(&f.lets[1], i - w), second(&f.lets[1], i)];
                    // What the face drags in from the cell behind, and out to the one before.
                    let (mut comes, mut drags, mut from) = ([F8::ZERO; 2], F8::ZERO, [0; 2]);
                    for (axis, step) in [1, w].into_iter().enumerate() {
                        let v = speed[axis];
                        let sides = [second(&f.pulls[axis], i - step), second(&f.pulls[axis], i)];
                        let near = if axis == 0 { beside } else { [at - half, at + half] };
                        let (back, front) = if v >= 0.0 { (0, 1) } else { (1, 0) };
                        comes[axis] = F8::all(v.abs()) * sides[back];
                        drags = drags + F8::all(v.abs()) * sides[front];
                        from[axis] = near[back] as u32;
                    }
                    let all = F8::all(1e-20) + lets[0] + lets[1] + lets[2] + lets[3];
                    let brings = (second(&c.thick, i) - takes.pick(second(&f.gap, i), F8::ZERO)) * F8::all(area) + second(&f.source, i);
                    s.blocks[colour].push(Block {
                        at: at as u32,
                        beside: beside.map(|b| b as u32),
                        from,
                        takes,
                        lets,
                        comes,
                        brings,
                        all,
                        drags,
                        per_all: F8::all(1.0) / all,
                        per_drags: drags.gt(F8::ZERO).pick(F8::all(1.0) / drags, F8::ZERO),
                    });
                }
            }
        }
    }

    /// Puts the pressures back where they belong.
    #[inline(always)]
    fn scatter(&mut self) {
        let (w, half, s, f) = (self.wide, self.wide / 2, &self.solver, &mut self.flows);
        for y in PAD..self.n + PAD {
            // The colour of the first cell of the row.
            let first = y & 1;
            for (from, to) in [(&s.pressure, &mut f.pressure), (&s.fills, &mut f.fills)] {
                let row = y * half..(y + 1) * half;
                let (even, odd) = (&from[first][row.clone()], &from[1 - first][row]);
                for ((two, a), b) in to[y * w..(y + 1) * w].chunks_exact_mut(2).zip(even).zip(odd) {
                    (two[0], two[1]) = (*a, *b);
                }
            }
        }
    }

    /// The shear in every layer and the heat it makes, from the flow just found. Gives the force on the part, N.
    #[inline(always)]
    fn shear(&mut self, push: &Push) -> [f32; 3] {
        let mut force = [0.0f32; 3];
        let area = F8::all(self.cell * self.cell * 1e-6);
        let (f, w) = (&self.flows, self.wide);
        let (zero, one, two) = (F8::ZERO, F8::all(1.0), F8::all(2.0));
        let per = F8::all(0.5 / self.cell);
        for i in (PAD * w..(self.n + PAD) * w).step_by(WIDE) {
            let slides = F8::load(&f.slides, i);
            let live = slides.gt(zero);
            if !live.any() {
                continue;
            }
            let pressure = F8::load(&f.pressure, i);
            // Slope of the pressure within a cell, Pa/mm: the one that drives what goes through its sides. Next to a narrow place most of the
            // pressure falls there and not here.
            let mut falls = [zero; 4];
            for (k, j) in [i + 1, i - 1, i + w, i - w].into_iter().enumerate() {
                let near = F8::load(&f.slides, j);
                let share = F8::load(&f.film, j).gt(zero).pick(two * near / (slides + near), one - F8::load(&f.shut, j));
                falls[k] = share * (F8::load(&f.pressure, j) - pressure);
            }
            let slope = [per * (falls[0] - falls[1]), per * (falls[2] - falls[3])];
            let share = F8::load(&f.under, i) * F8::load(&f.fills, i) / F8::load(&f.eases, i);
            let (turns, d) = (F8::load(&f.turns, i), F8::load(&f.high, i) / F8::all(LAYERS as f32));
            let drag = [share * F8::all(push.speed[0]), share * F8::all(push.speed[1])];
            for k in 0..LAYERS {
                let z = F8::all(k as f32 + 0.5) * d - turns;
                let t = [drag[0] + slope[0] * z, drag[1] + slope[1] * z];
                let t = (t[0] * t[0] + t[1] * t[1]).sqrt();
                let rate = t / F8::load(&self.eta[k], i);
                live.pick(rate, F8::load(&self.rates[k], i)).store(&mut self.rates[k], i);
                live.pick(t.min(F8::all(SLIPS)) * rate, F8::load(&self.rubs[k], i)).store(&mut self.rubs[k], i);
            }
            // The part feels no more than the melt can carry before it slips.
            let foot = [drag[0] - slope[0] * turns, drag[1] - slope[1] * turns];
            let long = (foot[0] * foot[0] + foot[1] * foot[1]).sqrt();
            let slips = live.pick((F8::all(SLIPS) / long.max(one)).min(one) * area, zero);
            for k in 0..2 {
                force[k] += live.pick(foot[k] * slips, zero).sum();
            }
            force[2] += live.pick(pressure * area, zero).sum();
        }
        force
    }

    /// The melt that goes through every layer of the sides between the cells in a step.
    #[inline(always)]
    fn sides(&mut self, push: &Push) {
        let (f, c, w) = (&self.flows, &self.cells, self.wide);
        let zero = F8::ZERO;
        for i in (PAD * w..(self.n + PAD) * w).step_by(WIDE) {
            let film = F8::load(&f.film, i).gt(zero);
            let wet = F8::load(&c.thick, i) + F8::load(&f.source, i);
            for (axis, j) in [i + 1, i + w].into_iter().enumerate() {
                let next = F8::load(&f.film, j).gt(zero);
                let some = (wet + F8::load(&c.thick, j) + F8::load(&f.source, j)).gt(zero).and(film.or(next));
                if !some.any() {
                    self.goes[axis].iter_mut().for_each(|g| zero.store(g, i));
                    continue;
                }
                let v = push.speed[axis];
                let falls = F8::load(&f.pressure, i) - F8::load(&f.pressure, j);
                let pushed = some.pick(F8::load(&f.lets[axis], i) * falls * F8::all(push.dt), zero);
                let fills = F8::load(&f.fills, if v > 0.0 { i } else { j });
                let dragged = some.pick(F8::all(v * self.cell * push.dt) * F8::load(&f.pulls[axis], i) * fills, zero);
                // The layers share it as in the cell it comes from, or in the one that is below the face.
                let forward = pushed.gt(zero);
                let along = if v > 0.0 { film } else { next.not() };
                let from = film.and(forward.or(next.not()));
                for k in 0..LAYERS {
                    let p = from.pick(F8::load(&self.pushed[k], i), F8::load(&self.pushed[k], j));
                    let d = along.pick(F8::load(&self.dragged[k], i), F8::load(&self.dragged[k], j));
                    (pushed * p + dragged * d).store(&mut self.goes[axis][k], i);
                }
            }
        }
    }

    /// Moves the melt by the flow that was found, and its heat with it. What goes out of one cell comes into the next, so nothing
    /// is lost. Gives the heat that the face and the friction added, J.
    #[inline(always)]
    fn carry(&mut self, push: &Push, curve: &Curve) -> f32 {
        self.sides(push);
        let mut heat = self.share_out(push, curve);
        // Against the way the melt goes, so that what a cell needs is new already.
        let back = push.speed[1] < 0.0;
        for _ in 0..HEATS {
            let mut wrong = F8::ZERO;
            for k in 0..self.work.len() {
                let w = &self.work[if back { self.work.len() - 1 - k } else { k }];
                let i = w.at as usize;
                let near = [i - 1, i + 1, i - self.wide, i + self.wide];
                let mut now = [F8::ZERO; LAYERS];
                let mut last = F8::ZERO;
                for k in 0..LAYERS {
                    let t = &self.cells.temps[k];
                    let mut sum = w.own[k] + w.below[k] * last;
                    for s in 0..4 {
                        sum = sum + w.into[s][k] * F8::load(t, near[s]);
                    }
                    last = sum * w.per[k];
                    now[k] = last;
                }
                for k in (0..LAYERS - 1).rev() {
                    now[k] = now[k] + w.above[k] * now[k + 1];
                }
                for k in 0..LAYERS {
                    let t = &mut self.cells.temps[k];
                    let was = F8::load(t, i);
                    let new = w.wet.pick(now[k], was);
                    wrong = wrong.max((new - was).abs());
                    new.store(t, i);
                }
            }
            if wrong.most() < STILL {
                break;
            }
        }
        let metal = F8::all(self.face.metal_c);
        for w in &self.work {
            let top = F8::load(&self.cells.temps[LAYERS - 1], w.at as usize);
            heat += curve.holds * (w.metal * (metal - top)).sum();
        }
        heat
    }

    /// How much melt every cell has after the step, and the equations for its heat. Gives the heat of the friction, J.
    #[inline(always)]
    fn share_out(&mut self, push: &Push, curve: &Curve) -> f32 {
        let (f, c, w) = (&self.flows, &mut self.cells, self.wide);
        let (zero, area) = (F8::ZERO, self.cell * self.cell);
        let (spread, few) = (curve.spreads() * area * push.dt, F8::all(1e-9));
        let mut heat = 0.0;
        self.work.clear();
        for i in (PAD * w..(self.n + PAD) * w).step_by(WIDE) {
            let mut into = [[zero; LAYERS]; 4];
            let mut net = [zero; LAYERS];
            let comes = F8::load(&f.source, i) * F8::all(push.dt);
            let mut more = comes;
            for k in 0..LAYERS {
                let [x, y] = [&self.goes[0][k], &self.goes[1][k]];
                let sides = [F8::load(x, i - 1), -F8::load(x, i), F8::load(y, i - w), -F8::load(y, i)];
                net[k] = sides[0] + sides[1] + sides[2] + sides[3];
                more = more + net[k];
                for s in 0..4 {
                    into[s][k] = sides[s].max(zero);
                }
            }
            let before = F8::load(&c.thick, i) * F8::all(area);
            let after = (before + more).max(zero);
            let wet = after.gt(few);
            wet.pick(after / F8::all(area), zero).store(&mut c.thick, i);
            if !wet.any() {
                continue;
            }
            let per_layer = F8::all(1.0 / LAYERS as f32);
            let (was, is) = (before * per_layer, after * per_layer);
            let d = is / F8::all(area);
            let since = F8::load(&c.since, i) + wet.pick(F8::all(push.dt), zero);
            since.store(&mut c.since, i);
            let film = F8::load(&f.film, i).gt(zero).and(wet);
            let deep = (F8::all(std::f32::consts::PI * curve.spreads()) * since).sqrt();
            let under = F8::all(spread) / (F8::all(0.5) * d + deep);
            let between = wet.pick(F8::all(spread) / d, zero);
            let metal = film.and(comes.gt(zero).not()).pick(F8::load(&f.fills, i) * F8::all(2.0) * between, zero);
            let mut mouth = zero;
            let away = F8::load(&f.away, i);
            for k in 0..WIDE {
                mouth.0[k] = ring(push.rings, away.0[k] / self.face.bore)[0];
            }
            let mut one =
                Work { at: i as u32, wet, into, own: [zero; LAYERS], below: [zero; LAYERS], per: [zero; LAYERS], above: [zero; LAYERS], metal };
            // All layers stay as thick as each other, so melt goes up and down between them.
            let mut up = zero;
            for k in 0..LAYERS {
                let rubs = film.pick(F8::load(&self.rubs[k], i) * F8::all(1e-9 * push.dt) * is, zero);
                heat += rubs.sum();
                let mut own = was * F8::load(&c.temps[k], i) + rubs / F8::all(curve.holds);
                let mut mass = was + into[0][k] + into[1][k] + into[2][k] + into[3][k];
                let mut below = zero;
                if k > 0 {
                    below = up.max(zero) + between;
                    mass = mass + below;
                } else {
                    own = own + under * F8::load(&c.ground, i);
                    mass = mass + under;
                }
                up = up + net[k] + was - is;
                let falls = (-up).max(zero);
                let mut above = zero;
                if k + 1 < LAYERS {
                    above = falls + between;
                    mass = mass + above;
                } else {
                    own = own + falls * mouth + metal * F8::all(self.face.metal_c);
                    mass = mass + falls + metal;
                }
                // Gauss's elimination from the part up.
                let last = if k > 0 { one.above[k - 1] } else { zero };
                let per = F8::all(1.0) / wet.pick(mass - below * last, F8::all(1.0));
                (one.own[k], one.below[k], one.per[k], one.above[k]) = (own, below, per, above * per);
            }
            self.work.push(one);
        }
        heat
    }
}

/// Every second number from `at` on.
#[inline(always)]
fn second(from: &[f32], at: usize) -> F8 {
    let from = &from[at..at + 2 * WIDE - 1];
    let mut out = [0.0; WIDE];
    for k in 0..WIDE {
        out[k] = from[2 * k];
    }
    F8(out)
}

/// The ring a place `r` radii from the middle lies in.
#[inline(always)]
fn ring(rings: &[[f32; 2]], r: f32) -> [f32; 2] {
    let k = ((r * r * rings.len() as f32) as usize).min(rings.len().saturating_sub(1));
    rings.get(k).copied().unwrap_or([0.0, 1.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::PLA;

    /// A melt that does not thin, of so many Pa·s at every temperature.
    fn plain(eta: f32) -> Curve {
        // The thinning begins far away.
        Curve { rest: vec![[eta.log2() - 60.0; 2]; 420], tau: 2f32.powi(60), thins: 1.0, ..Curve::new(&PLA) }
    }

    /// The cross-section a straight line of 8 bores leaves behind: width, height, force down, pressure, melt lost, temperatures.
    struct Line {
        wide: f32,
        high: f32,
        force: f32,
        pressure: f32,
        lost: f64,
        temps: [f32; LAYERS],
    }

    /// A line along x on a flat plate: `face` radii, `gap`, `speed`, and the flow in mm³/s.
    fn line(curve: &Curve, face: Face, across: f32, [gap, speed, flow]: [f32; 3], temps: [f32; 2]) -> Line {
        let mut film = Film::new(face, 2.0 * face.bore / across);
        let ground = |_: [i32; 2]| Ground { top: 0.0, temp: temps[1] };
        let step = film.cell;
        let long = 16.0 * face.bore;
        let mut left = Vec::new();
        film.start([0.0; 2], &ground);
        let count = (long / step) as usize;
        let (mut force, mut pressure, mut counted) = (0.0, 0.0, 0.0);
        for k in 1..=count {
            let push = Push {
                to: [k as f32 * step, 0.3 * step],
                height: gap,
                dt: step / speed,
                speed: [speed, 0.0],
                volume: flow * step / speed,
                rings: &[[temps[0], 1.6], [temps[0], 1.2], [temps[0], 0.8], [temps[0], 0.4]],
                deep: 10.0,
            };
            let feels = film.step(&push, curve, &ground, &mut |l| left.push(l));
            if k > count / 2 {
                force += feels.force[2];
                pressure += feels.pressure;
                counted += 1.0;
            }
        }
        film.end(&mut |l| left.push(l));
        // The cells of a stretch in the middle, row by row.
        let mid = (0.55 * long / step) as i32;
        let mut rows = std::collections::BTreeMap::<i32, f32>::new();
        let (mut sum, mut warm) = (0.0, [0.0; LAYERS]);
        for l in left.iter().filter(|l| (l.cell[0] - mid).abs() <= 3) {
            *rows.entry(l.cell[1]).or_default() += l.thick / 7.0;
            sum += l.thick;
            (0..LAYERS).for_each(|k| warm[k] += l.thick * l.temps[k]);
        }
        let area: f32 = rows.values().sum::<f32>() * step;
        // As high as its middle, over the width where it is at least half as high.
        let near = rows.iter().filter(|(y, _)| y.abs() <= 3).map(|(_, h)| *h).collect::<Vec<_>>();
        let high = near.iter().sum::<f32>() / near.len() as f32;
        Line {
            wide: area / high + 0.2146 * high,
            high,
            force: force / counted,
            pressure: pressure / counted,
            lost: film.came - film.went,
            temps: warm.map(|w| w / sum),
        }
    }

    /// Comminal et al., Additive Manufacturing 20 (2018): the full flow around a nozzle of 1 mm with a face of 2 mm, 1000 Pa·s, 20 mm/s;
    /// read off the figures. Per gap: speed of the nozzle against the melt's, width, height, force in 0.084 N.
    const COMMINAL: [(f32, [[f32; 4]; 3]); 2] = [
        (0.4, [[0.5, 3.56, 0.545, 9.65], [0.75, 2.83, 0.43, 7.95], [1.0, 2.29, 0.405, 6.4]]),
        (0.6, [[0.5, 2.85, 0.64, 2.75], [0.75, 2.06, 0.605, 1.9], [1.0, 1.66, 0.565, 1.35]]),
    ];

    #[test]
    fn lines_come_out_as_in_the_full_flow_solution() {
        let face = Face { bore: 0.5, flat: 1.0, metal_c: 200.0 };
        for (gap, cases) in COMMINAL {
            for [ratio, wide, high, force] in cases {
                let flow = std::f32::consts::PI * 0.25 * 20.0 / ratio;
                let got = line(&plain(1000.0), face, 8.0, [gap, 20.0, flow], [200.0; 2]);
                let what = format!(
                    "gap {gap} ratio {ratio}: width {:.2} ({wide}), height {:.3} ({high}), force {:.2} ({force})",
                    got.wide,
                    got.high,
                    got.force / 0.084
                );
                println!("{what}");
                assert!((got.wide / wide - 1.0).abs() < 0.16 && (got.high / high - 1.0).abs() < 0.08, "{what}");
                assert!(got.lost.abs() < 1e-4, "{what}: lost {}", got.lost);
                // The force is no better than a factor of three, and of four in the high gap: a thin film knows nothing of the pressure it takes
                // to turn the melt around the edge of the bore.
                let off = got.force / 0.084 / force;
                assert!(off < 3.0 && off > if gap < 0.5 { 0.33 } else { 0.25 }, "{what}");
            }
        }
    }

    #[test]
    fn finer_cells_change_little_and_no_melt_is_lost() {
        let curve = Curve::new(&PLA);
        let face = Face { bore: 0.2, flat: 0.5, metal_c: 215.0 };
        for (speed, below) in [(20.0, 30.0), (100.0, 30.0), (300.0, 90.0)] {
            // As much as fills a line of 0.45 by 0.2 mm.
            let [coarse, fine] = [8.0, 16.0].map(|across| line(&curve, face, across, [0.2, speed, 0.082 * speed], [210.0, below]));
            for got in [&coarse, &fine] {
                println!("{speed} mm/s on {below} °C: {:.3} by {:.3} mm, {:.2} MPa, {:.0?}", got.wide, got.high, got.pressure * 1e-6, got.temps);
                assert!((got.wide - 0.45).abs() < 0.02 && (got.high - 0.2).abs() < 0.004 && got.lost.abs() < 1e-5);
                // Cold below, warm above, and nowhere warmer than friction could make it.
                assert!(got.temps[0] < got.temps[LAYERS - 1] && got.temps.iter().all(|t| *t < 230.0));
            }
            assert!((coarse.wide / fine.wide - 1.0).abs() < 0.05);
        }
    }

    #[test]
    fn the_melt_slips_before_it_drags_the_part_away() {
        // Ten times too much plastic on a cold plate, with walls beside the way: pressures as high as they get.
        let curve = Curve::new(&PLA);
        let face = Face { bore: 0.2, flat: 0.5, metal_c: 215.0 };
        let mut film = Film::new(face, 0.05);
        let ground = |c: [i32; 2]| Ground { top: if c[1].abs() > 4 { 0.25 } else { 0.0 }, temp: 30.0 };
        film.start([0.0; 2], &ground);
        let mut most = 0.0f32;
        for k in 1..=100 {
            let push = Push {
                to: [k as f32 * 0.05, 0.0],
                height: 0.2,
                dt: 0.05 / 300.0,
                speed: [300.0, 0.0],
                volume: 0.82 * 0.05,
                rings: &[[210.0, 1.0]],
                deep: 10.0,
            };
            let feels = film.step(&push, &curve, &ground, &mut |_| ());
            most = most.max(feels.force[0].hypot(feels.force[1]));
        }
        println!("up to {most:.2} N");
        // One MPa on the window of 1.5 by 1.5 mm.
        assert!(most > 0.1 && most < 2.5, "{most}");
    }

    #[test]
    fn more_melt_and_a_lower_nozzle_press_harder() {
        let curve = Curve::new(&PLA);
        let face = Face { bore: 0.2, flat: 0.5, metal_c: 215.0 };
        let run = |gap: f32, area: f32| line(&curve, face, 8.0, [gap, 100.0, area * 100.0], [210.0, 60.0]);
        let (usual, more, low) = (run(0.2, 0.082), run(0.2, 0.123), run(0.12, 0.082));
        assert!(more.pressure > 1.2 * usual.pressure && low.pressure > 2.0 * usual.pressure);
        assert!(more.wide > 1.3 * usual.wide && low.wide > 1.4 * usual.wide && low.high < 0.13);
    }
}
