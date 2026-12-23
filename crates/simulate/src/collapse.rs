//! Print failure: plastic that nothing holds falls. The print is followed in the order it is laid, over a map of how
//! high the plastic really stands. What rests on plastic, sticks to a held line beside it or spans a short gap stays;
//! everything else leaves the nozzle as a hot strand that hangs, stretches, tears and piles up. The next layer then
//! finds air where plastic should be and falls as well: that, and nothing else, makes the spaghetti.
//!
//! A line that ends in the air does not come off the nozzle: the strand rides along, through travels, further lines in the
//! air and layer changes, until the nozzle presses its hot end onto something firm. Before that it only comes off when
//! what hangs on it draws the melt at the tip out to nothing: its own weight, or the place where it already sticks.

use layerlens_beads::{Bead, BeadPrint, FALLEN, SEAM, STRING};
use layerlens_toolpath::{Motion, move_flags};

use crate::config::SimConfig;
use crate::heat::Air;
use crate::lay::Laid;
use crate::materials::{GENERIC, MaterialProps};
use crate::melt::Melt;
use crate::rng;
use crate::surface;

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
/// The longest bridge that holds, mm (estimated for PLA with a fan; hotter or slower to cool, it is shorter).
const BRIDGE: f32 = 50.0;
/// A bridge runs about straight: the way may leave the line between its ends by this share of the span, but always by
/// so many mm: a small loop carries itself (estimated).
const STRAIGHT: [f32; 2] = [0.15, 3.0];
/// What spans a gap counts as this far out for the next layer, mm (estimated).
const SPANS: f32 = 0.3;
/// A loose end this long only droops, mm (estimated, as above).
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
const ROUNDS: usize = 4;
/// Rounds in which its pieces turn, and how hard they keep their length and at most their shape, against their inertia over
/// one time step: enough to carry a long strand, and no more, which would only slow the turning down.
const TURNS: usize = 2;
const LENGTHS: f64 = 20.0;
const BENDS: f64 = 2000.0;
/// Speed a strand loses to the air, 1/s, and how hard the fan shakes it, mm/s² (estimated).
const DRAG: f32 = 6.0;
const SHAKE: f32 = 800.0;
/// Nothing moves faster than this, mm/s: about a fall from 25 mm, or the nozzle.
const FAST: f32 = 700.0;
/// A hot strand is freely drawn out for so long after it left the nozzle, s (estimated).
const FRESH: f32 = 0.04;
/// A hot strand drawn thinner than this tears, mm (estimated).
const TEARS: f32 = 0.14;
/// A strand that lies slower than this, mm/s, or longer than this, s, stays; hot plastic sticks as soon as it has flowed.
const RESTS: f32 = 15.0;
const STICKS: f32 = 0.05;
/// Only plastic that wets what it touches within this time, s, sticks to it; colder it just lies there (estimated).
const WETS: f32 = 0.2;
/// Friction of plastic that lies loose (typical).
const RUBS: f32 = 0.3;
/// So many points behind the nozzle a strand that lies is tangled and no longer pulled along (estimated).
const TANGLED: usize = 120;
/// A strand between its anchor and the nozzle is taut from this share of its length on.
const TAUT: f32 = 0.98;
/// The nozzle's way between two lines is followed for at most so many steps, and a wait for so long, s.
const RIDE: usize = 3000;
const WAIT: f32 = 1.0;
/// So many steps without a move and it is over.
const CALM: usize = 25;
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

/// Thickness of the strand a line becomes in the air: about as thick as it is wide, until it is drawn.
pub(crate) fn strand(b: &Bead) -> f32 {
    0.9 * b.width[0].min(b.width[1]).max(0.2)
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
    let mut falling = Falling::new(&print.beads);
    let last = print.layers.len().saturating_sub(1);
    let mut beads = Vec::with_capacity(print.beads.len());
    let mut times = Vec::with_capacity(print.beads.len());
    let mut layer_starts = vec![0u32];
    for l in 0..print.layers.len() {
        let start = print.layer_starts[l] as usize;
        let (b, t, _) = falling.layer(print.layer(l), &laid[start..], l as u32, motion, materials, air, cfg, l == last);
        beads.extend(b);
        times.extend(t);
        layer_starts.push(beads.len() as u32);
    }
    (BeadPrint { beads, layer_starts, ..print }, times)
}

/// The falling, one layer after the other.
pub(crate) struct Falling {
    ground: Ground,
    carried: Option<Carried>,
}

/// A strand that hangs on the nozzle between two lines.
struct Carried {
    strand: Strand,
    like: Bead,
    /// The move that fed it last, and how far its end is above the nozzle's height there, mm.
    by: u32,
    lift: f32,
}

/// What a layer is laid on, and what comes of it: beads, and which of the given ones each is from.
struct Site<'a> {
    ground: &'a mut Ground,
    carried: &'a mut Option<Carried>,
    out: Vec<Bead>,
    from: Vec<u32>,
}

impl Site<'_> {
    fn strand(&mut self, strand: &Strand, like: &Bead, from: u32) {
        strand.beads(like, |mut b| {
            surface::on_plate(&mut b);
            self.out.push(b);
            self.from.push(from);
        });
    }
}

impl Falling {
    /// Over the ground that `beads` cover.
    pub fn new(beads: &[Bead]) -> Self {
        Falling { ground: Ground::new(beads), carried: None }
    }

    /// Whether a strand hangs on the nozzle.
    pub fn carries(&self) -> bool {
        self.carried.is_some()
    }

    /// Lets everything in the next beads of layer `l` fall that nothing holds. Gives the beads, how each was laid, and
    /// which of the given ones it comes from. What still hangs on the nozzle comes with a later layer; after the `last` one
    /// it is let go.
    #[allow(clippy::too_many_arguments)]
    pub fn layer(
        &mut self,
        beads: &[Bead],
        laid: &[Laid],
        l: u32,
        motion: &Motion,
        materials: &[MaterialProps],
        air: &Air,
        cfg: &SimConfig,
        last: bool,
    ) -> (Vec<Bead>, Vec<Laid>, Vec<u32>) {
        let line = Line { beads, laid, l, weak: 1.0 / cfg.effects.collapse, motion, materials, air, seed: cfg.seed };
        let (out, from) = (Vec::with_capacity(beads.len()), Vec::with_capacity(beads.len()));
        let mut site = Site { ground: &mut self.ground, carried: &mut self.carried, out, from };
        line.lay(&mut site);
        if last {
            line.let_go(&mut site, false, beads.len().saturating_sub(1) as u32);
        } else {
            line.shed(&mut site);
        }
        let Site { out, from, .. } = site;
        let times = from.iter().map(|i| laid[*i as usize]).collect();
        (out, times, from)
    }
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
    fn lay(&self, site: &mut Site) {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut end = [f32::INFINITY; 3];
        for (i, b) in self.beads.iter().enumerate() {
            let on = apart(end, b.a) < 0.05;
            end = b.b;
            if !on {
                self.settle(&mut pieces, site);
            }
            let n = (apart(b.a, b.b) / STEP).ceil().max(1.0) as usize;
            for k in 0..n {
                let f = [k as f32 / n as f32, (k + 1) as f32 / n as f32];
                let [from, mid, to] = [f[0], (f[0] + f[1]) * 0.5, f[1]].map(|f| self.holds(b, f, site.ground));
                let tip = if from.max(to).is_finite() { from.max(to) } else { mid + TIP };
                let reach = if mid.max(tip) <= SIDEWAYS * self.weak { mid.max(tip) } else { f32::INFINITY };
                let hangs = reach.is_infinite();
                pieces.push(Piece { bead: i as u32, f, laid: false, reach });
                // What is held is there for the lines that follow, also when they belong to the same path.
                if !hangs {
                    self.settle(&mut pieces, site);
                }
            }
        }
        self.settle(&mut pieces, site);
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
    fn settle(&self, pieces: &mut Vec<Piece>, site: &mut Site) {
        let Some(last) = pieces.last() else { return };
        let held_after = last.reach.is_finite() && !last.laid;
        let held_before = pieces[0].laid;
        let hanging = usize::from(held_before)..pieces.len() - usize::from(held_after);
        let near = pieces.iter().map(|p| p.reach).filter(|r| r.is_finite()).fold(0.0, f32::max);
        if !hanging.is_empty() && self.falls(&pieces[hanging.clone()], [held_before, held_after], near) {
            self.drop_strand(&pieces[hanging], [held_before, held_after], site);
        } else {
            // The nozzle presses the end of what it brought along onto the start of this line.
            let first = &pieces[0];
            let start = point(&self.beads[first.bead as usize], first.f[0]);
            let on = self.carry(site, start, self.laid[first.bead as usize].by);
            self.let_go(site, on, first.bead);
            for p in &pieces[hanging] {
                self.put(p, if held_before && held_after { SPANS } else { SIDEWAYS * self.weak }, site);
            }
        }
        if held_after && let Some(p) = pieces.pop() {
            self.put(&p, p.reach, site);
            pieces.clear();
            pieces.push(Piece { laid: true, ..p });
        } else {
            pieces.clear();
        }
    }

    /// Puts a piece where it was meant to be, joined to the one before where both come from one bead.
    fn put(&self, p: &Piece, reach: f32, site: &mut Site) {
        let b = &self.beads[p.bead as usize];
        let top = (b.a[2] + b.b[2]) * 0.5 + b.height[0] * 0.5;
        let n = (apart(b.a, b.b) * (p.f[1] - p.f[0]) / 0.2).ceil().max(1.0) as usize;
        for k in 0..n {
            let f = mix(p.f[0], p.f[1], (k as f32 + 0.5) / n as f32);
            for q in across(b, f, &[-0.4, 0.0, 0.4]) {
                site.ground.lay(q[0], q[1], self.l, top, reach);
            }
        }
        let whole = part(b, p.f);
        match site.out.last_mut() {
            Some(o) if p.f[0] > 0.0 && o.flags & STRING == 0 && o.b == whole.a => {
                (o.b, o.width[1], o.height[1], o.joint[1]) = (whole.b, whole.width[1], whole.height[1], whole.joint[1]);
            }
            _ => {
                site.out.push(whole);
                site.from.push(p.bead);
            }
        }
    }

    /// Whether a hanging stretch comes down: too long for a loose end, and no straight, short bridge. `near`: how far
    /// the plastic it hangs on sticks out itself.
    fn falls(&self, pieces: &[Piece], held: [bool; 2], near: f32) -> bool {
        let at = |p: &Piece, k: usize| point(&self.beads[p.bead as usize], p.f[k]);
        let way: f32 = pieces.iter().map(|p| apart(at(p, 0), at(p, 1))).sum();
        if held == [false; 2] {
            return true;
        }
        // What stays soft for longer holds over shorter ways.
        let first = pieces[0].bead as usize;
        let weak = self.weak / self.melt(&self.laid[first], &self.beads[first], strand(&self.beads[first])).sinks().max(0.1);
        if held != [true; 2] {
            return way > LOOSE * weak * (1.0 - 0.5 * near / (SIDEWAYS * self.weak));
        }
        if way <= LOOSE * weak {
            return false;
        }
        let (a, b) = (at(&pieces[0], 0), at(&pieces[pieces.len() - 1], 1));
        let span = apart(a, b);
        // To the stretch between the ends, not to the endless line: the way may go out and come back.
        let off = |q: [f32; 3]| {
            let f = (0..2).map(|k| (q[k] - a[k]) * (b[k] - a[k])).sum::<f32>() / (span * span).max(1e-6);
            apart(q, [0, 1, 2].map(|k| mix(a[k], b[k], f.clamp(0.0, 1.0))))
        };
        span > BRIDGE * weak || pieces.iter().any(|p| off(at(p, 1)) > STRAIGHT[1].max(STRAIGHT[0] * span))
    }

    /// How a strand of this material cools in the air.
    fn melt(&self, laid: &Laid, b: &Bead, d: f32) -> Melt {
        let state = self.motion.moves.get(laid.by as usize).and_then(|m| self.motion.states.get(m.state as usize));
        let material = self.materials.get(b.filament as usize).unwrap_or(&GENERIC);
        Melt::strand(material, self.air.nozzle(state, material), self.air.base(b.a[2]), d, state.map_or(1.0, |s| s.fan))
    }

    /// Takes the strand on the nozzle along to `to`, where move `by` begins or goes on. Gives whether it still hangs there.
    fn carry(&self, site: &mut Site, to: [f32; 3], by: u32) -> bool {
        let Some(c) = site.carried.as_mut() else { return false };
        let moves = &self.motion.moves;
        let tool = |m: u32| moves.get(m as usize).and_then(|m| self.motion.states.get(m.state as usize)).map(|s| s.tool);
        if by < c.by || tool(by) != tool(c.by) {
            return false;
        }
        let (mut steps, mut speed) = (RIDE, 100.0);
        for m in &moves[(c.by as usize + 1).min(moves.len())..(by as usize).min(moves.len())] {
            let head = c.strand.head();
            let next = [m.to[0], m.to[1], m.to[2] + c.lift];
            let way = apart(head, next);
            if m.flags & move_flags::JUMP != 0 || m.e > 0.0 && way > 0.01 {
                return false; // homed, or printed elsewhere in the meantime
            }
            let time = if m.flags & move_flags::WAIT != 0 {
                m.feed.min(WAIT)
            } else {
                speed = m.feed.max(5.0);
                way / speed
            };
            if !c.strand.ride(next, time, &mut steps, site.ground) {
                return false;
            }
        }
        let way = apart(c.strand.head(), to);
        c.strand.ride(to, way / speed, &mut steps, site.ground)
    }

    /// The strand comes off the nozzle: `held` where it is, or it falls.
    fn let_go(&self, site: &mut Site, held: bool, from: u32) {
        let Some(mut c) = site.carried.take() else { return };
        c.strand.finish(held, site.ground);
        site.strand(&c.strand, &Bead { layer: self.beads.first().map_or(c.like.layer, |b| b.layer), ..c.like }, from);
    }

    /// The layer ends while a strand hangs on the nozzle: what of it lies stays with this layer.
    fn shed(&self, site: &mut Site) {
        let Some(mut c) = site.carried.take() else { return };
        if let Some(lies) = c.strand.shed(site.ground) {
            let like = Bead { layer: self.beads.first().map_or(c.like.layer, |b| b.layer), ..c.like };
            site.strand(&lies, &like, self.beads.len().saturating_sub(1) as u32);
        }
        *site.carried = Some(c);
    }

    fn drop_strand(&self, pieces: &[Piece], held: [bool; 2], site: &mut Site) {
        let first = &self.beads[pieces[0].bead as usize];
        let start = point(first, pieces[0].f[0]);
        let d = strand(first);
        let area = std::f32::consts::FRAC_PI_4 * d * d;
        let laid = &self.laid[pieces[0].bead as usize];
        if held[0] || !self.carry(site, start, laid.by) {
            self.let_go(site, false, pieces[0].bead);
        }
        let mut c = site.carried.take().unwrap_or_else(|| Carried {
            strand: Strand {
                nodes: root(start, held[0].then(|| [0, 1, 2].map(|k| (first.b[k] - first.a[k]) / apart(first.a, first.b).max(1e-6)))),
                melt: self.melt(laid, first, d),
                time: 0.0,
                awake: 0,
                seed: rng::hash(self.seed, TAG, u64::from(self.l), u64::from(pieces[0].bead)),
                ceiling: first.a[2],
            },
            like: Bead { joint: [0.0; 2], flags: STRING | FALLEN, ..*first },
            by: laid.by,
            lift: 0.0,
        });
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
            c.strand.feed([from, to], (w - 0.2146 * h).max(0.1 * w) * h * way, area, way / if speed > 5.0 { speed } else { 50.0 }, site.ground);
        }
        c.by = self.laid[pieces[pieces.len() - 1].bead as usize].by;
        c.lift = self.motion.moves.get(c.by as usize).map_or(0.0, |m| c.strand.head()[2] - m.to[2]);
        *site.carried = Some(c);
        if held[1] {
            self.let_go(site, true, pieces[0].bead);
        }
    }
}

/// A point of a strand, and the piece of strand that leads to it.
#[derive(Clone, Copy)]
struct Node {
    p: [f32; 3],
    v: [f32; 3],
    /// Does not move: held, or come to rest.
    still: bool,
    /// Lies for good: it is part of the ground now. What lies without it can be pulled along again.
    fixed: bool,
    /// Melted onto what it touches, so that it carries what hangs on it.
    stuck: bool,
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
        Node { p, v: [0.0; 3], still, fixed: still, stuck: still, tied: false, rest: 0.0, volume: 0.0, born: 0.0, lies: 0.0, bend: [0.0; 3] }
    }

    /// Thickness of the piece when it is `long`.
    fn thick(&self, long: f32) -> f32 {
        (self.volume / (std::f32::consts::FRAC_PI_4 * long.max(1e-3))).sqrt().clamp(TEARS, 0.8)
    }
}

/// Where a strand begins: free, or as the end of a line that lies firmly and comes from `along`, which gives it its direction.
fn root(start: [f32; 3], along: Option<[f32; 3]>) -> Vec<Node> {
    let Some(d) = along else { return vec![Node::new(start, false)] };
    // The point in the line has no plastic of its own: the line is there already.
    let before = Node::new([0, 1, 2].map(|k| start[k] - d[k] * LINK), true);
    vec![before, Node { tied: true, rest: LINK, ..Node::new(start, true) }]
}

/// What the last point of a strand does.
#[derive(Clone, Copy, PartialEq)]
enum Head {
    /// The nozzle feeds it, takes it along, or is gone.
    Fed,
    Rides,
    Free,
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
        self.ceiling = self.ceiling.max(from[2]).max(to[2]);
        self.nodes.push(Node { tied: true, born: self.time, ..Node::new(from, false) });
        let head = self.nodes.len() - 1;
        let n = (time / DT).ceil().clamp(1.0, 200.0);
        for k in 1..=n as usize {
            let f = k as f32 / n;
            let node = &mut self.nodes[head];
            node.p = [0, 1, 2].map(|i| mix(from[i], to[i], f));
            (node.volume, node.rest) = (volume * f, volume * f / area);
            self.step(time / n, Head::Fed, ground);
        }
        // It leaves the nozzle without tension: a corner of the way is no bend.
        if head > 1 {
            self.nodes[head].bend = bend(&self.nodes, head);
        }
    }

    /// Where its end is.
    fn head(&self) -> [f32; 3] {
        self.nodes.last().map_or([0.0; 3], |n| n.p)
    }

    /// The nozzle goes to a point in `time` without feeding; `steps` are left for the way. Gives whether the strand still
    /// hangs on it.
    fn ride(&mut self, to: [f32; 3], time: f32, steps: &mut usize, ground: &mut Ground) -> bool {
        let from = self.head();
        self.ceiling = self.ceiling.max(to[2]);
        let n = ((time / DT).ceil() as usize).min(*steps);
        *steps -= n;
        let head = self.nodes.len() - 1;
        for k in 1..=n {
            let f = k as f32 / n as f32;
            self.nodes[head].p = [0, 1, 2].map(|i| mix(from[i], to[i], f));
            self.step(DT.min(time / n as f32), Head::Rides, ground);
            // The nozzle keeps the end hot.
            self.nodes[head].born = self.time;
            if !self.draws(DT.min(time / n as f32)) {
                return false;
            }
        }
        if n == 0 {
            self.nodes[head].p = to;
        }
        true
    }

    /// The melt at the tip is the weakest place: what hangs on it draws it out. Gives whether it holds.
    fn draws(&mut self, dt: f32) -> bool {
        let head = self.nodes.len() - 1;
        let (mut load, mut long) = (0.0, 0.0);
        let mut anchor = None;
        for i in (1..=head).rev().take_while(|i| self.nodes[*i].tied) {
            let n = &self.nodes[i];
            load += n.volume * if n.still || n.lies > 0.0 { RUBS } else { 1.0 };
            long += n.rest;
            if self.nodes[i - 1].fixed {
                anchor = Some(self.nodes[i - 1].p);
                break;
            }
        }
        let (tip, before) = (self.nodes[head].p, self.nodes[head - 1].p);
        let n = &mut self.nodes[head];
        // An anchor carries the weight, but gives nothing.
        let more = match anchor {
            Some(a) => (apart(a, tip) - TAUT * long).max(0.0),
            None => n.rest * (self.melt.creeps(load / (n.volume / n.rest.max(1e-3)).max(1e-3)) * dt).min(1.0),
        };
        // Caught on an edge.
        let caught = apart(before, tip);
        n.rest = (n.rest + more).max(if caught > n.rest + LINK { caught } else { 0.0 });
        n.rest < n.volume / (std::f32::consts::FRAC_PI_4 * TEARS * TEARS)
    }

    /// Takes off what lies; the rest hangs on its last point.
    fn shed(&mut self, ground: &mut Ground) -> Option<Strand> {
        let last = self.awake.min(self.nodes.len() - 1).checked_sub(1).filter(|k| *k > 0)?;
        self.fix(last + 1, ground);
        let lies = Strand { nodes: self.nodes[..=last].to_vec(), ..*self };
        self.nodes.drain(..last);
        self.awake -= last;
        self.nodes[0].tied = false;
        // A clock that starts again stays exact.
        self.nodes.iter_mut().for_each(|n| n.born -= self.time);
        self.time = 0.0;
        Some(lies)
    }

    /// What lies before point `to` lies for good.
    fn fix(&mut self, to: usize, ground: &mut Ground) {
        for n in self.nodes[..to].iter_mut().rev().filter(|n| n.still && !n.fixed) {
            n.fixed = true;
            ground.pile(n.p, n.thick(n.rest) * 0.5);
        }
    }

    /// The nozzle is gone: the end sticks where it is, or falls too. Then everything comes to rest.
    fn finish(&mut self, held: bool, ground: &mut Ground) {
        self.fix(self.nodes.len(), ground);
        if let Some(n) = self.nodes.last_mut() {
            (n.still, n.fixed, n.stuck) = (held, held, held);
        }
        let mut quiet = 0;
        for _ in 0..((self.melt.frozen + SETTLE) / DT) as usize {
            if self.awake >= self.nodes.len() {
                break;
            }
            self.step(DT, Head::Free, ground);
            // Cold and calm for a while: it stays like this.
            let calm = |n: &Node| n.still || self.time - n.born > self.melt.frozen && n.v[0].hypot(n.v[1]).hypot(n.v[2]) < RESTS;
            quiet = if self.nodes[self.awake.min(self.nodes.len())..].iter().all(calm) { quiet + 1 } else { 0 };
            if quiet > CALM {
                break;
            }
        }
    }

    /// What only lies there is pulled along when the strand gets taut. Then finds the first point that moves.
    fn wake(&mut self) {
        for i in (self.awake.max(1)..self.nodes.len()).rev() {
            let [a, b] = [self.nodes[i - 1], self.nodes[i]];
            if b.tied && a.still != b.still && apart(a.p, b.p) > 1.02 * b.rest {
                let k = if a.still { i - 1 } else { i };
                if !self.nodes[k].fixed {
                    (self.nodes[k].still, self.nodes[k].lies) = (false, 0.0);
                    self.awake = self.awake.min(k);
                }
            }
        }
        while self.awake < self.nodes.len() && self.nodes[self.awake].still {
            self.awake += 1;
        }
    }

    /// What lies far behind the nozzle is tangled and stays.
    fn tangle(&mut self, ground: &mut Ground) {
        let tangled = self.nodes.len().saturating_sub(TANGLED);
        // Cold curls that stand up from what lies before them are held by the tangle.
        while self.awake > 0 && self.awake < tangled {
            let n = &mut self.nodes[self.awake];
            let slow = n.v[0].hypot(n.v[1]).hypot(n.v[2]) < RESTS;
            if !n.still && (!slow || self.time - n.born <= self.melt.frozen) {
                break;
            }
            n.still = true;
            self.awake += 1;
        }
        let tangled = tangled.min(self.awake);
        if tangled > 0 && !self.nodes[tangled - 1].fixed {
            self.fix(tangled, ground);
        }
    }

    /// The pieces from `from` on give way to what pulls on them.
    fn stretch(&mut self, from: usize, fed: bool, dt: f32) {
        let (time, melt) = (self.time, self.melt);
        let nodes = &mut self.nodes[from..];
        let head = nodes.len() - 1;
        // What is still longer than it should be is drawn out, or tears. Only so fast: otherwise every correction above
        // would make the strand longer. And only between two places that hold it: its own weight is far too little.
        let ahead = if fed { head } else { nodes.iter().rposition(|n| n.fixed).unwrap_or(0) };
        let mut behind = false;
        for i in 1..nodes.len() {
            behind = nodes[i - 1].fixed || behind && nodes[i - 1].tied;
            let long = apart(nodes[i - 1].p, nodes[i].p);
            if !nodes[i].tied || !behind || i > ahead || fed && i == head || long <= nodes[i].rest * 1.02 {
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
    }

    fn step(&mut self, dt: f32, end: Head, ground: &mut Ground) {
        self.time += dt;
        let fed = end != Head::Free;
        self.wake();
        self.tangle(ground);
        // Two resting points in front: the others hang on them and take their direction from them.
        let from = self.awake.saturating_sub(2);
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
        let last = if fed { head } else { head + 1 };
        stiffen(nodes, last, &free, |n| melt.springs(time - n.born), melt.density(), dt);
        for round in 0..ROUNDS {
            for k in 1..nodes.len() {
                // From the nozzle back and from the anchor on in turn: each way, a pull gets through in one go.
                let i = if round % 2 == 0 { nodes.len() - k } else { k };
                if nodes[i].tied {
                    let rest = nodes[i].rest;
                    pull(nodes, [i - 1, i], [free(i - 1, &nodes[i - 1]), free(i, &nodes[i])], |d| if d > rest { 1.0 } else { 0.5 }, rest);
                }
            }
        }
        // While it is hot it flows into the shape it hangs in. That shape turns with the strand.
        for i in 2..nodes.len() {
            let now = bend(nodes, i);
            let turned = turn(nodes[i].bend, [before[i - 2], before[i - 1]], [nodes[i - 2].p, nodes[i - 1].p]);
            let n = &mut nodes[i];
            let age = time - n.born;
            let share = if age < 2.0 * melt.frozen { 1.0 - (-dt / melt.forgets(age)).exp() } else { 0.0 };
            n.bend = [0, 1, 2].map(|k| mix(turned[k], now[k], share));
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
            // What the solver corrects is no speed.
            let fast = n.v[0].hypot(n.v[1]).hypot(n.v[2]) / FAST;
            n.v = n.v.map(|v| v / fast.max(1.0));
            n.lies = if lies { n.lies + dt } else { 0.0 };
            if lies && (n.lies > STICKS.min(melt.forgets(time - n.born)) || n.v[0].hypot(n.v[1]).hypot(n.v[2]) < RESTS) {
                n.still = true;
                n.stuck = melt.forgets(time - n.born) < WETS;
                if n.stuck || !fed {
                    n.fixed = true;
                    ground.pile(n.p, r);
                }
            }
        }
        self.stretch(from, fed, dt);
        let nodes = &mut self.nodes[from..];
        // It sets from where it is held: what is cold and hangs on something firm is firm itself.
        let cold = |n: &Node| time - n.born > melt.frozen;
        let sets = |n: &mut Node, ground: &mut Ground| {
            (n.still, n.fixed, n.stuck) = (true, true, true);
            ground.pile(n.p, n.thick(n.rest) * 0.5);
        };
        for i in 1..nodes.len() {
            if free(i, &nodes[i]) && nodes[i].tied && nodes[i - 1].stuck && cold(&nodes[i]) {
                sets(&mut nodes[i], ground);
            }
        }
        for i in (0..head).rev() {
            if free(i, &nodes[i]) && nodes[i + 1].tied && nodes[i + 1].stuck && cold(&nodes[i]) {
                sets(&mut nodes[i], ground);
            }
        }
    }

    /// The strand as beads.
    fn beads(&self, like: &Bead, mut each: impl FnMut(Bead)) {
        let thick = |i: usize| {
            let piece =
                |i: usize| self.nodes.get(i).filter(|n| n.tied && n.volume > 0.0).map(|n| n.thick(n.rest.max(apart(self.nodes[i - 1].p, n.p))));
            let (own, next) = (piece(i), piece(i + 1));
            match (own, next) {
                (Some(a), Some(b)) => (a + b) * 0.5,
                (a, b) => a.or(b).unwrap_or(TEARS),
            }
        };
        for i in (1..self.nodes.len()).filter(|i| self.nodes[*i].tied && self.nodes[*i].volume > 0.0) {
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

/// Lets the plastic resist every bend it has not taken on yet, as a beam, and every change of its length: `springs` is its
/// modulus, Pa, `density` in g/cm³. Only the points before `last` bend; the nozzle holds the end like a hinge. Both are
/// solved together and implicitly, so that a stiff strand carries its weight all the way to where it is held. Each piece
/// pulls towards its own length in the direction it has (projective dynamics): that keeps the matrix the same for all
/// three axes and all rounds, and never adds energy.
fn stiffen(nodes: &mut [Node], last: usize, free: &impl Fn(usize, &Node) -> bool, springs: impl Fn(&Node) -> f32, density: f32, dt: f32) {
    let n = nodes.len();
    // The symmetric matrix as its diagonal and the two below it, N/mm, and what does not change of the right side, N.
    let mut rows = vec![[0.0f64; 3]; n];
    let mut fixed = vec![[0.0f64; 3]; n];
    let next = |i: usize| nodes.get(i + 1).filter(|n| n.tied).map_or(0.0, |n| n.volume);
    // kg per s², to N/mm.
    let inert = |v: f32| f64::from(v * density).max(1e-3) * 1e-9 / f64::from(dt * dt);
    for i in 0..n {
        let holds = if free(i, &nodes[i]) { inert(0.5 * (nodes[i].volume + next(i))) } else { 1e6 };
        rows[i][0] = holds;
        fixed[i] = nodes[i].p.map(|p| f64::from(p) * holds);
    }
    let mut long = vec![0.0f64; n];
    for i in (1..n).filter(|i| nodes[*i].tied) {
        long[i] = LENGTHS * inert(nodes[i].volume.max(0.05));
        rows[i][0] += long[i];
        rows[i - 1][0] += long[i];
        rows[i][1] -= long[i];
    }
    for i in (2..last.min(n)).filter(|i| nodes[*i].tied && nodes[i - 1].tied) {
        let piece = f64::from(0.5 * (nodes[i].rest + if nodes[i - 1].volume > 0.0 { nodes[i - 1].rest } else { nodes[i].rest })).max(0.1);
        // E·I/l³ of a round rod.
        let thick = f64::from(nodes[i].thick(nodes[i].rest));
        let stiff = f64::from(springs(&nodes[i])) * 1e-6 * std::f64::consts::PI / 64.0 * thick.powi(4) / piece.powi(3);
        let stiff = stiff.min(BENDS * inert(nodes[i].volume));
        const SHAPE: [f64; 3] = [1.0, -2.0, 1.0];
        for (a, x) in SHAPE.into_iter().enumerate() {
            let at = i - 2 + a;
            for (k, right) in fixed[at].iter_mut().enumerate() {
                *right += stiff * x * f64::from(nodes[i].bend[k]);
            }
            for (b, y) in SHAPE.into_iter().enumerate().take(a + 1) {
                rows[at][a - b] += stiff * x * y;
            }
        }
    }
    // LDLᵀ.
    for i in 0..n {
        for j in [2, 1].into_iter().filter(|j| *j <= i) {
            if j == 1 && i > 1 {
                rows[i][1] -= rows[i][2] * rows[i - 1][1] * rows[i - 2][0];
            }
            rows[i][j] /= rows[i - j][0];
        }
        for j in (1..=2).filter(|j| *j <= i) {
            rows[i][0] -= rows[i][j] * rows[i][j] * rows[i - j][0];
        }
    }
    let mut right = fixed.clone();
    for _ in 0..TURNS {
        right.copy_from_slice(&fixed);
        for i in (1..n).filter(|i| nodes[*i].tied) {
            let way = apart(nodes[i - 1].p, nodes[i].p).max(1e-4);
            let pull = [0, 1, 2].map(|k| long[i] * f64::from((nodes[i].p[k] - nodes[i - 1].p[k]) / way * nodes[i].rest));
            (0..3).for_each(|k| right[i][k] += pull[k]);
            (0..3).for_each(|k| right[i - 1][k] -= pull[k]);
        }
        for i in 0..n {
            for j in (1..=2).filter(|j| *j <= i) {
                let before = right[i - j];
                (0..3).for_each(|k| right[i][k] -= rows[i][j] * before[k]);
            }
        }
        for i in (0..n).rev() {
            right[i] = right[i].map(|r| r / rows[i][0]);
            for j in (1..=2).filter(|j| i + j < n) {
                let after = right[i + j];
                (0..3).for_each(|k| right[i][k] -= rows[i + j][j] * after[k]);
            }
            if free(i, &nodes[i]) {
                nodes[i].p = right[i].map(|p| p as f32);
            }
        }
    }
}

/// Turns `v` the way a piece of strand turned, from between the points `a` to between the points `b`.
fn turn(v: [f32; 3], a: [[f32; 3]; 2], b: [[f32; 3]; 2]) -> [f32; 3] {
    let way = |[p, q]: [[f32; 3]; 2]| {
        let long = apart(p, q).max(1e-6);
        [0, 1, 2].map(|k| (q[k] - p[k]) / long)
    };
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b) = (way(a), way(b));
    let (axis, cos) = (cross(a, b), dot(a, b));
    if cos < -0.9 {
        return v;
    }
    let (side, along) = (cross(axis, v), dot(axis, v) / (1.0 + cos));
    [0, 1, 2].map(|k| v[k] * cos + side[k] + axis[k] * along)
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

    /// 10 mm of strand fed along x at 50 mm/s, `up` mm above the plate, from an anchor or from nothing.
    fn fed(anchored: bool, up: f32) -> (Strand, Ground) {
        let line = Bead {
            a: [0.0, 0.0, up],
            b: [150.0, 0.0, up],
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
        let mut strand = Strand {
            nodes: root(line.a, anchored.then_some([1.0, 0.0, 0.0])),
            melt: Melt::strand(&GENERIC, GENERIC.nozzle_c, 25.0, 0.4, 1.0),
            time: 0.0,
            awake: 0,
            seed: 1,
            ceiling: up,
        };
        for k in 0..12 {
            let at = |k: usize| [k as f32 * 10.0 / 12.0, 0.0, up];
            strand.feed([at(k), at(k + 1)], 0.085 * 10.0 / 12.0, area, 10.0 / 12.0 / 50.0, &mut ground);
        }
        (strand, ground)
    }

    #[test]
    fn a_strand_rides_on_the_nozzle_until_it_is_put_down() {
        let (mut strand, mut ground) = fed(false, 20.0);
        assert!(strand.ride([110.0, 0.0, 20.4], 1.0, &mut 3000, &mut ground), "it fell off on the way");
        assert!(strand.nodes.iter().skip(1).all(|n| n.tied), "it tore");
        for n in &strand.nodes {
            assert!(apart(n.p, [110.0, 0.0, 20.4]) < 12.0 && n.p[2] > 8.0, "a point stayed behind at {:?}", n.p);
        }
        strand.finish(true, &mut ground);
        assert!(strand.nodes.iter().all(|n| n.p[2] > 8.0), "it fell although its end is held");
    }

    #[test]
    fn a_strand_that_sticks_tears_off_the_nozzle() {
        let (mut strand, mut ground) = fed(true, 20.0);
        assert!(!strand.ride([110.0, 0.0, 20.0], 1.0, &mut 3000, &mut ground), "it holds over 100 mm");
        assert_eq!(strand.nodes[1].p, [0.0, 0.0, 20.0]);
        let end = strand.head();
        assert!(end[0] > 9.0 && end[0] < 25.0, "it tore at {end:?}");
        let cold = &strand.nodes[1..strand.nodes.len() - 2];
        assert!(cold.iter().all(|n| n.tied), "it tore where it is cold");
    }

    #[test]
    fn only_hot_plastic_sticks_to_what_it_touches() {
        // Close above the plate it lands hot and stays; from high up it lands cold and the nozzle takes it along.
        let (mut low, mut ground) = fed(false, 0.6);
        low.ride([110.0, 0.0, 0.6], 1.0, &mut 3000, &mut ground);
        assert!(low.nodes[1].p[0] < 3.0, "it did not stick: {:?}", low.nodes[1].p);
        let (mut high, mut ground) = fed(false, 9.0);
        assert!(high.ride([10.0, 0.0, 9.0], 1.0, &mut 3000, &mut ground));
        high.nodes.iter_mut().for_each(|n| n.p[2] = (n.p[2] - 7.0).max(0.2));
        assert!(high.ride([10.0, 0.0, 2.0], 0.5, &mut 3000, &mut ground));
        assert!(high.nodes.iter().any(|n| n.p[2] < 0.3), "it does not lie on the plate");
        assert!(high.ride([110.0, 0.0, 2.0], 1.0, &mut 3000, &mut ground), "cold plastic stuck to the plate");
        assert!(high.nodes.iter().all(|n| n.p[0] > 90.0), "it was not pulled along");
    }

    #[test]
    fn a_heavy_strand_comes_off_sooner() {
        let melt = Melt::strand(&GENERIC, GENERIC.nozzle_c, 25.0, 0.4, 1.0);
        assert!(melt.creeps(10.0) < 0.1 && melt.creeps(300.0) > 0.5, "{} {}", melt.creeps(10.0), melt.creeps(300.0));
    }
}
