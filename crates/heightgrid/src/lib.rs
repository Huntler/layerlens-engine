//! # layerlens-heightgrid
//!
//! Prints a [`HeightGrid`] (a grid of columns, each a whole number of layers tall, with filament swaps at given layers)
//! the way a slicer would: every layer gets two perimeter loops and ±45° infill. The result is [`Toolpaths`], the input
//! of the voxeliser.
//!
//! The outline of a layer is the stepped outline of its cells, with convex corners rounded and inner corners filled, both
//! with about half the nozzle's width (convex ones come out up to 0.1 mm rounder). Details narrower than a line are kept, although a real printer might drop them.
//!
//! There are no seams and no travels, so the renderer draws neither seam marks nor strings.
#![deny(missing_docs)]

mod contour;
mod field;

use std::f32::consts::FRAC_1_SQRT_2;

use field::Field;
use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Tool, Toolpaths};
use rayon::prelude::*;

/// An extrusion line is a little wider than the nozzle: 0.45 mm for 0.4 mm, as slicers do. The renderer draws the lines on
/// top surfaces with the same ratio; with another one they look dashed.
const LINE_PER_NOZZLE: f32 = 1.125;

/// The print as a grid of columns. Cell (0, 0) of `layers` is the corner at x = 0 and the largest y.
#[derive(Clone, Copy, Debug)]
pub struct HeightGrid<'a> {
    /// Cells along x and y.
    pub size: [usize; 2],
    /// Cell size along x and y in mm.
    pub cell: [f32; 2],
    /// Layer height in mm.
    pub layer_mm: f32,
    /// How many layers tall each cell is, row by row from the largest y down (the row order of an image). 0 is empty.
    pub layers: &'a [u16],
    /// Filament swaps: the next filament starts after this many layers. At most 15.
    pub swaps: &'a [u16],
    /// Nozzle diameter in mm.
    pub nozzle_mm: f32,
}

/// Turns the grid into toolpaths, one corner at the origin. Filament 0 prints the first layer.
///
/// # Panics
/// If `layers` does not have one entry per cell, if a size is not a positive number, or with more than 15 swaps.
pub fn toolpaths(grid: &HeightGrid<'_>) -> Toolpaths {
    let [nx, ny] = grid.size;
    assert_eq!(grid.layers.len(), nx * ny, "one layer count per cell");
    let sizes = [grid.cell[0], grid.cell[1], grid.layer_mm, grid.nozzle_mm];
    assert!(sizes.iter().all(|v| v.is_finite() && *v > 0.0), "sizes must be positive");
    assert!(grid.swaps.len() <= 15, "at most 16 filaments");

    // The footprint changes only where some column ends, so layers between two column heights share one.
    let mut tops: Vec<u16> = grid.layers.iter().copied().filter(|&n| n > 0).collect();
    tops.sort_unstable();
    tops.dedup();
    let starts = std::iter::once(0).chain(tops.iter().copied());
    let groups: Vec<(u16, u16)> = starts.zip(tops.iter().copied()).collect();
    let layers = groups.par_iter().flat_map_iter(|&(from, to)| print_group(grid, from, to)).collect();

    let mut paths = Toolpaths {
        layers,
        tools: vec![Tool::default(); grid.swaps.len() + 1],
        header: Header { nozzle_diameter: grid.nozzle_mm, layer_height: Some(grid.layer_mm), ..Default::default() },
        bounds: Bounds::EMPTY,
        model_bounds: Bounds::EMPTY,
        report: Report::default(),
        motion: None,
        objects: Vec::new(),
    };
    paths.update_bounds();
    paths
}

/// Layers `from..to`, which all have the same footprint.
fn print_group(grid: &HeightGrid<'_>, from: u16, to: u16) -> Vec<Layer> {
    let w = grid.nozzle_mm * LINE_PER_NOZZLE;
    let cells = Cells::new(grid, from);
    let field = Field::new(&cells, grid.nozzle_mm);
    let under = coverage(&cells, w, field::radius(&cells, grid.nozzle_mm));
    let mut walls = Vec::new();
    for (inset, feature) in [(1.5 * w, Feature::InnerWall), (0.5 * w, Feature::OuterWall)] {
        for points in contour::loops(&field, inset, 0.02 * grid.nozzle_mm) {
            let ends = points.iter().zip(points.iter().cycle().skip(1));
            walls.extend(ends.map(|(&a, &b)| (a, b, feature)));
        }
    }
    (from..to)
        .map(|k| {
            let filament = grid.swaps.iter().filter(|&&n| n <= k).count() as u8;
            let z = Z { top: f32::from(k + 1) * grid.layer_mm, height: grid.layer_mm };
            // Where lines overlap, the voxeliser shows the last one: the perimeters.
            let mut segments: Vec<Segment> = under.iter().map(|&(a, b, lw, f)| line(a, b, lw, f, z)).collect();
            infill(&field, &cells, w, k, z, &mut segments);
            segments.extend(walls.iter().map(|&(a, b, f)| line(a, b, w, f, z)));
            for s in &mut segments {
                s.filament = filament;
            }
            Layer { z_top: z.top, height: z.height, segments, ..Default::default() }
        })
        .collect()
}

/// Where a layer sits in Z: its top and its height, both in mm.
#[derive(Clone, Copy)]
struct Z {
    top: f32,
    height: f32,
}

/// A line yet to become a segment: its ends, its width and its feature; the layer gives it its Z.
type Line = ([f32; 2], [f32; 2], f32, Feature);

fn line(a: [f32; 2], b: [f32; 2], width: f32, feature: Feature, z: Z) -> Segment {
    Segment { a, b, width, filament: 0, feature, seam_start: false, z_top: z.top, height: z.height }
}

/// The cells printed on one layer, rows counted up from y = 0.
struct Cells {
    size: [usize; 2],
    cell: [f32; 2],
    filled: Vec<bool>,
}

impl Cells {
    fn new(grid: &HeightGrid<'_>, k: u16) -> Self {
        let filled = grid.layers.chunks(grid.size[0]).rev().flatten().map(|&n| n > k).collect();
        Cells { size: grid.size, cell: grid.cell, filled }
    }

    /// Whether the cell is printed. Cells outside the grid are not.
    fn at(&self, i: isize, row: isize) -> bool {
        let [nx, ny] = self.size;
        i >= 0 && row >= 0 && (i as usize) < nx && (row as usize) < ny && self.filled[row as usize * nx + i as usize]
    }
}

/// Lines one cell wide under everything else. They fill what is too narrow for a perimeter or lies between the lines:
/// a run along x through every row, and runs along y where the row's run is short, because a chain of short runs would
/// leave notches between its round ends. `r` is the radius of the outline's corners.
fn coverage(cells: &Cells, w: f32, r: f32) -> Vec<Line> {
    let ([nx, ny], [cw, ch]) = (cells.size, cells.cell);
    let mut out = Vec::new();
    let mut short = vec![false; nx * ny];
    for row in 0..ny {
        let y = (row as f32 + 0.5) * ch;
        // How far a run's round end stays from the side of its last cell: further at a corner, to fit the corner's arc.
        let gap =
            |i: usize| if cells.at(i as isize, row as isize - 1) == cells.at(i as isize, row as isize + 1) { ch / 2.0 } else { r.max(ch / 2.0) };
        for (from, to) in runs(nx, |i| cells.filled[row * nx + i]) {
            let (a, b) = (from as f32 * cw + gap(from), to as f32 * cw - gap(to - 1));
            let mid = (from + to) as f32 * cw / 2.0;
            out.push(([a.min(mid), y], [b.max(mid), y], ch, Feature::SolidInfill));
            if (to - from) as f32 * cw < 2.0 * w {
                short[row * nx + from..row * nx + to].fill(true);
            }
        }
    }
    for i in 0..nx {
        let x = (i as f32 + 0.5) * cw;
        let gap =
            |row: usize| if cells.at(i as isize - 1, row as isize) == cells.at(i as isize + 1, row as isize) { cw / 2.0 } else { r.max(cw / 2.0) };
        for (from, to) in runs(ny, |row| short[row * nx + i]) {
            // Reach into the printed cells next to the run, so no notch is left there either.
            let (below, above) = (cells.at(i as isize, from as isize - 1), cells.at(i as isize, to as isize));
            let a = from as f32 * ch + if below { -ch / 2.0 } else { gap(from) };
            let b = to as f32 * ch + if above { ch / 2.0 } else { -gap(to - 1) };
            if b > a {
                out.push(([x, a], [x, b], cw, Feature::SolidInfill));
            }
        }
    }
    out
}

/// The ranges of `0..n` where `on` holds.
fn runs(n: usize, on: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for i in 0..=n {
        match (i < n && on(i), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// Diagonal lines inside the perimeters, turned by 90° on every other layer. They run on under the inner perimeter, so
/// no gap is left beside it.
fn infill(field: &Field, cells: &Cells, w: f32, k: u16, z: Z, out: &mut Vec<Segment>) {
    let inset = 1.5 * w;
    // A hair wider than their distance, so nothing under them shows where two lines touch.
    let width = 1.002 * w;
    let feature = if k == 0 { Feature::Bottom } else { Feature::SolidInfill };
    let size = [cells.size[0] as f32 * cells.cell[0], cells.size[1] as f32 * cells.cell[1]];
    let side = if k.is_multiple_of(2) { FRAC_1_SQRT_2 } else { -FRAC_1_SQRT_2 };
    // Line n keeps p · across = (n + ½) w.
    let (across, along) = ([FRAC_1_SQRT_2, side], [FRAC_1_SQRT_2, -side]);
    let (lo, hi) = ((size[1] * side).min(0.0), size[0] * FRAC_1_SQRT_2 + (size[1] * side).max(0.0));
    let step = field.step[0].min(field.step[1]);
    for n in (lo / w).floor() as i32..=(hi / w).ceil() as i32 {
        let c = (n as f32 + 0.5) * w;
        let at = |t: f32| [across[0] * c + along[0] * t, across[1] * c + along[1] * t];
        // The part of the line over the grid: each axis bounds t.
        let span = |axis: usize| {
            let (a, b) = (-across[axis] * c / along[axis], (size[axis] - across[axis] * c) / along[axis]);
            (a.min(b), a.max(b))
        };
        let ((x0, x1), (y0, y1)) = (span(0), span(1));
        let (t0, t1) = (x0.max(y0), x1.min(y1));
        if t0 >= t1 {
            continue;
        }
        let steps = ((t1 - t0) / step).ceil() as u32;
        let (mut last, mut start) = ((t0, f32::MIN), None);
        for s in 0..=steps + 1 {
            let t = t0 + s as f32 * step;
            let d = if s > steps { f32::MIN } else { field.depth_at(at(t)) - inset };
            let cross = || if last.1 <= f32::MIN || d <= f32::MIN { last.0.max(t0) } else { last.0 + (t - last.0) * last.1 / (last.1 - d) };
            match (d >= 0.0, start) {
                (true, None) => start = Some(cross()),
                (false, Some(from)) => {
                    out.push(line(at(from), at(cross()), width, feature, z));
                    start = None;
                }
                _ => {}
            }
            last = (t, d);
        }
    }
}
