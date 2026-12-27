//! Laying a line as a fluid. The nozzle goes along its way in steps of a cell; in each the melt below it is followed by
//! [`Film`](crate::film::Film) over what really lies there, and pushes back on the melt in the nozzle. What the nozzle leaves
//! behind raises the part ([`Land`]) and is measured across the path ([`Trail`]): that gives the beads. No rule says where a surplus goes.

use std::collections::{HashMap, HashSet, VecDeque};

use layerlens_beads::{Bead, FALLEN, SEAM, STRING};
use layerlens_toolpath::{Feature, Segment};

use super::land::Land;
use super::trail::{self, Trail};
use super::{
    BULGES, FEELS, HITS, Hot, Laid, Look, MIN_LEN, NEUTRAL_SPEED, PER_PERIOD, Plan, ROUND, STEP, State, TAKEN, Yields, cut, left_standing, level, mix,
};
use crate::film::{Curve, Face, Film, Ground, LAYERS, Left, Push};
use crate::heat::cooling_s;
use crate::materials::MaterialProps;
use crate::melt::Melt;
use crate::nozzle::{Channel, FACE, SLOW};
use crate::plan::Planned;
use crate::trouble::{self, Curl};
use crate::watch::Watch;

/// Melt that sticks out over an edge by this much of a layer makes a floor for the next one.
const FLOOR: f32 = 0.3;
/// The pressure below the nozzle acts back on the melt in it evened out over this many cells: the grid makes it flicker.
const EVENS: f32 = 6.0;
/// A test line that long says what pressure a printer is tuned for, in bores.
const TESTS: f32 = 8.0;
/// So many times as wide as planned a line gets at most. At a sharp turn all that was pushed out of it is nearest to one point: it goes on
/// along the line instead.
const WIDEST: f32 = 2.5;
/// Over this length what a cross-section has too much is taken off the next ones, mm.
const EVENLY: f32 = 1.0;
/// At least this share of a line stays when the nozzle ploughs through it: the trace is still there.
const LEAST: f32 = 0.05;
/// A place of a line is measured once the nozzle's face has been this far away from it, mm: half a line, the edge of the window in which the
/// melt is followed, and the length over which a cross-section is taken.
const BEHIND: f32 = 0.75;

/// A place of a line where its cross-section will be looked at.
#[derive(Clone, Copy)]
struct Mark {
    /// The nozzle has been far enough away since: all its melt lies.
    left: bool,
    /// How far along the segment, and along the path, mm.
    f: f32,
    s: f32,
    off: [f32; 2],
    pull: [f32; 2],
    /// Height of the nozzle, and how far the line comes up after it has passed, mm.
    plane: f32,
    grows: f32,
}

/// A line that is laid but still below the nozzle.
struct Pending {
    plain: Bead,
    /// It goes on from the one before.
    on: bool,
    marks: Vec<Mark>,
    /// Its move, and where on it the line begins and ends, mm.
    by: usize,
    ends: [f32; 2],
    /// Height of the line as planned, and of what it lies on, mm.
    high: f32,
    /// Widest it can be, mm.
    widest: f32,
    foot: f32,
    dir: [f32; 2],
    soft: f32,
    sinks: f32,
    strain: f32,
    bond: f32,
    shines: f32,
}

/// The melt below the nozzle and all that belongs to it.
pub(super) struct Flowing {
    film: Film,
    land: Land,
    trail: Trail,
    curves: HashMap<u8, Curve>,
    /// Pressure below the nozzle on a test line with slow and with usual flow, Pa, per state, filament and height.
    tests: HashMap<(u32, u8, i32), [f32; 2]>,
    /// The channel by itself, and with the usual pressure below the nozzle.
    channel: Option<[Channel; 2]>,
    /// Plastic stored in the nozzle when the last line ended, mm³.
    rest: f32,
    /// Pressure below the nozzle now, Pa, and the force with which the melt drags the part along, N.
    gap: f32,
    drags: f32,
    pending: VecDeque<Pending>,
    /// The last cross-section of the line before, and where the path was when it ended.
    last: Option<Look>,
    tail: Option<[f32; 2]>,
    at: [f32; 2],
    plane: f32,
    grows: f32,
    left: Vec<Left>,
    /// How far the melt pushes the nozzle up, mm.
    lift: f32,
    /// Number of the first piece of a line of this layer, what the nozzle has taken from pieces since, mm³, and per bead of the layer the
    /// part of the paths it stands for, in pieces.
    layer: u32,
    /// The same for the layer below.
    below: u32,
    taken: HashMap<u32, f32>,
    whose: Vec<Whose>,
    /// Plastic that is still to be taken off the lines that follow, mm³.
    owes: f32,
}

impl Flowing {
    pub fn new(bore: f32, face: f32, cells: u32) -> Self {
        let film = Film::new(Face { bore: 0.5 * bore, flat: 0.5 * bore * face, metal_c: 0.0 }, bore / cells.max(1) as f32);
        Flowing {
            film,
            land: Land::default(),
            trail: Trail::default(),
            curves: HashMap::new(),
            tests: HashMap::new(),
            channel: None,
            rest: f32::INFINITY,
            gap: 0.0,
            drags: 0.0,
            pending: VecDeque::new(),
            last: None,
            tail: None,
            at: [0.0; 2],
            plane: 0.0,
            grows: 0.0,
            left: Vec::new(),
            lift: 0.0,
            layer: 0,
            below: 0,
            taken: HashMap::new(),
            whose: Vec::new(),
            owes: 0.0,
        }
    }

    /// The pressure below the nozzle on a straight line of `area` mm² over cold plastic, for a slow and for the usual `flow`.
    fn test(&mut self, key: (u32, u8, i32), material: &MaterialProps, c: &Channel, [high, area]: [f32; 2]) -> [f32; 2] {
        if let Some(known) = self.tests.get(&key) {
            return *known;
        }
        let curve = self.curves.entry(key.1).or_insert_with(|| Curve::new(material));
        let ground = |_: [i32; 2]| Ground { top: 0.0, temp: material.set_temp_c };
        let step = self.film.cell;
        let out = [SLOW, 1.0].map(|share| {
            let mut film = Film::new(self.film.face, step);
            film.start([0.0; 2], &ground);
            let speed = share * c.flow / area;
            let count = (TESTS * 2.0 * film.face.bore / step) as usize;
            let volume = area * step * material.swollen(c.exit_c);
            let mut sum = 0.0;
            for k in 0..count {
                let to = [(k + 1) as f32 * step, 0.0];
                let push = Push { to, height: high, dt: step / speed, speed: [speed, 0.0], volume, rings: &c.rings, deep: 9.0 };
                let feels = film.step(&push, curve, &ground, &mut |_| ());
                sum += if k >= count / 2 { feels.pressure } else { 0.0 };
            }
            sum / (count - count / 2) as f32
        });
        self.tests.insert(key, out);
        out
    }

    /// Sets the channel for the lines that follow. Gives the two for the store of melt: as warm as it is now, and as usual.
    pub fn sets(&mut self, key: (u32, u8), material: &MaterialProps, nozzle_c: f32, [now, usual]: [Channel; 2], [w, h]: [f32; 2]) -> [Channel; 2] {
        self.film.face.metal_c = nozzle_c;
        let gap = self.test((key.0, key.1, (h * 50.0).round() as i32), material, &usual, [h, (w - ROUND * h).max(0.1 * w) * h]);
        let with = [now, usual].map(|c| c.against(gap));
        self.channel = Some([now, with[0]]);
        if self.tail.is_none() {
            self.gap = gap[1];
        }
        with
    }

    /// How much harder a flow of `flow` mm³/s has it than on a test line.
    fn narrow(&self, flow: f32) -> f32 {
        let Some([alone, with]) = self.channel else { return 1.0 };
        let flow = flow.max(0.05 * alone.flow);
        ((alone.at(flow) + self.gap) / with.at(flow)).clamp(0.3, 20.0)
    }

    /// The melt that has come out of the window sets: it raises the part and belongs to the nearest place of the path.
    fn absorb(&mut self, material: &MaterialProps, high: f32, time: f32) {
        let cell = self.film.cell;
        for l in self.left.drain(..) {
            let mean = l.temps.iter().sum::<f32>() / LAYERS as f32;
            // Between set plastic on both sides it gets thinner as it cools, not narrower.
            let grown = material.swollen(mean);
            // What was melted again is as large as before once it is cold.
            let cold = l.thick / grown + l.dug * (1.0 - 1.0 / grown);
            let (top, room, above) = if l.hangs {
                (if cold > FLOOR * high { self.plane - (high - cold).max(0.0) } else { l.ground }, high * grown, 0.0)
            } else {
                (l.ground + cold + self.grows, l.room, (l.thick - l.room).max(0.0) / grown)
            };
            let area = cell * cell;
            let at = self.film.middle(l.cell);
            // Plastic stays with its line; only what the nozzle takes away or adds changes hands. What it melts off the layer below lies in
            // the new line from now on. Those further down are done, so what is taken from them is missing in the new line.
            let had = self.land.owner(l.cell);
            let mut volume = (cold - l.dug) * area;
            if l.dug > 0.0 && (self.below..self.layer).contains(&had) {
                *self.taken.entry(had).or_default() += l.dug * area;
                volume = cold * area;
            } else if volume < 0.0 && had >= self.layer {
                *self.taken.entry(had).or_default() -= volume;
                volume = 0.0;
            }
            let new = self.trail.count(&trail::Laid { at, volume, room, above: volume.max(0.0) * above / cold.max(1e-6), temps: l.temps });
            let owner = if had >= self.layer && l.dug > 0.5 * cold { had } else { new };
            self.land.set(l.cell, top, time, owner);
        }
    }

    /// The nozzle is at `to`: marks the places it is far away from. After a sharp turn it comes back by what it has just laid, so the way
    /// it has gone since says nothing.
    fn leaves(&mut self, to: [f32; 2]) {
        let reach = self.film.face.flat + BEHIND;
        for p in &mut self.pending {
            let (a, b) = (p.plain.a, p.plain.b);
            for m in p.marks.iter_mut().filter(|m| !m.left) {
                m.left = (0..2).any(|k| (mix(a[k], b[k], m.f) + m.off[k] - to[k]).abs() > reach);
            }
        }
    }

    /// The cross-sections of a line that the nozzle has left.
    fn looks(&mut self, p: &Pending, material: &MaterialProps, last: bool) -> Vec<Look> {
        let mut looks: Vec<Look> = Vec::with_capacity(p.marks.len());
        let long = (p.plain.b[0] - p.plain.a[0]).hypot(p.plain.b[1] - p.plain.a[1]);
        for (k, m) in p.marks.iter().enumerate() {
            let mut c = self.trail.section(m.s);
            // What there is too much at one place is missing at the next: nothing comes from nowhere.
            c.area = (c.area - self.owes / EVENLY).max(0.0);
            let grown = if c.area > 0.0 { material.swollen(c.temps.iter().sum::<f32>() / LAYERS as f32) } else { 1.0 };
            let room = if c.area > 0.0 { c.room.max(0.2 * p.high) } else { p.high };
            let thick = room / grown.max(1.0);
            let least = 0.5 * p.plain.width[0];
            // Surface tension lets a ridge of melt stand no higher than a half round.
            let ridge = c.area * c.above.clamp(0.0, 1.0);
            let rise = (ridge / ((c.area - ridge) / thick + ROUND * thick).max(least)).min((ridge * std::f32::consts::FRAC_2_PI).sqrt());
            let top = m.plane - (room - thick) + rise + m.grows;
            // On the plate it lies down to the plate: only its width says how near the nozzle was.
            let height = if p.foot <= 0.0 { top - p.foot } else { thick + rise };
            let wide = (c.area / height + ROUND * height).clamp(1.01 * ROUND * height, p.widest.max(height));
            let off = [m.off[0] - p.dir[1] * c.aside, m.off[1] + p.dir[0] * c.aside];
            let look = Look { f: m.f, off, pull: m.pull, top, width: wide, height };
            if k > 0 {
                let from = self.last.filter(|_| p.on && k == 1).unwrap_or(looks[k - 1]);
                // Pushed aside at a turn, a bead is longer than its piece of the way.
                let way = (m.f - p.marks[k - 1].f) * long;
                let far = [0, 1].map(|i| p.dir[i] * way + look.off[i] - from.off[i]);
                let beads = 0.5 * (from.area() + look.area()) * far[0].hypot(far[1]);
                self.owes += beads - self.trail.volume([p.marks[k - 1].s, m.s]);
            }
            looks.push(look);
        }
        if let Some(before) = self.last.filter(|_| p.on) {
            looks[0] = Look { f: 0.0, ..before };
        } else {
            self.past(&mut looks[0], p.dir, 0);
        }
        if last && let Some(end) = looks.last_mut() {
            self.past(end, p.dir, 1);
        }
        self.last = looks.last().copied();
        looks
    }

    /// Moves an end of the path to where the melt ends: a bead has a round cap, which is there anyway.
    fn past(&self, look: &mut Look, dir: [f32; 2], end: usize) {
        let w = look.width;
        let far = self.trail.spare[end] / (w * look.height).max(1e-4) - std::f32::consts::FRAC_PI_8 * w;
        let far = if end == 0 { -1.0 } else { 1.0 } * far.clamp(-BULGES * w, BULGES * w);
        look.off = [look.off[0] + dir[0] * far, look.off[1] + dir[1] * far];
    }
}

/// Which part of the paths a bead stands for, in pieces, and its share of that.
struct Whose {
    id: usize,
    way: [f32; 2],
    share: f32,
}

/// Cross-section of a bead at an end, mm².
fn area_of(b: &Bead, k: usize) -> f32 {
    (b.width[k] - ROUND * b.height[k]) * b.height[k]
}

/// A line that is being laid.
struct Way<'a> {
    segment: &'a Segment,
    p: &'a Planned,
    /// Its layer.
    layer: usize,
    dir: [f32; 2],
    long: f32,
    /// Where on the move it begins and ends, mm, and the filament per way, mm³/mm.
    ends: [f32; 2],
    per_mm: f32,
    area: f32,
    /// Height of its top, mm.
    top: f32,
    m: usize,
}

/// What a piece of a line finds and gets.
struct Piece {
    /// Height of the nozzle above the part as it gives way, mm.
    plane: f32,
    /// From when to when, s, after the start of the move.
    times: [f32; 2],
    /// Plastic, mm³ when cold.
    volume: f32,
    to: [f32; 2],
}

impl State<'_> {
    /// Lays one line, as [`State::line`] does.
    pub(super) fn flow_line(&mut self, m: usize, segment: &Segment, plain: &Bead, at: (usize, f32), plan: &Plan, watch: &mut Watch) {
        let job = self.job;
        let (mv, p) = (&job.motion.moves[m], &job.plan[m]);
        let d = [segment.b[0] - segment.a[0], segment.b[1] - segment.a[1]];
        let long = d[0].hypot(d[1]);
        let dir = [d[0] / long, d[1] / long];
        let (w, h) = (segment.width, segment.height);
        let goes_on = |t: [f32; 2]| plain.flags & SEAM == 0 && (t[0] - segment.a[0]).hypot(t[1] - segment.a[1]) < 1e-3;
        let on = self.flowing.as_ref().is_some_and(|f| f.tail.is_some_and(goes_on));
        if !on {
            self.settle(at.0, watch);
            self.scar = self.scars(plain, at.0, m);
        }
        let from = if m > 0 { job.motion.moves[m - 1].to } else { job.motion.start };
        let along = |q: [f32; 2]| ((q[0] - from[0]) * p.dir[0] + (q[1] - from[1]) * p.dir[1]).clamp(0.0, p.len);
        let per_mm = if p.len > 0.0 { mv.e.max(0.0) / p.len * super::FILAMENT * job.cfg.printer.feeds } else { 0.0 };
        let way = Way {
            segment,
            p,
            layer: at.0,
            dir,
            long,
            ends: if p.len > 0.0 { [along(segment.a), along(segment.b)] } else { [0.0; 2] },
            per_mm,
            // What the feeder brings counts, not how wide the slicer calls the line.
            area: if per_mm > 0.0 { per_mm } else { (w - ROUND * h).max(0.1 * w) * h },
            top: segment.z_top + self.steps[at.0].error,
            m,
        };
        let material = self.material(m);
        let state = job.motion.states.get(mv.state as usize);
        let fan = state.map_or(1.0, |s| s.fan);
        let flow = p.vc * way.per_mm;
        let (melt_c, _) = self.push(m, job.air.nozzle(state, material), flow, [w, h]);
        if !on {
            self.open(plain);
        }
        self.advance_heat(m, segment);
        let hot = Hot {
            melt_c,
            base_c: self.air.base(segment.z_top),
            set_c: material.set_temp_c,
            tau: cooling_s(material, w, h, fan),
            glows: super::GLOWS / (material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3),
        };
        let seam = self.seam(segment.filament, material, &hot, h);
        let late = self.gives_way(&way);
        let (marks, heat) = self.lay(&way, material, &hot, (on, at.1, late), plan);
        (self.last, self.idle) = (m, 0.0);

        let soft = ((heat - material.set_temp_c) / (melt_c - material.set_temp_c).max(1.0)).clamp(0.0, 1.0);
        let bond = self.seams.get(&seam).map_or(1.0, |s| s.bond(heat));
        if !self.hangs && at.0 > 0 {
            for (sum, v) in self.welds[at.0].iter_mut().zip([bond, heat, 1.0]) {
                *sum += f64::from(v * long);
            }
        }
        let key = (mv.state, segment.filament);
        let sinks = match self.strand.filter(|s| s.0 == key) {
            Some(s) => s.1,
            None => Melt::strand(material, melt_c, hot.base_c, self.thick, fan).sinks(),
        };
        self.strand = Some((key, sinks));
        self.scar[1] += long;
        let Some(flowing) = &mut self.flowing else { return };
        (flowing.tail, flowing.rest) = (Some(segment.b), self.tip.stored - self.pushed);
        flowing.pending.push_back(Pending {
            plain: *plain,
            on,
            marks,
            by: m,
            ends: way.ends,
            high: h,
            widest: WIDEST * w.max(way.area / h + ROUND * h),
            foot: segment.z_top - h,
            dir,
            soft,
            sinks,
            strain: (heat.min(material.set_temp_c) - hot.base_c).max(0.0) * material.expansion_per_k,
            bond,
            shines: (material.gloss - 1.0) + 0.6 * soft,
        });
        self.emit(false);
    }

    /// A path begins: what is still under pressure from before shows as a thick or a thin start.
    fn open(&mut self, plain: &Bead) {
        let rest = self.rest;
        if std::mem::take(&mut self.fresh) {
            self.tip.stored = rest;
        }
        let seams = if plain.flags & SEAM != 0 { self.job.cfg.effects.seams } else { 1.0 };
        // On the way here no more than a drop has run out of what there was at the end of the path before. What that one took is gone.
        // Pressure advance has pulled back on the way what it had pushed, so it is left out.
        let had = self.flowing.as_ref().map_or(rest, |f| f.rest + self.pushed);
        let stored = self.tip.stored.max(had.min(rest) - super::DROOLS * self.tip.full);
        self.tip.stored = rest + seams * (stored - rest);
    }

    /// How far the nozzle is off where it should be, mm: the melt drags the part along, and the belts have play.
    fn gives_way(&mut self, way: &Way) -> [f32; 2] {
        let cfg = self.job.cfg;
        let s = way.segment;
        let middle = [0.5 * (s.a[0] + s.b[0]), 0.5 * (s.a[1] + s.b[1]), s.z_top - 0.5 * s.height];
        let drags = self.flowing.as_ref().map_or(0.0, |f| f.drags);
        let gives = self.trouble.push(middle, way.layer as u32, drags, way.dir).map(|v| v * cfg.effects.layer_lines);
        for (turned, d) in self.turned.iter_mut().zip(way.dir).filter(|(_, d)| d.abs() > 0.02) {
            *turned = d.signum();
        }
        let shift = self.steps[way.layer].shift;
        [0, 1].map(|k| self.trouble.off[k] - 0.5 * cfg.effects.ghosting * cfg.printer.backlash_mm * self.turned[k] - gives[k] + shift[k])
    }

    /// Follows the nozzle along a line. Gives the places to look at it later, and how warm the plastic below was.
    fn lay(&mut self, way: &Way, material: &MaterialProps, hot: &Hot, (on, ends, late): (bool, f32, [f32; 2]), plan: &Plan) -> (Vec<Mark>, f32) {
        let (job, cfg, segment, p) = (self.job, self.job.cfg, way.segment, way.p);
        let (w, h, dir) = (segment.width, segment.height, way.dir);
        let waves = if job.ringing.is_some() { PER_PERIOD * cfg.printer.x.frequency_hz.max(cfg.printer.y.frequency_hz) / p.vc.max(1.0) } else { 0.0 };
        let n = (way.long * waves.max(1.0 / STEP)).ceil().max(1.0) as usize;
        let ds = way.long / n as f32;
        let off = |s: f32| {
            let ring = job.ringing.as_ref().map_or([0.0; 2], |r| r.offset(way.m, p.time_at(s)).map(|x| x * cfg.effects.ghosting));
            [ring[0] + late[0], ring[1] + late[1]]
        };
        let place = |f: f32, off: [f32; 2]| [0, 1].map(|k| segment.a[k] + (segment.b[k] - segment.a[k]) * f + off[k]);
        let walls = cfg.walls;
        // Infill is braced by its own crossings, and what hangs curls instead.
        let wall = matches!(segment.feature, Feature::OuterWall | Feature::InnerWall) && way.layer > 0;
        let softness = if wall { cfg.effects.soft_walls * walls.softness } else { 0.0 };
        let pulled = wall && cfg.effects.wall_pull * walls.melt_shrink > 0.0;
        self.pull = self.pull.filter(|_| pulled && on);
        let curls = cfg.effects.curling * material.expansion_per_k * (material.set_temp_c - self.air.air_c).max(0.0);
        let every = ((FEELS / ds) as usize).max(1);
        let (mut yields, mut push) = (Yields::default(), 0.0f32);
        let (mut heat, mut soft, mut bumps, mut force) = (0.0f32, 0.0f32, [0.0, f32::INFINITY], 0.0f32);

        let start = off(way.ends[0]);
        let mut s = self.begin(on, place(0.0, start), way);
        let mut marks = vec![Mark { left: false, f: 0.0, s, off: start, pull: [0.0; 2], plane: way.top, grows: 0.0 }];
        for k in 0..n {
            let (fa, fb) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let [sa, sb] = [fa, fb].map(|f| mix(way.ends[0], way.ends[1], f));
            let xy = place(0.5 * (fa + fb), marks[k].off);
            let room = self.room(xy, dir, way.top, w, h);
            self.hangs |= room.held < 0.8;
            let looks = k % every == 0 || k + 1 == n;
            if softness > 0.0 && looks {
                (yields, push) = self.softens([xy[0], xy[1], (way.top - h - 0.05).max(0.0)], room.held, material, softness);
            }
            let curl = if curls > 0.0 && way.layer > 0 { trouble::curl(room.over, room.held, [w, h], curls, soft) } else { Curl::default() };
            // The part gives way below the nozzle, which leaves more room, and comes up again.
            let springs = curl.springs.max(left_standing(room.over, yields.ducks, walls.tears_at * h));
            if room.stands[0] > (HITS * h).max(bumps[0]) {
                bumps = room.stands;
            }
            self.drag(room.loose);

            let times = [p.time_at(sa), p.time_at(sb)];
            let far = [0.5 * (fa + fb) * way.long, (1.0 - 0.5 * (fa + fb)) * way.long];
            let share = self.feed(way, [sa, sb], times);
            let volume = self.scarred(way.area * share, way.area, far, ends) * ds;
            let time = (p.t0 + f64::from(0.5 * (times[0] + times[1]))) as f32;
            let aside = yields.aside(force + push * room.over * (1.0 - yields.ducks), dir);
            let ring = off(sb);
            let off = [ring[0] - aside[0], ring[1] - aside[1]];
            let piece = Piece { plane: way.top + springs, times, volume, to: place(fb, off) };
            let warms;
            (s, force, warms) = self.flow_piece(way, &piece, material, hot, curl.grows);

            let pull = if pulled { self.pulled(looks, xy, dir, [way.top, w, h, ds], time, hot, [room.held, soft], plan) } else { 0.0 };
            marks.push(Mark {
                left: false,
                f: fb,
                s,
                off,
                pull: [-dir[1] * pull, dir[0] * pull],
                plane: self.flowing.as_ref().map_or(piece.plane, |f| f.plane),
                grows: curl.grows,
            });
            // Friction and the metal make the melt warmer than it came out.
            let warm = Hot { melt_c: hot.melt_c + warms / (volume.max(1e-6) * material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3), ..*hot };
            let below = self.warmth([xy[0], xy[1], way.top - h], way.layer, time, volume, times[1] - times[0], &warm);
            heat += below / n as f32;
            soft = ((below - hot.set_c) / (hot.melt_c - hot.set_c).max(1.0)).clamp(0.0, 1.0);
        }
        if bumps[0] > 0.0 {
            let middle = [0.5 * (segment.a[0] + segment.b[0]), 0.5 * (segment.a[1] + segment.b[1]), way.top];
            let force = self.trouble.hit(middle, way.layer as u32, bumps, 2.0 * FACE * job.hotend.bore, dir);
            self.trouble.push(middle, way.layer as u32, force, dir);
        }
        (marks, heat)
    }

    /// The share of the wanted plastic that comes out over a piece of a line: feed, pressure in the nozzle and below it.
    fn feed(&mut self, way: &Way, [sa, sb]: [f32; 2], [ta, tb]: [f32; 2]) -> f32 {
        let asked = way.per_mm * (sb - sa).abs();
        if asked <= 0.0 {
            return 1.0;
        }
        let strength = self.job.cfg.effects.flow;
        let real = 1.0 + strength * self.job.flow.feeds(way.m, 0.5 * (sa + sb), 0.0);
        let ahead = self.ask(way.per_mm * way.p.speed_at(ta)) + self.ask(way.per_mm * way.p.speed_at(tb));
        let narrow = self.flowing.as_ref().map_or(1.0, |f| f.narrow(asked / (tb - ta).max(1e-6)));
        let out = self.tip.run(asked * real + ahead, tb - ta, narrow);
        (1.0 + strength * (out / asked - 1.0)).max(0.0)
    }

    /// Sets the nozzle down where a path begins. Gives how long the path is so far, mm.
    fn begin(&mut self, on: bool, at: [f32; 2], way: &Way) -> f32 {
        let Some(mut flowing) = self.flowing.take() else { return 0.0 };
        if !on {
            let time = way.p.t0 as f32;
            flowing.trail.clear();
            flowing.trail.go(0.0, at, way.dir);
            (flowing.at, flowing.last) = (at, None);
            let (land, cell) = (&flowing.land, flowing.film.cell);
            flowing.film.start(at, &|c| self.ground(land, cell, c, [time, way.top], None));
        }
        let long = flowing.trail.long;
        self.flowing = Some(flowing);
        long
    }

    /// The part at a cell: how high, and how warm at `time`. What was just laid is warmer than what is around it.
    fn ground(&self, land: &Land, size: f32, cell: [i32; 2], [time, top]: [f32; 2], hot: Option<&Hot>) -> Ground {
        let at = cell.map(|c| (c as f32 + 0.5) * size);
        let (high, laid) = land.at(cell);
        let plate = self.plate(at);
        if high <= plate {
            return Ground { top: plate, temp: self.air.bed_c };
        }
        let around = self.warm.at([at[0], at[1], (high.min(top) - 0.05).max(0.0)]);
        let young = hot.map_or(0.0, |h| (h.melt_c - around).max(0.0) * (-(time - laid).max(0.0) / self.warm.evens(h.tau)).exp());
        Ground { top: high, temp: around + young }
    }

    /// Lets the melt flow while the nozzle goes on to `piece.to`. Gives the length of the path, mm, the force on the part along it, N, and
    /// the heat the melt got, J.
    fn flow_piece(&mut self, way: &Way, piece: &Piece, material: &MaterialProps, hot: &Hot, grows: f32) -> (f32, f32, f32) {
        let Some(mut flowing) = self.flowing.take() else { return (0.0, 0.0, 0.0) };
        let f = &mut flowing;
        let curve = f.curves.entry(way.segment.filament).or_insert_with(|| Curve::new(material)).clone();
        let rings = f.channel.map_or([[hot.melt_c, 1.0]; crate::channel::RINGS], |c| c[0].rings);
        let d = [piece.to[0] - f.at[0], piece.to[1] - f.at[1]];
        let far = d[0].hypot(d[1]);
        let count = (far / f.film.cell).ceil().max(1.0);
        let dt = ((piece.times[1] - piece.times[0]) / count).max(1e-6);
        let volume = piece.volume * material.swollen(hot.melt_c) / count;
        let dir = if far > MIN_LEN { [d[0] / far, d[1] / far] } else { way.dir };
        let (mut force, mut warms) = (0.0, 0.0);
        f.grows = grows;
        let soft = 1.0 / self.job.cfg.printer.z_stiffness_n_mm;
        for k in 1..=count as usize {
            let share = k as f32 / count;
            let to = [f.at[0] + d[0] * share, f.at[1] + d[1] * share];
            let time = (way.p.t0 + f64::from(piece.times[0] + (k as f32 - 0.5) * dt)) as f32;
            f.plane = piece.plane + f.lift;
            let push = Push {
                to,
                height: f.plane,
                dt,
                speed: [d[0] / count / dt, d[1] / count / dt],
                volume,
                rings: &rings,
                deep: (1.6 * way.segment.height).max(0.35),
            };
            let (land, left, cell) = (&f.land, &mut f.left, f.film.cell);
            let ground = |c: [i32; 2]| self.ground(land, cell, c, [time, piece.plane], Some(hot));
            let feels = f.film.step(&push, &curve, &ground, &mut |l| left.push(l));
            f.trail.go(far / count, to, dir);
            f.absorb(material, way.segment.height, time);
            f.gap += (feels.pressure - f.gap) / EVENS;
            f.lift += ((feels.force[2] * soft).clamp(0.0, way.segment.height) - f.lift) / EVENS;
            force += (feels.force[0] * dir[0] + feels.force[1] * dir[1]) / count;
            warms += feels.warms;
            self.tip.stored += feels.stuck / material.swollen(hot.melt_c);
        }
        f.leaves(piece.to);
        f.at = piece.to;
        f.drags = force.max(0.0);
        let out = (f.trail.long, f.drags, warms);
        self.flowing = Some(flowing);
        out
    }

    /// The nozzle leaves the path: all melt stays where it is.
    pub(super) fn lift(&mut self) {
        let Some(f) = &mut self.flowing else { return };
        let Some(last) = f.pending.back() else { return };
        let (by, high) = (last.by, last.high);
        let left = &mut f.left;
        f.film.end(&mut |l| left.push(l));
        let time = (self.job.plan[by].t0 + f64::from(self.job.plan[by].time)) as f32;
        let material = self.material(by);
        if let Some(f) = &mut self.flowing {
            f.absorb(material, high, time);
        }
        self.emit(true);
        if let Some(f) = &mut self.flowing {
            f.tail = None;
        }
    }

    /// Makes beads of the lines that the nozzle has left, or of all.
    fn emit(&mut self, all: bool) {
        while let Some(f) = &mut self.flowing {
            if !f.pending.front().is_some_and(|p| all || p.marks.iter().all(|m| m.left)) {
                break;
            }
            let Some(p) = f.pending.pop_front() else { break };
            let last = all && f.pending.is_empty();
            let tool = self.job.motion.states.get(self.job.motion.moves[p.by].state as usize).map_or(0, |s| s.tool as usize);
            let base = f.trail.number(0.0) as f32;
            let ways = p.marks.first().zip(p.marks.last()).map_or([base; 2], |(a, b)| [a.s, b.s].map(|s| base + s / trail::PIECE));
            let looks = f.looks(&p, self.job.materials.get(tool).unwrap_or(&crate::materials::GENERIC), last);
            self.beads_of(&p, &looks, ways);
        }
    }

    /// Cuts a line into beads.
    fn beads_of(&mut self, p: &Pending, looks: &[Look], ways: [f32; 2]) {
        let (plan, start) = (&self.job.plan[p.by], self.beads.len());
        let mut whose = Vec::new();
        cut(&p.plain, looks, &mut self.beads, |a, b| {
            whose.push([a.f, b.f].map(|f| mix(ways[0], ways[1], f)));
            let t = plan.time_at(mix(p.ends[0], p.ends[1], 0.5 * (a.f + b.f)));
            self.pulls.push([a.pull, b.pull]);
            self.laid.push(Laid { time: (plan.t0 + f64::from(t)) as f32, speed: plan.speed_at(t), by: p.by as u32, bond: p.bond });
            self.soft.push(p.soft);
            self.sinks.push(p.sinks);
            self.strain.push(p.strain);
        });
        if let Some(f) = &mut self.flowing {
            f.whose.extend((start..).zip(whose).map(|(id, way)| Whose { id, way, share: 1.0 }));
        }
        for id in start..self.beads.len() {
            let slow = (NEUTRAL_SPEED / self.laid[id - self.first].speed.max(10.0)).log2();
            self.beads[id].gloss = (128.0 * (1.0 + self.job.cfg.effects.gloss * (p.shines + 0.12 * slow)).clamp(0.3, 1.99)) as u8;
            self.map.put(id as u32, &self.beads);
        }
    }

    /// A layer is done: what the nozzle has ploughed up of its lines is taken off them, first what stands above the layer.
    pub(super) fn give_back(&mut self, high: f32) {
        let Some(f) = &mut self.flowing else { return };
        let whose = std::mem::take(&mut f.whose);
        let taken = std::mem::take(&mut f.taken);
        // The next path begins behind these pieces.
        let next = f.trail.number(f32::MAX) + 1;
        let (first, layer) = (self.first, std::mem::replace(&mut f.layer, next));
        f.below = layer;
        let mut changed = Vec::new();
        for Whose { id, way: [from, to], share } in &whose {
            let (id, from, to) = (*id, *from, *to);
            let lost: f32 = share
                * (from as u32..=to as u32)
                    .filter_map(|k| taken.get(&k).map(|v| v * ((to.min(k as f32 + 1.0) - from.max(k as f32)).clamp(0.0, 1.0))))
                    .sum::<f32>();
            let Some(b) = self.beads.get_mut(id).filter(|_| lost > 0.0) else { continue };
            let volume = 0.5 * (area_of(b, 0) + area_of(b, 1)) * (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
            let stays = (1.0 - lost / volume.max(1e-9)).max(LEAST);
            f.owes += (lost - (1.0 - stays) * volume).max(0.0);
            for k in 0..2 {
                let (w, h, left) = (b.width[k], b.height[k], area_of(b, k) * stays);
                let flat = (w - (w * w - 4.0 * ROUND * left).max(0.0).sqrt()) / (2.0 * ROUND);
                // The layer below was melted from above, this one from the side.
                let new = if id < first { flat } else { flat.max(h.min(high)) }.min(h);
                (b.width[k], b.height[k]) = (left / new + ROUND * new, new);
                if k == 0 { b.a[2] -= 0.5 * (h - new) } else { b.b[2] -= 0.5 * (h - new) }
            }
            changed.push(id);
        }
        // The next layer can still take from this one.
        f.whose = whose.into_iter().filter(|w| w.id >= first).collect();
        // Lines have no steps where their beads meet.
        for id in changed {
            if let Some([a, b]) = self.beads.get_mut(id..id + 2).and_then(|two| two.first_chunk_mut::<2>())
                && a.b[..2] == b.a[..2]
            {
                let mean = |x: f32, y: f32| 0.5 * (x + y);
                (a.width[1], a.height[1], a.b[2]) = (mean(a.width[1], b.width[0]), mean(a.height[1], b.height[0]), mean(a.b[2], b.a[2]));
                (b.width[0], b.height[0], b.a[2]) = (a.width[1], a.height[1], a.b[2]);
            }
        }
    }

    /// The falling has given the beads from `first` on other numbers: `from` says for each which one it was, counted from there.
    pub(super) fn renumber(&mut self, first: usize, beads: &[Bead], from: &[u32]) {
        let Some(f) = &mut self.flowing else { return };
        let at = f.whose.partition_point(|w| w.id < first);
        let old: HashMap<usize, Whose> = f.whose.drain(at..).map(|w| (w.id - first, w)).collect();
        let long = |b: &Bead| (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]).max(MIN_LEN);
        let mut all: HashMap<usize, f32> = HashMap::new();
        for (b, i) in beads.iter().zip(from) {
            *all.entry(*i as usize).or_default() += long(b);
        }
        f.whose.extend(beads.iter().zip(from).enumerate().filter_map(|(k, (b, i))| {
            let was = old.get(&(*i as usize))?;
            Some(Whose { id: first + k, way: was.way, share: was.share * long(b) / all[&(*i as usize)] })
        }));
    }

    /// Beads have moved: where they were and are, the height of the part follows from the beads again.
    pub(super) fn resurface(&mut self, before: &[Bead], from: usize) {
        let Some(mut flowing) = self.flowing.take() else { return };
        let same = |b: &Bead| [b.a[0], b.a[1], b.a[2], b.b[0], b.b[1], b.b[2], b.width[0], b.width[1], b.height[0], b.height[1]].map(f32::to_bits);
        let old: HashSet<_> = before.iter().map(same).collect();
        let new: HashSet<_> = self.beads[from..].iter().map(same).collect();
        let changed = before.iter().filter(|b| !new.contains(&same(b))).chain(self.beads[from..].iter().filter(|b| !old.contains(&same(b))));
        let size = flowing.film.cell;
        let mut cells = HashSet::new();
        for b in changed {
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let (long, r) = (d[0].hypot(d[1]), 0.5 * b.width[0].max(b.width[1]));
            let n = (long / r.max(size)).ceil().max(1.0);
            let wide = (r / size).ceil() as i32 + 1;
            for i in 0..=n as usize {
                let c = flowing.film.cell_of([b.a[0] + d[0] * i as f32 / n, b.a[1] + d[1] * i as f32 / n]);
                cells.extend((-wide..=wide).flat_map(|y| (-wide..=wide).map(move |x| [c[0] + x, c[1] + y])));
            }
        }
        for c in cells {
            let ((_, time), owner) = (flowing.land.at(c), flowing.land.owner(c));
            flowing.land.set(c, self.surface(flowing.film.middle(c)), time, owner);
        }
        self.flowing = Some(flowing);
    }

    /// Height of the part at a point as the beads say, mm.
    fn surface(&self, at: [f32; 2]) -> f32 {
        let ids = self.map.cells[self.map.index(at[0], at[1])];
        let tops = ids.into_iter().filter_map(|id| self.beads.get(id as usize)).filter(|b| b.flags & (TAKEN | STRING) & !FALLEN == 0);
        for b in tops {
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let square = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
            let f = (((at[0] - b.a[0]) * d[0] + (at[1] - b.a[1]) * d[1]) / square).clamp(0.0, 1.0);
            let away = (at[0] - b.a[0] - d[0] * f).hypot(at[1] - b.a[1] - d[1] * f);
            if away < 0.5 * (mix(b.width[0], b.width[1], f) - ROUND * mix(b.height[0], b.height[1], f)) {
                return level(b);
            }
        }
        f32::NEG_INFINITY
    }

    /// A body has fallen over: nothing stands where it stood.
    pub(super) fn reshape(&mut self, body: u32) {
        let Some(mut flowing) = self.flowing.take() else { return };
        if let Some(stands) = &self.trouble.stands {
            let gone = |p: [f32; 2]| stands.body_at([p[0], p[1], 0.1]) == Some(body);
            flowing.land.change(flowing.film.cell, &|p, top| if gone(p) { f32::NEG_INFINITY } else { top });
        }
        self.flowing = Some(flowing);
    }
}
