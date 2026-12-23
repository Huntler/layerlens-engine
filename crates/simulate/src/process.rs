//! The print as a process: one pass over the moves in the order the machine makes them. What a move leaves behind is
//! what the later ones find.
//!
//! - **Nozzle.** The melt between the feeder and the tip is under pressure. The feeder pushes filament in, the tip lets
//!   it out the faster the higher the pressure is (`Q ∝ P^(1/n)`, the melt thins as it is sheared), and a narrow gap
//!   below the tip holds it back. Pressure advance, retractions and waiting all act on this one store.
//! - **Deposit.** What comes out fills the room that is really there: down to the plastic below, sideways to the lines
//!   beside it. Too much of it is squeezed to the free side, up, and back into the nozzle; too little leaves a gap.
//! - **Heat.** Every spot remembers when it was last covered and how much heat went into the part around it.
//! - **Gravity.** At the end of each layer, what hangs sags or falls, and the next layer is laid on the result.
//!
//! This is a model of lines, not of the fluid inside them: each piece of line has one cross-section.

use layerlens_beads::{Bead, BeadPrint, FIRST, SEAM, STRING, join, nominal};
use layerlens_toolpath::{Cancel, Motion, Progress, Segment, Toolpaths, move_flags};

use crate::config::SimConfig;
use crate::flow::{FILAMENT, Flow};
use crate::heat::{Air, cooling_s};
use crate::lay::{Funnel, Laid};
use crate::layer_lines::{self, Step};
use crate::materials::{GENERIC, MaterialProps};
use crate::melt::Melt;
use crate::plan::Planned;
use crate::ringing::Ringing;
use crate::run::Laying;
use crate::{Error, collapse, rng, strings, surface};

/// The print is followed in steps of this length, mm.
const STEP: f32 = 0.25;
/// Looks per period of the ringing.
const PER_PERIOD: f32 = 16.0;
/// Shorter segments have no bead, as in [`nominal`].
const MIN_LEN: f32 = 1e-5;
/// Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;

/// Filament the nozzle stores per flow, s: a typical pressure advance of a direct drive (typical).
const STORE: f32 = 0.02;
/// How the pressure grows with the flow, as a power: the thinning melt and the springy filament together (estimated).
const THINS: f32 = 0.7;
/// Share of the pressure that the gap below the tip takes at its intended height (estimated). It grows with the gap's
/// inverse cube, as for a film between plates.
const FILM: f32 = 0.1;
/// Plastic too much in the nozzle when a loop starts, mm³ (estimated).
const PRIME: f32 = 0.010;
/// Of what does not fit, this share goes to the free side, up, and back into the nozzle (estimated).
const SQUEEZED: [f32; 3] = [0.5, 0.25, 0.25];
/// The melt at the tip evens out over this many line widths (estimated).
const POOL: f32 = 0.8;

/// Cell of the map of what lies where, mm.
const CELL: f32 = 0.2;
/// Cell of the heat map, mm; what share of a line's heat goes into the part, and how much slower that cools (estimated).
const WARM: f32 = 1.0;
const SOAKS: f32 = 0.12;
const SLOWER: f32 = 8.0;
/// How far in from its edge a line still shrinks against what it is fused to, mm (estimated).
const REACH: f32 = 10.0;
/// Speed at which a surface has its neutral gloss, mm/s (estimated).
const NEUTRAL_SPEED: f32 = 120.0;

/// Errors a cut may leave: sideways, in width, in height, mm.
const TOLERANCE: [f32; 3] = [0.005, 0.012, 0.004];
/// New beads after which a layer in progress is shown again.
const SHOW: usize = 4000;
/// Tag of the seams in the random hashes.
const SCAR: u64 = 0x5EA4;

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
}

/// The melt between the feeder and the tip.
#[derive(Clone, Copy, Debug)]
struct Tip {
    /// Plastic stored under pressure, mm³; below zero after a retraction.
    stored: f32,
    /// The flow of a typical line, mm³/s, and what is stored at it.
    usual: f32,
    full: f32,
}

impl Tip {
    fn new(usual: f32, store_s: f32) -> Self {
        Tip { stored: 0.0, usual, full: store_s * usual }
    }

    /// Lets `dt` seconds pass while the feeder pushes `fed` mm³ in. `narrow`: the resistance of the way out against the
    /// usual one. Gives what came out, mm³. Exact without feeding, so any `dt` is stable.
    fn run(&mut self, fed: f32, dt: f32, narrow: f32) -> f32 {
        if dt <= 0.0 {
            self.stored += fed;
            return 0.0;
        }
        let n = (dt / (0.2 * self.full / self.usual)).ceil().clamp(1.0, 64.0);
        let (fed, dt) = (fed / n, dt / n);
        let more = 1.0 / THINS - 1.0;
        let rate = more * self.usual / (self.full * narrow).powf(1.0 / THINS);
        let mut out = 0.0;
        for _ in 0..n as usize {
            self.stored += 0.5 * fed;
            if self.stored > 0.0 {
                let left = (self.stored.powf(-more) + rate * dt).powf(-1.0 / more);
                out += self.stored - left;
                self.stored = left;
            }
            self.stored += 0.5 * fed;
        }
        self.stored = self.stored.min(6.0 * self.full);
        out
    }
}

/// No bead.
const NONE: u32 = u32::MAX;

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

/// One spot of the heat map.
#[derive(Clone, Copy)]
struct Spot {
    layer: u32,
    /// When this layer covered it, and the one before.
    now: f32,
    before: f32,
    /// Heat that went into the part, K, and when that was reckoned.
    core: f32,
    at: f32,
}

/// Where the part is still warm.
struct Heat {
    low: [f32; 2],
    size: [usize; 2],
    spots: Vec<Spot>,
}

impl Heat {
    fn over(map: &Map) -> Self {
        let size = map.size.map(|n| (n as f32 * CELL / WARM) as usize + 1);
        let none = Spot { layer: NONE, now: f32::NEG_INFINITY, before: f32::NEG_INFINITY, core: 0.0, at: 0.0 };
        Heat { low: map.low, size, spots: vec![none; size[0] * size[1]] }
    }

    /// Covers a spot at `time` with `share` of a full layer that is `hot` K above what it cools to in `tau` seconds.
    /// Gives how far the plastic below still was above that.
    fn cover(&mut self, p: [f32; 2], layer: u32, time: f32, hot: f32, tau: f32, share: f32) -> f32 {
        let at = |k: usize| (((p[k] - self.low[k]) / WARM).max(0.0) as usize).min(self.size[k] - 1);
        let i = at(1) * self.size[0] + at(0);
        let s = &mut self.spots[i];
        if s.layer != layer {
            (s.layer, s.before) = (layer, s.now);
        }
        s.now = time;
        s.core *= (-(time - s.at).max(0.0) / (SLOWER * tau)).exp();
        s.at = time;
        let above = (hot * (-(time - s.before).max(0.0) / tau).exp() + s.core).min(hot);
        s.core += SOAKS * share.min(1.0) * (hot - s.core);
        above
    }
}

/// A look at a line while it is laid: how far along the segment, where its middle is, and its cross-section.
#[derive(Clone, Copy, Debug)]
struct Look {
    f: f32,
    off: [f32; 2],
    /// Top of the line, mm.
    top: f32,
    width: f32,
    height: f32,
}

/// The cross-section at the tip, which changes only as fast as the pool of melt there: sideways shift, width, the gap to
/// the plastic below and the rise above the nozzle.
type Pool = [f32; 4];

/// What the nozzle finds around it.
struct Room {
    /// Height down to the plastic below, and the share of the line's width that has any.
    gap: f32,
    held: f32,
    /// Distance to the edge of the next line on the left and on the right.
    sides: [f32; 2],
}

/// The state of the machine and the print between two moves.
struct State<'a> {
    job: &'a Job<'a>,
    steps: Vec<Step>,
    tip: Tip,
    /// Flow the feeder was last told to give, mm³/s.
    asked: f32,
    map: Map,
    heat: Heat,
    /// All beads so far. Those from `first` on belong to the layer in progress.
    beads: Vec<Bead>,
    first: usize,
    /// For each of the beads in progress: how it was laid, how soft the plastic below was, how far it would sink, and the
    /// strain it sets with.
    laid: Vec<Laid>,
    soft: Vec<f32>,
    sinks: Vec<f32>,
    strain: Vec<f32>,
    /// Something in this layer lies on air.
    hangs: bool,
    /// The end of the last line and its cross-section.
    end: Option<([f32; 2], Look, Pool)>,
    fall: Option<collapse::Falling>,
    /// Ranges of finished beads, per layer.
    done: Vec<Vec<std::ops::Range<usize>>>,
    /// What runs out of the nozzle on the way after each line, mm of filament, and the last line's move.
    oozed: Vec<f32>,
    last: usize,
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

/// Runs the whole print. `show` gets every layer as it grows.
pub(crate) fn run(job: &Job, progress: &dyn Progress, cancel: &Cancel, show: &mut dyn FnMut(Laying)) -> Result<BeadPrint, Error> {
    let plain = nominal(job.paths);
    let passes = passes(job.paths, job.motion, &plain);
    let layers = plain.layers.len();
    let mut state = State::new(job, &plain);
    let mut next = 0usize;
    let mut shown = 0usize;
    for (n, pass) in passes.iter().enumerate() {
        progress.report(&format!("PRINTING LAYER {}/{layers}", pass.layer + 1), n as f32 / passes.len() as f32);
        for (k, &[m, i, bead]) in pass.lines.iter().enumerate() {
            if k % 256 == 0 && cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let m = m as usize;
            // What the machine does between two lines: travels, retractions, waiting, purging.
            for between in next..m {
                state.pass_by(between);
            }
            next = next.max(m + 1);
            state.line(m, &job.paths.layers[pass.layer].segments[i as usize], &plain.beads[bead as usize], [pass.layer, i as usize]);
            if state.beads.len() - state.first >= shown + SHOW {
                shown = state.beads.len() - state.first;
                let nozzle = job.motion.moves[m].to;
                show(Laying { layer: pass.layer, beads: &state.beads[state.first..], complete: false, nozzle, time_s: job.plan[m].t0 });
            }
        }
        shown = 0;
        let from = state.beads.len().min(state.first);
        state.close(pass, &plain, n + 1 == passes.len());
        let m = pass.lines.last().map_or(0, |l| l[0] as usize);
        show(Laying { layer: pass.layer, beads: &state.beads[from..], complete: true, nozzle: job.motion.moves[m].to, time_s: job.plan[m].t0 });
    }
    Ok(state.finish(plain))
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
        State {
            steps: layer_lines::steps(&plain.layers, job.cfg, job.cfg.effects.layer_lines),
            tip: Tip::new(usual, STORE),
            asked: 0.0,
            heat: Heat::over(&map),
            map,
            beads: Vec::with_capacity(plain.beads.len() * 3 / 2),
            first: 0,
            laid: Vec::new(),
            soft: Vec::new(),
            sinks: Vec::new(),
            strain: Vec::new(),
            hangs: false,
            end: None,
            fall: (job.cfg.effects.collapse > 0.0).then(|| collapse::Falling::new(&plain.beads)),
            done: vec![Vec::new(); plain.layers.len()],
            oozed: vec![0.0; job.plan.len()],
            last: 0,
            strand: None,
            job,
        }
    }

    fn material(&self, m: usize) -> &'a MaterialProps {
        let tool = self.job.motion.states.get(self.job.motion.moves[m].state as usize).map_or(0, |s| s.tool as usize);
        self.job.materials.get(tool).unwrap_or(&GENERIC)
    }

    /// Tells the feeder a new flow: pressure advance pushes the difference in at once. Gives what it pushes, mm³.
    fn ask(&mut self, flow: f32) -> f32 {
        let push = STORE * (flow - self.asked);
        self.asked = flow;
        push
    }

    /// A move that lays no line.
    fn pass_by(&mut self, m: usize) {
        let (mv, p) = (&self.job.motion.moves[m], &self.job.plan[m]);
        let fed = if mv.flags & (move_flags::WAIT | move_flags::JUMP) == 0 { mv.e * FILAMENT } else { 0.0 };
        let before = m.checked_sub(1).map(|b| self.job.motion.moves[b].state);
        let tool = |s: u32| self.job.motion.states.get(s as usize).map(|s| s.tool);
        if before.is_some_and(|b| tool(b) != tool(mv.state)) {
            self.tip.stored = 0.0; // another nozzle, or one purged with another filament
        }
        let push = self.ask(0.0);
        let out = self.tip.run(fed + push, p.time, 1.0);
        if fed <= 0.0 {
            self.oozed[self.last] += out / FILAMENT; // else it is purged
        }
    }

    /// What is around the nozzle at `p`, which moves along `dir` with its tip at `top`.
    fn room(&self, p: [f32; 2], dir: [f32; 2], top: f32, w: f32, h: f32) -> Room {
        let side = [-dir[1], dir[0]];
        let closes = (1.6 * h).max(0.35);
        let (mut sum, mut held) = (0.0, 0u32);
        for o in [0.0, -0.18, 0.18, -0.36, 0.36] {
            let c = self.map.cells[self.map.index(p[0] + side[0] * o * w, p[1] + side[1] * o * w)];
            let below = c.into_iter().filter_map(|id| self.beads.get(id as usize)).map(|b| top - level(b)).find(|g| *g > 0.5 * h);
            // The plate carries the first layer.
            let gap = below.unwrap_or(top);
            if gap <= closes {
                sum += gap;
                held += 1;
            }
        }
        let gap = if held > 0 { (sum / held as f32).clamp(0.4 * h, 1.35 * h) } else { h };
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
                if len < 1e-4 || (d[0] * dir[0] + d[1] * dir[1]).abs() < 0.8 * len {
                    continue; // only a line that runs along is a side wall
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
        Room { gap, held: held as f32 / 5.0, sides }
    }

    /// Lays one line: move `m`, which makes `segment`, `plain` in the plain print. `at`: its layer and place there.
    fn line(&mut self, m: usize, segment: &Segment, plain: &Bead, at: [usize; 2]) {
        let job = self.job;
        let (mv, p, cfg) = (&job.motion.moves[m], &job.plan[m], job.cfg);
        let d = [segment.b[0] - segment.a[0], segment.b[1] - segment.a[1]];
        let len = d[0].hypot(d[1]);
        let dir = [d[0] / len, d[1] / len];
        let (w, h) = (segment.width, segment.height);
        let step = self.steps[at[0]];
        let on = self.end.filter(|(e, ..)| plain.flags & SEAM == 0 && (e[0] - segment.a[0]).hypot(e[1] - segment.a[1]) < 1e-3);
        if on.is_none() {
            let luck = (1.0 + 0.35 * rng::gauss(cfg.seed, SCAR, at[0] as u64, at[1] as u64)).max(0.0);
            // Slicers prime right, so what oozed away on the travel hardly shows.
            let prime = if plain.flags & SEAM != 0 { cfg.effects.seams * PRIME * luck } else { 0.0 };
            self.tip.stored = self.tip.stored.max(-0.2 * self.tip.full) + prime;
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
        // The firmware pushes for a nozzle that stores a little less than this one does.
        self.tip.full = self.tip.usual * (STORE + cfg.printer.pressure_advance_error_s * material.pressure_lag);
        let state = job.motion.states.get(mv.state as usize);
        let fan = state.map_or(1.0, |s| s.fan);
        let (nozzle, base) = (job.air.nozzle(state, material), job.air.base(segment.z_top));
        let tau = cooling_s(material, w, h, fan);
        let sets = (material.set_temp_c - base).max(0.0);

        let off = |s: f32| {
            let ring = job.ringing.as_ref().map_or([0.0; 2], |r| r.offset(m, p.time_at(s)).map(|x| x * cfg.effects.ghosting));
            [ring[0] + step.shift[0], ring[1] + step.shift[1]]
        };
        let top = segment.z_top + step.error;
        let mut pool: Pool = on.map_or([0.0, w, h, 0.0], |e| e.2);
        let look = |f: f32, s: f32, pool: &Pool| {
            let o = off(s);
            let height = pool[2] + pool[3];
            Look { f, off: [o[0] - dir[1] * pool[0], o[1] + dir[0] * pool[0]], top: top + pool[3], width: pool[1], height }
        };
        let mut looks = Vec::with_capacity(n + 1);
        looks.push(on.map_or_else(|| look(0.0, s0, &pool), |e| Look { f: 0.0, ..e.1 }));
        let mut heat = [0.0f32; 2];
        for k in 0..n {
            let (fa, fb) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let (sa, sb) = (mix(s0, s1, fa), mix(s0, s1, fb));
            let mid = 0.5 * (fa + fb);
            let xy = [segment.a[0] + d[0] * mid + looks[k].off[0], segment.a[1] + d[1] * mid + looks[k].off[1]];
            let room = self.room([xy[0] + dir[1] * pool[0], xy[1] - dir[0] * pool[0]], dir, top, w, h);
            self.hangs |= room.held < 0.8;

            // The nozzle: feed, pressure, flow.
            let (ta, tb) = (p.time_at(sa), p.time_at(sb));
            let asked = per_mm * (sb - sa).abs();
            let share = if asked > 0.0 {
                let real = 1.0 + cfg.effects.flow * job.flow.feeds(m, 0.5 * (sa + sb), 0.0);
                let push = self.ask(per_mm * p.speed_at(ta)) + self.ask(per_mm * p.speed_at(tb));
                let film = (h / room.gap).powi(3).min(8.0);
                let out = self.tip.run(asked * real + push, tb - ta, (1.0 + FILM * film) / (1.0 + FILM));
                (1.0 + cfg.effects.flow * (out / asked - 1.0)).clamp(0.15, 2.0)
            } else {
                1.0
            };

            // The deposit: as wide as the plastic needs in the gap, and only where there is room.
            let plastic = area * share;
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
            let target = [0.5 * (x[0] - x[1]), x[0] + x[1], room.gap, rise];
            for (now, to) in pool.iter_mut().zip(target) {
                *now += (to - *now) * follows;
            }
            looks.push(look(fb, sb, &pool));

            let time = (p.t0 + f64::from(0.5 * (ta + tb))) as f32;
            let above = self.heat.cover(xy, at[0] as u32, time, nozzle - base, tau, plastic * ds / (WARM * WARM * h));
            heat[0] += above / n as f32;
            heat[1] += above.min(sets) / n as f32;
        }
        self.last = m;

        // Cut into beads.
        let soft = ((base + heat[0] - material.set_temp_c) / (nozzle - material.set_temp_c).max(1.0)).clamp(0.0, 1.0);
        let key = (mv.state, segment.filament);
        let sinks = match self.strand.filter(|s| s.0 == key) {
            Some(s) => s.1,
            None => Melt::strand(material, nozzle, base, collapse::strand(plain), fan).sinks(),
        };
        self.strand = Some((key, sinks));
        let start = self.beads.len();
        cut(plain, &looks, &mut self.beads, |f| {
            let t = p.time_at(mix(s0, s1, f));
            let speed = p.speed_at(t);
            self.laid.push(Laid { time: (p.t0 + f64::from(t)) as f32, speed, by: m as u32 });
            self.soft.push(soft);
            self.sinks.push(sinks);
            self.strain.push(heat[1] * material.expansion_per_k);
        });
        for id in start..self.beads.len() {
            let slow = (NEUTRAL_SPEED / self.laid[id - self.first].speed.max(10.0)).log2();
            let change = (material.gloss - 1.0) + 0.12 * slow + 0.6 * soft;
            self.beads[id].gloss = (128.0 * (1.0 + cfg.effects.gloss * change).clamp(0.3, 1.99)) as u8;
            self.map.put(id as u32, &self.beads);
        }
        self.end = looks.last().map(|l| (segment.b, *l, pool));
    }

    /// The layer has cooled: it shrinks, and what hangs sags or falls. Then it is what the next layer is laid on.
    fn close(&mut self, pass: &Pass, plain: &BeadPrint, end: bool) {
        let (job, l) = (self.job, pass.layer);
        self.end = None;
        let before = self.beads.split_off(self.first);
        let mut beads = before.clone();
        shrink(&mut beads, &self.strain, job.cfg.effects.layer_lines);
        join(&mut beads);
        let mut moved = false;
        if let Some(fall) = &mut self.fall {
            let count = beads.len();
            let (fell, laid, from) = fall.layer(&beads, &self.laid, l as u32, job.motion, job.materials, &job.air, job.cfg, end);
            moved = fell.len() != count || fall.carries() || fell.iter().any(|b| b.flags & STRING != 0);
            self.soft = from.iter().map(|i| self.soft[*i as usize]).collect();
            self.sinks = from.iter().map(|i| self.sinks[*i as usize]).collect();
            (beads, self.laid) = (fell, laid);
        }
        if self.hangs && job.cfg.effects.sagging > 0.0 {
            let below = |k: usize| self.done[k].iter().flat_map(|r| self.beads[r.clone()].iter().copied()).collect::<Vec<Bead>>();
            if let Some(sunk) = surface::sag_layer(&beads, l, &plain.layers, &below, (&self.soft, &self.sinks), job.cfg) {
                beads = sunk;
                moved = true;
            }
        }
        if moved {
            let first = self.first as u32;
            before.iter().for_each(|b| self.map.take(first, b));
        }
        self.beads.append(&mut beads);
        if moved {
            for id in self.first..self.beads.len() {
                self.map.put(id as u32, &self.beads);
            }
        }
        self.done[l].push(self.first..self.beads.len());
        if pass.last && job.cfg.effects.stringing > 0.0 {
            let layer: Vec<Bead> = self.done[l].iter().flat_map(|r| self.beads[r.clone()].iter().copied()).collect();
            let from = self.beads.len();
            let rest = |m: usize| self.oozed[m];
            self.beads.extend(strings::layer(&layer, l, plain.layers[l], job.motion, job.plan, &rest, job.materials, &job.air, job.cfg));
            self.done[l].push(from..self.beads.len());
        }
        self.first = self.beads.len();
        self.laid.clear();
        self.soft.clear();
        self.sinks.clear();
        self.strain.clear();
        self.hangs = false;
    }

    /// All beads, sorted by layer.
    fn finish(self, plain: BeadPrint) -> BeadPrint {
        let mut beads = Vec::with_capacity(self.beads.len());
        let mut layer_starts = vec![0u32];
        for ranges in &self.done {
            ranges.iter().for_each(|r| beads.extend_from_slice(&self.beads[r.clone()]));
            layer_starts.push(beads.len() as u32);
        }
        BeadPrint { beads, layer_starts, ..plain }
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

/// Cuts a line into as few straight, evenly tapered beads as follow the looks. `each` gets the middle of every one.
fn cut(plain: &Bead, looks: &[Look], out: &mut Vec<Bead>, mut each: impl FnMut(f32)) {
    let d = [plain.b[0] - plain.a[0], plain.b[1] - plain.a[1]];
    let len = d[0].hypot(d[1]).max(MIN_LEN);
    let side = |o: [f32; 2]| (o[1] * d[0] - o[0] * d[1]) / len;
    let point = |s: &Look| [plain.a[0] + d[0] * s.f + s.off[0], plain.a[1] + d[1] * s.f + s.off[1], s.top - 0.5 * s.height];
    let mut from = 0;
    while from + 1 < looks.len() {
        let a = &looks[from];
        let mut funnels = [
            Funnel::new(side(a.off), TOLERANCE[0]),
            Funnel::new(a.width, TOLERANCE[1]),
            Funnel::new(a.top, TOLERANCE[2]),
            Funnel::new(a.height, TOLERANCE[2]),
        ];
        let mut to = from + 1;
        for (k, s) in looks.iter().enumerate().skip(from + 1) {
            let values = [side(s.off), s.width, s.top, s.height];
            // Every funnel has to see every look.
            if funnels.iter_mut().zip(values).fold(true, |ok, (f, v)| f.reaches(v, s.f - a.f) & ok) {
                to = k;
            }
            if funnels.iter().any(Funnel::closed) {
                break;
            }
        }
        let b = &looks[to];
        each(0.5 * (a.f + b.f));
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
        let mut tip = Tip::new(5.0, STORE);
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
            warping: 0.0,
            gloss: 0.0,
        };
        SimConfig { effects, ..Default::default() }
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
