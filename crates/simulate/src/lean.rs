//! How firmly every part of the print stands: how far it gives way when the nozzle drags on its top, and how hard one has to
//! push to break it off the plate. A tall thin tower does both easily.
//!
//! The plan is cut into slabs, and what is connected in a slab is an island that stands on one below. Each island is a piece of
//! a beam: its section says how it bends, and three sums carry that up to any height.

use layerlens_beads::{Bead, BeadPrint, STRING};

/// Cell and height of a slab, mm; larger for a print that would need more than so many.
const CELL: f32 = 1.0;
const MOST: usize = 24_000_000;
/// A cell with less plastic than this is air.
const EMPTY: f32 = 0.08;
/// Nothing: no island.
const NONE: u32 = u32::MAX;

/// One island.
#[derive(Clone, Copy, Debug)]
struct Island {
    /// `Σ dz/(E·I)`, times z, times z²; so a push at height H moves it by `H²·a − 2H·b + c` per newton.
    bends: [f64; 3],
    /// Which contact with the plate it stands on.
    root: u32,
}

/// The contact of a body with the plate: its area, first and second moments, and its extent.
#[derive(Clone, Copy, Debug)]
struct Contact {
    area: f64,
    first: [f64; 2],
    second: [f64; 2],
    low: [f32; 2],
    high: [f32; 2],
}

/// The whole print.
pub(crate) struct Stands {
    low: [f32; 2],
    cell: f32,
    size: [usize; 3],
    /// Island of every cell, slab by slab.
    of: Vec<u32>,
    islands: Vec<Island>,
    /// Bodies that have grown together point to one of them.
    joined: Vec<u32>,
    contacts: Vec<Contact>,
}

/// How a spot of the print stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stand {
    /// How far it gives way, mm/N.
    pub gives: f32,
    /// The body, for [`Stands::body`].
    pub body: u32,
    /// Push at its height that breaks it off the plate, N, for a grip of 1 MPa.
    pub holds: f32,
}

fn counts(b: &Bead) -> bool {
    b.flags & STRING == 0
}

impl Stands {
    /// `stiff`: modulus of the solid plastic, MPa.
    pub fn new(print: &BeadPrint, stiff: f32) -> Option<Self> {
        let ends = || print.beads.iter().filter(|b| counts(b)).flat_map(|b| [b.a, b.b]);
        let low = ends().fold([f32::INFINITY; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        let high = ends().fold([f32::NEG_INFINITY; 3], |m, p| [m[0].max(p[0]), m[1].max(p[1]), m[2].max(p[2])]);
        if !(low[0].is_finite() && high[0].is_finite()) {
            return None;
        }
        let mut cell = CELL;
        let size = loop {
            let size = [high[0] - low[0], high[1] - low[1], high[2]].map(|l| (l / cell) as usize + 1);
            if size.iter().product::<usize>() <= MOST {
                break size;
            }
            cell *= 1.1;
        };
        let mut s = Stands { low, cell, size, of: vec![NONE; size.iter().product()], islands: Vec::new(), joined: Vec::new(), contacts: Vec::new() };
        let slab = size[0] * size[1];
        // One slab after the other, so that only one needs its amounts in memory.
        let mut full = vec![0.0f32; slab];
        let mut layer = 0;
        for z in 0..size[2] {
            full.fill(0.0);
            while layer < print.layers.len() && (((print.layers[layer][0] - 0.5 * print.layers[layer][1]) / cell) as usize) <= z {
                print.layer(layer).iter().filter(|b| counts(b)).for_each(|b| s.fill(b, &mut full));
                layer += 1;
            }
            s.slab(z, &full, stiff);
        }
        Some(s)
    }

    fn fill(&self, b: &Bead, full: &mut [f32]) {
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]);
        let n = (2.0 * len / self.cell).ceil().max(1.0) as usize;
        let part = b.width[0] * b.height[0] * len / (n as f32 * self.cell.powi(3));
        for k in 0..n {
            let f = (k as f32 + 0.5) / n as f32;
            full[self.column([b.a[0] + d[0] * f, b.a[1] + d[1] * f])] += part;
        }
    }

    fn column(&self, p: [f32; 2]) -> usize {
        let at = |k: usize| (((p[k] - self.low[k]) / self.cell).max(0.0) as usize).min(self.size[k] - 1);
        at(1) * self.size[0] + at(0)
    }

    /// Finds the islands of slab `z`.
    fn slab(&mut self, z: usize, full: &[f32], stiff: f32) {
        let [nx, ny, _] = self.size;
        let slab = nx * ny;
        let mut open = Vec::new();
        for start in (0..slab).filter(|c| full[*c] > EMPTY) {
            if self.of[z * slab + start] != NONE {
                continue;
            }
            let id = self.islands.len() as u32;
            self.of[z * slab + start] = id;
            open.push(start);
            let mut cells = Vec::new();
            while let Some(c) = open.pop() {
                cells.push(c);
                let (x, y) = (c % nx, c / nx);
                for (inside, n) in [(x > 0, c.wrapping_sub(1)), (x + 1 < nx, c + 1), (y > 0, c.wrapping_sub(nx)), (y + 1 < ny, c + nx)] {
                    if inside && full[n] > EMPTY && self.of[z * slab + n] == NONE {
                        self.of[z * slab + n] = id;
                        open.push(n);
                    }
                }
            }
            let island = self.island(z, &cells, full, stiff);
            self.islands.push(island);
        }
    }

    fn island(&mut self, z: usize, cells: &[usize], full: &[f32], stiff: f32) -> Island {
        let (slab, cell) = (self.size[0] * self.size[1], f64::from(self.cell));
        let mut c = Contact { area: 0.0, first: [0.0; 2], second: [0.0; 2], low: [f32::INFINITY; 2], high: [f32::NEG_INFINITY; 2] };
        for &i in cells {
            let area = f64::from(full[i].min(1.0)) * cell * cell;
            c.area += area;
            for (k, n) in [i % self.size[0], i / self.size[0]].into_iter().enumerate() {
                let p = (n as f64 + 0.5) * cell;
                c.first[k] += area * p;
                c.second[k] += area * (p * p + cell * cell / 12.0);
                c.low[k] = c.low[k].min(p as f32 - 0.5 * self.cell);
                c.high[k] = c.high[k].max(p as f32 + 0.5 * self.cell);
            }
        }
        if z == 0 {
            let root = self.contacts.len() as u32;
            self.contacts.push(c);
            self.joined.push(root);
            return Island { bends: self.piece(z, &c, stiff, [0.0; 3]), root };
        }
        // What it stands on: the stiffest of all counts, and all of them are one body from here on.
        let below = (z - 1) * slab;
        let mut under: Vec<u32> = cells.iter().map(|i| self.of[below + i]).filter(|n| *n != NONE).collect();
        under.sort_unstable();
        under.dedup();
        let height = z as f64 * cell;
        let gives = |b: &[f64; 3]| height * height * b[0] - 2.0 * height * b[1] + b[2];
        let mut best: Option<[f64; 3]> = None;
        let mut root = NONE;
        for u in under {
            let island = self.islands[u as usize];
            if best.is_none_or(|b| gives(&island.bends) < gives(&b)) {
                best = Some(island.bends);
            }
            let own = self.body(island.root);
            root = if root == NONE { own } else { self.join(root, own) };
        }
        match best {
            Some(b) => Island { bends: self.piece(z, &c, stiff, b), root },
            // It begins in the air: nobody can say how it stands.
            None => Island { bends: [0.0; 3], root: NONE },
        }
    }

    /// Adds the bending of one slab with the section `c` to what is below.
    fn piece(&self, z: usize, c: &Contact, stiff: f32, below: [f64; 3]) -> [f64; 3] {
        let inertia = (0..2).map(|k| c.second[k] - c.first[k] * c.first[k] / c.area.max(1e-9)).fold(f64::INFINITY, f64::min).max(1e-3);
        let (dz, at) = (f64::from(self.cell), (z as f64 + 0.5) * f64::from(self.cell));
        let one = dz / (f64::from(stiff) * inertia);
        [below[0] + one, below[1] + one * at, below[2] + one * at * at]
    }

    /// The body a contact belongs to by now.
    pub fn body(&self, mut root: u32) -> u32 {
        while root != NONE && self.joined[root as usize] != root {
            root = self.joined[root as usize];
        }
        root
    }

    fn join(&mut self, a: u32, b: u32) -> u32 {
        if a == b || b == NONE {
            return a;
        }
        if a == NONE {
            return b;
        }
        let (to, from) = (a.min(b), a.max(b));
        self.joined[from as usize] = to;
        let f = self.contacts[from as usize];
        let t = &mut self.contacts[to as usize];
        t.area += f.area;
        for k in 0..2 {
            t.first[k] += f.first[k];
            t.second[k] += f.second[k];
            t.low[k] = t.low[k].min(f.low[k]);
            t.high[k] = t.high[k].max(f.high[k]);
        }
        to
    }

    fn island_at(&self, p: [f32; 3]) -> Option<Island> {
        let z = ((p[2] / self.cell).max(0.0) as usize).min(self.size[2] - 1);
        let id = self.of[z * self.size[0] * self.size[1] + self.column([p[0], p[1]])];
        self.islands.get(id as usize).copied()
    }

    /// The body at a point.
    pub fn body_at(&self, p: [f32; 3]) -> Option<u32> {
        self.island_at(p).map(|i| self.body(i.root)).filter(|b| *b != NONE)
    }

    /// How the plastic at a point stands. `None` in the air.
    pub fn at(&self, p: [f32; 3]) -> Option<Stand> {
        let island = self.island_at(p)?;
        let body = self.body(island.root);
        let c = self.contacts.get(body as usize)?;
        let h = f64::from(p[2]);
        // The weaker way over.
        let weakest = (0..2)
            .map(|k| {
                let middle = c.first[k] / c.area.max(1e-9);
                let edge = (middle - f64::from(c.low[k])).max(f64::from(c.high[k]) - middle).max(1e-3);
                (c.second[k] - c.first[k] * middle).max(0.0) / edge
            })
            .fold(f64::INFINITY, f64::min);
        let gives = (h * h * island.bends[0] - 2.0 * h * island.bends[1] + island.bends[2]).max(0.0);
        Some(Stand { gives: gives as f32, body, holds: (weakest / h.max(0.5)) as f32 })
    }

    /// The side of a body's foot it falls over, along the axis `k` towards + or −, mm.
    pub fn edge(&self, body: u32, k: usize, up: bool) -> f32 {
        let c = &self.contacts[body as usize];
        self.low[k] + if up { c.high[k] } else { c.low[k] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Square towers `wide` mm wide at some places, `tall` mm high.
    fn towers(at: &[f32], wide: f32, tall: f32) -> BeadPrint {
        let mut print = BeadPrint { layer_starts: vec![0], ..Default::default() };
        for l in 0..(tall / 0.2).round() as usize {
            for x in at {
                for i in 0..(wide / 0.5).round() as usize {
                    let y = 0.25 + i as f32 * 0.5;
                    let z = l as f32 * 0.2 + 0.1;
                    print.beads.push(Bead {
                        a: [*x, y, z],
                        b: [x + wide - 1e-3, y, z],
                        width: [0.5; 2],
                        height: [0.2; 2],
                        joint: [0.0; 2],
                        layer: l as u16,
                        filament: 0,
                        feature: 0,
                        flags: 0,
                        gloss: 128,
                    });
                }
            }
            print.layer_starts.push(print.beads.len() as u32);
            print.layers.push([(l + 1) as f32 * 0.2, 0.2]);
        }
        print
    }

    #[test]
    fn a_tower_gives_way_as_a_beam_and_breaks_off_by_its_foot() {
        let s = Stands::new(&towers(&[0.0, 30.0], 5.0, 60.0), 3000.0).expect("stands");
        let top = s.at([2.0, 2.0, 60.0]).expect("plastic");
        // F·L³/(3·E·I) and the section modulus a³/6.
        let known = 60f32.powi(3) / (3.0 * 3000.0 * 5f32.powi(4) / 12.0);
        assert!((top.gives / known - 1.0).abs() < 0.12, "{} against {known}", top.gives);
        assert!((top.holds / (125.0 / 6.0 / 60.0) - 1.0).abs() < 0.12, "{}", top.holds);
        assert!(s.at([2.0, 2.0, 5.0]).expect("plastic").gives < 0.01 * top.gives);
        assert_ne!(top.body, s.at([32.0, 2.0, 60.0]).expect("plastic").body);
        assert_eq!(s.at([15.0, 2.0, 30.0]), None);
    }
}
