//! What a filament in the air can run into. Close below the nozzle these are the lines as they lie, with their round sides; further
//! down it is enough to know where each column has plastic.

use layerlens_beads::Bead;

use crate::strand::mix;

/// Cell of the columns, mm, and of the lists of lines.
const CELL: f32 = 0.25;
const LIST: f32 = 1.0;
/// Room around the print for what rolls off it, mm.
const MARGIN: f32 = 15.0;
/// The plate goes on so far beyond that, mm; there it is empty but for what is known line by line.
const BEYOND: f32 = 45.0;
/// Lines are kept this far below the layer in progress, mm; from a little less on the columns count.
const KEEPS: f32 = 3.0;
const DEEP: f32 = 2.5;
/// Plastic in a column with less air between than this is one, mm.
const JOINS: f32 = 0.1;
/// A step this high is still climbed, mm; higher it is a wall.
const CLIMBS: f32 = 0.6;
/// No line is wider than twice this, mm.
const WIDEST: f32 = 0.6;

/// One line that lies: a flat body with round sides.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Slab {
    a: [f32; 3],
    b: [f32; 3],
    /// Half its height, and half of the flat part of its width, mm.
    round: f32,
    flat: f32,
    /// Number of the piece of strand it is, 0 for a line.
    pub piece: u32,
}

impl Slab {
    fn new(a: [f32; 3], b: [f32; 3], width: f32, height: f32) -> Self {
        Slab { a, b, round: 0.5 * height, flat: 0.5 * (width - height).max(0.0), piece: 0 }
    }

    fn top(&self) -> f32 {
        self.a[2].max(self.b[2]) + self.round
    }

    /// How far its surface is from a point, below 0 inside, and the way out.
    pub fn gap(&self, p: [f32; 3]) -> (f32, [f32; 3]) {
        let d = [0, 1, 2].map(|k| self.b[k] - self.a[k]);
        let flat = d[0] * d[0] + d[1] * d[1];
        let all = flat + d[2] * d[2];
        let f = if all > 1e-12 { ((0..3).map(|k| (p[k] - self.a[k]) * d[k]).sum::<f32>() / all).clamp(0.0, 1.0) } else { 0.0 };
        let mut r = [0, 1, 2].map(|k| p[k] - mix(self.a[k], self.b[k], f));
        if self.flat > 0.0 && flat > 1e-12 {
            let long = flat.sqrt();
            let side = [-d[1] / long, d[0] / long];
            let aside = (r[0] * side[0] + r[1] * side[1]).clamp(-self.flat, self.flat);
            (r[0], r[1]) = (r[0] - side[0] * aside, r[1] - side[1] * aside);
        }
        let way = r[0].hypot(r[1]).hypot(r[2]);
        let out = if way > 1e-5 { r.map(|v| v / way) } else { [0.0, 0.0, 1.0] };
        (way - self.round, out)
    }
}

/// One column of the print: how high plastic stands from the layers before, and what this layer put on it.
#[derive(Clone, Copy, Default)]
struct Cell {
    top: f32,
    /// This layer's number + 1, and its top.
    layer: u32,
    now: f32,
}

/// What lies.
pub(crate) struct Ground {
    low: [f32; 2],
    size: [usize; 2],
    cells: Vec<Cell>,
    /// Where each column has plastic, from the plate up: bottom and top of every stretch.
    columns: Vec<Vec<[f32; 2]>>,
    lists: Vec<Vec<Slab>>,
    wide: [usize; 2],
    /// The layer in progress and its top, mm.
    layer: u32,
    level: f32,
    /// How many points of strands there have been.
    pieces: u32,
}

impl Ground {
    /// An empty plate with room for `beads`.
    pub fn new(beads: &[Bead]) -> Self {
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in beads.iter().flat_map(|b| [b.a, b.b]) {
            for k in 0..2 {
                low[k] = low[k].min(p[k] - MARGIN);
                high[k] = high[k].max(p[k] + MARGIN);
            }
        }
        let size = [0, 1].map(|k| ((high[k] - low[k]).max(0.0) / CELL) as usize + 1);
        let wide = size.map(|n| (n as f32 * CELL / LIST) as usize + 1);
        let count = size[0] * size[1];
        Ground {
            low,
            size,
            cells: vec![Cell::default(); count],
            columns: vec![Vec::new(); count],
            lists: vec![Vec::new(); wide[0] * wide[1]],
            wide,
            layer: 0,
            level: 0.0,
            pieces: 0,
        }
    }

    /// A layer begins or goes on: its number and its top.
    pub fn begin(&mut self, layer: u32, level: f32) {
        (self.layer, self.level) = (layer, level);
    }

    /// Whether a point is above the plate.
    pub fn covers(&self, p: [f32; 3]) -> bool {
        self.inside([p[0], p[1]], BEYOND)
    }

    /// Whether a point is above the columns, or `more` mm beside them at most.
    fn inside(&self, p: [f32; 2], more: f32) -> bool {
        (0..2).all(|k| p[k] >= self.low[k] - more && p[k] <= self.low[k] + self.size[k] as f32 * CELL + more)
    }

    fn index(&self, x: f32, y: f32) -> usize {
        let at = |v: f32, k: usize| (((v - self.low[k]) / CELL).max(0.0) as usize).min(self.size[k] - 1);
        at(y, 1) * self.size[0] + at(x, 0)
    }

    /// The top of everything below the layer in progress at a point.
    pub fn below(&self, x: f32, y: f32) -> f32 {
        let c = &self.cells[self.index(x, y)];
        if c.layer == self.layer + 1 { c.top } else { c.top.max(c.now) }
    }

    /// What is above and below a point that was at height `z`, as far as the lines close by do not say: the top of the plastic
    /// it stands on, or infinite inside a wall, and the underside of what is above.
    pub fn around(&self, p: [f32; 3], z: f32) -> (f32, f32) {
        if !self.inside([p[0], p[1]], 0.0) {
            return (0.0, f32::INFINITY);
        }
        let cut = self.level - DEEP;
        let mut roof = f32::INFINITY;
        for [low, high] in self.columns[self.index(p[0], p[1])].iter().rev() {
            if *low >= cut {
                continue;
            }
            // The upper part of what reaches up to the nozzle is known line by line.
            let high = if *high > cut && *high <= self.level + 1.0 { cut } else { *high };
            if high <= z + CLIMBS {
                return (high, roof);
            }
            if *low < z {
                return (f32::INFINITY, roof);
            }
            roof = *low;
        }
        (0.0, roof)
    }

    /// The lines within `far` mm of a point.
    pub fn near(&self, p: [f32; 3], far: f32, out: &mut Vec<Slab>) {
        out.clear();
        let reach = far + WIDEST;
        let at = |v: f32, k: usize| (((v - self.low[k]) / LIST).max(0.0) as usize).min(self.wide[k] - 1);
        for y in at(p[1] - reach, 1)..=at(p[1] + reach, 1) {
            for x in at(p[0] - reach, 0)..=at(p[0] + reach, 0) {
                let list = &self.lists[y * self.wide[0] + x];
                out.extend(list.iter().filter(|s| s.top() > p[2] - far && s.a[2].min(s.b[2]) - s.round < p[2] + far && s.gap(p).0 < far));
            }
        }
    }

    fn list(&mut self, s: Slab) {
        let long = (s.b[0] - s.a[0]).hypot(s.b[1] - s.a[1]);
        let n = (long / (0.5 * LIST)).ceil().max(1.0) as usize;
        let mut last = usize::MAX;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let at = |k: usize| (((mix(s.a[k], s.b[k], f) - self.low[k]) / LIST).max(0.0) as usize).min(self.wide[k] - 1);
            let i = at(1) * self.wide[0] + at(0);
            if i == last {
                continue;
            }
            last = i;
            let list = &mut self.lists[i];
            if list.len() == list.capacity() && list.len() >= 32 {
                let gone = self.level - KEEPS;
                // Of the columns only lines are part.
                list.retain(|s| s.piece > 0 || s.top() > gone);
            }
            list.push(s);
        }
    }

    /// Plastic from `low` to `high` in a column.
    fn fill(&mut self, i: usize, low: f32, high: f32) {
        let column = &mut self.columns[i];
        let from = column.iter().rposition(|s| s[1] < low - JOINS).map_or(0, |k| k + 1);
        let to = from + column[from..].iter().take_while(|s| s[0] <= high + JOINS).count();
        let all = column[from..to].iter().fold([low, high], |a, s| [a[0].min(s[0]), a[1].max(s[1])]);
        column.splice(from..to, [all]);
    }

    /// A line of the layer in progress lies where it was meant to.
    pub fn lay(&mut self, b: &Bead) {
        let (w, h) = (0.5 * (b.width[0] + b.width[1]), 0.5 * (b.height[0] + b.height[1]));
        self.list(Slab::new(b.a, b.b, w, h));
        let top = 0.5 * (b.a[2] + b.b[2] + h);
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]).max(1e-6);
        let n = (len / 0.2).ceil().max(1.0) as usize;
        for k in 0..n {
            let f = (k as f32 + 0.5) / n as f32;
            for o in [-0.4, 0.0, 0.4] {
                let i = self.index(b.a[0] + d[0] * f - d[1] / len * o * w, b.a[1] + d[1] * f + d[0] / len * o * w);
                self.fill(i, top - h, top);
                self.put(i, [top - h, top]);
            }
        }
    }

    fn put(&mut self, i: usize, [low, top]: [f32; 2]) {
        let c = &mut self.cells[i];
        if low < self.level - 0.5 * CLIMBS && top < self.level - 0.5 * CLIMBS {
            c.top = c.top.max(top); // it fell onto what the next line of this layer is laid on
        } else if c.layer == self.layer + 1 {
            c.now = c.now.max(top);
        } else {
            *c = Cell { top: c.top.max(c.now), layer: self.layer + 1, now: top };
        }
    }

    /// Numbers a point of a strand.
    pub fn number(&mut self) -> u32 {
        self.pieces += 1;
        self.pieces
    }

    /// The round piece of strand with that number lies there.
    pub fn rod(&mut self, a: [f32; 3], b: [f32; 3], d: f32, piece: u32) {
        self.list(Slab { piece, ..Slab::new(a, b, d, d) });
        for f in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let p = [0, 1, 2].map(|k| mix(a[k], b[k], f));
            let r = 0.5 * d;
            for (dx, dy) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                let up = r * if dx == 0.0 && dy == 0.0 { 1.0 } else { 0.5 };
                if self.inside([p[0] + dx, p[1] + dy], 0.0) {
                    let i = self.index(p[0] + dx, p[1] + dy);
                    self.put(i, [p[2] - up, p[2] + up]);
                }
            }
        }
    }

    /// Takes everything away where `gone` says so.
    pub fn clear(&mut self, gone: &dyn Fn(f32, f32) -> bool) {
        let (size, low) = (self.size, self.low);
        for (i, c) in self.cells.iter_mut().enumerate() {
            let at = |n: usize, k: usize| low[k] + (n as f32 + 0.5) * CELL;
            if gone(at(i % size[0], 0), at(i / size[0], 1)) {
                *c = Cell::default();
                self.columns[i].clear();
            }
        }
        for l in &mut self.lists {
            l.retain(|s| !gone(0.5 * (s.a[0] + s.b[0]), 0.5 * (s.a[1] + s.b[1])));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: [f32; 3], b: [f32; 3]) -> Bead {
        Bead { a, b, width: [0.42; 2], height: [0.2; 2], joint: [0.0; 2], layer: 0, filament: 0, feature: 0, flags: 0, gloss: 128 }
    }

    #[test]
    fn a_strand_goes_under_a_roof_and_not_through_walls() {
        let mut g = Ground::new(&[line([0.0, 0.0, 20.0], [150.0, 0.0, 20.0])]);
        g.begin(100, 20.0);
        let i = g.index(5.0, 0.0);
        g.fill(i, 10.0, 12.0);
        g.fill(i, 12.05, 13.0);
        g.fill(i, 0.0, 1.0);
        assert_eq!(g.columns[i], [[0.0, 1.0], [10.0, 13.0]]);
        let around = |z: f32| g.around([5.0, 0.0, z], z);
        assert_eq!(around(5.0), (1.0, 10.0));
        assert_eq!(around(12.0).0, f32::INFINITY);
        assert_eq!(around(14.0), (13.0, f32::INFINITY));
    }

    #[test]
    fn a_line_is_as_wide_as_it_is_and_round_at_its_sides() {
        let s = Slab::new([0.0, 0.0, 0.1], [10.0, 0.0, 0.1], 0.42, 0.2);
        assert!((s.gap([5.0, 0.31, 0.1]).0 - 0.1).abs() < 1e-5);
        assert!((s.gap([5.0, 0.0, 0.4]).0 - 0.2).abs() < 1e-5);
        assert!((s.gap([10.3, 0.0, 0.1]).0 - 0.2).abs() < 1e-5);
        let (gap, out) = s.gap([5.0, 0.11 + 0.3, 0.1 + 0.4]);
        assert!((gap - 0.4).abs() < 1e-5 && (out[1] - 0.6).abs() < 1e-4 && (out[2] - 0.8).abs() < 1e-4);
    }

    #[test]
    fn only_lines_close_by_are_found() {
        let lines: Vec<Bead> = (0..40).map(|l| line([0.0, 0.0, 0.2 * l as f32 + 0.1], [10.0, 0.0, 0.2 * l as f32 + 0.1])).collect();
        let mut g = Ground::new(&lines);
        for (l, b) in lines.iter().enumerate() {
            g.begin(l as u32, 0.2 * (l + 1) as f32);
            g.lay(b);
        }
        let mut near = Vec::new();
        g.near([5.0, 0.5, 8.1], 0.5, &mut near);
        assert!(!near.is_empty() && near.iter().all(|s| s.top() > 7.5), "{near:?}");
        g.near([5.0, 3.0, 8.1], 0.5, &mut near);
        assert!(near.is_empty());
        assert!((g.below(5.0, 0.0) - 7.8).abs() < 1e-4 && g.below(5.0, 4.0) == 0.0);
    }
}
