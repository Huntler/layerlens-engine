//! How deep points lie inside a layer's outline.

use crate::Cells;

/// Signed distances (mm, positive inside) to a layer's outline, sampled on a lattice that reaches one cell past the grid.
pub(crate) struct Field {
    /// Samples along x and y.
    pub size: [usize; 2],
    /// Distance between samples in mm.
    pub step: [f32; 2],
    origin: [f32; 2],
    pub depth: Vec<f32>,
}

const NONE: u32 = u32::MAX;

/// Radius of the outline's corners: half the nozzle, at most a cell.
pub(crate) fn radius(cells: &Cells, nozzle: f32) -> f32 {
    (nozzle / 2.0).min(cells.cell[0]).min(cells.cell[1])
}

impl Field {
    pub fn new(cells: &Cells, nozzle: f32) -> Self {
        let [cw, ch] = cells.cell;
        let small = cw.min(ch);
        // shortcut: the lattice cuts the perimeters' corners, so a convex corner gets a radius of about 0.28 mm instead of
        // 0.2 mm (0.4 nozzle, 0.25 mm cells). Use a finer lattice when voxels get smaller than about 0.06 mm.
        let n = (small / (0.45 * nozzle)).ceil() as usize;
        let step = [cw / n as f32, ch / n as f32];
        let size = [(cells.size[0] + 2) * n, (cells.size[1] + 2) * n];
        let mut f = Field { size, step, origin: [step[0] * 0.5 - cw, step[1] * 0.5 - ch], depth: vec![0.0; size[0] * size[1]] };
        let outline = Outline { cells, r: radius(cells, nozzle) };
        for row in 0..cells.size[1] + 2 {
            for i in 0..cells.size[0] + 2 {
                let (ci, cr) = (i as isize - 1, row as isize - 1);
                let plain = outline.uniform(ci, cr);
                for y in row * n..(row + 1) * n {
                    for x in i * n..(i + 1) * n {
                        let p = f.point(x, y);
                        f.depth[y * size[0] + x] = plain.unwrap_or_else(|| outline.sd(ci, cr, p));
                    }
                }
            }
        }
        f.deepen(0.9 * small);
        f
    }

    /// Position of a sample.
    pub fn point(&self, x: usize, y: usize) -> [f32; 2] {
        [self.origin[0] + x as f32 * self.step[0], self.origin[1] + y as f32 * self.step[1]]
    }

    /// The depth at any point of the grid, interpolated between samples.
    pub fn depth_at(&self, p: [f32; 2]) -> f32 {
        let g = [0, 1].map(|a| ((p[a] - self.origin[a]) / self.step[a]).clamp(0.0, (self.size[a] - 2) as f32));
        let (x, y) = (g[0] as usize, g[1] as usize);
        let (fx, fy) = (g[0] - x as f32, g[1] - y as f32);
        let i = y * self.size[0] + x;
        let mix = |i: usize| self.depth[i] * (1.0 - fx) + self.depth[i + 1] * fx;
        mix(i) * (1.0 - fy) + mix(i + self.size[0]) * fy
    }

    /// [`Outline::sd`] is right only up to `near` from the outline. Further in, this finds the distance to the closest
    /// sample outside, less that sample's own distance to the outline. Two sweeps pass the closest one on from sample to
    /// sample.
    fn deepen(&mut self, near: f32) {
        let [w, h] = self.size;
        let local = self.depth.clone();
        let mut from: Vec<u32> = local.iter().enumerate().map(|(i, &d)| if d <= 0.0 && d > -near { i as u32 } else { NONE }).collect();
        let mut best = vec![f32::MAX; w * h];
        let mut visit = |x: usize, y: usize, before: [(isize, isize); 4]| {
            let i = y * w + x;
            if local[i] <= 0.0 {
                return;
            }
            for (dx, dy) in before {
                let (a, b) = (x as isize + dx, y as isize + dy);
                if a < 0 || b < 0 || a >= w as isize || b >= h as isize {
                    continue;
                }
                let q = from[b as usize * w + a as usize];
                if q == NONE {
                    continue;
                }
                let (qx, qy) = (q as usize % w, q as usize / w);
                let d = ((x as f32 - qx as f32) * self.step[0]).hypot((y as f32 - qy as f32) * self.step[1]) + local[q as usize];
                if d < best[i] {
                    from[i] = q;
                    best[i] = d;
                }
            }
        };
        for y in 0..h {
            (0..w).for_each(|x| visit(x, y, [(-1, 0), (-1, -1), (0, -1), (1, -1)]));
            (0..w).rev().for_each(|x| visit(x, y, [(1, 0); 4]));
        }
        for y in (0..h).rev() {
            (0..w).rev().for_each(|x| visit(x, y, [(1, 0), (1, 1), (0, 1), (-1, 1)]));
            (0..w).for_each(|x| visit(x, y, [(-1, 0); 4]));
        }
        // Samples near the outline keep the exact distance.
        self.depth = local.iter().zip(best).map(|(&l, b)| if l < near { l } else { b.max(near) }).collect();
    }
}

/// The stepped outline of a layer's cells, its corners rounded with radius `r` (at most a cell).
struct Outline<'a> {
    cells: &'a Cells,
    r: f32,
}

impl Outline<'_> {
    /// A far-away distance when the cell and its eight neighbours are all printed or all empty.
    fn uniform(&self, i: isize, row: isize) -> Option<f32> {
        let me = self.cells.at(i, row);
        let same = (-1..=1).all(|b| (-1..=1).all(|a| self.cells.at(i + a, row + b) == me));
        let far = self.cells.cell[0] + self.cells.cell[1];
        same.then_some(if me { far } else { -far })
    }

    /// Signed distance from `p` in cell `(i, row)` to the outline. Right near the outline only.
    ///
    /// The radius is at most a cell, so only the four corners of the point's own cell can reach it. Where two roundings
    /// overlap (a line one cell wide), both apply.
    fn sd(&self, i: isize, row: isize, p: [f32; 2]) -> f32 {
        let ([cw, ch], r) = (self.cells.cell, self.r);
        let (u, v) = (p[0] - i as f32 * cw, p[1] - row as f32 * ch);
        let f = |di: isize, dr: isize| self.cells.at(i + di, row + dr);
        let to = |c: [f32; 2]| (p[0] - c[0]).hypot(p[1] - c[1]);
        // The straight sides: the nearest side whose neighbour is the other kind.
        let me = f(0, 0);
        let sides = [(f(-1, 0), u), (f(1, 0), cw - u), (f(0, -1), v), (f(0, 1), ch - v)];
        let edge = sides.iter().filter(|(n, _)| *n != me).map(|(_, e)| *e).fold(cw + ch, f32::min);
        let mut sd = if me { edge } else { -edge };
        for (sx, sy) in [(-1isize, -1isize), (1, -1), (-1, 1), (1, 1)] {
            let c = [(i + isize::from(sx > 0)) as f32 * cw, (row + isize::from(sy > 0)) as f32 * ch];
            let (beside, above, diagonal) = (f(sx, 0), f(0, sy), f(sx, sy));
            let near = (p[0] - c[0]).abs() < r && (p[1] - c[1]).abs() < r;
            // r into this cell from the corner, and r into the diagonal cell.
            let inward = [c[0] - sx as f32 * r, c[1] - sy as f32 * r];
            let outward = [c[0] + sx as f32 * r, c[1] + sy as f32 * r];
            match (me, beside, above) {
                // A convex corner of this cell, rounded off.
                (true, false, false) if near => sd = sd.min(r - to(inward)),
                // An inner corner; its fillet lies in the diagonal cell.
                (true, true, true) if !diagonal => sd = sd.min(to(outward) - r),
                // This empty cell sits in an inner corner: the fillet fills it outside the arc.
                (false, true, true) if near => sd = sd.max(to(inward) - r),
                // The diagonal cell's rounded convex corner.
                (false, false, false) if diagonal => sd = sd.max(r - to(outward)),
                _ => {}
            }
        }
        sd
    }
}
