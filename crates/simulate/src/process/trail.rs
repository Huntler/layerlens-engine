//! What the nozzle leaves behind along its way. The melt lies in cells of the part; here each cell is counted to the place of the
//! path it is nearest to, which gives the cross-section of the line at every place: how much plastic, how far to the side, how
//! thick.

use crate::film::LAYERS;

/// Length of the pieces of the path in which the plastic is counted, mm, and over how much of it a cross-section is taken, mm.
pub(super) const PIECE: f32 = 0.1;
const OVER: f32 = 0.2;
/// The last so many steps of the nozzle are looked at for the nearest one.
const LATELY: usize = 200;

/// The nozzle at a moment.
#[derive(Clone, Copy, Debug)]
struct Point {
    s: f32,
    at: [f32; 2],
    dir: [f32; 2],
}

/// Plastic in a piece of the path, mm³, and with it: how far to the left, how thick the room for it was, what stands above the nozzle's
/// height, and how warm it is.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Piece {
    pub volume: f32,
    aside: f32,
    room: f32,
    above: f32,
    temps: [f32; LAYERS],
    /// How far the nozzle really went over it, mm: it is pushed aside and swings.
    long: f32,
}

/// Plastic in a cell that the nozzle has left.
#[derive(Clone, Copy, Debug)]
pub(super) struct Laid {
    /// Middle of the cell, mm.
    pub at: [f32; 2],
    /// Volume once it is cold, mm³.
    pub volume: f32,
    pub room: f32,
    /// Part of the volume above the height of the nozzle.
    pub above: f32,
    pub temps: [f32; LAYERS],
}

/// The cross-section of a line at one place.
#[derive(Clone, Copy, Debug)]
pub(super) struct Section {
    /// mm²; below zero where the nozzle has ploughed up more of the layer below than it has laid.
    pub area: f32,
    /// How far its middle lies to the left of the nozzle's way, mm.
    pub aside: f32,
    /// Mean thickness of the room below the nozzle, mm.
    pub room: f32,
    /// Share of it above the nozzle's height.
    pub above: f32,
    pub temps: [f32; LAYERS],
}

/// The way of the nozzle along a stretch of a path, and the plastic that lies beside it. The places are counted from the start of the path.
#[derive(Clone, Default)]
pub(super) struct Way {
    points: Vec<Point>,
    /// The pieces from number `from` on.
    from: usize,
    pub pieces: Vec<Piece>,
    /// Plastic before the start of the path and past its end, mm³.
    pub spare: [f32; 2],
    /// Pieces of the whole path, and whether the path begins here.
    count: usize,
    first: bool,
}

impl Way {
    /// A way from `s` to `to` mm of a path of `long` mm.
    pub fn new([s, to]: [f32; 2], long: f32) -> Self {
        let count = pieces(long);
        let from = ((s / PIECE) as usize).saturating_sub(2).min(count - 1);
        let last = ((to / PIECE) as usize + 3).min(count);
        Way { points: Vec::new(), from, pieces: vec![Piece::default(); last - from], spare: [0.0; 2], count, first: s <= 0.0 }
    }

    /// The way before it, which goes on.
    pub fn after(&mut self, before: &Way) {
        if before.points.is_empty() {
            return;
        }
        let from = before.points.len().saturating_sub(LATELY);
        self.points = before.points[from..].to_vec();
        self.first = before.first && from == 0;
    }

    /// The nozzle goes on to `at`, `s` mm from the start of the path.
    pub fn go(&mut self, s: f32, at: [f32; 2], dir: [f32; 2]) {
        if let Some(p) = self.points.last() {
            let far = (at[0] - p.at[0]).hypot(at[1] - p.at[1]);
            let (from, step) = (p.s / PIECE, (s - p.s) / PIECE);
            for k in (from as usize).max(self.from)..((from + step) as usize + 1).min(self.from + self.pieces.len()) {
                let within = (from + step).min(k as f32 + 1.0) - from.max(k as f32);
                self.pieces[k - self.from].long += far * (within / step.max(1e-6)).clamp(0.0, 1.0);
            }
        }
        self.points.push(Point { s, at, dir });
    }

    /// Forgets all plastic so far, but not the way.
    pub fn empty(&mut self) {
        self.pieces.fill(Piece::default());
        self.spare = [0.0; 2];
    }

    /// Finds the nearest place for a cell and counts it there. Gives the number of the piece within the path.
    pub fn count(&mut self, l: &Laid) -> u32 {
        let from = self.points.len().saturating_sub(LATELY);
        let (mut near, mut best) = (from, f32::INFINITY);
        for (i, p) in self.points.iter().enumerate().skip(from) {
            let d = (l.at[0] - p.at[0]) * (l.at[0] - p.at[0]) + (l.at[1] - p.at[1]) * (l.at[1] - p.at[1]);
            // The later one, where two are as near.
            if d <= best {
                (near, best) = (i, d);
            }
        }
        let Some(p) = self.points.get(near) else { return self.from as u32 };
        let d = [l.at[0] - p.at[0], l.at[1] - p.at[1]];
        let (along, aside) = (d[0] * p.dir[0] + d[1] * p.dir[1], d[1] * p.dir[0] - d[0] * p.dir[1]);
        if near == 0 && along < 0.0 && self.first {
            self.spare[0] += l.volume;
            return 0;
        }
        if near + 1 == self.points.len() && along > 0.0 {
            self.spare[1] += l.volume;
            return ((p.s / PIECE) as usize).min(self.count - 1) as u32;
        }
        // Shared between two pieces, by how near their middles are.
        let (step, far) = match near.checked_sub(1).map(|k| self.points[k]) {
            Some(q) => (p.s - q.s, (p.at[0] - q.at[0]).hypot(p.at[1] - q.at[1]).max(1e-4)),
            None => (PIECE, PIECE),
        };
        let last = self.from + self.pieces.len() - 1;
        let s = ((p.s + step * (along / far).clamp(-1.0, 1.0)) / PIECE - 0.5).clamp(self.from as f32, last as f32);
        let k = (s as usize).min(last);
        let f = s - k as f32;
        for (k, share) in [(k, 1.0 - f), (k + 1, f)] {
            let Some(piece) = self.pieces.get_mut(k - self.from) else { continue };
            let v = l.volume * share;
            piece.volume += v;
            piece.aside += v * aside;
            piece.room += v * l.room;
            piece.above += l.above * share;
            (0..LAYERS).for_each(|i| piece.temps[i] += v * l.temps[i]);
        }
        k as u32
    }
}

/// How many pieces a path of `long` mm has.
fn pieces(long: f32) -> usize {
    (long / PIECE).ceil().max(1.0) as usize
}

/// One path from where the nozzle begins to lay until it stops.
#[derive(Default)]
pub(super) struct Trail {
    pieces: Vec<Piece>,
    /// Plastic before the start and past the end, mm³.
    pub spare: [f32; 2],
    long: f32,
    /// Number of the first piece among those of all paths, from 1 on.
    pub base: u32,
}

impl Trail {
    /// A path of `long` mm whose first piece has the number `base`.
    pub fn new(base: u32, long: f32) -> Self {
        Trail { pieces: vec![Piece::default(); pieces(long)], spare: [0.0; 2], long, base }
    }

    /// Number of the first piece of the next path.
    pub fn next(&self) -> u32 {
        self.base + self.pieces.len() as u32
    }

    /// Adds what lies beside a stretch of it, `share` times as much.
    pub fn add(&mut self, way: &Way, share: f32) {
        for (p, w) in self.pieces[way.from..].iter_mut().zip(&way.pieces) {
            p.volume += share * w.volume;
            p.aside += share * w.aside;
            p.room += share * w.room;
            p.above += share * w.above;
            (0..LAYERS).for_each(|i| p.temps[i] += share * w.temps[i]);
            p.long += w.long;
        }
        (0..2).for_each(|k| self.spare[k] += share * way.spare[k]);
    }

    /// Plastic between two places of the way, mm³.
    pub fn volume(&self, [from, to]: [f32; 2]) -> f32 {
        let last = self.pieces.len().min((to / PIECE).ceil() as usize);
        let within = |k: usize| {
            let [a, b] = [k as f32 * PIECE, ((k + 1) as f32 * PIECE).min(self.long)];
            ((b.min(to) - a.max(from)) / (b - a).max(1e-6)).clamp(0.0, 1.0)
        };
        (((from / PIECE) as usize).min(last)..last).map(|k| within(k) * self.pieces[k].volume).sum()
    }

    /// The cross-section at `s` mm of the way.
    pub fn section(&self, s: f32) -> Section {
        let (mut long, mut sum) = (0.0f32, Piece::default());
        let reach = (OVER / PIECE) as usize + 1;
        let mid = (s / PIECE - 0.5).max(0.0);
        for k in (mid as usize).saturating_sub(reach)..(mid as usize + reach + 2).min(self.pieces.len()) {
            let weight = (1.0 - (k as f32 - mid).abs() * PIECE / OVER).max(0.0);
            let p = &self.pieces[k];
            long += weight * p.long;
            sum.volume += weight * p.volume;
            sum.aside += weight * p.aside;
            sum.room += weight * p.room;
            sum.above += weight * p.above;
            (0..LAYERS).for_each(|i| sum.temps[i] += weight * p.temps[i]);
        }
        let v = if sum.volume > 1e-6 { sum.volume } else { f32::INFINITY };
        Section {
            area: sum.volume / long.max(0.2 * PIECE),
            aside: sum.aside / v,
            room: sum.room / v,
            above: sum.above / v,
            temps: sum.temps.map(|t| t / v),
        }
    }
}
