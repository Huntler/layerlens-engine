//! A filament in the air, from the nozzle until it is cold: a chain of pieces that cool from the outside in, flow, get stiff,
//! hang, are blown about, drawn out and torn, and stick where they touch something while they are hot.
//!
//! - **Heat.** Each piece has rings of its own temperature. The outer one loses heat to the air that passes it (Churchill and
//!   Bernstein), to still air (Churchill and Chu) and by radiation; heat flows between the rings and along the strand, and
//!   crystals set some free.
//! - **Forces.** Every ring is a Maxwell body, for its length and for its bend: as stiff as the plastic is at its temperature
//!   ([`Polymer::stiffness`](crate::polymer::Polymer)), and it forgets a strain in `3·η/E`. So one law covers melt, rubber and
//!   glass. Weight, inertia, the drag of the air and surface tension act on it. All of it is solved together, implicitly.
//! - **Touch.** A strand that is still tacky stays where it touches a line, the plate or itself; cold it slides off.
//!
//! Units: mm, g and s. A force is then in µN and a stress in Pa.

use crate::ground::{Ground, Slab};
use crate::materials::MaterialProps;
use crate::rng;

/// Rings of a cross-section, all of the same area.
const RINGS: usize = 3;
/// Gravity, mm/s².
const GRAVITY: f32 = 9810.0;
/// Time step, s, and how long one may get once nothing moves by more than `SMALL` mm in it.
const DT: f32 = 0.004;
const LONG: f32 = 0.032;
const SMALL: f32 = 0.05;
/// Most rounds of Newton's method in a step, which ends once nothing moves by more than `CLOSE` mm.
const ROUNDS: usize = 30;
/// A round that goes too far is shortened up to so many times.
const HALVES: usize = 12;
/// See `ROUNDS`, mm.
const CLOSE: f64 = 5e-4;
/// It also ends once a round gains less than this per point, nJ: a falling point gains 0.04 in a step.
const IDLE: f64 = 0.1;
/// Thickness of the layer of slow air on the plate, mm: `5·√(ν·x/U)` for air of 3 m/s that has gone along 100 mm of it.
const LAYER: f32 = 3.5;
/// A piece that flies turns by no more than this in a step.
const TURNS: f64 = 0.5;
/// A round moves no point further than this, mm.
const FAR: f64 = 1.5;
/// Surface tension of a polymer melt, µN/mm (typical: 0.035 N/m).
const TENSION: f32 = 35.0;
/// Share of the heat a black body would radiate (typical of plastics), and its constant, W/(m²·K⁴).
const EMITS: f32 = 0.92;
const STEFAN: f32 = 5.67e-8;
/// Air at 25 °C and how it changes per kelvin: conduction, W/(m·K), and kinematic viscosity, m²/s; its density, kg/m³, and Prandtl
/// number (table values).
const AIR_CONDUCTS: [f32; 2] = [0.026, 7.0e-5];
const AIR_THICK: [f32; 2] = [1.56e-5, 1.0e-7];
const AIR_DENSITY: f32 = 1.18;
const PRANDTL: f32 = 0.71;
/// The way the part fan blows at the nozzle: from the front and down; and the one at the side: along x (typical).
const PART_WAY: [f32; 3] = [0.0, 0.6, -0.8];
const SIDE_WAY: [f32; 3] = [1.0, 0.0, 0.0];
/// The jet fades over so many mm to the side and down, and how unsteady the air is (estimated).
const JET: [f32; 2] = [18.0, 15.0];
const GUSTS: f32 = 0.3;
/// A fan needs this long to change its speed, s (typical).
const SPINS: f32 = 1.0;
/// Heat that goes into plastic it lies on, W/(m²·K), through a quarter of its rim (typical of a loose contact).
const TOUCHES: f32 = 300.0;
/// Linear growth per kelvin of a melt against that of its glass (typical).
const SWELLS: f32 = 3.0;
/// Fully grown crystals stop the flow: by so many powers of ten (estimated).
const LOCKS: f32 = 6.0;
/// Strength of a set plastic as a share of its stiffness (typical), and the stress at which a melt tears, against its
/// plateau modulus (Vinogradov and Malkin: about 1 MPa for melts with a plateau of 0.3 to 0.4 MPa).
const STRONG: f32 = 0.015;
const TEARS: f32 = 3.0;
/// Above the set temperature, what is so many times as stiff as rubber yields and does not tear (estimated).
const LEATHER: f32 = 1.2;
/// What is pulled off a nozzle that does not feed gives way from this share of it on: more comes out (estimated).
const EASES: f32 = 0.3;
/// A strand drawn thinner than this is gone, mm.
const THINNEST: f32 = 0.05;
/// A strand that forgets its shape slower than this, s, and is slower than this, mm/s, has set.
const FROZEN: f32 = 20.0;
const RESTS: f32 = 15.0;
/// Rough faces touch from this distance on, mm (typical height of the bumps).
const WETS: f32 = 0.03;
/// Friction of plastic that lies loose (typical).
const RUBS: f32 = 0.3;
/// What lies is held by so many times its weight: a little of it always clings or is caught. Once it came free it does not lie
/// again for so long, s (estimated).
const CLINGS: f32 = 4.0;
const AGAIN: f32 = 0.1;
/// Cold plastic that has lain so long stays, s.
const LIES: f32 = 0.05;
/// The nozzle as a body: radius of its flat end, mm, and how high its cone counts, mm (typical).
const FLAT: f32 = 0.5;
const CONE: f32 = 6.0;
/// Plastic that curls up beside the nozzle is swept down again above this, mm (estimated).
const CURLS: f32 = 0.8;
/// Nothing moves faster than this, mm/s: about a fall from 100 mm, or a fast travel.
const FAST: f32 = 1500.0;
/// A step that moves a point so many times further is wrong.
const LEAPS: f32 = 2.0;
/// So many points behind the nozzle a strand that lies is tangled and no longer pulled along (estimated).
const TANGLED: usize = 160;
/// Cold pieces are joined up to so many times the usual length, where the cosine of the bend is above this, but not among the
/// last so many points.
const STIFF: f32 = 6.0;
const STRAIGHT: f32 = 0.995;
const FRESH: usize = 12;
/// Longest curl in points that the tangle holds.
const CURL: usize = 40;
/// A cold strand counts as firm this far from where it is held, mm: further out the pull of the melt, about 10 mN, bends a
/// 0.4 mm strand of PLA by more than 0.1 mm (`F·L³/(3·E·I)`).
const STANDS: f32 = 5.0;
/// A strand that is this slow, mm/s, for so long, s, has come to rest.
const STILL: [f32; 2] = [1.0, 0.1];
/// A cold one that is within so many mm of where it was so many seconds ago only sways.
const SWAYS: [f32; 2] = [0.3, 0.25];
/// Longest time a strand is followed after the nozzle has left it, s.
pub(crate) const LONGEST: f32 = 12.0;
/// Steps between two looks from outside, at the air, and at what is near.
const OFTEN: usize = 8;
const FEELS: usize = 4;
/// What is near is looked up this far around a point, mm, and again once it moved by half of it.
const NEAR: f32 = 0.25;
/// So many pieces to both sides are too close by to run into.
const NEXT: u32 = 4;
/// No two pieces touch further apart than this, mm.
const WIDE: f32 = 1.3;
/// What overlaps is pushed apart by at most this in a step, mm: it must not jump.
const PUSHES: f32 = 0.02;
/// How stiff what it leans on is, µN/mm: a strand of 1 mm presses itself in by less than a thousandth of a millimetre.
const PRESSES: f64 = 1e4;
/// Slower than this, mm per step, it does not slide but creeps.
const CREEPS: f32 = 1e-3;

/// How a material flows and how stiff it is, looked up by temperature.
pub(crate) struct Flows {
    pub material: MaterialProps,
    /// Per [`Flows::STEP`] kelvin from 0 °C: viscosity at rest and stiffness, as natural logarithms.
    table: Vec<[f32; 2]>,
}

/// A plastic at one temperature: stiffness, Pa, and how fast it forgets a strain, s.
#[derive(Clone, Copy)]
struct Body {
    stiff: f32,
    forgets: f32,
}

impl Flows {
    const STEP: f32 = 2.0;

    pub fn new(material: &MaterialProps) -> Self {
        let (p, set, solid) = (&material.polymer, material.set_temp_c, material.stiffness_gpa * 1e9);
        let at = |k: usize| k as f32 * Self::STEP;
        let table = (0..=230).map(|k| [p.rest(at(k), set) * std::f32::consts::LN_10, p.stiffness(at(k), set, solid, 0.0).ln()]).collect();
        Flows { material: *material, table }
    }

    /// Drawn out, a melt does not thin as it does when it is sheared: that of linear PLA even gets stiffer (Palade et al. 2001,
    /// Othman et al. 2011). So it is three times as thick as at rest at any rate (Trouton).
    fn body(&self, temp: f32, crystals: f32) -> Body {
        let at = (temp / Self::STEP).clamp(0.0, (self.table.len() - 2) as f32);
        let (k, f) = (at as usize, at.fract());
        let [mut thick, mut stiff] = [0, 1].map(|i| self.table[k][i] + (self.table[k + 1][i] - self.table[k][i]) * f);
        if crystals > 0.0 {
            thick += LOCKS * std::f32::consts::LN_10 * crystals;
            stiff += ((self.material.stiffness_gpa * 1e9).ln() - stiff) * crystals;
        }
        let (thick, stiff) = (thick.exp(), stiff.exp());
        Body { stiff, forgets: 3.0 * thick / stiff }
    }

    /// The stress it bears, Pa.
    fn bears(&self, body: Body) -> f32 {
        (TEARS * self.material.polymer.plateau_pa).max(STRONG * body.stiff)
    }

    /// g/mm³.
    fn density(&self) -> f32 {
        self.material.density_g_cm3 * 1e-3
    }

    /// How much longer a piece is for one kelvin more.
    fn grows(&self, temp: f32) -> f32 {
        self.material.expansion_per_k * if temp > self.material.set_temp_c { SWELLS } else { 1.0 }
    }
}

/// The air around a strand.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wind {
    /// Where the part fan blows, how fast each fan runs now, 0 to 1 (part, side, chamber), and what air each moves at full
    /// speed, mm/s.
    pub nozzle: [f32; 3],
    pub fans: [f32; 3],
    pub speeds: [f32; 3],
    /// Temperature of the air and of the plate, °C, and the height over which the plate warms the air, mm.
    pub air_c: f32,
    pub bed_c: f32,
    pub reach: f32,
}

impl Wind {
    fn warmth(&self, z: f32) -> f32 {
        self.air_c + (self.bed_c - self.air_c) * (-z.max(0.0) / self.reach).exp()
    }

    /// The air at a point, mm/s.
    fn at(&self, p: [f32; 3], gust: impl Fn(u64) -> f32) -> [f32; 3] {
        let side = ((p[0] - self.nozzle[0]).powi(2) + (p[1] - self.nozzle[1]).powi(2)) / (2.0 * JET[0] * JET[0]);
        let deep = (self.nozzle[2] - p[2]).max(0.0) / JET[1];
        let part = self.fans[0] * self.speeds[0] * (-side).exp() / (1.0 + deep);
        let (beside, stirs) = (self.fans[1] * self.speeds[1], self.fans[2] * self.speeds[2]);
        let all = part + beside + stirs;
        // Close to the plate the air stands: the boundary layer, with a sine as its profile (Kármán and Pohlhausen).
        let flows = (std::f32::consts::FRAC_PI_2 * (p[2].max(0.0) / LAYER).min(1.0)).sin();
        let part = part * flows;
        let (beside, stirs, all) = (beside * flows, stirs * flows, all * flows);
        [0, 1, 2].map(|k| part * PART_WAY[k] + beside * SIDE_WAY[k] + all * GUSTS * gust(k as u64 + 1) + stirs * gust(k as u64 + 4))
    }
}

/// Heat a thread `d` mm thick and `temp` °C warm loses to air that passes it with `speed` mm/s, W/(m²·K).
fn loses(d: f32, temp: f32, air_c: f32, speed: f32) -> f32 {
    let film = 0.5 * (temp + air_c) - 25.0;
    let (conducts, thick) = (AIR_CONDUCTS[0] + AIR_CONDUCTS[1] * film, AIR_THICK[0] + AIR_THICK[1] * film);
    let long = d * 1e-3;
    let re = (speed * 1e-3 * long / thick).max(1e-4);
    const SLOWS: f32 = 0.759; // (1 + (0.4/Pr)^(2/3))^(1/4) is 1.137, and 0.62·Pr^(1/3)/that is 0.486
    let blown = 0.3 + 0.64 * SLOWS * re.sqrt() * (1.0 + (re / 282_000.0).powf(0.625)).powf(0.8);
    let kelvin = 273.15 + 0.5 * (temp + air_c);
    let ra = 9.81 / kelvin * (temp - air_c).abs() * long.powi(3) / (thick * thick) * PRANDTL;
    const STILL: f32 = 0.321; // 0.387/(1 + (0.559/Pr)^(9/16))^(8/27)
    let still = (0.6 + STILL * ra.powf(1.0 / 6.0)).powi(2);
    let nu = (blown.powi(3) + still.powi(3)).cbrt();
    let (a, b) = (temp + 273.15, air_c + 273.15);
    nu * conducts / long + EMITS * STEFAN * (a + b) * (a * a + b * b)
}

/// How fast a thread `d` mm thick takes on the speed of the air, 1/s, which passes it with `speed` mm/s: the drag of a
/// cylinder across the flow, `c_w ≈ 1 + 10·Re^(−2/3)` (White).
fn drags(d: f32, speed: f32, density: f32) -> f32 {
    let re = (speed * d * 1e-6 / AIR_THICK[0]).max(1e-3);
    2.0 * AIR_DENSITY * 1e-6 * (1.0 + 10.0 * re.powf(-2.0 / 3.0)) * speed / (std::f32::consts::PI * density * d)
}

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];

pub(crate) fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub(crate) fn mix(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

fn length(v: [f32; 3]) -> f32 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// How a point is held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hold {
    Free,
    /// It lies loose and can be pulled along again.
    Lies,
    /// It is part of what the print is made of now.
    Fixed,
}

/// The piece of strand that leads to a point.
#[derive(Clone, Copy, Debug)]
struct Piece {
    /// mm³.
    volume: f32,
    /// From the middle out: temperature, °C, and the length it would like to have, mm.
    temp: [f32; RINGS],
    rest: [f32; RINGS],
    /// Share of what can crystallise that has done so.
    crystals: f32,
    loses: f32,
}

/// A point of a strand, and the piece that leads to it.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub p: [f32; 3],
    /// The same as exactly as it was reckoned: cold plastic is so stiff that a rounded place pulls harder than all weight.
    fine: V3,
    v: [f32; 3],
    pub hold: Hold,
    /// Melted onto what it touches, so that it carries what hangs on it.
    stuck: bool,
    /// Hangs on the point before.
    pub tied: bool,
    /// The nozzle still feeds the piece that leads to it.
    fed: bool,
    piece: Piece,
    /// For each ring the bend at the point before that it has taken on: the change of the direction.
    bend: [[f32; 3]; RINGS],
    /// How much of the time it takes to stick it has touched something; and how long it has lain, s.
    tacks: f32,
    lies: f32,
    /// How far along the strand it is from where that is held, mm.
    out: f32,
    /// Where the nozzle left it, and the line it is of.
    pub plan: [f32; 3],
    pub from: u32,
    /// What is near, and where it was when that was looked up.
    near: Vec<Slab>,
    seen: [f32; 3],
    /// Where it was a while ago, and whether it is cold and still about there.
    was: [f32; 3],
    quiet: bool,
    /// How hard it leans on something, µN, and how far it went in the last step, mm.
    load: f32,
    slid: f32,
    /// Its number, one more than that of the point before.
    number: u32,
}

impl Node {
    /// Looks up what is near where it has moved.
    fn look_around(&mut self, r: f32, ground: &Ground) {
        if self.seen[0].is_finite() && apart(self.p, self.seen) <= 0.5 * NEAR {
            return;
        }
        self.seen = self.p;
        ground.near(self.p, NEAR + 0.5 * NEAR + r, &mut self.near);
        // The strand does not run into the pieces next to it.
        let number = self.number;
        self.near.retain(|s| s.piece == 0 || s.piece.abs_diff(number) > NEXT);
    }

    pub fn new(p: [f32; 3], hold: Hold, from: u32) -> Self {
        let piece = Piece { volume: 0.0, temp: [0.0; RINGS], rest: [0.0; RINGS], crystals: 0.0, loses: 50.0 };
        Node {
            p,
            fine: p.map(f64::from),
            v: [0.0; 3],
            hold,
            stuck: hold == Hold::Fixed,
            tied: false,
            fed: false,
            piece,
            bend: [[0.0; 3]; RINGS],
            tacks: 0.0,
            lies: 0.0,
            out: 0.0,
            plan: p,
            from,
            near: Vec::new(),
            seen: [f32::INFINITY; 3],
            was: [f32::INFINITY; 3],
            quiet: false,
            load: 0.0,
            slid: 0.0,
            number: 0,
        }
    }

    /// Where it is: as it was reckoned, or where it has been put since.
    fn place(&self) -> V3 {
        if self.fine.map(|v| v as f32) == self.p { self.fine } else { self.p.map(f64::from) }
    }

    /// Whether there is plastic between this point and the one before.
    pub fn real(&self) -> bool {
        self.tied && self.piece.volume > 0.0
    }

    /// It stuck to something about where the nozzle left it.
    pub fn held_at_once(&self) -> bool {
        self.stuck && self.tacks >= 1.0 && self.plan[2] - self.p[2] < 0.05
    }
}

/// Thickness of a round piece, mm.
fn thick(volume: f32, long: f32) -> f32 {
    (volume / (std::f32::consts::FRAC_PI_4 * long.max(0.02))).sqrt().clamp(0.5 * THINNEST, 1.2)
}

/// What the last point of a strand does.
#[derive(Clone, Copy, PartialEq)]
enum Head {
    /// The nozzle holds it.
    Held,
    Free,
}

/// What a strand does while the one who watches looks at it. Gives whether to go on.
pub(crate) type Seen<'a> = dyn FnMut(&Strand) -> bool + 'a;

/// A strand on its way down: points on a string, the last one in the nozzle.
#[derive(Clone)]
pub(crate) struct Strand {
    pub nodes: Vec<Node>,
    pub flows: std::sync::Arc<Flows>,
    /// How warm the melt comes out, °C.
    pub melt_c: f32,
    pub wind: Wind,
    /// What the fans are set to.
    pub set: [f32; 3],
    /// Factor on the weight.
    pub heavy: f32,
    /// Length of a piece, mm.
    pub link: f32,
    pub seed: u64,
    time: f32,
    steps: usize,
    /// Everything before this is at rest.
    awake: usize,
    /// Nothing gets above it, mm.
    ceiling: f32,
    /// Where the nozzle goes once it is gone: after so many seconds it is there, with the fans set so. The last comes first.
    pub track: Vec<(f32, [f32; 3], [f32; 3])>,
    gone: f32,
    /// The stress at which the melt that comes out now is drawn thinner, Pa, and whether it was in the last step.
    eases: Option<f32>,
    drawn: bool,
    /// When it was looked at last what only sways.
    looked: f32,
}

/// The equations of one step: a band matrix of 3 × 3 blocks.
struct Band {
    diag: Vec<M3>,
    one: Vec<M3>,
    two: Vec<M3>,
    right: Vec<V3>,
}

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j]))
}
/// `a·bᵀ`.
fn mul_t(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][0] * b[j][0] + a[i][1] * b[j][1] + a[i][2] * b[j][2]))
}
fn minus(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] - b[i][j]))
}
fn on(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|i| a[i][0] * v[0] + a[i][1] * v[1] + a[i][2] * v[2])
}
/// `aᵀ·v`.
fn on_t(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|i| a[0][i] * v[0] + a[1][i] * v[1] + a[2][i] * v[2])
}
fn inverse(m: &M3) -> M3 {
    let c = |a: usize, b: usize, d: usize, e: usize| m[a][b] * m[d][e] - m[a][e] * m[d][b];
    let first = [c(1, 1, 2, 2), c(1, 2, 2, 0), c(1, 0, 2, 1)];
    let det = m[0][0] * first[0] + m[0][1] * first[1] + m[0][2] * first[2];
    let d = if det.abs() > 1e-300 { 1.0 / det } else { 0.0 };
    [
        [first[0] * d, c(0, 2, 2, 1) * d, c(0, 1, 1, 2) * d],
        [first[1] * d, c(0, 0, 2, 2) * d, c(0, 2, 1, 0) * d],
        [first[2] * d, c(0, 1, 2, 0) * d, c(0, 0, 1, 1) * d],
    ]
}

impl Band {
    fn new(n: usize) -> Self {
        Band { diag: vec![[[0.0; 3]; 3]; n], one: vec![[[0.0; 3]; 3]; n], two: vec![[[0.0; 3]; 3]; n], right: vec![[0.0; 3]; n] }
    }

    fn clear(&mut self) {
        for m in [&mut self.diag, &mut self.one, &mut self.two] {
            m.fill([[0.0; 3]; 3]);
        }
        self.right.fill([0.0; 3]);
    }

    /// Solves it in place: the result is in `right`.
    fn solve(&mut self) {
        let n = self.diag.len();
        let mut inv: Vec<M3> = Vec::with_capacity(n);
        for i in 0..n {
            let mut s = self.diag[i];
            let mut y = self.right[i];
            if i > 1 {
                let w = mul(&self.two[i], &inv[i - 2]);
                // `one[i − 1]` holds W already, and W·S is what is needed: T₁ = L₁ − W₂·S·W₁ᵀ = L₁ − L₂·W₁ᵀ.
                self.one[i] = minus(&self.one[i], &mul_t(&self.two[i], &self.one[i - 1]));
                s = minus(&s, &mul_t(&w, &self.two[i]));
                let b = on(&w, &self.right[i - 2]);
                (0..3).for_each(|k| y[k] -= b[k]);
                self.two[i] = w;
            }
            if i > 0 {
                let t = self.one[i];
                let w = mul(&t, &inv[i - 1]);
                s = minus(&s, &mul_t(&w, &t));
                let b = on(&w, &self.right[i - 1]);
                (0..3).for_each(|k| y[k] -= b[k]);
                self.one[i] = w;
            }
            inv.push(inverse(&s));
            self.right[i] = y;
        }
        for i in (0..n).rev() {
            let mut x = on(&inv[i], &self.right[i]);
            if i + 1 < n {
                let b = on_t(&self.one[i + 1], &self.right[i + 1]);
                (0..3).for_each(|k| x[k] -= b[k]);
            }
            if i + 2 < n {
                let b = on_t(&self.two[i + 2], &self.right[i + 2]);
                (0..3).for_each(|k| x[k] -= b[k]);
            }
            self.right[i] = x;
        }
    }
}

/// What holds a piece together in one step: stiffness, µN/mm, the length it wants, mm, and a pull that is always there, µN.
#[derive(Clone, Copy, Default)]
struct Spring {
    stiff: f64,
    rest: f64,
    pull: f64,
}

/// What resists the bend at the point before: stiffness, µN·mm, against the bend it wants; and one over the lengths of both pieces.
#[derive(Clone, Copy, Default)]
struct Hinge {
    stiff: f64,
    wants: V3,
    over: [f64; 2],
}

impl Strand {
    /// A strand that begins at `start`: in the air, or as the end of a line that lies firmly and comes from `along`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        start: [f32; 3],
        along: Option<[f32; 3]>,
        from: u32,
        flows: std::sync::Arc<Flows>,
        melt_c: f32,
        wind: Wind,
        link: f32,
        seed: u64,
    ) -> Self {
        let nodes = match along {
            None => vec![Node::new(start, Hold::Free, from)],
            // The point in the line has no plastic of its own: the line is there already.
            Some(d) => {
                let before = Node::new([0, 1, 2].map(|k| start[k] - d[k] * link), Hold::Fixed, from);
                let mut end = Node { tied: true, ..Node::new(start, Hold::Fixed, from) };
                (end.piece.rest, end.piece.temp) = ([link; RINGS], [melt_c; RINGS]);
                vec![before, end]
            }
        };
        let set = wind.fans;
        Strand {
            nodes,
            flows,
            melt_c,
            wind,
            set,
            heavy: 1.0,
            link,
            seed,
            time: 0.0,
            steps: 0,
            awake: 0,
            ceiling: start[2],
            track: Vec::new(),
            gone: 0.0,
            eases: None,
            drawn: false,
            looked: 0.0,
        }
    }

    /// The nozzle goes from one point to the next in `time` and feeds `volume` on the way, as a strand of `area` mm².
    pub fn feed(&mut self, [from, to]: [[f32; 3]; 2], volume: f32, area: f32, time: f32, line: u32, ground: &mut Ground) {
        self.ceiling = self.ceiling.max(from[2]).max(to[2]);
        // A short piece grows on where the way is straight.
        let grows = self.nodes.len() > 1 && {
            let [a, b] = [&self.nodes[self.nodes.len() - 2], &self.nodes[self.nodes.len() - 1]];
            let (way, more) = (apart(a.plan, b.plan), apart(from, to));
            b.fed && b.tied && apart(b.p, from) < 1e-3 && way + more < 1.1 * self.link && apart(a.plan, to) > 0.97 * (way + more)
        };
        if !grows {
            let mut node = Node { tied: true, fed: true, number: ground.number(), ..Node::new(from, Hold::Free, line) };
            node.piece.temp = [self.melt_c; RINGS];
            self.nodes.push(node);
        }
        let n = (time / DT).ceil().clamp(1.0, 400.0);
        let eases = self.eases_at(volume, area, time, apart(from, to));
        self.eases = Some(eases);
        let body = self.flows.body(self.melt_c, 0.0);
        for k in 1..=n as usize {
            let f = k as f32 / n;
            let melt_c = self.melt_c;
            let last = self.nodes.len() - 1;
            let node = &mut self.nodes[last];
            node.p = [0, 1, 2].map(|i| mix(from[i], to[i], f));
            node.plan = node.p;
            let more = volume / n;
            let piece = &mut node.piece;
            piece.temp = piece.temp.map(|t| (t * piece.volume + melt_c * more) / (piece.volume + more).max(1e-9));
            piece.volume += more;
            // A taut line draws the melt thinner as it comes out; one that hangs loose takes it as thick as it comes.
            let taut = if self.drawn { apart(from, to) / n / (1.0 + eases / body.stiff) } else { 0.0 };
            piece.rest = piece.rest.map(|r| r + taut.max(more / area));
            self.step(time / n, Head::Held, ground);
        }
    }

    /// Stress that draws the melt from the area it comes out with to what the line needs, `way` mm in `time`, Pa. In the bore it was
    /// sheared at some 1000/s, and it forgets that only after its reptation time, a few milliseconds: until then it is far thinner
    /// than the strand behind it. So a taut line is drawn right at the nozzle, over about its own thickness, and evenly.
    fn eases_at(&self, volume: f32, area: f32, time: f32, way: f32) -> f32 {
        let d = (area / std::f32::consts::FRAC_PI_4).sqrt();
        let time = time.max(1e-5);
        let material = &self.flows.material;
        let thick = material.polymer.sheared(self.melt_c, material.set_temp_c, 32.0 * volume / time / (std::f32::consts::PI * d.powi(3)));
        let draws = (area * way / volume.max(1e-9)).ln().max(0.1);
        3.0 * thick * draws * way / time / d
    }

    /// Where its end is.
    pub fn head(&self) -> [f32; 3] {
        self.nodes.last().map_or([0.0; 3], |n| n.p)
    }

    /// Whether its end is still on the nozzle.
    fn hangs(&self) -> bool {
        self.nodes.last().is_some_and(|n| n.tied)
    }

    /// The nozzle goes to a point in `time` without feeding; `steps` are left for the way. Gives whether the strand still
    /// hangs on it.
    pub fn ride(&mut self, to: [f32; 3], time: f32, steps: &mut usize, ground: &mut Ground, seen: &mut Seen) -> bool {
        let from = self.head();
        if let Some(n) = self.nodes.last_mut() {
            n.fed = false;
        }
        (self.eases, self.drawn) = (None, false);
        self.ceiling = self.ceiling.max(to[2]);
        let n = ((time / DT).ceil() as usize).min(*steps);
        *steps -= n;
        for k in 1..=n {
            let f = k as f32 / n as f32;
            let head = self.nodes.len() - 1;
            self.nodes[head].p = [0, 1, 2].map(|i| mix(from[i], to[i], f));
            // The nozzle keeps the end hot.
            self.nodes[head].piece.temp = [self.melt_c; RINGS];
            self.step(DT.min(time / n as f32), Head::Held, ground);
            if !self.hangs() || k % OFTEN == 0 && !seen(self) {
                return false;
            }
        }
        if n == 0 {
            let head = self.nodes.len() - 1;
            self.nodes[head].p = to;
        }
        self.hangs()
    }

    /// Leaves a share of the last piece on the nozzle. Gives how much, mm³.
    pub fn leaves(&mut self, share: f32) -> f32 {
        let Some(n) = self.nodes.last_mut().filter(|n| n.tied) else { return 0.0 };
        let stays = share * n.piece.volume;
        n.piece.volume -= stays;
        n.piece.rest = n.piece.rest.map(|r| r * (1.0 - share));
        stays
    }

    /// Takes off what lies; the rest hangs on its last point.
    pub fn shed(&mut self, ground: &mut Ground) -> Option<Strand> {
        let last = self.awake.min(self.nodes.len() - 1).checked_sub(1).filter(|k| *k > 0)?;
        self.fix(last + 1, ground);
        let lies = Strand { nodes: self.nodes[..=last].to_vec(), ..self.clone() };
        self.nodes.drain(..last);
        self.awake -= last;
        self.nodes[0].tied = false;
        Some(lies)
    }

    /// What lies before point `to` lies for good.
    fn fix(&mut self, to: usize, ground: &mut Ground) {
        for i in (0..to).filter(|i| self.nodes[*i].hold == Hold::Lies).collect::<Vec<_>>() {
            self.nodes[i].hold = Hold::Fixed;
            settle(&self.nodes, i, ground);
        }
    }

    /// The nozzle is gone: the end sticks where it is, or falls too. Then everything comes to rest.
    pub fn finish(&mut self, held: bool, ground: &mut Ground, seen: &mut Seen) {
        self.fix(self.nodes.len(), ground);
        if let Some(n) = self.nodes.last_mut().filter(|_| held) {
            (n.hold, n.stuck) = (Hold::Fixed, true);
        }
        if !held && self.nodes.last().is_some_and(|n| !n.tied) && self.nodes.len() > 1 {
            self.nodes.pop(); // the end that stayed on the nozzle
        }
        self.gone = 0.0;
        let mut dt = DT;
        let mut still = 0.0;
        for k in 0.. {
            if self.gone > LONGEST || self.awake >= self.nodes.len() || k % OFTEN == 0 && !seen(self) {
                break;
            }
            self.step(dt, Head::Free, ground);
            let fastest = self.nodes[self.awake.min(self.nodes.len())..].iter().map(|n| length(n.v)).fold(0.0, f32::max);
            still = if fastest < STILL[0] && (self.awake..self.nodes.len()).all(|i| self.cold(i)) { still + dt } else { 0.0 };
            if still > STILL[1] {
                self.nodes.iter_mut().filter(|n| n.hold == Hold::Free).for_each(|n| n.hold = Hold::Lies);
                self.fix(self.nodes.len(), ground);
                break;
            }
            dt = (SMALL / fastest.max(1e-3)).clamp(DT, (2.0 * dt).min(LONG));
            if self.nodes[self.awake.min(self.nodes.len())..].iter().all(|n| n.quiet) {
                self.nodes.iter_mut().filter(|n| n.hold == Hold::Free).for_each(|n| n.hold = Hold::Lies);
                self.fix(self.nodes.len(), ground);
                break;
            }
        }
    }

    /// The nozzle with its fan has gone on.
    fn follow(&mut self, dt: f32) {
        let was = self.gone;
        self.gone += dt;
        while let Some(&(at, to, fans)) = self.track.last() {
            if at > self.gone {
                let f = dt / (at - was).max(dt);
                self.wind.nozzle = [0, 1, 2].map(|k| mix(self.wind.nozzle[k], to[k], f));
                self.set = fans;
                return;
            }
            (self.wind.nozzle, self.set) = (to, fans);
            self.track.pop();
        }
    }

    /// What only lies there is pulled along when the strand gets taut. Then finds the first point that moves.
    fn wake(&mut self) {
        for i in (self.awake.max(1)..self.nodes.len()).rev() {
            let [a, b] = [&self.nodes[i - 1], &self.nodes[i]];
            if b.tied && (a.hold == Hold::Free) != (b.hold == Hold::Free) && apart(a.p, b.p) > 1.02 * b.piece.rest[RINGS - 1] {
                let k = if a.hold == Hold::Free { i } else { i - 1 };
                if self.nodes[k].hold == Hold::Lies {
                    (self.nodes[k].hold, self.nodes[k].lies, self.nodes[k].quiet) = (Hold::Free, 0.0, false);
                    self.awake = self.awake.min(k);
                }
            }
        }
        while self.awake < self.nodes.len() && self.nodes[self.awake].hold != Hold::Free {
            self.awake += 1;
        }
    }

    /// Whether the piece to a point has set.
    fn cold(&self, i: usize) -> bool {
        let n = &self.nodes[i];
        let hottest = n.piece.temp.iter().copied().fold(0.0, f32::max);
        !n.real() || self.flows.body(hottest, n.piece.crystals).forgets > FROZEN
    }

    /// What lies far behind the nozzle is tangled and stays.
    fn tangle(&mut self, ground: &mut Ground) {
        let tangled = self.nodes.len().saturating_sub(TANGLED);
        // Cold curls that stand up between two places where it lies are held by the tangle.
        while self.awake < tangled {
            let from = self.awake;
            if self.nodes[from].quiet {
                let n = &mut self.nodes[from];
                n.hold = if n.hold == Hold::Free { Hold::Lies } else { n.hold };
                self.awake += 1;
                continue;
            }
            let rests = |n: &Node| n.hold != Hold::Free;
            let Some(to) = (from..tangled.min(from + CURL)).find(|i| rests(&self.nodes[*i])) else { break };
            // An end stands up by itself only where it is short, and a torn off piece is held by none of its neighbours.
            let long: f32 = (from + 1..=to).map(|i| apart(self.nodes[i - 1].p, self.nodes[i].p)).sum();
            let held = from > 0 && rests(&self.nodes[from - 1]) && self.nodes[from].tied || long < STANDS;
            if !held || (from + 1..=to).any(|i| !self.nodes[i].tied) || (from..=to).any(|i| length(self.nodes[i].v) > RESTS || !self.cold(i)) {
                break;
            }
            self.nodes[from..=to].iter_mut().filter(|n| n.hold == Hold::Free).for_each(|n| n.hold = Hold::Lies);
            self.awake = to + 1;
        }
        let tangled = tangled.min(self.awake);
        if tangled > 0 && self.nodes[tangled - 1].hold != Hold::Fixed {
            self.fix(tangled, ground);
        }
    }

    /// Joins cold pieces that hang free and straight into longer ones. A long chain of short, stiff pieces is more than numbers of
    /// 16 digits can solve: how exact it gets falls with the eighth power of the length of a piece.
    fn merge(&mut self) {
        let mut i = self.awake.max(1) + 1;
        while i + FRESH < self.nodes.len() {
            let [a, b, c] = [&self.nodes[i - 1], &self.nodes[i], &self.nodes[i + 1]];
            let long = a.piece.volume.max(b.piece.volume).max(c.piece.volume) > 0.0 && apart(b.p, c.p) + apart(a.p, b.p) < STIFF * self.link;
            let alone = |n: &Node| n.hold == Hold::Free && n.tacks <= 0.0 && n.lies <= 0.0;
            let ways = [way(a.p, b.p), way(b.p, c.p)];
            let straight = (0..3).map(|k| ways[0][k] * ways[1][k]).sum::<f32>() > STRAIGHT;
            let plan = apart(a.plan, c.plan) > 0.98 * (apart(a.plan, b.plan) + apart(b.plan, c.plan));
            if !(long && straight && plan && alone(b) && alone(c) && b.real() && c.real() && self.cold(i) && self.cold(i + 1)) {
                i += 1;
                continue;
            }
            // How far each bend is from the one it would like stays.
            let all = way(a.p, c.p);
            let before = (i > 1 && a.tied).then(|| way(self.nodes[i - 2].p, a.p));
            let after = self.nodes.get(i + 2).filter(|n| n.tied).map(|n| way(c.p, n.p));
            let gone = self.nodes.remove(i);
            let c = &mut self.nodes[i];
            let (v, w) = (gone.piece.volume, c.piece.volume);
            for k in 0..RINGS {
                c.piece.temp[k] = (gone.piece.temp[k] * v + c.piece.temp[k] * w) / (v + w);
                c.piece.rest[k] += gone.piece.rest[k];
                c.bend[k] = match before {
                    Some(d) => [0, 1, 2].map(|j| (all[j] - d[j]) - (ways[0][j] - d[j]) + gone.bend[k][j]),
                    None => [0.0; 3],
                };
            }
            c.piece.crystals = (gone.piece.crystals * v + c.piece.crystals * w) / (v + w);
            c.piece.volume = v + w;
            if let (Some(d), Some(n)) = (after, self.nodes.get_mut(i + 1)) {
                n.bend.iter_mut().for_each(|b| (0..3).for_each(|j| b[j] += (d[j] - all[j]) - (d[j] - ways[1][j])));
            }
            i += 1;
        }
    }

    /// Lets the pieces from `from` on cool for `dt` seconds.
    fn cool(&mut self, from: usize, dt: f32) {
        let flows = std::sync::Arc::clone(&self.flows);
        let m = &flows.material;
        // J/(mm³·K), and W/(mm·K).
        let (holds, conducts) = (m.density_g_cm3 * m.heat_capacity_j_gk * 1e-3, m.polymer.conducts * 1e-3);
        // Between the middles of rings of the same area, through a cylinder: 2π·k/ln(r₂/r₁), and from the last one to the skin.
        const MIDDLE: [f32; RINGS] = [0.4082, std::f32::consts::FRAC_1_SQRT_2, 0.9129];
        let through = |a: f32, b: f32| std::f32::consts::TAU * conducts / (b / a).ln();
        let inner = [through(MIDDLE[0], MIDDLE[1]), through(MIDDLE[1], MIDDLE[2])];
        let skin = through(MIDDLE[2], 1.0);
        let look = self.steps.is_multiple_of(FEELS);
        let before: Vec<([f32; RINGS], f32, f32)> =
            self.nodes[from..].iter().map(|n| (n.piece.temp, n.piece.volume, n.piece.rest[RINGS - 1])).collect();
        for i in from.max(1)..self.nodes.len() {
            if !self.nodes[i].real() {
                continue;
            }
            let (a, b) = (self.nodes[i - 1].p, self.nodes[i].p);
            let long = apart(a, b).max(0.02);
            let middle = [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]));
            let d = thick(self.nodes[i].piece.volume, long);
            let air_c = self.wind.warmth(middle[2]);
            if look {
                let air = self.wind.at(middle, |_| 0.0);
                let v = [0, 1, 2].map(|k| air[k] - 0.5 * (self.nodes[i - 1].v[k] + self.nodes[i].v[k]));
                // Only what blows across it counts.
                let along = [0, 1, 2].map(|k| (b[k] - a[k]) / long);
                let s: f32 = (0..3).map(|k| v[k] * along[k]).sum();
                let across = length([0, 1, 2].map(|k| v[k] - s * along[k]));
                self.nodes[i].piece.loses = loses(d, self.nodes[i].piece.temp[RINGS - 1], air_c, across);
            }
            let ends = [self.nodes[i].tied, self.nodes.get(i + 1).is_some_and(|n| n.tied)];
            let lies = self.nodes[i].tacks > 0.0 || self.nodes[i].lies > 0.0 || self.nodes[i].hold != Hold::Free;
            let piece = &mut self.nodes[i].piece;
            // Per mm of length.
            let rim = std::f32::consts::PI * d * 1e-6;
            let blown = rim * piece.loses;
            let to_air = 1.0 / (1.0 / blown + 1.0 / skin);
            let to_part = if lies { 1.0 / (1.0 / (0.25 * rim * TOUCHES) + 1.0 / skin) } else { 0.0 };
            let heat = holds * std::f32::consts::FRAC_PI_4 * d * d / RINGS as f32 / dt;
            let mut right = piece.temp.map(|t| heat * t);
            // Along the strand.
            for j in [i - 1, i + 1].into_iter().filter(|j| *j >= from && *j < from + before.len()) {
                let (temp, volume, _) = &before[j - from];
                if *volume <= 0.0 || !ends[usize::from(j > i)] {
                    continue;
                }
                let area = std::f32::consts::FRAC_PI_4 * d * d / RINGS as f32;
                let flows = (conducts * area / (long * long)).min(0.2 * heat);
                (0..RINGS).for_each(|k| right[k] += flows * (temp[k] - before[i - from].0[k]));
            }
            right[2] += (to_air + to_part) * air_c;
            // Three rings: solved from the middle out.
            let (d0, d1, d2) = (heat + inner[0], heat + inner[0] + inner[1], heat + inner[1] + to_air + to_part);
            let f1 = inner[0] / d0;
            let (d1, r1) = (d1 - f1 * inner[0], right[1] + f1 * right[0]);
            let f2 = inner[1] / d1;
            let t2 = (right[2] + f2 * r1) / (d2 - f2 * inner[1]);
            let t1 = (r1 + inner[1] * t2) / d1;
            let new = [(right[0] + inner[0] * t1) / d0, t1, t2];
            for ((rest, new), old) in piece.rest.iter_mut().zip(new).zip(piece.temp) {
                // It shrinks as it cools.
                *rest *= 1.0 + flows.grows(new) * (new - old);
            }
            piece.temp = new;
            if let Some(c) = &m.polymer.crystals {
                let mean = new.iter().sum::<f32>() / RINGS as f32;
                let have = c.grow(piece.crystals, mean, m.set_temp_c, dt);
                let warms = c.most * c.heat_j_g / m.heat_capacity_j_gk * (have - piece.crystals);
                piece.temp = piece.temp.map(|t| t + warms);
                piece.crystals = have;
            }
        }
    }

    /// The springs of the pieces and the bends from `from` on.
    fn springs(&self, from: usize, dt: f32) -> (Vec<Spring>, Vec<Hinge>, Vec<[Body; RINGS]>) {
        let nodes = &self.nodes[from..];
        let bodies: Vec<[Body; RINGS]> = nodes.iter().map(|n| n.piece.temp.map(|t| self.flows.body(t, n.piece.crystals))).collect();
        let long: Vec<f32> = (0..nodes.len()).map(|i| if i > 0 { apart(nodes[i - 1].p, nodes[i].p).max(0.02) } else { self.link }).collect();
        let mut springs = vec![Spring::default(); nodes.len()];
        let mut hinges = vec![Hinge::default(); nodes.len()];
        for i in 1..nodes.len() {
            if !nodes[i].real() {
                continue;
            }
            let piece = &nodes[i].piece;
            let area = f64::from(piece.volume / long[i]);
            let (mut stiff, mut wants) = (0.0, 0.0);
            for (b, rest) in bodies[i].iter().zip(piece.rest) {
                let rest = f64::from(rest.max(0.01));
                let k = f64::from(b.stiff) * area / RINGS as f64 / rest / f64::from(1.0 + dt / b.forgets);
                stiff += k;
                wants += k * rest;
            }
            springs[i] = Spring { stiff, rest: wants / stiff, pull: f64::from(TENSION) * (area * std::f64::consts::PI).sqrt() };
            if i < 2 || !nodes[i - 1].tied {
                continue;
            }
            // The one before may be the end of a line, which holds this one straight.
            let d = f64::from(thick(piece.volume, long[i]));
            let before = if nodes[i - 1].real() { &bodies[i - 1] } else { &bodies[i] };
            let (mut stiff, mut wants) = (0.0, [0.0; 3]);
            for k in 0..RINGS {
                // I of a ring: π/64·(D⁴ − d⁴), with rings of the same area.
                let share = ((k + 1).pow(2) - k.pow(2)) as f64 / (RINGS * RINGS) as f64;
                let bend = std::f64::consts::PI / 64.0 * d.powi(4) * share;
                // Two half pieces in a row: the softer one bends.
                let one = |b: &Body| f64::from(b.stiff) / f64::from(1.0 + dt / b.forgets);
                let (a, b) = (one(&before[k]), one(&bodies[i][k]));
                let s = 2.0 * a * b / (a + b) * bend;
                stiff += s;
                (0..3).for_each(|j| wants[j] += s * f64::from(nodes[i].bend[k][j]));
            }
            let mean = 0.5 * f64::from(long[i - 1] + long[i]);
            hinges[i] =
                Hinge { stiff: stiff / mean, wants: wants.map(|w| w / stiff), over: [1.0 / f64::from(long[i - 1]), 1.0 / f64::from(long[i])] };
        }
        (springs, hinges, bodies)
    }

    fn step(&mut self, dt: f32, end: Head, ground: &mut Ground) {
        self.time += dt;
        self.steps += 1;
        let held = end == Head::Held;
        if self.time > self.looked + SWAYS[1] {
            // What has set and only sways in the wind stays about where it is.
            self.looked = self.time;
            for i in self.awake..self.nodes.len() {
                let cold = self.cold(i);
                let n = &mut self.nodes[i];
                n.quiet = cold && apart(n.p, n.was) < SWAYS[0];
                n.was = n.p;
            }
        }
        self.wake();
        self.tangle(ground);
        if self.steps.is_multiple_of(OFTEN) {
            self.merge();
        }
        // Two resting points in front: the others hang on them and take their direction from them.
        let from = self.awake.saturating_sub(2);
        for (now, to) in self.wind.fans.iter_mut().zip(self.set) {
            *now += (to - *now) * (1.0 - (-dt / SPINS).exp());
        }
        if held {
            (self.wind.nozzle, self.gone) = (self.head(), 0.0);
        } else {
            self.follow(dt);
        }
        self.cool(from, dt);
        let (to, inert) = self.coasts(from, dt);
        let was: Vec<V3> = self.nodes[from..].iter().map(Node::place).collect();
        let (mut starts, flown) = self.fly((from, held), [&was, &to], &inert, ground);
        let (springs, hinges, bodies) = self.springs(from, dt);
        let flows = std::sync::Arc::clone(&self.flows);
        let density = flows.density();
        let wind = self.wind;
        let nodes = &mut self.nodes[from..];
        let count = nodes.len();
        let head = count - 1;
        let free: Vec<bool> = nodes.iter().enumerate().map(|(i, n)| n.hold == Hold::Free && !(held && i == head)).collect();
        let before: Vec<[f32; 3]> = nodes.iter().map(|n| n.p).collect();
        let step = f64::from(dt);
        let mut freed = None;

        let ceiling = self.ceiling + if held { CURLS } else { 0.0 };
        let rests = leans(nodes, &starts, &free, &flows, ground, f64::from(ceiling));
        for piece in &flown {
            tumble(&mut starts[piece.clone()], &to[piece.clone()], &inert[piece.clone()], &rests[piece.clone()]);
        }
        let bends: Vec<bool> = free.iter().enumerate().map(|(i, f)| *f && !flown.iter().any(|p| p.contains(&i))).collect();
        let mut x = solve(&starts, &Pulls { to: &to, inert: &inert, springs: &springs, hinges: &hinges, rests: &rests, free: &bends });
        // Nothing flies that fast: where the balance was not found, the strand stays and has lost its speed.
        let most = f64::from((LEAPS * FAST * dt).max(1.0));
        if (0..count).any(|i| free[i] && (x[i][0].is_nan() || apart3(&x[i], &was[i]) > most)) {
            log::debug!("a strand of {count} points leapt in a step of {dt} s and was held back");
            x = (0..count).map(|i| if free[i] { was[i] } else { x[i] }).collect();
            flown.iter().flat_map(Clone::clone).for_each(|i| starts[i] = was[i]);
        }
        for (i, n) in nodes.iter_mut().enumerate() {
            // How hard it presses now tells how much it rubs in the next step.
            n.load = rests[i].map_or(0.0, |r| (PRESSES * (r.at - dot(&r.out, &x[i])).max(0.0)) as f32);
            n.slid = apart3(&x[i], &was[i]) as f32;
        }
        for i in (0..count).filter(|i| free[*i]) {
            if x[i].iter().all(|v| v.is_finite()) {
                (nodes[i].fine, nodes[i].p) = (x[i], x[i].map(|v| v as f32));
            }
        }

        // What lies loose holds by no more than its weight: pulled harder it is lifted or slides.
        let held_by = pulls(&x, &springs, &hinges);
        for (i, n) in nodes.iter_mut().enumerate().filter(|(_, n)| n.hold == Hold::Lies) {
            let f = held_by[i];
            let weighs = f64::from(CLINGS * GRAVITY * density * n.piece.volume);
            if f[2] > weighs || f[0].hypot(f[1]) > f64::from(RUBS) * (weighs - f[2]) {
                (n.hold, n.lies, n.quiet) = (Hold::Free, -AGAIN, false);
                freed = Some(freed.map_or(i, |k: usize| k.min(i)));
            }
        }
        // Points that lost their plastic to both sides are none any more.
        for i in 0..count {
            let next = nodes.get(i + 1).is_some_and(Node::real);
            let ends = held && i + 1 >= head;
            if free[i] && !ends && !nodes[i].real() && !next {
                (nodes[i].hold, nodes[i].stuck) = (Hold::Fixed, false);
            }
        }
        let free_to: Vec<[f32; 3]> = nodes.iter().map(|n| n.p).collect();
        // What it runs into.
        uncross(nodes, &before, &free, |n| flows.body(n.piece.temp[RINGS - 1], n.piece.crystals).forgets < LIES);
        for i in (0..count).filter(|i| free[*i]) {
            let next = nodes.get(i + 1).filter(|n| n.real()).map(|n| (n.piece, apart(nodes[i].p, n.p)));
            let own = if nodes[i].real() { Some((nodes[i].piece, apart(nodes[i - 1].p, nodes[i].p))) } else { next };
            let Some((piece, long)) = own else { continue };
            let n = &mut nodes[i];
            let r = 0.5 * thick(piece.volume, long);
            if held && i + 1 < head {
                outside(&mut n.p, wind.nozzle, r);
            }
            let skin = flows.body(piece.temp[RINGS - 1], piece.crystals);
            if skin.forgets <= LIES {
                n.p[2] = n.p[2].min(ceiling); // wet: it does not spring back
            }
            touch(n, before[i], r, skin, dt, held, ground);
            // What it runs into can stop it but not speed it up.
            let place = n.place();
            n.v = [0, 1, 2].map(|k| ((place[k] - was[i][k]) / step) as f32);
            let most = (apart(free_to[i], before[i]) / dt).min(FAST);
            let fast = length(n.v) / most.max(1e-3);
            n.v = n.v.map(|v| v / fast.max(1.0));
        }
        // A rigid piece keeps its shape, whatever it ran into, and nothing in it pulls.
        for piece in &flown {
            let at: Vec<V3> = nodes[piece.clone()].iter().map(Node::place).collect();
            let moves = Rigid::between([&starts[piece.clone()], &at], &inert[piece.clone()]);
            for i in piece.clone() {
                let p = moves.place(&starts[i]);
                (nodes[i].fine, nodes[i].p) = (p, p.map(|v| v as f32));
                if i > piece.start {
                    nodes[i].piece.rest = [apart(nodes[i - 1].p, nodes[i].p); RINGS];
                }
                if i > piece.start + 1 {
                    let (a, b) = (way(nodes[i - 2].p, nodes[i - 1].p), way(nodes[i - 1].p, nodes[i].p));
                    nodes[i].bend = [[0, 1, 2].map(|k| b[k] - a[k]); RINGS];
                }
            }
        }
        let turned: Vec<[f32; 3]> = starts.iter().map(|p| p.map(|v| v as f32)).collect();
        self.remember(from, dt, held, &turned, &free_to, &bodies);
        if let Some(i) = freed {
            self.awake = self.awake.min(from + i);
        }
        self.set_firm(from, &free, ground);
    }

    /// Finds the pieces that have set and hang on nothing, and gives where all points are when weight and air alone move these for one
    /// step. They are rigid: 50 mm of a 0.35 mm strand of PLA bend by 0.4 mm under their weight. As a chain of stiff springs a piece
    /// would hardly turn, or turn by itself.
    fn fly(&mut self, (from, held): (usize, bool), [was, to]: [&[V3]; 2], inert: &[f64], ground: &Ground) -> (Vec<V3>, Vec<std::ops::Range<usize>>) {
        let nodes = &mut self.nodes[from..];
        let (mut starts, mut flown) = (was.to_vec(), Vec::new());
        let mut first = 0;
        for end in 1..=nodes.len() {
            if end < nodes.len() && nodes[end].tied {
                continue;
            }
            let piece = std::mem::replace(&mut first, end)..end;
            let goes_on = piece.start == 0 && from > 0 && nodes[0].tied || held && end == nodes.len();
            if goes_on || piece.is_empty() || nodes[piece.clone()].iter().any(|n| n.hold != Hold::Free) {
                continue;
            }
            if nodes[piece.clone()].iter().any(|n| !ground.covers(n.p)) {
                for n in &mut nodes[piece] {
                    (n.hold, n.stuck, n.tied, n.v) = (Hold::Fixed, false, false, [0.0; 3]); // off the plate
                }
                continue;
            }
            if piece.len() < 2 {
                continue;
            }
            if !nodes[piece.clone()].iter().all(|n| self.flows.body(n.piece.temp[0], n.piece.crystals).forgets > FROZEN) {
                continue;
            }
            let moves = Rigid::between([&was[piece.clone()], &to[piece.clone()]], &inert[piece.clone()]);
            for i in piece.clone() {
                starts[i] = moves.place(&was[i]);
            }
            flown.push(piece);
        }
        (starts, flown)
    }

    /// Inertia and air, per point: where it would go by itself, and how hard it is held to that.
    fn coasts(&self, from: usize, dt: f32) -> (Vec<V3>, Vec<f64>) {
        let nodes = &self.nodes[from..];
        let (count, density, step) = (nodes.len(), self.flows.density(), f64::from(dt));
        let mut to = vec![[0.0f64; 3]; count];
        let mut inert = vec![0.0f64; count];
        for i in 0..count {
            let next = nodes.get(i + 1).filter(|n| n.tied).map_or(0.0, |n| n.piece.volume);
            let mass = (0.5 * density * (nodes[i].piece.volume + next)).max(1e-7);
            let long =
                if i > 0 && nodes[i].tied { apart(nodes[i - 1].p, nodes[i].p) } else { nodes.get(i + 1).map_or(1.0, |n| apart(n.p, nodes[i].p)) };
            let d = thick(if nodes[i].piece.volume > 0.0 { nodes[i].piece.volume } else { next }, long);
            let gust = |k: u64| 2.0 * rng::noise1(self.seed, k, f64::from(self.time) * 12.0 + (from + i) as f64 * 0.15) - 1.0;
            let air = self.wind.at(nodes[i].p, gust);
            let drag = drags(d, apart(air, nodes[i].v), density);
            let (m, c) = (f64::from(mass), f64::from(drag));
            inert[i] = m / (step * step) * (1.0 + c * step);
            let at = nodes[i].place();
            for k in 0..3 {
                let falls = if k == 2 { -f64::from(GRAVITY * self.heavy) } else { 0.0 };
                let v = (f64::from(nodes[i].v[k]) + (falls + c * f64::from(air[k])) * step) / (1.0 + c * step);
                to[i][k] = at[k] + v * step;
            }
        }
        (to, inert)
    }

    /// What the plastic remembers follows: how long and how bent it would like to be. What is pulled too hard tears.
    fn remember(&mut self, from: usize, dt: f32, held: bool, before: &[[f32; 3]], free_to: &[[f32; 3]], bodies: &[[Body; RINGS]]) {
        let flows = std::sync::Arc::clone(&self.flows);
        let nodes = &mut self.nodes[from..];
        let (count, head) = (nodes.len(), nodes.len() - 1);
        let (eases, was_drawn) = (self.eases, std::mem::take(&mut self.drawn));
        for i in 1..count {
            if !nodes[i].real() {
                continue;
            }
            let long = apart(nodes[i - 1].p, nodes[i].p).max(0.02);
            // What it bears is told by the forces, not by where contacts have put it since.
            let taut = long.min(apart(free_to[i - 1], free_to[i]).max(0.02));
            let (mut pull, mut bears) = (0.0, 0.0);
            for (k, &body) in bodies[i].iter().enumerate() {
                let goes = dt / body.forgets;
                let rest = nodes[i].piece.rest[k].max(0.01);
                let new = (rest + goes * long) / (1.0 + goes);
                nodes[i].piece.rest[k] = new;
                pull += body.stiff * (taut / new - 1.0) / RINGS as f32;
                bears += flows.bears(body) / RINGS as f32;
            }
            let most = eases.unwrap_or(EASES * bears);
            if held && i == head {
                self.drawn = eases.is_some() && pull > if was_drawn { 0.5 * most } else { most };
                if pull > most {
                    // Right at the nozzle the melt is still coming out: it is drawn thinner there and does not tear.
                    let give = (pull / most).min(1e3);
                    nodes[i].piece.rest = nodes[i].piece.rest.map(|r| r.max(0.01) + (long - r.max(0.01)) * (1.0 - 1.0 / give));
                    pull = most;
                }
            }
            let leather = {
                let mean = bodies[i].iter().map(|b| b.stiff).sum::<f32>() / RINGS as f32;
                nodes[i].piece.temp.iter().sum::<f32>() / RINGS as f32 > flows.material.set_temp_c
                    && mean > LEATHER * 3.0 * flows.material.polymer.plateau_pa
            };
            if leather && pull > bears {
                // Between glass and melt a plastic does not break: it yields and is drawn out, as a film that is stretched warm.
                let give = pull / bears;
                nodes[i].piece.rest = nodes[i].piece.rest.map(|r| r.max(0.01) + (long - r.max(0.01)) * (1.0 - 1.0 / give));
                pull = bears;
            }
            let lies = nodes[i - 1].hold == Hold::Fixed && nodes[i].hold == Hold::Fixed;
            if pull > bears && !lies || thick(nodes[i].piece.volume, long) <= THINNEST {
                nodes[i].tied = false;
                // The pull that tore it is gone and leaves no speed behind.
                nodes[i].v = [0.0; 3];
                nodes[i - 1].v = [0.0; 3];
                continue;
            }
            if i < 2 || !nodes[i - 1].tied {
                continue;
            }
            let (a, b) = (way(nodes[i - 2].p, nodes[i - 1].p), way(nodes[i - 1].p, nodes[i].p));
            let now = [0, 1, 2].map(|k| b[k] - a[k]);
            let old = way(before[i - 2], before[i - 1]);
            for (k, &body) in bodies[i].iter().enumerate() {
                let goes = dt / body.forgets;
                let bent = turn(nodes[i].bend[k], old, a);
                nodes[i].bend[k] = [0, 1, 2].map(|j| (bent[j] + goes * now[j]) / (1.0 + goes));
            }
        }
    }

    /// It sets from where it is held: what is cold and hangs on something firm is firm itself. And what stuck is there for others.
    fn set_firm(&mut self, from: usize, free: &[bool], ground: &mut Ground) {
        for (k, _) in free.iter().enumerate().filter(|(_, f)| **f) {
            if self.nodes[from + k].hold == Hold::Fixed {
                settle(&self.nodes, from + k, ground);
            }
        }
        let calm = |s: &Self, i: usize| free[i - from] && s.nodes[i].hold != Hold::Fixed && length(s.nodes[i].v) < RESTS;
        let last = self.nodes.len();
        for i in from + 1..last {
            let out = self.nodes[i - 1].out + apart(self.nodes[i - 1].p, self.nodes[i].p);
            if out < STANDS && calm(self, i) && self.nodes[i].tied && self.nodes[i - 1].stuck && self.cold(i) {
                (self.nodes[i].hold, self.nodes[i].stuck, self.nodes[i].out) = (Hold::Fixed, true, out);
                settle(&self.nodes, i, ground);
            }
        }
        for i in (from..last - 1).rev() {
            let out = self.nodes[i + 1].out + apart(self.nodes[i + 1].p, self.nodes[i].p);
            if out < STANDS && calm(self, i) && self.nodes[i + 1].tied && self.nodes[i + 1].stuck && self.cold(i + 1) {
                (self.nodes[i].hold, self.nodes[i].stuck, self.nodes[i].out) = (Hold::Fixed, true, out);
                settle(&self.nodes, i, ground);
            }
        }
    }

    /// Thickness at a point, mm: the mean of the pieces that meet there.
    pub fn thickness(&self, i: usize) -> f32 {
        let piece = |i: usize| self.nodes.get(i).filter(|n| n.real()).map(|n| thick(n.piece.volume, apart(self.nodes[i - 1].p, n.p)));
        match (piece(i), piece(i + 1)) {
            (Some(a), Some(b)) => (a + b) * 0.5,
            (a, b) => a.or(b).unwrap_or(THINNEST),
        }
    }
}

/// Something a point can lean on: the way out of it, how far along that way the point has to be, mm, and what the friction holds
/// it back with, µN/mm.
#[derive(Clone, Copy)]
struct Rest {
    out: V3,
    at: f64,
    rubs: f64,
    was: V3,
}

fn dot(a: &V3, b: &V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn apart3(a: &V3, b: &V3) -> f64 {
    dot(&minus3(a, b), &minus3(a, b)).sqrt()
}

fn minus3(a: &V3, b: &V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}

/// What the cold points of a strand would run into on the way to where they start from in this step. It belongs to the balance of
/// forces: a stiff strand whose points were moved out of the way one by one would be bent like a spring and jump off. The same goes
/// for the `ceiling`, above which the nozzle sweeps it down.
fn leans(nodes: &mut [Node], starts: &[V3], free: &[bool], flows: &Flows, ground: &Ground, ceiling: f64) -> Vec<Option<Rest>> {
    let sizes: Vec<Option<f32>> = (0..nodes.len()).map(|i| radius(nodes, i)).collect();
    let mut one = |i: usize| {
        let r = sizes[i].filter(|_| free[i])?;
        let n = &mut nodes[i];
        if flows.body(n.piece.temp[RINGS - 1], n.piece.crystals).forgets <= LIES && n.real() {
            return None; // it is wet and sticks
        }
        let was = n.place();
        let to = starts[i].map(|v| v as f32);
        n.look_around(r, ground);
        let mut deepest: Option<(f64, Rest)> = None;
        let mut lean = |out: V3, at: f64| {
            // What is in it already comes out slowly.
            let at = at.min(dot(&out, &was) + f64::from(PUSHES));
            let deep = at - dot(&out, &starts[i]);
            // The ceiling counts from further off: a curl springs up faster than plastic falls.
            let near = if out[2] < -0.999 { f64::from(FAST * DT) } else { f64::from(NEAR) };
            if deep > -near && deepest.is_none_or(|d| deep > d.0) {
                deepest = Some((deep, Rest { out, at, rubs: 0.0, was }));
            }
        };
        for s in &n.near {
            let (gap, out) = s.gap(n.p);
            let out = out.map(f64::from);
            lean(out, dot(&out, &was) - f64::from(gap - r));
        }
        let (floor, _) = ground.around(to, n.p[2]);
        if floor.is_finite() {
            lean([0.0, 0.0, 1.0], f64::from(floor + r));
        }
        if starts[i][2] > ceiling - f64::from(FAST * DT) {
            lean([0.0, 0.0, -1.0], -ceiling);
        }
        let (_, rest) = deepest?;
        // Friction as a brake that holds with its full force at the speed of the last step.
        Some(Rest { rubs: f64::from(RUBS * n.load / n.slid.max(CREEPS)), ..rest })
    };
    (0..starts.len()).map(&mut one).collect()
}

/// Half the thickness of a strand at a point: of the piece that ends there, or else of the next.
fn radius(nodes: &[Node], i: usize) -> Option<f32> {
    let k = if nodes[i].real() { i } else { i + 1 };
    let n = nodes.get(k).filter(|n| k > 0 && n.real())?;
    Some(0.5 * thick(n.piece.volume, apart(nodes[k - 1].p, n.p)))
}

/// What pulls on the points of a strand in one step.
struct Pulls<'a> {
    /// Where every point would go by itself, and how hard it is held to that.
    to: &'a [V3],
    inert: &'a [f64],
    springs: &'a [Spring],
    hinges: &'a [Hinge],
    rests: &'a [Option<Rest>],
    free: &'a [bool],
}

/// Where everything balances, by Newton's method: every spring and hinge at once.
fn solve(was: &[V3], p: &Pulls) -> Vec<V3> {
    let &Pulls { to, inert, springs, hinges, rests, .. } = p;
    let energy = |x: &[V3]| energy(x, to, inert, springs, hinges) + rests.iter().zip(x).filter_map(|(r, x)| Some(r.as_ref()?.energy(x))).sum::<f64>();
    let mut x: Vec<V3> = was.to_vec();
    let count = x.len();
    let mut now = energy(&x);
    let mut band = Band::new(count);
    for _ in 0..ROUNDS {
        fill(&mut band, &x, p);
        // How steeply the energy falls that way.
        let slope: Vec<V3> = band.right.clone();
        band.solve();
        let most = band.right.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
        let falls: f64 = slope.iter().flatten().zip(band.right.iter().flatten()).map(|(a, b)| a * b).sum();
        let mut share = if most > FAR { FAR / most } else { 1.0 };
        let mut new = x.clone();
        for _ in 0..HALVES {
            for ((n, x), d) in new.iter_mut().zip(&x).zip(&band.right) {
                *n = std::array::from_fn(|k| x[k] + share * d[k]);
            }
            let e = energy(&new);
            if e <= now - 1e-4 * share * falls + 1e-9 * now.abs() || most < CLOSE {
                now = e;
                break;
            }
            share *= 0.4;
        }
        x = new;
        if most < CLOSE || share * falls < IDLE * count as f64 {
            break;
        }
    }
    x
}

impl Rest {
    /// Adds its force on a point at `x`, and how that changes with it.
    fn push(&self, x: &V3, force: &mut V3, stiff: &mut M3) {
        let (deep, moved) = (self.at - dot(&self.out, x), minus3(x, &self.was));
        let press = if deep > 0.0 { PRESSES } else { 0.0 };
        let off = dot(&self.out, &moved);
        for a in 0..3 {
            force[a] += press * deep * self.out[a] - self.rubs * (moved[a] - off * self.out[a]);
            for (b, s) in stiff[a].iter_mut().enumerate() {
                *s += (press - self.rubs) * self.out[a] * self.out[b] + if a == b { self.rubs } else { 0.0 };
            }
        }
    }

    fn energy(&self, x: &V3) -> f64 {
        let (deep, moved) = ((self.at - dot(&self.out, x)).max(0.0), minus3(x, &self.was));
        let off = dot(&self.out, &moved);
        0.5 * (PRESSES * deep * deep + self.rubs * (dot(&moved, &moved) - off * off).max(0.0))
    }
}

/// The forces and their slopes at `x`.
fn fill(band: &mut Band, x: &[V3], p: &Pulls) {
    let &Pulls { to, inert, springs, hinges, rests, free } = p;
    let count = x.len();
    band.clear();
    for i in 0..count {
        for k in 0..3 {
            band.diag[i][k][k] += inert[i];
            band.right[i][k] -= inert[i] * (x[i][k] - to[i][k]);
        }
        let Some(r) = rests[i] else { continue };
        r.push(&x[i], &mut band.right[i], &mut band.diag[i]);
    }
    for i in (1..count).filter(|i| springs[*i].stiff > 0.0 && (free[*i] || free[*i - 1])) {
        let s = &springs[i];
        let d: V3 = std::array::from_fn(|k| x[i][k] - x[i - 1][k]);
        let long = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-3);
        let u = d.map(|v| v / long);
        let force = s.stiff * (long - s.rest) + s.pull;
        let side = (force / long).max(0.0);
        for a in 0..3 {
            band.right[i][a] -= force * u[a];
            band.right[i - 1][a] += force * u[a];
            for b in 0..3 {
                let h = (s.stiff - side) * u[a] * u[b] + if a == b { side } else { 0.0 };
                band.diag[i][a][b] += h;
                band.diag[i - 1][a][b] += h;
                band.one[i][a][b] -= h;
            }
        }
    }
    for i in (2..count).filter(|i| hinges[*i].stiff > 0.0 && (free[*i] || free[*i - 1] || free[*i - 2])) {
        let h = &hinges[i];
        let c = [h.over[0], -h.over[0] - h.over[1], h.over[1]];
        let e: V3 = std::array::from_fn(|k| c[0] * x[i - 2][k] + c[1] * x[i - 1][k] + c[2] * x[i][k] - h.wants[k]);
        for (n, a) in c.iter().enumerate() {
            (0..3).for_each(|k| band.right[i - 2 + n][k] -= h.stiff * a * e[k]);
        }
        for k in 0..3 {
            (0..3).for_each(|n| band.diag[i - 2 + n][k][k] += h.stiff * c[n] * c[n]);
            band.one[i - 1][k][k] += h.stiff * c[0] * c[1];
            band.one[i][k][k] += h.stiff * c[1] * c[2];
            band.two[i][k][k] += h.stiff * c[0] * c[2];
        }
    }
    for (i, free) in free.iter().enumerate() {
        if !free {
            band.diag[i] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            (band.right[i], band.one[i], band.two[i]) = ([0.0; 3], [[0.0; 3]; 3], [[0.0; 3]; 3]);
            if i + 1 < count {
                band.one[i + 1] = [[0.0; 3]; 3];
            }
            if i + 2 < count {
                band.two[i + 2] = [[0.0; 3]; 3];
            }
        }
    }
}

/// What a step makes as small as it can: the work against inertia and air, and what is stored in the springs and bends, pJ.
fn energy(x: &[V3], to: &[V3], inert: &[f64], springs: &[Spring], hinges: &[Hinge]) -> f64 {
    let mut sum = 0.0;
    for i in 0..x.len() {
        sum += 0.5 * inert[i] * (0..3).map(|k| (x[i][k] - to[i][k]).powi(2)).sum::<f64>();
        let s = &springs[i];
        if s.stiff > 0.0 {
            let long = (0..3).map(|k| (x[i][k] - x[i - 1][k]).powi(2)).sum::<f64>().sqrt();
            sum += 0.5 * s.stiff * (long - s.rest).powi(2) + s.pull * long;
        }
        let h = &hinges[i];
        if h.stiff > 0.0 {
            let bent = |k: usize| h.over[1] * (x[i][k] - x[i - 1][k]) - h.over[0] * (x[i - 1][k] - x[i - 2][k]) - h.wants[k];
            sum += 0.5 * h.stiff * (0..3).map(|k| bent(k).powi(2)).sum::<f64>();
        }
    }
    sum
}

/// The force with which springs and bends pull at every point, µN.
fn pulls(x: &[V3], springs: &[Spring], hinges: &[Hinge]) -> Vec<V3> {
    let mut out = vec![[0.0; 3]; x.len()];
    for i in 1..x.len() {
        let s = &springs[i];
        if s.stiff > 0.0 {
            let d: V3 = std::array::from_fn(|k| x[i][k] - x[i - 1][k]);
            let long = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-3);
            let force = (s.stiff * (long - s.rest) + s.pull) / long;
            for k in 0..3 {
                out[i][k] -= force * d[k];
                out[i - 1][k] += force * d[k];
            }
        }
        let h = &hinges[i];
        if h.stiff > 0.0 {
            let c = [h.over[0], -h.over[0] - h.over[1], h.over[1]];
            for k in 0..3 {
                let e = c[0] * x[i - 2][k] + c[1] * x[i - 1][k] + c[2] * x[i][k] - h.wants[k];
                (0..3).for_each(|n| out[i - 2 + n][k] -= h.stiff * c[n] * e);
            }
        }
    }
    out
}

/// The pieces of strand that end at a point that is fixed now carry what comes later.
fn settle(nodes: &[Node], i: usize, ground: &mut Ground) {
    for (a, b) in [(i.wrapping_sub(1), i), (i, i + 1)] {
        let (Some(p), Some(q)) = (nodes.get(a), nodes.get(b)) else { continue };
        if q.real() && p.hold == Hold::Fixed && q.hold == Hold::Fixed {
            ground.rod(p.p, q.p, thick(q.piece.volume, apart(p.p, q.p)), q.number.max(1));
        }
    }
}

/// Keeps a point of a strand with the radius `r` out of what is there, and lets it stick or slide. `skin`: its outside.
fn touch(n: &mut Node, before: [f32; 3], r: f32, skin: Body, dt: f32, held: bool, ground: &Ground) {
    n.look_around(r, ground);
    // The deepest contact, and where to.
    let mut touches = false;
    for s in &n.near {
        let (gap, out) = s.gap(n.p);
        let gap = gap - r;
        if gap > WETS {
            continue;
        }
        touches = true;
        if gap < -0.5 * r && skin.forgets > LIES {
            // It went too fast to be stopped by the balance of forces.
            (0..3).for_each(|k| n.p[k] += out[k] * PUSHES);
        }
    }
    let (floor, roof) = ground.around(n.p, before[2]);
    if floor.is_infinite() {
        // A wall, not a floor: it stops the way sideways.
        (n.p[0], n.p[1]) = (before[0], before[1]);
        touches = true;
    } else {
        n.p[2] = n.p[2].min((roof - r).max(floor + r));
        touches |= n.p[2] <= floor + r + 0.5 * WETS;
        if skin.forgets < LIES || n.p[2] < floor + 0.5 * r {
            n.p[2] = n.p[2].max(floor + r);
        }
    }
    if !touches {
        (n.tacks, n.lies) = (0.0, 0.0);
        return;
    }
    // Tack: a face wets another once it has had the time to flow (Dahlquist: softer than 0.3 MPa, which a melt is after the time
    // in which it forgets).
    n.tacks += dt / skin.forgets;
    if n.tacks >= 1.0 {
        (n.hold, n.stuck, n.v) = (Hold::Fixed, true, [0.0; 3]);
        return;
    }
    if skin.forgets < LIES {
        // Wet faces do not slide.
        n.p = [before[0], before[1], n.p[2]];
    }
    n.lies = if apart(n.p, before) < RESTS * dt { n.lies + dt } else { 0.0 };
    if n.lies > LIES && skin.forgets > LIES {
        n.hold = if held { Hold::Lies } else { Hold::Fixed };
    }
}

/// Keeps the points a strand is made of apart where it crosses itself. Hot plastic sticks together there, cold plastic rubs.
/// `before`: where the points were.
fn uncross(nodes: &mut [Node], before: &[[f32; 3]], free: &[bool], hot: impl Fn(&Node) -> bool) {
    // Way along the strand.
    let mut way = vec![0.0; nodes.len()];
    for i in 1..nodes.len() {
        way[i] = way[i - 1] + if nodes[i].tied { nodes[i].piece.rest[RINGS - 1] } else { 1.0 };
    }
    let size: Vec<f32> = (0..nodes.len())
        .map(|i| if i > 0 && nodes[i].real() { thick(nodes[i].piece.volume, apart(nodes[i - 1].p, nodes[i].p)) } else { 0.0 })
        .collect();
    // Boxes around so many points in a row, so that most of them need no look.
    const ROW: usize = 12;
    let boxes: Vec<[[f32; 3]; 2]> = nodes
        .chunks(ROW)
        .map(|c| {
            c.iter().fold([[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]], |b, n| {
                [0, 1].map(|s| [0, 1, 2].map(|k| if s == 0 { b[0][k].min(n.p[k]) } else { b[1][k].max(n.p[k]) }))
            })
        })
        .collect();
    for i in 3..nodes.len() {
        let mut j = 0;
        while j < i - 2 {
            if j % ROW == 0 {
                let (b, p) = (&boxes[j / ROW], nodes[i].p);
                if (0..3).any(|k| p[k] < b[0][k] - WIDE || p[k] > b[1][k] + WIDE) {
                    j += ROW;
                    continue;
                }
            }
            j += 1;
            let j = j - 1;
            let (p, q) = (nodes[i].p, nodes[j].p);
            let clear = 0.5 * (size[i] + size[j]);
            if (p[0] - q[0]).abs() > clear || (p[1] - q[1]).abs() > clear || (p[2] - q[2]).abs() > clear {
                continue;
            }
            let (off, moves) = (apart(p, q), [free[i], free[j]]);
            if !(1e-4..clear).contains(&off) || way[i] - way[j] < 2.5 * clear || moves == [false; 2] {
                continue;
            }
            let half = if moves == [true; 2] { 0.5 } else { 1.0 };
            let grip = if hot(&nodes[i]) && hot(&nodes[j]) { 1.0 } else { RUBS };
            for k in 0..3 {
                let out = (p[k] - q[k]) / off * (clear - off).min(PUSHES) * half;
                // What both moved against each other.
                let slides = ((p[k] - before[i][k]) - (q[k] - before[j][k])) * grip * half;
                nodes[i].p[k] += if moves[0] { out - slides } else { 0.0 };
                nodes[j].p[k] -= if moves[1] { out - slides } else { 0.0 };
            }
        }
    }
}

/// Keeps a point out of the nozzle with its tip at `tip`: a flat end and a cone of 45° above.
fn outside(p: &mut [f32; 3], tip: [f32; 3], r: f32) {
    let up = p[2] - tip[2];
    if !(0.0..CONE).contains(&up) {
        return;
    }
    let d = [p[0] - tip[0], p[1] - tip[1]];
    let (way, clear) = (d[0].hypot(d[1]), FLAT + up + r);
    if way < clear {
        // Right below the tip it stays below; higher up it slides off the side.
        if up < clear - way && up < r + FLAT {
            p[2] = tip[2];
        } else if way > 1e-4 {
            (p[0], p[1]) = (tip[0] + d[0] / way * clear, tip[1] + d[1] / way * clear);
        }
    }
}

/// How a loose piece moves as a whole.
struct Rigid {
    /// Its middle before and after.
    from: V3,
    to: V3,
    /// The axis it turns about, its length, and the angle.
    axis: V3,
    long: f64,
    angle: f64,
}

impl Rigid {
    /// The motion that brings points closest from the first places to the second ones, by the moments about the middle.
    fn between([was, to]: [&[V3]; 2], mass: &[f64]) -> Self {
        let all: f64 = mass.iter().sum();
        let middle = |x: &[V3]| -> V3 { std::array::from_fn(|k| mass.iter().zip(x).map(|(m, x)| m * x[k]).sum::<f64>() / all) };
        let (a, b) = (middle(was), middle(to));
        let (mut moment, mut tensor) = ([0.0; 3], [[0.0; 3]; 3]);
        for (i, &m) in mass.iter().enumerate() {
            let r = minus3(&was[i], &a);
            let d = minus3(&minus3(&to[i], &b), &r);
            for k in 0..3 {
                let (u, v) = ((k + 1) % 3, (k + 2) % 3);
                moment[k] += m * (r[u] * d[v] - r[v] * d[u]);
                (0..3).for_each(|j| tensor[k][j] += m * (if j == k { dot(&r, &r) } else { 0.0 } - r[k] * r[j]));
            }
        }
        // A straight one does not turn about itself.
        let least = 1e-3 * (tensor[0][0] + tensor[1][1] + tensor[2][2]) + 1e-12;
        (0..3).for_each(|k| tensor[k][k] += least);
        let axis = on(&inverse(&tensor), &moment);
        let long = dot(&axis, &axis).sqrt();
        Rigid { from: a, to: b, axis, long, angle: long.min(TURNS) }
    }

    fn turn(&self, v: V3) -> V3 {
        spin(v, self.axis, self.long, self.angle)
    }

    fn place(&self, p: &V3) -> V3 {
        let r = self.turn(minus3(p, &self.from));
        std::array::from_fn(|k| self.to[k] + r[k])
    }
}

/// Moves a rigid piece from `x` to where its inertia, which pulls it `to` where it would fly, balances what it leans on: Newton's method
/// for its three ways and three turns.
fn tumble(x: &mut [V3], to: &[V3], inert: &[f64], rests: &[Option<Rest>]) {
    if rests.iter().all(Option::is_none) {
        return;
    }
    let energy = |x: &[V3]| -> f64 {
        (0..x.len())
            .map(|i| {
                let d = minus3(&x[i], &to[i]);
                0.5 * inert[i] * dot(&d, &d) + rests[i].map_or(0.0, |r| r.energy(&x[i]))
            })
            .sum()
    };
    let all: f64 = inert.iter().sum();
    let mut now = energy(x);
    for _ in 0..ROUNDS {
        let middle: V3 = std::array::from_fn(|k| inert.iter().zip(&*x).map(|(m, x)| m * x[k]).sum::<f64>() / all);
        let (mut a, mut b) = ([[0.0f64; 6]; 6], [0.0f64; 6]);
        for i in 0..x.len() {
            let r = minus3(&x[i], &middle);
            let d = minus3(&to[i], &x[i]);
            let (mut force, mut stiff) = (d.map(|v| v * inert[i]), [[0.0; 3]; 3]);
            (0..3).for_each(|k| stiff[k][k] = inert[i]);
            if let Some(rest) = rests[i] {
                rest.push(&x[i], &mut force, &mut stiff);
            }
            // How the point moves with each of the six: along an axis, or around it.
            let ways: [V3; 6] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, -r[2], r[1]], [r[2], 0.0, -r[0]], [-r[1], r[0], 0.0]];
            for (n, way) in ways.iter().enumerate() {
                b[n] += dot(way, &force);
                let pulls = on(&stiff, way);
                (0..6).for_each(|m| a[m][n] += dot(&ways[m], &pulls));
            }
        }
        // A straight one does not turn about itself.
        let least = 1e-6 * (a[3][3] + a[4][4] + a[5][5]) + 1e-12;
        (3..6).for_each(|k| a[k][k] += least);
        let step = six(a, b);
        let axis: V3 = [step[3], step[4], step[5]];
        let long = dot(&axis, &axis).sqrt();
        let falls: f64 = step.iter().zip(&b).map(|(s, b)| s * b).sum();
        let mut share = (TURNS / long.max(1e-12)).min(1.0);
        let mut new = x.to_vec();
        for _ in 0..HALVES {
            for (n, x) in new.iter_mut().zip(&*x) {
                let r = spin(minus3(x, &middle), axis, long, long * share);
                *n = std::array::from_fn(|k| middle[k] + share * step[k] + r[k]);
            }
            let e = energy(&new);
            if e <= now - 1e-4 * share * falls + 1e-9 * now.abs() {
                now = e;
                break;
            }
            share *= 0.4;
        }
        x.copy_from_slice(&new);
        if share * falls < 1e-3 * IDLE {
            break;
        }
    }
}

/// Solves six equations, which are symmetric and positive.
fn six(mut a: [[f64; 6]; 6], mut b: [f64; 6]) -> [f64; 6] {
    for i in 0..6 {
        for j in i + 1..6 {
            let f = a[j][i] / a[i][i];
            let row = a[i];
            a[j].iter_mut().zip(row).skip(i).for_each(|(a, r)| *a -= f * r);
            b[j] -= f * b[i];
        }
    }
    for i in (0..6).rev() {
        let known: f64 = (i + 1..6).map(|k| a[i][k] * b[k]).sum();
        b[i] = (b[i] - known) / a[i][i];
    }
    b
}

/// Turns `v` about `axis`, whose length is `long`, by `angle`.
fn spin(v: V3, axis: V3, long: f64, angle: f64) -> V3 {
    if long < 1e-12 {
        return v;
    }
    let u = axis.map(|a| a / long);
    let (sin, cos) = angle.sin_cos();
    let along = (u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) * (1.0 - cos);
    std::array::from_fn(|k| {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        v[k] * cos + (u[a] * v[b] - u[b] * v[a]) * sin + u[k] * along
    })
}

/// The direction from one point to another.
fn way(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let l = apart(a, b).max(1e-4);
    [0, 1, 2].map(|k| (b[k] - a[k]) / l)
}

/// Turns `v` the way the direction `a` turned into `b`.
fn turn(v: [f32; 3], a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (axis, cos) = (cross(a, b), dot(a, b));
    if cos < -0.9 {
        return v;
    }
    let (side, along) = (cross(axis, v), dot(axis, v) / (1.0 + cos));
    [0, 1, 2].map(|k| v[k] * cos + side[k] + axis[k] * along)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::materials::PLA;

    const ROOM: Wind = Wind { nozzle: [0.0, 0.0, 50.0], fans: [0.0; 3], speeds: [3000.0, 1500.0, 200.0], air_c: 25.0, bed_c: 25.0, reach: 10.0 };

    /// A print with something right below the nozzle at its start and end, `gap` mm apart.
    fn posts(gap: f32, z: f32) -> Ground {
        let line = |x: f32| layerlens_beads::Bead {
            a: [x, -3.0, z],
            b: [x, 3.0, z],
            width: [0.42; 2],
            height: [0.2; 2],
            joint: [0.0; 2],
            layer: 0,
            filament: 0,
            feature: 0,
            flags: 0,
            gloss: 128,
        };
        let lines = [line(-1.0), line(gap + 1.0)];
        let mut g = Ground::new(&lines);
        g.begin(100, z);
        g
    }

    /// PLA Ingeo 3251D, which runs much easier than what filament is made of.
    fn ingeo() -> MaterialProps {
        let polymer = crate::polymer::Polymer { n: 0.3846, tau_pa: 1.29e5, d1_pa_s: 2.045e7, d2_c: 100.0, a1: 16.71, ..PLA.polymer };
        MaterialProps { polymer, ..PLA }
    }

    /// Draws a strand `d` mm thick over a gap and gives how far its lowest point is below the ends.
    fn spans(material: &MaterialProps, gap: f32, d: f32, speed: f32, melt_c: f32, wind: Wind) -> f32 {
        let mut ground = posts(gap, 50.0);
        let mut s = Strand::new([0.0, 0.0, 50.0], Some([1.0, 0.0, 0.0]), 0, Arc::new(Flows::new(material)), melt_c, wind, 0.5, 1);
        let area = std::f32::consts::FRAC_PI_4 * d * d;
        let n = (gap / 0.5).round() as usize;
        for k in 0..n {
            let x = |k: usize| [k as f32 * gap / n as f32, 0.0, 50.0];
            let long = gap / n as f32;
            s.feed([x(k), x(k + 1)], area * long, area, long / speed, 0, &mut ground);
        }
        s.finish(true, &mut ground, &mut |_| true);
        50.0 - s.nodes.iter().map(|n| n.p[2]).fold(f32::INFINITY, f32::min)
    }

    /// A stiff strand that curls up at the nozzle leans against what sweeps it down, and gets no further than it is long. Pushed down
    /// point by point it was wound up like a spring, faster with every step, and torn to many times its length.
    #[test]
    fn a_curl_under_the_nozzle_is_not_wound_up() {
        let mut ground = posts(300.0, 80.0);
        let mut s = Strand::new([0.0, 0.0, 50.0], None, 0, Arc::new(Flows::new(&PLA)), 25.0, ROOM, 0.5, 1);
        for k in 1..40 {
            let mut n = Node { tied: true, ..Node::new([0.5 * k as f32, 0.0, 50.0], Hold::Free, 0) };
            n.piece = Piece { volume: 0.05, temp: [25.0; RINGS], rest: [0.5; RINGS], crystals: 0.0, loses: 50.0 };
            // It would like to be a ring of 5 mm.
            n.bend = [[0.0, 0.02, 0.1]; RINGS];
            s.nodes.push(n);
        }
        s.nodes[0].hold = Hold::Free;
        let (mut far, mut late) = (0.0f32, 0.0f32);
        for k in 0..500 {
            let was: Vec<[f32; 3]> = s.nodes.iter().map(|n| n.p).collect();
            s.step(DT, Head::Held, &mut ground);
            let moved = s.nodes.iter().zip(&was).map(|(n, w)| apart(n.p, *w)).fold(0.0, f32::max);
            far = s.nodes.iter().map(|n| apart(n.p, [19.5, 0.0, 50.0])).fold(far, f32::max);
            if k >= 400 {
                late = late.max(moved);
            }
        }
        println!("at most {far:.1} mm from the nozzle, {late:.3} mm per step at the end");
        assert!(far < 20.0 && late < 1.5, "{far} {late}");
    }

    /// A cold, bent strand that hangs on nothing falls like a stone, whatever its stiffness, and lies on the plate then.
    #[test]
    fn a_stiff_strand_falls_freely() {
        let mut ground = posts(300.0, 80.0);
        let mut s = Strand::new([20.0, 0.0, 60.0], None, 0, Arc::new(Flows::new(&PLA)), 25.0, ROOM, 0.5, 1);
        let at = |k: usize| [20.0 + 10.0 * (k as f32 * 0.05).sin(), 10.0 * (k as f32 * 0.05).cos() - 10.0, 60.0 - 0.1 * k as f32];
        for k in 1..60 {
            let long = apart(at(k - 1), at(k));
            let mut n = Node { tied: true, ..Node::new(at(k), Hold::Free, 0) };
            n.piece = Piece { volume: 0.1 * long, temp: [25.0; RINGS], rest: [long; RINGS], crystals: 0.0, loses: 50.0 };
            s.nodes.push(n);
        }
        s.nodes[0].hold = Hold::Free;
        for i in 2..s.nodes.len() {
            let (a, b) = (way(s.nodes[i - 2].p, s.nodes[i - 1].p), way(s.nodes[i - 1].p, s.nodes[i].p));
            s.nodes[i].bend = [[0, 1, 2].map(|k| b[k] - a[k]); RINGS];
        }
        let middle = |s: &Strand| s.nodes.iter().map(|n| n.p[2]).sum::<f32>() / s.nodes.len() as f32;
        let from = middle(&s);
        for _ in 0..15 {
            s.step(DT, Head::Free, &mut ground);
        }
        // g·t²/2 is 17.7 mm after 60 ms; implicit steps are half a step ahead, and the air takes a little.
        let fell = from - middle(&s);
        assert!((16.0..19.5).contains(&fell), "{fell} mm");
        s.finish(false, &mut ground, &mut |_| true);
        let low = s.nodes.iter().map(|n| n.p[2]).fold(f32::INFINITY, f32::min);
        assert!(s.gone < 1.0, "it does not come to rest");
        assert!(low < 0.3 && middle(&s) < 6.0, "it hangs in the air: {low} {}", middle(&s));
    }

    #[test]
    fn it_sags_like_measured_strands() {
        // Pricci et al., Polymers 2025, 17, 2858: PLA over 20 mm from a 1.2 mm nozzle in air of 25 °C. Nozzle °C, mm/s, fan, sag in
        // mm, g/h.
        let table = [
            (190.0, 45.0, 0.0, 3.67, 97.46),
            (190.0, 45.0, 1.0, 1.95, 36.46),
            (190.0, 45.0, 0.0, 5.59, 198.22),
            (190.0, 45.0, 1.0, 3.98, 207.13),
            (190.0, 90.0, 0.0, 3.17, 122.40),
            (190.0, 90.0, 1.0, 1.93, 69.80),
            (190.0, 90.0, 0.0, 4.81, 163.72),
            (190.0, 90.0, 1.0, 3.60, 214.01),
            (200.0, 45.0, 0.0, 5.28, 133.18),
            (200.0, 45.0, 1.0, 3.54, 108.58),
            (200.0, 45.0, 0.0, 5.69, 270.00),
            (200.0, 45.0, 1.0, 4.44, 231.42),
            (200.0, 90.0, 0.0, 3.65, 115.12),
            (200.0, 90.0, 1.0, 3.04, 112.90),
            (200.0, 90.0, 0.0, 3.65, 193.91),
            (200.0, 90.0, 1.0, 3.87, 181.11),
        ];
        let mut off = 0.0;
        for (temp, speed, fan, sag, flow) in table {
            // What is laid per mm, as a round strand.
            let area = flow / 3600.0 / 1.24e-3 / speed;
            let d = (area * 4.0 / std::f32::consts::PI).sqrt();
            let own = spans(&ingeo(), 20.0, d, speed, temp, Wind { fans: [fan, 0.0, 0.0], ..ROOM });
            off += (own / sag).ln() / table.len() as f32;
            println!("{temp} °C {speed} mm/s fan {fan} d {d:.2}: {own:.2} mm, measured {sag}");
            assert!((0.55..1.45).contains(&(own / sag)), "{own} mm instead of {sag}");
        }
        println!("mean factor {:.2}", off.exp());
        assert!((0.75..1.25).contains(&off.exp()));
    }

    #[test]
    fn a_strand_that_only_the_nozzle_holds_swings_down() {
        let mut ground = posts(60.0, 50.0);
        let mut s = Strand::new([10.0, 0.0, 50.0], None, 0, Arc::new(Flows::new(&PLA)), 215.0, ROOM, 0.5, 1);
        for k in 0..80 {
            let at = |k: usize| [10.0 + 0.5 * k as f32, 0.0, 50.0];
            s.feed([at(k), at(k + 1)], 0.0625, 0.16, 0.05, 0, &mut ground);
            if k % 10 == 9 {
                println!("mm {k}: start {:.2?} middle {:.2?} speed {:.1}", s.nodes[0].p, s.nodes[k / 2].p, length(s.nodes[k / 2].v));
            }
        }
        assert!(s.nodes[0].p[2] < 40.0, "{:?}", s.nodes[0].p);
    }

    #[test]
    fn it_falls_like_a_stone() {
        // Cut off at once: 0.1 s of free fall are 49 mm; the air brakes a thin strand noticeably.
        let mut ground = posts(20.0, 100.0);
        let mut s = Strand::new([0.0, 0.0, 100.0], None, 0, Arc::new(Flows::new(&PLA)), 215.0, ROOM, 0.5, 1);
        for k in 0..10 {
            s.feed([[0.5 * k as f32, 0.0, 100.0], [0.5 * (k + 1) as f32, 0.0, 100.0]], 0.063, 0.126, 0.001, 0, &mut ground);
        }
        let start = s.nodes.iter().map(|n| n.p[2]).sum::<f32>() / s.nodes.len() as f32;
        for _ in 0..25 {
            s.step(0.004, Head::Free, &mut ground);
        }
        let end = s.nodes.iter().map(|n| n.p[2]).sum::<f32>() / s.nodes.len() as f32;
        println!("fell {}", start - end);
        assert!((44.0..54.0).contains(&(start - end)));
    }

    #[test]
    fn a_bridge_of_a_small_nozzle() {
        let sag = |gap: f32, fan: f32| spans(&PLA, gap, 0.4, 50.0, 215.0, Wind { fans: [fan, 0.0, 0.0], ..ROOM });
        let [short, long, still] = [sag(10.0, 1.0), sag(40.0, 1.0), sag(40.0, 0.0)];
        println!("10 mm: {short} mm, 40 mm: {long} mm, without a fan {still} mm");
        assert!(short < 0.1 && long > 4.0 * short && long < 1.5);
        assert!(still > 2.0 * long && still < 4.0);
    }
}
