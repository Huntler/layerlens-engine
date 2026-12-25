//! How good a simulated print is, in a few numbers.

use std::sync::Arc;

use layerlens_beads::{self as beads, Part, Placement};
use layerlens_gcode::{Cancel, Toolpaths};
use layerlens_inspect::{self as inspect, Severity};
use layerlens_simulate::{config::SimConfig, simulate};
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
}

impl Default for Goals {
    fn default() -> Self {
        Goals { smooth: 1.0, strength: 0.3, time: 0.3 }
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
        let [smooth, strength, time] = [goals.smooth, goals.strength, goals.time].map(|g| f64::from(g.clamp(0.0, 1.0)));
        let all = (smooth + strength + time).max(1e-6);
        let sum = smooth * ratio(self.uneven, before.uneven, FINE)
            + strength * FIRM * ratio(before.strength, self.strength, 0.01)
            + time * ratio(self.time_s, before.time_s, 1.0);
        let flaws = |m: &Measures| 0.5 * f64::from(1.0 + m.flaws[0] + 0.15 * m.flaws[1] + 0.01 * m.flaws[2]).ln();
        sum / all + flaws(self) - flaws(before)
    }
}

/// Simulates `paths` with several seeds and measures what came of it.
pub(crate) fn measure(paths: &Toolpaths, config: &SimConfig, seeds: u32, time_s: f32, cancel: &Cancel) -> Result<Measures, Error> {
    let plan = beads::build(&beads::nominal(paths), &Default::default(), cancel).ok_or(Error::Cancelled)?;
    let runs: Vec<Result<Measures, Error>> = (0..seeds.max(1))
        .into_par_iter()
        .map(|k| {
            let config = SimConfig { seed: config.seed + u64::from(k), enabled: true, ..config.clone() };
            let print = simulate(paths, &config, &(), cancel)
                .map_err(|e| if cancel.is_cancelled() { Error::Cancelled } else { Error::Simulation(e.to_string()) })?;
            let walls = inspect::walls(&print, &plan);
            let mut found = inspect::find(&print, &plan, cancel).ok_or(Error::Cancelled)?.findings;
            let tree = beads::build(&print, &Default::default(), cancel).ok_or(Error::Cancelled)?;
            inspect::look_all(&[Part { bvh: Arc::new(tree), placement: Placement::IDENTITY }], &mut found);
            let flaws = Severity::ALL.map(|s| found.iter().filter(|f| f.severity == s).count() as f32);
            Ok(Measures { uneven: walls.uneven(), strength: strength(&print.bonds), flaws, time_s })
        })
        .collect();
    let mut sum = Measures::default();
    let share = 1.0 / runs.len() as f32;
    for run in runs {
        let m = run?;
        sum.uneven += share * m.uneven;
        sum.strength += share * m.strength;
        (0..3).for_each(|i| sum.flaws[i] += share * m.flaws[i]);
        sum.time_s += share * m.time_s;
    }
    Ok(sum)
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
        let before = Measures { uneven: 0.02, strength: 0.8, flaws: [0.0, 1.0, 5.0], time_s: 1000.0 };
        let goals = |smooth, strength, time| Goals { smooth, strength, time };
        assert_eq!(before.cost(&before, &Goals::default()), 0.0);
        let smoother = Measures { uneven: 0.01, time_s: 1500.0, ..before };
        assert!(smoother.cost(&before, &goals(1.0, 0.0, 0.0)) < -0.4);
        assert!(smoother.cost(&before, &goals(0.0, 0.0, 1.0)) > 0.3);
        assert!(smoother.cost(&before, &goals(1.0, 0.0, 0.2)) < 0.0);
        let stronger = Measures { strength: 0.9, ..before };
        assert!(stronger.cost(&before, &goals(1.0, 1.0, 1.0)) < 0.0);
        // Nothing makes up for a print that fails.
        let fails = Measures { flaws: [2.0, 1.0, 5.0], ..smoother };
        assert!(fails.cost(&before, &goals(1.0, 0.0, 0.0)) > smoother.cost(&before, &goals(1.0, 0.0, 0.0)) + 0.4);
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
