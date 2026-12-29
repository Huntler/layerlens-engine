//! Pieces of paths that are laid at the same time. How the melt flows below the nozzle takes nearly all of the time, so the paths are cut
//! into stretches of a few millimetres, longer ones in long lines. A stretch needs what the nozzle left beside it before, and the state of the nozzle where it begins.
//!
//! - **What lies there.** A stretch waits for the earlier ones close to it, and sees the part with just their plastic on it. Whatever
//!   else is done by then it does not look at, so the result does not depend on the number of threads.
//! - **The nozzle.** If a stretch has to wait for the one before it on its path anyway, or can without holding up the batch, it just goes on
//!   from there ([`joins`]). That is exact, and nothing is laid twice. Any other in the
//!   middle of a path begins some way early, with the pressure that those beside it had, and with as much more melt in the nozzle than planned.
//!   Over that way the melt below the nozzle forgets how it began, and what was laid on it is thrown away.
//!   Where the one before turns out to have had another pressure there, all of the batch is laid once more, now from what it had, for as
//!   long as that helps.
//! - **The books.** Where two stretches meet, the one hands over a little more or less melt than the other has. The difference is
//!   taken off what the second one lays. Between two paths it goes through the travel first ([`Travel`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use layerlens_toolpath::Feature;
use rayon::prelude::*;

use super::land::Land;
use super::trail::{self, PIECE, Way};
use super::{MIN_LEN, Plate, Tip};
use crate::channel::RINGS;
use crate::film::{Curve, Face, Film, Ground, LAYERS, Left, Push};
use crate::materials::MaterialProps;
use crate::nozzle::Channel;
use crate::thermal::Patch;
use crate::watch::Aside;

/// Length of a stretch, mm, and how much earlier it begins.
const SHORT: Cut = Cut { long: 4.0, early: 1.5, wrong: 0.03 };
/// The same in long lines, and from which length on a line is one, mm. In fields of them the lines swing: one with too much leaves too little
/// room for the next. A wrong start only fades over a few millimetres there, and laying all again does not mend it.
const LONG: Cut = Cut { long: 8.0, early: 5.0, wrong: 0.06 };
const FIELD: f32 = 20.0;
/// The same for walls. Few of them lie side by side, so they hardly swing, and long stretches smooth the lumps at their ends.
const WALL: f32 = 30.0;
/// Plastic further away than this, mm, does not matter to a line: beyond the nozzle's face and half a line.
const NEAR: f32 = 1.2;
/// Melt that sticks out over an edge by this much of a layer makes a floor for the next one.
const FLOOR: f32 = 0.3;
/// A step of the nozzle is at most a cell long, and in the lines of large fields so many: two steps for a piece in place of three. Anywhere
/// else it would show: seams get flat and thin walls lumpy.
const STRIDE: f32 = 1.3;
/// The pressure below the nozzle acts back on the melt in it evened out over this many cells: the grid makes it flicker.
const EVENS: f32 = 6.0;
/// The push of the melt and of the wall moves the nozzle aside by no more than this, mm.
const ASIDE: f32 = 0.3;
/// A batch is laid at most so often, and no more once a time leaves more than this share of what was wrong.
const TIMES: usize = 6;
const HELPS: f32 = 0.75;
/// Less than this share of a change at the start of a stretch is not reckoned with where it takes over: the start would jump.
const LASTS: f32 = 0.3;
/// So many stretches of a batch are laid at the same time, if there are that many. Not what the computer has, or the result would depend on it.
const CORES: usize = 24;
/// In so many steps the room below a nozzle that is set down in the middle of a path is filled.
const FILLS: usize = 8;
/// Of what a stretch lays at most this share is taken away or added to balance the books.
const MOST: f32 = 0.5;

/// What the melt below the nozzle does.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Feels {
    /// Pressure, Pa.
    pub gap: f32,
    /// How far it pushes the nozzle up, mm.
    pub lift: f32,
    /// Force on the part along the line, N.
    pub force: f32,
    /// How much warmer friction and the metal make it, K.
    pub warms: f32,
    /// How much of it there is, mm³ once it is cold.
    pub holds: f32,
}

impl Feels {
    /// Goes a `share` of the way to others.
    pub fn toward(&mut self, to: &Feels, share: f32) {
        let forces = [(&mut self.gap, to.gap), (&mut self.lift, to.lift), (&mut self.force, to.force)];
        let melt = [(&mut self.warms, to.warms), (&mut self.holds, to.holds)];
        forces.into_iter().chain(melt).for_each(|(now, to)| *now += (to - *now) * share);
    }
}

/// What does not change along a line.
pub(super) struct Line<'a> {
    /// How long it is, mm.
    pub long: f32,
    pub material: &'a MaterialProps,
    pub filament: u8,
    /// The kind of line, for what to expect of the next ones.
    pub kind: (u8, bool),
    pub metal_c: f32,
    pub melt_c: f32,
    pub bed_c: f32,
    /// How soon it is as warm as what is around it, s.
    pub evens: f32,
    /// The hot end by itself, and with the usual pressure below the nozzle.
    pub channel: Option<[Channel; 2]>,
    /// The usual pressure below the nozzle, Pa.
    pub gap: f32,
    pub tip: Tip,
    pub high: f32,
    /// Planned cross-section, mm².
    pub area: f32,
    pub dir: [f32; 2],
    /// When its move begins, s.
    pub t0: f64,
    /// Strength of the effect of the flow.
    pub strength: f32,
}

impl Line<'_> {
    fn is_wall(&self) -> bool {
        [Feature::OuterWall, Feature::InnerWall].map(|f| f as u8).contains(&self.kind.0)
    }

    /// Whether it is to be cut as a long one.
    fn is_long(&self) -> bool {
        self.long >= if self.is_wall() { WALL } else { FIELD }
    }

    /// The longest step of the nozzle on it, in cells.
    fn stride(&self) -> f32 {
        if self.is_long() && !self.is_wall() { STRIDE } else { 1.0 }
    }

    /// How deep the melt can reach below the nozzle, mm.
    fn deep(&self) -> f32 {
        (1.6 * self.high).max(0.35)
    }
}

/// A small piece of a line.
#[derive(Clone, Copy)]
pub(super) struct Piece {
    pub line: u32,
    /// Where the nozzle goes, mm, before anything gives way.
    pub from: [f32; 2],
    pub to: [f32; 2],
    /// How far along the path, mm, as the nozzle really goes, and how long the piece is in the plan.
    pub s: [f32; 2],
    pub long: f32,
    /// From when to when, s, after the start of the move.
    pub times: [f32; 2],
    /// Height of the nozzle as the part gives way, mm, and how far the line comes up afterwards.
    pub plane: f32,
    pub grows: f32,
    /// Plastic the line needs, and what the feeder pushes in, mm³.
    pub asked: f32,
    pub fed: f32,
    /// What a scar adds, mm².
    pub scar: f32,
    /// How the wall gives way, mm/N, and the push of what stands in the way, N.
    pub gives: super::Yields,
    pub push: f32,
    /// What the nozzle is expected to hold before it, mm³.
    pub stored: f32,
    /// Where its heat goes, and how warm the part is there before and after, °C.
    pub heats: ([f32; 3], [f32; 2]),
}

/// What came of a piece.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// How far the nozzle gave way, mm, and how high it was.
    pub aside: [f32; 2],
    pub plane: f32,
}

/// A part of a path that is laid in one go.
pub(super) struct Stretch {
    /// See [`Cut`].
    wrong: f32,
    pub path: usize,
    /// Its pieces, and the one it begins early with.
    pub pieces: Range<usize>,
    early: usize,
    last: bool,
    /// How warm the part around it is, once all pieces before number `heated` have brought their heat.
    warm: Patch,
    heated: usize,
    /// What it covers, mm.
    low: [f32; 2],
    high: [f32; 2],
}

/// How far a path goes, the number of its first piece ([`trail`]), and the way to it.
#[derive(Clone, Copy)]
pub(super) struct Path<'a> {
    pub long: f32,
    pub base: u32,
    pub travel: &'a Travel,
}

/// What the nozzle does between two paths, to follow it again with another store of melt.
pub(super) struct Travel {
    /// As the path before ends.
    pub tip: Tip,
    /// What the feeder pushes in, mm³, and how long it takes, s.
    pub steps: Vec<[f32; 2]>,
    /// What stays under pressure at the end of a path that ends as it should, mm³. If the nozzle was purged on the way it has just that.
    pub rest: f32,
    pub fresh: bool,
    /// How much stronger than true the start of the next path shows it.
    pub seams: f32,
    /// What pressure advance has pushed in on the way, and what at most runs out, mm³.
    pub pulled: f32,
    pub drop: f32,
}

impl Travel {
    /// With `stored` mm³ in the nozzle before it: what is there when the next path begins, and what has run out.
    pub fn after(&self, stored: f32) -> [f32; 2] {
        let [mut now, out] = self.way(stored);
        if self.fresh {
            now = self.rest;
        }
        // On the way no more than a drop has run out.
        let now = now.max((stored + self.pulled).min(self.rest) - self.drop);
        [self.rest + self.seams * (now - self.rest), out]
    }

    /// The same before the next path begins.
    pub fn way(&self, stored: f32) -> [f32; 2] {
        let mut tip = Tip { stored, ..self.tip };
        let out = self.steps.iter().map(|[fed, takes]| tip.run(*fed, *takes, 1.0)).sum();
        [tip.stored, out]
    }
}

/// Plastic in a cell of the part.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    pub cell: [i32; 2],
    pub top: f32,
    pub time: f32,
    pub owner: u32,
    /// The nearest piece of its path.
    piece: u32,
    /// The nozzle is still above it: the stretch that goes on says what becomes of it.
    open: bool,
}

/// How a path is cut: the length of a stretch, and how much earlier it begins, mm.
#[derive(Clone, Copy)]
pub(super) struct Cut {
    long: f32,
    early: f32,
    /// So much more or less plastic in the nozzle than there should be is no matter, as a share of what it lays.
    wrong: f32,
}

/// What a stretch has laid.
pub(super) struct Done {
    pub spots: Vec<Spot>,
    pub way: Way,
    pub places: Vec<Place>,
    /// What the nozzle has taken from pieces of other lines, mm³.
    pub taken: Vec<(u32, f32)>,
    /// Plastic in the nozzle as it takes over, and as it hands over, mm³, and the same below it.
    pub begins: f32,
    pub ends: f32,
    below: [f32; 2],
    /// The mean, and at its end.
    pub feels: Feels,
    last: Feels,
    /// Plastic in the nozzle as it begins early, mm³, and how much of a change of that is left where it takes over, and at its end.
    began: f32,
    fades: [f32; 2],
    /// How much more plastic than planned was in the nozzle, mm³: the mean, and before the last piece.
    extra: [f32; 2],
    /// The state of the nozzle where the next stretch begins early.
    next: Option<Start>,
}

/// The state of the nozzle in the middle of a path.
#[derive(Clone, Copy)]
struct Start {
    feels: Feels,
    stored: f32,
}

/// All that is laid at the same time, and what is there already.
pub(super) struct Batch<'a> {
    pub land: &'a Land,
    pub plate: &'a Plate,
    pub curves: &'a HashMap<u8, Curve>,
    pub face: Face,
    pub cell: f32,
    pub lines: &'a [Line<'a>],
    pub pieces: &'a [Piece],
    pub paths: &'a [Path<'a>],
    pub stretches: &'a [Stretch],
    /// Number of the first piece of this layer, and of the one below.
    pub layer: u32,
    pub below: u32,
    /// What to expect, per kind of line, and else.
    pub expects: &'a HashMap<(u8, bool), Feels>,
    pub usual: Feels,
    /// How far a force pushes the nozzle up, mm/N.
    pub soft: f32,
    /// Who looks on.
    pub aside: &'a Aside<'a>,
}

/// How the stretch is to be cut that begins with the first of these pieces.
pub(super) fn cut_of(pieces: &[Piece], lines: &[Line]) -> Cut {
    let near = pieces.first().map_or(0.0, |p| p.s[0] + SHORT.long);
    // It may begin on the short way from one long line to the next.
    let long = pieces.iter().take_while(|p| p.s[0] < near).any(|p| lines[p.line as usize].is_long());
    if long { LONG } else { SHORT }
}

/// How many of the pieces that are in no stretch yet make the next one: none as long as too few are left behind it, unless the path has `ended`.
pub(super) fn cut(pieces: &[Piece], by: Cut, ended: bool) -> Option<usize> {
    let from = pieces.first()?.s[0];
    if pieces.last()?.s[1] - from < 1.5 * by.long {
        return ended.then_some(pieces.len());
    }
    Some(pieces.partition_point(|p| p.s[1] < from + by.long) + 1).map(|n| n.min(pieces.len()))
}

impl Done {
    /// Plastic that lies, mm³.
    fn laid(&self) -> f32 {
        self.way.pieces.iter().map(|p| p.volume).sum::<f32>() + self.way.spare.iter().sum::<f32>()
    }
}

impl Stretch {
    /// `pieces` of a path, cut as `cut` says, but it does not begin before piece `first`; `warm` gives the temperatures in a box.
    pub fn new(
        path: usize,
        all: &[Piece],
        (cut, first): (Cut, usize),
        pieces: Range<usize>,
        last: bool,
        warm: &dyn Fn([f32; 2], [f32; 2]) -> Patch,
    ) -> Self {
        let from = all[pieces.start].s[0] - cut.early;
        let early = if pieces.start == first { first } else { first + all[first..pieces.start].partition_point(|p| p.s[1] <= from) };
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in all[early..pieces.end].iter().flat_map(|p| [p.from, p.to]) {
            for k in 0..2 {
                (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k]));
            }
        }
        Stretch { wrong: cut.wrong, path, early, last, warm: warm(low, high), heated: all.len(), low, high, pieces }
    }
}

/// The part around a stretch as it finds it.
struct View {
    low: [i32; 2],
    size: [usize; 2],
    /// Top, when it was laid, and by which piece.
    cells: Vec<(f32, f32, u32)>,
}

impl View {
    fn index(&self, cell: [i32; 2]) -> Option<usize> {
        let [x, y] = [0, 1].map(|k| (cell[k] - self.low[k]) as usize);
        (x < self.size[0] && y < self.size[1]).then(|| y * self.size[0] + x)
    }

    fn at(&self, cell: [i32; 2]) -> (f32, f32, u32) {
        self.index(cell).map_or((f32::NEG_INFINITY, f32::NEG_INFINITY, 0), |i| self.cells[i])
    }

    fn set(&mut self, cell: [i32; 2], to: (f32, f32, u32)) {
        if let Some(i) = self.index(cell) {
            self.cells[i] = to;
        }
    }
}

/// The nozzle as one stretch hands it over to the next.
struct Hand {
    film: Film,
    way: Way,
    at: [f32; 2],
    plane: f32,
    feels: Feels,
    stored: f32,
}

/// Lays all of a batch.
pub(super) fn lay(batch: &Batch) -> Option<Vec<Done>> {
    let mut needs = needs(batch);
    joins(batch, &mut needs);
    let mut starts = vec![None; needs.len()];
    let mut done = once(batch, needs.clone(), &starts, 0)?;
    let mut off = wrong(batch, &done);
    for time in 1..TIMES {
        if off <= 1.0 {
            break;
        }
        begin(batch, &needs, &done, &mut starts);
        let next = once(batch, needs.clone(), &starts, time)?;
        let was = std::mem::replace(&mut off, wrong(batch, &next));
        if off < was {
            done = next;
        }
        if off > HELPS * was {
            break;
        }
    }
    Some(done)
}

/// What the stretch before `i` leaves in the nozzle for it, mm³. `more`: if that had this much more at its end.
fn had(batch: &Batch, done: &[Done], i: usize, more: f32) -> f32 {
    let (path, ends) = (batch.stretches[i].path, done[i - 1].ends + more);
    if batch.stretches[i - 1].path == path { ends } else { batch.paths[path].travel.after(ends)[0] }
}

/// How much more plastic than there should be stretch `i` begins with, mm³. What is in the nozzle counts as much as the flow does.
fn over(batch: &Batch, done: &[Done], i: usize) -> f32 {
    let line = &batch.lines[batch.pieces[batch.stretches[i].pieces.start].line as usize];
    line.strength * (done[i].begins - had(batch, done, i, 0.0)) + done[i].below[0] - done[i - 1].below[1]
}

/// The same for all, as a share of what is no matter.
fn wrong(batch: &Batch, done: &[Done]) -> f32 {
    let off: f32 = (1..done.len()).map(|i| over(batch, done, i).abs()).sum();
    off / done.iter().zip(batch.stretches).map(|(d, s)| s.wrong * d.laid()).sum::<f32>().max(1e-6)
}

/// How the stretches should begin, so that each takes over with what the one before has left at its end. A change there fades on the way, as the
/// more melt there is in the nozzle, the faster it comes out.
fn begin(batch: &Batch, needs: &[Vec<usize>], done: &[Done], starts: &mut [Option<Start>]) {
    // How much more the one before will have at its end than the last time.
    let mut more = 0.0;
    for (i, d) in done.iter().enumerate() {
        let mut adds = 0.0;
        if let Some(before) = i.checked_sub(1).map(|b| &done[b]) {
            let stored = had(batch, done, i, more);
            if batch.stretches[i - 1].path != batch.stretches[i].path {
                adds = stored - d.began;
                starts[i] = Some(Start { feels: before.last, stored });
            } else if goes_on(batch, needs, i) {
                // It begins as the one before ends, whatever that is.
                adds = more;
            } else if let Some(next) = before.next {
                adds = (stored - d.begins) / d.fades[0].max(LASTS);
                starts[i] = Some(Start { stored: (d.began + adds).max(0.0), ..next });
            }
        }
        more = adds * d.fades[1];
    }
}

/// Whether a stretch goes on from the one before it: it waits for that anyway.
fn goes_on(batch: &Batch, needs: &[Vec<usize>], i: usize) -> bool {
    let all = batch.stretches;
    i > 0 && i < all.len() && all[i - 1].path == all[i].path && needs[i].last() == Some(&(i - 1))
}

/// Lays it once, each stretch as soon as those it needs are done. `starts`: how the stretches begin early, as far as that is known. `time`:
/// how often that was done before.
fn once(batch: &Batch, needs: Vec<Vec<usize>>, starts: &[Option<Start>], time: usize) -> Option<Vec<Done>> {
    let mut next = vec![Vec::new(); needs.len()];
    for (i, needs) in needs.iter().enumerate() {
        needs.iter().for_each(|j| next[*j].push(i));
    }
    let run = Run {
        batch,
        starts,
        waits: needs.iter().map(|n| AtomicUsize::new(n.len())).collect(),
        done: needs.iter().map(|_| OnceLock::new()).collect(),
        hands: needs.iter().map(|_| Mutex::new(None)).collect(),
        needs,
        next,
        films: Mutex::new(Vec::new()),
        laid: AtomicUsize::new(0),
        time,
    };
    rayon::scope(|scope| {
        for i in (0..run.needs.len()).filter(|i| run.needs[*i].is_empty()) {
            let run = &run;
            scope.spawn(move |scope| run.stretch(scope, i));
        }
    });
    // One is missing if the run was cancelled.
    run.done.into_iter().map(OnceLock::into_inner).collect()
}

/// Whether two pieces, each from one point to another, lie beside each other. They are too short for a crossing to be missed.
fn near(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) -> bool {
    [(a[1], b[1]), (a[0], b[1]), (a[1], b[0])].iter().any(|(p, q)| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) < NEAR * NEAR)
}

/// For every stretch the earlier ones that it lies beside.
fn needs(batch: &Batch) -> Vec<Vec<usize>> {
    let near = |a: &[Piece], b: &[Piece]| a.iter().any(|p| b.iter().any(|q| near([p.from, p.to], [q.from, q.to])));
    let all = batch.stretches;
    let of = |i: usize| {
        let s = &all[i];
        let beside = |j: &usize| {
            let o = &all[*j];
            if (0..2).any(|k| o.low[k] > s.high[k] + NEAR || o.high[k] < s.low[k] - NEAR) {
                return false;
            }
            if o.path == s.path && *j + 1 == i {
                // What the one before lays at its end this one lays again as it begins early.
                let end = s.early.max(o.pieces.start);
                return near(&batch.pieces[s.pieces.clone()], &batch.pieces[o.pieces.start..end]);
            }
            near(&batch.pieces[s.early..s.pieces.end], &batch.pieces[o.pieces.clone()])
        };
        (0..i).filter(beside).collect()
    };
    (0..all.len()).into_par_iter().map(of).collect()
}

/// Lets stretches go on from the one before them where all of the batch is done as soon even so: then nothing is laid twice, and nothing
/// has to be guessed. All in pieces that are laid.
fn joins(batch: &Batch, needs: &mut [Vec<usize>]) {
    let all = batch.stretches;
    let long = |i: usize| all[i].pieces.len();
    // What stretch `i` takes by itself, and how soon it is done after those it needs.
    let takes = |needs: &[Vec<usize>], i: usize| if goes_on(batch, needs, i) { long(i) } else { all[i].pieces.end - all[i].early };
    let begins = |needs: &[Vec<usize>], ends: &[usize], i: usize| needs[i].iter().map(|j| ends[*j]).max().unwrap_or(0);
    let mut ends = vec![0; all.len()];
    for i in 0..all.len() {
        ends[i] = begins(needs, &ends, i) + takes(needs, i);
    }
    // The longest way from the end of each to the end of the batch.
    let mut after = vec![0; all.len()];
    for i in (0..all.len()).rev() {
        let way = after[i] + takes(needs, i);
        needs[i].iter().for_each(|j| after[*j] = after[*j].max(way));
    }
    let work: usize = (0..all.len()).map(|i| takes(needs, i)).sum();
    let most = ends.iter().copied().max().unwrap_or(0).max(work / CORES);
    for i in 0..all.len() {
        let begin = begins(needs, &ends, i);
        ends[i] = begin + takes(needs, i);
        if i > 0 && all[i - 1].path == all[i].path && !goes_on(batch, needs, i) {
            let end = begin.max(ends[i - 1]) + long(i);
            if end + after[i] <= most {
                needs[i].push(i - 1);
                ends[i] = end;
            }
        }
    }
}

struct Run<'a> {
    batch: &'a Batch<'a>,
    starts: &'a [Option<Start>],
    needs: Vec<Vec<usize>>,
    next: Vec<Vec<usize>>,
    waits: Vec<AtomicUsize>,
    done: Vec<OnceLock<Done>>,
    /// What every stretch hands over, if the next one goes on from it.
    hands: Vec<Mutex<Option<Hand>>>,
    /// Nozzles that are not used just now.
    films: Mutex<Vec<Film>>,
    /// How many are done, and how often all of them were laid before.
    laid: AtomicUsize,
    time: usize,
}

impl Run<'_> {
    fn goes_on(&self, i: usize) -> bool {
        goes_on(self.batch, &self.needs, i)
    }

    fn stretch<'s>(&'s self, scope: &rayon::Scope<'s>, i: usize) {
        if self.batch.aside.stopped() {
            return;
        }
        let hand = if self.goes_on(i) { lock(&self.hands[i - 1]).take() } else { None };
        let hand = hand.unwrap_or_else(|| self.sets_down(i));
        let (done, hand) = Laying::new(self.batch, i, self.goes_on(i), self.view(i), hand).run(self.goes_on(i));
        if self.goes_on(i + 1) {
            *lock(&self.hands[i]) = Some(hand);
        } else {
            lock(&self.films).push(hand.film);
        }
        // Nobody else has this number.
        let _ = self.done[i].set(done);
        let laid = self.laid.fetch_add(1, Ordering::Relaxed) + 1;
        // Half of what is left with every time, as nobody knows how many there will be.
        let left = 0.5f32.powi(self.time as i32);
        self.batch.aside.tell(1.0 - left * (1.0 - 0.5 * laid as f32 / self.done.len() as f32));
        for j in &self.next[i] {
            if self.waits[*j].fetch_sub(1, Ordering::AcqRel) == 1 {
                scope.spawn(move |scope| self.stretch(scope, *j));
            }
        }
    }

    /// A nozzle where stretch `i` begins early, in the state that is to be expected there.
    fn sets_down(&self, i: usize) -> Hand {
        let (batch, s) = (self.batch, &self.batch.stretches[i]);
        let first = &batch.pieces[s.early];
        let line = &batch.lines[first.line as usize];
        let usual = batch.expects.get(&line.kind).copied().unwrap_or(batch.usual);
        let film = lock(&self.films).pop().unwrap_or_else(|| Film::new(batch.face, batch.cell));
        if s.early == s.pieces.start {
            // Where a path begins, nothing pushes yet.
            let feels = Feels { gap: line.gap, lift: self.starts[i].map_or(usual.lift, |s| s.feels.lift), ..Feels::default() };
            let stored = self.starts[i].map_or_else(|| self.rests(i, first), |s| s.stored);
            return Hand { film, way: Way::default(), at: first.from, plane: first.plane, feels, stored };
        }
        // As beside it, where the same kind of line is done already.
        let (mut feels, mut extra, mut n) = (usual, 0.0, 0.0);
        for j in &self.needs[i] {
            let kind = batch.lines[batch.pieces[batch.stretches[*j].pieces.start].line as usize].kind;
            if let Some(done) = self.done[*j].get().filter(|_| kind == line.kind) {
                n += 1.0;
                feels.toward(&done.feels, 1.0 / n);
                extra += (done.extra[0] - extra) / n;
            }
        }
        if let Some(Start { feels, stored }) = self.starts[i] {
            return Hand { film, way: Way::default(), at: first.from, plane: first.plane, feels, stored };
        }
        Hand { film, way: Way::default(), at: first.from, plane: first.plane, feels, stored: (first.stored + extra).max(0.0) }
    }

    /// What is in the nozzle where the path of stretch `i` begins, mm³, if the one before ended as much off its plan as those beside this one.
    fn rests(&self, i: usize, first: &Piece) -> f32 {
        let batch = self.batch;
        let (mut extra, mut n) = (0.0, 0.0);
        for d in self.needs[i].iter().filter(|j| batch.stretches[**j].last).filter_map(|j| self.done[*j].get()) {
            n += 1.0;
            extra += (d.extra[1] - extra) / n;
        }
        if i == 0 || n == 0.0 {
            return first.stored;
        }
        let travel = batch.paths[batch.stretches[i].path].travel;
        travel.after((travel.tip.stored + extra).max(0.0))[0]
    }

    /// The part with what the stretches before `i` have laid beside it.
    fn view(&self, i: usize) -> View {
        let (batch, s) = (self.batch, &self.batch.stretches[i]);
        // As far as the window can reach.
        let far = Film::reach(batch.face, batch.cell) + ASIDE;
        let low = [0, 1].map(|k| ((s.low[k] - far) / batch.cell).floor() as i32);
        let size = [0, 1].map(|k| (((s.high[k] + far) / batch.cell).floor() as i32 - low[k] + 1) as usize);
        let mut view = View { low, size, cells: vec![Default::default(); size[0] * size[1]] };
        batch.land.copy(low, size, &mut view.cells);
        // Where this one begins it lays its path itself.
        let (own, on) = ((batch.pieces[s.early].s[0] / PIECE) as u32, self.goes_on(i));
        for j in &self.needs[i] {
            let Some(done) = self.done[*j].get() else { continue };
            let same = batch.stretches[*j].path == s.path;
            let lies = |spot: &&Spot| if on { *j + 1 < i || !spot.open } else { !same || spot.piece < own };
            for spot in done.spots.iter().filter(lies) {
                view.set(spot.cell, (spot.top, spot.time, spot.owner));
            }
        }
        view
    }
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How much harder a flow of `flow` mm³/s has it against `gap` Pa than on a test line.
pub(super) fn narrow(channel: Option<[Channel; 2]>, gap: f32, flow: f32) -> f32 {
    let Some([alone, with]) = channel else { return 1.0 };
    let flow = flow.max(0.05 * alone.flow);
    ((alone.at(flow) + gap) / with.at(flow)).clamp(0.3, 20.0)
}

/// Plastic that comes out of a piece against what the line needs, from what came out of the nozzle.
pub(super) fn share(line: &Line, p: &Piece, out: f32) -> f32 {
    if p.asked > 0.0 { (1.0 + line.strength * (out / p.asked - 1.0)).max(0.0) } else { 1.0 }
}

/// Plastic of a piece, mm³.
pub(super) fn volume(line: &Line, p: &Piece, share: f32) -> f32 {
    let plain = line.area * share;
    (if p.scar == 0.0 { plain } else { (plain + p.scar).max(0.15 * line.area) }) * p.long
}

/// One stretch as it is laid.
struct Laying<'a> {
    batch: &'a Batch<'a>,
    s: &'a Stretch,
    base: u32,
    film: Film,
    view: View,
    /// How warm the part is by now.
    warm: Patch,
    left: Vec<Left>,
    /// The line it is on.
    line: u32,
    at: [f32; 2],
    plane: f32,
    feels: Feels,
    stored: f32,
    done: Done,
    /// Where the next stretch begins early.
    early: usize,
}

impl<'a> Laying<'a> {
    fn new(batch: &'a Batch<'a>, i: usize, on: bool, view: View, hand: Hand) -> Self {
        let s = &batch.stretches[i];
        let path = batch.paths[s.path];
        let done = Done {
            spots: Vec::new(),
            way: Way::new([batch.pieces[s.early].s[0], batch.pieces[s.pieces.end - 1].s[1]], path.long),
            places: Vec::with_capacity(s.pieces.len()),
            taken: Vec::new(),
            begins: 0.0,
            ends: 0.0,
            below: [0.0; 2],
            feels: Feels::default(),
            last: Feels::default(),
            began: hand.stored,
            fades: [1.0; 2],
            extra: [0.0; 2],
            next: None,
        };
        let Hand { film, way, at, plane, feels, stored } = hand;
        let from = if on { s.pieces.start - 1 } else { s.early };
        let early = batch.stretches.get(i + 1).filter(|n| n.path == s.path).map_or(usize::MAX, |n| n.early);
        let mut out = Laying {
            early,
            feels,
            stored,
            at,
            plane,
            base: path.base,
            left: Vec::new(),
            line: batch.pieces[from].line,
            batch,
            s,
            film,
            view,
            warm: s.warm.clone(),
            done,
        };
        out.done.way.after(&way);
        out
    }

    /// `on`: it goes on from the one before, and else sets the nozzle down.
    fn run(mut self, on: bool) -> (Done, Hand) {
        let (batch, s) = (self.batch, self.s);
        let from = if on { s.pieces.start } else { s.early };
        let first = &batch.pieces[from];
        let line = &batch.lines[first.line as usize];
        // The heat of the pieces to come is not there yet.
        for p in batch.pieces[from..s.heated].iter().rev() {
            self.warm.set(p.heats.0, p.heats.1[0]);
        }
        if !on {
            self.done.way.go(first.s[0], self.at, line.dir);
            self.film.start(self.at, &|c| ground(batch, &self.warm, &self.view, line, c, [line.t0 as f32, first.plane], false));
        }
        if !on && s.early < s.pieces.start {
            self.fills(first);
        }
        for k in from..s.pieces.end {
            if self.early == k {
                let feels = Feels { holds: self.held(k), ..self.feels };
                self.done.next = Some(Start { feels, stored: self.stored });
                self.early = usize::MAX;
            }
            if k == s.pieces.start {
                self.takes_over(k, on || k > s.early);
            }
            let extra = self.stored - batch.pieces[k].stored;
            self.done.extra = [self.done.extra[0] + extra, extra];
            let place = self.piece(&batch.pieces[k]);
            if k >= s.pieces.start {
                self.done.places.push(place);
            }
        }
        let n = 1.0 / s.pieces.len() as f32;
        let f = &mut self.done.feels;
        *f = Feels { gap: f.gap * n, lift: f.lift * n, force: f.force * n, warms: f.warms * n, holds: 0.0 };
        self.done.extra[0] *= n;
        self.done.feels.holds = self.held(s.pieces.end - 1);
        self.done.last = self.feels;
        let way = self.done.way.clone();
        self.hands_over();
        let Laying { film, at, plane, feels, stored, done, .. } = self;
        (done, Hand { film, way, at, plane, feels, stored })
    }

    /// The nozzle is set down in the middle of a path: below it there is melt already.
    fn fills(&mut self, p: &Piece) {
        let batch = self.batch;
        let line = &batch.lines[p.line as usize];
        let Some(curve) = batch.curves.get(&line.filament) else { return };
        let rings = line.channel.map_or([[line.melt_c, 1.0]; RINGS], |c| c[0].rings);
        self.film.face.metal_c = line.metal_c;
        let time = (line.t0 + f64::from(p.times[0])) as f32;
        let long = (p.s[1] - p.s[0]).max(MIN_LEN);
        let push = Push {
            to: self.at,
            height: p.plane + self.feels.lift,
            dt: ((p.times[1] - p.times[0]) * self.film.cell / long).max(1e-6),
            speed: [0.0; 2],
            volume: self.feels.holds * line.material.swollen(line.melt_c) / FILLS as f32,
            rings: &rings,
            deep: line.deep(),
        };
        for _ in 0..FILLS {
            let (view, warm, left) = (&self.view, &self.warm, &mut self.left);
            self.film.step(&push, curve, &|c| ground(batch, warm, view, line, c, [time, p.plane], true), &mut |l| left.push(l));
            self.absorb(line, p.grows, time);
        }
    }

    /// From piece `k` on it counts. `holds`: there is melt below the nozzle already.
    fn takes_over(&mut self, k: usize, holds: bool) {
        self.done.spots.clear();
        self.done.taken.clear();
        self.done.way.empty();
        self.done.feels = Feels::default();
        self.done.extra = [0.0; 2];
        self.done.begins = self.stored;
        self.done.fades[0] = self.done.fades[1];
        self.done.below[0] = if holds { self.held(k) } else { 0.0 };
    }

    /// Plastic below the nozzle, mm³, which belongs to the one that goes on from piece `k`.
    fn held(&self, k: usize) -> f32 {
        let p = &self.batch.pieces[k];
        let line = &self.batch.lines[p.line as usize];
        holds(&self.film, line.material)
    }

    /// The nozzle leaves, or the next stretch goes on.
    fn hands_over(&mut self) {
        let k = self.s.pieces.end - 1;
        let p = self.batch.pieces[k];
        let line = &self.batch.lines[p.line as usize];
        let time = (line.t0 + f64::from(p.times[1])) as f32;
        self.done.ends = self.stored;
        if !self.s.last {
            self.done.below[1] = self.held(k);
        }
        let left = &mut self.left;
        if self.s.last {
            self.film.end(&mut |l| left.push(l));
            self.absorb(line, p.grows, time);
        } else {
            // It lies there for those beside, until the next stretch says what became of it.
            self.film.holds(&mut |l| left.push(l));
            let (way, taken, spots) = (self.done.way.clone(), self.done.taken.len(), self.done.spots.len());
            self.absorb(line, p.grows, time);
            self.done.way = way;
            self.done.taken.truncate(taken);
            self.done.spots[spots..].iter_mut().for_each(|s| s.open = true);
        }
    }

    /// Lays a piece.
    fn piece(&mut self, p: &Piece) -> Place {
        let batch = self.batch;
        let line = &batch.lines[p.line as usize];
        let material = line.material;
        let takes = p.times[1] - p.times[0];
        let mut tip = Tip { stored: self.stored, ..line.tip };
        let out = if p.asked > 0.0 { tip.run(p.fed, takes, narrow(line.channel, self.feels.gap, p.asked / takes.max(1e-6))) } else { 0.0 };
        self.stored = tip.stored;
        let cold = volume(line, p, share(line, p, out));
        self.done.fades[1] *= (-out / (tip.thins * tip.stored.max(0.1 * tip.full))).exp();
        // A new line drags at the part in another direction.
        let force = if self.line != p.line { 0.0 } else { self.feels.force };
        self.line = p.line;
        let aside = p.gives.aside(force + p.push, line.dir);
        let to = [p.to[0] - aside[0], p.to[1] - aside[1]];

        let rings = line.channel.map_or([[line.melt_c, 1.0]; RINGS], |c| c[0].rings);
        let Some(curve) = batch.curves.get(&line.filament) else { return Place { aside, plane: p.plane } };
        self.film.face.metal_c = line.metal_c;
        let d = [to[0] - self.at[0], to[1] - self.at[1]];
        let far = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let count = (far / (line.stride() * self.film.cell)).ceil().max(1.0);
        let dt = (takes / count).max(1e-6);
        let volume = cold * material.swollen(line.melt_c) / count;
        let dir = if far > MIN_LEN { [d[0] / far, d[1] / far] } else { line.dir };
        let (mut force, mut warms) = (0.0, 0.0);
        let soft = batch.soft;
        for k in 1..=count as usize {
            let share = k as f32 / count;
            let time = (line.t0 + f64::from(p.times[0] + (k as f32 - 0.5) * dt)) as f32;
            self.plane = p.plane + self.feels.lift;
            let push = Push {
                to: [self.at[0] + d[0] * share, self.at[1] + d[1] * share],
                height: self.plane,
                dt,
                speed: [d[0] / count / dt, d[1] / count / dt],
                volume,
                rings: &rings,
                deep: line.deep(),
            };
            let (view, warm, left) = (&self.view, &self.warm, &mut self.left);
            let below = |c: [i32; 2]| ground(batch, warm, view, line, c, [time, p.plane], true);
            let feels = self.film.step(&push, curve, &below, &mut |l| left.push(l));
            self.done.way.go(p.s[0] + (p.s[1] - p.s[0]) * share, push.to, dir);
            self.absorb(line, p.grows, time);
            self.feels.gap += (feels.pressure - self.feels.gap) / EVENS;
            self.feels.lift += ((feels.force[2] * soft).clamp(0.0, line.high) - self.feels.lift) / EVENS;
            force += (feels.force[0] * dir[0] + feels.force[1] * dir[1]) / count;
            warms += feels.warms;
            self.stored += feels.stuck / material.swollen(line.melt_c);
        }
        self.at = to;
        self.warm.set(p.heats.0, p.heats.1[1]);
        self.feels.force = force.max(0.0);
        self.feels.warms = warms / (cold.max(1e-6) * material.density_g_cm3 * material.heat_capacity_j_gk * 1e-3);
        let (sum, now) = (&mut self.done.feels, self.feels);
        *sum = Feels { gap: sum.gap + now.gap, lift: sum.lift + now.lift, force: sum.force + now.force, warms: sum.warms + now.warms, holds: 0.0 };
        Place { aside, plane: self.plane }
    }

    /// The melt that has come out of the window sets: it raises the part and belongs to the nearest place of the path.
    fn absorb(&mut self, line: &Line, grows: f32, time: f32) {
        let (batch, high, material) = (self.batch, line.high, line.material);
        let area = self.film.cell * self.film.cell;
        for l in self.left.drain(..) {
            // Between set plastic on both sides it gets thinner as it cools, not narrower.
            let grown = material.swollen(mean(&l));
            let cold = cold(material, &l);
            let (top, room, above) = if l.hangs {
                (if cold > FLOOR * high { self.plane - (high - cold).max(0.0) } else { l.ground }, high * grown, 0.0)
            } else {
                (l.ground + cold + grows, l.room, (l.thick - l.room).max(0.0) / grown)
            };
            let at = self.film.middle(l.cell);
            // Plastic stays with its line; only what the nozzle takes away or adds changes hands. What it melts off the layer below lies in
            // the new line from now on. Those further down are done, so what is taken from them is missing in the new line.
            let had = self.view.at(l.cell).2;
            let mut volume = (cold - l.dug) * area;
            if l.dug > 0.0 && (batch.below..batch.layer).contains(&had) {
                self.done.taken.push((had, l.dug * area));
                volume = cold * area;
            } else if volume < 0.0 && had >= batch.layer {
                self.done.taken.push((had, -volume));
                volume = 0.0;
            }
            let laid = trail::Laid { at, volume, room, above: volume.max(0.0) * above / cold.max(1e-6), temps: l.temps };
            let piece = self.done.way.count(&laid);
            let owner = if had >= batch.layer && l.dug > 0.5 * cold { had } else { self.base + piece };
            self.view.set(l.cell, (top, time, owner));
            self.done.spots.push(Spot { cell: l.cell, top, time, owner, piece, open: false });
        }
    }
}

/// Plastic below a nozzle once it is cold, mm³.
pub(super) fn holds(film: &Film, material: &MaterialProps) -> f32 {
    let mut sum = 0.0;
    film.holds(&mut |l| sum += (cold(material, &l) - l.dug) * film.cell * film.cell);
    sum
}

/// How warm the melt in a cell is, °C.
fn mean(l: &Left) -> f32 {
    l.temps.iter().sum::<f32>() / LAYERS as f32
}

/// Thickness of the melt in a cell once it is cold, mm: what was melted again is as large as before.
fn cold(material: &MaterialProps, l: &Left) -> f32 {
    let grown = material.swollen(mean(l));
    l.thick / grown + l.dug * (1.0 - 1.0 / grown)
}

/// The part at a cell: how high, and how warm at `time`. With a line on the way, what was just laid is warmer than what is around it.
fn ground(batch: &Batch, warm: &Patch, view: &View, line: &Line, cell: [i32; 2], [time, top]: [f32; 2], lays: bool) -> Ground {
    let at = cell.map(|c| (c as f32 + 0.5) * batch.cell);
    let (high, laid, _) = view.at(cell);
    if high <= Plate::HIGHEST {
        let plate = batch.plate.at(at);
        if high <= plate {
            return Ground { top: plate, temp: line.bed_c };
        }
    }
    let around = warm.at([at[0], at[1], (high.min(top) - 0.05).max(0.0)]);
    let young = if lays { (line.melt_c - around).max(0.0) * (-(time - laid).max(0.0) / line.evens).exp() } else { 0.0 };
    Ground { top: high, temp: around + young }
}

/// By how much what every stretch lays has to change for the books to balance, and what is still too much at the end, mm³.
pub(super) fn balance(batch: &Batch, done: &[Done]) -> (Vec<f32>, f32) {
    let mut much = 0.0;
    let shares = done.iter().enumerate().map(|(i, d)| {
        if i > 0 {
            much += over(batch, done, i);
        }
        let laid = d.laid().max(0.0);
        let less = much.clamp(-MOST * laid, MOST * laid);
        much -= less;
        if laid > 1e-6 { 1.0 - less / laid } else { 1.0 }
    });
    (shares.collect(), much)
}

#[cfg(test)]
mod tests {
    use super::{LONG, SHORT, near};

    /// Else each stretch of a straight line would have to wait for the one before.
    #[test]
    fn a_line_does_not_lie_beside_itself_at_any_angle() {
        for deg in 0..360 {
            let (y, x) = (deg as f32).to_radians().sin_cos();
            let at = |s: f32| [100.0 + s * x, 100.0 + s * y];
            for early in [SHORT.early, LONG.early] {
                assert!(!near([at(early), at(early + 0.1)], [at(-0.1), at(0.0)]), "{deg}°");
            }
            assert!(near([at(0.8), at(0.9)], [at(-0.1), at(0.0)]), "{deg}°");
        }
    }
}
