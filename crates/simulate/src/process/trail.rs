//! What the nozzle leaves behind along its way. The melt lies in cells of the part; here each cell is counted to the place of the
//! path it is nearest to, which gives the cross-section of the line at every place: how much plastic, how far to the side, how
//! thick.

use crate::film::LAYERS;

/// Length of the pieces of the path in which the plastic is counted, mm, and over how much of it a cross-section is taken, mm.
const PIECE: f32 = 0.1;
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
/// height, what hangs, and how warm it is.
#[derive(Clone, Copy, Debug, Default)]
struct Piece {
    volume: f32,
    aside: f32,
    room: f32,
    above: f32,
    hangs: f32,
    temps: [f32; LAYERS],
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
    pub hangs: bool,
    pub temps: [f32; LAYERS],
}

/// The cross-section of a line at one place.
#[derive(Clone, Copy, Debug)]
pub(super) struct Section {
    /// mm².
    pub area: f32,
    /// How far its middle lies to the left of the nozzle's way, mm.
    pub aside: f32,
    /// Mean thickness of the room below the nozzle, mm.
    pub room: f32,
    /// Shares of it above the nozzle's height, and with nothing below.
    pub above: f32,
    pub hangs: f32,
    pub temps: [f32; LAYERS],
}

/// One path from where the nozzle begins to lay until it stops.
#[derive(Default)]
pub(super) struct Trail {
    points: Vec<Point>,
    pieces: Vec<Piece>,
    /// Plastic before the start and past the end, mm³.
    pub spare: [f32; 2],
    /// Length so far, mm.
    pub long: f32,
}

impl Trail {
    pub fn clear(&mut self) {
        self.points.clear();
        self.pieces.clear();
        (self.spare, self.long) = ([0.0; 2], 0.0);
    }

    /// The nozzle goes on by `far` mm to `at`.
    pub fn go(&mut self, far: f32, at: [f32; 2], dir: [f32; 2]) {
        self.long += far;
        self.points.push(Point { s: self.long, at, dir });
        self.pieces.resize((self.long / PIECE).ceil().max(1.0) as usize, Piece::default());
    }

    /// Counts a cell to the nearest place.
    pub fn count(&mut self, l: &Laid) {
        let from = self.points.len().saturating_sub(LATELY);
        let far = |p: &Point| (l.at[0] - p.at[0]).powi(2) + (l.at[1] - p.at[1]).powi(2);
        let (mut near, mut best) = (from, f32::INFINITY);
        for (i, p) in self.points.iter().enumerate().skip(from) {
            let d = far(p);
            // The later one, where two are as near.
            if d <= best {
                (near, best) = (i, d);
            }
        }
        let Some(p) = self.points.get(near) else { return };
        let d = [l.at[0] - p.at[0], l.at[1] - p.at[1]];
        let (along, aside) = (d[0] * p.dir[0] + d[1] * p.dir[1], d[1] * p.dir[0] - d[0] * p.dir[1]);
        if near == 0 && along < 0.0 {
            self.spare[0] += l.volume;
            return;
        }
        if near + 1 == self.points.len() && along > 0.0 {
            self.spare[1] += l.volume;
            return;
        }
        // Shared between two pieces, by how near their middles are.
        let step = if near > 0 { p.s - self.points[near - 1].s } else { PIECE };
        let s = ((p.s + along.clamp(-step, step)) / PIECE - 0.5).clamp(0.0, (self.pieces.len() - 1) as f32);
        let k = (s as usize).min(self.pieces.len() - 1);
        let f = s - k as f32;
        for (k, share) in [(k, 1.0 - f), (k + 1, f)] {
            let Some(piece) = self.pieces.get_mut(k) else { continue };
            let v = l.volume * share;
            piece.volume += v;
            piece.aside += v * aside;
            piece.room += v * l.room;
            piece.above += l.above * share;
            piece.hangs += if l.hangs { v } else { 0.0 };
            (0..LAYERS).for_each(|i| piece.temps[i] += v * l.temps[i]);
        }
    }

    /// The cross-section at `s` mm of the way.
    pub fn section(&self, s: f32) -> Section {
        let (mut long, mut sum) = (0.0f32, Piece::default());
        let reach = (OVER / PIECE) as usize + 1;
        let mid = (s / PIECE - 0.5).max(0.0);
        for k in (mid as usize).saturating_sub(reach)..(mid as usize + reach + 2).min(self.pieces.len()) {
            let weight = (1.0 - (k as f32 - mid).abs() * PIECE / OVER).max(0.0);
            let p = &self.pieces[k];
            // The last piece may be short.
            long += weight * (self.long - k as f32 * PIECE).clamp(0.0, PIECE);
            sum.volume += weight * p.volume;
            sum.aside += weight * p.aside;
            sum.room += weight * p.room;
            sum.above += weight * p.above;
            sum.hangs += weight * p.hangs;
            (0..LAYERS).for_each(|i| sum.temps[i] += weight * p.temps[i]);
        }
        let v = if sum.volume > 1e-9 { sum.volume } else { f32::INFINITY };
        Section {
            area: sum.volume.max(0.0) / long.max(0.2 * PIECE),
            aside: sum.aside / v,
            room: sum.room / v,
            above: sum.above / v,
            hangs: sum.hangs / v,
            temps: sum.temps.map(|t| t / v),
        }
    }
}
