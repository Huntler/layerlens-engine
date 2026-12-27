//! Strings: what oozes from the nozzle on a travel is drawn out to a thin thread wherever the way crosses open air.
//! Retraction takes most of it back; long threads break and leave a hair at the wall they came from.

use layerlens_beads::{Bead, BeadPrint, STRING};
use layerlens_toolpath::{Feature, Motion, move_flags};
use rayon::prelude::*;

use crate::config::SimConfig;
use crate::flow::{FILAMENT, Flow};
use crate::heat::Air;
use crate::materials::{GENERIC, MaterialProps};
use crate::melt::runs;
use crate::plan::Planned;
use crate::rng;
use crate::surface::Picture;

/// Filament that runs out of an open, idle nozzle, mm/s, where the pressure in it is not known (estimated).
const OOZE: f32 = 0.03;
/// The fan blows a thread aside by this many times what it hangs through (estimated).
const BLOWN: f32 = 0.6;
/// A retraction of this much leaves a third of the ooze, mm (estimated for direct drive).
const RETRACT: f32 = 0.3;
/// Share of the ooze a wipe leaves (estimated).
const WIPE: f32 = 0.5;
/// Melt that clings to the tip and is drawn out when it leaves a wall, mm³ on average, and the share of it that stays
/// however far the filament is pulled back (estimated).
const TIP: f32 = 0.003;
const CLINGS: f32 = 0.1;
/// Threads thinner than this tear at once, thicker ones sink onto the part, mm.
const THREAD: [f32; 2] = [0.025, 0.15];
/// A gap must be this wide for a thread, mm.
const GAP: f32 = 1.0;
/// Threads of this length break every other time, mm (estimated).
const BREAKS: f32 = 25.0;
/// Pieces of a thread: it hangs through.
const PIECES: usize = 6;
/// How much more soaked filament strings (estimated).
const WET: f32 = 3.0;
/// Steam in soaked filament pushes the melt out although the filament is pulled back: the least share of the ooze that is left
/// (estimated).
const STEAMS: f32 = 0.6;
/// Tag in the random hashes.
const TAG: u64 = 0x57B1;

/// The travel after one extruded move: its way, how long it takes, and what keeps the plastic in.
struct Travel {
    way: Vec<[f32; 3]>,
    time: f32,
    retracted: f32,
    wiped: bool,
}

/// The moves between two extruded ones, if they travel at all.
fn travel(motion: &Motion, plan: &[Planned], after: usize, before: usize) -> Option<Travel> {
    let mut t = Travel { way: vec![motion.moves[after].to], time: 0.0, retracted: 0.0, wiped: false };
    for (m, p) in motion.moves[after + 1..before].iter().zip(&plan[after + 1..before]) {
        if m.flags & move_flags::JUMP != 0 || m.e > 0.0 && p.len > 0.0 {
            return None; // not a plain travel: homing, purging, something printed elsewhere
        }
        t.retracted += (-m.e).max(0.0);
        t.wiped |= m.flags & move_flags::WIPE != 0;
        t.time += p.time;
        if p.len > 0.0 {
            t.way.push(m.to);
        }
    }
    (t.way.len() > 1).then_some(t)
}

/// The stretches of a way that cross open air, as pairs of points with the solid edge at both ends.
fn gaps(way: &[[f32; 3]], solid: &Picture<bool>) -> Vec<[[f32; 2]; 2]> {
    let mut out = Vec::new();
    let mut edge: Option<[f32; 2]> = None;
    let mut open = false;
    for w in way.windows(2) {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let n = (d[0].hypot(d[1]) / 0.2).ceil().max(1.0) as usize;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let p = [w[0][0] + d[0] * f, w[0][1] + d[1] * f];
            if solid.at(p[0], p[1]) {
                if let Some(e) = edge.filter(|e| open && (p[0] - e[0]).hypot(p[1] - e[1]) >= GAP) {
                    out.push([e, p]);
                }
                edge = Some(p);
                open = false;
            } else {
                open = true;
            }
        }
    }
    out
}

/// What a thread between two features belongs to: hiding the wipe tower or the supports hides their threads too.
fn owner(from: Feature, to: Feature) -> Feature {
    [Feature::WipeTower, Feature::SkirtBrim, Feature::Support].into_iter().find(|f| [from, to].contains(f)).unwrap_or(Feature::Other)
}

/// One thread from `a` to `b`, or the hair that is left of it.
fn thread([a, b]: [[f32; 2]; 2], z: f32, [thick, left, fan]: [f32; 3], like: &Bead, out: &mut Vec<Bead>) {
    let long = (b[0] - a[0]).hypot(b[1] - a[1]) * left;
    let deep = (0.004 * long * long).min(0.15 * long).min(1.5);
    let point = |k: usize| {
        let f = k as f32 / PIECES as f32;
        // A whole thread hangs between its ends, a hair falls towards its tip.
        let sink = if left < 1.0 { f * f } else { 4.0 * f * (1.0 - f) };
        [a[0] + (b[0] - a[0]) * f * left, a[1] + (b[1] - a[1]) * f * left + BLOWN * fan * deep * sink, (z - deep * sink).max(thick * 0.5)]
    };
    let size = |k: usize| {
        let f = k as f32 / PIECES as f32;
        // It is drawn thinnest in the middle, a hair at its tip.
        thick * if left < 1.0 { 1.0 - 0.7 * f } else { 1.15 - 0.9 * f * (1.0 - f) }
    };
    for k in 0..PIECES {
        let sizes = [size(k), size(k + 1)];
        out.push(Bead { a: point(k), b: point(k + 1), width: sizes, height: sizes, joint: [0.0; 2], flags: STRING, ..*like });
    }
}

/// The threads of one layer. `size` is its top and height, `leftover` the
/// filament that comes out of the nozzle after a move, mm, by what an open nozzle would lose and the share that a retraction leaves.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layer(
    beads: &[Bead],
    l: usize,
    size: [f32; 2],
    motion: &Motion,
    plan: &[Planned],
    leftover: &dyn Fn(usize, f32, f32) -> f32,
    materials: &[MaterialProps],
    air: &Air,
    cfg: &SimConfig,
) -> Vec<Bead> {
    let mut out = Vec::new();
    let (Some(moves), Some(like)) = (motion.segment_moves.get(l), beads.first()) else { return out };
    let feature = |m: usize| motion.states.get(motion.moves[m].state as usize).map_or(Feature::Other, |s| Feature::from_id(s.feature));
    let ways: Vec<(usize, Feature, Travel)> = moves
        .windows(2)
        .map(|w| (w[0] as usize, w[1] as usize))
        .filter(|(a, b)| b > &(a + 1))
        .filter_map(|(a, b)| travel(motion, plan, a, b).map(|t| (a, owner(feature(a), feature(b)), t)))
        .collect();
    if ways.is_empty() {
        return out;
    }
    let mut solid: Picture<bool> = Picture::around(beads.iter().filter(|b| b.flags & STRING == 0));
    beads.iter().filter(|b| b.flags & STRING == 0).for_each(|b| solid.paint(b, true, |c, _| *c = true));
    for (after, owner, t) in ways {
        let state = motion.states.get(motion.moves[after].state as usize);
        let tool = state.map_or(0, |s| s.tool);
        let material = materials.get(tool as usize).unwrap_or(&GENERIC);
        let runs = runs(material, air.nozzle(state, material));
        let wet = cfg.printer.filament_wetness;
        let kept = (-t.retracted / RETRACT).exp().max(STEAMS * wet);
        let runny = leftover(after, OOZE * runs * t.time, kept).max(0.0) * FILAMENT;
        // Mostly next to nothing, now and then a lot.
        let drawn = -rng::unit(rng::hash(cfg.seed, TAG + 3, after as u64, 0)).max(1e-6).ln();
        let tip = TIP * runs * drawn * (CLINGS + (1.0 - CLINGS) * kept);
        let ooze = cfg.effects.stringing * material.oozing * (1.0 + WET * wet) * (runny + tip) * if t.wiped { WIPE } else { 1.0 };
        let all: f32 = t.way.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
        for (g, gap) in gaps(&t.way, &solid).into_iter().enumerate() {
            let luck = |n: u64| rng::unit(rng::hash(cfg.seed, TAG + n, after as u64, g as u64));
            let long = (gap[1][0] - gap[0][0]).hypot(gap[1][1] - gap[0][1]);
            // The ooze spreads over the whole way, unevenly.
            let thick = (4.0 * ooze / (std::f32::consts::PI * all.max(1.0))).sqrt() * (0.6 + 0.8 * luck(0));
            if thick < THREAD[0] {
                continue;
            }
            let breaks = luck(1) > (-0.7 * long / BREAKS).exp();
            let left = if breaks { (0.15 + 0.5 * luck(2)).min(8.0 / long) } else { 1.0 };
            let z = size[0] - size[1] * 0.5;
            let fan = state.map_or(0.0, |s| s.fan.clamp(0.0, 1.0));
            thread(gap, z, [thick.min(THREAD[1]), left, fan], &Bead { filament: tool & 15, feature: owner as u8, ..*like }, &mut out);
        }
    }
    out
}

/// Adds the threads of every layer behind its beads.
pub(crate) fn add(
    print: BeadPrint,
    motion: &Motion,
    plan: &[Planned],
    flow: &Flow,
    materials: &[MaterialProps],
    air: &Air,
    cfg: &SimConfig,
) -> BeadPrint {
    let threads: Vec<Vec<Bead>> = (0..print.layers.len())
        .into_par_iter()
        .map(|l| layer(print.layer(l), l, print.layers[l], motion, plan, &|m, open, kept| (open + flow.leftover(m)) * kept, materials, air, cfg))
        .collect();
    let mut beads = Vec::with_capacity(print.beads.len() + threads.iter().map(Vec::len).sum::<usize>());
    let mut layer_starts = vec![0u32];
    for (l, more) in threads.iter().enumerate() {
        beads.extend_from_slice(print.layer(l));
        beads.extend_from_slice(more);
        layer_starts.push(beads.len() as u32);
    }
    BeadPrint { beads, layer_starts, ..print }
}

#[cfg(test)]
mod tests {
    use layerlens_beads::nominal;
    use layerlens_gcode::{Cancel, Options, read_bytes};

    use super::*;
    use crate::materials::{PETG, PLA};
    use crate::plan::plan;

    /// Two towers 20 mm apart, 10 layers, with `retract` mm of retraction on the way; how many pieces of string.
    fn towers(retract: f32, material: MaterialProps, strength: f32, wet: f32) -> usize {
        let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nG1 X0 Y0 F6000\n");
        for l in 0..10 {
            g += &format!(";LAYER_CHANGE\n;Z:{z}\n;HEIGHT:0.2\nG1 Z{z}\n;TYPE:Outer wall\n", z = 0.2 * (l + 1) as f32);
            for x in [0.0, 25.0] {
                g += &format!("G1 X{x} Y0 F6000\n");
                if retract > 0.0 {
                    g += &format!("G1 E{retract} F1800\n");
                }
                for (dx, dy) in [(5, 0), (5, 5), (0, 5), (0, 0)] {
                    g += &format!("G1 X{} Y{dy} E0.17 F1800\n", x + dx as f32);
                }
                if retract > 0.0 {
                    g += &format!("G1 E-{retract} F1800\n");
                }
            }
        }
        let paths = read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses");
        let mut cfg = SimConfig::default();
        cfg.effects.stringing = strength;
        cfg.printer.filament_wetness = wet;
        let motion = paths.motion.as_deref().expect("a motion log");
        let plan = plan(motion, &cfg.printer);
        let air = Air::new(motion, &cfg);
        let flow = Flow::new(
            motion,
            &plan,
            &cfg,
            &[material],
            &air,
            &crate::nozzle::Hotend { bore: 0.4, melts: 60.0, volume: 80.0, tube: 0.0, solved: None },
        );
        let out = add(nominal(&paths), motion, &plan, &flow, &[material], &air, &cfg);
        assert_eq!(*out.layer_starts.last().expect("starts") as usize, out.beads.len());
        for b in out.beads.iter().filter(|b| b.flags & STRING != 0) {
            assert!(b.a[0] > 4.0 && b.a[0] < 26.0 && b.a[2] > 0.0, "{b:?}");
        }
        out.beads.iter().filter(|b| b.flags & STRING != 0).count()
    }

    #[test]
    fn retraction_stops_the_strings() {
        assert!(towers(0.0, PLA, 1.0, 0.0) >= 5 * PIECES);
        assert_eq!(towers(1.5, PLA, 1.0, 0.0), 0);
        assert_eq!(towers(0.0, PLA, 0.0, 0.0), 0);
        assert!(towers(1.5, PLA, 1.0, 1.0) >= 5 * PIECES, "steam pushes the melt out all the same");
        assert!(towers(0.0, PETG, 1.0, 0.0) >= towers(0.0, PLA, 1.0, 0.0));
    }
}
