//! What goes wrong between the nozzle and the part: edges that curl up, the nozzle that runs into them, parts that give way
//! or are knocked over, and the motor that loses steps.

use std::collections::BTreeMap;

use layerlens_beads::{Bead, Note, NoteKind};

use crate::lean::{Stand, Stands};

/// Strength of the plastic the nozzle ploughs through, MPa (typical).
const PLOUGHS: f32 = 30.0;
/// Strength of a free filament, MPa (typical of PLA): it tears or bends out of the way of the nozzle before it takes more.
const THREAD: f32 = 60.0;
/// Side force at which a belt drive loses steps, N, and by how much it then is off, mm: four full steps (typical).
const SKIPS: f32 = 45.0;
const STEP: f32 = 0.8;
/// How far a tower may be pushed aside before the nozzle slides over it, mm.
const AWAY: f32 = 0.3;
/// Pull on the plate it takes to knock something over, in what the plate holds: a push is short, and peeling needs a while
/// (estimated).
const SHORT: f32 = 2.0;
/// The lip of an overhang bends over this many times its first thickness (estimated: from one line in to a few millimetres).
const LIP: f32 = 10.0;
/// Share of a bend that springs back once the nozzle has passed: at the edge, and further in (estimated).
const SPRINGS: [f32; 2] = [0.75, 0.4];
/// Differences in height that any print has, mm.
const FLAT: f32 = 0.02;
/// Most an edge can stand up, mm.
const HIGHEST: f32 = 1.5;
/// Hits this close to each other are one, mm.
const NEAR: f32 = 5.0;

/// What the nozzle finds of a curled edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Curl {
    /// How far the edge gives way below the nozzle and springs back afterwards, mm.
    pub springs: f32,
    /// How far this line bends it up further, mm.
    pub grows: f32,
}

/// An edge that stands up by `over` mm under a line `h` high, of which the share `held` lies on something. `strain`: how much
/// the line shrinks once it has set. `soft`: how soft the plastic below still is, 0 to 1.
///
/// The lip of a slope that steps out by `s` per layer gets thicker inwards by `h/s`, so a layer that shrinks on it bends it by
/// `6·ε·h/t²` at the thickness `t`, and its edge rises by `6·ε·s²/h · ln(length/first thickness)`.
pub(crate) fn curl(over: f32, held: f32, [w, h]: [f32; 2], strain: f32, soft: f32) -> Curl {
    let edge = held > 0.15 && held < 0.95;
    let springs = (over - FLAT).max(0.0) * if edge { SPRINGS[0] } else { SPRINGS[1] };
    let step = if edge { w * (1.0 - held) } else { 0.0 };
    // A soft underside carries less, so the rest is thinner.
    let grows = 6.0 * strain * step * step / h * LIP.ln() * (1.0 + 2.0 * soft);
    Curl { springs, grows: grows.min((HIGHEST - springs).max(0.0)).min(0.5 * h) }
}

/// The faults so far.
pub(crate) struct Trouble {
    pub stands: Option<Stands>,
    /// Pull at which the plate lets go, MPa.
    grips: f32,
    bumps: BTreeMap<(u32, [i32; 2]), Note>,
    pub notes: Vec<Note>,
    /// How far the machine is off since it lost steps, mm.
    pub off: [f32; 2],
    /// A body that the nozzle breaks off in this layer: which, and the way it falls.
    pub falls: Option<(u32, [f32; 2])>,
    gone: Vec<u32>,
}

impl Trouble {
    pub fn new(stands: Option<Stands>, grips: f32) -> Self {
        Trouble { stands, grips, bumps: BTreeMap::new(), notes: Vec::new(), off: [0.0; 2], falls: None, gone: Vec::new() }
    }

    /// The nozzle, `face` mm wide, runs along `dir` against plastic that stands `over` mm too high and of which `thread` mm² are
    /// all that holds it, where it is a free filament. Gives the force, N.
    pub fn hit(&mut self, at: [f32; 3], layer: u32, [over, thread]: [f32; 2], face: f32, dir: [f32; 2]) -> f32 {
        let cell = [0, 1].map(|k| (at[k] / NEAR).floor() as i32);
        let note = Note { kind: NoteKind::Bump, at, layers: [layer; 2], value: over };
        let seen = self.bumps.entry((layer / 8, cell)).or_insert(note);
        if over > seen.value {
            (seen.value, seen.at) = (over, at);
        }
        seen.layers = [seen.layers[0].min(layer), seen.layers[1].max(layer)];
        let force = (PLOUGHS * over * face).min(THREAD * thread);
        if force > SKIPS {
            // The head stays behind on the axis that pushes most.
            let k = usize::from(dir[1].abs() > dir[0].abs());
            self.off[k] -= STEP * dir[k].signum();
            self.notes.push(Note { kind: NoteKind::Slip, at, layers: [layer; 2], value: STEP });
        }
        force
    }

    /// The nozzle pushes with `force` N along `dir` at a point. Gives how far the part gives way.
    pub fn push(&mut self, at: [f32; 3], layer: u32, force: f32, dir: [f32; 2]) -> [f32; 2] {
        let Some(Stand { gives, body, holds }) = self.stands.as_ref().and_then(|s| s.at(at)) else { return [0.0; 2] };
        if self.falls.is_none() && force > SHORT * self.grips * holds && !self.gone.contains(&body) {
            self.falls = Some((body, dir));
            self.gone.push(body);
            self.notes.push(Note { kind: NoteKind::Knocked, at, layers: [layer; 2], value: at[2] });
        }
        let far = (gives * force).min(AWAY);
        dir.map(|d| d * far)
    }

    /// All of it.
    pub fn finish(mut self) -> Vec<Note> {
        self.notes.extend(self.bumps.into_values());
        self.notes
    }
}

/// Lays a bead over by a quarter turn about the edge of its body's foot at `edge` along axis `k`, towards + or −.
pub(crate) fn topple(b: &mut Bead, k: usize, edge: f32, up: bool) {
    let sign = if up { 1.0 } else { -1.0 };
    for p in [&mut b.a, &mut b.b] {
        let (x, z) = (p[k], p[2]);
        (p[k], p[2]) = (edge + sign * z, ((edge - x) * sign).max(0.0));
    }
    std::mem::swap(&mut b.width, &mut b.height);
    crate::surface::on_plate(b);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steep_overhangs_curl_and_walls_do_not() {
        let strain = 68e-6 * 35.0;
        // Every layer sits on the one that curled before.
        let settles = |held: f32| {
            let mut up = 0.0;
            for _ in 0..60 {
                let c = curl(up, held, [0.45, 0.2], strain, 0.1);
                up = c.springs + c.grows;
            }
            up
        };
        let (wall, slope, steep) = (settles(1.0), settles(0.6), settles(0.2));
        println!("wall {wall}, 42° {slope}, 61° {steep}");
        assert_eq!(wall, 0.0);
        assert!(slope > 0.005 && slope < 0.05 && steep > 2.0 * slope && steep < 0.5);
        // It ends when the overhang does.
        let mut up = steep;
        (0..5).for_each(|_| up = curl(up, 1.0, [0.45, 0.2], strain, 0.0).springs);
        assert!(up < 0.01);
    }

    #[test]
    fn a_hard_hit_costs_steps_and_a_soft_one_does_not() {
        let mut t = Trouble::new(None, 1.0);
        t.hit([0.0; 3], 5, [0.2, f32::INFINITY], 1.0, [1.0, 0.0]);
        assert_eq!(t.off, [0.0; 2]);
        assert!(t.hit([1.0, 0.0, 0.0], 6, [2.0, 0.08], 1.0, [1.0, 0.0]) < 5.0 && t.off == [0.0; 2], "a thread stops the machine");
        t.hit([1.0, 0.0, 0.0], 6, [2.0, f32::INFINITY], 1.0, [1.0, 0.0]);
        assert_eq!(t.off, [-STEP, 0.0]);
        let notes = t.finish();
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().any(|n| n.kind == NoteKind::Bump && n.value == 2.0 && n.layers == [5, 6]));
    }

    #[test]
    fn what_falls_over_lies_on_the_plate() {
        let mut b = Bead {
            a: [1.0, 0.0, 20.1],
            b: [1.0, 5.0, 20.1],
            width: [0.45; 2],
            height: [0.2; 2],
            joint: [0.0; 2],
            layer: 100,
            filament: 0,
            feature: 0,
            flags: 0,
            gloss: 128,
        };
        topple(&mut b, 0, 4.0, true);
        assert!((b.a[0] - 24.1).abs() < 1e-5 && (b.a[2] - 3.0).abs() < 1e-5 && b.width == [0.2; 2] && b.height == [0.45; 2]);
    }
}
