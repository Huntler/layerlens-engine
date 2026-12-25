//! # layerlens-optimize
//!
//! Finds the slicer settings that print a part best. It slices the part with different ones, simulates every version with
//! `layerlens-simulate`, looks it over with `layerlens-inspect`, and learns from what came out what to try next.
//!
//! The search is Bayesian optimization: a Gaussian process guesses from the versions so far how good any other would be and
//! how sure that is, and the next one is where the most is to be gained. A version costs seconds to minutes and there are many
//! settings, some of them a choice, so that a grid or an evolution would need far too many.
//!
//! Supports are tried as well, everywhere or only where they are needed: a simulation without any shows where the print fails, and
//! the faces there are painted for the slicer.
//!
//! [`optimize`] does it all. It does not know how to slice: that is a [`Slicer`], which the app brings along.
#![deny(missing_docs)]

mod gauss;
mod measure;
mod paint;
mod settings;

pub use measure::{Goals, Measures};
pub use settings::{Project, ProjectError, Range, SETTINGS, Setting, Supports};

use std::time::Instant;

use layerlens_gcode::{self as gcode, Cancel, Toolpaths};
use layerlens_simulate::config::SimConfig;

use gauss::{Dice, Gauss};
use measure::{Whole, fails, measure};
use settings::{SUPPORTS, UNPAINTED};

/// Slices projects.
pub trait Slicer {
    /// Slices a plate (1-based) of a project (the bytes of a `.3mf`).
    fn slice(&self, project: &[u8], plate: u32, cancel: &Cancel) -> Result<Sliced, String>;
}

/// A sliced plate.
pub struct Sliced {
    /// The project with the G-code of the plate, a `.gcode.3mf`.
    pub file: Vec<u8>,
    /// How long it prints, s; `None` takes the time from the speeds in the G-code.
    pub time_s: Option<f32>,
}

/// Why a search ended without a result.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The file can't be used.
    #[error(transparent)]
    Project(#[from] ProjectError),
    /// The slicer failed on the settings the project has.
    #[error("the slicer failed: {0}")]
    Slicer(String),
    /// The simulation failed.
    #[error("the simulation failed: {0}")]
    Simulation(String),
    /// None of the chosen settings can be changed in this project.
    #[error("none of the chosen settings can be changed in this project")]
    NoSettings,
    /// It was cancelled.
    #[error("cancelled")]
    Cancelled,
}

/// What to do.
#[derive(Clone, Debug)]
pub struct Job {
    /// The plate to print, 1-based.
    pub plate: u32,
    /// What matters.
    pub goals: Goals,
    /// The slicer's names of the settings that may change, see [`SETTINGS`].
    pub keys: Vec<String>,
    /// How many versions to try, the first one with the settings as they are.
    pub tries: u32,
    /// Runs per version, each with other chances.
    pub seeds: u32,
    /// The printer and its surroundings.
    pub config: SimConfig,
    /// The search simulates only the lower part of a large print, about as much as takes this long, s; the best version is
    /// then checked whole.
    pub patience_s: f32,
}

impl Default for Job {
    fn default() -> Self {
        Job {
            plate: 1,
            goals: Goals::default(),
            keys: SETTINGS.iter().map(|s| s.key.to_string()).collect(),
            tries: 30,
            seeds: 2,
            config: SimConfig::default(),
            patience_s: 40.0,
        }
    }
}

/// One version that was tried.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// Its settings, in the order of [`Found::settings`].
    pub values: Vec<f64>,
    /// How it came out; `None` when the slicer refused it.
    pub measures: Option<Measures>,
    /// How bad it is, see [`Measures::cost`].
    pub cost: f64,
}

/// What the search is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    /// It knows what it can change: the settings with their values now.
    Settings(&'a [(Setting, f64)]),
    /// It looks where the print fails without supports.
    Scouting,
    /// Only the lowest layers of so many are simulated while searching.
    Cut(usize, usize),
    /// It starts a version; how many there are at most, counting the checks at the end.
    Trying(usize, usize),
    /// A version is done.
    Tried(&'a Trial),
    /// The best ones are checked on the whole print.
    Checking,
}

/// A setting that should change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    /// Which.
    pub setting: Setting,
    /// Its value before and after.
    pub from: f64,
    /// See `from`.
    pub to: f64,
}

/// What the search found.
pub struct Found {
    /// What was allowed to change, with the values before.
    pub settings: Vec<(Setting, f64)>,
    /// What should change; empty when the settings were the best already.
    pub changes: Vec<Change>,
    /// The print before and after, whole.
    pub before: Measures,
    /// See `before`.
    pub after: Measures,
    /// The project with the new settings, sliced.
    pub file: Vec<u8>,
    /// All versions, in the order they were tried.
    pub trials: Vec<Trial>,
}

/// A version that was sliced: the file, what is printed and how long.
struct Version {
    file: Vec<u8>,
    paths: Toolpaths,
    whole: Whole,
}

struct Search<'a> {
    job: &'a Job,
    project: Project,
    slicer: &'a dyn Slicer,
    cancel: &'a Cancel,
    settings: Vec<(Setting, f64)>,
    /// The supports the project has.
    supports: Supports,
    /// The filament most of the print is made of.
    tool: usize,
    /// Simulate only up to this height, mm.
    upto: Option<f32>,
    before: Measures,
    trials: Vec<Trial>,
    planned: usize,
    dice: Dice,
}

/// Finds better settings for a plate of `project`. `watch` hears how it goes; `cancel` stops it.
pub fn optimize(project: &Project, job: &Job, slicer: &dyn Slicer, watch: &mut dyn FnMut(Event), cancel: &Cancel) -> Result<Found, Error> {
    let first = slice(slicer, project.bytes(), job.plate, cancel)?;
    let tool = main_tool(&first.paths);
    let mut settings: Vec<(Setting, f64)> = project.settings(tool).into_iter().filter(|(s, _)| job.keys.iter().any(|k| k == s.key)).collect();
    let supports = project.supports();
    if settings.iter().all(|(s, _)| s.key != SUPPORTS) {
        settings.retain(|(s, _)| s.matters(supports));
    }
    if settings.is_empty() {
        return Err(Error::NoSettings);
    }
    let planned = job.tries.max(2) as usize + CHECKS;
    watch(Event::Trying(1, planned));
    let start = Instant::now();
    let whole = measure(&first.paths, &job.config, job.seeds, first.whole, cancel)?;
    let took = start.elapsed().as_secs_f32();
    let props = scout(project, job, slicer, (&first, tool), settings, watch, cancel)?;
    let settings = props.settings;
    watch(Event::Settings(&settings));
    let now: Vec<f64> = settings.iter().map(|s| s.1).collect();
    let mut search = Search {
        job,
        project: props.project,
        slicer,
        cancel,
        settings,
        supports,
        tool,
        upto: None,
        before: whole,
        trials: vec![Trial { values: now, measures: Some(whole), cost: 0.0 }],
        planned,
        dice: Dice(job.config.seed ^ 0x5EED),
    };
    let share = job.patience_s / took.max(1e-3);
    if let Some(layers) = lower(&first.paths, share).and_then(|l| reaching(&first.paths, l, props.top)) {
        watch(Event::Cut(layers, first.paths.layers.len()));
        search.upto = Some(first.paths.layers[layers - 1].z_top);
        search.before = measure(&cut(&first.paths, search.upto), &job.config, job.seeds, first.whole, cancel)?;
        search.trials[0].measures = Some(search.before);
    }
    watch(Event::Tried(&search.trials[0]));
    search.look_around(watch)?;
    search.learn(watch)?;
    search.finish(first, whole, watch)
}

/// What the look at the print without supports has shown.
struct Props {
    /// The project, painted if faces need support.
    project: Project,
    /// What can be tried with a use.
    settings: Vec<(Setting, f64)>,
    /// Height of the highest face that needs support, mm.
    top: Option<f32>,
}

/// Finds out where the print fails without supports, and leaves out of `settings` what could only cost. `first`: the print as it is,
/// and the filament most of it is made of.
fn scout(
    project: &Project,
    job: &Job,
    slicer: &dyn Slicer,
    (first, tool): (&Version, usize),
    mut settings: Vec<(Setting, f64)>,
    watch: &mut dyn FnMut(Event),
    cancel: &Cancel,
) -> Result<Props, Error> {
    let Some(k) = settings.iter().position(|(s, _)| s.key == SUPPORTS) else {
        return Ok(Props { project: project.clone(), settings, top: None });
    };
    watch(Event::Scouting);
    let supports = project.supports();
    let spots = if supports == Supports::Off {
        fails(&first.paths, &job.config, cancel)?
    } else {
        match slice(slicer, &project.with(&[(settings[k].0, 0.0)], tool)?, job.plate, cancel) {
            Ok(bare) => fails(&bare.paths, &job.config, cancel)?,
            Err(Error::Slicer(e)) => {
                log::warn!("the slicer refused the print without supports: {e}");
                Vec::new()
            }
            Err(e) => return Err(e),
        }
    };
    let paint = paint::paint(project.bytes(), job.plate, &spots);
    log::info!("without supports the print fails at {} spots; faces to paint: {}", spots.len(), paint.is_some());
    if spots.is_empty() && supports == Supports::Off && settings.iter().any(|(s, _)| !s.of_supports()) {
        // Nothing falls, so supports would only cost.
        settings.retain(|(s, _)| !s.of_supports());
    } else if paint.is_none() && !supports.painted() {
        settings[k].0 = settings[k].0.first_choices(UNPAINTED);
    }
    let top = paint.as_ref().map(|p| p.top);
    let project = paint.map_or_else(|| project.clone(), |p| project.painted(p.files));
    Ok(Props { project, settings, top })
}

/// Versions kept for the checks at the end.
const CHECKS: usize = 3;
/// Points the search looks at before it chooses the next one.
const GLANCES: usize = 3000;
/// What a setting must be worth to be changed: less can't be told from chance and is one more thing to wonder about.
const WORTH: f64 = 0.01;

impl Search<'_> {
    /// From 0 to 1 in every setting; a choice stays as it is.
    fn squeeze(&self, values: &[f64]) -> Vec<f64> {
        let one = |((s, _), v): (&(Setting, f64), &f64)| match s.range {
            Range::Number { min, max, .. } if max > min => (v - min) / (max - min),
            Range::Number { .. } => 0.0,
            Range::Choice(_) => *v,
        };
        self.settings.iter().zip(values).map(one).collect()
    }

    fn stretch(&self, point: &[f64]) -> Vec<f64> {
        let one = |((s, _), p): (&(Setting, f64), &f64)| match s.range {
            Range::Number { min, max, .. } => s.round(min + p.clamp(0.0, 1.0) * (max - min)),
            Range::Choice(_) => s.round(*p),
        };
        self.settle(self.settings.iter().zip(point).map(one).collect())
    }

    /// Leaves everything as it was that does nothing with the supports of this version: versions that differ only there are the same.
    fn settle(&self, mut values: Vec<f64>) -> Vec<f64> {
        let kind = self.settings.iter().position(|(s, _)| s.key == SUPPORTS).map_or(self.supports, |k| Supports::of(values[k]));
        for (v, (s, before)) in values.iter_mut().zip(&self.settings) {
            if !s.matters(kind) {
                *v = *before;
            }
        }
        values
    }

    fn choices(&self, k: usize) -> usize {
        if let Range::Choice(names) = self.settings[k].0.range { names.len() } else { 0 }
    }

    /// Slices, simulates and keeps a version.
    fn try_out(&mut self, values: Vec<f64>, watch: &mut dyn FnMut(Event)) -> Result<(), Error> {
        watch(Event::Trying(self.trials.len() + 1, self.planned));
        let trial = match self.version(&values) {
            Ok(v) => {
                let paths = cut(&v.paths, self.upto);
                let measures = measure(&paths, &self.job.config, self.job.seeds, v.whole, self.cancel)?;
                Trial { cost: measures.cost(&self.before, &self.job.goals), measures: Some(measures), values }
            }
            Err(Error::Slicer(e)) => {
                log::warn!("the slicer refused a version: {e}");
                let worst = self.trials.iter().map(|t| t.cost).fold(0.0, f64::max);
                Trial { values, measures: None, cost: worst }
            }
            Err(e) => return Err(e),
        };
        watch(Event::Tried(&trial));
        self.trials.push(trial);
        Ok(())
    }

    fn changes(&self, values: &[f64]) -> Vec<Change> {
        let all = self.settings.iter().zip(values).map(|((s, from), to)| Change { setting: *s, from: *from, to: *to });
        all.filter(|c| (c.to - c.from).abs() > 1e-9).collect()
    }

    fn version(&self, values: &[f64]) -> Result<Version, Error> {
        let changes: Vec<(Setting, f64)> = self.changes(values).iter().map(|c| (c.setting, c.to)).collect();
        slice(self.slicer, &self.project.with(&changes, self.tool)?, self.job.plate, self.cancel)
    }

    /// The first versions, spread evenly: every setting has each part of its range once.
    fn look_around(&mut self, watch: &mut dyn FnMut(Event)) -> Result<(), Error> {
        let count = (self.settings.len() + 1).min(self.job.tries.saturating_sub(1) as usize / 2).max(1);
        let order: Vec<Vec<usize>> = (0..self.settings.len()).map(|_| self.shuffled(count)).collect();
        for i in 0..count {
            let mut point = Vec::with_capacity(order.len());
            for (k, order) in order.iter().enumerate() {
                point.push(match self.choices(k) {
                    0 => (order[i] as f64 + self.dice.roll()) / count as f64,
                    names => (order[i] % names) as f64,
                });
            }
            let values = self.stretch(&point);
            if self.trials.iter().all(|t| t.values != values) {
                self.try_out(values, watch)?;
            }
        }
        Ok(())
    }

    fn shuffled(&mut self, n: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            order.swap(i, (self.dice.roll() * (i + 1) as f64) as usize % (i + 1));
        }
        order
    }

    fn model(&mut self) -> Gauss {
        let points: Vec<Vec<f64>> = self.trials.iter().map(|t| self.squeeze(&t.values)).collect();
        let seen: Vec<f64> = self.trials.iter().map(|t| t.cost).collect();
        let choice: Vec<bool> = (0..self.settings.len()).map(|k| self.choices(k) > 0).collect();
        Gauss::fit(&points, &seen, &choice, &mut self.dice)
    }

    /// Versions by what the model thinks of them, the best first: one try alone may have been lucky.
    fn ranked(&self, model: &Gauss) -> Vec<(f64, usize)> {
        let tried = self.trials.iter().enumerate().filter(|(_, t)| t.measures.is_some());
        let mut all: Vec<(f64, usize)> = tried.map(|(i, t)| (model.guess(&self.squeeze(&t.values))[0], i)).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all
    }

    /// Tries what promises the most until the tries are used up.
    fn learn(&mut self, watch: &mut dyn FnMut(Event)) -> Result<(), Error> {
        while self.trials.len() < self.job.tries as usize {
            let model = self.model();
            let ranked = self.ranked(&model);
            let best = ranked[0].0;
            let mut next: Option<(f64, Vec<f64>)> = None;
            for glance in 0..GLANCES {
                // Anywhere, or close to one of the best.
                let near = (glance % 3 > 0).then(|| self.squeeze(&self.trials[ranked[glance % ranked.len().min(4)].1].values));
                let point = self.somewhere(near.as_deref(), 0.03 * f64::from(1 << (glance % 4)));
                let values = self.stretch(&point);
                if self.trials.iter().any(|t| t.values == values) {
                    continue;
                }
                let gain = model.gain(&self.squeeze(&values), best);
                if next.as_ref().is_none_or(|(g, _)| gain > *g) {
                    next = Some((gain, values));
                }
            }
            let Some((_, values)) = next else { break };
            self.try_out(values, watch)?;
        }
        Ok(())
    }

    fn somewhere(&mut self, near: Option<&[f64]>, spread: f64) -> Vec<f64> {
        (0..self.settings.len())
            .map(|k| {
                let names = self.choices(k) as f64;
                match near {
                    Some(p) if names > 0.0 && self.dice.roll() < 0.8 => p[k],
                    _ if names > 0.0 => (self.dice.roll() * names).floor().min(names - 1.0),
                    // Some settings stay, so that a single one can move alone.
                    Some(p) if self.dice.roll() < 0.4 => p[k],
                    Some(p) => (p[k] + spread * self.dice.normal()).clamp(0.0, 1.0),
                    None => self.dice.roll(),
                }
            })
            .collect()
    }

    /// Takes back every change that is hardly worth it or can't be told from chance, the least useful first.
    fn plain(&self, model: &Gauss, values: &[f64]) -> Vec<f64> {
        let guess = |v: &[f64]| model.guess(&self.squeeze(v))[0];
        let mut values = values.to_vec();
        let worth = WORTH.max(0.2 * model.noise());
        let most = guess(&values) + 2.0 * worth;
        loop {
            let now = guess(&values);
            let back = |k: usize| {
                let mut v = values.clone();
                v[k] = self.settings[k].1;
                let v = self.settle(v);
                (guess(&v), v)
            };
            let changed = (0..values.len()).filter(|k| values[*k] != self.settings[*k].1);
            match changed.map(back).min_by(|a, b| a.0.total_cmp(&b.0)) {
                Some((cost, v)) if cost < now + worth && cost < most => values = v,
                _ => return values,
            }
        }
    }

    /// Checks the best versions on the whole print, and keeps the settings as they were if none is better there.
    fn finish(mut self, first: Version, whole: Measures, watch: &mut dyn FnMut(Event)) -> Result<Found, Error> {
        let model = self.model();
        let ranked = self.ranked(&model);
        let top = self.trials[ranked[0].1].values.clone();
        let mut open = vec![self.plain(&model, &top), top];
        open.extend(ranked.iter().skip(1).map(|(_, i)| self.trials[*i].values.clone()));
        let mut seen: Vec<Vec<f64>> = vec![self.trials[0].values.clone()];
        let mut best: Option<(f64, Vec<f64>, Version, Measures)> = None;
        watch(Event::Checking);
        for values in open {
            if seen.len() > CHECKS {
                break;
            }
            if seen.contains(&values) {
                continue;
            }
            watch(Event::Trying(self.trials.len() + seen.len(), self.trials.len() + CHECKS));
            seen.push(values.clone());
            let version = match self.version(&values) {
                Err(Error::Slicer(_)) => continue,
                v => v?,
            };
            let measures = measure(&version.paths, &self.job.config, self.job.seeds, version.whole, self.cancel)?;
            let cost = measures.cost(&whole, &self.job.goals);
            // The first ones have the fewest changes: another must be clearly better.
            if cost < -WORTH && best.as_ref().is_none_or(|b| cost < b.0 - WORTH) {
                best = Some((cost, values, version, measures));
            }
        }
        let (changes, after, file) = match best {
            Some((_, values, version, measures)) => (self.changes(&values), measures, version.file),
            None => (Vec::new(), whole, first.file),
        };
        Ok(Found { settings: self.settings, changes, before: whole, after, file, trials: self.trials })
    }
}

fn slice(slicer: &dyn Slicer, project: &[u8], plate: u32, cancel: &Cancel) -> Result<Version, Error> {
    let sliced = slicer.slice(project, plate, cancel);
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let sliced = sliced.map_err(Error::Slicer)?;
    let options = gcode::Options { motion_log: true, ..Default::default() };
    let paths = gcode::read_3mf(&sliced.file, plate, &options, &(), cancel).map_err(|e| Error::Slicer(e.to_string()))?;
    let whole = Whole { time_s: sliced.time_s.unwrap_or(paths.report.time_s as f32), support: measure::supports(&paths) };
    Ok(Version { file: sliced.file, paths, whole })
}

/// The filament most of the print is made of.
fn main_tool(paths: &Toolpaths) -> usize {
    let mut long = vec![0.0f32; paths.tools.len().max(1)];
    for s in paths.layers.iter().flat_map(|l| &l.segments) {
        if let Some(sum) = long.get_mut(usize::from(s.filament)) {
            *sum += s.length();
        }
    }
    (0..long.len()).max_by(|a, b| long[*a].total_cmp(&long[*b])).unwrap_or(0)
}

/// How many of the lowest layers hold about `share` of the print; `None` when it needs no cut. A print that is only half done is a
/// real one, so nothing is wrong with simulating it; a slice from the middle would lack the heat and the plate below.
fn lower(paths: &Toolpaths, share: f32) -> Option<usize> {
    let total = paths.segment_count() as f32;
    if share >= 0.9 || !in_order(paths) {
        return None;
    }
    let mut sum = 0.0;
    let enough = paths.layers.iter().position(|l| {
        sum += l.segments.len() as f32;
        sum >= share * total
    })?;
    // A few layers say nothing about walls.
    let layers = (enough + 1).max(20);
    (layers < paths.layers.len()).then_some(layers)
}

/// So far above the highest face that needs support, mm, the print has to be simulated to see whether that held.
const ABOVE: f32 = 2.0;

/// The lowest layers, at least `layers`, up to above the highest face that needs support. `None` when that is all of them.
fn reaching(paths: &Toolpaths, layers: usize, top: Option<f32>) -> Option<usize> {
    let above = |top: f32| paths.layers.iter().take_while(|l| l.z_top < top + ABOVE).count() + 1;
    let layers = layers.max(top.map_or(0, above));
    (layers < paths.layers.len()).then_some(layers)
}

/// Whether every layer is printed after the ones below: not so when a plate is printed object by object.
fn in_order(paths: &Toolpaths) -> bool {
    let Some(motion) = &paths.motion else { return false };
    let mut last = 0;
    motion.segment_moves.iter().all(|moves| {
        let low = moves.iter().min().is_none_or(|m| *m >= last);
        last = moves.iter().max().map_or(last, |m| (*m).max(last));
        low
    })
}

/// The print up to a height, mm: other settings may give other layers.
fn cut(paths: &Toolpaths, upto: Option<f32>) -> Toolpaths {
    let mut paths = paths.clone();
    let Some(z) = upto else { return paths };
    let keep = paths.layers.iter().position(|l| l.z_top > z + 1e-3).unwrap_or(paths.layers.len());
    paths.layers.truncate(keep);
    if let Some(motion) = &paths.motion {
        let mut motion = (**motion).clone();
        motion.segment_moves.truncate(keep);
        let last = motion.segment_moves.iter().flatten().max().map_or(0, |m| *m as usize + 1);
        motion.moves.truncate(last);
        paths.motion = Some(std::sync::Arc::new(motion));
    }
    paths.update_bounds();
    paths
}

#[cfg(test)]
mod tests;
