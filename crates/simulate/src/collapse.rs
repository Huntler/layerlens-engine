//! Lines in the air. The print is followed in the order it is laid, over the plastic that is really there. Where the nozzle has
//! nothing below it to press a line onto, the line leaves it as a hot filament ([`strand`](crate::strand)), and only what happens to
//! that filament decides: it sticks to the line beside or below it, spans a gap, droops until it is cold, or falls. The next layer
//! then finds what came of it, and that, and nothing else, makes the spaghetti.
//!
//! A line that ends in the air does not come off the nozzle: the strand rides along, through travels, further lines in the
//! air and layer changes, until the nozzle presses its hot end onto something firm, a retraction draws the melt back from it, or
//! what hangs on it draws the melt at the tip out to nothing.

use std::sync::Arc;

use layerlens_beads::{Bead, BeadPrint, FALLEN, SEAM, STRING};
use layerlens_toolpath::{MachineState, Motion, move_flags};

use crate::config::SimConfig;
use crate::flow::FILAMENT;
use crate::ground::Ground;
use crate::heat::{Air, BED_REACH};
use crate::lay::Laid;
use crate::materials::{GENERIC, MaterialProps};
use crate::rng;
use crate::strand::{Flows, Hold, LONGEST, Strand, Wind, apart, mix};
use crate::surface;

/// A line is looked at this often, mm: the strands of an infill below must not slip through.
const STEP: f32 = 0.4;
/// Places across a line, in widths, that are looked at for something below.
const ACROSS: [f32; 9] = [0.0, -0.11, 0.11, -0.22, 0.22, -0.33, 0.33, -0.44, 0.44];
/// A gap this long between two firm places stays part of the line, mm: about as wide as the nozzle's face, which presses on both
/// sides of it at once (estimated).
const SPANS: f32 = 1.5;
/// What is this much further down than the strand is thick is still reached, mm: the melt is pushed out.
const REACHES: f32 = 0.05;
/// A strand that ends this much lower than it was meant to be, or this far from there, is no line of the part any more, mm.
const DROPS: f32 = 1.0;
const LOST: f32 = 3.0;
/// Length of the beads a fallen strand is drawn with, mm.
const SMOOTH: f32 = 0.35;
/// Share of the last piece that stays on the nozzle when a strand tears off, and how much it carries before it is wiped off on
/// the next firm line, mm³ (estimated).
const CLINGS: f32 = 0.5;
const DRIP: f32 = 0.1;
/// The nozzle's way between two lines is followed for at most so many steps, and a wait for so long, s.
const RIDE: usize = 3000;
const WAIT: f32 = 1.0;
/// Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`.
const ROUND: f32 = 0.2146;
/// A retraction of this much takes the pressure off the nozzle and draws the melt back into it, off what hangs there, mm³
/// (estimated: about what a direct drive holds under pressure, see [`nozzle`](crate::nozzle)).
const EMPTIES: f32 = 0.6;
/// Tag in the random hashes.
const TAG: u64 = 0xFA11;

/// A short stretch of a line as it was meant to be: its bead, and from and to, 0 to 1 along it.
#[derive(Clone, Copy)]
struct Stretch {
    bead: u32,
    f: [f32; 2],
}

fn point(b: &Bead, f: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| mix(b.a[k], b.b[k], f))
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

/// Lets everything hang and fall that nothing holds. `laid` keeps one entry per bead; the last list says which hung in the air.
pub(crate) fn apply(
    print: BeadPrint,
    laid: Vec<Laid>,
    motion: &Motion,
    materials: &[MaterialProps],
    air: &Air,
    cfg: &SimConfig,
) -> (BeadPrint, Vec<Laid>, Vec<bool>) {
    let mut falling = Falling::new(&print.beads);
    let last = print.layers.len().saturating_sub(1);
    let mut beads = Vec::with_capacity(print.beads.len());
    let mut times = Vec::with_capacity(print.beads.len());
    let mut hung = Vec::with_capacity(print.beads.len());
    let mut layer_starts = vec![0u32];
    for l in 0..print.layers.len() {
        let start = print.layer_starts[l] as usize;
        let context = Context { l: l as u32, top: print.layers[l][0], motion, materials, air, cfg, melt: None };
        let own = print.layer(l);
        let came = falling.path(own, &laid[start..], &context, &mut |_| true);
        times.extend(came.from.iter().map(|i| laid[start + *i as usize]));
        hung.extend(came.hung);
        beads.extend(came.beads);
        if let Some(like) = own.last() {
            let lies = falling.end(like, &context, l == last, &mut |_| true);
            times.extend(lies.iter().map(|_| laid[start + own.len() - 1]));
            hung.extend(lies.iter().map(|_| true));
            beads.extend(lies);
        }
        layer_starts.push(beads.len() as u32);
    }
    (BeadPrint { beads, layer_starts, ..print }, times, hung)
}

/// What hangs and falls, one layer after the other.
pub(crate) struct Falling {
    ground: Ground,
    carried: Option<Carried>,
    /// What sticks to the nozzle, mm³.
    blob: f32,
    /// How each filament flows.
    flows: Vec<Option<Arc<Flows>>>,
}

/// A strand that hangs on the nozzle between two lines.
struct Carried {
    strand: Strand,
    like: Bead,
    /// The lines it was meant to be, and which bead of the path in progress each is.
    lines: Vec<(Bead, Option<u32>)>,
    /// The move that fed it last, and how far its end is above the nozzle's height there, mm.
    by: u32,
    lift: f32,
}

/// Which layer is laid, and how.
pub(crate) struct Context<'a> {
    pub l: u32,
    /// Its top, mm.
    pub top: f32,
    pub motion: &'a Motion,
    pub materials: &'a [MaterialProps],
    pub air: &'a Air,
    pub cfg: &'a SimConfig,
    /// How thick a strand comes out of the nozzle, mm, and how warm, °C, where that is known.
    pub melt: Option<[f32; 2]>,
}

/// Asked now and then while a strand moves, with a way to get at what moves. Gives whether to go on.
pub(crate) type Look<'a> = dyn FnMut(&dyn Fn() -> Vec<Bead>) -> bool + 'a;

/// What comes of a path.
#[derive(Default)]
pub(crate) struct Came {
    pub beads: Vec<Bead>,
    /// Which of the given beads each comes from, and whether it was free filament on the way.
    pub from: Vec<u32>,
    pub hung: Vec<bool>,
}

impl Came {
    fn push(&mut self, b: Bead, from: u32, hung: bool) {
        self.beads.push(b);
        self.from.push(from);
        self.hung.push(hung);
    }
}

/// What a layer is laid on, and what comes of it.
struct Site<'a, 'b> {
    look: &'a mut Look<'b>,
    ground: &'a mut Ground,
    carried: &'a mut Option<Carried>,
    blob: &'a mut f32,
    flows: &'a mut Vec<Option<Arc<Flows>>>,
    out: Came,
}

/// Beads together with a strand that moves.
fn seen_with(out: &[Bead], strand: &Strand, like: &Bead) -> Vec<Bead> {
    let mut all = out.to_vec();
    (1..strand.nodes.len()).for_each(|i| loose(strand, i, like, &mut |b| all.push(b)));
    all
}

impl Site<'_, '_> {
    /// What sticks to the nozzle is wiped off on a firm line that begins at `at`.
    fn wipe(&mut self, line: &Bead, at: [f32; 3], from: u32) {
        if *self.blob < DRIP {
            return;
        }
        let d = (6.0 / std::f32::consts::PI * std::mem::take(self.blob)).cbrt();
        let p = [at[0], at[1], at[2].max(0.5 * d)];
        let b = Bead { a: p, b: [p[0] + 1e-3, p[1], p[2]], width: [d; 2], height: [d; 2], joint: [0.0; 2], flags: STRING | FALLEN, ..*line };
        let number = self.ground.number();
        self.ground.rod(b.a, b.b, d, number);
        self.out.push(b, from, true);
    }
}

impl Falling {
    /// Over the ground that `beads` cover.
    pub fn new(beads: &[Bead]) -> Self {
        Falling { ground: Ground::new(beads), carried: None, blob: 0.0, flows: Vec::new() }
    }

    /// Takes everything away where `gone` says so.
    pub fn clear(&mut self, gone: &dyn Fn(f32, f32) -> bool) {
        self.ground.clear(gone);
    }

    /// So much plastic, mm³, sticks to the nozzle now.
    pub fn pick(&mut self, volume: f32) {
        self.blob += volume;
    }

    /// Whether a strand hangs on the nozzle.
    pub fn carries(&self) -> bool {
        self.carried.is_some()
    }

    fn site<'a, 'b>(&'a mut self, look: &'a mut Look<'b>) -> Site<'a, 'b> {
        let Falling { ground, carried, blob, flows } = self;
        Site { look, ground, carried, blob, flows, out: Came::default() }
    }

    /// Lays the next beads, whole paths of one layer, and lets hang what nothing is below. What still hangs
    /// on the nozzle comes with a later path.
    pub fn path(&mut self, beads: &[Bead], laid: &[Laid], context: &Context, look: &mut Look) -> Came {
        let line = Line { beads, laid, c: context };
        self.ground.begin(context.l, context.top);
        let mut site = self.site(look);
        line.lay(&mut site);
        let out = site.out;
        if let Some(c) = &mut self.carried {
            c.lines.iter_mut().for_each(|l| l.1 = None);
        }
        out
    }

    /// The layer of the bead `like` ends: gives what lies of the strand on the nozzle, and after the `last` layer all of it.
    pub fn end(&mut self, like: &Bead, context: &Context, last: bool, look: &mut Look) -> Vec<Bead> {
        let beads = [*like];
        let line = Line { beads: &beads, laid: &[], c: context };
        let mut site = self.site(look);
        line.shed(&mut site);
        // The nozzle drives away at the end and takes along what hangs on nothing else.
        if last && site.carried.as_ref().is_some_and(|c| c.strand.nodes.iter().any(|n| n.hold == Hold::Fixed)) {
            line.let_go(&mut site, false, 0);
        }
        if last {
            *site.carried = None;
        }
        site.out.beads
    }
}

/// The lines of one path, and what is known about them.
struct Line<'a> {
    beads: &'a [Bead],
    laid: &'a [Laid],
    c: &'a Context<'a>,
}

impl Line<'_> {
    fn lay(&self, site: &mut Site) {
        // What hangs since the last firm place, and whether the path came from such a place.
        let mut air: Vec<Stretch> = Vec::new();
        let mut firm = false;
        let (stretches, firmly) = self.look_down(site.ground);
        for (s, firmly) in stretches.into_iter().zip(firmly) {
            let (i, b) = (s.bead as usize, &self.beads[s.bead as usize]);
            if s.f[0] == 0.0 && !self.goes_on(i) {
                self.hang(&mut air, [firm, false], site);
                firm = false;
            }
            if !firmly {
                air.push(s);
                continue;
            }
            self.hang(&mut air, [firm, true], site);
            // The nozzle presses the end of what it brought along onto the start of this line.
            let start = point(b, s.f[0]);
            if site.carried.is_some() {
                let on = self.carry(site, start, self.laid[i].by);
                self.let_go(site, on, s.bead);
            }
            self.put(&s, site);
            if !firm {
                site.wipe(b, start, s.bead);
            }
            firm = true;
        }
        self.hang(&mut air, [firm, false], site);
    }

    /// Whether bead `i` begins where the one before it ended.
    fn goes_on(&self, i: usize) -> bool {
        i > 0 && apart(self.beads[i - 1].b, self.beads[i].a) < 0.05
    }

    /// All stretches of the path in order, and whether the nozzle presses each onto something. The ground
    /// below a layer does not change while it is laid, so this can be known before.
    fn look_down(&self, ground: &Ground) -> (Vec<Stretch>, Vec<bool>) {
        let (mut all, mut firm) = (Vec::new(), Vec::new());
        // How long the gap since the last firm place is, and where it began; none at the start of a line.
        let mut gap: Option<(usize, f32)> = None;
        for (i, b) in self.beads.iter().enumerate() {
            if !self.goes_on(i) {
                gap = None;
            }
            let long = apart(b.a, b.b);
            let n = (long / STEP).ceil().max(1.0) as usize;
            for k in 0..n {
                let f = [k as f32 / n as f32, (k + 1) as f32 / n as f32];
                all.push(Stretch { bead: i as u32, f });
                firm.push(self.pressed(b, 0.5 * (f[0] + f[1]), ground));
                if !firm[firm.len() - 1] {
                    gap = gap.map(|(from, way)| (from, way + long / n as f32));
                    continue;
                }
                if let Some((from, _)) = gap.filter(|g| g.1 <= SPANS) {
                    firm[from..].fill(true);
                }
                gap = Some((firm.len(), 0.0));
            }
        }
        (all, firm)
    }

    /// Whether the nozzle has something below it that it can press the line onto.
    fn pressed(&self, b: &Bead, f: f32, ground: &Ground) -> bool {
        let (w, h) = (mix(b.width[0], b.width[1], f), mix(b.height[0], b.height[1], f));
        let p = point(b, f);
        let under = p[2] - 0.5 * h;
        // The nozzle draws the strand as thin as its plastic makes it, so that is how far down it reaches.
        let round = ((w - ROUND * h).max(0.1 * w) * h / std::f32::consts::FRAC_PI_4).sqrt();
        let closes = (round.min(self.melt(b)[0]) - h).max(0.0) + REACHES;
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]).max(1e-6);
        let below = |o: f32| under - ground.below(p[0] - d[1] / len * o * w, p[1] + d[0] / len * o * w) <= closes;
        let on = ACROSS.into_iter().filter(|o| below(*o)).count();
        on > 0 && on as f32 >= self.c.cfg.air.holds_from * ACROSS.len() as f32
    }

    /// Puts a stretch where it was meant to be, joined to the one before where both come from one bead.
    fn put(&self, s: &Stretch, site: &mut Site) {
        let whole = part(&self.beads[s.bead as usize], s.f);
        site.ground.lay(&whole);
        let of = (site.out.from.last().copied(), site.out.hung.last().copied());
        match site.out.beads.last_mut() {
            Some(o) if s.f[0] > 0.0 && of == (Some(s.bead), Some(false)) && o.b == whole.a => {
                (o.b, o.width[1], o.height[1], o.joint[1]) = (whole.b, whole.width[1], whole.height[1], whole.joint[1]);
            }
            _ => site.out.push(whole, s.bead, false),
        }
    }

    fn state(&self, by: u32) -> Option<&MachineState> {
        self.c.motion.moves.get(by as usize).and_then(|m| self.c.motion.states.get(m.state as usize))
    }

    fn material(&self, b: &Bead) -> &MaterialProps {
        self.c.materials.get(b.filament as usize).unwrap_or(&GENERIC)
    }

    /// How thick, mm, and how warm, °C, a strand comes out of the nozzle.
    fn melt(&self, b: &Bead) -> [f32; 2] {
        self.c.melt.unwrap_or_else(|| {
            let state = self.laid.first().and_then(|l| self.state(l.by));
            [b.width[0].min(b.width[1]).max(0.2), self.c.air.nozzle(state, self.material(b))]
        })
    }

    /// What the fans are set to by a move.
    fn fans(&self, by: u32) -> [f32; 3] {
        self.state(by).map_or([0.0; 3], |s| [s.fan, s.aux_fan, s.chamber_fan].map(|f| f.clamp(0.0, 1.0)))
    }

    /// Takes the strand on the nozzle along to `to`, where move `by` begins or goes on. Gives whether it still hangs there.
    fn carry(&self, site: &mut Site, to: [f32; 3], by: u32) -> bool {
        let Some(c) = site.carried.as_mut() else { return false };
        let moves = &self.c.motion.moves;
        let tool = |m: u32| self.state(m).map(|s| s.tool);
        if by < c.by || tool(by) != tool(c.by) {
            return false;
        }
        let (mut steps, mut speed, mut back) = (RIDE, 100.0, 0.0);
        let Carried { strand, like, by: was, lift, .. } = c;
        let (look, out) = (&mut *site.look, &site.out);
        let mut seen = |s: &Strand| look(&|| seen_with(&out.beads, s, like));
        for (k, m) in moves.iter().enumerate().take(by as usize).skip(*was as usize + 1) {
            back -= m.e.min(0.0) * FILAMENT;
            if back > EMPTIES {
                return false;
            }
            let next = [m.to[0], m.to[1], m.to[2] + *lift];
            let way = apart(strand.head(), next);
            if m.flags & move_flags::JUMP != 0 || m.e > 0.0 && way > 0.01 {
                return false; // homed, or printed elsewhere in the meantime
            }
            let time = if m.flags & move_flags::WAIT != 0 {
                m.feed.min(WAIT)
            } else {
                speed = m.feed.max(5.0);
                way / speed
            };
            strand.set = self.fans(k as u32);
            if !strand.ride(next, time, &mut steps, site.ground, &mut seen) {
                return false;
            }
        }
        let way = apart(strand.head(), to);
        strand.ride(to, way / speed, &mut steps, site.ground, &mut seen)
    }

    /// The strand comes off the nozzle: `held` where it is, or it falls.
    fn let_go(&self, site: &mut Site, held: bool, from: u32) {
        let Some(mut c) = site.carried.take() else { return };
        if !held {
            *site.blob += c.strand.leaves(CLINGS);
        }
        c.strand.track = self.track(c.by, held);
        {
            let (look, out, like) = (&mut *site.look, &site.out, c.like);
            c.strand.finish(held, site.ground, &mut |s: &Strand| look(&|| seen_with(&out.beads, s, &like)));
        }
        self.keep(&c, &c.strand, from, site);
    }

    /// Where the nozzle goes after move `by`, for as long as a strand is followed; what comes last is first. On its way
    /// it may be far along that move already, which matters little.
    fn track(&self, by: u32, _held: bool) -> Vec<(f32, [f32; 3], [f32; 3])> {
        let moves = &self.c.motion.moves;
        let Some(first) = moves.get(by as usize) else { return Vec::new() };
        let (mut time, mut at) = (0.0, first.to);
        let mut out = Vec::new();
        for (k, m) in moves.iter().enumerate().skip(by as usize + 1) {
            time += if m.flags & move_flags::WAIT != 0 { m.feed } else { apart(at, m.to) / m.feed.max(5.0) };
            at = m.to;
            out.push((time, at, self.fans(k as u32)));
            if time > LONGEST {
                break;
            }
        }
        out.reverse();
        out
    }

    /// The layer ends while a strand hangs on the nozzle: what of it lies stays with this layer.
    fn shed(&self, site: &mut Site) {
        let Some(mut c) = site.carried.take() else { return };
        if let Some(lies) = c.strand.shed(site.ground) {
            self.keep(&c, &lies, self.beads.len().saturating_sub(1) as u32, site);
        }
        *site.carried = Some(c);
    }

    /// A strand has come to rest: where it is about where it was meant to be it is a line of the part, elsewhere it is fallen plastic.
    fn keep(&self, c: &Carried, strand: &Strand, from: u32, site: &mut Site) {
        let layer = self.beads.first().map_or(c.like.layer, |b| b.layer);
        let like = Bead { layer, ..c.like };
        let on = &self.c.cfg.effects;
        for i in 1..strand.nodes.len() {
            let [a, b] = [&strand.nodes[i - 1], &strand.nodes[i]];
            if !b.real() {
                continue;
            }
            let line = c.lines.get(b.from as usize);
            let from = line.and_then(|l| l.1).unwrap_or(from);
            let lost = |n: &crate::strand::Node| n.plan[2] - n.p[2] > DROPS || apart(n.p, n.plan) > LOST;
            if let Some((line, _)) = line.filter(|_| on.collapse <= 0.0 || !(lost(a) || lost(b))) {
                // Without falling, what would fall stays where it was meant to be.
                let share = if lost(a) || lost(b) { 0.0 } else { on.sagging };
                site.out.push(self.line(strand, i, share, &Bead { layer, ..*line }), from, true);
                continue;
            }
            // What has left the plate is gone. Everything later makes room for all there is, so one far piece would need all memory.
            if on.collapse <= 0.0 || !(site.ground.covers(a.p) && site.ground.covers(b.p)) {
                continue;
            }
            loose(strand, i, &like, &mut |b| site.out.push(b, from, true));
        }
    }

    /// Piece `i` of a strand as a line of the part: round where it hung free, and as flat as planned where it stuck to
    /// something right below the nozzle. `share`: how much of its way down counts.
    fn line(&self, strand: &Strand, i: usize, share: f32, line: &Bead) -> Bead {
        let end = |i: usize| {
            let n = &strand.nodes[i];
            let d = strand.thickness(i);
            let area = std::f32::consts::FRAC_PI_4 * d * d;
            let pressed = if n.held_at_once() { 1.0 } else { 0.0 };
            let h = mix(d, line.height[0].min(d), pressed);
            let mut p = [0, 1, 2].map(|k| mix(n.plan[k], n.p[k], share));
            p[2] = (p[2] + 0.5 * (d - h)).max(0.5 * h);
            (p, h, area / h + ROUND * h * if h < d { 1.0 } else { 0.0 })
        };
        let ((a, ha, wa), (b, hb, wb)) = (end(i - 1), end(i));
        let round = |h: f32, w: f32| w.max(h);
        Bead { a, b, width: [round(ha, wa), round(hb, wb)], height: [ha, hb], joint: [0.0; 2], flags: line.flags & !SEAM, ..*line }
    }

    /// Feeds what hangs into the air as a filament. `firm`: a firm line comes before it, and after it.
    fn hang(&self, air: &mut Vec<Stretch>, firm: [bool; 2], site: &mut Site) {
        let Some(first) = air.first().copied() else { return };
        let line = &self.beads[first.bead as usize];
        let [d, melt_c] = self.melt(line);
        // The strand is thicker than the line is high, and its top is where the nozzle is.
        let up = |b: &Bead, f: f32| {
            let mut p = point(b, f);
            p[2] += 0.5 * (mix(b.height[0], b.height[1], f) - d);
            p
        };
        let start = up(line, first.f[0]);
        let laid = &self.laid[first.bead as usize];
        if site.carried.is_some() && (firm[0] || !self.carry(site, start, laid.by)) {
            self.let_go(site, false, first.bead);
        }
        let mut c = site.carried.take().unwrap_or_else(|| {
            let along = firm[0].then(|| [0, 1, 2].map(|k| (line.b[k] - line.a[k]) / apart(line.a, line.b).max(1e-6)));
            let seed = rng::hash(self.c.cfg.seed, TAG, u64::from(self.c.l), u64::from(first.bead));
            let flows = self.flows(line, site.flows);
            let cfg = &self.c.cfg.air;
            let wind = Wind {
                nozzle: start,
                fans: self.fans(laid.by),
                speeds: [cfg.part_fan_m_s, cfg.side_fan_m_s, cfg.chamber_fan_m_s].map(|v| 1e3 * v),
                air_c: self.c.air.air_c,
                bed_c: self.c.air.bed_c,
                reach: BED_REACH,
            };
            let mut strand = Strand::new(start, along, 0, flows, melt_c, wind, cfg.link_mm, seed);
            strand.heavy = if self.c.cfg.effects.collapse > 0.0 { self.c.cfg.effects.collapse } else { 1.0 };
            Carried { strand, like: Bead { joint: [0.0; 2], flags: STRING | FALLEN, ..*line }, lines: Vec::new(), by: laid.by, lift: 0.0 }
        });
        let area = std::f32::consts::FRAC_PI_4 * d * d;
        let mut rest = &air[..];
        while let Some(p) = rest.first() {
            let b = &self.beads[p.bead as usize];
            let long = apart(b.a, b.b);
            let n = rest.iter().take_while(|q| q.bead == p.bead && (q.f[1] - p.f[0]) * long <= c.strand.link + 1e-3).count().max(1);
            let f = [p.f[0], rest[n - 1].f[1]];
            rest = &rest[n..];
            let way = (f[1] - f[0]) * long;
            let (w, h) = (mix(b.width[0], b.width[1], f[1]), mix(b.height[0], b.height[1], f[1]));
            let laid = &self.laid[p.bead as usize];
            c.strand.set = self.fans(laid.by);
            c.strand.melt_c = melt_c;
            if c.lines.last().is_none_or(|l| l.1 != Some(p.bead)) {
                c.lines.push((*b, Some(p.bead)));
            }
            let line = c.lines.len() as u32 - 1;
            let time = way / if laid.speed > 5.0 { laid.speed } else { 50.0 };
            c.strand.feed([up(b, f[0]), up(b, f[1])], (w - ROUND * h).max(0.1 * w) * h * way, area, time, line, site.ground);
            let out = &site.out;
            if !(site.look)(&|| seen_with(&out.beads, &c.strand, &c.like)) {
                break;
            }
        }
        c.by = self.laid[air[air.len() - 1].bead as usize].by;
        c.lift = self.c.motion.moves.get(c.by as usize).map_or(0.0, |m| c.strand.head()[2] - m.to[2]);
        *site.carried = Some(c);
        if firm[1] {
            self.let_go(site, true, first.bead);
        }
        air.clear();
    }

    /// How the filament of a line flows.
    fn flows(&self, line: &Bead, known: &mut Vec<Option<Arc<Flows>>>) -> Arc<Flows> {
        let i = line.filament as usize;
        if known.len() <= i {
            known.resize(i + 1, None);
        }
        Arc::clone(known[i].get_or_insert_with(|| Arc::new(Flows::new(self.material(line)))))
    }
}

/// Piece `i` of a strand as fallen plastic: smooth and round.
fn loose(strand: &Strand, i: usize, like: &Bead, each: &mut impl FnMut(Bead)) {
    let nodes = &strand.nodes;
    if !nodes[i].real() {
        return;
    }
    let (a, b) = (nodes[i - 1].p, nodes[i].p);
    // The points next to the piece give it its curve.
    let before = if i > 1 && nodes[i - 1].tied { nodes[i - 2].p } else { a };
    let after = nodes.get(i + 1).filter(|n| n.tied).map_or(b, |n| n.p);
    let at = |f: f32| [0, 1, 2].map(|k| curve([before[k], a[k], b[k], after[k]], f));
    let (from, to) = (strand.thickness(i - 1), strand.thickness(i));
    let n = (apart(a, b) / SMOOTH).ceil().clamp(1.0, 6.0);
    for k in 0..n as usize {
        let f = [k as f32 / n, (k + 1) as f32 / n];
        rod(like, f.map(at), f.map(|f| mix(from, to, f)), &mut |mut b| {
            surface::on_plate(&mut b);
            each(b);
        });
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
