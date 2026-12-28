//! The part as the nozzle finds it: a map of the height of its top in the fine cells of the melt film, and of when it was laid. It
//! is kept in tiles, so that only what is printed on takes room.
//!
//! A column counts as full up to its top. Melt that fills a cell raises it by its own volume, so nothing is lost over many layers.

use std::collections::HashMap;

use rayon::prelude::*;

/// Cells along a side of a tile.
const SIDE: i32 = 64;

struct Tile {
    top: Vec<f32>,
    time: Vec<f32>,
    owner: Vec<u32>,
}

impl Tile {
    fn empty() -> Self {
        let count = (SIDE * SIDE) as usize;
        Tile { top: vec![f32::NEG_INFINITY; count], time: vec![f32::NEG_INFINITY; count], owner: vec![0; count] }
    }
}

/// A bit for every cell of a tile.
type Rows = [u64; SIDE as usize];

/// Cells to look at again, each once.
#[derive(Default)]
pub(super) struct Marks {
    tiles: HashMap<[i32; 2], Rows>,
}

impl Marks {
    /// Marks the square of cells up to `wide` around one.
    pub fn around(&mut self, [x, y]: [i32; 2], wide: i32) {
        for ty in (y - wide).div_euclid(SIDE)..=(y + wide).div_euclid(SIDE) {
            for tx in (x - wide).div_euclid(SIDE)..=(x + wide).div_euclid(SIDE) {
                let within = |c: i32, t: i32| [(c - wide - t * SIDE).max(0), (c + wide - t * SIDE).min(SIDE - 1)];
                let ([x0, x1], [y0, y1]) = (within(x, tx), within(y, ty));
                let row = (u64::MAX >> (SIDE - 1 - (x1 - x0))) << x0;
                let rows = self.tiles.entry([tx, ty]).or_insert([0; SIDE as usize]);
                rows[y0 as usize..=y1 as usize].iter_mut().for_each(|r| *r |= row);
            }
        }
    }
}

/// The map.
#[derive(Default)]
pub(super) struct Land {
    tiles: HashMap<[i32; 2], Tile>,
}

impl Land {
    fn place(cell: [i32; 2]) -> ([i32; 2], usize) {
        let [x, y] = cell.map(|c| c.rem_euclid(SIDE));
        (cell.map(|c| c.div_euclid(SIDE)), (y * SIDE + x) as usize)
    }

    /// What is in the cells from `low` on, `size` of them along x and y: top, time and owner, row by row.
    pub fn copy(&self, low: [i32; 2], size: [usize; 2], to: &mut [(f32, f32, u32)]) {
        to.fill((f32::NEG_INFINITY, f32::NEG_INFINITY, 0));
        let high = [0, 1].map(|k| low[k] + size[k] as i32 - 1);
        for ty in low[1].div_euclid(SIDE)..=high[1].div_euclid(SIDE) {
            for tx in low[0].div_euclid(SIDE)..=high[0].div_euclid(SIDE) {
                let Some(t) = self.tiles.get(&[tx, ty]) else { continue };
                let [x0, x1] = [low[0].max(tx * SIDE), high[0].min(tx * SIDE + SIDE - 1)];
                for y in low[1].max(ty * SIDE)..=high[1].min(ty * SIDE + SIDE - 1) {
                    let from = ((y - ty * SIDE) * SIDE + x0 - tx * SIDE) as usize;
                    let at = (y - low[1]) as usize * size[0] + (x0 - low[0]) as usize;
                    for k in 0..(x1 - x0 + 1) as usize {
                        to[at + k] = (t.top[from + k], t.time[from + k], t.owner[from + k]);
                    }
                }
            }
        }
    }

    /// Sets many cells: the last one counts. Those of a tile that follow each other are quick.
    pub fn lay(&mut self, spots: impl Iterator<Item = ([i32; 2], f32, f32, u32)>) {
        let mut spots = spots.map(|(cell, top, time, owner)| (Self::place(cell), top, time, owner)).peekable();
        while let Some(&((tile, _), ..)) = spots.peek() {
            let t = self.tiles.entry(tile).or_insert_with(Tile::empty);
            while let Some(((_, i), top, time, owner)) = spots.next_if(|s| s.0.0 == tile) {
                (t.top[i], t.time[i], t.owner[i]) = (top, time, owner);
            }
        }
    }

    /// Finds new tops for the marked cells: `top` gets the middle of a cell of `size` mm. When they were laid and by what stays.
    pub fn renew(&mut self, marks: &Marks, size: f32, top: &(dyn Fn([f32; 2]) -> f32 + Sync)) {
        let tiles: Vec<_> = marks.tiles.iter().collect();
        let of = |(tile, rows): &(&[i32; 2], &Rows)| {
            let mut new = Vec::new();
            for (y, row) in rows.iter().enumerate() {
                for x in (0..SIDE).filter(|x| row >> x & 1 == 1) {
                    let cell = [tile[0] * SIDE + x, tile[1] * SIDE + y as i32];
                    new.push((y * SIDE as usize + x as usize, top(cell.map(|c| (c as f32 + 0.5) * size))));
                }
            }
            (**tile, new)
        };
        let new: Vec<_> = tiles.par_iter().map(of).collect();
        for (tile, tops) in new {
            let t = self.tiles.entry(tile).or_insert_with(Tile::empty);
            tops.into_iter().for_each(|(i, top)| t.top[i] = top);
        }
    }

    /// Changes the top of every cell that has one: `each` gets its middle, given cells of `size` mm, and what is there.
    pub fn change(&mut self, size: f32, each: &dyn Fn([f32; 2], f32) -> f32) {
        for (at, t) in &mut self.tiles {
            for (i, top) in t.top.iter_mut().enumerate().filter(|(_, top)| top.is_finite()) {
                let (x, y) = (i as i32 % SIDE, i as i32 / SIDE);
                *top = each([at[0] * SIDE + x, at[1] * SIDE + y].map(|c| (c as f32 + 0.5) * size), *top);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Land {
        /// Top of the plastic in a cell, mm, and when it was laid, s: below everything where there is none.
        fn at(&self, cell: [i32; 2]) -> (f32, f32) {
            let (tile, i) = Self::place(cell);
            self.tiles.get(&tile).map_or((f32::NEG_INFINITY, f32::NEG_INFINITY), |t| (t.top[i], t.time[i]))
        }

        /// The piece of a line that lies on top there ([`Trail`](super::trail::Trail) numbers them), 0 for none.
        fn owner(&self, cell: [i32; 2]) -> u32 {
            let (tile, i) = Self::place(cell);
            self.tiles.get(&tile).map_or(0, |t| t.owner[i])
        }

        fn set(&mut self, cell: [i32; 2], top: f32, time: f32, owner: u32) {
            let (tile, i) = Self::place(cell);
            let t = self.tiles.entry(tile).or_insert_with(Tile::empty);
            (t.top[i], t.time[i], t.owner[i]) = (top, time, owner);
        }
    }

    #[test]
    fn only_marked_cells_are_renewed() {
        let (mut land, mut marks) = (Land::default(), Marks::default());
        land.lay([([-70, 5], 1.0, 2.0, 3), ([-59, 5], 1.0, 2.0, 3), ([-58, 5], 1.0, 2.0, 3)].into_iter());
        marks.around([-64, 0], 5);
        marks.around([-64, 1], 4);
        land.renew(&marks, 1.0, &|p| 100.0 * p[0] + p[1]);
        for y in -10..10 {
            for x in -80..-50 {
                let marked = (-69..=-59).contains(&x) && (-5..=5).contains(&y);
                let laid = y == 5 && [-70, -59, -58].contains(&x);
                let top = if marked { 100.0 * (x as f32 + 0.5) + y as f32 + 0.5 } else { f32::NEG_INFINITY };
                assert_eq!(land.at([x, y]).0, if laid && !marked { 1.0 } else { top }, "{x} {y}");
                assert_eq!(land.owner([x, y]), if laid { 3 } else { 0 });
            }
        }
    }

    #[test]
    fn a_cell_keeps_its_height_on_both_sides_of_zero() {
        let mut land = Land::default();
        for (k, cell) in [[0, 0], [-1, -1], [-64, 63], [64, -65]].into_iter().enumerate() {
            assert_eq!(land.at(cell).0, f32::NEG_INFINITY);
            land.set(cell, k as f32, 1.0, 1);
        }
        assert_eq!([[0, 0], [-1, -1], [-64, 63], [64, -65]].map(|c| land.at(c).0), [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(land.at([1, 0]).0, f32::NEG_INFINITY);
        let mut all = vec![(0.0, 0.0, 7); 130 * 131];
        land.copy([-65, -66], [130, 131], &mut all);
        for y in 0..131 {
            for x in 0..130 {
                let cell = [x as i32 - 65, y as i32 - 66];
                assert_eq!((all[y * 130 + x].0, all[y * 130 + x].2), (land.at(cell).0, land.owner(cell)), "{cell:?}");
            }
        }
    }
}
