//! How good a simulated print is, in a few numbers.

use std::collections::HashMap;
use std::sync::Arc;

use layerlens_beads::{self as beads, Bead, BeadPrint, Bvh, Part, Placement, STRING};
use layerlens_gcode::{Cancel, Feature, Toolpaths};
use layerlens_inspect::{self as inspect, Severity};
use layerlens_simulate::{
    config::{Method, SimConfig},
    simulate,
};
use rayon::prelude::*;

use crate::Error;

/// What matters, each from 0 (not at all) to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Goals {
    /// Outer walls without lumps, ripples and steps.
    pub smooth: f32,
    /// Layers that weld to each other.
    pub strength: f32,
    /// A short print.
    pub time: f32,
    /// Little support material to print and to take off.
    pub support: f32,
}

impl Default for Goals {
    fn default() -> Self {
        Goals { smooth: 1.0, strength: 0.3, time: 0.3, support: 0.3 }
    }
}

/// How a print came out: the mean over several runs, because one is partly luck.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measures {
    /// How uneven the outer walls are, mm ([`inspect::Walls::uneven`]).
    pub uneven: f32,
    /// How well the layers weld to each other, 0 to 1: as much the weakest ones as all of them.
    pub strength: f32,
    /// Flaws the inspection found: severe, moderate and minor ones.
    pub flaws: [f32; 3],
    /// Print time, s, as the slicer says.
    pub time_s: f32,
    /// Support material, as a share of the plastic in the part.
    pub support: f32,
}

/// What is known of the whole print, also when only its lower part is simulated.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Whole {
    pub time_s: f32,
    /// See [`Measures::support`].
    pub support: f32,
}

/// Unevenness that nobody sees or feels any more, mm: less is no better.
const FINE: f32 = 0.003;
/// A hundredth of strength is worth as much as so many hundredths of time or unevenness: it moves within a narrow range.
const FIRM: f64 = 3.0;

impl Measures {
    /// How bad the print is under `goals` compared with `before`; 0 is as good, less is better. A tenth less unevenness is worth
    /// as much as a tenth less time where both matter the same. Flaws always count.
    pub fn cost(&self, before: &Measures, goals: &Goals) -> f64 {
        let ratio = |a: f32, b: f32, least: f32| f64::from((a + least) / (b + least)).ln();
        let [smooth, strength, time, support] = [goals.smooth, goals.strength, goals.time, goals.support].map(|g| f64::from(g.clamp(0.0, 1.0)));
        let all = (smooth + strength + time + support).max(1e-6);
        let sum = smooth * ratio(self.uneven, before.uneven, FINE)
            + strength * FIRM * ratio(before.strength, self.strength, 0.01)
            + time * ratio(self.time_s, before.time_s, 1.0)
            + support * ratio(self.support, before.support, 1.0);
        let flaws = |m: &Measures| 0.5 * f64::from(1.0 + m.flaws[0] + 0.15 * m.flaws[1] + 0.01 * m.flaws[2]).ln();
        sum / all + flaws(self) - flaws(before)
    }
}

/// Runs the simulation with another seed than the config's.
fn print(paths: &Toolpaths, config: &SimConfig, more: u64, cancel: &Cancel) -> Result<BeadPrint, Error> {
    // Dozens of runs are compared with each other: solving the fluid in each would take days.
    let method = if config.method == Method::Fluid { Method::Process } else { config.method };
    let config = SimConfig { seed: config.seed + more, enabled: true, method, ..config.clone() };
    simulate(paths, &config, &(), cancel).map_err(|e| if cancel.is_cancelled() { Error::Cancelled } else { Error::Simulation(e.to_string()) })
}

/// Simulates `paths` with several seeds and measures what came of it.
pub(crate) fn measure(paths: &Toolpaths, config: &SimConfig, seeds: u32, whole: Whole, cancel: &Cancel) -> Result<Measures, Error> {
    let plan = beads::build(&beads::nominal(paths), &Default::default(), cancel).ok_or(Error::Cancelled)?;
    let runs: Vec<Result<Measures, Error>> = (0..seeds.max(1))
        .into_par_iter()
        .map(|k| {
            let print = print(paths, config, u64::from(k), cancel)?;
            let walls = inspect::walls(&print, &plan);
            let mut found = inspect::find(&print, &plan, cancel).ok_or(Error::Cancelled)?.findings;
            let tree = beads::build(&print, &Default::default(), cancel).ok_or(Error::Cancelled)?;
            inspect::look_all(&[Part { bvh: Arc::new(tree), placement: Placement::IDENTITY }], &mut found);
            let flaws = Severity::ALL.map(|s| found.iter().filter(|f| f.severity == s).count() as f32);
            Ok(Measures { uneven: walls.uneven(), strength: strength(&print.bonds), flaws, ..Default::default() })
        })
        .collect();
    let mut sum = Measures { time_s: whole.time_s, support: whole.support, ..Default::default() };
    let share = 1.0 / runs.len() as f32;
    for run in runs {
        let m = run?;
        sum.uneven += share * m.uneven;
        sum.strength += share * m.strength;
        (0..3).for_each(|i| sum.flaws[i] += share * m.flaws[i]);
    }
    Ok(sum)
}

fn is_part(feature: Feature) -> bool {
    !matches!(feature, Feature::Support | Feature::WipeTower | Feature::SkirtBrim)
}

/// Support material as a share of the plastic in the part.
pub(crate) fn supports(paths: &Toolpaths) -> f32 {
    let (mut part, mut support) = (0.0f64, 0.0f64);
    for s in paths.layers.iter().flat_map(|l| &l.segments) {
        let volume = f64::from(s.length() * s.width * s.height);
        if s.feature == Feature::Support {
            support += volume;
        } else if is_part(s.feature) {
            part += volume;
        }
    }
    if part > 0.0 { (support / part) as f32 } else { 0.0 }
}

/// A line that hangs lower than this has failed, mm. One may lie higher, as on a warped corner, but not more than this.
const HANGS: f32 = 0.3;
const HIGHER: f32 = 1.0;
/// How far aside a line may lie and still be the one that was planned, mm.
const BESIDE: f32 = 0.6;
/// Planned lines are looked at every so many mm.
const EVERY: f32 = 0.5;
/// So many others that failed must be this near, mm: a single gap needs no support.
const CROWD: usize = 3;
const CLOSE: f32 = 1.5;

/// The spots, mm, where a line of the part has nothing at its place after the print: it fell or hangs far down. Each is on the
/// lower side of the line.
pub(crate) fn fails(paths: &Toolpaths, config: &SimConfig, cancel: &Cancel) -> Result<Vec<[f32; 3]>, Error> {
    let print = print(paths, config, 0, cancel)?;
    let tree = beads::build(&print, &Default::default(), cancel).ok_or(Error::Cancelled)?;
    let plan = beads::nominal(paths);
    let layer = |l: usize| -> Vec<[f32; 3]> {
        let lines = plan.layer(l).iter().filter(|b| is_part(Feature::from_id(b.feature)));
        lines.flat_map(along).filter(|(p, _)| !is_there(&tree, *p, l)).map(|(p, h)| [p[0], p[1], p[2] - 0.5 * h]).collect()
    };
    // The first layer lies on the plate.
    let spots: Vec<[f32; 3]> = (1..plan.layers.len()).into_par_iter().map(layer).collect::<Vec<_>>().concat();
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(crowded(&spots))
}

/// Points along a line, with its height.
fn along(b: &Bead) -> impl Iterator<Item = ([f32; 3], f32)> + use<> {
    let b = *b;
    let n = ((b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]) / EVERY).ceil().max(1.0) as usize;
    (0..n).map(move |k| {
        let f = (k as f32 + 0.5) / n as f32;
        ([0, 1, 2].map(|i| b.a[i] + (b.b[i] - b.a[i]) * f), b.height[0])
    })
}

/// Whether a line of layer `l` lies where one was planned. Later ones do not count: they pile up on what fell.
fn is_there(tree: &Bvh, p: [f32; 3], l: usize) -> bool {
    let mut found = false;
    let (low, high) = ([p[0] - BESIDE, p[1] - BESIDE, p[2] - 2.0 * HANGS], [p[0] + BESIDE, p[1] + BESIDE, p[2] + HIGHER + HANGS]);
    beads::near(tree, low, high, |b| {
        if found {
            return;
        }
        let b = b.unpack();
        let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
        let long = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
        let f = (((p[0] - b.a[0]) * d[0] + (p[1] - b.a[1]) * d[1]) / long).clamp(0.0, 1.0);
        let away = (b.a[0] + d[0] * f - p[0]).hypot(b.a[1] + d[1] * f - p[1]);
        let up = b.a[2] + (b.b[2] - b.a[2]) * f - p[2];
        found = usize::from(b.layer) == l && b.flags & STRING == 0 && away <= BESIDE && (-HANGS..=HIGHER).contains(&up);
    });
    found
}

/// The spots that have others close by.
fn crowded(spots: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let cell = |p: &[f32; 3]| p.map(|v| (v / CLOSE).floor() as i32);
    let mut cells: HashMap<[i32; 3], Vec<[f32; 3]>> = HashMap::new();
    spots.iter().for_each(|p| cells.entry(cell(p)).or_default().push(*p));
    let near = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>() <= CLOSE * CLOSE;
    let many = |p: &&[f32; 3]| {
        let c = cell(p);
        let around = (0..27).filter_map(|n| cells.get(&[c[0] + n % 3 - 1, c[1] + n / 3 % 3 - 1, c[2] + n / 9 - 1])).flatten();
        // The spot finds itself, too.
        around.filter(|q| near(p, q)).take(CROWD + 1).count() > CROWD
    };
    spots.iter().filter(many).copied().collect()
}

/// A part breaks at its weakest layers: the mean of all and that of the worst twentieth.
fn strength(bonds: &[f32]) -> f32 {
    // The first layer lies on the plate.
    let mut bonds = bonds.get(1..).unwrap_or_default().to_vec();
    if bonds.is_empty() {
        return 1.0;
    }
    bonds.sort_by(f32::total_cmp);
    let mean = |b: &[f32]| b.iter().sum::<f32>() / b.len() as f32;
    0.5 * (mean(&bonds) + mean(&bonds[..bonds.len().div_ceil(20)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_goals_weigh_what_changed() {
        let before = Measures { uneven: 0.02, strength: 0.8, flaws: [0.0, 1.0, 5.0], time_s: 1000.0, support: 0.0 };
        let goals = |smooth, strength, time| Goals { smooth, strength, time, support: 0.0 };
        assert_eq!(before.cost(&before, &Goals::default()), 0.0);
        let smoother = Measures { uneven: 0.01, time_s: 1500.0, ..before };
        assert!(smoother.cost(&before, &goals(1.0, 0.0, 0.0)) < -0.4);
        assert!(smoother.cost(&before, &goals(0.0, 0.0, 1.0)) > 0.3);
        assert!(smoother.cost(&before, &goals(1.0, 0.0, 0.2)) < 0.0);
        let stronger = Measures { strength: 0.9, ..before };
        assert!(stronger.cost(&before, &goals(1.0, 1.0, 1.0)) < 0.0);
        let propped = Measures { support: 0.5, ..before };
        assert_eq!(propped.cost(&before, &goals(1.0, 1.0, 1.0)), 0.0);
        assert!(propped.cost(&before, &Goals::default()) > 0.05);
        // Nothing makes up for a print that fails.
        let fails = Measures { flaws: [2.0, 1.0, 5.0], ..smoother };
        assert!(fails.cost(&before, &goals(1.0, 0.0, 0.0)) > smoother.cost(&before, &goals(1.0, 0.0, 0.0)) + 0.4);
    }

    /// A block 10 mm wide and 5 mm high, beside it a shelf over nothing from z = 3 mm on, or supports of half the block's plastic.
    fn block(shelf: bool, props: bool) -> Toolpaths {
        let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\nM204 S5000\n");
        let line = |a: [f32; 2], b: [f32; 2]| {
            let long = (b[0] - a[0]).hypot(b[1] - a[1]);
            format!("G1 X{} Y{} F12000\nG1 X{} Y{} E{} F3000\n", 100.0 + a[0], 100.0 + a[1], 100.0 + b[0], 100.0 + b[1], long * 0.0315)
        };
        for l in 1..=25 {
            let z = l as f32 * 0.2;
            g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Internal solid infill\n;WIDTH:0.42\nG1 Z{z:.1} F3000\n");
            let rows = || (0..24).map(|k| k as f32 * 0.4);
            rows().for_each(|y| g += &line([0.0, y], [10.0, y]));
            if shelf && l > 15 {
                rows().for_each(|x| g += &line([20.0 + x, 0.0], [20.0 + x, 10.0]));
            }
            if props {
                g += ";TYPE:Support\n;WIDTH:0.42\n";
                rows().step_by(2).for_each(|x| g += &line([20.0 + x, 0.0], [20.0 + x, 10.0]));
            }
        }
        let options = layerlens_gcode::Options { motion_log: true, ..Default::default() };
        layerlens_gcode::read_bytes(g.as_bytes(), &options, &(), &Cancel::new()).expect("parses")
    }

    #[test]
    fn supports_are_measured_against_the_part() {
        assert_eq!(supports(&block(true, false)), 0.0);
        assert!((supports(&block(false, true)) - 0.5).abs() < 0.02);
    }

    #[test]
    fn a_shelf_over_nothing_fails_and_the_block_beside_it_does_not() {
        let spots = |shelf| fails(&block(shelf, false), &SimConfig::default(), &Cancel::new()).expect("simulates");
        assert_eq!(spots(false), Vec::<[f32; 3]>::new());
        let found = spots(true);
        assert!(found.iter().all(|p| p[0] > 115.0 && p[2] > 2.9), "{:?}", found.iter().find(|p| p[0] < 115.0));
        let lowest = found.iter().filter(|p| p[2] < 3.1).count();
        assert!(lowest > 240, "{lowest} of 480");
    }

    #[test]
    fn a_weak_layer_counts_more_than_its_share() {
        let mut bonds = vec![0.9; 41];
        assert!((strength(&bonds) - 0.9).abs() < 1e-6);
        bonds[0] = 0.0;
        assert!((strength(&bonds) - 0.9).abs() < 1e-6, "the plate is no layer");
        (bonds[5], bonds[6]) = (0.3, 0.3);
        assert!(strength(&bonds) < 0.6);
        assert_eq!(strength(&[]), 1.0);
    }
}
