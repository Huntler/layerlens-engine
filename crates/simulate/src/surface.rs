//! What gravity and the plastic's own volume do to a fresh surface: bridges and overhangs sag, and solid tops rise
//! where there is more plastic than room and sink where there is less.

use std::borrow::Cow;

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
/// Sag in the middle of a 10 mm bridge, mm; it grows with the span to the power of 4/3 (estimated).
const BRIDGE: f32 = 0.2;
/// Share of it that is up to the single line (estimated).
const LUCK: f32 = 0.5;
/// Droop of a line with nothing below against the line that carries it, in layer heights (estimated).
const DROOP: f32 = 0.3;
/// How much further a line droops where it comes loose, and how long such stretches are, mm (estimated).
const LOOSE: f32 = 8.0;
const LOOSE_MM: f64 = 6.0;
/// Share of the sag that the next layer takes over: it lies on cold plastic (estimated).
const KEEPS: f32 = 0.6;
/// Plastic is looked for this many layers below a line that hangs.
const DEEP: usize = 8;
/// Deeper than this nothing sags that is still held, mm.
const DEEPEST: f32 = 3.0;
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

impl Picture<f32> {
    /// The value at a point, 0 outside.
    fn get(&self, x: f32, y: f32) -> f32 {
        self.index(x, y).map_or(0.0, |c| self.cells[c])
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
    at: [f32; 2],
    /// Share of the width that rests on the layer below.
    held: f32,
    /// Way since the start of the layer, mm.
    way: f32,
    /// Whether the path comes here from the look before without a gap.
    on: bool,
    /// How far it sinks by itself, and how far it may before it meets plastic, mm.
    own: f32,
    room: f32,
    /// How far a bridge would sink if it were no bridge but held by the line beside it, mm.
    beside: f32,
    /// Hangs between two held ends: not carried by the line beside it.
    bridge: bool,
    drop: f32,
}

/// Lets bridges and overhanging edges sag. A line on sunken plastic sinks after it, less with every layer, and a line
/// that hangs in the air goes down with the line beside it.
pub(crate) fn sag(print: BeadPrint, warmth: &Warmth, cfg: &SimConfig) -> BeadPrint {
    let seen: Vec<Option<Vec<Look>>> = (0..print.layers.len())
        .into_par_iter()
        .map(|l| {
            let own = print.layer_starts[l] as usize..print.layer_starts[l + 1] as usize;
            let melt = (&warmth.soft[own.clone()], &warmth.sinks[own]);
            hanging(print.layer(l), l, &print.layers, &|k| print.layer(k).into(), melt, cfg)
        })
        .collect();
    // How far the plastic of the layer below sank, where it did, plus one; 0 is nothing there.
    let mut under: Option<Picture<f32>> = None;
    let mut beads = Vec::with_capacity(print.beads.len() * 5 / 4);
    let mut layer_starts = vec![0u32];
    for (l, seen) in seen.into_iter().enumerate() {
        let source = print.layer(l);
        let looks = seen.or_else(|| under.as_ref().map(|_| looks(source, None)));
        match looks {
            Some(mut looks) if !looks.is_empty() => {
                under = sink(source, &mut looks, under.as_ref(), false);
                lower(source, &looks, &mut beads);
            }
            _ => {
                under = None;
                beads.extend_from_slice(source);
            }
        }
        layer_starts.push(beads.len() as u32);
    }
    BeadPrint { beads, layer_starts, ..print }
}

/// Lets one layer sag that lies on finished ones. `None` when nothing moves. The next layer finds the real gap by itself.
pub(crate) fn sag_layer(
    beads: &[Bead],
    l: usize,
    layers: &[[f32; 2]],
    below: &dyn Fn(usize) -> Vec<Bead>,
    melt: (&[f32], &[f32]),
    cfg: &SimConfig,
) -> Option<Vec<Bead>> {
    let mut looks = hanging(beads, l, layers, &|k| below(k).into(), melt, cfg)?;
    sink(beads, &mut looks, None, true)?;
    let mut out = Vec::with_capacity(beads.len() * 5 / 4);
    lower(beads, &looks, &mut out);
    Some(out)
}

/// The looks at a layer in which something hangs, with how far each would sink by itself.
/// `below` gives the beads of a lower layer, and `melt` says per bead
/// how soft the plastic under it was and how far it sinks.
fn hanging<'a>(
    beads: &[Bead],
    l: usize,
    layers: &[[f32; 2]],
    below: &dyn Fn(usize) -> Cow<'a, [Bead]>,
    melt: (&[f32], &[f32]),
    cfg: &SimConfig,
) -> Option<Vec<Look>> {
    if l == 0 || beads.is_empty() {
        return None;
    }
    let paint = |l: usize| {
        let layer = below(l);
        let mut ground: Picture<bool> = Picture::around(&layer);
        layer.iter().filter(|b| !fallen(b)).for_each(|b| ground.paint(b, true, |c, _| *c = true));
        ground
    };
    let mut looks = looks(beads, Some(&paint(l - 1)));
    if looks.iter().all(|k| k.held >= FIRM) {
        return None;
    }
    let [top, h] = layers[l];
    for (depth, deeper) in (0..l).rev().enumerate().take(DEEP) {
        if depth == 0 || looks.iter().all(|k| k.held >= HANGS || k.room.is_finite()) {
            continue; // the layer right below is what `held` is about
        }
        let ground = paint(deeper);
        for k in looks.iter_mut().filter(|k| k.held < HANGS && k.room.is_infinite() && ground.at(k.at[0], k.at[1])) {
            k.room = (top - h - layers[deeper][0]).max(0.0);
        }
    }
    // Below all plastic there is the plate.
    for k in looks.iter_mut().filter(|k| k.held < FIRM) {
        k.room = k.room.min((top - h).max(0.0));
    }
    let (soft, sinks) = melt;
    let seed = SAG ^ ((l as u64) << 20);
    for k in looks.iter_mut().filter(|k| k.held < FIRM) {
        let i = k.bead as usize;
        // Uneven, as the edge freezes wherever it happens to be; here and there a line comes loose from its neighbour.
        let uneven = 0.6 + 0.8 * rng::noise1(cfg.seed, seed, f64::from(k.way) / 3.0);
        let loose = (rng::noise1(cfg.seed, seed ^ 0xF000, f64::from(k.way) / LOOSE_MM) - 0.6).max(0.0) / 0.4 * LOOSE * (1.0 - k.held / FIRM);
        k.own = cfg.effects.sagging * DROOP * h * (FIRM - k.held) / FIRM * (uneven + loose) * (1.0 + soft[i]) * sinks[i];
    }
    bridges(&mut looks, |bead| {
        // Most lines of a bridge hang about the same, a few much lower.
        let luck = -rng::unit(rng::hash(cfg.seed, SAG + 1, l as u64, u64::from(bead))).max(0.02).ln();
        cfg.effects.sagging * sinks[bead as usize] * (1.0 - LUCK + LUCK * luck)
    });
    Some(looks)
}

/// Looks along every bead that can sag, about every half millimetre, both ends included. Without a `ground` all is held.
fn looks(beads: &[Bead], ground: Option<&Picture<bool>>) -> Vec<Look> {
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
        let n = (len / 0.5).ceil().max(1.0) as usize;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let held = ground.map_or(1.0, |g| beside(b, f, &[-0.36, -0.18, 0.0, 0.18, 0.36]).filter(|p| g.at(p[0], p[1])).count() as f32 / 5.0);
            let at = [b.a[0] + d[0] * f, b.a[1] + d[1] * f];
            let room = f32::INFINITY;
            out.push(Look {
                bead: i as u32,
                f,
                at,
                held,
                way: way + len * f,
                on: k > 0 || on,
                own: 0.0,
                room,
                beside: 0.0,
                bridge: false,
                drop: 0.0,
            });
        }
        way += len;
    }
    out
}

/// Points beside a place on a bead, `offsets` in widths.
fn beside(b: &Bead, f: f32, offsets: &[f32]) -> impl Iterator<Item = [f32; 2]> {
    let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
    let len = d[0].hypot(d[1]).max(1e-6);
    let (x, y, w) = (b.a[0] + d[0] * f, b.a[1] + d[1] * f, b.width[0]);
    offsets.iter().map(move |o| [x - d[1] / len * o * w, y + d[0] / len * o * w])
}

/// Sets the sag of every stretch that hangs between two held ends; a stretch with a loose end already droops.
/// `sinks` is how much further than usual the stretch that begins with a bead sinks.
fn bridges(looks: &mut [Look], sinks: impl Fn(u32) -> f32) {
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
            let deep = BRIDGE * (span / 10.0).powf(4.0 / 3.0) * sinks(looks[from].bead);
            for k in &mut looks[from..to] {
                let x = (k.way - a) / span.max(1e-6);
                k.beside = k.own;
                k.own = 4.0 * x * (1.0 - x) * deep;
                k.bridge = true;
            }
        }
        from = to;
    }
}

/// Follows a layer in the order it is laid and says how far every look ends up below its place. Gives the picture the
/// next layer stands on, or none when nothing sank. `fused`: a bridge beside a line that is there already hangs on it too.
fn sink(beads: &[Bead], looks: &mut [Look], under: Option<&Picture<f32>>, fused: bool) -> Option<Picture<f32>> {
    let mut now: Picture<f32> = Picture::around(beads);
    let mut sunk = false;
    let mut from = 0;
    while from < looks.len() {
        let b = &beads[looks[from].bead as usize];
        let to = from + looks[from..].iter().take_while(|k| k.bead == looks[from].bead).count();
        for k in &mut looks[from..to] {
            let mean = |picture: &Picture<f32>, offsets: &[f32]| {
                let (sum, n) =
                    beside(b, k.f, offsets).map(|p| picture.get(p[0], p[1])).filter(|v| *v > 0.0).fold((0.0, 0), |(s, n), v| (s + v - 1.0, n + 1));
                if n > 0 { sum / n as f32 } else { 0.0 }
            };
            let below = under.map_or(0.0, |u| KEEPS * mean(u, &[-0.36, 0.0, 0.36]));
            let carried = if k.held < HANGS && !k.bridge { mean(&now, &[-0.9, 0.9]) } else { 0.0 };
            let mut own = k.own;
            if fused && k.bridge {
                // The firmer of the two sides counts.
                let sides = beside(b, k.f, &[-0.9, 0.9]).map(|p| now.get(p[0], p[1])).filter(|v| *v > 0.0);
                own = own.min(sides.fold(f32::INFINITY, f32::min) - 1.0 + k.beside);
            }
            k.drop = (below.max(carried) + own).min(k.room).min(DEEPEST);
            if k.drop < TOLERANCE {
                k.drop = 0.0;
            }
            sunk |= k.drop > 0.0;
        }
        for pair in looks[from..to].windows(2) {
            let [a, c] = [&pair[0], &pair[1]];
            let piece = Bead { a: [a.at[0], a.at[1], 0.0], b: [c.at[0], c.at[1], 0.0], ..*b };
            let value = 1.0 + (a.drop + c.drop) * 0.5;
            now.paint(&piece, false, |v, _| *v = value);
        }
        from = to;
    }
    sunk.then_some(now)
}

/// Flattens what would reach into the plate.
pub(crate) fn on_plate(b: &mut Bead) {
    for (p, h) in [&mut b.a, &mut b.b].into_iter().zip(&mut b.height) {
        if p[2] < 0.5 * *h {
            let top = (p[2] + 0.5 * *h).max(0.1);
            (p[2], *h) = (0.5 * top, top);
        }
    }
}

/// Lays the beads as deep as the looks say.
fn lower(beads: &[Bead], looks: &[Look], out: &mut Vec<Bead>) {
    let mut samples = Vec::new();
    let mut next = 0;
    for (i, b) in beads.iter().enumerate() {
        samples.clear();
        while next < looks.len() && looks[next].bead as usize == i {
            samples.push([looks[next].f, -looks[next].drop, 0.0]);
            next += 1;
        }
        let from = out.len();
        if samples.len() < 2 {
            out.push(*b)
        } else {
            bend(b, &samples, out)
        }
        out[from..].iter_mut().for_each(on_plate);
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
        Warmth { soft: vec![0.0; n], above: vec![0.0; n], sinks: vec![1.0; n] }
    }

    /// Two piers 2 mm wide and `gap` apart, with one line across, 10 mm above the plate.
    fn bridge(gap: f32) -> f32 {
        let pier = |x: f32| (0..6).map(move |i| line([x + i as f32 * 0.4, -2.0], [x + i as f32 * 0.4, 2.0], 0, Feature::InnerWall));
        let mut p = print(&[pier(0.0).chain(pier(2.0 + gap)).collect(), vec![line([0.2, 0.0], [3.8 + gap, 0.0], 1, Feature::Bridge)]]);
        p.layers.iter_mut().for_each(|l| l[0] += 10.0);
        p.beads.iter_mut().for_each(|b| (b.a[2], b.b[2]) = (b.a[2] + 10.0, b.b[2] + 10.0));
        let n = p.beads.len();
        let out = sag(p, &cold(n), &SimConfig::default());
        let top = out.layer(1);
        assert!(top.windows(2).all(|w| w[0].b == w[1].a), "cracks");
        assert!((top[0].a[2] - 10.3).abs() < 1e-3, "the held end moved");
        10.3 - top.iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn long_bridges_sag_more_but_not_for_ever() {
        let (short, long, endless) = (bridge(4.0), bridge(25.0), bridge(400.0));
        assert!(short > 0.01 && short < 0.15, "{short}");
        assert!(long > 0.5 && long < 1.2, "{long}");
        assert!(endless <= DEEPEST + 1e-3, "{endless}");
    }

    /// Three lines side by side in the air beyond the edge of a block, and the same again on top of them.
    #[test]
    fn an_overhang_sinks_further_out_and_the_next_layer_recovers() {
        let row = |y: f32, l| line([0.0, y], [30.0, y], l, Feature::OuterWall);
        let block = |l| (0..6).map(move |i| row(-0.4 * i as f32, l));
        let out = |l| block(l).chain((1..4).map(move |i| row(0.4 * i as f32, l)));
        let p = print(&[block(0).collect(), out(1).collect(), out(2).collect()]);
        let done = sag(p.clone(), &cold(p.beads.len()), &SimConfig::default());
        let drop = |l: usize, y: f32| {
            let at: Vec<f32> = done.layer(l).iter().filter(|b| (b.a[1] - y).abs() < 0.01).map(|b| l as f32 * 0.2 + 0.1 - b.b[2]).collect();
            at.iter().sum::<f32>() / at.len() as f32
        };
        assert_eq!(drop(1, 0.0), 0.0);
        assert!(drop(1, 0.8) > 0.04 && drop(1, 1.2) > drop(1, 0.8) + 0.03, "{} {}", drop(1, 0.8), drop(1, 1.2));
        assert!(drop(2, 1.2) > 0.02 && drop(2, 1.2) < drop(1, 1.2), "{}", drop(2, 1.2));
    }

    #[test]
    fn a_bridge_lies_down_on_what_is_close_below() {
        let floor =
            |l| (0..30).map(move |i| line([0.0, i as f32 * 0.4 - 6.0], [24.0, i as f32 * 0.4 - 6.0], l, Feature::InnerWall)).collect::<Vec<_>>();
        let piers = [1.0, 23.0].map(|x| line([x, -2.0], [x, 2.0], 1, Feature::InnerWall)).to_vec();
        let p = print(&[floor(0), piers, vec![line([1.0, 0.0], [23.0, 0.0], 2, Feature::Bridge)]]);
        let done = sag(p.clone(), &cold(p.beads.len()), &SimConfig::default());
        let low = done.layer(2).iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min);
        assert!((0.299..0.35).contains(&low), "{low}");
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
