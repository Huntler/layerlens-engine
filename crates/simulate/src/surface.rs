//! What gravity and the plastic's own volume do to a fresh surface: bridges and overhangs sag, and solid tops rise
//! where there is more plastic than room and sink where there is less.

use layerlens_beads::{Bead, BeadPrint, SEAM, STRING};
use layerlens_toolpath::Feature;
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::heat::Warmth;
use crate::lay::Funnel;
use crate::rng;

/// Cell of the pictures of a layer, mm.
const CELL: f32 = 0.2;
/// Height errors below this are not worth a cut, mm.
const TOLERANCE: f32 = 0.006;
/// A bead with this much of its width on the layer below stands firm, with this little it hangs.
const FIRM: f32 = 0.8;
const HANGS: f32 = 0.2;
/// Sag in the middle of a bridge, mm per mm² of span, for cold ground (estimated: 0.15 mm at 10 mm).
const BRIDGE: f32 = 0.0015;
/// Droop of a fully overhanging edge, in layer heights (estimated).
const DROOP: f32 = 0.3;
/// Cells of the volume balance, in picture cells.
const BALANCE: usize = 6;
/// How much of an imbalance shows as height; the rest is pressed into the layer below (estimated).
const RISE: f32 = 0.5;
/// How uneven the single lines of a top are, in layer heights (estimated).
const UNEVEN: f32 = 0.02;
/// Tags in the random hashes.
const SAG: u64 = 0x5A66;
const TOP: u64 = 0x70B5;

/// One value per cell over a rectangle.
pub(crate) struct Picture<T> {
    low: [f32; 2],
    size: [usize; 2],
    cells: Vec<T>,
}

impl<T: Copy + Default> Picture<T> {
    /// Empty, around everything in `beads`.
    pub fn around(beads: &[Bead]) -> Self {
        let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for b in beads {
            let r = b.width[0].max(b.width[1]);
            for p in [b.a, b.b] {
                for k in 0..2 {
                    low[k] = low[k].min(p[k] - r);
                    high[k] = high[k].max(p[k] + r);
                }
            }
        }
        if beads.is_empty() {
            return Picture { low: [0.0; 2], size: [0; 2], cells: Vec::new() };
        }
        let size = [0, 1].map(|k| ((high[k] - low[k]) / CELL) as usize + 1);
        Picture { low, size, cells: vec![T::default(); size[0] * size[1]] }
    }

    fn index(&self, x: f32, y: f32) -> Option<usize> {
        let (u, v) = ((x - self.low[0]) / CELL, (y - self.low[1]) / CELL);
        if u < 0.0 || v < 0.0 || u >= self.size[0] as f32 || v >= self.size[1] as f32 {
            return None;
        }
        Some(v as usize * self.size[0] + u as usize)
    }

    /// Calls `each` with the picture and the cell of points spread evenly over the bead, and the share of the bead's
    /// volume each point stands for. `round` adds the round ends, about.
    pub fn paint(&mut self, b: &Bead, round: bool, mut each: impl FnMut(&mut T, f32)) {
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]);
        if len <= 0.0 {
            return;
        }
        let across = [-d[1] / len, d[0] / len];
        let step = CELL * 0.7;
        let w = b.width[0].max(b.width[1]);
        let end = if round { 0.35 * w / len } else { 0.0 };
        let n = ((1.0 + 2.0 * end) * len / step).ceil().max(1.0);
        let m = (w / step).ceil().max(1.0);
        for i in 0..n as usize {
            let f = (i as f32 + 0.5) / n * (1.0 + 2.0 * end) - end;
            for j in 0..m as usize {
                let o = ((j as f32 + 0.5) / m - 0.5) * w;
                if let Some(c) = self.index(b.a[0] + d[0] * f + across[0] * o, b.a[1] + d[1] * f + across[1] * o) {
                    each(&mut self.cells[c], 1.0 / (n * m));
                }
            }
        }
    }
}

impl Picture<bool> {
    /// Whether there is anything at a point.
    pub fn at(&self, x: f32, y: f32) -> bool {
        self.index(x, y).is_some_and(|c| self.cells[c])
    }
}

/// The same print with every layer's beads run through `each`, in parallel.
fn per_layer(print: BeadPrint, each: impl Fn(&BeadPrint, usize) -> Option<Vec<Bead>> + Sync) -> BeadPrint {
    let done: Vec<Option<Vec<Bead>>> = (0..print.layers.len()).into_par_iter().map(|l| each(&print, l)).collect();
    let mut beads = Vec::with_capacity(print.beads.len());
    let mut layer_starts = vec![0u32];
    for (l, layer) in done.iter().enumerate() {
        beads.extend_from_slice(layer.as_deref().unwrap_or_else(|| print.layer(l)));
        layer_starts.push(beads.len() as u32);
    }
    BeadPrint { beads, layer_starts, ..print }
}

/// Bends a bead up or down: each sample is (0 to 1 along it, rise of its middle, gain in height).
fn bend(bead: &Bead, samples: &[[f32; 3]], out: &mut Vec<Bead>) {
    if samples.iter().all(|s| s[1].abs() < 1e-4 && s[2].abs() < 1e-4) {
        out.push(*bead);
        return;
    }
    let mix = |a: f32, b: f32, f: f32| a + (b - a) * f;
    let point = |s: &[f32; 3]| {
        let mut p = [0, 1, 2].map(|k| mix(bead.a[k], bead.b[k], s[0]));
        p[2] += s[1];
        p
    };
    let size = |v: [f32; 2], f: f32| mix(v[0], v[1], f);
    let mut from = 0;
    while from + 1 < samples.len() {
        let a = samples[from];
        let (mut rise, mut gain) = (Funnel::new(a[1], TOLERANCE), Funnel::new(a[2], TOLERANCE));
        let mut to = from + 1;
        for (k, s) in samples.iter().enumerate().skip(from + 1) {
            if rise.reaches(s[1], s[0] - a[0]) & gain.reaches(s[2], s[0] - a[0]) {
                to = k;
            }
            if rise.closed() || gain.closed() {
                break;
            }
        }
        let b = samples[to];
        out.push(Bead {
            a: point(&a),
            b: point(&b),
            width: [size(bead.width, a[0]), size(bead.width, b[0])],
            height: [size(bead.height, a[0]) + a[2], size(bead.height, b[0]) + b[2]],
            joint: [if from == 0 { bead.joint[0] } else { 0.0 }, if to + 1 == samples.len() { bead.joint[1] } else { 0.0 }],
            flags: if from == 0 { bead.flags } else { bead.flags & !SEAM },
            ..*bead
        });
        from = to;
    }
}

/// Whether a feature shows, or carries something that shows.
fn sags(feature: u8) -> bool {
    !matches!(Feature::from_id(feature), Feature::SparseInfill | Feature::Support | Feature::WipeTower | Feature::SkirtBrim | Feature::Ironing)
}

/// Whether a bead lies about somewhere instead of in its layer.
fn fallen(b: &Bead) -> bool {
    b.flags & STRING != 0
}

/// A look at a bead from below.
struct Look {
    bead: u32,
    f: f32,
    /// Share of the width that rests on the layer below.
    held: f32,
    /// Way since the start of the layer, mm.
    way: f32,
    /// Whether the path comes here from the look before without a gap.
    on: bool,
    drop: f32,
}

/// Lets bridges and overhanging edges sag, by up to a layer height.
pub(crate) fn sag(print: BeadPrint, warmth: &Warmth, cfg: &SimConfig) -> BeadPrint {
    let starts = print.layer_starts.clone();
    per_layer(print, |source, l| {
        let beads = source.layer(l);
        if l == 0 || beads.is_empty() {
            return None;
        }
        let below = source.layer(l - 1);
        let mut ground: Picture<bool> = Picture::around(below);
        below.iter().filter(|b| !fallen(b)).for_each(|b| ground.paint(b, true, |c, _| *c = true));
        let mut looks = looks(beads, &ground);
        if looks.iter().all(|k| k.held >= FIRM) {
            return None;
        }
        let h = source.layers[l][1];
        for k in &mut looks {
            // Uneven, as the edge freezes wherever it happens to be.
            let uneven = 0.6 + 0.8 * rng::noise1(cfg.seed, SAG ^ ((l as u64) << 20), f64::from(k.way) / 3.0);
            let soft = 1.0 + warmth.soft[starts[l] as usize + k.bead as usize];
            k.drop = if k.held < FIRM { DROOP * h * (FIRM - k.held) / FIRM * uneven * soft } else { 0.0 };
        }
        bridges(&mut looks, h);
        let mut out = Vec::with_capacity(beads.len() * 5 / 4);
        let mut samples = Vec::new();
        let mut next = 0;
        for (i, b) in beads.iter().enumerate() {
            samples.clear();
            while next < looks.len() && looks[next].bead as usize == i {
                samples.push([looks[next].f, -(looks[next].drop * cfg.effects.sagging).min(h * 0.9), 0.0]);
                next += 1;
            }
            if samples.len() < 2 { out.push(*b) } else { bend(b, &samples, &mut out) }
        }
        Some(out)
    })
}

/// Looks along every bead that can sag, about every half millimetre, both ends included.
fn looks(beads: &[Bead], ground: &Picture<bool>) -> Vec<Look> {
    let mut out = Vec::with_capacity(beads.len() * 3);
    let mut way = 0.0;
    let mut end = [f32::INFINITY; 3];
    for (i, b) in beads.iter().enumerate().filter(|(_, b)| sags(b.feature) && !fallen(b)) {
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let len = d[0].hypot(d[1]);
        if len <= 0.0 {
            continue;
        }
        let on = (b.a[0] - end[0]).hypot(b.a[1] - end[1]) < 0.05;
        end = b.b;
        let across = [-d[1] / len, d[0] / len];
        let n = (len / 0.5).ceil().max(1.0) as usize;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let p = [b.a[0] + d[0] * f, b.a[1] + d[1] * f];
            let held = (-2..=2)
                .filter(|o| {
                    let o = *o as f32 * 0.18 * b.width[0];
                    ground.at(p[0] + across[0] * o, p[1] + across[1] * o)
                })
                .count() as f32
                / 5.0;
            out.push(Look { bead: i as u32, f, held, way: way + len * f, on: k > 0 || on, drop: 0.0 });
        }
        way += len;
    }
    out
}

/// Adds the sag of every stretch that hangs between two held ends; a stretch with a loose end already droops.
fn bridges(looks: &mut [Look], h: f32) {
    let mut from = 0;
    while from < looks.len() {
        if looks[from].held >= HANGS {
            from += 1;
            continue;
        }
        let mut to = from + 1;
        while to < looks.len() && looks[to].held < HANGS && looks[to].on {
            to += 1;
        }
        let held_before = from > 0 && looks[from].on;
        let held_after = to < looks.len() && looks[to].on;
        if held_before && held_after {
            let (a, b) = (looks[from - 1].way, looks[to].way);
            let span = b - a;
            let deep = (BRIDGE * span * span).min(h);
            for k in &mut looks[from..to] {
                let x = (k.way - a) / span.max(1e-6);
                k.drop += 4.0 * x * (1.0 - x) * deep;
            }
        }
        from = to;
    }
}

/// Raises and lowers solid tops by the balance of plastic and room. The layer's usual balance is taken as intended.
pub(crate) fn tops(print: BeadPrint, cfg: &SimConfig) -> BeadPrint {
    per_layer(print, |source, l| {
        let beads = source.layer(l);
        let top = |b: &Bead| b.feature == Feature::Top as u8 && !fallen(b);
        if !beads.iter().any(top) {
            return None;
        }
        // Volume and covered area, in coarse cells.
        let mut volume: Picture<f32> = Picture::around(beads);
        for b in beads.iter().filter(|b| !fallen(b)) {
            let (w, h) = ((b.width[0] + b.width[1]) * 0.5, (b.height[0] + b.height[1]) * 0.5);
            let all = (w - 0.2146 * h).max(0.0) * h * (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
            volume.paint(b, false, |c, share| *c += all * share);
        }
        let size = volume.size.map(|n| n.div_ceil(BALANCE));
        let mut coarse = vec![[0.0f32; 2]; size[0] * size[1]];
        for (i, v) in volume.cells.iter().enumerate().filter(|(_, v)| **v > 0.0) {
            let c = &mut coarse[i / volume.size[0] / BALANCE * size[0] + i % volume.size[0] / BALANCE];
            c[0] += v;
            c[1] += CELL * CELL;
        }
        let balance: Vec<f32> = coarse.iter().map(|c| if c[1] > 0.3 * (CELL * BALANCE as f32).powi(2) { c[0] / c[1] } else { 0.0 }).collect();
        let cell = |p: [f32; 3]| [0, 1].map(|k| ((p[k] - volume.low[k]) / (CELL * BALANCE as f32) - 0.5).max(0.0));
        let at = |i: usize, j: usize| balance[j.min(size[1] - 1) * size[0] + i.min(size[0] - 1)];
        let mut usual: Vec<f32> =
            beads.iter().filter(|b| top(b)).map(|b| cell(b.a)).map(|c| at(c[0] as usize, c[1] as usize)).filter(|b| *b > 0.0).collect();
        if usual.is_empty() {
            return None;
        }
        let middle = usual.len() / 2;
        let usual = *usual.select_nth_unstable_by(middle, f32::total_cmp).1;
        // Over- or underfilled, as a share; smooth between the cells, and 0 where there is nothing to go by.
        let excess = |p: [f32; 3]| {
            let c = cell(p);
            let (i, j) = (c[0] as usize, c[1] as usize);
            let (u, v) = (c[0] - i as f32, c[1] - j as f32);
            let e = |i, j| if at(i, j) > 0.0 { (at(i, j) / usual - 1.0).clamp(-0.4, 0.4) } else { 0.0 };
            (e(i, j) * (1.0 - u) + e(i + 1, j) * u) * (1.0 - v) + (e(i, j + 1) * (1.0 - u) + e(i + 1, j + 1) * u) * v
        };
        let ironed = if beads.iter().any(|b| b.feature == Feature::Ironing as u8) { 0.15 } else { 1.0 };
        let k = cfg.effects.top_surface * ironed;
        let mut out = Vec::with_capacity(beads.len() * 3 / 2);
        let mut samples = Vec::new();
        for (i, b) in beads.iter().enumerate() {
            if !top(b) {
                out.push(*b);
                continue;
            }
            let h = b.height[0];
            let own = UNEVEN * rng::gauss(cfg.seed, TOP, l as u64, i as u64);
            samples.clear();
            let n = ((b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]) / 0.6).ceil().max(1.0) as usize;
            for s in 0..=n {
                let f = s as f32 / n as f32;
                let p = [0, 1, 2].map(|k| b.a[k] + (b.b[k] - b.a[k]) * f);
                let rise = (k * h * (RISE * excess(p) + own)).clamp(-0.4 * h, 0.4 * h);
                samples.push([f, rise * 0.5, rise]);
            }
            bend(b, &samples, &mut out);
        }
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: [f32; 2], b: [f32; 2], layer: u16, feature: Feature) -> Bead {
        let z = f32::from(layer) * 0.2 + 0.1;
        Bead {
            a: [a[0], a[1], z],
            b: [b[0], b[1], z],
            width: [0.4; 2],
            height: [0.2; 2],
            joint: [0.0; 2],
            layer,
            filament: 0,
            feature: feature as u8,
            flags: 0,
            gloss: 128,
        }
    }

    fn print(layers: &[Vec<Bead>]) -> BeadPrint {
        let mut starts = vec![0u32];
        layers.iter().for_each(|l| starts.push(starts[starts.len() - 1] + l.len() as u32));
        BeadPrint {
            beads: layers.concat(),
            layer_starts: starts,
            layers: (0..layers.len()).map(|l| [(l + 1) as f32 * 0.2, 0.2]).collect(),
            layer_time: vec![10.0; layers.len()],
        }
    }

    fn cold(n: usize) -> Warmth {
        Warmth { soft: vec![0.0; n], above: vec![0.0; n] }
    }

    /// Two piers 2 mm wide and `gap` apart, with one line across.
    fn bridge(gap: f32) -> f32 {
        let pier = |x: f32| (0..6).map(move |i| line([x + i as f32 * 0.4, -2.0], [x + i as f32 * 0.4, 2.0], 0, Feature::InnerWall));
        let p = print(&[pier(0.0).chain(pier(2.0 + gap)).collect(), vec![line([0.2, 0.0], [3.8 + gap, 0.0], 1, Feature::Bridge)]]);
        let n = p.beads.len();
        let out = sag(p, &cold(n), &SimConfig::default());
        let top = out.layer(1);
        assert!(top.windows(2).all(|w| w[0].b == w[1].a), "cracks");
        assert!((top[0].a[2] - 0.3).abs() < 1e-3, "the held end moved");
        0.3 - top.iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn long_bridges_sag_more_but_not_for_ever() {
        let (short, long, endless) = (bridge(4.0), bridge(9.0), bridge(40.0));
        assert!(short > 0.01 && long > short + 0.03, "{short} {long}");
        assert!(endless <= 0.181, "{endless}");
    }

    #[test]
    fn a_wall_on_a_wall_stands() {
        let wall = |l| vec![line([0.0, 0.0], [20.0, 0.0], l, Feature::OuterWall)];
        let p = print(&[wall(0), wall(1)]);
        let out = sag(p.clone(), &cold(2), &SimConfig::default());
        assert_eq!(out.beads, p.beads);
    }

    #[test]
    fn an_overfilled_spot_rises() {
        // A field of top lines, with three extra ones squeezed into the middle.
        let mut field: Vec<Bead> = (0..50).map(|i| i as f32 * 0.36).map(|y| line([0.0, y], [18.0, y], 0, Feature::Top)).collect();
        field.extend([8.0, 9.0, 10.0].map(|y| line([8.0, y], [10.0, y], 0, Feature::Top)));
        let out = tops(print(&[field]), &SimConfig::default());
        let height = |x: f32, y: f32| {
            let near = out.beads.iter().filter(|b| (b.a[1] - y).abs() < 0.4 && b.a[0].min(b.b[0]) <= x && b.a[0].max(b.b[0]) >= x);
            near.map(|b| b.a[2] + b.height[0] * 0.5).fold(0.0, f32::max)
        };
        assert!(height(9.0, 9.0) > height(3.0, 9.0) + 0.008, "{} {}", height(9.0, 9.0), height(3.0, 9.0));
        // The undersides stay where they were.
        assert!(out.beads.iter().all(|b| (b.a[2] - b.height[0] * 0.5).abs() < 1e-4));
    }
}
