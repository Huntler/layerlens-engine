//! Stress in the growing part: every new slab of the print sets hot and shrinks on what is below it, which holds it and is
//! bent by it. A coarse grid of elastic cells is solved each time a slab is complete, with only the load that came new. The
//! next slab is laid flat on the bent part, so a point moves only by what happens after it was laid.
//!
//! The plate holds by springs that let go where they are pulled too hard; what they carried then bends the part on. At the
//! end everything cools to the room and shrinks once more, now free to slide.
//!
//! The grid needs only the plan of the print, so this runs beside the process and is applied at its end.

use layerlens_beads::{Bead, BeadPrint, Note, NoteKind, SEAM, STRING};
use layerlens_toolpath::{Cancel, Feature};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::heat::Air;
use crate::lanes::{F8, WIDE, fast};
use crate::materials::MaterialProps;

/// Smallest cell, mm; it grows until the print has no more than so many.
const CELL: f32 = 2.0;
const MOST: usize = 110_000;
/// A cell with less plastic than this is air.
const EMPTY: f32 = 0.06;
/// How much a plastic gets wider when it is pressed flat (typical).
const POISSON: f64 = 0.36;
/// Share of the stress that is left once the plastic has crept (estimated: it sets slowly, close to where it is soft).
const RELAX: f32 = 0.35;
/// Stiffness of the plate's sheet, MPa per mm (estimated), and the pull at which plastic comes off it at an adhesion of 1,
/// MPa (estimated, so that a 10 cm plate of PLA stays down on a warm bed and lifts on a cold one).
const SHEET: f32 = 40.0;
const GRIPS: f32 = 1.2;
/// A plate this far below the softening temperature holds a third as well, K (after Spoerk et al. 2018: adhesion rises
/// steeply towards the glass transition).
const COOLS: f32 = 25.0;
/// Rounds in which the plate may let go after each slab.
const ROUNDS: usize = 6;
/// The solver stops at this share of the load, or after so many steps.
const EXACT: f64 = 2e-3;
const STEPS: usize = 260;
/// Nodes that a thread takes at least.
const SHARE: usize = 512;
/// A foot that has lost this share of its contact is worth a word.
const LETS: f32 = 0.05;
/// Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance, mm.
const LONGEST: f32 = 5.0;
const TOLERANCE: f32 = 0.004;
/// Beyond this the picture would show a print that has failed already, mm.
const FAR: f32 = 6.0;

/// Stiffness of a cube of 1 mm with a modulus of 1 MPa, and the forces it exerts per unit of shrinking.
struct Element {
    stiff: [[f32; 24]; 24],
    shrinks: [f32; 24],
}

/// Corners of a cell in the order of the matrices.
const CORNERS: [[usize; 3]; 8] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [1, 1, 0], [0, 0, 1], [1, 0, 1], [0, 1, 1], [1, 1, 1]];

impl Element {
    /// Eight nodes with three bending modes inside (Wilson), which are solved for beforehand: without them a wall one cell thick
    /// would be far too stiff.
    fn new() -> Self {
        let (l, m) = (POISSON / ((1.0 + POISSON) * (1.0 - 2.0 * POISSON)), 0.5 / (1.0 + POISSON));
        const N: usize = 33;
        let mut k = [[0.0f64; N]; N];
        let mut f = [0.0f64; N];
        let g = 0.5 / 3f64.sqrt();
        for at in CORNERS {
            let p = at.map(|c| if c == 0 { -g } else { g });
            // Slopes of the 8 corner functions and the 3 bending modes.
            let mut slope = [[0.0f64; 3]; 11];
            for (s, c) in slope.iter_mut().zip(CORNERS) {
                let sign = c.map(|c| if c == 0 { -1.0 } else { 1.0 });
                let part = [0, 1, 2].map(|i| 0.5 + sign[i] * p[i]);
                *s = [sign[0] * part[1] * part[2], sign[1] * part[0] * part[2], sign[2] * part[0] * part[1]];
            }
            for i in 0..3 {
                slope[8 + i][i] = -8.0 * p[i];
            }
            // Strain of each unknown: xx yy zz xy yz zx.
            let strain = |n: usize| {
                let ([x, y, z], mut e) = (slope[n / 3], [0.0f64; 6]);
                match n % 3 {
                    0 => (e[0], e[3], e[5]) = (x, y, z),
                    1 => (e[1], e[3], e[4]) = (y, x, z),
                    _ => (e[2], e[4], e[5]) = (z, y, x),
                }
                e
            };
            for i in 0..N {
                let a = strain(i);
                let bulk = l * (a[0] + a[1] + a[2]);
                let stress = [bulk + 2.0 * m * a[0], bulk + 2.0 * m * a[1], bulk + 2.0 * m * a[2], m * a[3], m * a[4], m * a[5]];
                f[i] += 0.125 * (stress[0] + stress[1] + stress[2]);
                for (j, k) in k[i].iter_mut().enumerate() {
                    *k += 0.125 * strain(j).iter().zip(stress).map(|(a, b)| a * b).sum::<f64>();
                }
            }
        }
        // The modes inside carry no load of their own.
        #[allow(clippy::needless_range_loop)] // row and column of one matrix
        for p in (24..N).rev() {
            for i in 0..p {
                let share = k[i][p] / k[p][p];
                for j in 0..p {
                    k[i][j] -= share * k[p][j];
                }
                f[i] -= share * f[p];
            }
        }
        Element { stiff: std::array::from_fn(|i| std::array::from_fn(|j| k[i][j] as f32)), shrinks: std::array::from_fn(|i| f[i] as f32) }
    }
}

/// The elastic grid.
struct Solid {
    low: [f32; 2],
    cell: f32,
    /// Cells in X, Y and Z.
    size: [usize; 3],
    /// Modulus of every cell, MPa.
    stiff: Vec<f32>,
    /// Springs of the nodes on the plate, N/mm, and what each carries, N.
    holds: Vec<f32>,
    carries: Vec<[f32; 3]>,
    /// Force that the last step left unbalanced, N.
    rest: Vec<[f32; 3]>,
    /// How far every node has moved since it was laid, mm.
    moved: Vec<[f32; 3]>,
    /// How far every cell is drawn out upwards, as a share: what pulls its layers apart.
    drawn: Vec<f32>,
    element: Element,
}

/// The bent print.
pub(crate) struct Bent {
    low: [f32; 2],
    cell: f32,
    size: [usize; 3],
    moved: Vec<[f32; 3]>,
    /// Share of the contact with the plate that came off, and the largest lift, mm.
    pub loose: f32,
    pub lift: f32,
    /// Per slab: its lower and upper height, mm, the strongest pull between its layers, MPa, and where that is.
    pub pulls: Vec<([f32; 2], f32, [f32; 3])>,
    /// The share by which all of it is smaller, and about which point, mm.
    shrunk: (f32, [f32; 2]),
}

/// The nodes and cells with plastic in the lowest slabs, one after the other: most of the box round a print is air. Lists of the nodes in here
/// are in the order of the whole grid, plane by plane.
struct Live {
    /// Number in the whole grid, and where every plane begins, with the end of the last.
    nodes: Vec<u32>,
    planes: Vec<usize>,
    /// The same for the cells and slabs: the corners, as places in `nodes`, and the stiffness, N/mm.
    cells: Vec<([u32; 8], f32)>,
    slabs: Vec<usize>,
    /// Springs of the nodes on the plate, N/mm.
    holds: Vec<f32>,
    /// One over the diagonal of the stiffness, and the little hold in it for what hangs on nothing.
    turned: Vec<f32>,
    firm: f32,
}

impl Live {
    fn new(solid: &Solid, tall: usize) -> Self {
        let (slab, plan) = (solid.size[0] * solid.size[1], solid.plan());
        let mut diagonal = vec![0.0f32; plan * (tall + 1)];
        let (mut cells, mut slabs) = (Vec::new(), vec![0]);
        for s in 0..tall {
            for c in (s * slab..(s + 1) * slab).filter(|c| solid.stiff[*c] > 0.0) {
                let corners = solid.corners(c);
                corners.iter().for_each(|n| diagonal[*n] += solid.stiff[c] * solid.cell * solid.element.stiff[0][0]);
                cells.push((corners.map(|n| n as u32), solid.stiff[c] * solid.cell));
            }
            slabs.push(cells.len());
        }
        let firm = diagonal.iter().copied().fold(0.0, f32::max) * 1e-7;
        diagonal.iter_mut().zip(&solid.holds).for_each(|(d, h)| *d += h);
        let (mut nodes, mut planes, mut places) = (Vec::new(), vec![0], vec![0u32; diagonal.len()]);
        for z in 0..=tall {
            for n in (z * plan..(z + 1) * plan).filter(|n| diagonal[*n] > 0.0) {
                places[n] = nodes.len() as u32;
                nodes.push(n as u32);
            }
            planes.push(nodes.len());
        }
        cells.iter_mut().flat_map(|c| &mut c.0).for_each(|n| *n = places[*n as usize]);
        let turned = nodes.iter().map(|n| 1.0 / (diagonal[*n as usize] + firm)).collect();
        let holds = nodes[..planes[1]].iter().map(|n| solid.holds[*n as usize]).collect();
        Live { nodes, planes, cells, slabs, holds, turned, firm }
    }

    /// What a list for the whole grid has for these nodes.
    fn take(&self, all: &[[f32; 3]]) -> Vec<[f32; 3]> {
        self.nodes.iter().map(|n| all[*n as usize]).collect()
    }

    /// The nodes of every plane.
    fn split<'a, T>(&self, mut all: &'a mut [T]) -> Vec<&'a mut [T]> {
        let mut out = Vec::with_capacity(self.planes.len());
        for p in self.planes.windows(2) {
            let (plane, rest) = all.split_at_mut(p[1] - p[0]);
            out.push(plane);
            all = rest;
        }
        out
    }

    /// Plane by plane and then in order: the same on any number of threads.
    fn dot(&self, a: &[[f32; 3]], b: &[[f32; 3]]) -> f64 {
        let part = |p: &[usize]| {
            let both = a[p[0]..p[1]].iter().zip(&b[p[0]..p[1]]);
            both.map(|(a, b)| f64::from(a[0] * b[0] + a[1] * b[1] + a[2] * b[2])).sum::<f64>()
        };
        self.planes.par_windows(2).map(part).collect::<Vec<f64>>().iter().sum::<f64>()
    }

    /// Forces that `u` causes in the cells and in the springs.
    fn resist(&self, element: &Element, u: &[[f32; 3]], out: &mut [[f32; 3]]) {
        self.split(out).into_par_iter().enumerate().for_each(|(z, out)| {
            fast(
                #[inline(always)]
                || self.plane(element, z, u, out),
            );
        });
    }

    /// Every plane of nodes gathers from the slab below it and the one above it.
    #[inline(always)]
    fn plane(&self, element: &Element, z: usize, u: &[[f32; 3]], out: &mut [[f32; 3]]) {
        out.fill([0.0; 3]);
        let from = self.planes[z];
        for (first, s) in [(4, z.wrapping_sub(1)), (0, z)] {
            let Some(ends) = self.slabs.get(s..).and_then(|s| s.get(..2)) else { continue };
            for (corners, e) in &self.cells[ends[0]..ends[1]] {
                let mut v = [0.0f32; 24];
                for (k, n) in corners.iter().enumerate() {
                    v[3 * k..3 * k + 3].copy_from_slice(&u[*n as usize]);
                }
                let v = [0, 1, 2].map(
                    #[inline(always)]
                    |k| F8::load(&v, k * WIDE),
                );
                for k in first..first + 4 {
                    let at = &mut out[corners[k] as usize - from];
                    for (i, at) in at.iter_mut().enumerate() {
                        let row = &element.stiff[3 * k + i];
                        let sum = F8::load(row, 0) * v[0] + F8::load(row, WIDE) * v[1] + F8::load(row, 2 * WIDE) * v[2];
                        *at += e * sum.0.iter().sum::<f32>();
                    }
                }
            }
        }
        if z == 0 {
            for ((o, h), u) in out.iter_mut().zip(&self.holds).zip(u) {
                (0..3).for_each(|i| o[i] += h * u[i]);
            }
        }
    }
}

/// The part bent, twisted, tilted and stretched as a whole: shapes that belong together, how stiff it is against them, and its
/// answer to every one of them.
struct Bends {
    /// Along x, y and z, all shapes at a node beside each other.
    shapes: Vec<[[f32; Self::COUNT]; 3]>,
    /// Lower triangle of the stiffness as `L·Lᵀ`; 0 on the diagonal for a shape that is left out.
    stiff: [[f64; Self::COUNT]; Self::COUNT],
}

impl Bends {
    const COUNT: usize = 17;

    /// Shape `k` at a point, from −1 to 1 along the longest side.
    fn shape(k: usize, [x, y, z]: [f32; 3]) -> [f32; 3] {
        match k {
            0 => [1.0, 0.0, 0.0],
            1 => [0.0, 1.0, 0.0],
            2 => [0.0, 0.0, 1.0],
            3 => [-z, 0.0, x],
            4 => [0.0, -z, y],
            5 => [-y, x, 0.0],
            6 => [x, 0.0, 0.0],
            7 => [0.0, y, 0.0],
            8 => [0.0, 0.0, z],
            9 => [y, x, 0.0],
            10 => [-x * z, 0.0, 0.5 * x * x],
            11 => [0.0, -y * z, 0.5 * y * y],
            12 => [-y * z, -x * z, x * y],
            13 => [-x * x * z, 0.0, x * x * x / 3.0],
            14 => [0.0, -y * y * z, y * y * y / 3.0],
            15 => [-x * x * x * z, 0.0, 0.25 * x * x * x * x],
            _ => [0.0, -y * y * y * z, 0.25 * y * y * y * y],
        }
    }

    fn new(solid: &Solid, tall: usize, live: &Live) -> Self {
        let (row, plan) = (solid.size[0] + 1, solid.plan());
        let half = [solid.size[0], solid.size[1], tall].map(|n| 0.5 * n as f32);
        let scale = 1.0 / half[0].max(half[1]).max(half[2]);
        let at = |n: usize| [n % row, n % plan / row, n / plan];
        let of = |n: &u32| {
            let place = std::array::from_fn(|i| (at(*n as usize)[i] as f32 - half[i]) * scale);
            let all: [[f32; 3]; Self::COUNT] = std::array::from_fn(|k| Self::shape(k, place));
            std::array::from_fn(|i| all.map(|s| s[i]))
        };
        let mut out = Bends { shapes: live.nodes.par_iter().map(of).collect(), stiff: [[0.0; Self::COUNT]; Self::COUNT] };
        let mut push = vec![[0.0f32; 3]; live.nodes.len()];
        let a: [[f64; Self::COUNT]; Self::COUNT] = std::array::from_fn(|k| {
            let shape: Vec<[f32; 3]> = out.shapes.iter().map(|s| s.map(|s| s[k])).collect();
            live.resist(&solid.element, &shape, &mut push);
            out.along(live, &push)
        });
        // Cholesky; what hardly resists, like a part that hangs on nothing, or is a mix of others, is left out.
        #[allow(clippy::needless_range_loop)] // rows and columns
        for i in 0..Self::COUNT {
            for j in 0..=i {
                let known: f64 = (0..j).map(|k| out.stiff[i][k] * out.stiff[j][k]).sum();
                let rest = 0.5 * (a[i][j] + a[j][i]) - known;
                out.stiff[i][j] = if i == j {
                    if rest > 1e-5 * a[i][i] { rest.sqrt() } else { 0.0 }
                } else if out.stiff[j][j] > 0.0 {
                    rest / out.stiff[j][j]
                } else {
                    0.0
                };
            }
        }
        out
    }

    /// How much of every shape is in `v`.
    fn along(&self, live: &Live, v: &[[f32; 3]]) -> [f64; Self::COUNT] {
        let plane = |p: &[usize]| {
            fast(
                #[inline(always)]
                || {
                    let mut sum = [0.0f64; Self::COUNT];
                    for ([x, y, z], v) in self.shapes[p[0]..p[1]].iter().zip(&v[p[0]..p[1]]) {
                        for k in 0..Self::COUNT {
                            sum[k] += f64::from(x[k] * v[0] + y[k] * v[1] + z[k] * v[2]);
                        }
                    }
                    sum
                },
            )
        };
        // In order, so that it is the same on any number of threads.
        let all: Vec<_> = live.planes.par_windows(2).map(plane).collect();
        std::array::from_fn(|k| all.iter().map(|p| p[k]).sum())
    }

    /// Gives how the whole part gives way to the forces `left`, and every node by itself.
    fn ease(&self, live: &Live, left: &[[f32; 3]], out: &mut [[f32; 3]]) {
        let (l, mut x) = (&self.stiff, self.along(live, left));
        for i in 0..Self::COUNT {
            let known: f64 = (0..i).map(|k| l[i][k] * x[k]).sum();
            x[i] = if l[i][i] > 0.0 { (x[i] - known) / l[i][i] } else { 0.0 };
        }
        for i in (0..Self::COUNT).rev() {
            let known: f64 = (i + 1..Self::COUNT).map(|k| l[k][i] * x[k]).sum();
            x[i] = if l[i][i] > 0.0 { (x[i] - known) / l[i][i] } else { 0.0 };
        }
        let x = x.map(|x| x as f32);
        let nodes = out.par_iter_mut().with_min_len(SHARE).zip(&self.shapes).zip(left).zip(&live.turned);
        nodes.for_each(|(((o, shapes), l), t)| {
            *o = l.map(|v| v * t);
            for k in 0..Self::COUNT {
                (0..3).for_each(|i| o[i] += shapes[i][k] * x[k]);
            }
        });
    }
}

/// What the stress depends on besides the shape.
pub(crate) struct Case<'a> {
    pub cfg: &'a SimConfig,
    pub material: &'a MaterialProps,
    pub air: Air,
}

impl Case<'_> {
    /// Share by which a slab at height `z` shrinks after it has set, down to the temperature it keeps while the print goes on.
    fn shrinks(&self, z: f32) -> f32 {
        let m = self.material;
        let grown = m.polymer.crystals.filter(|c| c.half_s < 600.0).map_or(0.0, |c| 0.5 * c.shrinks);
        self.cfg.effects.warping * m.warp_tendency * RELAX * (m.expansion_per_k * (m.set_temp_c - self.air.base(z)).max(0.0) + grown)
    }

    /// Pull at which the plate lets go, MPa.
    pub fn grips(&self) -> f32 {
        let cold = ((self.material.set_temp_c - self.air.bed_c) / COOLS).max(0.0);
        GRIPS * self.cfg.printer.bed_adhesion * 3f32.powf(-cold)
    }
}

/// Whether a bead takes part.
fn counts(b: &Bead) -> bool {
    b.flags & STRING == 0 && b.feature != Feature::WipeTower as u8
}

/// Solves the whole print as it grows. `None` when there is nothing to solve or it was cancelled.
pub(crate) fn solve(print: &BeadPrint, case: &Case, cancel: &Cancel) -> Option<Bent> {
    if case.cfg.effects.warping <= 0.0 {
        return None;
    }
    let mut solid = Solid::new(print, case.material)?;
    let grips = case.grips();
    let mut before = vec![[0.0f32; 3]; solid.nodes()];
    let contact = solid.holds.iter().filter(|h| **h > 0.0).count().max(1);
    for tall in 1..=solid.size[2] {
        if cancel.is_cancelled() {
            return None;
        }
        let shrinks = case.shrinks((tall as f32 - 0.5) * solid.cell);
        let mut load = vec![[0.0f32; 3]; solid.nodes()];
        solid.pull(tall - 1..tall, |_| shrinks, &mut load);
        let slab = solid.size[0] * solid.size[1];
        solid.drawn[(tall - 1) * slab..tall * slab].fill(shrinks);
        // The last slab's answer is a good guess for the next.
        solid.advance(tall, load, &mut before);
        for _ in 0..ROUNDS {
            let Some(load) = solid.let_go(grips) else { break };
            solid.advance(tall, load, &mut vec![[0.0; 3]; before.len()]);
        }
    }
    let left = solid.holds.iter().filter(|h| **h > 0.0).count();
    let lift = solid.moved[..solid.plan()].iter().map(|m| m[2]).fold(0.0, f32::max);
    let pulls = solid.pulls();
    log::debug!(
        "stress: cells of {:.1} mm, {contact} points on the plate of which {left} hold, up to {lift:.2} mm loose, {grips:.2} MPa",
        solid.cell
    );
    let shrunk = solid.cool(case);
    Some(Bent {
        shrunk,
        pulls,
        low: solid.low,
        cell: solid.cell,
        size: solid.size,
        moved: solid.moved,
        loose: 1.0 - left as f32 / contact as f32,
        lift,
    })
}

impl Solid {
    fn new(print: &BeadPrint, material: &MaterialProps) -> Option<Self> {
        let ends = || print.beads.iter().filter(|b| counts(b)).flat_map(|b| [b.a, b.b]);
        let low = ends().fold([f32::INFINITY; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        let high = ends().fold([f32::NEG_INFINITY; 3], |m, p| [m[0].max(p[0]), m[1].max(p[1]), m[2].max(p[2])]);
        if !(low[0].is_finite() && high[0].is_finite()) {
            return None;
        }
        let mut cell = CELL;
        loop {
            let size = [(high[0] - low[0]) / cell, (high[1] - low[1]) / cell, high[2] / cell].map(|n| n as usize + 1);
            let mut full = vec![0.0f32; size.iter().product()];
            for b in print.beads.iter().filter(|b| counts(b)) {
                let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
                let len = d[0].hypot(d[1]);
                let n = (2.0 * len / cell).ceil().max(1.0) as usize;
                let part = (b.width[0] - 0.2146 * b.height[0]).max(0.0) * b.height[0] * len / (n as f32 * cell.powi(3));
                for k in 0..n {
                    let f = (k as f32 + 0.5) / n as f32;
                    let at = |v: f32, k: usize| ((v / cell).max(0.0) as usize).min(size[k] - 1);
                    let p = [at(b.a[0] + d[0] * f - low[0], 0), at(b.a[1] + d[1] * f - low[1], 1), at(b.a[2], 2)];
                    full[(p[2] * size[1] + p[1]) * size[0] + p[0]] += part;
                }
            }
            if full.iter().filter(|f| **f > EMPTY).count() > MOST {
                cell *= 1.15;
                continue;
            }
            let nodes: usize = size.iter().map(|n| n + 1).product();
            let stiff: Vec<f32> = full.iter().map(|f| if *f > EMPTY { f.min(1.0) * material.stiffness_gpa * 1e3 } else { 0.0 }).collect();
            let mut solid = Solid {
                low,
                cell,
                size,
                stiff,
                holds: vec![0.0; (size[0] + 1) * (size[1] + 1)],
                carries: vec![[0.0; 3]; (size[0] + 1) * (size[1] + 1)],
                rest: vec![[0.0; 3]; (size[0] + 1) * (size[1] + 1) * (size[2] + 1)],
                moved: vec![[0.0; 3]; nodes],
                drawn: vec![0.0; size.iter().product()],
                element: Element::new(),
            };
            for (c, full) in full.iter().enumerate().take(size[0] * size[1]) {
                if solid.stiff[c] > 0.0 {
                    // The contact of a cell is shared by its four corners.
                    let share = 0.25 * full.min(1.0) * cell * cell * SHEET;
                    solid.corners(c)[..4].iter().for_each(|n| solid.holds[*n] += share);
                }
            }
            return Some(solid);
        }
    }

    /// Nodes in one plane, and in all.
    fn plan(&self) -> usize {
        (self.size[0] + 1) * (self.size[1] + 1)
    }

    fn nodes(&self) -> usize {
        self.plan() * (self.size[2] + 1)
    }

    /// The nodes at the corners of a cell.
    fn corners(&self, c: usize) -> [usize; 8] {
        let [nx, ny, _] = self.size;
        let (x, y, z) = (c % nx, c / nx % ny, c / (nx * ny));
        CORNERS.map(|o| ((z + o[2]) * (ny + 1) + y + o[1]) * (nx + 1) + x + o[0])
    }

    /// Adds the forces of the cells in some slabs that shrink by a share, which depends on the slab.
    fn pull(&self, slabs: std::ops::Range<usize>, shrinks: impl Fn(usize) -> f32, load: &mut [[f32; 3]]) {
        let slab = self.size[0] * self.size[1];
        for c in slabs.start * slab..slabs.end * slab {
            let force = -self.stiff[c] * self.cell * self.cell * shrinks(c / slab);
            if force != 0.0 {
                for (k, n) in self.corners(c).into_iter().enumerate() {
                    (0..3).for_each(|i| load[n][i] += force * self.element.shrinks[3 * k + i]);
                }
            }
        }
    }

    /// Solves for `load` on the lowest `tall` slabs by conjugate gradients and moves everything. `guess` comes in as a first
    /// guess and goes out as the answer.
    fn advance(&mut self, tall: usize, mut load: Vec<[f32; 3]>, guess: &mut [[f32; 3]]) {
        // What the step before did not get to is not lost: many small rests add up to a bend.
        load.iter_mut().zip(&self.rest).for_each(|(l, r)| (0..3).for_each(|i| l[i] += r[i]));
        let live = Live::new(self, tall);
        let (load, mut moves) = (live.take(&load), live.take(guess));
        let mut push = vec![[0.0f32; 3]; load.len()];
        live.resist(&self.element, &moves, &mut push);
        // How much of the guess fits best.
        let fits = live.dot(&moves, &push);
        let scale = if fits > 0.0 { (live.dot(&moves, &load) / fits) as f32 } else { 0.0 };
        moves.iter_mut().for_each(|g| *g = g.map(|v| v * scale));
        let mut left: Vec<[f32; 3]> = load.iter().zip(&push).map(|(l, p)| [0, 1, 2].map(|i| l[i] - scale * p[i])).collect();
        // Steps from cell to cell hardly bend a long part as a whole, so its bends as a whole are solved for at once.
        let bends = Bends::new(self, tall, &live);
        let mut eases = vec![[0.0f32; 3]; load.len()];
        bends.ease(&live, &load, &mut eases);
        let all = live.dot(&load, &eases);
        bends.ease(&live, &left, &mut eases);
        let mut way = eases.clone();
        let mut now = live.dot(&left, &eases);
        // `a` += `b` · `by`.
        let add = |a: &mut [[f32; 3]], b: &[[f32; 3]], by: f32| {
            a.par_iter_mut().with_min_len(SHARE).zip(b).for_each(|(a, b)| (0..3).for_each(|i| a[i] += by * b[i]));
        };
        for _ in 0..STEPS {
            if now <= EXACT * EXACT * all || now <= 0.0 {
                break;
            }
            live.resist(&self.element, &way, &mut push);
            add(&mut push, &way, live.firm);
            let along = live.dot(&way, &push);
            if along <= 0.0 {
                break;
            }
            let far = (now / along) as f32;
            add(&mut moves, &way, far);
            add(&mut left, &push, -far);
            bends.ease(&live, &left, &mut eases);
            let next = live.dot(&left, &eases);
            let more = (next / now) as f32;
            way.par_iter_mut().with_min_len(SHARE).zip(&eases).for_each(|(w, e)| (0..3).for_each(|i| w[i] = e[i] + more * w[i]));
            now = next;
        }
        live.resist(&self.element, &moves, &mut push);
        for (k, n) in live.nodes.iter().map(|n| *n as usize).enumerate() {
            self.rest[n] = [0, 1, 2].map(|i| load[k][i] - push[k][i]);
            (0..3).for_each(|i| self.moved[n][i] += moves[k][i]);
            guess[n] = moves[k];
            if let Some(h) = self.holds.get(n) {
                (0..3).for_each(|i| self.carries[n][i] += h * moves[k][i]);
            }
        }
        for c in (0..tall * self.size[0] * self.size[1]).filter(|c| self.stiff[*c] > 0.0) {
            let n = self.corners(c);
            self.drawn[c] += (0..4).map(|k| guess[n[k + 4]][2] - guess[n[k]][2]).sum::<f32>() / (4.0 * self.cell);
        }
    }

    /// Takes away the springs that are pulled harder than the plate holds. Gives what they carried as a load.
    fn let_go(&mut self, grips: f32) -> Option<Vec<[f32; 3]>> {
        let mut load = Vec::new();
        for n in 0..self.holds.len() {
            let (h, c) = (self.holds[n], self.carries[n]);
            // It peels off by the pull upwards; sideways alone it takes three times as much.
            let pull = c[2].max(0.0).hypot(c[0].hypot(c[1]) / 3.0);
            if h > 0.0 && pull * SHEET > grips * h {
                if load.is_empty() {
                    load = vec![[0.0; 3]; self.moved.len()];
                }
                load[n] = c;
                (self.holds[n], self.carries[n]) = (0.0, [0.0; 3]);
            }
        }
        (!load.is_empty()).then_some(load)
    }

    /// The strongest pull between the layers of each slab.
    fn pulls(&self) -> Vec<([f32; 2], f32, [f32; 3])> {
        let [nx, ny, nz] = self.size;
        let one = |z: usize| {
            let cells = z * nx * ny..(z + 1) * nx * ny;
            let worst = cells.max_by(|a, b| (self.drawn[*a] * self.stiff[*a]).total_cmp(&(self.drawn[*b] * self.stiff[*b]))).unwrap_or(0);
            let at = [(worst % nx) as f32 + 0.5, (worst / nx % ny) as f32 + 0.5, z as f32 + 0.5].map(|v| v * self.cell);
            let height = [z as f32 * self.cell, (z + 1) as f32 * self.cell];
            (height, (self.drawn[worst] * self.stiff[worst]).max(0.0), [at[0] + self.low[0], at[1] + self.low[1], at[2]])
        };
        (0..nz).map(one).collect()
    }

    /// The print is done and cools to the room: it slides on the plate, which has let go of it by then.
    /// Gives the share and the middle, mm.
    fn cool(&mut self, case: &Case) -> (f32, [f32; 2]) {
        let m = case.material;
        let room = case.cfg.printer.ambient_c.min(m.set_temp_c);
        // What was laid shrinks in all by the way from setting to the room; the part above has gone some of it already, but laid
        // where it was meant to be. So the outline as a whole comes in by the full amount.
        let whole = case.cfg.effects.warping * m.expansion_per_k * (m.set_temp_c - room).max(0.0);
        let [nx, ny, _] = self.size;
        // Round the middle of what stands on the plate.
        let (mut middle, mut all) = ([0.0f32; 2], 0.0f32);
        for c in (0..nx * ny).filter(|c| self.stiff[*c] > 0.0) {
            middle = [middle[0] + (c % nx) as f32 + 0.5, middle[1] + (c / nx) as f32 + 0.5];
            all += 1.0;
        }
        let middle = middle.map(|v| v / all.max(1.0));
        let plan = self.plan();
        for (n, m) in self.moved.iter_mut().enumerate() {
            let (x, y, z) = (n % (nx + 1), n % plan / (nx + 1), n / plan);
            m[0] -= whole * (x as f32 - middle[0]) * self.cell;
            m[1] -= whole * (y as f32 - middle[1]) * self.cell;
            m[2] -= whole * z as f32 * self.cell;
        }
        (whole, [0, 1].map(|k| self.low[k] + middle[k] * self.cell))
    }
}

impl Bent {
    /// What came of it besides the shape: layers pulled apart, by how well each is welded (`bonds`) and the `strength` of
    /// solid plastic, MPa, and a foot that came off the plate.
    pub fn notes(&self, layers: &[[f32; 2]], bonds: &[f32], strength: f32) -> Vec<Note> {
        let mut out = Vec::new();
        if self.shrunk.0 > 0.0 {
            out.push(Note {
                kind: NoteKind::Shrunk,
                at: [self.shrunk.1[0], self.shrunk.1[1], 0.0],
                layers: [0, layers.len().saturating_sub(1) as u32],
                value: self.shrunk.0,
            });
        }
        for (height, pull, at) in &self.pulls {
            let inside = |l: &usize| layers[*l][0] > height[0] && layers[*l][0] - layers[*l][1] < height[1];
            let Some(weakest) = (1..layers.len().min(bonds.len())).filter(inside).min_by(|a, b| bonds[*a].total_cmp(&bonds[*b])) else { continue };
            let share = pull / (strength * bonds[weakest]).max(1e-3);
            if share > 1.0 {
                out.push(Note { kind: NoteKind::Crack, at: *at, layers: [weakest as u32; 2], value: share });
            }
        }
        if self.loose > LETS && self.lift > 0.05 {
            let plan = (self.size[0] + 1) * (self.size[1] + 1);
            let worst = (0..plan).max_by(|a, b| self.moved[*a][2].total_cmp(&self.moved[*b][2])).unwrap_or(0);
            let at = [(worst % (self.size[0] + 1)) as f32, (worst / (self.size[0] + 1)) as f32].map(|v| v * self.cell);
            out.push(Note { kind: NoteKind::Loose, at: [at[0] + self.low[0], at[1] + self.low[1], 0.1], layers: [0; 2], value: self.loose });
        }
        // `Solid::new` grows the cells until the print has no more than MOST of them; then say how large they are.
        if self.cell > CELL * 1.001 {
            out.push(Note { kind: NoteKind::CoarseStress, at: [0.0; 3], layers: [0, layers.len().saturating_sub(1) as u32], value: self.cell });
        }
        out
    }

    /// How far a point has moved, mm.
    fn moves(&self, p: [f32; 3]) -> [f32; 3] {
        let at = [p[0] - self.low[0], p[1] - self.low[1], p[2]].map(|v| v / self.cell);
        let cell = [0, 1, 2].map(|k| (at[k].max(0.0) as usize).min(self.size[k] - 1));
        let f = [0, 1, 2].map(|k| (at[k] - cell[k] as f32).clamp(0.0, 1.0));
        let mut out = [0.0f32; 3];
        for o in CORNERS {
            let n = ((cell[2] + o[2]) * (self.size[1] + 1) + cell[1] + o[1]) * (self.size[0] + 1) + cell[0] + o[0];
            let share: f32 = (0..3).map(|k| if o[k] == 1 { f[k] } else { 1.0 - f[k] }).product();
            (0..3).for_each(|k| out[k] += share * self.moved[n][k]);
        }
        out.map(|v| v.clamp(-FAR, FAR))
    }

    /// Bends the print.
    pub fn apply(&self, print: &mut BeadPrint) {
        let layers: Vec<Vec<Bead>> = (0..print.layers.len())
            .into_par_iter()
            .map(|l| {
                let beads = print.layer(l);
                let mut out = Vec::with_capacity(beads.len());
                for b in beads {
                    if b.feature == Feature::WipeTower as u8 { out.push(*b) } else { self.bend(b, &mut out) }
                }
                out
            })
            .collect();
        let mut starts = vec![0u32];
        let mut beads = Vec::with_capacity(print.beads.len());
        for layer in layers {
            beads.extend(layer);
            starts.push(beads.len() as u32);
        }
        (print.beads, print.layer_starts) = (beads, starts);
    }

    fn bend(&self, b: &Bead, out: &mut Vec<Bead>) {
        let point = |f: f32| {
            let p = [0, 1, 2].map(|k| b.a[k] + (b.b[k] - b.a[k]) * f);
            let m = self.moves(p);
            [0, 1, 2].map(|k| p[k] + m[k])
        };
        let (a, c, e) = (point(0.0), point(0.5), point(1.0));
        let off = (0..3).map(|k| (c[k] - 0.5 * (a[k] + e[k])).abs()).fold(0.0, f32::max);
        let long = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
        let n = if off > TOLERANCE { (long / LONGEST).ceil().max(2.0) as usize } else { 1 };
        let mut from = a;
        for k in 0..n {
            let (f, g) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let size = |v: [f32; 2]| [v[0] + (v[1] - v[0]) * f, v[0] + (v[1] - v[0]) * g];
            let to = if k + 1 == n { e } else { point(g) };
            let mut piece = Bead {
                a: from,
                b: to,
                width: size(b.width),
                height: size(b.height),
                joint: [if k == 0 { b.joint[0] } else { 0.0 }, if k + 1 == n { b.joint[1] } else { 0.0 }],
                flags: if k == 0 { b.flags } else { b.flags & !SEAM },
                ..*b
            };
            crate::surface::on_plate(&mut piece);
            out.push(piece);
            from = to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{ABS, PLA};

    /// A block of `size` mm made of lines along X.
    fn block(size: [f32; 3]) -> BeadPrint {
        let (h, w) = (0.25, 0.45);
        let layers = (size[2] / h).round() as usize;
        let mut print = BeadPrint { layer_starts: vec![0], ..Default::default() };
        for l in 0..layers {
            let z = (l as f32 + 0.5) * h;
            for i in 0..(size[1] / (w - 0.2146 * h)).round() as usize {
                let y = (i as f32 + 0.5) * (w - 0.2146 * h);
                let bead = Bead {
                    a: [0.0, y, z],
                    b: [size[0], y, z],
                    width: [w; 2],
                    height: [h; 2],
                    joint: [0.0; 2],
                    layer: l as u16,
                    filament: 0,
                    feature: 0,
                    flags: 0,
                    gloss: 128,
                };
                print.beads.push(bead);
            }
            print.layer_starts.push(print.beads.len() as u32);
            print.layers.push([(l + 1) as f32 * h, h]);
            print.layer_time.push(10.0);
        }
        print
    }

    fn solid(size: [usize; 3]) -> Solid {
        let mut s = Solid::new(&block(size.map(|n| n as f32 * 2.0 - 0.01)), &PLA).expect("something");
        s.stiff.iter_mut().for_each(|e| *e = if *e > 0.0 { 1000.0 } else { 0.0 });
        s
    }

    #[test]
    fn a_free_block_just_shrinks() {
        let mut s = solid([6, 4, 3]);
        assert_eq!(s.size, [6, 4, 3]);
        // Held at one corner only, softly.
        s.holds.fill(1e-3);
        let mut load = vec![[0.0; 3]; s.nodes()];
        s.pull(0..3, |_| 0.01, &mut load);
        let mut u = vec![[0.0; 3]; s.nodes()];
        s.advance(3, load, &mut u);
        let long = u[6][0] - u[0][0];
        assert!((long + 0.12).abs() < 0.002, "{long}");
    }

    /// A bar that is held at one end and pushed at the other bends by F·L³/(3·E·I).
    #[test]
    fn a_beam_bends_as_the_textbook_says() {
        let mut s = solid([20, 2, 2]);
        s.holds.fill(0.0);
        let mut load = vec![[0.0; 3]; s.nodes()];
        let plan = s.plan();
        // Firmly held at x = 0: springs exist only on the plate, so the end stands on it with its three planes made stiff.
        for z in 0..=2 {
            for y in 0..=2 {
                load[z * plan + y * 21 + 20][1] = 1.0 / 9.0;
            }
        }
        for y in 0..=2 {
            for x in 0..=1 {
                s.holds[y * 21 + x] = 1e6;
            }
        }
        let mut u = vec![[0.0; 3]; s.nodes()];
        (0..8).for_each(|_| s.advance(2, load.clone(), &mut u));
        let end = u[plan + 21 + 20][1];
        let known = 40f32.powi(3) / (3.0 * 1000.0 * 4f32.powi(4) / 12.0);
        println!("{end} against {known}");
        assert!((end / known - 1.0).abs() < 0.12, "{end} against {known}");
    }

    /// Two strips of the same thickness of which one shrinks bend by κ = 1.5·ε/t, t being that of both (Timoshenko).
    #[test]
    fn a_strip_that_shrinks_on_another_bends_it_as_timoshenko_says() {
        let mut s = solid([20, 2, 2]);
        s.holds.fill(1e-4);
        let mut load = vec![[0.0; 3]; s.nodes()];
        s.pull(1..2, |_| 0.01, &mut load);
        let mut u = vec![[0.0; 3]; s.nodes()];
        (0..8).for_each(|_| s.advance(2, load.clone(), &mut u));
        let lift = 0.5 * (u[21][2] + u[41][2]) - u[31][2];
        let known = 0.5 * (1.5 * 0.01 / 4.0) * 20.0 * 20.0;
        println!("{lift} against {known}");
        assert!((lift / known - 1.0).abs() < 0.05, "{lift} against {known}");
    }

    fn lifts(size: [f32; 3], material: &MaterialProps, bed_c: f32, air_c: f32) -> Bent {
        let cfg = SimConfig::default();
        let case = Case { cfg: &cfg, material, air: Air { bed_c, air_c, nozzle_c: None } };
        solve(&block(size), &case, &Cancel::new()).expect("solved")
    }

    #[test]
    fn a_warm_plate_holds_a_big_part_and_a_cold_one_does_not() {
        let warm = lifts([100.0, 60.0, 8.0], &PLA, 60.0, 25.0);
        let cold = lifts([100.0, 60.0, 8.0], &PLA, 25.0, 25.0);
        let abs = lifts([100.0, 60.0, 8.0], &ABS, 80.0, 25.0);
        let small = lifts([15.0, 15.0, 8.0], &PLA, 25.0, 25.0);
        for (n, b) in [("PLA warm", &warm), ("PLA cold", &cold), ("ABS", &abs), ("small", &small)] {
            println!("{n}: {:.3} mm, {:.0} % loose", b.lift, 100.0 * b.loose);
        }
        assert!(warm.lift < 0.05 && warm.loose == 0.0);
        assert!(cold.lift > 0.3 && abs.lift > 0.3);
        assert!(small.lift < 0.5 * cold.lift);
    }

    #[test]
    fn the_finished_part_is_a_little_small() {
        let mut print = block([100.0, 20.0, 4.0]);
        let bent = lifts([100.0, 20.0, 4.0], &PLA, 60.0, 25.0);
        bent.apply(&mut print);
        let (low, high) = print.layer(15).iter().fold((f32::INFINITY, 0.0f32), |(l, h), b| (l.min(b.a[0]), h.max(b.b[0])));
        // 68e-6/K from 60 to 25 °C: 0.24 mm.
        assert!((high - low - 99.76).abs() < 0.12, "{}", high - low);
        assert!(print.beads.iter().all(|b| b.a[2] >= 0.5 * b.height[0] - 1e-4));
    }

    /// A print so large that the cells had to grow says so; a print in the usual cells says nothing.
    #[test]
    fn a_large_print_says_that_its_cells_are_coarse() {
        let bent = |cell: f32| Bent {
            low: [0.0; 2],
            cell,
            size: [1, 1, 1],
            moved: vec![[0.0; 3]; 8],
            loose: 0.0,
            lift: 0.0,
            pulls: Vec::new(),
            shrunk: (0.0, [0.0; 2]),
        };
        let layers = [[0.5, 0.2], [1.0, 0.2]];
        let notes = bent(CELL * 1.15).notes(&layers, &[], 1.0);
        assert_eq!(notes, [Note { kind: NoteKind::CoarseStress, at: [0.0; 3], layers: [0, 1], value: CELL * 1.15 }]);
        assert!(bent(CELL).notes(&layers, &[], 1.0).is_empty());
    }

    /// Cuboids of ABS, 30 × 30 mm and 20 % full, on an open printer at 90 °C: how far they lift from the plate, against the
    /// means that Ramian et al. measured (Materials 14(22), 7070, 2021). Prints with the same settings lifted by 0.86 to 1.63 mm there.
    #[test]
    fn cuboids_lift_as_measured() {
        let table = [(30.0, 0.86), (60.0, 1.57), (90.0, 2.78), (120.0, 4.27)];
        let lift = |long: f32| {
            let mut print = block([long, 30.0, 30.0]);
            // Two lines at each side, and one in five between them.
            let many = print.layer(0).len();
            let mut k = 0;
            print.beads.retain(|_| {
                let line = k % many;
                k += 1;
                line < 2 || line + 2 >= many || line.is_multiple_of(5)
            });
            let each = (print.beads.len() / print.layers.len()) as u32;
            print.layer_starts.iter_mut().enumerate().for_each(|(l, s)| *s = l as u32 * each);
            let cfg = SimConfig::default();
            let case = Case { cfg: &cfg, material: &ABS, air: Air { bed_c: 90.0, air_c: 25.0, nozzle_c: None } };
            solve(&print, &case, &Cancel::new()).expect("solved").lift
        };
        let found: Vec<f32> = table.iter().map(|(long, _)| lift(*long)).collect();
        table.iter().zip(&found).for_each(|((long, seen), f)| println!("{long} mm long: lifts {f:.2} mm, measured {seen} mm"));
        let factor = (table.iter().zip(&found).map(|((_, seen), f)| (f / seen).ln()).sum::<f32>() / 4.0).exp();
        println!("mean factor {factor:.2}");
        assert!((factor - 1.0).abs() < 0.15, "{factor}");
        assert!(table.iter().zip(&found).all(|((_, seen), f)| (0.7..1.35).contains(&(f / seen))), "{found:?}");
    }
}
