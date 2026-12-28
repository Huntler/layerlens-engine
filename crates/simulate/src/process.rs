//! The print as a process: one pass over the moves in the order the machine makes them. What a move leaves behind is
//! what the later ones find.
//!
//! - **Nozzle.** The melt between the feeder and the tip is under pressure ([`nozzle`](crate::nozzle)). The feeder pushes
//!   filament in, the tip lets it out the faster the higher the pressure is (`Q ∝ P^(1/n)`, the melt thins as it is sheared),
//!   and a narrow gap below the tip holds it back. Pressure advance, retractions and waiting all act on this one store.
//! - **Deposit.** What comes out fills the room that is really there: down to the plastic below, sideways to the lines
//!   beside it. Too much of it is squeezed to the free side, up, and back into the nozzle; too little leaves a gap.
//! - **Heat.** Every spot remembers when it was last covered, and heat runs through the whole part ([`thermal`](crate::thermal)).
//! - **Gravity.** At the end of each layer, what hangs sags or falls, and the next layer is laid on the result.
//!
//! With [`Method::Fluid`] the melt is a fluid: its flow in the hot end and below the nozzle is solved ([`fluid`]), and what is said above
//! about the deposit comes out of that. [`Method::Process`] is the older model of lines: each piece of line has one cross-section,
//! and rules share out what does not fit.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use layerlens_beads::{Bead, BeadPrint, FALLEN, FIRST, Note, NoteKind, SEAM, STRING, join, nominal};
use layerlens_toolpath::{Cancel, Feature, Motion, Progress, Segment, Toolpaths, move_flags};

use crate::config::{Method, SimConfig};
use crate::flow::{FILAMENT, Flow};
use crate::heat::{Air, cooling_s};
use crate::lay::{Funnel, Laid, SCAR, SCAR_END, SCAR_MM, SCAR_START};
use crate::layer_lines::{self, Step};
use crate::lean::Stands;
use crate::materials::{GENERIC, MaterialProps};
use crate::melt::Melt;
use crate::nozzle::{Channel, Channels, FACE, Hotend, SLOW, Stay};
use crate::plan::Planned;
use crate::ringing::Ringing;
use crate::run::Laying;
use crate::strand::apart;
use crate::thermal::{Around, Seam, Thermal};
use crate::trouble::{self, Curl, Trouble};
use crate::watch::Watch;
use crate::{Error, collapse, rng, strings, surface};

mod fluid;
mod land;
mod stretch;
mod trail;

/// The print is followed in steps of this length, mm.
const STEP: f32 = 0.25;
/// Looks per period of the ringing.
const PER_PERIOD: f32 = 16.0;
/// Shorter segments have no bead, as in [`nominal`].
const MIN_LEN: f32 = 1e-5;
/// Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;

/// What the ooze of a travel may take from the start of the next line, as a share of what a flow stores (estimated).
const DROOLS: f32 = 0.08;
/// How much more plastic than in [`crate::lay`] a scar stronger than true takes (set so that seams of 3 stand out 0.1 to 0.2 mm).
const SCARRED: f32 = 2.5;
/// Of what does not fit, this share goes to the free side, up, and back into the nozzle (estimated).
const SQUEEZED: [f32; 3] = [0.5, 0.25, 0.25];
/// The melt at the tip evens out over this many line widths (estimated).
const POOL: f32 = 0.8;

/// Cell of the map of what lies where, mm.
const CELL: f32 = 0.2;
/// Cell of the map of when a spot was covered, mm.
const WARM: f32 = 1.0;
/// Power the hot end gives to the part below it by radiating and through the thin air between, W (estimated from a
/// square centimetre of block at 215 °C).
const GLOWS: f32 = 0.13;
/// How far in from its edge a line still shrinks against what it is fused to, mm (estimated).
const REACH: f32 = 10.0;
/// Speed at which a surface has its neutral gloss, mm/s (estimated).
const NEUTRAL_SPEED: f32 = 120.0;

/// Errors a cut may leave: sideways, in width, in height, mm.
const TOLERANCE: [f32; 3] = [0.005, 0.012, 0.004];
/// Tag of the plate's shape in the random hashes.
const BENT: u64 = 0xBED5;
/// Most a line grows past its end, in line widths, and how far back it takes the plastic for that from (estimated).
const BULGES: f32 = 0.6;
const DRAWS: f32 = 1.5;
/// Plastic laid less than this long ago is the line itself, which has just turned, s: a loop that meets its start took longer.
const JUST: f32 = 0.1;
/// How far to the side hot plastic still draws a line, mm: about the wall loops of a usual print (estimated).
const DRAWN: f32 = 2.0;
/// A line is too stiff to kink: a pull from the side builds up and fades over this length, mm (estimated).
const STIFF: f32 = 3.0;
/// The wall is looked at anew after this way, mm.
const FEELS: f32 = 1.0;
/// How far a wall may be pushed aside before the nozzle slides over it, mm (estimated: a quarter of a line).
const AWAY: f32 = 0.1;
/// Plastic that stands this much of a layer's height above the tip is hit by it.
const HITS: f32 = 0.5;
/// A line touches what is less than this below it, mm (typical height of the bumps on a line).
const TOUCHES: f32 = 0.03;
/// Share of its width by which a line touches that came down through the air instead of being pressed on (estimated).
const LANDS: f32 = 0.3;
/// Plastics whose set temperatures are closer than this are taken as the same kind, K: others hardly mix, and do not weld.
const ALIKE_K: f32 = 8.0;
/// Layers that miss this much of the strength of solid plastic are weak (estimated).
const WEAK: f32 = 0.7;
/// Lines between two looks at the clock.
const CLOCK: usize = 32;
/// What the stages before the process found out.
pub(crate) struct Job<'a> {
    pub paths: &'a Toolpaths,
    pub motion: &'a Motion,
    pub plan: &'a [Planned],
    pub cfg: &'a SimConfig,
    pub flow: Flow<'a>,
    pub ringing: Option<Ringing<'a>>,
    pub materials: &'a [MaterialProps],
    pub air: Air,
    /// What most of the print is made of.
    pub main: MaterialProps,
    pub hotend: Hotend,
    /// Pull at which the plate lets go, MPa.
    pub grips: f32,
    /// The printer has a door that is shut.
    pub closed: bool,
}

impl Job<'_> {
    /// What the falling has to know in a layer.
    fn site<'b>(&'b self, layer: usize, air: &'b Air, top: f32, melt: [f32; 2]) -> collapse::Context<'b> {
        collapse::Context { l: layer as u32, motion: self.motion, materials: self.materials, air, cfg: self.cfg, top, melt: Some(melt) }
    }
}

/// The seams between the part and its supports, all together.
#[derive(Default)]
struct Prop {
    /// Where the one lies over the other, mm², and what of it holds as well as solid plastic.
    area: f64,
    holds: f64,
    layers: Option<[u32; 2]>,
    /// The firmest place.
    most: Option<(f32, [f32; 3])>,
}

impl Prop {
    fn add(&mut self, layer: u32, at: [f32; 3], area: f32, holds: f32) {
        self.area += f64::from(area);
        self.holds += f64::from(area * holds);
        let [low, high] = self.layers.unwrap_or([layer; 2]);
        self.layers = Some([low.min(layer), high.max(layer)]);
        if self.most.is_none_or(|m| holds > m.0) {
            self.most = Some((holds, at));
        }
    }

    fn note(&self) -> Option<Note> {
        let (layers, (_, at)) = (self.layers?, self.most?);
        (self.area > 0.0).then(|| Note { kind: NoteKind::Support, at, layers, value: (self.holds / self.area) as f32 })
    }
}

/// The melt between the feeder and the tip.
#[derive(Clone, Copy, Debug)]
struct Tip {
    /// Plastic stored under pressure, mm³; below zero after a retraction.
    stored: f32,
    /// The flow of a typical line, mm³/s, and what is stored at it.
    usual: f32,
    full: f32,
    /// How the pressure grows with the flow, as a power: the melt thins.
    thins: f32,
    /// What it stores per pressure, mm³/Pa.
    gives: f32,
    stay: Stay,
}

impl Tip {
    fn new(usual: f32, volume: f32) -> Self {
        // Until the first line says what the channel is like.
        Tip { stored: 0.0, usual, full: 0.02 * usual, thins: 0.5, gives: 1e-7, stay: Stay::at(usual, volume) }
    }

    /// Pressure of a flow, Pa.
    fn pressure(&self, flow: f32) -> f32 {
        self.full / self.gives * (flow.max(0.0) / self.usual).powf(self.thins)
    }

    /// Lets `dt` seconds pass while the feeder pushes `fed` mm³ in. `narrow`: the resistance of the way out against the
    /// usual one. Gives what came out, mm³. Exact without feeding, so any `dt` is stable.
    fn run(&mut self, fed: f32, dt: f32, narrow: f32) -> f32 {
        if dt <= 0.0 {
            self.stored += fed;
            return 0.0;
        }
        let took = dt;
        let n = (dt / (0.2 * self.full / self.usual)).ceil().clamp(1.0, 64.0);
        let (fed, dt) = (fed / n, dt / n);
        let more = 1.0 / self.thins - 1.0;
        let rate = more * self.usual / (self.full * narrow).powf(1.0 / self.thins);
        let mut out = 0.0;
        for _ in 0..n as usize {
            self.stored += 0.5 * fed;
            if self.stored > 1e-9 {
                let left = (self.stored.powf(-more) + rate * dt).powf(-1.0 / more);
                out += self.stored - left;
                self.stored = left;
            }
            self.stored += 0.5 * fed;
        }
        self.stored = self.stored.min(6.0 * self.full);
        self.stay.pass(out, took);
        out
    }
}

/// No bead.
const NONE: u32 = u32::MAX;
/// Flag of fallen plastic that the nozzle has taken along: it is no longer there. The bead carries it itself, as beads get other
/// numbers when a layer is done. Only used here; no such bead is in the finished print.
const TAKEN: u8 = 0x80;

/// Which bead lies on top at every spot, and which one below it.
struct Map {
    low: [f32; 2],
    size: [usize; 2],
    cells: Vec<[u32; 2]>,
}

impl Map {
    fn around(beads: &[Bead]) -> Self {
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in beads.iter().flat_map(|b| [b.a, b.b]) {
            for k in 0..2 {
                low[k] = low[k].min(p[k] - 3.0);
                high[k] = high[k].max(p[k] + 3.0);
            }
        }
        let size = [0, 1].map(|k| ((high[k] - low[k]).max(0.0) / CELL) as usize + 1);
        Map { low, size, cells: vec![[NONE; 2]; size[0] * size[1]] }
    }

    fn index(&self, x: f32, y: f32) -> usize {
        let at = |v: f32, k: usize| (((v - self.low[k]) / CELL).max(0.0) as usize).min(self.size[k] - 1);
        at(y, 1) * self.size[0] + at(x, 0)
    }

    /// Calls `each` with every cell under a bead.
    fn under(&mut self, b: &Bead, mut each: impl FnMut(&mut [u32; 2])) {
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]).max(1e-6);
        let side = [-d[1] / len, d[0] / len];
        let (n, w) = ((len / 0.15).ceil().max(1.0), b.width[0].max(b.width[1]));
        let m = (w / 0.15).ceil().max(1.0);
        let mut last = usize::MAX;
        for j in 0..=m as usize {
            let o = (j as f32 / m - 0.5) * w;
            for i in 0..=n as usize {
                let f = i as f32 / n;
                let c = self.index(b.a[0] + d[0] * f + side[0] * o, b.a[1] + d[1] * f + side[1] * o);
                if c != last {
                    each(&mut self.cells[c]);
                    last = c;
                }
            }
        }
    }

    /// Puts bead `id` of `beads` on top of what is there; a line of the same height takes the place of the other.
    fn put(&mut self, id: u32, beads: &[Bead]) {
        let b = beads[id as usize];
        if b.flags & TAKEN != 0 {
            return;
        }
        let new = level(&b);
        self.under(&b, |c| {
            if c[0] == id {
                return;
            }
            match beads.get(c[0] as usize) {
                Some(old) if new > level(old) + 0.3 * b.height[0] => *c = [id, c[0]],
                Some(old) if new < level(old) - 0.3 * b.height[0] => {}
                _ => c[0] = id,
            }
        });
    }

    /// Calls `each` with every line of the layer that runs along a line at `p`, as long as each touches the one before, from it
    /// towards `side`: the bead, where it was met, and its width.
    fn touching(&self, beads: &[Bead], p: [f32; 2], dir: [f32; 2], side: [f32; 2], [top, w, h]: [f32; 3], mut each: impl FnMut(u32, [f32; 2], f32)) {
        // The edge of what touches so far, and the last line seen.
        let (mut edge, mut seen) = (0.5 * w, NONE);
        let mut o = 0.6 * w;
        while o < DRAWN {
            let q = [p[0] + side[0] * o, p[1] + side[1] * o];
            let id = self.cells[self.index(q[0], q[1])][0];
            o += 0.5 * CELL;
            if id == seen {
                continue;
            }
            seen = id;
            let Some(b) = beads.get(id as usize).filter(|b| b.flags & STRING == 0 && (level(b) - top).abs() < 0.5 * h) else { continue };
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let len = d[0].hypot(d[1]).max(1e-4);
            let away = (d[0] * (p[1] - b.a[1]) - d[1] * (p[0] - b.a[0])).abs() / len;
            let wide = 0.5 * (b.width[0] + b.width[1]);
            // Only lines along this one, and the next one out each time.
            if (d[0] * dir[0] + d[1] * dir[1]).abs() < 0.8 * len || away < edge {
                continue;
            }
            if away - 0.5 * wide > edge + 0.5 * h {
                break;
            }
            each(id, q, wide);
            edge = away + 0.5 * wide;
        }
    }

    /// Takes one bead away that lies at `b`.
    fn lose(&mut self, id: u32, b: &Bead) {
        self.under(b, |c| {
            if c[1] == id {
                c[1] = NONE;
            }
            if c[0] == id {
                *c = [c[1], NONE];
            }
        });
    }

    /// Takes all beads from `first` on away again from where `b` lies.
    fn take(&mut self, first: u32, b: &Bead) {
        self.under(b, |c| {
            if c[1] >= first {
                c[1] = NONE;
            }
            if c[0] >= first {
                *c = [c[1], NONE];
            }
        });
    }
}

/// Top of a bead in its middle, mm.
fn level(b: &Bead) -> f32 {
    0.5 * (b.a[2] + b.b[2]) + 0.25 * (b.height[0] + b.height[1])
}

fn mix(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

/// When the layer in progress covered a spot, and when the one before did.
#[derive(Clone, Copy)]
struct Spot {
    layer: u32,
    now: f32,
    before: f32,
}

/// When every spot was last covered.
struct Covered {
    low: [f32; 2],
    size: [usize; 2],
    spots: Vec<Spot>,
}

impl Covered {
    fn over(map: &Map) -> Self {
        let size = map.size.map(|n| (n as f32 * CELL / WARM) as usize + 1);
        let none = Spot { layer: NONE, now: f32::NEG_INFINITY, before: f32::NEG_INFINITY };
        Covered { low: map.low, size, spots: vec![none; size[0] * size[1]] }
    }

    /// Covers a spot at `time`. Gives how long ago the layer below did, s.
    fn cover(&mut self, p: [f32; 2], layer: u32, time: f32) -> f32 {
        let at = |k: usize| (((p[k] - self.low[k]) / WARM).max(0.0) as usize).min(self.size[k] - 1);
        let i = at(1) * self.size[0] + at(0);
        let s = &mut self.spots[i];
        if s.layer != layer {
            (s.layer, s.before) = (layer, s.now);
        }
        s.now = time;
        (time - s.before).max(0.0)
    }
}

/// How warm a line is laid, and on what.
struct Hot {
    /// The melt as it comes out, and what it cools to, °C.
    melt_c: f32,
    base_c: f32,
    /// Where it sets, °C.
    set_c: f32,
    /// How fast it cools, s.
    tau: f32,
    /// Heat the hot end adds from above, mm³·K per second.
    glows: f32,
    /// Volume it loses while it draws on the lines beside it, as a share.
    shrinks: f32,
}

/// A look at a line while it is laid: how far along the segment, where its middle is, and its cross-section.
#[derive(Clone, Copy, Debug)]
struct Look {
    f: f32,
    off: [f32; 2],
    /// Where the lines beside it draw it once the layer is done, mm.
    pull: [f32; 2],
    /// Top of the line, mm.
    top: f32,
    width: f32,
    height: f32,
}

impl Look {
    /// mm².
    fn area(&self) -> f32 {
        (self.width - ROUND * self.height) * self.height
    }
}

/// The cross-section at the tip, which changes only as fast as the pool of melt there: sideways shift, width, the gap to
/// the plastic below, the rise above the nozzle, and how far it curls up afterwards.
type Pool = [f32; 5];

/// What the nozzle finds around it.
struct Room {
    /// Height down to the plastic below, and the share of the line's width that has any.
    gap: f32,
    held: f32,
    /// How far what is below reaches up into the room for the line, mm.
    over: f32,
    /// How far plastic stands above the nozzle's tip, mm, and the cross-section that holds it if it is a free filament, mm².
    stands: [f32; 2],
    /// Fallen plastic that stands in the way of the hot tip, or [`NONE`].
    loose: u32,
    /// Distance to the edge of the next line on the left and on the right.
    sides: [f32; 2],
}

/// How the wall below a line gives way.
#[derive(Clone, Copy, Debug, Default)]
struct Yields {
    /// Along x and y, mm/N.
    gives: [f32; 2],
    /// Share of what is in the nozzle's way that ducks below it and comes up again, 0 to 1.
    ducks: f32,
}

impl Yields {
    /// `push`: force of the nozzle per mm of what stands in its way, N/mm. The two act as springs in a row.
    fn new(gives: [f32; 2], push: f32) -> Self {
        let soft = push * gives[0].max(gives[1]);
        Yields { gives, ducks: soft / (1.0 + soft) }
    }

    /// How far the wall goes aside under a force along `dir`, mm.
    fn aside(&self, force: f32, dir: [f32; 2]) -> [f32; 2] {
        [0, 1].map(|k| (self.gives[k] * force * dir[k]).clamp(-AWAY, AWAY))
    }
}

/// What of a surplus of `over` mm below the nozzle is still there afterwards, mm: it ducks and comes up again, until it stands so
/// high, at `tears` mm, that the nozzle tears it off.
fn left_standing(over: f32, ducks: f32, tears: f32) -> f32 {
    if over > tears { 0.0 } else { over * ducks }
}

/// Moves the ends of a line out by the plastic that ran past them: `spare` mm³ at the start and at the end, 0 where the line goes on.
fn bulge(looks: &mut [Look], dir: [f32; 2], w: f32, spare: [f32; 2]) {
    let last = looks.len() - 1;
    for (k, volume, sign) in [(0, spare[0], -1.0), (last, spare[1], 1.0)] {
        let l = &mut looks[k];
        let far = sign * (volume / (l.width * l.height).max(1e-4)).min(BULGES * w);
        l.off = [l.off[0] + dir[0] * far, l.off[1] + dir[1] * far];
    }
}

/// Shares a surplus in mm² between the free ends of a line, `far` from each as a share of the reach. Adds to the volumes in
/// `spare` and gives what is gone.
fn runs_past(spare: &mut [f32; 2], free: [f32; 2], far: [f32; 2], surplus: f32, ds: f32) -> f32 {
    let mut past = 0.0;
    for ((volume, free), far) in spare.iter_mut().zip(free).zip(far) {
        let part = free * (1.0 - far).max(0.0) * (surplus - past);
        *volume += part * ds;
        past += part;
    }
    past
}

/// How high the plate is against where the nozzle expects it: it is not quite flat, and the first layer is squeezed a little on purpose.
#[derive(Clone, Copy)]
struct Plate {
    /// Three waves over the plate, in directions of their own: that, how long, where it begins, and how high.
    waves: [[f32; 5]; 3],
    strength: f32,
    uneven: f32,
    offset: f32,
}

impl Plate {
    /// It is nowhere higher than this, mm.
    const HIGHEST: f32 = 2.0;

    fn new(cfg: &SimConfig) -> Self {
        let wave = |k: u64, long: f32, high: f32| {
            let turn = std::f32::consts::TAU * rng::unit(rng::hash(cfg.seed, BENT, k, 0));
            [turn.cos(), turn.sin(), long, rng::unit(rng::hash(cfg.seed, BENT, k, 1)), high]
        };
        Plate {
            waves: [wave(0, 260.0, 1.0), wave(1, 150.0, 0.6), wave(2, 80.0, 0.4)],
            strength: cfg.effects.layer_lines,
            uneven: cfg.printer.bed_unevenness_mm,
            offset: cfg.printer.first_layer_offset_mm,
        }
    }

    /// At a point, mm.
    fn at(&self, p: [f32; 2]) -> f32 {
        let [a, b, c] =
            self.waves.map(|[cos, sin, long, from, high]| high * (((p[0] * cos + p[1] * sin) / long + from) * std::f32::consts::TAU).sin());
        self.strength * (self.uneven * ((a + b + c) / 1.3) - self.offset)
    }
}

/// The state of the machine and the print between two moves.
struct State<'a> {
    job: &'a Job<'a>,
    steps: Vec<Step>,
    tip: Tip,
    /// Flow the feeder was last told to give, mm³/s.
    map: Map,
    covered: Covered,
    warm: Thermal,
    channels: Channels,
    seams: HashMap<(u8, [i32; 4]), Seam>,
    /// The air as it is now.
    air: Air,
    /// What pressure advance pushes ahead per flow, s, the curve it follows with its share, what it has pushed so far, and what
    /// stays under pressure when a line ends as it should, mm³.
    advance: f32,
    curve: Option<(Channel, f32)>,
    pushed: f32,
    rest: f32,
    /// The nozzle was primed since the last line.
    fresh: bool,
    /// Thickness of a strand that comes out into the air, mm.
    thick: f32,
    /// How warm the melt comes out, °C.
    melt_c: f32,
    /// Top of every layer, mm.
    tops: Vec<f32>,
    /// Per layer: how well it is welded to the one below and how warm that was, both times the length, and the length.
    welds: Vec<[f64; 3]>,
    trouble: Trouble,
    /// The way each axis last went, −1 or 1.
    turned: [f32; 2],
    /// How much stronger than true the scar of the current loop is drawn, and how long the loop is so far, mm.
    scar: [f32; 2],
    /// Time spent on each stage: lines, heat, falling, the end of a layer.
    spent: [Duration; 4],
    /// All beads so far. Those from `first` on belong to the layer in progress.
    beads: Vec<Bead>,
    first: usize,
    /// The path in progress begins at this bead: it has not cooled yet.
    path: usize,
    /// For each of the beads in progress: how it was laid, how soft the plastic below was, how far it would sink, and the
    /// strain it sets with.
    laid: Vec<Laid>,
    soft: Vec<f32>,
    sinks: Vec<f32>,
    strain: Vec<f32>,
    /// Where both ends of it are drawn by the lines beside it, mm.
    pulls: Vec<[[f32; 2]; 2]>,
    /// Something in this layer lies on air.
    hangs: bool,
    /// The end of the last line and its cross-section.
    end: Option<([f32; 2], Look, Pool)>,
    fall: Option<collapse::Falling>,
    /// How part and supports hold on to each other.
    prop: Prop,
    /// Ranges of finished beads, per layer.
    done: Vec<Vec<std::ops::Range<usize>>>,
    /// What runs out of the nozzle on the way after each line, mm of filament, and the last line's move.
    oozed: Vec<f32>,
    /// How long it has been idle, s.
    idle: f32,
    /// How far the lines beside it draw this one to the left: what it tends to, and is, mm.
    pull: Option<(f32, f32)>,
    last: usize,
    /// The melt below the nozzle, if it is followed as a fluid.
    flowing: Option<fluid::Flowing<'a>>,
    plate: Plate,
    /// The cooling of a strand, for the last state and filament seen.
    strand: Option<((u32, u8), f32)>,
}

/// A part of the print that is laid in one go: consecutive segments of one layer.
struct Pass {
    layer: usize,
    /// `(move, segment, bead of the plain print)`.
    lines: Vec<[u32; 3]>,
    /// No later pass adds to this layer.
    last: bool,
}

/// The lines as planned, and when each is laid.
struct Plan<'a> {
    map: Map,
    beads: &'a [Bead],
    /// At both ends of every bead, s.
    times: Vec<[f32; 2]>,
}

impl<'a> Plan<'a> {
    fn new(job: &Job, plain: &'a BeadPrint, passes: &[Pass]) -> Self {
        let mut times = vec![[f32::NEG_INFINITY; 2]; plain.beads.len()];
        for &[m, _, bead] in passes.iter().flat_map(|p| &p.lines) {
            let (m, b) = (m as usize, &plain.beads[bead as usize]);
            let p = &job.plan[m];
            let from = if m > 0 { job.motion.moves[m - 1].to } else { job.motion.start };
            times[bead as usize] =
                [b.a, b.b].map(|q| (p.t0 + f64::from(p.time_at((q[0] - from[0]) * p.dir[0] + (q[1] - from[1]) * p.dir[1]))) as f32);
        }
        Plan { map: Map::around(&plain.beads), beads: &plain.beads, times }
    }

    /// Enters a line, narrower than it is: planned lines overlap, and one between two others would be covered.
    fn put(&mut self, id: u32) {
        let b = self.beads[id as usize];
        self.map.under(&Bead { width: b.width.map(|w| 0.4 * w), ..b }, |c| *c = [id, NONE]);
    }

    /// When the nozzle passes the point of a bead nearest to `q`.
    fn time(&self, id: u32, q: [f32; 2]) -> f32 {
        let (b, t) = (&self.beads[id as usize], self.times[id as usize]);
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let f = ((q[0] - b.a[0]) * d[0] + (q[1] - b.a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9);
        mix(t[0], t[1], f.clamp(0.0, 1.0))
    }
}

/// The lines as planned, and the passes in which they are laid.
pub(crate) struct Order {
    plain: BeadPrint,
    passes: Vec<Pass>,
}

impl Order {
    pub fn of(paths: &Toolpaths, motion: &Motion) -> Self {
        let plain = nominal(paths);
        let passes = passes(paths, motion, &plain);
        Order { plain, passes }
    }
}

/// The passes in the order the machine makes them.
fn passes(paths: &Toolpaths, motion: &Motion, plain: &BeadPrint) -> Vec<Pass> {
    let mut all: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(plain.beads.len());
    for (l, layer) in paths.layers.iter().enumerate() {
        let Some(moves) = motion.segment_moves.get(l) else { continue };
        let mut bead = plain.layer_starts[l];
        for (i, (s, m)) in layer.segments.iter().zip(moves).enumerate() {
            if s.length() >= MIN_LEN {
                all.push((*m, l as u32, i as u32, bead));
                bead += 1;
            }
        }
    }
    all.sort_by_key(|a| a.0);
    let mut out: Vec<Pass> = Vec::new();
    for (m, l, i, bead) in all {
        match out.last_mut() {
            Some(p) if p.layer == l as usize => p.lines.push([m, i, bead]),
            _ => out.push(Pass { layer: l as usize, lines: vec![[m, i, bead]], last: false }),
        }
    }
    let mut seen = vec![false; paths.layers.len()];
    for p in out.iter_mut().rev() {
        p.last = !std::mem::replace(&mut seen[p.layer], true);
    }
    out
}

/// The lines of the path that begins with the first of these.
fn path_of<'a>(lines: &'a [[u32; 3]], segments: &'a [Segment], plain: &'a BeadPrint) -> impl Iterator<Item = &'a Segment> {
    let goes_on = |two: &[[u32; 3]]| {
        let [a, b] = [two[0], two[1]].map(|l| &segments[l[1] as usize]);
        plain.beads[two[1][2] as usize].flags & SEAM == 0 && (a.b[0] - b.a[0]).hypot(a.b[1] - b.a[1]) < 1e-3
    };
    let count = 1 + lines.windows(2).take_while(|two| goes_on(two)).count();
    lines[..count.min(lines.len())].iter().map(|l| &segments[l[1] as usize])
}

/// How much of a line's end is free for plastic to run out: all of it where nothing follows or the line turns
/// back, half of it at a right angle.
fn ends(line: &Segment, next: Option<&Segment>) -> f32 {
    let way = |s: &Segment| [s.b[0] - s.a[0], s.b[1] - s.a[1]];
    let Some(next) = next.filter(|n| (n.a[0] - line.b[0]).hypot(n.a[1] - line.b[1]) < 1e-3) else { return 1.0 };
    let (a, b) = (way(line), way(next));
    let long = a[0].hypot(a[1]) * b[0].hypot(b[1]);
    if long < 1e-9 { 0.0 } else { (0.5 - 0.5 * (a[0] * b[0] + a[1] * b[1]) / long).clamp(0.0, 1.0) }
}

/// Runs the whole print. `show` gets every layer as it grows.
pub(crate) fn run(
    job: &Job,
    order: Order,
    progress: &dyn Progress,
    cancel: &Cancel,
    show: &mut dyn FnMut(Laying),
) -> Result<(BeadPrint, Vec<f32>), Error> {
    let begin = Instant::now();
    let Order { plain, passes } = order;
    let whole = job.plan.last().map_or(0.0, |p| p.t0 + f64::from(p.time));
    let mut watch = Watch::new(cancel, progress, show, plain.layers.len(), whole);
    watch.all = passes.iter().map(|p| p.lines.len() as f64).sum();
    let (mut state, mut plan) = rayon::join(|| State::new(job, &plain), || Plan::new(job, &plain, &passes));
    watch.lie = state.flowing.is_some().then_some(0.0);
    let pulls = job.cfg.pulls();
    let mut next = 0usize;
    for (n, pass) in passes.iter().enumerate() {
        watch.layer = pass.layer;
        watch.tell(n == 0);
        if pulls {
            pass.lines.iter().for_each(|l| plan.put(l[2]));
        }
        for (k, &[m, i, bead]) in pass.lines.iter().enumerate() {
            let m = m as usize;
            // What the machine does between two lines: travels, retractions, waiting, purging.
            for between in next..m {
                state.pass_by(between);
            }
            next = next.max(m + 1);
            let segments = &job.paths.layers[pass.layer].segments;
            let ends = ends(&segments[i as usize], pass.lines.get(k + 1).map(|n| &segments[n[1] as usize]));
            if state.flowing.is_some() {
                let clear = |f: &fluid::Flowing| f.clear(path_of(&pass.lines[k..], segments, &plain));
                state.flow_line(m, &segments[i as usize], &plain.beads[bead as usize], (pass.layer, ends), (&plan, &clear), &mut watch);
            } else {
                state.line(m, &segments[i as usize], &plain.beads[bead as usize], (pass.layer, ends), &plan, &mut watch);
            }
            watch.done += 1.0;
            (watch.nozzle, watch.time_s) = (job.motion.moves[m].to, job.plan[m].t0);
            if k % CLOCK == 0 {
                if watch.stopped() {
                    return Err(Error::Cancelled);
                }
                if watch.due() {
                    watch.look(&state.beads[state.first..state.path], &state.beads[state.path..], false);
                }
            }
        }
        let from = state.first;
        let start = Instant::now();
        state.close(pass, &plain, n + 1 == passes.len(), &mut watch);
        state.spent[3] += start.elapsed();
        if watch.stopped() {
            return Err(Error::Cancelled);
        }
        watch.look(&state.beads[from..], &[], true);
    }
    let [_, heat, fall, close] = state.spent;
    log::debug!("heat {heat:.1?}, falling {fall:.1?}, ends of layers {close:.1?}, all {:.1?}", begin.elapsed());
    let bonds = state.bonds();
    if log::log_enabled!(log::Level::Debug) {
        let mut sorted = bonds.clone();
        sorted.sort_by(f32::total_cmp);
        let at = |q: usize| sorted[(sorted.len() - 1) * q / 100];
        let warm = state.welds.iter().filter(|w| w[2] > 0.0).map(|w| w[1] / w[2]).collect::<Vec<_>>();
        log::debug!(
            "welds {:.2} / {:.2} / {:.2} (1 % / median / 99 %), on {:.0} °C",
            at(1),
            at(50),
            at(99),
            warm.iter().sum::<f64>() / warm.len().max(1) as f64
        );
    }
    Ok((state.finish(plain), bonds))
}

impl<'a> State<'a> {
    fn new(job: &'a Job<'a>, plain: &BeadPrint) -> Self {
        // The usual flow: the mean over all plastic.
        let (mut sum, mut all) = (0.0f64, 0.0f64);
        for (m, p) in job.motion.moves.iter().zip(job.plan) {
            if m.e > 0.0 && p.len > 0.0 {
                sum += f64::from(m.e) * f64::from(p.vc * m.e / p.len * FILAMENT);
                all += f64::from(m.e);
            }
        }
        let usual = if all > 0.0 { (sum / all).max(0.5) as f32 } else { 5.0 };
        let map = Map::around(&plain.beads);
        let (falls, sags) = (job.cfg.effects.collapse > 0.0, job.cfg.effects.sagging > 0.0);
        let (stands, fall) = rayon::join(
            || falls.then(|| Stands::new(plain, job.main.stiffness_gpa * 1e3)).flatten(),
            || (falls || sags).then(|| collapse::Falling::new(&plain.beads)),
        );
        let tall = plain.layers.iter().map(|l| l[0]).fold(0.0, f32::max);
        let around = Around { bed_c: job.air.bed_c, air_c: job.air.air_c, closed: job.closed };
        State {
            steps: layer_lines::steps(&plain.layers, job.cfg, job.cfg.effects.layer_lines),
            tip: Tip::new(usual, job.hotend.volume),
            covered: Covered::over(&map),
            warm: Thermal::new(
                map.low,
                [map.low[0] + map.size[0] as f32 * CELL, map.low[1] + map.size[1] as f32 * CELL, tall],
                job.cfg.walls.heat_cell_mm,
                &job.main,
                around,
            ),
            channels: Channels::default(),
            seams: HashMap::new(),
            air: job.air,
            advance: 0.0,
            curve: None,
            pushed: 0.0,
            rest: 0.0,
            fresh: true,
            thick: job.hotend.bore,
            welds: vec![[0.0; 3]; plain.layers.len()],
            trouble: Trouble::new(stands, job.grips / job.cfg.effects.collapse.max(1e-3)),
            turned: [0.0; 2],
            scar: [0.0; 2],
            spent: [Duration::ZERO; 4],
            map,
            beads: Vec::with_capacity(plain.beads.len() * 3 / 2),
            first: 0,
            path: 0,
            laid: Vec::new(),
            soft: Vec::new(),
            sinks: Vec::new(),
            strain: Vec::new(),
            pulls: Vec::new(),
            hangs: false,
            end: None,
            melt_c: job.main.nozzle_c,
            tops: plain.layers.iter().map(|l| l[0]).collect(),
            fall,
            prop: Prop::default(),
            done: vec![Vec::new(); plain.layers.len()],
            oozed: vec![0.0; job.plan.len()],
            idle: 0.0,
            pull: None,
            last: 0,
            flowing: (job.cfg.method == Method::Fluid).then(|| fluid::Flowing::new(job.hotend.bore, job.cfg.fluid.face, job.cfg.fluid.cells)),
            strand: None,
            plate: Plate::new(job.cfg),
            job,
        }
    }

    fn material(&self, m: usize) -> &'a MaterialProps {
        let tool = self.job.motion.states.get(self.job.motion.moves[m].state as usize).map_or(0, |s| s.tool as usize);
        self.job.materials.get(tool).unwrap_or(&GENERIC)
    }

    /// Tells the feeder a new flow: pressure advance pushes the difference in at once. Gives what it pushes, mm³.
    fn ask(&mut self, flow: f32) -> f32 {
        let to = self.ahead(flow);
        let push = to - self.pushed;
        self.pushed = to;
        push
    }

    /// What pressure advance holds ready for a flow, mm³.
    fn ahead(&self, flow: f32) -> f32 {
        let even = self.advance * flow;
        match self.curve {
            Some((c, share)) if flow > 0.0 => even + share * (c.gives * c.at(flow) - even),
            _ => even,
        }
    }

    /// A move that lays no line.
    fn pass_by(&mut self, m: usize) {
        let (mv, p) = (&self.job.motion.moves[m], &self.job.plan[m]);
        let fed = if mv.flags & (move_flags::WAIT | move_flags::JUMP) == 0 { mv.e * FILAMENT } else { 0.0 };
        let before = m.checked_sub(1).map(|b| self.job.motion.moves[b].state);
        let tool = |s: u32| self.job.motion.states.get(s as usize).map(|s| s.tool);
        if before.is_some_and(|b| tool(b) != tool(mv.state)) {
            self.fresh = true; // another nozzle, or one purged with another filament
            self.tip.stay.renew(self.tip.usual);
        }
        let push = self.ask(0.0);
        let out = self.tip.run(fed + push, p.time, 1.0);
        self.travels(fed + push, p.time);
        if fed <= 0.0 {
            // What just came in cold swells as it gets warm.
            let swells = |t: f32| self.job.hotend.swells(self.material(m), self.tip.usual, t);
            let more = if self.tip.stored >= 0.0 { swells(self.idle + p.time) - swells(self.idle) } else { 0.0 };
            self.oozed[self.last] += (out + more) / FILAMENT; // else it is purged
            self.idle += p.time;
        }
    }

    /// Whether a drop of plastic is so small that the flat face of the nozzle presses it flat in passing.
    fn ironed(&self, b: &Bead) -> bool {
        apart(b.a, b.b) < 0.01 && (b.height[0] - b.width[0]).abs() < 0.01 && b.width[0] < 2.0 * FACE * self.job.hotend.bore
    }

    /// The hot tip cuts through fallen plastic that stands in its way and takes along what it hits, until it wipes it off where a
    /// line starts.
    fn drag(&mut self, id: u32) {
        let Some(bead) = self.beads.get_mut(id as usize).filter(|b| b.flags & TAKEN == 0) else { return };
        bead.flags |= TAKEN;
        let b = *bead;
        self.map.lose(id, &b);
        if let Some(fall) = &mut self.fall {
            let (w, h, long) = (0.5 * (b.width[0] + b.width[1]), 0.5 * (b.height[0] + b.height[1]), apart(b.a, b.b));
            // A drop, a slice of a steep strand, or a piece of a flat one.
            let round = std::f32::consts::FRAC_PI_4 * w;
            let holds = if long > 0.01 {
                round * h * long
            } else if h - w < 0.01 {
                round * w * w / 1.5
            } else {
                round * w * (h - w)
            };
            fall.pick(holds);
        }
    }

    /// What is around the nozzle at `p`, which moves along `dir` with its tip at `top`.
    fn room(&self, p: [f32; 2], dir: [f32; 2], top: f32, w: f32, h: f32) -> Room {
        let side = [-dir[1], dir[0]];
        let closes = (1.6 * h).max(0.35);
        let (mut sum, mut held, mut stands, mut loose) = (0.0, 0u32, [0.0f32, f32::INFINITY], NONE);
        for o in [0.0, -0.18, 0.18, -0.36, 0.36] {
            let c = self.map.cells[self.map.index(p[0] + side[0] * o * w, p[1] + side[1] * o * w)];
            let below = c.into_iter().filter_map(|id| self.beads.get(id as usize)).map(|b| top - level(b)).find(|g| *g > 0.5 * h);
            if let Some(b) = self.beads.get(c[0] as usize).filter(|b| b.flags & STRING == 0) {
                let up = level(b) - top;
                if up > stands[0] {
                    let free = (b.width[0] / b.height[0] - 1.0).abs() < 0.05;
                    stands = [up, if free { std::f32::consts::FRAC_PI_4 * b.width[0] * b.height[0] } else { f32::INFINITY }];
                }
            }
            if self.beads.get(c[0] as usize).is_some_and(|b| b.flags & FALLEN != 0 && level(b) > top + HITS * h && !self.ironed(b)) {
                loose = c[0];
            }
            // The plate carries the first layer, as flat as it is.
            let gap = below.unwrap_or(top - self.plate.at(p));
            if gap <= closes {
                sum += gap;
                held += 1;
            }
        }
        let raw = if held > 0 { sum / held as f32 } else { h };
        let gap = raw.clamp(0.4 * h, 1.35 * h);
        let sides = [1.0, -1.0].map(|sign: f32| {
            let mut near = f32::INFINITY;
            let mut seen = NONE;
            for k in 0..5 {
                let o = sign * (0.45 + 0.17 * k as f32) * w;
                let id = self.map.cells[self.map.index(p[0] + side[0] * o, p[1] + side[1] * o)][0];
                if id == seen {
                    continue;
                }
                seen = id;
                let Some(b) = self.beads.get(id as usize).filter(|b| b.flags & STRING == 0 && (level(b) - top).abs() < 0.5 * h) else { continue };
                let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
                let len = d[0].hypot(d[1]);
                if len < 1e-4 || b.a == b.b {
                    continue;
                }
                if (d[0] * dir[0] + d[1] * dir[1]).abs() < 0.8 * len {
                    // It runs across: it begins where it was found.
                    near = near.min((o.abs() - 0.085 * w).max(0.4 * w));
                    continue;
                }
                let r = [p[0] - b.a[0], p[1] - b.a[1]];
                let away = (d[0] * r[1] - d[1] * r[0]).abs() / len;
                let f = ((r[0] * d[0] + r[1] * d[1]) / (len * len)).clamp(0.0, 1.0);
                if away > 0.4 * w {
                    near = near.min(away - 0.5 * mix(b.width[0], b.width[1], f));
                }
            }
            near
        });
        Room { gap, held: held as f32 / 5.0, over: (h - raw).max(0.0), stands, loose, sides }
    }

    /// A line that arrives at `p` at `time` with its top at `top` finds another of its layer there already.
    fn taken(&self, p: [f32; 2], top: f32, h: f32, time: f32) -> bool {
        let id = self.map.cells[self.map.index(p[0], p[1])][0] as usize;
        let Some(laid) = id.checked_sub(self.first).and_then(|k| self.laid.get(k)) else { return false };
        time - laid.time > JUST && self.beads.get(id).is_some_and(|b| b.flags & STRING == 0 && (level(b) - top).abs() < 0.5 * h)
    }

    /// How far the lines to the left and to the right of a point draw a new line as they set, as a width in mm of plastic that
    /// shrinks. Two lines beside each other share it by how soft they are, from 1 as they leave the nozzle to 0 once set.
    fn beside(&self, p: [f32; 2], dir: [f32; 2], size: [f32; 3], time: f32, hot: &Hot, plan: &Plan) -> [f32; 2] {
        let evens = self.warm.evens(hot.tau);
        // The cells of this layer may only just have begun to fill, those below are full.
        let foot = (size[0] - size[2] - 0.05).max(0.0);
        let soft = |q: [f32; 2], since: f32| {
            let cell = self.warm.at([q[0], q[1], foot]);
            let warm = cell + (hot.melt_c - cell).max(0.0) * (-since.max(0.0) / evens).exp();
            ((warm - hot.set_c) / (hot.melt_c - hot.set_c).max(1.0)).clamp(0.0, 1.0)
        };
        [1.0, -1.0].map(|sign: f32| {
            let side = [-dir[1] * sign, dir[0] * sign];
            let mut sum = 0.0;
            // Those already there are softer the younger they are; the new one is as soft as can be.
            // With the fluid they may be only planned, too.
            let laid: &[Laid] = if self.flowing.is_some() { &[] } else { &self.laid };
            self.map.touching(&self.beads, p, dir, side, size, |id, q, wide| {
                if let Some(laid) = (id as usize).checked_sub(self.first).and_then(|k| laid.get(k)) {
                    let s = soft(q, time - laid.time);
                    sum += wide * s / (1.0 + s);
                }
            });
            // Those still to come find this line cooler, and the oldest one on the way holds the most.
            let mut oldest = time;
            plan.map.touching(plan.beads, p, dir, side, size, |id, q, wide| {
                let comes = plan.time(id, q);
                if comes > time {
                    let s = soft(p, comes - oldest);
                    sum += wide * s / (1.0 + s);
                } else {
                    oldest = oldest.min(comes);
                    if self.flowing.is_some() {
                        let s = soft(q, time - comes);
                        sum += wide * s / (1.0 + s);
                    }
                }
            });
            sum
        })
    }

    /// How the wall below a point gives way, and how hard what stands there pushes it.
    fn softens(&self, foot: [f32; 3], held: f32, material: &MaterialProps, softness: f32) -> (Yields, f32) {
        // A bump that is hot itself is flattened before it can push the wall away.
        let push = self.job.cfg.walls.nozzle_push_n_mm * material.polymer.firm(self.warm.at(foot), material.set_temp_c);
        // What hangs curls instead.
        let yields = if held < 0.8 { Yields::default() } else { Yields::new(self.warm.gives(foot, material).map(|g| g * softness), push) };
        (yields, push)
    }

    /// How far the lines beside a point draw it to the left once they set, mm. `anew` looks at them again.
    #[allow(clippy::too_many_arguments)]
    fn pulled(
        &mut self,
        anew: bool,
        xy: [f32; 2],
        dir: [f32; 2],
        [top, w, h, ds]: [f32; 4],
        time: f32,
        hot: &Hot,
        [held, soft]: [f32; 2],
        plan: &Plan,
    ) -> f32 {
        let (mut wants, was) = self.pull.unwrap_or_default();
        if anew {
            let walls = self.job.cfg.walls;
            // What hangs curls instead.
            let [left, right] = if held < 0.8 { [0.0; 2] } else { self.beside(xy, dir, [top, w, h], time, hot, plan) };
            // Firm plastic below holds the foot of the line, soft plastic lets all of it go.
            wants = self.job.cfg.effects.wall_pull * hot.shrinks * mix(walls.pull_share, 1.0, soft) * (left - right);
        }
        let now = if self.pull.is_none() { wants } else { was + (wants - was) * (1.0 - (-ds / STIFF).exp()) };
        self.pull = Some((wants, now));
        now
    }

    /// The scar of the loop that starts with `plain`. The true seam comes out of the pressure in the nozzle; a stronger one, for
    /// printers that leave blobs, is drawn on top.
    fn scars(&self, plain: &Bead, layer: usize, m: usize) -> [f32; 2] {
        let more = self.job.cfg.effects.seams - 1.0;
        if more <= 0.0 || plain.flags & SEAM == 0 {
            return [0.0; 2];
        }
        [more * (1.0 + 0.35 * rng::gauss(self.job.cfg.seed, SCAR, layer as u64, m as u64)).max(0.0), 0.0]
    }

    /// The `plastic` per length of a line of `area`, mm², with the scar. `far`: from the start and the end of the line, mm. `free`: how
    /// free that end is.
    fn scarred(&self, plastic: f32, area: f32, far: [f32; 2], free: f32) -> f32 {
        if self.scar[0] <= 0.0 {
            return plastic;
        }
        (plastic + self.scarring(far, free) * area).max(0.15 * area)
    }

    /// What the scar adds there, as a share of the line.
    fn scarring(&self, far: [f32; 2], free: f32) -> f32 {
        if self.scar[0] <= 0.0 {
            return 0.0;
        }
        let fade = |far: f32| (-far / SCAR_MM).exp();
        // The pool evens out what is shorter than itself, so it takes more than in `lay` for the same scar.
        SCARRED * self.scar[0] * (SCAR_START * fade(self.scar[1] + far[0]) - SCAR_END * free * fade(far[1]))
    }

    /// Lays one line: move `m`, which makes `segment`, `plain` in the plain print. `at`: its layer, and how free its
    /// end is.
    fn line(&mut self, m: usize, segment: &Segment, plain: &Bead, at: (usize, f32), plan: &Plan, watch: &mut Watch) {
        let job = self.job;
        let (mv, p, cfg) = (&job.motion.moves[m], &job.plan[m], job.cfg);
        let d = [segment.b[0] - segment.a[0], segment.b[1] - segment.a[1]];
        let len = d[0].hypot(d[1]);
        let dir = [d[0] / len, d[1] / len];
        let (w, h) = (segment.width, segment.height);
        let step = self.steps[at.0];
        let on = self.end.filter(|(e, ..)| plain.flags & SEAM == 0 && (e[0] - segment.a[0]).hypot(e[1] - segment.a[1]) < 1e-3);
        if on.is_none() {
            self.settle(at.0, watch);
            self.scar = self.scars(plain, at.0, m);
        }
        let from = if m > 0 { job.motion.moves[m - 1].to } else { job.motion.start };
        let along = |q: [f32; 2]| ((q[0] - from[0]) * p.dir[0] + (q[1] - from[1]) * p.dir[1]).clamp(0.0, p.len);
        let (s0, s1) = if p.len > 0.0 { (along(segment.a), along(segment.b)) } else { (0.0, 0.0) };
        let per_mm = if p.len > 0.0 { mv.e.max(0.0) / p.len * FILAMENT } else { 0.0 };
        let waves = if job.ringing.is_some() { PER_PERIOD * cfg.printer.x.frequency_hz.max(cfg.printer.y.frequency_hz) / p.vc.max(1.0) } else { 0.0 };
        let n = (len * waves.max(1.0 / STEP)).ceil().max(1.0) as usize;
        let ds = len / n as f32;
        // How fast the pool at the tip takes on a new shape.
        let follows = 1.0 - (-ds / (POOL * w)).exp();
        let area = (w - ROUND * h).max(0.1 * w) * h;

        let material = self.material(m);
        let state = job.motion.states.get(mv.state as usize);
        let fan = state.map_or(1.0, |s| s.fan);
        let nozzle = job.air.nozzle(state, material);
        let flow = p.vc * per_mm;
        let (melt_c, film) = self.push(m, nozzle, flow, [w, h]);
        if on.is_none() {
            // What is still under pressure from before shows as a thick or a thin start. What oozed on the way hardly does: most
            // of it hangs on the tip and is laid down here.
            let rest = self.rest;
            if std::mem::take(&mut self.fresh) {
                self.tip.stored = rest;
            }
            let seams = if plain.flags & SEAM != 0 { cfg.effects.seams } else { 1.0 };
            self.tip.stored = rest + seams * (self.tip.stored.max(rest - DROOLS * self.tip.full) - rest);
        }
        self.advance_heat(m, segment);
        let mut hot = Hot {
            melt_c,
            base_c: self.air.base(segment.z_top),
            set_c: material.set_temp_c,
            tau: cooling_s(material, w, h, fan),
            glows: GLOWS / (material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3),
            shrinks: 0.0,
        };
        let seam = self.seam(segment.filament, material, &hot, h);
        hot.shrinks = self.shrinks(seam, segment);

        // The melt between nozzle and part drags the part along, which gives way the more the taller and thinner it is.
        let drags = 2e-6 * film * self.tip.pressure(flow) * w * h;
        let middle = [0.5 * (segment.a[0] + segment.b[0]), 0.5 * (segment.a[1] + segment.b[1]), segment.z_top - 0.5 * h];
        let gives = self.trouble.push(middle, at.0 as u32, drags, dir).map(|v| v * cfg.effects.layer_lines);
        for (turned, d) in self.turned.iter_mut().zip(dir).filter(|(_, d)| d.abs() > 0.02) {
            *turned = d.signum();
        }
        let play = self.turned.map(|t| 0.5 * cfg.effects.ghosting * cfg.printer.backlash_mm * t);
        let late = [0, 1].map(|k| self.trouble.off[k] - play[k] - gives[k]);
        let off = |s: f32| {
            let ring = job.ringing.as_ref().map_or([0.0; 2], |r| r.offset(m, p.time_at(s)).map(|x| x * cfg.effects.ghosting));
            [ring[0] + step.shift[0] + late[0], ring[1] + step.shift[1] + late[1]]
        };
        let top = segment.z_top + step.error;
        let mut pool: Pool = on.map_or([0.0, w, h, 0.0, 0.0], |e| e.2);
        let look = |f: f32, s: f32, pool: &Pool| {
            let o = off(s);
            let height = pool[2] + pool[3];
            Look { f, off: [o[0] - dir[1] * pool[0], o[1] + dir[0] * pool[0]], pull: [0.0; 2], top: top + pool[3] + pool[4], width: pool[1], height }
        };
        let mut looks = Vec::with_capacity(n + 1);
        looks.push(on.map_or_else(|| look(0.0, s0, &pool), |e| Look { f: 0.0, ..e.1 }));
        let mut heat = 0.0f32;
        let mut soft = 0.0f32;
        let mut bumps = [0.0, f32::INFINITY];
        // How the wall below gives way, and what runs past the ends of the line, mm³.
        let walls = cfg.walls;
        // Infill is braced by its own crossings, and what hangs curls instead.
        let wall = matches!(segment.feature, Feature::OuterWall | Feature::InnerWall);
        let softness = if wall { cfg.effects.soft_walls * walls.softness } else { 0.0 };
        let (mut yields, mut push) = (Yields::default(), 0.0f32);
        let every = ((FEELS / ds) as usize).max(1);
        let mut spare = [0.0f32; 2];
        let pulled = wall && at.0 > 0 && cfg.pulls();
        self.pull = self.pull.filter(|_| pulled && on.is_some());
        // How much this line will shrink once it has set.
        let curls = cfg.effects.curling * material.expansion_per_k * (material.set_temp_c - self.air.air_c).max(0.0);
        for k in 0..n {
            let (fa, fb) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let (sa, sb) = (mix(s0, s1, fa), mix(s0, s1, fb));
            let mid = 0.5 * (fa + fb);
            let xy = [segment.a[0] + d[0] * mid + looks[k].off[0], segment.a[1] + d[1] * mid + looks[k].off[1]];
            let mut room = self.room([xy[0] + dir[1] * pool[0], xy[1] - dir[0] * pool[0]], dir, top, w, h);
            self.hangs |= room.held < 0.8;
            if softness > 0.0 && at.0 > 0 && (k % every == 0 || k + 1 == n) {
                (yields, push) = self.softens([xy[0], xy[1], (top - h - 0.05).max(0.0)], room.held, material, softness);
            }
            let curl = if curls > 0.0 && at.0 > 0 { trouble::curl(room.over, room.held, [w, h], curls, soft) } else { Curl::default() };
            // The edge gives way below the nozzle.
            let springs = curl.springs.max(left_standing(room.over, yields.ducks, walls.tears_at * h));
            room.gap = (room.gap + springs).min(1.35 * h);
            if room.stands[0] > (HITS * h).max(bumps[0]) {
                bumps = room.stands;
            }
            self.drag(room.loose);

            // The nozzle: feed, pressure, flow.
            let (ta, tb) = (p.time_at(sa), p.time_at(sb));
            let asked = per_mm * (sb - sa).abs();
            let share = if asked > 0.0 {
                let real = 1.0 + cfg.effects.flow * job.flow.feeds(m, 0.5 * (sa + sb), 0.0);
                let ahead = self.ask(per_mm * p.speed_at(ta)) + self.ask(per_mm * p.speed_at(tb));
                let narrow = (1.0 + film * (h / room.gap).powf(2.0 * self.tip.thins + 1.0).min(8.0)) / (1.0 + film);
                let out = self.tip.run(asked * real + ahead, tb - ta, narrow);
                (1.0 + cfg.effects.flow * (out / asked - 1.0)).clamp(0.15, 2.0)
            } else {
                1.0
            };

            // What is too much runs past a free end, lifts itself off a wall that ducks, or goes to the sides.
            let reach = DRAWS * w;
            let time = (p.t0 + f64::from(0.5 * (ta + tb))) as f32;
            // A loop ends on its own start, where there is no room any more.
            let doubled = softness > 0.0 && at.1 > 0.99 && (1.0 - mid) * len < reach && self.taken(xy, top, h, time);
            let surplus = area * if doubled { share } else { (share - 1.0).max(0.0) };
            let free = if softness > 0.0 { [f32::from(on.is_none()), at.1] } else { [0.0; 2] };
            let past = runs_past(&mut spare, free.map(|f| f * walls.end_bulge), [mid * len, (1.0 - mid) * len].map(|far| far / reach), surplus, ds);
            let lifts = (yields.ducks * (surplus - past) / w).min(0.35 * h);

            // The deposit: as wide as the plastic needs in the gap, and only where there is room.
            let plastic = self.scarred(area * share - past, area, [mid * len, (1.0 - mid) * len], at.1);
            room.gap += lifts;
            let half = 0.5 * (plastic / room.gap + ROUND * room.gap).clamp(0.4 * w, 1.9 * w);
            let most = room.sides.map(|b| (b + ROUND * h).max(0.25 * w));
            let mut x = [half.min(most[0]), half.min(most[1])];
            let over = 2.0 * half - x[0] - x[1];
            let mut rise = 0.0;
            if over > 1e-5 {
                let mut left = over;
                for k in 0..2 {
                    // Between two walls neither side gives way.
                    let more = (SQUEEZED[0] * over).min(most[k] - x[k]).min(left).max(0.0);
                    x[k] += more;
                    left -= more;
                }
                let (up, back) = (SQUEEZED[1] / (SQUEEZED[1] + SQUEEZED[2]), SQUEEZED[2] / (SQUEEZED[1] + SQUEEZED[2]));
                rise = (cfg.effects.top_surface * up * left * room.gap / (x[0] + x[1])).min(0.35 * h);
                if room.held > 0.0 {
                    self.tip.stored += back * left * room.gap * ds;
                }
            }
            // On the plate it lies down to the plate: only its width says how near the nozzle was.
            let gap = if at.0 == 0 { h } else { room.gap };
            let target = [0.5 * (x[0] - x[1]), x[0] + x[1], gap, rise, springs + lifts + curl.grows];
            for (now, to) in pool.iter_mut().zip(target) {
                *now += (to - *now) * follows;
            }
            let mut now = look(fb, sb, &pool);
            let pull =
                if pulled { self.pulled(k % every == 0 || k + 1 == n, xy, dir, [top, w, h, ds], time, &hot, [room.held, soft], plan) } else { 0.0 };
            now.pull = [-dir[1] * pull, dir[0] * pull];
            // The wall stands aside while the line is laid, and comes back. As it gives way, less of the bump pushes.
            let aside = yields.aside(drags + push * room.over * (1.0 - yields.ducks), dir);
            now.off = [now.off[0] - aside[0], now.off[1] - aside[1]];
            looks.push(now);

            let below = self.warmth([xy[0], xy[1], top - h], at.0, time, plastic * ds, tb - ta, &hot);
            heat += below / n as f32;
            soft = ((below - material.set_temp_c) / (melt_c - material.set_temp_c).max(1.0)).clamp(0.0, 1.0);
        }
        (self.last, self.idle) = (m, 0.0);
        if bumps[0] > 0.0 {
            let middle = [0.5 * (segment.a[0] + segment.b[0]), 0.5 * (segment.a[1] + segment.b[1]), top];
            let force = self.trouble.hit(middle, at.0 as u32, bumps, 2.0 * FACE * job.hotend.bore, dir);
            self.trouble.push(middle, at.0 as u32, force, dir);
        }

        bulge(&mut looks, dir, w, spare);
        // Cut into beads.
        let soft = ((heat - material.set_temp_c) / (melt_c - material.set_temp_c).max(1.0)).clamp(0.0, 1.0);
        let strain = (heat.min(material.set_temp_c) - hot.base_c).max(0.0) * material.expansion_per_k;
        let bond = self.seams.get(&seam).map_or(1.0, |s| s.bond(heat));
        if !self.hangs && at.0 > 0 {
            for (sum, v) in self.welds[at.0].iter_mut().zip([bond, heat, 1.0]) {
                *sum += f64::from(v * len);
            }
        }
        let key = (mv.state, segment.filament);
        let sinks = match self.strand.filter(|s| s.0 == key) {
            Some(s) => s.1,
            None => Melt::strand(material, melt_c, hot.base_c, self.thick, fan).sinks(),
        };
        self.strand = Some((key, sinks));
        let start = self.beads.len();
        cut(plain, &looks, &mut self.beads, |a, b| {
            let t = p.time_at(mix(s0, s1, 0.5 * (a.f + b.f)));
            self.pulls.push([a.pull, b.pull]);
            let speed = p.speed_at(t);
            self.laid.push(Laid { time: (p.t0 + f64::from(t)) as f32, speed, by: m as u32, bond });
            self.soft.push(soft);
            self.sinks.push(sinks);
            self.strain.push(strain);
        });
        for id in start..self.beads.len() {
            let slow = (NEUTRAL_SPEED / self.laid[id - self.first].speed.max(10.0)).log2();
            let change = (material.gloss - 1.0) + 0.12 * slow + 0.6 * soft;
            self.beads[id].gloss = (128.0 * (1.0 + cfg.effects.gloss * change).clamp(0.3, 1.99)) as u8;
            self.map.put(id as u32, &self.beads);
        }
        self.scar[1] += len;
        self.end = looks.last().map(|l| (segment.b, *l, pool));
    }

    /// Sets the channel for a line of `flow` mm³/s, and what the firmware pushes ahead for it. Gives how warm the melt comes
    /// out, and the pressure below the nozzle's face as a share of the one in it.
    fn push(&mut self, m: usize, nozzle_c: f32, flow: f32, [w, h]: [f32; 2]) -> (f32, f32) {
        let (job, material) = (self.job, self.material(m));
        let state = job.motion.states.get(job.motion.moves[m].state as usize);
        let filament = state.map_or(0, |s| s.tool);
        let temps = [nozzle_c, self.job.air.air_c];
        let mut channel = |mean: f32| self.channels.get(&job.hotend, filament, material, temps, [self.tip.usual, mean]);
        let (mut now, mut usual) = (channel(self.tip.stay.mean()), channel(self.tip.usual));
        if let Some(flowing) = &mut self.flowing {
            [now, usual] = flowing.sets(filament, material, nozzle_c, [now, usual], [w, h]);
        }
        let error = job.cfg.printer.pressure_advance_error_s * material.pressure_lag;
        self.tip.full = now.gives * now.pressure + self.tip.usual * error;
        (self.tip.thins, self.tip.gives) = (now.thins, now.gives);
        // One number for all flows, as the firmware has it: from the file, or tuned with a line that goes from slow to the
        // usual flow, as such tests do.
        let tuned = || usual.gives * (usual.pressure - usual.at(SLOW * usual.flow)) / ((1.0 - SLOW) * usual.flow);
        self.advance = state.and_then(|s| s.advance_s).unwrap_or_else(tuned);
        // A file that gives a number means one for all flows.
        let share = job.cfg.printer.advance_curve.unwrap_or(0.0);
        self.curve = (share > 0.0 && state.is_none_or(|s| s.advance_s.is_none())).then_some((usual, share));
        self.rest = (usual.gives * usual.pressure - self.ahead(usual.flow)).max(0.0);
        self.thick = job.hotend.strand(material, now.exit_c, flow);
        self.melt_c = now.exit_c;
        (now.exit_c, job.hotend.film(material, now.exit_c, flow.max(0.05), w, h) / now.at(flow.max(0.05)))
    }

    /// Lets the heat flow until move `m` begins.
    fn advance_heat(&mut self, m: usize, segment: &Segment) {
        let (job, start) = (self.job, Instant::now());
        let state = job.motion.states.get(job.motion.moves[m].state as usize);
        let jet = [segment.a[0], segment.a[1], segment.z_top];
        self.warm.advance(job.plan[m].t0, jet, state, job.air.air_c);
        self.air = Air { air_c: self.warm.around.air_c, bed_c: self.warm.around.bed_c, ..job.air };
        self.spent[1] += start.elapsed();
    }

    /// The table for how a line welds, by what it depends on in coarse steps.
    fn seam(&mut self, filament: u8, material: &MaterialProps, hot: &Hot, h: f32) -> (u8, [i32; 4]) {
        const STEPS: [f32; 4] = [8.0, 10.0, 0.05, 0.25];
        let [melt_c, air_c, height, slow] =
            [hot.melt_c, self.air.air_c, h, hot.tau.ln()].iter().zip(STEPS).map(|(v, s)| (v / s).round()).collect::<Vec<_>>()[..]
        else {
            unreachable!("four values")
        };
        let key = (filament, [melt_c, air_c, height, slow].map(|v| v as i32));
        self.seams
            .entry(key)
            .or_insert_with(|| Seam::new(material, melt_c * STEPS[0], air_c * STEPS[1], (height * STEPS[2]).max(0.05), (slow * STEPS[3]).exp()));
        key
    }

    /// How much of its volume a line loses while it draws on others, on plastic as warm as below its middle.
    fn shrinks(&self, seam: (u8, [i32; 4]), segment: &Segment) -> f32 {
        let middle = [0.5 * (segment.a[0] + segment.b[0]), 0.5 * (segment.a[1] + segment.b[1]), (segment.z_top - segment.height - 0.05).max(0.0)];
        let known = || self.seams.get(&seam).map_or(0.0, |s| s.shrinks(self.warm.at(middle)));
        self.job.cfg.walls.melt_shrink.unwrap_or_else(known)
    }

    /// Lays the heat of `volume` mm³ on the point `under` it. Gives how warm the plastic there still was, °C.
    fn warmth(&mut self, under: [f32; 3], layer: usize, time: f32, volume: f32, takes: f32, hot: &Hot) -> f32 {
        let ago = self.covered.cover([under[0], under[1]], layer as u32, time);
        let [x, y, z] = under;
        let below = if layer == 0 { self.air.bed_c } else { self.warm.at([x, y, (z - 0.05).max(0.0)]) };
        // The line below is still warmer than the cell around it.
        let below = below + (hot.melt_c - below).max(0.0) * if layer == 0 { 0.0 } else { (-ago / self.warm.evens(hot.tau)).exp() };
        if volume > 0.0 {
            let glow = (hot.glows * takes / volume).min(40.0);
            self.warm.add([x, y, z + 0.05], volume, hot.melt_c + glow);
        }
        below
    }

    /// The path in progress has ended and cools: it shrinks, and what nothing holds falls.
    fn settle(&mut self, layer: usize, watch: &mut Watch) {
        if self.flowing.is_some() {
            self.flush(watch);
        } else {
            self.cools(layer, [self.thick, self.melt_c], self.air, watch);
        }
    }

    /// The path whose beads begin at `path` cools. `melt`: how thick a strand of it is, mm, and how warm, °C.
    fn cools(&mut self, layer: usize, melt: [f32; 2], air: Air, watch: &mut Watch) {
        let (from, start) = (self.path, Instant::now());
        if from == self.beads.len() {
            return;
        }
        let at = from - self.first;
        let before = self.beads.split_off(from);
        let mut beads = before.clone();
        shrink(&mut beads, &self.strain[at..], self.job.cfg.effects.layer_lines);
        join(&mut beads);
        let mut moved = false;
        if let Some(fall) = &mut self.fall {
            let count = beads.len();
            let settled = &self.beads[self.first..];
            let site = self.job.site(layer, &air, self.tops[layer], melt);
            let mut look = |loose: &dyn Fn() -> Vec<Bead>| {
                if watch.due() {
                    watch.look(settled, &loose(), false);
                }
                !watch.stopped()
            };
            let collapse::Came { beads: fell, from, hung } = fall.path(&beads, &self.laid[at..], &site, &mut look);
            moved = fell.len() != count || fall.carries() || fell.iter().any(|b| b.flags & STRING != 0);
            let of = |v: &[f32]| from.iter().map(|i| v[at + *i as usize]).collect::<Vec<f32>>();
            let laid = from.iter().map(|i| self.laid[at + *i as usize]).collect();
            // What hung in the air has sunk already.
            let sinks = of(&self.sinks).into_iter().zip(&hung).map(|(s, hung)| if *hung { 0.0 } else { s }).collect();
            let (soft, strain) = (of(&self.soft), of(&self.strain));
            let pulls: Vec<_> = from.iter().map(|i| self.pulls[at + *i as usize]).collect();
            self.pulls.truncate(at);
            self.pulls.extend(pulls);
            self.follow(at, laid, [soft, sinks, strain]);
            self.renumber(self.path, &fell, &from);
            beads = fell;
        }
        self.replace(from, moved, &before, beads);
        self.path = self.beads.len();
        self.spent[2] += start.elapsed();
    }

    /// How the beads from `at` on in this layer were laid, after the falling.
    fn follow(&mut self, at: usize, laid: Vec<Laid>, [soft, sinks, strain]: [Vec<f32>; 3]) {
        self.laid.truncate(at);
        self.laid.extend(laid);
        for (all, new) in [(&mut self.soft, soft), (&mut self.sinks, sinks), (&mut self.strain, strain)] {
            all.truncate(at);
            all.extend(new);
        }
    }

    /// Puts `beads` where `before` were, from bead `from` on, also in the map if they `moved`.
    fn replace(&mut self, from: usize, moved: bool, before: &[Bead], mut beads: Vec<Bead>) {
        if moved {
            before.iter().for_each(|b| self.map.take(from as u32, b));
        }
        self.beads.append(&mut beads);
        if moved {
            for id in from..self.beads.len() {
                self.map.put(id as u32, &self.beads);
            }
            self.resurface(before, from);
        }
    }

    /// The layer is done: what hangs sags. Then it is what the next layer is laid on.
    fn close(&mut self, pass: &Pass, plain: &BeadPrint, end: bool, watch: &mut Watch) {
        let (job, l) = (self.job, pass.layer);
        self.settle(l, watch);
        self.give_back(pass.lines.first().map_or(0.2, |p| plain.beads[p[2] as usize].height[0]));
        self.end = None;
        // All of the layer may hang on the nozzle; then the plain bead says what it is.
        let like = self.beads[self.first..].last().or(pass.lines.last().map(|p| &plain.beads[p[2] as usize])).copied();
        if let (Some(fall), Some(like)) = (&mut self.fall, like) {
            let settled = &self.beads[self.first..];
            let mut look = |loose: &dyn Fn() -> Vec<Bead>| {
                if watch.due() {
                    watch.look(settled, &loose(), false);
                }
                !watch.stopped()
            };
            let air = self.air;
            let lies = fall.end(&like, &job.site(l, &air, self.tops[l], [self.thick, self.melt_c]), end, &mut look);
            let at = self.beads.len();
            let count = self.laid.len() + lies.len();
            self.laid.resize(count, self.laid.last().copied().unwrap_or_default());
            for v in [&mut self.soft, &mut self.sinks, &mut self.strain] {
                v.resize(count, v.last().copied().unwrap_or_default());
            }
            self.pulls.resize(count, [[0.0; 2]; 2]);
            self.replace(at, true, &[], lies);
        }
        // All lines lie: now they draw each other together. The next layer finds them in the map where they were laid.
        for (b, [a, e]) in self.beads[self.first..].iter_mut().zip(&self.pulls).filter(|(b, _)| b.flags & STRING == 0) {
            for k in 0..2 {
                b.a[k] += a[k];
                b.b[k] += e[k];
            }
        }
        if self.hangs && job.cfg.effects.sagging > 0.0 {
            let below = |k: usize| self.done[k].iter().flat_map(|r| self.beads[r.clone()].iter().copied()).collect::<Vec<Bead>>();
            let layer = &self.beads[self.first..];
            if let Some(sunk) = surface::sag_layer(layer, l, &plain.layers, &below, (&self.soft, &self.sinks), job.cfg) {
                let before = self.beads.split_off(self.first);
                self.replace(self.first, true, &before, sunk);
            }
        }
        self.props(l);
        if let Some((body, dir)) = self.trouble.falls.take() {
            self.topple(body, dir);
        }
        self.done[l].push(self.first..self.beads.len());
        if pass.last && job.cfg.effects.stringing > 0.0 {
            let layer: Vec<Bead> = self.done[l].iter().flat_map(|r| self.beads[r.clone()].iter().copied()).collect();
            let from = self.beads.len();
            // The retraction is in the pressure already.
            let rest = |m: usize, _: f32, _: f32| self.oozed[m];
            self.beads.extend(strings::layer(&layer, l, plain.layers[l], job.motion, job.plan, &rest, job.materials, &self.air, job.cfg));
            self.done[l].push(from..self.beads.len());
        }
        self.first = self.beads.len();
        self.path = self.first;
        self.laid.clear();
        self.soft.clear();
        self.sinks.clear();
        self.strain.clear();
        self.pulls.clear();
        self.hangs = false;
    }

    /// The nozzle has broken a body off the plate: it falls over, and what comes later finds nothing there.
    fn topple(&mut self, body: u32, dir: [f32; 2]) {
        let Some(stands) = &self.trouble.stands else { return };
        let k = usize::from(dir[1].abs() > dir[0].abs());
        let up = dir[k] > 0.0;
        let edge = stands.edge(body, k, up);
        let own = |p: [f32; 3]| stands.body_at(p) == Some(body);
        for b in self.beads.iter_mut().filter(|b| own([0, 1, 2].map(|i| 0.5 * (b.a[i] + b.b[i])))) {
            trouble::topple(b, k, edge, up);
        }
        let (map, beads) = (&mut self.map, &self.beads);
        for (i, c) in map.cells.iter_mut().enumerate() {
            let p = [(i % map.size[0]) as f32, (i / map.size[0]) as f32].map(|v| (v + 0.5) * CELL);
            if beads.get(c[0] as usize).is_some_and(|b| own([p[0] + map.low[0], p[1] + map.low[1], 0.5 * f32::from(b.layer).min(1.0)])) {
                *c = [NONE; 2];
            }
        }
        if let Some(fall) = &mut self.fall {
            fall.clear(&|x, y| own([x, y, 0.1]));
        }
        self.reshape(body);
    }

    /// How the part and its supports hold on to each other in this layer: where a line of the one touches the other below it, and
    /// how well it is welded there.
    fn props(&mut self, l: usize) {
        let prop = |b: &Bead| b.feature == Feature::Support as u8;
        let other = |b: &Bead| [Feature::WipeTower, Feature::SkirtBrim].contains(&Feature::from_id(b.feature));
        for (b, laid) in self.beads[self.first..].iter().zip(&self.laid) {
            let mid: [f32; 3] = std::array::from_fn(|k| 0.5 * (b.a[k] + b.b[k]));
            let (w, h, long) = (0.5 * (b.width[0] + b.width[1]), 0.5 * (b.height[0] + b.height[1]), apart(b.a, b.b));
            let below = self.map.cells[self.map.index(mid[0], mid[1])].into_iter().filter(|id| (*id as usize) < self.first);
            let Some(under) = below.filter_map(|id| self.beads.get(id as usize)).next() else { continue };
            // What came down onto a support lies on it like any line; threads do not count.
            if b.flags & (STRING | FALLEN) == STRING || prop(b) == prop(under) || other(b) || other(under) {
                continue;
            }
            // A line that is pressed on lies on its flat side; one that came down through the air touches by a strip.
            let gap = mid[2] - 0.5 * h - level(under);
            let flat = 1.0 - ROUND * h / w;
            let share = if gap > TOUCHES {
                0.0
            } else if w > 1.3 * h {
                flat.max(LANDS)
            } else {
                LANDS
            };
            // Different plastics hardly mix.
            let set = [b, under].map(|b| self.job.materials.get(usize::from(b.filament)).unwrap_or(&GENERIC).set_temp_c);
            let holds = if (set[0] - set[1]).abs() < ALIKE_K { share * laid.bond } else { 0.0 };
            if gap < 2.0 * h {
                self.prop.add(l as u32, mid, w * long, holds);
            }
        }
    }

    /// What was wrong with the welding, layer by layer.
    fn weak(&self) -> Vec<Note> {
        let mut out: Vec<Note> = Vec::new();
        for (l, [bond, _, long]) in self.welds.iter().enumerate().filter(|(_, w)| w[2] > 0.0) {
            let missing = 1.0 - (bond / long) as f32;
            if missing < WEAK {
                continue;
            }
            match out.last_mut().filter(|n| n.layers[1] + 2 >= l as u32) {
                Some(n) => {
                    n.layers[1] = l as u32;
                    n.value = n.value.max(missing);
                }
                None => {
                    let at = self.done[l].iter().flat_map(|r| &self.beads[r.clone()]).find(|b| b.flags & STRING == 0).map_or([0.0; 3], |b| b.a);
                    out.push(Note { kind: NoteKind::Weak, at, layers: [l as u32; 2], value: missing });
                }
            }
        }
        out
    }

    /// Per layer: how well it is welded to the one below, 0 to 1.
    fn bonds(&self) -> Vec<f32> {
        self.welds.iter().map(|[bond, _, long]| if *long > 0.0 { (bond / long) as f32 } else { 1.0 }).collect()
    }

    /// All beads, sorted by layer.
    fn finish(self, plain: BeadPrint) -> BeadPrint {
        let mut beads = Vec::with_capacity(self.beads.len());
        let mut layer_starts = vec![0u32];
        for ranges in &self.done {
            beads.extend(ranges.iter().flat_map(|r| &self.beads[r.clone()]).filter(|b| b.flags & TAKEN == 0));
            layer_starts.push(beads.len() as u32);
        }
        let bonds = self.bonds();
        let mut notes = self.weak();
        notes.extend(self.trouble.finish());
        notes.extend(self.prop.note());
        if let Some(cell) = self.warm.coarser() {
            let last = self.done.len().saturating_sub(1) as u32;
            notes.push(Note { kind: NoteKind::CoarseHeat, at: [0.0; 3], layers: [0, last], value: cell });
        }
        BeadPrint { beads, layer_starts, bonds, notes, ..plain }
    }
}

/// Every path pulls in as it cools. It is fused to what is below, so only the last [`REACH`] at its ends gives way.
fn shrink(beads: &mut [Bead], strain: &[f32], strength: f32) {
    let mut from = 0;
    while from < beads.len() {
        let on = beads[from..].windows(2).take_while(|w| w[0].b == w[1].a).count();
        let to = from + on + 1;
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        let (mut sum, mut length) = (0.0, 0.0);
        for (b, e) in beads[from..to].iter().zip(&strain[from..to]) {
            for p in [b.a, b.b] {
                for k in 0..2 {
                    low[k] = low[k].min(p[k]);
                    high[k] = high[k].max(p[k]);
                }
            }
            let len = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
            sum += len * e;
            length += len;
        }
        let strain = strength * sum / length.max(1e-6);
        for b in &mut beads[from..to] {
            for p in [&mut b.a, &mut b.b] {
                for k in 0..2 {
                    p[k] -= strain * (p[k] - 0.5 * (low[k] + high[k])).clamp(-REACH, REACH);
                }
            }
        }
        from = to;
    }
}

/// Cuts a line into as few straight, evenly tapered beads as follow the looks. `each` gets the looks at both ends of every one.
fn cut(plain: &Bead, looks: &[Look], out: &mut Vec<Bead>, mut each: impl FnMut(&Look, &Look)) {
    let d = [plain.b[0] - plain.a[0], plain.b[1] - plain.a[1]];
    let len = d[0].hypot(d[1]).max(MIN_LEN);
    let side = |o: [f32; 2]| (o[1] * d[0] - o[0] * d[1]) / len;
    let point = |s: &Look| [plain.a[0] + d[0] * s.f + s.off[0], plain.a[1] + d[1] * s.f + s.off[1], s.top - 0.5 * s.height];
    let mut from = 0;
    while from + 1 < looks.len() {
        let a = &looks[from];
        let mut funnels = [
            Funnel::new(side(a.off), TOLERANCE[0]),
            Funnel::new(side(a.pull), TOLERANCE[0]),
            Funnel::new(a.width, TOLERANCE[1]),
            Funnel::new(a.top, TOLERANCE[2]),
            Funnel::new(a.height, TOLERANCE[2]),
        ];
        let mut to = from + 1;
        for (k, s) in looks.iter().enumerate().skip(from + 1) {
            let values = [side(s.off), side(s.pull), s.width, s.top, s.height];
            // Every funnel has to see every look.
            if funnels.iter_mut().zip(values).fold(true, |ok, (f, v)| f.reaches(v, s.f - a.f) & ok) {
                to = k;
            }
            if funnels.iter().any(Funnel::closed) {
                break;
            }
        }
        let b = &looks[to];
        each(a, b);
        out.push(Bead {
            a: point(a),
            b: point(b),
            width: [a.width, b.width],
            height: [a.height, b.height],
            joint: [0.0; 2],
            flags: if from == 0 { plain.flags } else { plain.flags & FIRST },
            ..*plain
        });
        from = to;
    }
}

#[cfg(test)]
mod tests {
    use layerlens_gcode::{Options, read_bytes};

    use super::*;
    use crate::config::Effects;
    use crate::run::{simulate, simulate_live};

    #[test]
    fn the_nozzle_loses_nothing_and_a_retraction_stops_it() {
        let mut tip = Tip::new(5.0, 80.0);
        let (mut fed, mut out) = (0.0, 0.0);
        for k in 0..2000 {
            let flow = if k % 500 < 250 { 5.0 } else { 1.0 };
            fed += flow * 0.002;
            out += tip.run(flow * 0.002, 0.002, 1.0);
        }
        assert!((fed - out - tip.stored).abs() < 1e-3 * fed, "{fed} fed, {out} out, {} stored", tip.stored);
        // A steady flow comes out as it goes in, and settles at the pressure that belongs to it.
        (0..500).for_each(|_| _ = tip.run(0.01, 0.002, 1.0));
        assert!((tip.run(0.01, 0.002, 1.0) - 0.01).abs() < 1e-4);
        assert!((tip.stored - tip.full).abs() < 0.06 * tip.full, "{} of {}", tip.stored, tip.full);
        // A narrow gap needs more pressure for the same flow.
        let open = tip.stored;
        (0..500).for_each(|_| _ = tip.run(0.01, 0.002, 1.5));
        assert!(tip.stored > 1.2 * open);
        // The melt was inside as long as its flow takes for the volume; a corner of 5 ms does not change that, a rest does.
        let mut warm = Tip::new(5.0, 80.0);
        (0..20_000).for_each(|_| _ = warm.run(0.02, 0.002, 1.0));
        assert!((warm.stay.mean() - 10.0).abs() < 0.3, "{}", warm.stay.mean());
        (0..5).for_each(|_| _ = warm.run(0.001, 0.001, 1.0));
        assert!((warm.stay.mean() - 10.0).abs() < 0.3, "{}", warm.stay.mean());
        warm.run(0.0, 30.0, 1.0);
        assert!(warm.stay.mean() < 3.0);
        assert_eq!(Tip { stored: -1.0, ..tip }.run(0.0, 10.0, 1.0), 0.0);
    }

    /// `layers` layers of 30 mm lines side by side, `apart` mm from each other, 0.45 mm wide and 0.2 mm high.
    fn plate(layers: usize, lines: usize, apart: f32) -> Toolpaths {
        let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S215\nM106 S255\nG1 X20 Y20 F6000\n");
        for l in 1..=layers {
            let z = l as f32 * 0.2;
            g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Inner wall\n;WIDTH:0.45\nG1 Z{z:.1} F3000\n");
            for i in 0..lines {
                let y = 20.0 + i as f32 * apart;
                g += &format!("G1 X20 Y{y} F6000\nG1 X50 Y{y} E{} F3000\n", (0.45 - ROUND * 0.2) * 0.2 * 30.0 / FILAMENT);
            }
        }
        read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses")
    }

    fn quiet() -> SimConfig {
        let effects = Effects {
            ghosting: 0.0,
            flow: 0.0,
            layer_lines: 0.0,
            top_surface: 1.0,
            seams: 0.0,
            sagging: 0.0,
            collapse: 0.0,
            stringing: 0.0,
            curling: 0.0,
            soft_walls: 0.0,
            wall_pull: 0.0,
            warping: 0.0,
            gloss: 0.0,
        };
        SimConfig { effects, method: Method::Process, ..Default::default() }
    }

    fn runs(paths: &Toolpaths, cfg: &SimConfig) -> BeadPrint {
        simulate(paths, cfg, &(), &Cancel::new()).expect("runs")
    }

    #[test]
    fn lines_that_fit_are_laid_as_planned() {
        let paths = plate(3, 6, 0.45 - ROUND * 0.2);
        let (got, plan) = (runs(&paths, &quiet()), nominal(&paths));
        assert_eq!(got.beads.len(), plan.beads.len());
        for (a, b) in got.beads.iter().zip(&plan.beads) {
            assert!((a.width[1] - b.width[1]).abs() < 0.005 && (a.height[1] - b.height[1]).abs() < 0.002, "{a:?} is not {b:?}");
            assert!((a.b[1] - b.b[1]).abs() < 0.003 && (a.b[2] - b.b[2]).abs() < 0.002, "{a:?} is not {b:?}");
        }
    }

    #[test]
    fn a_line_without_room_moves_over_and_rises() {
        let paths = plate(1, 2, 0.34);
        let print = runs(&paths, &quiet());
        let last = print.beads.last().expect("a line");
        let y = 20.34;
        assert!(last.b[1] > y + 0.01 && last.b[1] < y + 0.08, "{}", last.b[1]);
        assert!(level(last) > 0.203 && level(last) < 0.25, "{}", level(last));
        // With too much room a gap stays.
        let wide = runs(&plate(1, 2, 0.6), &quiet());
        assert!((wide.beads.last().expect("a line").b[1] - 20.6).abs() < 1e-4);
    }

    #[test]
    fn the_next_layer_fills_what_the_last_one_left() {
        // The nozzle lands a little high and low: the lines get wide where the gap is narrow.
        let paths = plate(12, 1, 1.0);
        let mut cfg = quiet();
        cfg.effects.layer_lines = 1.0;
        cfg.printer.z_wobble_mm = 0.0;
        cfg.printer.z_repeatability_mm = 0.02;
        let print = runs(&paths, &cfg);
        let mut seen = 0;
        for w in (1..12).map(|l| [print.layer(l - 1), print.layer(l)]) {
            let (below, b) = (w[0].last().expect("a line"), w[1].last().expect("a line"));
            let bottom = level(b) - b.height[1];
            assert!((bottom - level(below)).abs() < 0.006, "a gap from {} to {bottom}", level(below));
            seen += usize::from((b.height[1] - 0.2).abs() > 0.008);
            assert!((b.height[1] - 0.2).abs() < 0.004 || (b.height[1] > 0.2) == (b.width[1] < 0.45), "{b:?}");
        }
        assert!(seen > 3);
    }

    #[test]
    fn it_is_shown_as_it_grows_and_ends_as_shown() {
        let paths = plate(5, 4, 0.41);
        let mut cfg = SimConfig::default();
        cfg.effects.warping = 0.0;
        let (mut shown, mut layers) = (Vec::new(), Vec::new());
        let print = simulate_live(&paths, &cfg, &(), &Cancel::new(), &mut |now| {
            if now.complete {
                shown.extend_from_slice(now.beads);
                layers.push(now.layer);
            }
        })
        .expect("runs");
        assert_eq!(layers, [0, 1, 2, 3, 4]);
        assert_eq!(shown, print.beads);
        assert_eq!(print.beads, runs(&paths, &cfg).beads, "the same print twice");
    }

    #[test]
    fn a_surplus_ducks_until_it_is_torn_off() {
        let thin = Yields::new([0.1, 0.0], 15.0);
        let thick = Yields::new([0.02, 0.0], 15.0);
        assert!(thin.ducks > 0.5 && thick.ducks < 0.3 && Yields::new([0.0; 2], 15.0).ducks == 0.0);
        assert_eq!(left_standing(0.04, 0.5, 0.05), 0.02);
        assert_eq!(left_standing(0.06, 0.5, 0.05), 0.0);
        assert!(thin.aside(100.0, [1.0, 0.0]) == [AWAY, 0.0]);
    }

    #[test]
    fn an_end_is_free_and_a_straight_line_is_not() {
        let line = |a, b| Segment { a, b, ..plate(1, 1, 1.0).layers[0].segments[0] };
        let first = line([0.0; 2], [1.0, 0.0]);
        assert_eq!(ends(&first, None), 1.0);
        assert_eq!(ends(&first, Some(&line([5.0, 0.0], [6.0, 0.0]))), 1.0);
        assert!(ends(&first, Some(&line([1.0, 0.0], [2.0, 0.0]))) < 1e-6);
        assert!((ends(&first, Some(&line([1.0, 0.0], [1.0, 1.0]))) - 0.5).abs() < 1e-6);
        assert!((ends(&first, Some(&line([1.0, 0.0], [0.0, 0.0]))) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_wall_is_drawn_in_by_a_hot_line_beside_it() {
        // Two lines along x: the outer one at y = 20.4 after the inner one or before it, soon or later.
        let drawn = |long: f32, strength: f32, outer_first: bool| {
            let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\nG1 X20 Y20 F6000\n");
            for l in 1..=20 {
                let z = l as f32 * 0.2;
                g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;WIDTH:0.45\nG1 Z{z:.1} F3000\n");
                let mut lines = [("Inner wall", 20.0), ("Outer wall", 20.407)];
                if outer_first {
                    lines.reverse();
                }
                for (kind, y) in lines {
                    let e = (0.45 - ROUND * 0.2) * 0.2 * long / FILAMENT;
                    g += &format!(";TYPE:{kind}\nG1 X20 Y{y} F30000\nG1 X{} Y{y} E{e} F6000\n", 20.0 + long);
                }
                g += "G4 P8000\n";
            }
            let paths = read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses");
            let mut cfg = quiet();
            cfg.effects.wall_pull = strength;
            let print = runs(&paths, &cfg);
            let outer = print.layer(15).iter().filter(|b| b.feature == Feature::OuterWall as u8);
            20.407 - outer.map(|b| 0.5 * (b.a[1] + b.b[1])).fold(f32::INFINITY, f32::min)
        };
        for outer_first in [false, true] {
            let [short, long, off] = [(20.0, 1.0), (140.0, 1.0), (20.0, 0.0)].map(|(l, s)| drawn(l, s, outer_first));
            println!("outer first {outer_first}: short {short}, long {long}, off {off}");
            assert!(off.abs() < 0.002 && short > long + 0.002 && short < 0.04, "{outer_first}: {short} {long} {off}");
        }
    }

    #[test]
    fn a_late_firmware_thins_the_start_of_a_line() {
        let first = |error: f32| {
            let mut cfg = quiet();
            cfg.effects.flow = 1.0;
            cfg.printer.pressure_advance_error_s = error;
            cfg.printer.filament_drift = 0.0;
            cfg.printer.feeder_eccentricity = 0.0;
            runs(&plate(1, 1, 1.0), &cfg).beads.iter().filter(|b| b.b[0] < 25.0).map(|b| b.width[1]).fold(f32::INFINITY, f32::min)
        };
        assert!(first(0.04) < first(0.0) - 0.02, "{} and {}", first(0.04), first(0.0));
    }
}
