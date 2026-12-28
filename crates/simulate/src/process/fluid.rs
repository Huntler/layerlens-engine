//! Laying a line as a fluid. The nozzle goes along its way in steps of a cell; in each the melt below it is followed by
//! [`Film`](crate::film::Film) over what really lies there, and pushes back on the melt in the nozzle. What the nozzle leaves
//! behind raises the part ([`Land`]) and is measured across the path ([`Trail`]): that gives the beads. No rule says where a surplus goes.
//!
//! It goes in three steps. The lines of a few paths are planned one after the other: what the feeder and the heat do, with the pressure below
//! the nozzle that the lines before had. Then their melt is followed, in many places at once ([`stretch`]). At last the lines are
//! measured, one after the other again, and what hangs falls. A path that comes near a place where something may fall begins the next batch.

use std::collections::{HashMap, HashSet};

use layerlens_beads::{Bead, FALLEN, SEAM, STRING};
use layerlens_toolpath::{Feature, Segment};

use super::land::Land;
use super::stretch::{self, Batch, Done, Feels, Line, Path, Piece, Stretch, Travel};
use super::trail::{self, Trail};
use super::{
    BULGES, FEELS, HITS, Hot, Laid, Look, MIN_LEN, NEUTRAL_SPEED, PER_PERIOD, Plan, ROUND, STEP, State, TAKEN, Yields, cut, left_standing, level, mix,
};
use crate::film::{Curve, Face, Film, Ground, LAYERS, Push};
use crate::heat::{Air, cooling_s};
use crate::materials::MaterialProps;
use crate::melt::Melt;
use crate::nozzle::{Channel, FACE, SLOW};
use crate::plan::Planned;
use crate::trouble::{self, Curl};
use crate::watch::{Aside, Watch};

/// A test line that long says what pressure a printer is tuned for, in bores.
const TESTS: f32 = 8.0;
/// So many times as wide as planned a line gets at most. At a sharp turn all that was pushed out of it is nearest to one point: it goes on
/// along the line instead.
const WIDEST: f32 = 2.5;
/// Over this length what a cross-section has too much is taken off the next ones, mm.
const EVENLY: f32 = 1.0;
/// At least this share of a line stays when the nozzle ploughs through it: the trace is still there.
const LEAST: f32 = 0.05;
/// Pieces of lines that are planned before their melt is followed, without the longest path: that one alone would keep few cores busy. And
/// the most with it, which take about a gigabyte.
const BATCH: usize = 24_000;
const MOST: usize = 400_000;
/// Where a path hangs, something may fall within this distance, mm.
const FALLS: f32 = 4.0;
/// These places are kept so far apart, mm. A path that hangs this near to its end leaves a strand on the nozzle.
const APART: f32 = 1.0;
/// How much of what the melt did in a batch counts for what to expect of the next, against all before.
const LEARNS: f32 = 0.5;

/// A place of a line where its cross-section will be looked at.
#[derive(Clone, Copy)]
struct Mark {
    /// How far along the segment, and along the path, mm.
    f: f32,
    s: f32,
    off: [f32; 2],
    pull: [f32; 2],
    /// Height of the nozzle, and how far the line comes up after it has passed, mm.
    plane: f32,
    grows: f32,
}

/// A line that is planned but not laid.
struct Pending {
    plain: Bead,
    /// It goes on from the one before.
    on: bool,
    /// At its start, and after each of its pieces, which begin with number `from`.
    marks: Vec<Mark>,
    from: usize,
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

/// A path that is planned but not laid.
struct Route {
    /// Its first line and its first piece.
    line: usize,
    piece: usize,
    /// Where something of it may fall, and whether that is so at its end: then the nozzle takes a strand along.
    falls: Vec<[f32; 2]>,
    drags: bool,
    /// Its layer, and what the falling has to know.
    layer: usize,
    melt: [f32; 2],
    air: Air,
    long: f32,
    /// The way to it, what was to run out there, mm³, and the last move before it.
    travel: Travel,
    out: f32,
    before: usize,
}

/// What a test line depends on: the filament, the temperature of the nozzle and the usual flow, and the height and cross-section in steps.
type Test = (u8, [u32; 2], [i32; 2]);

/// The melt below the nozzle and all that belongs to it.
pub(super) struct Flowing<'a> {
    face: Face,
    cell: f32,
    land: Land,
    curves: HashMap<u8, Curve>,
    /// Pressure below the nozzle on a test line with slow and with usual flow, Pa, and the melt there, mm³.
    tests: HashMap<Test, ([f32; 2], f32)>,
    /// The channel by itself, and with the usual pressure below the nozzle.
    channel: Option<[Channel; 2]>,
    /// What the melt below the nozzle did so far, per kind of line.
    expects: HashMap<(u8, bool), Feels>,
    usual: Feels,
    /// Plastic stored in the nozzle when the last line ended, mm³.
    rest: f32,
    /// The nozzle as the last line ended, with what pressure advance had pushed in, mm³, and what the feeder did since.
    ended: Option<(super::Tip, f32)>,
    steps: Vec<[f32; 2]>,
    /// Where the path was when its last line ended.
    tail: Option<[f32; 2]>,
    /// Where the last path ended.
    left: Option<[f32; 2]>,
    /// What is planned: the lines, for the melt and for the beads, their pieces, the paths, and the stretches the paths are cut into.
    lines: Vec<Line<'a>>,
    pending: Vec<Pending>,
    pieces: Vec<Piece>,
    routes: Vec<Route>,
    stretches: Vec<Stretch>,
    /// The first piece that is in no stretch yet.
    cut: usize,
    /// The last cross-section of the line before.
    last: Option<Look>,
    /// Number of the first piece of the next path, of this layer, and of the one below.
    next: u32,
    layer: u32,
    below: u32,
    /// What the nozzle has taken from pieces since, mm³, and per bead of the layer the part of the paths it stands for, in pieces.
    taken: HashMap<u32, f32>,
    whose: Vec<Whose>,
    /// Plastic that is still to be taken off the lines that follow, mm³.
    owes: f32,
}

impl Flowing<'_> {
    pub fn new(bore: f32, face: f32, cells: u32) -> Self {
        Flowing {
            face: Face { bore: 0.5 * bore, flat: 0.5 * bore * face, metal_c: 0.0 },
            cell: bore / cells.max(1) as f32,
            land: Land::default(),
            curves: HashMap::new(),
            tests: HashMap::new(),
            channel: None,
            expects: HashMap::new(),
            usual: Feels::default(),
            rest: f32::INFINITY,
            ended: None,
            steps: Vec::new(),
            tail: None,
            left: None,
            lines: Vec::new(),
            pending: Vec::new(),
            pieces: Vec::new(),
            routes: Vec::new(),
            stretches: Vec::new(),
            cut: 0,
            last: None,
            next: 1,
            layer: 0,
            below: 0,
            taken: HashMap::new(),
            whose: Vec::new(),
            owes: 0.0,
        }
    }

    /// The pressure below the nozzle on a straight line of `area` mm² over cold plastic, for a slow and for the usual `flow`, and how much
    /// melt is there.
    fn test(&mut self, key: Test, material: &MaterialProps, c: &Channel, [high, area]: [f32; 2]) -> ([f32; 2], f32) {
        if let Some(known) = self.tests.get(&key) {
            return *known;
        }
        let curve = self.curves.entry(key.0).or_insert_with(|| Curve::new(material));
        let ground = |_: [i32; 2]| Ground { top: 0.0, temp: material.set_temp_c };
        let (step, mut holds) = (self.cell, 0.0);
        let gap = [SLOW, 1.0].map(|share| {
            let mut film = Film::new(self.face, step);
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
            holds = stretch::holds(&film, material);
            sum / (count - count / 2) as f32
        });
        let out = (gap, holds);
        self.tests.insert(key, out);
        out
    }

    /// Sets the channel for the lines that follow. Gives the two for the store of melt: as warm as it is now, and as usual.
    pub fn sets(&mut self, filament: u8, material: &MaterialProps, nozzle_c: f32, [now, usual]: [Channel; 2], [w, h]: [f32; 2]) -> [Channel; 2] {
        self.face.metal_c = nozzle_c;
        let area = (w - ROUND * h).max(0.1 * w) * h;
        let key = (filament, [nozzle_c, usual.flow].map(f32::to_bits), [h * 50.0, area * 100.0].map(|v| v.round() as i32));
        let (gap, holds) = self.test(key, material, &usual, [h, area]);
        let with = [now, usual].map(|c| c.against(gap));
        self.channel = Some([now, with[0]]);
        (self.usual.gap, self.usual.holds) = (gap[1], holds);
        with
    }

    /// What the melt below the nozzle is expected to do on a line.
    fn expect(&self, kind: (u8, bool)) -> Feels {
        self.expects.get(&kind).copied().unwrap_or(self.usual)
    }

    /// Follows the melt of all that is planned; `None` if the run was cancelled meanwhile.
    fn melts(&mut self, plate: &super::Plate, soft: f32, aside: &Aside) -> Option<(Vec<Done>, Vec<Trail>)> {
        let mut paths = Vec::with_capacity(self.routes.len());
        let mut trails = Vec::with_capacity(self.routes.len());
        for r in &self.routes {
            let trail = Trail::new(self.next, r.long);
            paths.push(Path { long: r.long, base: self.next, travel: &r.travel });
            self.next = trail.next();
            trails.push(trail);
        }
        let batch = Batch {
            land: &self.land,
            plate,
            curves: &self.curves,
            face: self.face,
            cell: self.cell,
            lines: &self.lines,
            pieces: &self.pieces,
            paths: &paths,
            stretches: &self.stretches,
            layer: self.layer,
            below: self.below,
            expects: &self.expects,
            usual: self.usual,
            soft,
            aside,
        };
        let done = stretch::lay(&batch)?;
        let (shares, over) = stretch::balance(&batch, &done);
        self.owes += over;
        for ((s, d), share) in self.stretches.iter().zip(&done).zip(&shares) {
            trails[s.path].add(&d.way, *share);
            for (k, place) in s.pieces.clone().zip(&d.places) {
                let line = self.pieces[k].line as usize;
                let p = &mut self.pending[line];
                let m = &mut p.marks[k - p.from + 1];
                (m.off, m.plane) = ([m.off[0] - place.aside[0], m.off[1] - place.aside[1]], place.plane);
            }
        }
        self.learn(&done);
        Some((done, trails))
    }

    /// Whether a path of these lines stays away from all that may still fall.
    pub fn clear<'s>(&self, lines: impl Iterator<Item = &'s Segment>) -> bool {
        let mut places = self.routes.iter().flat_map(|r| &r.falls).peekable();
        if places.peek().is_none() {
            return true;
        }
        let far = FALLS + 0.5 * APART;
        let places: HashSet<[i32; 2]> = places.map(|p| cell_of(far, *p)).collect();
        let near = |p: [f32; 2]| {
            let c = cell_of(far, p);
            (-1..=1).any(|y| (-1..=1).any(|x| places.contains(&[c[0] + x, c[1] + y])))
        };
        lines.into_iter().all(|l| !between(l.a, l.b).any(near))
    }

    /// Whether enough is planned to be laid at the same time.
    fn full(&self) -> bool {
        let all = self.pieces.len();
        let ends = self.routes.iter().skip(1).map(|r| r.piece).chain([all]);
        let longest = self.routes.iter().zip(ends).map(|(r, end)| end - r.piece).max().unwrap_or(0);
        all - longest > BATCH || all > MOST
    }

    /// Nothing is planned any more.
    fn forgets(&mut self) {
        self.routes.clear();
        self.pending.clear();
        self.stretches.clear();
        self.lines.clear();
        self.pieces.clear();
        self.cut = 0;
    }

    /// What to expect of the next lines of each kind: what those just laid did.
    fn learn(&mut self, done: &[Done]) {
        let mut sums: std::collections::BTreeMap<(u8, bool), (Feels, f32)> = Default::default();
        for (s, d) in self.stretches.iter().zip(done) {
            let (sum, long) = sums.entry(self.lines[self.pieces[s.pieces.start].line as usize].kind).or_default();
            let far = self.pieces[s.pieces.end - 1].s[1] - self.pieces[s.pieces.start].s[0];
            *long += far;
            sum.toward(&d.feels, far / long.max(1e-6));
        }
        for (kind, (mean, _)) in sums {
            match self.expects.get_mut(&kind) {
                Some(known) => known.toward(&mean, LEARNS),
                None => drop(self.expects.insert(kind, mean)),
            }
        }
    }

    /// The cross-sections of a line.
    fn looks(&mut self, trail: &Trail, p: &Pending, material: &MaterialProps, last: bool) -> Vec<Look> {
        let mut looks: Vec<Look> = Vec::with_capacity(p.marks.len());
        let long = (p.plain.b[0] - p.plain.a[0]).hypot(p.plain.b[1] - p.plain.a[1]);
        for (k, m) in p.marks.iter().enumerate() {
            let mut c = trail.section(m.s);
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
                self.owes += beads - trail.volume([p.marks[k - 1].s, m.s]);
            }
            looks.push(look);
        }
        if let Some(before) = self.last.filter(|_| p.on) {
            looks[0] = Look { f: 0.0, ..before };
        } else {
            past(trail, &mut looks[0], p.dir, 0);
        }
        if last && let Some(end) = looks.last_mut() {
            past(trail, end, p.dir, 1);
        }
        self.last = looks.last().copied();
        looks
    }
}

/// Moves an end of the path to where the melt ends: a bead has a round cap, which is there anyway.
fn past(trail: &Trail, look: &mut Look, dir: [f32; 2], end: usize) {
    let w = look.width;
    let far = trail.spare[end] / (w * look.height).max(1e-4) - std::f32::consts::FRAC_PI_8 * w;
    let far = if end == 0 { -1.0 } else { 1.0 } * far.clamp(-BULGES * w, BULGES * w);
    look.off = [look.off[0] + dir[0] * far, look.off[1] + dir[1] * far];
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

/// A line that is being planned.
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
    kind: (u8, bool),
}

impl State<'_> {
    /// Plans one line, which [`State::line`] would lay at once. `clear`: whether its path stays away from what may still fall.
    pub(super) fn flow_line(
        &mut self,
        m: usize,
        segment: &Segment,
        plain: &Bead,
        at: (usize, f32),
        (plan, clear): (&Plan, &dyn Fn(&Flowing) -> bool),
        watch: &mut Watch,
    ) {
        let job = self.job;
        let (mv, p) = (&job.motion.moves[m], &job.plan[m]);
        let d = [segment.b[0] - segment.a[0], segment.b[1] - segment.a[1]];
        let long = d[0].hypot(d[1]);
        let dir = [d[0] / long, d[1] / long];
        let (w, h) = (segment.width, segment.height);
        let goes_on = |t: [f32; 2]| plain.flags & SEAM == 0 && (t[0] - segment.a[0]).hypot(t[1] - segment.a[1]) < 1e-3;
        let on = self.flowing.as_ref().is_some_and(|f| f.tail.is_some_and(goes_on));
        if !on {
            self.ends_path();
            // What hangs falls before anything is laid near it.
            if self.flowing.as_ref().is_some_and(|f| f.full() || !clear(f)) {
                self.settle(at.0, watch);
            }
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
            kind: (segment.feature as u8, at.0 == 0),
        };
        let material = self.material(m);
        let state = job.motion.states.get(mv.state as usize);
        let fan = state.map_or(1.0, |s| s.fan);
        let flow = p.vc * way.per_mm;
        let (melt_c, _) = self.push(m, job.air.nozzle(state, material), flow, [w, h]);
        if !on {
            self.open(plain, at.0, segment.a);
        }
        self.advance_heat(m, segment);
        let mut hot = Hot {
            melt_c,
            base_c: self.air.base(segment.z_top),
            set_c: material.set_temp_c,
            tau: cooling_s(material, w, h, fan),
            glows: super::GLOWS / (material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3),
            shrinks: 0.0,
        };
        let seam = self.seam(segment.filament, material, &hot, h);
        hot.shrinks = self.shrinks(seam, segment);
        let late = self.gives_way(&way);
        let (marks, from, heat) = self.lay(&way, material, &hot, (on, at.1, late), plan);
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
        flowing.pending.push(Pending {
            plain: *plain,
            on,
            marks,
            from,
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
        if let Some(r) = flowing.routes.last_mut() {
            (r.melt, r.air) = ([self.thick, self.melt_c], self.air);
        }
        flowing.ended = Some((self.tip, self.pushed));
        flowing.steps.clear();
    }

    /// The nozzle goes on between two lines.
    pub(super) fn travels(&mut self, fed: f32, takes: f32) {
        if let Some(f) = &mut self.flowing {
            f.steps.push([fed, takes]);
        }
    }

    /// The nozzle is lifted off.
    fn ends_path(&mut self) {
        if self.flowing.as_ref().is_some_and(|f| f.tail.is_some()) {
            self.cuts(true);
        }
        if let Some(f) = &mut self.flowing {
            f.left = f.tail.take().or(f.left);
        }
    }

    /// Cuts the path in progress into stretches, each as soon as it is planned: the heat around it is that of just then.
    fn cuts(&mut self, ended: bool) {
        let warm = &self.warm;
        let Some(f) = &mut self.flowing else { return };
        let Some(first) = f.routes.last().map(|r| r.piece) else { return };
        loop {
            let by = stretch::cut_of(&f.pieces[f.cut..], &f.lines);
            let Some(to) = stretch::cut(&f.pieces[f.cut..], by, ended).map(|n| f.cut + n) else { break };
            let start = &f.pieces[f.cut];
            let (top, high) = (start.plane, f.lines[start.line as usize].high);
            // As far as the window reaches, and down to what the melt can touch.
            let far = Film::reach(f.face, f.cell) + 0.3;
            let patch = |low: [f32; 2], up: [f32; 2]| {
                warm.patch([low[0] - far, low[1] - far, (top - 2.0 * high - 0.4).max(0.0)], [up[0] + far, up[1] + far, top])
            };
            let last = ended && to == f.pieces.len();
            // Not before the one that says in what state the nozzle is there.
            let path = f.routes.len() - 1;
            let first = f.stretches.last().filter(|s| s.path == path).map_or(first, |s| s.pieces.start);
            f.stretches.push(Stretch::new(path, &f.pieces, (by, first), f.cut..to, last, &patch));
            f.cut = to;
        }
    }

    /// A path begins: what is still under pressure from before shows as a thick or a thin start.
    fn open(&mut self, plain: &Bead, layer: usize, at: [f32; 2]) {
        let (rest, now) = (self.rest, self.tip);
        let seams = if plain.flags & SEAM != 0 { self.job.cfg.effects.seams } else { 1.0 };
        let fresh = std::mem::take(&mut self.fresh);
        let (melt, air, before) = ([self.thick, self.melt_c], self.air, self.last);
        let carries = self.fall.as_ref().is_some_and(|f| f.carries());
        let Some(f) = &mut self.flowing else { return };
        // A strand on the nozzle is dropped somewhere on the way.
        let drags = f.routes.last().map_or(carries, |r| r.drags);
        let falls = f.left.filter(|_| drags).map_or(Vec::new(), |from| between(from, at).collect());
        // Before the first path there is what should be.
        let (tip, pushed) = f.ended.unwrap_or((super::Tip { stored: rest, ..now }, self.pushed));
        // Pressure advance has pulled back on the way what it had pushed, so that has not run out.
        let travel =
            Travel { tip, steps: std::mem::take(&mut f.steps), rest, fresh, seams, pulled: self.pushed - pushed, drop: super::DROOLS * now.full };
        let [stored, out] = travel.after(tip.stored);
        self.tip.stored = stored;
        f.routes.push(Route { line: f.pending.len(), piece: f.pieces.len(), falls, drags: false, layer, melt, air, long: 0.0, travel, out, before });
    }

    /// How far the nozzle is off where it should be, mm: the melt drags the part along, and the belts have play.
    fn gives_way(&mut self, way: &Way) -> [f32; 2] {
        let cfg = self.job.cfg;
        let s = way.segment;
        let middle = [0.5 * (s.a[0] + s.b[0]), 0.5 * (s.a[1] + s.b[1]), s.z_top - 0.5 * s.height];
        let drags = self.flowing.as_ref().map_or(0.0, |f| f.expect(way.kind).force);
        let gives = self.trouble.push(middle, way.layer as u32, drags, way.dir).map(|v| v * cfg.effects.layer_lines);
        for (turned, d) in self.turned.iter_mut().zip(way.dir).filter(|(_, d)| d.abs() > 0.02) {
            *turned = d.signum();
        }
        let shift = self.steps[way.layer].shift;
        [0, 1].map(|k| self.trouble.off[k] - 0.5 * cfg.effects.ghosting * cfg.printer.backlash_mm * self.turned[k] - gives[k] + shift[k])
    }

    /// Plans the pieces of a line. Gives the places to look at it later, its first piece, and how warm the plastic below was.
    fn lay(
        &mut self,
        way: &Way,
        material: &MaterialProps,
        hot: &Hot,
        (on, ends, late): (bool, f32, [f32; 2]),
        plan: &Plan,
    ) -> (Vec<Mark>, usize, f32) {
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
        let pulled = wall && cfg.pulls();
        self.pull = self.pull.filter(|_| pulled && on);
        let curls = cfg.effects.curling * material.expansion_per_k * (material.set_temp_c - self.air.air_c).max(0.0);
        let every = ((FEELS / ds) as usize).max(1);
        let (mut yields, mut push, mut hangs) = (Yields::default(), 0.0f32, None::<[f32; 2]>);
        let (mut heat, mut soft, mut bumps) = (0.0f32, 0.0f32, [0.0, f32::INFINITY]);

        let start = off(way.ends[0]);
        let (line, expects) = self.plans(way, material, hot);
        let (from, mut s) =
            self.flowing.as_ref().map_or((0, 0.0), |f| (f.pieces.len(), f.routes.last().map_or(0.0, |r| if on { r.long } else { 0.0 })));
        let mut marks = vec![Mark { f: 0.0, s, off: start, pull: [0.0; 2], plane: way.top, grows: 0.0 }];
        // How far the nozzle is expected to give way.
        let mut leans = [0.0; 2];
        // From where the line before ended.
        let mut at = self.flowing.as_ref().and_then(|f| f.pieces.last()).filter(|_| on).map_or(place(0.0, start), |p| p.to);
        for k in 0..n {
            let (fa, fb) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let [sa, sb] = [fa, fb].map(|f| mix(way.ends[0], way.ends[1], f));
            let xy = place(0.5 * (fa + fb), [marks[k].off[0] - leans[0], marks[k].off[1] - leans[1]]);
            let room = self.room(xy, dir, way.top, w, h);
            self.hangs |= room.held < 0.8;
            if room.held < 0.8 {
                hangs = Some(xy);
                if let Some(r) = self.flowing.as_mut().and_then(|f| f.routes.last_mut())
                    && r.falls.last().is_none_or(|p| (p[0] - xy[0]).hypot(p[1] - xy[1]) >= APART)
                {
                    r.falls.push(xy);
                }
            }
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
            let off = off(sb);
            let (stored, asked) = (self.tip.stored, way.per_mm * (sb - sa).abs());
            let to = place(fb, off);
            let next = s + (to[0] - at[0]).hypot(to[1] - at[1]);
            let mut piece = Piece {
                line,
                from: at,
                to,
                s: [s, next],
                long: ds,
                times,
                plane: way.top + springs,
                grows: curl.grows,
                asked,
                fed: self.feeds(way, [sa, sb], times),
                scar: self.scarring(far, ends) * way.area,
                gives: yields,
                push: push * room.over * (1.0 - yields.ducks),
                stored,
                heats: ([xy[0], xy[1], way.top - h + 0.05], [0.0; 2]),
            };
            (at, s) = (to, next);
            leans = yields.aside(if k > 0 { expects.force } else { 0.0 } + piece.push, dir);
            let volume = self.expected(&piece, &expects);
            let time = (p.t0 + f64::from(0.5 * (times[0] + times[1]))) as f32;
            let pull = if pulled { self.pulled(looks, xy, dir, [way.top, w, h, ds], time, hot, [room.held, soft], plan) } else { 0.0 };
            marks.push(Mark { f: fb, s, off, pull: [-dir[1] * pull, dir[0] * pull], plane: piece.plane, grows: curl.grows });
            // Friction and the metal make the melt warmer than it came out.
            let warm = Hot { melt_c: hot.melt_c + expects.warms, ..*hot };
            piece.heats.1[0] = self.warm.at(piece.heats.0);
            let below = self.warmth([xy[0], xy[1], way.top - h], way.layer, time, volume, times[1] - times[0], &warm);
            piece.heats.1[1] = self.warm.at(piece.heats.0);
            heat += below / n as f32;
            soft = ((below - hot.set_c) / (hot.melt_c - hot.set_c).max(1.0)).clamp(0.0, 1.0);
            if let Some(f) = &mut self.flowing {
                f.pieces.push(piece);
            }
            self.cuts(false);
        }
        if let Some(r) = self.flowing.as_mut().and_then(|f| f.routes.last_mut()) {
            (r.long, r.drags) = (s, hangs.is_some_and(|p| (p[0] - at[0]).hypot(p[1] - at[1]) < APART));
        }
        if bumps[0] > 0.0 {
            let middle = [0.5 * (segment.a[0] + segment.b[0]), 0.5 * (segment.a[1] + segment.b[1]), way.top];
            let force = self.trouble.hit(middle, way.layer as u32, bumps, 2.0 * FACE * job.hotend.bore, dir);
            self.trouble.push(middle, way.layer as u32, force, dir);
        }
        (marks, from, heat)
    }

    /// What does not change along a line: gives its number, and what the melt below the nozzle is expected to do on it.
    fn plans(&mut self, way: &Way, material: &MaterialProps, hot: &Hot) -> (u32, Feels) {
        let evens = self.warm.evens(hot.tau);
        // As it lives as long as the run, and what was given may not.
        let _ = material;
        let material = self.material(way.m);
        let Some(f) = &mut self.flowing else { return (0, Feels::default()) };
        f.curves.entry(way.segment.filament).or_insert_with(|| Curve::new(material));
        f.lines.push(Line {
            long: way.long,
            material,
            filament: way.segment.filament,
            kind: way.kind,
            metal_c: f.face.metal_c,
            melt_c: hot.melt_c,
            bed_c: self.air.bed_c,
            evens,
            channel: f.channel,
            gap: f.usual.gap,
            tip: self.tip,
            high: way.segment.height,
            area: way.area,
            dir: way.dir,
            t0: way.p.t0,
            strength: self.job.cfg.effects.flow,
        });
        (f.lines.len() as u32 - 1, f.expect(way.kind))
    }

    /// What the feeder pushes in over a piece of a line, mm³.
    fn feeds(&mut self, way: &Way, [sa, sb]: [f32; 2], [ta, tb]: [f32; 2]) -> f32 {
        let asked = way.per_mm * (sb - sa).abs();
        if asked <= 0.0 {
            return 0.0;
        }
        let real = 1.0 + self.job.cfg.effects.flow * self.job.flow.feeds(way.m, 0.5 * (sa + sb), 0.0);
        asked * real + self.ask(way.per_mm * way.p.speed_at(ta)) + self.ask(way.per_mm * way.p.speed_at(tb))
    }

    /// The plastic that is expected to come out over a piece, mm³.
    fn expected(&mut self, p: &Piece, expects: &Feels) -> f32 {
        let Some(line) = self.flowing.as_ref().and_then(|f| f.lines.last()) else { return 0.0 };
        let takes = p.times[1] - p.times[0];
        let narrow = stretch::narrow(line.channel, expects.gap, p.asked / takes.max(1e-6));
        let out = if p.asked > 0.0 { self.tip.run(p.fed, takes, narrow) } else { 0.0 };
        stretch::volume(line, p, stretch::share(line, p, out))
    }

    /// All paths that are planned are laid, and cool: they shrink, and what nothing holds falls.
    pub(super) fn flush(&mut self, watch: &mut Watch) {
        self.ends_path();
        if self.flowing.as_ref().is_none_or(|f| f.routes.is_empty()) {
            return;
        }
        let Some(mut f) = self.flowing.take() else { return };
        let laid = f.melts(&self.plate, 1.0 / self.job.cfg.printer.z_stiffness_n_mm, &watch.aside());
        watch.lie = Some(watch.done);
        let Some((done, trails)) = laid else {
            f.forgets();
            self.flowing = Some(f);
            return;
        };
        // What the nozzle really held at the end of each path runs out on the way to the next one.
        let ends: Vec<f32> = (0..f.routes.len()).filter_map(|k| f.stretches.iter().rposition(|s| s.path == k)).map(|i| done[i].ends).collect();
        for (r, end) in f.routes.iter().skip(1).zip(&ends) {
            self.oozed[r.before] += (r.travel.after(*end)[1] - r.out) / super::FILAMENT;
        }
        if let (Some((tip, _)), Some(end)) = (&mut f.ended, ends.last()) {
            let on = |stored: f32| {
                let mut tip = super::Tip { stored, ..*tip };
                let out: f32 = f.steps.iter().map(|[fed, takes]| tip.run(*fed, *takes, 1.0)).sum();
                [tip.stored, out]
            };
            let [was, is] = [on(tip.stored), on(*end)];
            self.tip.stored += is[0] - was[0];
            self.oozed[self.last] += (is[1] - was[1]) / super::FILAMENT;
            f.rest += end - tip.stored;
            tip.stored = *end;
        }
        let (routes, pending) = (std::mem::take(&mut f.routes), std::mem::take(&mut f.pending));
        let mut done = std::mem::take(&mut f.stretches).into_iter().map(|s| s.path).zip(done).peekable();
        let mut lines = pending.into_iter().enumerate().peekable();
        self.flowing = Some(f);
        for (k, (route, trail)) in routes.iter().zip(&trails).enumerate() {
            if let Some(f) = &mut self.flowing {
                while let Some((_, d)) = done.next_if(|d| d.0 == k) {
                    d.spots.iter().for_each(|s| f.land.set(s.cell, s.top, s.time, s.owner));
                    d.taken.iter().for_each(|(piece, v)| *f.taken.entry(*piece).or_default() += v);
                }
                f.last = None;
            }
            let end = routes.get(k + 1).map_or(usize::MAX, |r| r.line);
            while let Some((_, p)) = lines.next_if(|(i, _)| *i < end) {
                self.measure(trail, &p, lines.peek().is_none_or(|(i, _)| *i >= end));
            }
            self.cools(route.layer, route.melt, route.air, watch);
        }
        if let Some(f) = &mut self.flowing {
            f.forgets();
        }
    }

    /// Makes beads of a line that lies.
    fn measure(&mut self, trail: &Trail, p: &Pending, last: bool) {
        let material = self.material(p.by);
        let Some(f) = &mut self.flowing else { return };
        let base = trail.base as f32;
        let ways = p.marks.first().zip(p.marks.last()).map_or([base; 2], |(a, b)| [a.s, b.s].map(|s| base + s / trail::PIECE));
        let looks = f.looks(trail, p, material, last);
        self.beads_of(p, &looks, ways);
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
        let next = f.next;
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
        let size = flowing.cell;
        let mut cells = HashSet::new();
        for b in changed {
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let (long, r) = (d[0].hypot(d[1]), 0.5 * b.width[0].max(b.width[1]));
            let n = (long / r.max(size)).ceil().max(1.0);
            let wide = (r / size).ceil() as i32 + 1;
            for i in 0..=n as usize {
                let c = cell_of(size, [b.a[0] + d[0] * i as f32 / n, b.a[1] + d[1] * i as f32 / n]);
                cells.extend((-wide..=wide).flat_map(|y| (-wide..=wide).map(move |x| [c[0] + x, c[1] + y])));
            }
        }
        for c in cells {
            let ((_, time), owner) = (flowing.land.at(c), flowing.land.owner(c));
            flowing.land.set(c, self.surface(c.map(|c| (c as f32 + 0.5) * size)), time, owner);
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
            flowing.land.change(flowing.cell, &|p, top| if gone(p) { f32::NEG_INFINITY } else { top });
        }
        self.flowing = Some(flowing);
    }
}

/// Points on the way from one to another, no further than [`APART`] from each other.
fn between(a: [f32; 2], b: [f32; 2]) -> impl Iterator<Item = [f32; 2]> {
    let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / APART).ceil().max(1.0) as usize;
    (0..=n).map(move |k| [0, 1].map(|i| mix(a[i], b[i], k as f32 / n as f32)))
}

/// The cell of the landscape a point lies in.
fn cell_of(size: f32, p: [f32; 2]) -> [i32; 2] {
    p.map(|v| (v / size).floor() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(falls: Vec<[f32; 2]>) -> Route {
        let tip = crate::process::Tip::new(5.0, 10.0);
        let travel = Travel { tip, steps: Vec::new(), rest: 0.0, fresh: false, seams: 1.0, pulled: 0.0, drop: 0.0 };
        let air = Air { bed_c: 60.0, air_c: 25.0, nozzle_c: None };
        Route { line: 0, piece: 0, falls, drags: false, layer: 0, melt: [0.4, 200.0], air, long: 0.0, travel, out: 0.0, before: 0 }
    }

    /// The ends of a path may be far from what hangs while its middle goes right through below it.
    #[test]
    fn only_a_path_that_stays_away_from_what_may_fall_is_laid_with_it() {
        let line = |a: [f32; 2], b: [f32; 2]| Segment {
            a,
            b,
            width: 0.42,
            z_top: 0.2,
            height: 0.2,
            filament: 0,
            feature: Feature::OuterWall,
            seam_start: false,
        };
        let clear = |f: &Flowing, a, b| f.clear([line(a, b)].iter());
        let mut f = Flowing::new(0.4, 2.5, 8);
        f.routes.push(route(Vec::new()));
        assert!(clear(&f, [0.0, 0.0], [1.0, 0.0]), "nothing hangs");
        f.routes.push(route(between([0.0, 0.0], [10.0, 0.0]).collect()));
        assert!(!clear(&f, [5.0, -30.0], [5.0, 30.0]), "it goes through");
        assert!(!clear(&f, [0.0, FALLS - 0.1], [10.0, FALLS - 0.1]), "it is near");
        assert!(clear(&f, [0.0, 3.0 * FALLS], [10.0, 3.0 * FALLS]), "it is far");
    }
}
