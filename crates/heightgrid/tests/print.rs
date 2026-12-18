//! Grids printed all the way to voxels of half a cell.

use layerlens_heightgrid::{HeightGrid, toolpaths};
use layerlens_toolpath::{Cancel, Feature};
use layerlens_voxel::{self as voxel, Budget, Resolution, Volume};

const CELL: f32 = 0.25;
const LAYER: f32 = 0.08;

struct Grid {
    size: [usize; 2],
    layers: Vec<u16>,
}

impl Grid {
    fn new(size: [usize; 2], height: impl Fn(usize, usize) -> u16) -> Self {
        let layers = (0..size[1]).flat_map(|j| (0..size[0]).map(move |i| (i, j))).map(|(i, j)| height(i, j)).collect();
        Grid { size, layers }
    }
    fn print<'a>(&'a self, swaps: &'a [u16]) -> HeightGrid<'a> {
        HeightGrid { size: self.size, cell: [CELL; 2], layer_mm: LAYER, layers: &self.layers, swaps, nozzle_mm: 0.4 }
    }
    fn volume_mm3(&self) -> f64 {
        self.layers.iter().map(|&n| f64::from(n)).sum::<f64>() * f64::from(CELL * CELL * LAYER)
    }
}

fn build(grid: &HeightGrid<'_>) -> Volume {
    voxel::build(&toolpaths(grid), Resolution::Custom(CELL / 2.0), &Budget::unlimited(), &(), &Cancel::new()).expect("voxels")
}

/// The voxel attribute at a point of layer `k`, `None` where there is no plastic.
fn at(v: &Volume, x: f32, y: f32, k: usize) -> Option<voxel::Decoded> {
    let cell = [x - v.origin[0], y - v.origin[1]].map(|d| (d / v.r).floor() as i64);
    v.solid(cell[0], cell[1], k as i64).then(|| voxel::decode(v.voxel(cell[0], cell[1], k as i64).expect("solid")))
}

/// The share of cells, over all layers, that are mostly empty where the grid has plastic or mostly full where it has
/// none. Two of a cell's four voxels are enough: a corner voxel may be rounded off or belong to a fillet.
fn wrong_cells(g: &Grid, v: &Volume) -> f64 {
    let [nx, ny] = g.size;
    let top = g.layers.iter().copied().max().unwrap_or(0);
    let mut wrong = 0;
    for k in 0..top {
        for (n, &h) in g.layers.iter().enumerate() {
            let (i, row) = ((n % nx) as f32, (ny - 1 - n / nx) as f32);
            let quarters = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
            let solid = quarters.iter().filter(|(a, b)| at(v, (i + a) * CELL, (row + b) * CELL, k as usize).is_some()).count();
            wrong += usize::from(if h > k { solid < 2 } else { solid > 2 });
        }
    }
    wrong as f64 / (g.layers.len() * top as usize) as f64
}

/// A bookmark: rounded outline, tassel hole, raised frame and a relief with steps, slopes and noise.
fn bookmark() -> Grid {
    Grid::new([100, 200], |i, j| {
        let (x, y) = ((i as f32 + 0.5) * CELL, (j as f32 + 0.5) * CELL);
        let q = [(x - 12.5).abs() - 9.5, (y - 25.0).abs() - 22.0];
        let outline = 3.0 - q[0].max(0.0).hypot(q[1].max(0.0)) - q[0].max(q[1]).min(0.0);
        let inset = outline.min((x - 12.5).hypot(y - 6.0) - 2.5);
        if inset <= 0.0 {
            return 0;
        }
        if outline < 1.0 {
            return 16;
        }
        let noise = (i * 7919 + j * 104_729) % 13 % 3;
        6 + ((x * 0.9).sin() * (y * 0.5).cos() * 4.0 + 4.0) as u16 + noise as u16
    })
}

#[test]
fn a_bookmark_has_the_volume_of_its_grid() {
    let g = bookmark();
    let v = build(&g.print(&[8, 10, 12]));
    let err = v.stats.volume_mm3 / g.volume_mm3() - 1.0;
    let wrong = wrong_cells(&g, &v);
    assert!(err.abs() < 0.005, "volume off by {:.2} %", err * 100.0);
    assert!(wrong < 0.001, "{:.3} % of cells wrong", wrong * 100.0);
    // The hole goes right through; the frame stands at full height beside it.
    for k in 0..16 {
        assert!(at(&v, 12.5, 44.0, k).is_none(), "hole on layer {k}");
        assert!(at(&v, 12.5, 49.5, k).is_some() && at(&v, 0.5, 25.0, k).is_some(), "frame on layer {k}");
    }
}

/// Columns one cell wide, alone and in lines, survive although they are narrower than a line.
#[test]
fn details_narrower_than_a_line_are_kept() {
    let g = Grid::new([60, 60], |i, j| if i % 6 == 2 || (j % 12 == 3 && i > 30) || (i % 6 == 5 && j % 6 == 5) { 4 } else { 2 });
    assert_eq!(wrong_cells(&g, &build(&g.print(&[]))), 0.0);
}

/// The volume also holds for other nozzles, and for cells that are small, large or not square.
#[test]
fn other_nozzles_and_cells_keep_the_volume() {
    let g = bookmark();
    for (cell, nozzle_mm) in [([0.25; 2], 0.2), ([0.25; 2], 0.8), ([0.1; 2], 0.4), ([1.0; 2], 0.4), ([0.25, 0.26], 0.4)] {
        let grid = HeightGrid { cell, nozzle_mm, ..g.print(&[]) };
        let v = voxel::build(&toolpaths(&grid), Resolution::Custom(cell[0] / 2.0), &Budget::unlimited(), &(), &Cancel::new()).expect("voxels");
        let want = g.volume_mm3() * f64::from(cell[0] * cell[1] / (CELL * CELL));
        let err = v.stats.volume_mm3 / want - 1.0;
        assert!(err.abs() < 0.005, "cell {cell:?}, nozzle {nozzle_mm}: volume off by {:.2} %", err * 100.0);
    }
}

#[test]
fn every_layer_has_its_filament() {
    let g = Grid::new([40, 40], |_, _| 10);
    let v = build(&g.print(&[3, 4, 8]));
    let seen: Vec<u8> = (0..10).map(|k| at(&v, 5.1, 5.1, k).expect("plastic").filament).collect();
    assert_eq!(seen, [0, 0, 0, 1, 2, 2, 2, 2, 3, 3]);
}

/// The first cell is the corner at x = 0 and the largest y.
#[test]
fn the_print_is_not_mirrored() {
    let g = Grid::new([40, 80], |i, j| if i < 10 && j < 20 { 4 } else { 1 });
    let v = build(&g.print(&[]));
    assert!(at(&v, 1.1, 18.9, 3).is_some());
    for (x, y) in [(8.9, 18.9), (1.1, 1.1), (8.9, 1.1)] {
        assert!(at(&v, x, y, 3).is_none(), "raised at {x}, {y}");
    }
}

/// Two loops along the outline, then diagonal lines that turn by 90° on the next layer.
#[test]
fn perimeters_then_diagonal_infill() {
    let g = Grid::new([80, 80], |_, _| 4);
    let v = build(&g.print(&[]));
    let get = |x, k| at(&v, x, 10.1, k).expect("plastic");
    let quarter = std::f32::consts::FRAC_PI_4;
    for k in 0..4 {
        for (x, feature) in [(0.2, Feature::OuterWall), (0.65, Feature::InnerWall)] {
            assert_eq!(get(x, k).feature, feature as u8, "x {x}");
            assert!((get(x, k).dir - 2.0 * quarter).abs() < 0.1, "along the edge");
        }
        let infill = if k % 2 == 0 { 3.0 * quarter } else { quarter };
        assert!((get(10.1, k).dir - infill).abs() < 0.1, "layer {k}: {}", get(10.1, k).dir);
    }
}

/// A square loses its corners' tips, and more of them with a wider nozzle.
#[test]
fn the_nozzle_rounds_corners() {
    let g = Grid::new([40, 40], |_, _| 1);
    let cut = |nozzle_mm| {
        let p = toolpaths(&HeightGrid { nozzle_mm, ..g.print(&[]) });
        let v = voxel::build(&p, Resolution::Custom(0.05), &Budget::unlimited(), &(), &Cancel::new()).expect("voxels");
        100.0 - v.stats.volume_mm3 / f64::from(LAYER)
    };
    let (narrow, wide) = (cut(0.2), cut(0.4));
    // An arc of half the nozzle would cut 0.034 mm² with the wide one; the sampled outline cuts about twice that.
    assert!(narrow > 0.0 && wide > 1.5 * narrow && wide < 2.2 * 0.0343, "{narrow} and {wide} mm² cut");
}

#[test]
fn an_empty_grid_prints_nothing() {
    assert!(toolpaths(&Grid::new([4, 4], |_, _| 0).print(&[])).layers.is_empty());
}
