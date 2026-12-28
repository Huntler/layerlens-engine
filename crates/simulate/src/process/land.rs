//! The part as the nozzle finds it: a map of the height of its top in the fine cells of the melt film, and of when it was laid. It
//! is kept in tiles, so that only what is printed on takes room.
//!
//! A column counts as full up to its top. Melt that fills a cell raises it by its own volume, so nothing is lost over many layers.

use std::collections::HashMap;

/// Cells along a side of a tile.
const SIDE: i32 = 64;

struct Tile {
    top: Vec<f32>,
    time: Vec<f32>,
    owner: Vec<u32>,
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

    /// Top of the plastic in a cell, mm, and when it was laid, s: below everything where there is none.
    pub fn at(&self, cell: [i32; 2]) -> (f32, f32) {
        let (tile, i) = Self::place(cell);
        self.tiles.get(&tile).map_or((f32::NEG_INFINITY, f32::NEG_INFINITY), |t| (t.top[i], t.time[i]))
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

    /// The piece of a line that lies on top there ([`Trail`](super::trail::Trail) numbers them), 0 for none.
    pub fn owner(&self, cell: [i32; 2]) -> u32 {
        let (tile, i) = Self::place(cell);
        self.tiles.get(&tile).map_or(0, |t| t.owner[i])
    }

    pub fn set(&mut self, cell: [i32; 2], top: f32, time: f32, owner: u32) {
        let (tile, i) = Self::place(cell);
        let count = (SIDE * SIDE) as usize;
        let t = self.tiles.entry(tile).or_insert_with(|| Tile {
            top: vec![f32::NEG_INFINITY; count],
            time: vec![f32::NEG_INFINITY; count],
            owner: vec![0; count],
        });
        (t.top[i], t.time[i], t.owner[i]) = (top, time, owner);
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
