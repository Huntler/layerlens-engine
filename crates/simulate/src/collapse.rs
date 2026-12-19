//! Print failure: plastic that nothing holds falls. The print is followed in the order it is laid, over a map of how
//! high the plastic really stands. What rests on plastic, sticks to a held line beside it or spans a short gap stays;
//! everything else leaves the nozzle as a hot strand that falls, stretches, tears and piles up. The next layer then
//! finds air where plastic should be and falls as well: that, and nothing else, makes the spaghetti.

use layerlens_beads::{Bead, BeadPrint, SEAM, STRING};
use layerlens_toolpath::Motion;

use crate::config::SimConfig;
use crate::heat::Air;
use crate::lay::Laid;
use crate::materials::{GENERIC, MaterialProps};
use crate::rng;

/// Cell of the height map, mm.
const CELL: f32 = 0.25;
/// Room around the print for what rolls off it, mm.
const MARGIN: f32 = 15.0;
/// A line is looked at this often, mm: the strands of an infill below must not slip through.
const STEP: f32 = 0.4;
/// Length of a piece of strand, mm.
const LINK: f32 = 0.8;
/// A gap below a line that its own thickness still closes: this many layer heights, but at least so many mm (a support
/// keeps its distance on purpose).
const CLOSES: [f32; 2] = [1.6, 0.35];
/// The longest bridge that holds, mm (estimated for PLA with a fan).
const BRIDGE: f32 = 50.0;
/// A bridge runs about straight: the way may leave the line between its ends by this share of the span, but always by
/// so many mm: a small loop carries itself (estimated).
const STRAIGHT: [f32; 2] = [0.15, 3.0];
/// What spans a gap counts as this far out for the next layer, mm (estimated).
const SPANS: f32 = 0.3;
/// A loose end this long only droops, mm (estimated).
const LOOSE: f32 = 2.0;
/// A piece that is held in the middle but not at its ends counts as this much further out, mm (estimated).
const TIP: f32 = 0.35;
/// How far from firm ground lines still hold on to each other sideways, mm (estimated: one line, and
/// another one a few layers later).
const SIDEWAYS: f32 = 0.6;
/// What sticks out is stiffer with every layer on it: this much of the distance counts for the layer above (estimated).
const STIFFENS: f32 = 0.75;
/// Length of the beads a strand is drawn with, mm.
const SMOOTH: f32 = 0.35;
/// Gravity, mm/s².
const GRAVITY: f32 = 9810.0;
/// Time step and rounds of the strand's solver, s.
const DT: f32 = 0.002;
const ROUNDS: usize = 10;
/// Speed a strand loses to the air, 1/s, and how hard the fan shakes it, mm/s² (estimated).
const DRAG: f32 = 6.0;
const SHAKE: f32 = 800.0;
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
/// A hot strand is freely drawn out for so long after it left the nozzle, s (estimated).
const FRESH: f32 = 0.04;
/// A hot strand drawn thinner than this tears, mm (estimated).
const TEARS: f32 = 0.14;
/// A strand that lies slower than this, mm/s, or longer than this, s, sticks.
const RESTS: f32 = 15.0;
const STICKS: f32 = 0.05;
/// Time a strand gets to come to rest after it has set, s.
const SETTLE: f32 = 0.5;
/// Tag in the random hashes.
const TAG: u64 = 0xFA11;

/// One column of the print: how high plastic stands from the layers before, and what this layer put on it.
#[derive(Clone, Copy, Default)]
struct Cell {
    top: f32,
    /// How far that plastic sticks out from what carries it, mm.
    out: f32,
    /// This layer's number + 1, its top, and how far it sticks out.
    layer: u32,
    now: f32,
    reach: f32,
}

/// How high the plastic really stands.
struct Ground {
    low: [f32; 2],
    size: [usize; 2],
    cells: Vec<Cell>,
}

impl Ground {
    fn new(beads: &[Bead]) -> Self {
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in beads.iter().flat_map(|b| [b.a, b.b]) {
            for k in 0..2 {
                low[k] = low[k].min(p[k] - MARGIN);
                high[k] = high[k].max(p[k] + MARGIN);
            }
        }
        let size = [0, 1].map(|k| ((high[k] - low[k]).max(0.0) / CELL) as usize + 1);
        Ground { low, size, cells: vec![Cell::default(); size[0] * size[1]] }
    }

    fn index(&self, x: f32, y: f32) -> usize {
        let at = |v: f32, k: usize| (((v - self.low[k]) / CELL).max(0.0) as usize).min(self.size[k] - 1);
        at(y, 1) * self.size[0] + at(x, 0)
    }

    /// The top of everything below layer `l` at a point, and how far it sticks out.
    fn below(&self, x: f32, y: f32, l: u32) -> (f32, f32) {
        let c = &self.cells[self.index(x, y)];
        if c.layer == l + 1 || c.top > c.now { (c.top, c.out) } else { (c.now, c.reach) }
    }

    /// The top of everything at a point.
    fn top(&self, x: f32, y: f32) -> f32 {
        let c = &self.cells[self.index(x, y)];
        c.top.max(c.now)
    }

    /// How far this layer's plastic at a point is from firm ground.
    fn reach(&self, x: f32, y: f32, l: u32) -> Option<f32> {
        let c = &self.cells[self.index(x, y)];
        (c.layer == l + 1).then_some(c.reach)
    }

    fn lay(&mut self, x: f32, y: f32, l: u32, top: f32, reach: f32) {
        let i = self.index(x, y);
        let c = &mut self.cells[i];
        if c.layer == l + 1 {
            c.reach = c.reach.min(reach);
        } else {
            let (top_below, out) = if c.top > c.now { (c.top, c.out) } else { (c.now, c.reach) };
            *c = Cell { top: top_below, out, layer: l + 1, now: top, reach };
        }
    }

    fn pile(&mut self, p: [f32; 3], r: f32) {
        for (dx, dy) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
            let i = self.index(p[0] + dx, p[1] + dy);
            let top = p[2] + r * if dx == 0.0 && dy == 0.0 { 1.0 } else { 0.5 };
            if top > self.cells[i].top {
                (self.cells[i].top, self.cells[i].out) = (top, 0.0);
            }
        }
    }
}

/// A short stretch of a line as it was meant to be.
struct Piece {
    bead: u32,
    /// From and to, 0 to 1 along the bead.
    f: [f32; 2],
    /// It was laid already and only says where the strand after it begins.
    laid: bool,
    /// Distance from firm ground sideways; infinite when it hangs.
    reach: f32,
}

fn mix(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

fn point(b: &Bead, f: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| mix(b.a[k], b.b[k], f))
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The part of a bead between two places on it.
fn part(b: &Bead, [from, to]: [f32; 2]) -> Bead {
    let size = |v: [f32; 2]| [mix(v[0], v[1], from), mix(v[0], v[1], to)];
    Bead {
        a: point(b, from),
        b: point(b, to),
        width: size(b.width),
        height: size(b.height),
        joint: [if from == 0.0 { b.joint[0] } else { 0.0 }, if to == 1.0 { b.joint[1] } else { 0.0 }],
        flags: if from == 0.0 { b.flags } else { b.flags & !SEAM },
        ..*b
    }
}

/// Points across a piece, as (x, y).
fn across(b: &Bead, f: f32, offsets: &[f32]) -> impl Iterator<Item = [f32; 2]> {
    let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
    let len = d[0].hypot(d[1]).max(1e-6);
    let (p, w) = (point(b, f), mix(b.width[0], b.width[1], f));
    offsets.iter().map(move |o| [p[0] - d[1] / len * o * w, p[1] + d[0] / len * o * w])
}

/// Lets everything fall that nothing holds. `laid` keeps one entry per bead.
pub(crate) fn apply(
    print: BeadPrint,
    laid: Vec<Laid>,
    motion: &Motion,
    materials: &[MaterialProps],
    air: &Air,
    cfg: &SimConfig,
) -> (BeadPrint, Vec<Laid>) {
    let mut ground = Ground::new(&print.beads);
    let mut beads = Vec::with_capacity(print.beads.len());
    let mut times = Vec::with_capacity(print.beads.len());
    let mut layer_starts = vec![0u32];
    let weak = 1.0 / cfg.effects.collapse;
    for l in 0..print.layers.len() {
        let start = print.layer_starts[l] as usize;
        let line = Line { beads: print.layer(l), laid: &laid[start..], l: l as u32, weak, motion, materials, air, seed: cfg.seed };
        line.lay(&mut ground, &mut beads, &mut times);
        layer_starts.push(beads.len() as u32);
    }
    (BeadPrint { beads, layer_starts, ..print }, times)
}

/// One layer, and what is known about it.
struct Line<'a> {
    beads: &'a [Bead],
    laid: &'a [Laid],
    l: u32,
    /// Factor on everything that holds.
    weak: f32,
    motion: &'a Motion,
    materials: &'a [MaterialProps],
    air: &'a Air,
    seed: u64,
}

impl Line<'_> {
    fn lay(&self, ground: &mut Ground, out: &mut Vec<Bead>, times: &mut Vec<Laid>) {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut end = [f32::INFINITY; 3];
        for (i, b) in self.beads.iter().enumerate() {
            let on = apart(end, b.a) < 0.05;
            end = b.b;
            if !on {
                self.settle(&mut pieces, ground, out, times);
            }
            let n = (apart(b.a, b.b) / STEP).ceil().max(1.0) as usize;
            for k in 0..n {
                let f = [k as f32 / n as f32, (k + 1) as f32 / n as f32];
                let [from, mid, to] = [f[0], (f[0] + f[1]) * 0.5, f[1]].map(|f| self.holds(b, f, ground));
                let tip = if from.max(to).is_finite() { from.max(to) } else { mid + TIP };
                let reach = if mid.max(tip) <= SIDEWAYS * self.weak { mid.max(tip) } else { f32::INFINITY };
                let hangs = reach.is_infinite();
                pieces.push(Piece { bead: i as u32, f, laid: false, reach });
                // What is held is there for the lines that follow, also when they belong to the same path.
                if !hangs {
                    self.settle(&mut pieces, ground, out, times);
                }
            }
        }
        self.settle(&mut pieces, ground, out, times);
    }

    /// How far from firm ground the line is sideways: 0 on it, infinite in the air.
    fn holds(&self, b: &Bead, f: f32, ground: &Ground) -> f32 {
        let h = mix(b.height[0], b.height[1], f);
        let under = point(b, f)[2] - h * 0.5;
        let closes = (CLOSES[0] * h).max(CLOSES[1]);
        let wide = mix(b.width[0], b.width[1], f);
        // The further out it is carried, the more it leans over.
        const UNDER: [f32; 7] = [0.0, -0.18, 0.18, -0.36, 0.36, -0.48, 0.48];
        let below = across(b, f, &UNDER).map(|p| ground.below(p[0], p[1], self.l)).zip(UNDER);
        let out =
            below.filter(|((top, _), _)| under - top <= closes).map(|((_, out), o)| out * STIFFENS + o.abs() * wide).fold(f32::INFINITY, f32::min);
        if out <= SIDEWAYS * self.weak {
            return out;
        }
        let beside = across(b, f, &[-0.8, 0.8, -0.95, 0.95]).filter_map(|p| ground.reach(p[0], p[1], self.l)).fold(f32::INFINITY, f32::min);
        let reach = beside + wide;
        if reach <= SIDEWAYS * self.weak { reach } else { f32::INFINITY }
    }

    /// Lays the waiting pieces: at most one held one, at the end.
    fn settle(&self, pieces: &mut Vec<Piece>, ground: &mut Ground, out: &mut Vec<Bead>, times: &mut Vec<Laid>) {
        let Some(last) = pieces.last() else { return };
        let held_after = last.reach.is_finite() && !last.laid;
        let held_before = pieces[0].laid;
        let hanging = usize::from(held_before)..pieces.len() - usize::from(held_after);
        let near = pieces.iter().map(|p| p.reach).filter(|r| r.is_finite()).fold(0.0, f32::max);
        if !hanging.is_empty() && self.falls(&pieces[hanging.clone()], [held_before, held_after], near) {
            self.drop_strand(&pieces[hanging], [held_before, held_after], ground, out, times);
        } else {
            for p in &pieces[hanging] {
                self.put(p, if held_before && held_after { SPANS } else { SIDEWAYS * self.weak }, ground, out, times);
            }
        }
        if held_after && let Some(p) = pieces.pop() {
            self.put(&p, p.reach, ground, out, times);
            pieces.clear();
            pieces.push(Piece { laid: true, ..p });
        } else {
            pieces.clear();
        }
    }

    /// Puts a piece where it was meant to be, joined to the one before where both come from one bead.
    fn put(&self, p: &Piece, reach: f32, ground: &mut Ground, out: &mut Vec<Bead>, times: &mut Vec<Laid>) {
        let b = &self.beads[p.bead as usize];
        let top = (b.a[2] + b.b[2]) * 0.5 + b.height[0] * 0.5;
        let n = (apart(b.a, b.b) * (p.f[1] - p.f[0]) / 0.2).ceil().max(1.0) as usize;
        for k in 0..n {
            let f = mix(p.f[0], p.f[1], (k as f32 + 0.5) / n as f32);
            for q in across(b, f, &[-0.4, 0.0, 0.4]) {
                ground.lay(q[0], q[1], self.l, top, reach);
            }
        }
        let whole = part(b, p.f);
        match out.last_mut() {
            Some(o) if p.f[0] > 0.0 && o.flags & STRING == 0 && o.b == whole.a => {
                (o.b, o.width[1], o.height[1], o.joint[1]) = (whole.b, whole.width[1], whole.height[1], whole.joint[1]);
            }
            _ => {
                out.push(whole);
                times.push(self.laid[p.bead as usize]);
            }
        }
    }

    /// Whether a hanging stretch comes down: too long for a loose end, and no straight, short bridge. `near`: how far
    /// the plastic it hangs on sticks out itself.
    fn falls(&self, pieces: &[Piece], held: [bool; 2], near: f32) -> bool {
        let at = |p: &Piece, k: usize| point(&self.beads[p.bead as usize], p.f[k]);
        let way: f32 = pieces.iter().map(|p| apart(at(p, 0), at(p, 1))).sum();
        if held != [true; 2] {
            return held == [false; 2] || way > LOOSE * self.weak * (1.0 - 0.5 * near / (SIDEWAYS * self.weak));
        }
        if way <= LOOSE * self.weak {
            return false;
        }
        let (a, b) = (at(&pieces[0], 0), at(&pieces[pieces.len() - 1], 1));
        let span = apart(a, b);
        // To the stretch between the ends, not to the endless line: the way may go out and come back.
        let off = |q: [f32; 3]| {
            let f = (0..2).map(|k| (q[k] - a[k]) * (b[k] - a[k])).sum::<f32>() / (span * span).max(1e-6);
            apart(q, [0, 1, 2].map(|k| mix(a[k], b[k], f.clamp(0.0, 1.0))))
        };
        span > BRIDGE * self.weak || pieces.iter().any(|p| off(at(p, 1)) > STRAIGHT[1].max(STRAIGHT[0] * span))
    }

    /// How a strand of this material cools in the air.
    fn melt(&self, laid: &Laid, b: &Bead, d: f32) -> Melt {
        let state = self.motion.moves.get(laid.by as usize).and_then(|m| self.motion.states.get(m.state as usize));
        let material = self.materials.get(b.filament as usize).unwrap_or(&GENERIC);
        let nozzle = state.map(|s| s.nozzle_c).filter(|t| *t > 0.0).unwrap_or(material.nozzle_c);
        let base = self.air.base(b.a[2]).min(material.set_temp_c - 1.0);
        // A thin wire with air all around loses heat much faster than a line on the part.
        let air = WIRE[0] + WIRE[1] * state.map_or(1.0, |s| s.fan).clamp(0.0, 1.0);
        Melt::new(material, nozzle, base, material.density_g_cm3 * material.heat_capacity_j_gk * d * 0.25 * 1e3 / air)
    }

    fn drop_strand(&self, pieces: &[Piece], held: [bool; 2], ground: &mut Ground, out: &mut Vec<Bead>, times: &mut Vec<Laid>) {
        let first = &self.beads[pieces[0].bead as usize];
        // What leaves the nozzle is about as thick as a line is wide, until it is drawn.
        let d = 0.9 * first.width[0].min(first.width[1]).max(0.2);
        let area = std::f32::consts::FRAC_PI_4 * d * d;
        let laid = &self.laid[pieces[0].bead as usize];
        let mut strand = Strand {
            nodes: vec![Node::new(point(first, pieces[0].f[0]), held[0])],
            melt: self.melt(laid, first, d),
            time: 0.0,
            awake: 0,
            seed: rng::hash(self.seed, TAG, u64::from(self.l), u64::from(pieces[0].bead)),
            ceiling: first.a[2],
        };
        let mut rest = pieces;
        while let Some(p) = rest.first() {
            let b = &self.beads[p.bead as usize];
            let long = apart(b.a, b.b);
            let n = rest.iter().take_while(|q| q.bead == p.bead && (q.f[1] - p.f[0]) * long <= LINK + 1e-3).count().max(1);
            let p = Piece { f: [p.f[0], rest[n - 1].f[1]], ..*p };
            rest = &rest[n..];
            let (from, to) = (point(b, p.f[0]), point(b, p.f[1]));
            let way = apart(from, to);
            let (w, h) = (mix(b.width[0], b.width[1], p.f[1]), mix(b.height[0], b.height[1], p.f[1]));
            let speed = self.laid[p.bead as usize].speed;
            strand.feed([from, to], (w - 0.2146 * h).max(0.1 * w) * h * way, area, way / if speed > 5.0 { speed } else { 50.0 }, ground);
        }
        strand.finish(held[1], ground);
        let like = Bead { joint: [0.0; 2], flags: STRING, ..*first };
        strand.beads(&like, |b| {
            out.push(b);
            times.push(*laid);
        });
    }
}

/// How hot plastic gets stiff in the air.
#[derive(Clone, Copy)]
struct Melt {
    nozzle: f32,
    base: f32,
    /// Cooling time, s.
    tau: f32,
    set: f32,
    /// Fall of the viscosity with the temperature (WLF), fitted to [`THIN`] and [`THICK`].
    slope: f32,
    /// Age at which it is frozen, s.
    frozen: f32,
}

impl Melt {
    fn new(material: &MaterialProps, nozzle: f32, base: f32, tau: f32) -> Self {
        let range = (material.nozzle_c - material.set_temp_c).max(1.0);
        let slope = (THICK - THIN) * (WLF + range) / range;
        // Where the viscosity reaches `FREEZES`, and how long the way there takes.
        let above = (THICK - FREEZES) * WLF / (slope - (THICK - FREEZES));
        let frozen = tau * ((nozzle - base) / (material.set_temp_c + above - base)).max(1.0).ln();
        Melt { nozzle, base, tau, set: material.set_temp_c, slope, frozen }
    }

    /// How long a bend takes to become the new shape at this age, s.
    fn forgets(&self, age: f32) -> f32 {
        let above = (self.base + (self.nozzle - self.base) * (-age / self.tau).exp() - self.set).max(0.0);
        3.0 * 10f32.powf(THICK - self.slope * above / (WLF + above)) / SPRING
    }
}

/// A point of a strand, and the piece of strand that leads to it.
#[derive(Clone, Copy)]
struct Node {
    p: [f32; 3],
    v: [f32; 3],
    /// Cannot move: held, or come to rest.
    still: bool,
    /// Hangs on the point before.
    tied: bool,
    /// Length and volume of the piece before it, mm and mm³.
    rest: f32,
    volume: f32,
    born: f32,
    /// How long it has been lying, s.
    lies: f32,
    /// The bend at the point before that it has taken on: p₀ − 2·p₁ + p₂, mm.
    bend: [f32; 3],
}

impl Node {
    fn new(p: [f32; 3], still: bool) -> Self {
        Node { p, v: [0.0; 3], still, tied: false, rest: 0.0, volume: 0.0, born: 0.0, lies: 0.0, bend: [0.0; 3] }
    }

    /// Thickness of the piece when it is `long`.
    fn thick(&self, long: f32) -> f32 {
        (self.volume / (std::f32::consts::FRAC_PI_4 * long.max(1e-3))).sqrt().clamp(TEARS, 0.8)
    }
}

/// A strand on its way down: points on a string, the last one in the nozzle.
struct Strand {
    nodes: Vec<Node>,
    melt: Melt,
    time: f32,
    /// Everything before this is at rest.
    awake: usize,
    seed: u64,
    /// The nozzle: nothing gets above it.
    ceiling: f32,
}

impl Strand {
    /// The nozzle goes from one point to the next in `time` and feeds `volume` on the way.
    fn feed(&mut self, [from, to]: [[f32; 3]; 2], volume: f32, area: f32, time: f32, ground: &mut Ground) {
        self.nodes.push(Node { tied: true, born: self.time, ..Node::new(from, false) });
        let head = self.nodes.len() - 1;
        let n = (time / DT).ceil().clamp(1.0, 200.0);
        for k in 1..=n as usize {
            let f = k as f32 / n;
            let node = &mut self.nodes[head];
            node.p = [0, 1, 2].map(|i| mix(from[i], to[i], f));
            (node.volume, node.rest) = (volume * f, volume * f / area);
            self.step(time / n, true, ground);
        }
        // It leaves the nozzle without tension: a corner of the way is no bend.
        if head > 1 {
            self.nodes[head].bend = bend(&self.nodes, head);
        }
    }

    /// The nozzle is gone: the end sticks where it is, or falls too. Then everything comes to rest.
    fn finish(&mut self, held: bool, ground: &mut Ground) {
        if let Some(n) = self.nodes.last_mut() {
            n.still = held;
        }
        for _ in 0..((self.melt.frozen + SETTLE) / DT) as usize {
            if self.awake >= self.nodes.len() {
                break;
            }
            self.step(DT, false, ground);
        }
    }

    fn step(&mut self, dt: f32, fed: bool, ground: &mut Ground) {
        self.time += dt;
        while self.awake < self.nodes.len() && self.nodes[self.awake].still {
            self.awake += 1;
        }
        // One resting point in front, for the others to hang on.
        let from = self.awake.saturating_sub(1);
        let (time, melt, seed, ceiling) = (self.time, self.melt, self.seed, self.ceiling);
        let nodes = &mut self.nodes[from..];
        let head = nodes.len() - 1;
        let free = |i: usize, n: &Node| !n.still && !(fed && i == head);
        let before: Vec<[f32; 3]> = nodes.iter().map(|n| n.p).collect();
        for (i, n) in nodes.iter_mut().enumerate().filter(|(i, n)| free(*i, n)) {
            let gust = |k: u64| SHAKE * (2.0 * rng::noise1(seed, k, f64::from(time) * 12.0 + (from + i) as f64 * 0.15) - 1.0);
            let push = [gust(1), gust(2), -GRAVITY];
            for (k, push) in push.into_iter().enumerate() {
                n.v[k] = (n.v[k] + push * dt) * (1.0 - DRAG * dt);
                n.p[k] += n.v[k] * dt;
            }
        }
        for _ in 0..ROUNDS {
            for i in 1..nodes.len() {
                if nodes[i].tied {
                    let rest = nodes[i].rest;
                    pull(nodes, [i - 1, i], [free(i - 1, &nodes[i - 1]), free(i, &nodes[i])], |d| if d > rest { 1.0 } else { 0.5 }, rest);
                }
                // The plastic resists every bend it has not taken on yet.
                if i > 1 && nodes[i].tied && nodes[i - 1].tied && !(fed && i == head) {
                    let loose = [i - 2, i - 1, i].map(|k| f32::from(u8::from(free(k, &nodes[k]))));
                    let sum = loose[0] + 4.0 * loose[1] + loose[2];
                    if sum > 0.0 {
                        let now = bend(nodes, i);
                        for (k, now) in now.into_iter().enumerate() {
                            let d = (now - nodes[i].bend[k]) / sum;
                            nodes[i - 2].p[k] -= d * loose[0];
                            nodes[i - 1].p[k] += d * loose[1] * 2.0;
                            nodes[i].p[k] -= d * loose[2];
                        }
                    }
                }
            }
        }
        // While it is hot it flows into the shape it hangs in.
        for i in 2..nodes.len() {
            let now = bend(nodes, i);
            let n = &mut nodes[i];
            let share = 1.0 - (-dt / melt.forgets(time - n.born)).exp();
            n.bend = [0, 1, 2].map(|k| mix(n.bend[k], now[k], share));
        }
        for i in 0..nodes.len() {
            if !free(i, &nodes[i]) {
                continue;
            }
            let n = &mut nodes[i];
            let r = n.thick(n.rest) * 0.5;
            let mut floor = ground.top(n.p[0], n.p[1]) + r;
            if floor > before[i][2] + 0.6 {
                // A wall, not a floor: it stops the way sideways.
                (n.p[0], n.p[1]) = (before[i][0], before[i][1]);
                floor = ground.top(n.p[0], n.p[1]) + r;
                if floor > before[i][2] + 0.6 {
                    // Something landed on it already: it is stuck where it is.
                    (n.p, n.still) = (before[i], true);
                    continue;
                }
            }
            n.p[2] = n.p[2].min(ceiling);
            let lies = n.p[2] <= floor;
            if lies {
                n.p[2] = floor.min(ceiling);
                n.p = [mix(before[i][0], n.p[0], 0.5), mix(before[i][1], n.p[1], 0.5), n.p[2]];
            }
            n.v = [0, 1, 2].map(|k| (n.p[k] - before[i][k]) / dt);
            n.lies = if lies { n.lies + dt } else { 0.0 };
            if lies && (n.lies > STICKS || n.v[0].hypot(n.v[1]).hypot(n.v[2]) < RESTS) {
                n.still = true;
                ground.pile(n.p, r);
            }
        }
        // What is still longer than it should be is drawn out, or tears. Only so fast: otherwise every correction above
        // would make the strand longer.
        for i in 1..nodes.len() {
            let long = apart(nodes[i - 1].p, nodes[i].p);
            if !nodes[i].tied || fed && i == head || long <= nodes[i].rest * 1.02 {
                continue;
            }
            let n = &mut nodes[i];
            let age = time - n.born;
            if age < melt.frozen {
                // Drawn out by what hangs on it, as fast as it flows.
                n.rest = if age < FRESH { long } else { long.min(n.rest * (1.0 + 0.02 * dt / melt.forgets(age))) };
            }
            n.tied = n.rest.max(long) < n.volume / (std::f32::consts::FRAC_PI_4 * TEARS * TEARS) && long < n.rest * 1.5;
        }
        // It sets from where it is held: what is cold and hangs on something firm is firm itself.
        let cold = |n: &Node| time - n.born > melt.frozen;
        for i in 1..nodes.len() {
            if free(i, &nodes[i]) && nodes[i].tied && nodes[i - 1].still && cold(&nodes[i]) {
                nodes[i].still = true;
                ground.pile(nodes[i].p, nodes[i].thick(nodes[i].rest) * 0.5);
            }
        }
        for i in (0..head).rev() {
            if free(i, &nodes[i]) && nodes[i + 1].tied && nodes[i + 1].still && cold(&nodes[i]) {
                nodes[i].still = true;
                ground.pile(nodes[i].p, nodes[i].thick(nodes[i].rest) * 0.5);
            }
        }
    }

    /// The strand as beads.
    fn beads(&self, like: &Bead, mut each: impl FnMut(Bead)) {
        let thick = |i: usize| {
            let piece = |i: usize| self.nodes.get(i).filter(|n| n.tied).map(|n| n.thick(n.rest.max(apart(self.nodes[i - 1].p, n.p))));
            let (own, next) = (piece(i), piece(i + 1));
            match (own, next) {
                (Some(a), Some(b)) => (a + b) * 0.5,
                (a, b) => a.or(b).unwrap_or(TEARS),
            }
        };
        for i in (1..self.nodes.len()).filter(|i| self.nodes[*i].tied) {
            let (a, b) = (self.nodes[i - 1].p, self.nodes[i].p);
            // The points next to the piece give it its curve.
            let before = if i > 1 && self.nodes[i - 1].tied { self.nodes[i - 2].p } else { a };
            let after = self.nodes.get(i + 1).filter(|n| n.tied).map_or(b, |n| n.p);
            let at = |f: f32| [0, 1, 2].map(|k| curve([before[k], a[k], b[k], after[k]], f));
            let (from, to) = (thick(i - 1), thick(i));
            let n = (apart(a, b) / SMOOTH).ceil().clamp(1.0, 6.0);
            for k in 0..n as usize {
                let f = [k as f32 / n, (k + 1) as f32 / n];
                rod(like, f.map(at), f.map(|f| mix(from, to, f)), &mut each);
            }
        }
    }
}

/// A smooth curve through four evenly spaced points, between the middle two (Catmull-Rom).
fn curve([a, b, c, d]: [f32; 4], f: f32) -> f32 {
    b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
}

/// A round rod as beads. A bead is sheared, not turned, so only a flat one is a single bead; the others are stacks.
fn rod(like: &Bead, [a, b]: [[f32; 3]; 2], d: [f32; 2], each: &mut impl FnMut(Bead)) {
    let (flat, up) = ((b[0] - a[0]).hypot(b[1] - a[1]), (b[2] - a[2]).abs());
    if up < 0.3 * flat {
        let lean = (1.0 + (up / flat).powi(2)).sqrt();
        each(Bead { a, b, width: d, height: d.map(|d| d * lean), ..*like });
        return;
    }
    let n = (flat / (0.2 * d[0])).ceil().max(1.0);
    for k in 0..n as usize {
        let f = (k as f32 + 0.5) / n;
        let p = [0, 1, 2].map(|j| mix(a[j], b[j], f));
        let w = mix(d[0], d[1], f);
        // The length only gives it a direction.
        each(Bead { a: p, b: [p[0] + 1e-3, p[1], p[2]], width: [w; 2], height: [up / n + w; 2], ..*like });
    }
}

/// The bend at the point before `i`.
fn bend(nodes: &[Node], i: usize) -> [f32; 3] {
    [0, 1, 2].map(|k| nodes[i - 2].p[k] - 2.0 * nodes[i - 1].p[k] + nodes[i].p[k])
}

/// Moves two points towards the distance `rest`, by the share `stiff` gives for how far apart they are.
fn pull(nodes: &mut [Node], [a, b]: [usize; 2], free: [bool; 2], stiff: impl Fn(f32) -> f32, rest: f32) {
    let (p, q) = (nodes[a].p, nodes[b].p);
    let long = apart(p, q);
    let share = stiff(long);
    if share == 0.0 || long < 1e-6 || free == [false; 2] {
        return;
    }
    let by = (long - rest) / long * share * if free == [true; 2] { 0.5 } else { 1.0 };
    for k in 0..3 {
        let d = (q[k] - p[k]) * by;
        nodes[a].p[k] += if free[0] { d } else { 0.0 };
        nodes[b].p[k] -= if free[1] { d } else { 0.0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strand laid in the air comes down as a whole: all of its plastic is there, and it lies on the bed.
    #[test]
    fn a_falling_strand_keeps_its_plastic() {
        let line = Bead {
            a: [0.0, 0.0, 10.0],
            b: [30.0, 0.0, 10.0],
            width: [0.4; 2],
            height: [0.2; 2],
            joint: [0.0; 2],
            layer: 0,
            filament: 0,
            feature: 0,
            flags: 0,
            gloss: 128,
        };
        let mut ground = Ground::new(&[line]);
        let area = std::f32::consts::FRAC_PI_4 * 0.4 * 0.4;
        let first = Node::new(line.a, false);
        let mut strand =
            Strand { nodes: vec![first], melt: Melt::new(&GENERIC, GENERIC.nozzle_c, 25.0, 1.0), time: 0.0, awake: 0, seed: 1, ceiling: 10.0 };
        let fed = 0.085 * 30.0;
        for k in 0..38 {
            let at = |k: usize| point(&line, k as f32 / 38.0);
            strand.feed([at(k), at(k + 1)], fed / 38.0, area, 0.016, &mut ground);
        }
        strand.finish(false, &mut ground);
        let nodes = &strand.nodes;
        let volume = |i: usize| {
            let long = apart(nodes[i - 1].p, nodes[i].p);
            std::f32::consts::FRAC_PI_4 * nodes[i].thick(nodes[i].rest.max(long)).powi(2) * nodes[i].rest.max(long)
        };
        let lies: f32 = (1..nodes.len()).filter(|i| nodes[*i].tied).map(volume).sum();
        assert!((lies - fed).abs() < 0.1 * fed, "{fed} mm³ fed, {lies} mm³ lie there");
        let highest = nodes.iter().map(|n| n.p[2]).fold(0.0, f32::max);
        assert!(highest < 3.0, "a point hangs at {highest} mm");
    }
}
