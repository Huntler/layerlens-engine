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

use crate::materials::MaterialProps;

/// Layers of the film, from the part up to the nozzle.
pub(crate) const LAYERS: usize = 6;
/// The window reaches so many cells past the nozzle's face.
const RIM: f32 = 5.0;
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
/// Rounds of the pressure solver in a step, its over-relaxation, and the share of the flow by which it may be wrong.
const ROUNDS: usize = 60;
const OVER: f32 = 1.6;
const EXACT: f32 = 2e-3;
/// Rounds of the solver for the heat in a step.
const HEATS: usize = 5;
/// Slowest shear the viscosity is looked up for, 1/s, and the stiffest a skin gets, Pa·s: more changes nothing.
const SLOWEST: f32 = 0.1;
const STIFFEST: f32 = 1e8;
/// Coldest and hottest temperature of the table of viscosities, °C.
const TABLE: [f32; 2] = [0.0, 420.0];

/// The viscosity of one melt, looked up quickly.
#[derive(Clone, Debug)]
pub(crate) struct Curve {
    /// Logarithm to the base of 2 of the viscosity at rest over the stress where thinning begins, 1/s, per kelvin from [`TABLE`] on.
    rest: Vec<f32>,
    tau: f32,
    thins: f32,
    /// Heat in a volume of melt, J/(mm³·K), and its conduction, W/(mm·K).
    holds: f32,
    conducts: f32,
}

impl Curve {
    pub fn new(material: &MaterialProps) -> Self {
        let p = &material.polymer;
        let rest = (0..=(TABLE[1] - TABLE[0]) as usize)
            .map(|k| p.rest(TABLE[0] + k as f32, material.set_temp_c).min(STIFFEST.log10()) * std::f32::consts::LOG2_10 - p.tau_pa.log2())
            .collect();
        Curve {
            rest,
            tau: p.tau_pa,
            thins: 1.0 - p.n,
            holds: material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3,
            conducts: p.conducts * 1e-3,
        }
    }

    /// Viscosity, Pa·s, at a temperature and a shear rate (Cross).
    fn at(&self, temp: f32, rate: f32) -> f32 {
        let t = (temp - TABLE[0]).clamp(0.0, TABLE[1] - TABLE[0] - 1.0);
        let k = t as usize;
        let rest = self.rest[k] + (self.rest[k + 1] - self.rest[k]) * (t - k as f32);
        let thin = 1.0 + power(self.thins * (rest + log(rate.max(SLOWEST))));
        self.tau * (power(rest) / thin)
    }

    /// How fast heat spreads, mm²/s.
    fn spreads(&self) -> f32 {
        self.conducts / self.holds
    }
}

/// Logarithm to the base of 2 of a positive number, to 1e-4: a viscosity needs no more, and is needed often.
fn log(x: f32) -> f32 {
    let bits = x.to_bits();
    let m = f32::from_bits(bits & 0x007f_ffff | 0x3f80_0000);
    let part = -2.741_793_9 + m * (2.821_202_6 + m * (-1.469_956_8 + m * (0.447_179_55 - m * 0.056_570_85)));
    (bits >> 23) as f32 - 126.0 + part
}

/// 2 to the power of `x`, to 1e-5 of it.
fn power(x: f32) -> f32 {
    let x = x.clamp(-120.0, 120.0);
    // Without the call that `floor` is on old processors.
    let whole = (x + 128.0) as i32 - 128;
    let f = x - whole as f32;
    let part = 1.000_002_6 + f * (0.693_003_83 + f * (0.241_442_75 + f * (0.052_011_46 + f * 0.013_534_17)));
    f32::from_bits(((whole + 127) as u32) << 23) * part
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

/// One cell of the window, which stays where it is on the part.
#[derive(Clone, Copy, Debug)]
struct Cell {
    ground: Ground,
    /// Thickness of the melt, mm, and how long it has been there, s.
    thick: f32,
    since: f32,
    temps: [f32; LAYERS],
    /// The gap up to the nozzle's height, mm, and whether there is nothing to hold the melt.
    room: f32,
    hangs: bool,
    /// How much of the melt was part of the ground, mm.
    dug: f32,
}

/// How the melt can move at a place below the nozzle. Stays with the nozzle.
#[derive(Clone, Copy, Debug, Default)]
struct Flows {
    pressure: f32,
    /// How far the melt touches the face, which then drags it along: 1 below pressure, 0 where the gap is not full.
    fills: f32,
    /// `S` in mm³/(Pa·s), and `C` in mm.
    slides: f32,
    dragged: f32,
    gap: f32,
    /// Melt that comes out of the bore here, mm³/s.
    source: f32,
    kind: Kind,
    /// Outside of the flat face.
    open: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    /// Away from the nozzle, or nothing below: melt lies free.
    #[default]
    Free,
    /// Between the face and the part.
    Film,
    /// No room.
    Shut,
}

/// The melt around the nozzle.
pub(crate) struct Film {
    pub face: Face,
    pub cell: f32,
    /// Cells along a side.
    n: usize,
    /// Cell of the landscape in the middle of the window.
    mid: [i32; 2],
    cells: Vec<Cell>,
    flows: Vec<Flows>,
    /// Viscosity of every layer, Pa·s, and its shear rate in the last step, 1/s.
    eta: Vec<[f32; LAYERS]>,
    rates: Vec<[f32; LAYERS]>,
    /// Heat the friction makes in every layer, W/m³, and the shares of a layer in what pressure pushes and the face drags.
    rubs: Vec<[f32; LAYERS]>,
    shares: Vec<[[f32; 2]; LAYERS]>,
    /// Temperatures before the step.
    old: Vec<[f32; LAYERS]>,
    /// Room to work in.
    ways: Vec<Ways>,
    work: Vec<Work>,
    sides: Vec<[[f32; LAYERS]; 2]>,
    /// Melt that has come out and has been left behind so far, mm³.
    pub came: f64,
    pub went: f64,
}

const DRY: Cell =
    Cell { ground: Ground { top: f32::NEG_INFINITY, temp: 0.0 }, thick: 0.0, since: 0.0, temps: [0.0; LAYERS], room: 0.0, hangs: false, dug: 0.0 };

impl Film {
    /// A nozzle that is not anywhere yet. `cell`: size of the cells, mm.
    pub fn new(face: Face, cell: f32) -> Self {
        let half = (face.flat / cell + RIM).ceil() as usize;
        let n = 2 * half + 1;
        Film {
            face,
            cell,
            n,
            mid: [0; 2],
            cells: vec![DRY; n * n],
            flows: vec![Flows::default(); n * n],
            eta: vec![[1e3; LAYERS]; n * n],
            rates: vec![[100.0; LAYERS]; n * n],
            rubs: vec![[0.0; LAYERS]; n * n],
            shares: vec![[[1.0 / LAYERS as f32; 2]; LAYERS]; n * n],
            old: vec![[0.0; LAYERS]; n * n],
            ways: Vec::new(),
            work: Vec::new(),
            sides: Vec::new(),
            came: 0.0,
            went: 0.0,
        }
    }

    /// The cell of the landscape a point lies in.
    pub fn cell_of(&self, p: [f32; 2]) -> [i32; 2] {
        p.map(|v| (v / self.cell).floor() as i32)
    }

    /// Middle of a cell of the landscape, mm.
    pub fn middle(&self, cell: [i32; 2]) -> [f32; 2] {
        cell.map(|c| (c as f32 + 0.5) * self.cell)
    }

    fn global(&self, i: usize) -> [i32; 2] {
        let half = (self.n / 2) as i32;
        [self.mid[0] + (i % self.n) as i32 - half, self.mid[1] + (i / self.n) as i32 - half]
    }

    /// Sets the nozzle down at a point, with no melt below it.
    pub fn start(&mut self, at: [f32; 2], ground: &dyn Fn([i32; 2]) -> Ground) {
        self.mid = self.cell_of(at);
        self.flows.fill(Flows::default());
        for i in 0..self.cells.len() {
            self.cells[i] = Cell { ground: ground(self.global(i)), ..DRY };
        }
    }

    /// Lifts the nozzle off: all melt stays where it is.
    pub fn end(&mut self, left: &mut dyn FnMut(Left)) {
        for i in 0..self.cells.len() {
            self.leave(i, left);
            (self.cells[i].thick, self.cells[i].dug) = (0.0, 0.0);
        }
    }

    fn leave(&mut self, i: usize, left: &mut dyn FnMut(Left)) {
        let c = self.cells[i];
        if c.thick > 0.0 {
            self.went += f64::from(c.thick * self.cell * self.cell);
            left(Left { cell: self.global(i), ground: c.ground.top, thick: c.thick, room: c.room, hangs: c.hangs, dug: c.dug, temps: c.temps });
        }
    }

    /// Moves the window along with the nozzle.
    fn follow(&mut self, to: [i32; 2], ground: &dyn Fn([i32; 2]) -> Ground, left: &mut dyn FnMut(Left)) {
        let by = [to[0] - self.mid[0], to[1] - self.mid[1]];
        if by == [0, 0] {
            return;
        }
        let n = self.n as i32;
        for i in 0..self.cells.len() {
            let (x, y) = ((i as i32) % n - by[0], (i as i32) / n - by[1]);
            if x < 0 || y < 0 || x >= n || y >= n {
                self.leave(i, left);
            }
        }
        self.mid = to;
        // From the side it moves to, so that nothing is overwritten before it is read.
        let count = self.cells.len();
        let forward = by[1] > 0 || by[1] == 0 && by[0] > 0;
        for k in 0..count {
            let i = if forward { k } else { count - 1 - k };
            let (x, y) = ((i as i32) % n + by[0], (i as i32) / n + by[1]);
            self.cells[i] =
                if x < 0 || y < 0 || x >= n || y >= n { Cell { ground: ground(self.global(i)), ..DRY } } else { self.cells[(y * n + x) as usize] };
        }
    }

    /// One step of the nozzle, no longer than about a cell.
    pub fn step(&mut self, push: &Push, curve: &Curve, ground: &dyn Fn([i32; 2]) -> Ground, left: &mut dyn FnMut(Left)) -> Feels {
        self.follow(self.cell_of(push.to), ground, left);
        let stuck = if self.shape(push) { 0.0 } else { push.volume };
        self.came += f64::from(push.volume - stuck);
        // The viscosity depends on the flow and the flow on the viscosity: that of the step before is nearly the same.
        self.thin(push, curve);
        self.press(push);
        let force = self.shear(push);
        let warms = self.carry(push, curve);
        let (mut sum, mut weight) = (0.0, 0.0);
        for f in &self.flows {
            sum += f.pressure * f.source;
            weight += f.source;
        }
        Feels { pressure: if weight > 0.0 { sum / weight } else { 0.0 }, force, warms, stuck }
    }

    /// What is below the nozzle now, and where the melt comes out. False if it cannot.
    fn shape(&mut self, push: &Push) -> bool {
        let (face, dx, n) = (self.face, self.cell, self.n);
        let mut sum = 0.0;
        for i in 0..self.cells.len() {
            let m = self.middle(self.global(i));
            let r = (m[0] - push.to[0]).hypot(m[1] - push.to[1]);
            let c = &mut self.cells[i];
            let room = push.height - c.ground.top;
            let least = MELTS * 2.0 * face.bore;
            let out = (r - face.flat).max(0.0);
            let edge = [i % n, i / n].iter().any(|k| *k == 0 || k + 1 == n);
            let touches = room + CONE * out;
            if touches < least && touches > -BLOCKS && !edge {
                let dug = least - touches;
                let share = dug / (dug + c.thick);
                c.temps = c.temps.map(|t| t + (c.ground.temp - t) * share);
                (c.thick, c.dug, c.ground.top) = (c.thick + dug, c.dug + dug, c.ground.top - dug);
                self.came += f64::from(dug * dx * dx);
            }
            let gap = (push.height - c.ground.top + RISES * out).max(if touches > -BLOCKS { least } else { 0.0 });
            let f = &mut self.flows[i];
            f.kind = match gap {
                _ if edge || room > push.deep => Kind::Free,
                g if g < 0.99 * least => Kind::Shut,
                _ => Kind::Film,
            };
            (f.gap, f.open) = (gap, r > face.flat);
            (c.room, c.hangs) = ((push.height - c.ground.top).clamp(0.0, push.deep), room > push.deep);
            // Part of the cell that is below the bore, and how fast the melt comes out there: where there is room, as what a gap lets
            // through grows with its cube.
            let covers = ((face.bore - r) / dx + 0.5).clamp(0.0, 1.0);
            f.source = if covers > 0.0 && f.kind != Kind::Shut {
                covers * ring(push.rings, r / face.bore)[1] * (gap.min(push.deep) / push.deep).powi(3)
            } else {
                0.0
            };
            sum += f.source;
            if f.kind != Kind::Film {
                f.pressure = 0.0;
            }
        }
        let flow = push.volume / push.dt;
        for f in &mut self.flows {
            f.source *= if sum > 0.0 { flow / sum } else { 0.0 };
        }
        sum > 0.0
    }

    /// Slope of the pressure within a cell, Pa/mm: the one that drives what goes through its sides. Next to a narrow place most of the
    /// pressure falls there and not here.
    fn slope(&self, i: usize) -> [f32; 2] {
        let f = &self.flows[i];
        let to = |j: usize| {
            let near = &self.flows[j];
            let part = match near.kind {
                Kind::Film if f.slides > 0.0 => 2.0 * near.slides / (f.slides + near.slides),
                Kind::Film | Kind::Free => 1.0,
                Kind::Shut => 0.0,
            };
            part * (near.pressure - f.pressure) / self.cell
        };
        [0.5 * (to(i + 1) - to(i - 1)), 0.5 * (to(i + self.n) - to(i - self.n))]
    }

    /// Works out the viscosities from the shear rates of the last step, and from them how easily the melt moves.
    fn thin(&mut self, push: &Push, curve: &Curve) {
        let hot = push.rings.first().map_or(self.face.metal_c, |r| r[0]);
        for i in 0..self.flows.len() {
            if self.flows[i].kind != Kind::Film {
                continue;
            }
            // No melt here and none that could come.
            if self.cells[i].thick <= 0.0 && self.flows[i].source <= 0.0 && self.dry(i) {
                (self.flows[i].slides, self.flows[i].dragged) = (0.0, 0.0);
                continue;
            }
            // Where there is no melt yet, what comes next is as warm as the nozzle's.
            let temps = if self.cells[i].thick > 0.0 { self.cells[i].temps } else { [hot; LAYERS] };
            self.eta[i] = std::array::from_fn(|k| curve.at(temps[k], self.rates[i][k]).min(SLIPS / self.rates[i][k].max(SLOWEST)));
            let h = self.flows[i].gap + self.mouth(i, push.to);
            let d = h / LAYERS as f32;
            let f = sums(&self.eta[i], d);
            self.flows[i].slides = f[2] - f[1] * f[1] / f[0];
            self.flows[i].dragged = h - f[1] / f[0];
            if self.flows[i].open {
                // Nothing holds the melt from above here: a film with a free surface carries four times as much, and nothing drags it.
                (self.flows[i].slides, self.flows[i].dragged) = (4.0 * self.flows[i].slides, 0.0);
            }
            self.shares[i] = shares(&self.eta[i], d, f);
        }
    }

    /// The shear in every layer and the heat it makes, from the flow just found. Gives the force on the part, N.
    fn shear(&mut self, push: &Push) -> [f32; 3] {
        let mut force = [0.0f32; 3];
        let area = self.cell * self.cell * 1e-6;
        for i in 0..self.flows.len() {
            if self.flows[i].kind != Kind::Film || self.flows[i].slides <= 0.0 {
                continue;
            }
            let d = (self.flows[i].gap + self.mouth(i, push.to)) / LAYERS as f32;
            let f = sums(&self.eta[i], d);
            let slope = self.slope(i);
            let share = if self.flows[i].open { 0.0 } else { self.flows[i].fills };
            let stress = |z: f32| [0, 1].map(|k| share * push.speed[k] / f[0] + slope[k] * (z - f[1] / f[0]));
            for k in 0..LAYERS {
                let t = stress((k as f32 + 0.5) * d);
                let t = t[0].hypot(t[1]);
                self.rates[i][k] = t / self.eta[i][k];
                self.rubs[i][k] = t.min(SLIPS) * self.rates[i][k];
            }
            // The part feels no more than the melt can carry before it slips.
            let foot = stress(0.0);
            let slips = (SLIPS / foot[0].hypot(foot[1]).max(1.0)).min(1.0) * area;
            force[0] += foot[0] * slips;
            force[1] += foot[1] * slips;
            force[2] += self.flows[i].pressure * area;
        }
        force
    }

    /// Nothing is wet within two cells.
    fn dry(&self, i: usize) -> bool {
        let n = self.n;
        [1, n, 2, 2 * n].iter().all(|d| [i.checked_sub(*d), Some(i + d)].iter().flatten().all(|j| self.cells.get(*j).is_none_or(|c| c.thick <= 0.0)))
    }

    /// How much further up than the face the melt above the bore acts like one, mm.
    fn mouth(&self, i: usize, at: [f32; 2]) -> f32 {
        let m = self.middle(self.global(i));
        let r2 = (m[0] - at[0]).powi(2) + (m[1] - at[1]).powi(2);
        MOUTH * (self.face.bore * self.face.bore - r2).max(0.0).sqrt()
    }

    /// What lets melt through between two cells, mm³/(Pa·s), and how far the face drags it there, mm.
    fn between(&self, i: usize, j: usize) -> [f32; 2] {
        let (a, b) = (&self.flows[i], &self.flows[j]);
        match (a.kind, b.kind) {
            (Kind::Film, Kind::Film) => {
                // Half a cell of each, one after the other. The drag of a step in the ground counts by the side that lets less through.
                let sum = a.slides + b.slides;
                if sum <= 0.0 {
                    return [0.0; 2];
                }
                [2.0 * a.slides * b.slides / sum, (b.slides * a.dragged + a.slides * b.dragged) / sum]
            }
            (Kind::Film, Kind::Free) => [a.slides, 0.5 * a.dragged],
            (Kind::Free, Kind::Film) => [b.slides, 0.0],
            _ => [0.0; 2],
        }
    }

    /// The four neighbours of a cell, and the way to them.
    fn around(&self, i: usize) -> [(usize, usize, f32); 4] {
        [(i - 1, 0, -1.0), (i + 1, 0, 1.0), (i - self.n, 1, -1.0), (i + self.n, 1, 1.0)]
    }

    /// Finds pressure and filling together: Gauss and Seidel's rounds over all cells below the face.
    fn press(&mut self, push: &Push) {
        let (dx, n) = (self.cell, self.n);
        let mut ways = std::mem::take(&mut self.ways);
        ways.clear();
        for i in 0..self.flows.len() {
            let f = self.flows[i];
            if f.kind != Kind::Film {
                self.flows[i].fills = 0.0;
            } else if f.pressure > 0.0 {
                self.flows[i].fills = 1.0;
            }
            // Nor where there is no melt and none can come.
            if f.kind != Kind::Film || f.slides <= 0.0 {
                self.flows[i].fills = 0.0;
                continue;
            }
            let out = self.around(i).map(|(j, axis, sign)| {
                let [lets, drags] = self.between(i, j);
                let drags = push.speed[axis] * sign * drags * dx;
                // A slope over one cell acts on a side of one cell, so the size of the cell cancels.
                [lets, drags.max(0.0), (-drags).max(0.0)]
            });
            // What is there already and what comes out of the bore, and what the cell holds.
            let brings = self.cells[i].thick * dx * dx / push.dt + f.source;
            let holds = f.gap * dx * dx / push.dt;
            let (lets, drags) = out.iter().fold((1e-20, 0.0), |(l, d), w| (l + w[0], d + w[1]));
            ways.push(Ways { i, out, brings, holds, lets, drags });
        }
        let exact = EXACT * (push.volume / push.dt).max(1e-3);
        for round in 0..ROUNDS {
            let mut wrong = 0.0f32;
            for w in &ways {
                let near = [w.i - 1, w.i + 1, w.i - n, w.i + n];
                let comes = near.into_iter().zip(&w.out).fold(w.brings, |sum, (j, o)| {
                    let f = &self.flows[j];
                    sum + o[0] * f.pressure + o[2] * f.fills
                });
                let full = comes - w.holds - w.drags;
                let f = &mut self.flows[w.i];
                let before = f.pressure;
                if full > 0.0 {
                    let new = (full / w.lets).min(YIELDS);
                    wrong = wrong.max((new - before).abs() * w.lets);
                    (f.pressure, f.fills) = ((before + OVER * (new - before)).clamp(0.0, YIELDS), 1.0);
                } else {
                    // Without pressure the face only takes along what is more than the gap holds: the rest stays on the part.
                    let fills = if w.drags > 0.0 { ((comes - w.holds) / w.drags).max(0.0) } else { 0.0 };
                    wrong = wrong.max((fills - f.fills).abs() * w.drags).max(before * w.lets);
                    (f.pressure, f.fills) = (0.0, fills);
                }
            }
            if wrong < exact && round > 1 {
                break;
            }
        }
        self.ways = ways;
    }

    /// The melt that goes through a layer of the side between a cell and its neighbour in a step, mm³, and the rest of the layers.
    fn through(&self, i: usize, j: usize, speed: f32, dt: f32) -> [f32; LAYERS] {
        let [lets, drags] = self.between(i, j);
        let (a, b) = (&self.flows[i], &self.flows[j]);
        let pushed = lets * (a.pressure - b.pressure) * dt;
        let dragged = speed * drags * self.cell * dt * if speed > 0.0 { a.fills } else { b.fills };
        let from = |forward: bool| if (a.kind == Kind::Film) && (forward || b.kind != Kind::Film) { i } else { j };
        let (p, d) = (&self.shares[from(pushed > 0.0)], &self.shares[from(speed > 0.0)]);
        std::array::from_fn(|k| pushed * p[k][0] + dragged * d[k][1])
    }

    /// Moves the melt by the flow that was found, and its heat with it. What goes out of one cell comes into the next, so nothing
    /// is lost. Gives the heat that the face and the friction added, J.
    fn carry(&mut self, push: &Push, curve: &Curve) -> f32 {
        let (n, area) = (self.n, self.cell * self.cell);
        let mut sides = std::mem::take(&mut self.sides);
        sides.clear();
        sides.resize(self.cells.len(), [[0.0; LAYERS]; 2]);
        for (i, side) in sides.iter_mut().enumerate().take(self.cells.len() - n) {
            for (axis, j) in [(0, i + 1), (1, i + n)] {
                let wet = self.cells[i].thick + self.cells[j].thick + self.flows[i].source + self.flows[j].source > 0.0;
                if wet && (self.flows[i].kind == Kind::Film || self.flows[j].kind == Kind::Film) {
                    side[axis] = self.through(i, j, push.speed[axis], push.dt);
                }
            }
        }
        let mut work = std::mem::take(&mut self.work);
        work.clear();
        let mut heat = 0.0;
        let last = self.cells.len() - 1;
        for i in 0..self.cells.len() {
            let from = |by: usize, axis: usize| i.checked_sub(by).map_or(([0.0; LAYERS], i), |j| (sides[j][axis], j));
            let into: [([f32; LAYERS], usize); 4] =
                [from(1, 0), (sides[i][0].map(|v| -v), (i + 1).min(last)), from(n, 1), (sides[i][1].map(|v| -v), (i + n).min(last))];
            let comes = self.flows[i].source * push.dt;
            let layer = |k: usize| into.iter().map(|(v, _)| v[k]).sum::<f32>();
            let more = (0..LAYERS).map(layer).sum::<f32>() + comes;
            let before = self.cells[i].thick * area;
            if before + more <= 1e-9 {
                self.cells[i].thick = 0.0;
                continue;
            }
            let after = (before + more).max(0.0);
            let (was, is) = (before / LAYERS as f32, after / LAYERS as f32);
            // All layers stay as thick as each other, so melt goes up and down between them.
            let mut up = [0.0; LAYERS + 1];
            for k in 0..LAYERS {
                up[k + 1] = up[k] + layer(k) + was - is;
            }
            let (spread, d) = (curve.spreads() * area * push.dt, is / area);
            let cell = &mut self.cells[i];
            cell.thick = after / area;
            if after <= 1e-9 {
                continue;
            }
            cell.since += push.dt;
            let under = spread / (0.5 * d + (std::f32::consts::PI * curve.spreads() * cell.since).sqrt());
            let film = self.flows[i].kind == Kind::Film;
            let metal = if film && comes <= 0.0 { self.flows[i].fills * spread / (0.5 * d) } else { 0.0 };
            let rubs = self.rubs[i].map(|w| if film { w * 1e-9 * is * push.dt } else { 0.0 });
            heat += rubs.iter().sum::<f32>();
            work.push(Work { i, was, up, into, between: spread / d, under, metal, rubs });
        }
        let hot = |r: f32| ring(push.rings, r)[0];
        for round in 0..HEATS {
            for w in &work {
                let m = self.middle(self.global(w.i));
                let mouth = hot((m[0] - push.to[0]).hypot(m[1] - push.to[1]) / self.face.bore);
                let was = if round == 0 { self.cells[w.i].temps } else { self.old[w.i] };
                if round == 0 {
                    self.old[w.i] = was;
                }
                let mut temps = self.cells[w.i].temps;
                for k in 0..LAYERS {
                    let (mut mass, mut sum) = (w.was, w.was * was[k] + w.rubs[k] / curve.holds);
                    let mut mix = |v: f32, t: f32| {
                        if v > 0.0 {
                            mass += v;
                            sum += v * t;
                        }
                    };
                    for (v, j) in &w.into {
                        mix(v[k], self.cells[*j].temps[k]);
                    }
                    if k > 0 {
                        mix(w.up[k].max(0.0) + w.between, temps[k - 1]);
                    } else {
                        mix(w.under, self.cells[w.i].ground.temp);
                    }
                    if k + 1 < LAYERS {
                        mix((-w.up[k + 1]).max(0.0) + w.between, temps[k + 1]);
                    } else {
                        mix((-w.up[k + 1]).max(0.0), mouth);
                        mix(w.metal, self.face.metal_c);
                    }
                    if mass > 1e-12 {
                        temps[k] = sum / mass;
                    }
                }
                self.cells[w.i].temps = temps;
            }
        }
        heat += work.iter().map(|w| w.metal * curve.holds * (self.face.metal_c - self.cells[w.i].temps[LAYERS - 1])).sum::<f32>();
        (self.work, self.sides) = (work, sides);
        heat
    }
}

/// A cell in the solver for the pressure: per side `[what it lets through, what is dragged out, what is dragged in]`, in mm³/s per Pa or
/// per share filled.
#[derive(Clone, Copy)]
struct Ways {
    i: usize,
    out: [[f32; 3]; 4],
    brings: f32,
    holds: f32,
    lets: f32,
    drags: f32,
}

/// A cell in the solver for the heat. All in mm³ of melt that takes part.
#[derive(Clone, Copy)]
struct Work {
    i: usize,
    /// What a layer held, and what goes up through the floor of each layer.
    was: f32,
    up: [f32; LAYERS + 1],
    /// What comes in from the sides, and from which cell.
    into: [([f32; LAYERS], usize); 4],
    /// What conduction exchanges between two layers, with the part and with the metal.
    between: f32,
    under: f32,
    metal: f32,
    /// Heat of the friction, J.
    rubs: [f32; LAYERS],
}

/// The ring a place `r` radii from the middle lies in.
fn ring(rings: &[[f32; 2]], r: f32) -> [f32; 2] {
    let k = ((r * r * rings.len() as f32) as usize).min(rings.len().saturating_sub(1));
    rings.get(k).copied().unwrap_or([0.0, 1.0])
}

/// `F₀`, `F₁` and `F₂` of layers `d` mm thick.
fn sums(eta: &[f32; LAYERS], d: f32) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (k, eta) in eta.iter().enumerate() {
        let (z, flows) = ((k as f32 + 0.5) * d, d / eta);
        out[0] += flows;
        out[1] += flows * z;
        out[2] += flows * (z * z + d * d / 12.0);
    }
    out
}

/// Shares of each layer in what pressure pushes and in what the face drags along.
fn shares(eta: &[f32; LAYERS], d: f32, f: [f32; 3]) -> [[f32; 2]; LAYERS] {
    let (mut out, mut low, mut sum) = ([[0.0; 2]; LAYERS], [0.0; 2], [1e-30; 2]);
    let (mut flows, mut first) = (0.0, 0.0);
    for (k, eta) in eta.iter().enumerate() {
        flows += d / eta;
        first += d / eta * (k as f32 + 0.5) * d;
        let top = [(f[1] / f[0] * flows - first).max(0.0), flows / f[0]];
        for a in 0..2 {
            out[k][a] = low[a] + top[a];
            sum[a] += out[k][a];
        }
        low = top;
    }
    out.map(|o| [o[0] / sum[0], o[1] / sum[1]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::PLA;

    /// A melt that does not thin, of so many Pa·s at every temperature.
    fn plain(eta: f32) -> Curve {
        // The thinning begins far away.
        Curve { rest: vec![eta.log2() - 60.0; 421], tau: 2f32.powi(60), thins: 1.0, ..Curve::new(&PLA) }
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
