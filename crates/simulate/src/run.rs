//! The entry point of a run: [`simulate`] takes the toolpath and the config and gives beads back, and reports the
//! progress and the cancellation the app needs while it runs.

use layerlens_beads::{Bead, BeadPrint, nominal};
use layerlens_toolpath::{Cancel, Progress, Toolpaths};

use crate::config::{Kinematics, Method, SimConfig};
use crate::flow::Flow;
use crate::heat::{self, Air};
use crate::materials::{GENERIC, MaterialProps};
use crate::nozzle::Hotend;
use crate::plan::plan;
use crate::ringing::Ringing;
use crate::{Error, collapse, lay, layer_lines, process, profiles, ringing, stress, strings, surface, warping};

/// Strength of a plastic as a share of its stiffness (typical: 50 MPa for the 3.5 GPa of PLA).
const STRONG: f32 = 0.015;

/// Simulates a print: the beads `paths` really becomes on the machine `cfg` describes.
///
/// Everything happens in machine axes; the app turns the model itself afterwards with
/// [`BeadPrint::rotate_z`](layerlens_beads::BeadPrint::rotate_z).
///
/// A print without layers is [`Error::Empty`], a cancelled token gives [`Error::Cancelled`], and a run that is off
/// or whose effects are all zero is exactly the plain [`nominal`] beads.
pub fn simulate(paths: &Toolpaths, cfg: &SimConfig, progress: &dyn Progress, cancel: &Cancel) -> Result<BeadPrint, Error> {
    simulate_live(paths, cfg, progress, cancel, &mut |_| ())
}

/// A layer while it is printed, as [`simulate_live`] shows it.
#[derive(Clone, Copy, Debug)]
pub struct Laying<'a> {
    /// Its index.
    pub layer: usize,
    /// What the layer got since the last complete one. A layer comes back when another object of the print adds to it.
    pub beads: &'a [Bead],
    /// What still moves: the path in progress, and what hangs on the nozzle or falls. The next look replaces it.
    pub loose: &'a [Bead],
    /// These beads are final but for the warping at the end; otherwise a longer list follows, with the same beginning.
    pub complete: bool,
    /// Where the nozzle is, mm.
    pub nozzle: [f32; 3],
    /// Time on the printer since the start, s.
    pub time_s: f64,
}

/// Like [`simulate`]; `show` sees the print grow. [`Method::Fast`] does not print in order, so it shows
/// nothing before the end.
pub fn simulate_live(
    paths: &Toolpaths,
    cfg: &SimConfig,
    progress: &dyn Progress,
    cancel: &Cancel,
    show: &mut dyn FnMut(Laying),
) -> Result<BeadPrint, Error> {
    if paths.layers.is_empty() {
        return Err(Error::Empty);
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut cfg = cfg.sanitized();
    let (printer, closed) = profiles::fit(&cfg.printer, &paths.header);
    cfg.printer = printer;
    let cfg = cfg;
    progress.report("SIMULATING", 0.0);
    if !cfg.enabled || cfg.is_neutral() {
        let out = nominal(paths);
        progress.report("SIMULATING", 1.0);
        return Ok(out);
    }
    let Some(motion) = paths.motion.as_deref() else { return Err(Error::NoMotion) };
    let materials: Vec<MaterialProps> = paths.tools.iter().map(|t| cfg.material_for(t.kind.as_deref().unwrap_or_default())).collect();
    let stop = |done: f32| {
        progress.report("SIMULATING", done);
        if cancel.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    };
    let on = &cfg.effects;
    let plan = plan(motion, &cfg.printer);
    stop(0.15)?;
    let air = Air::new(motion, &cfg);
    let hotend = Hotend::new(&paths.header, &cfg.printer);
    let hotend = if cfg.method == Method::Fluid { hotend.solve(cfg.fluid.melt_zone_mm) } else { hotend };
    let loads = match cfg.kinematics_for(&paths.header) {
        Kinematics::Bedslinger => ringing::loads(motion, &materials.iter().map(|m| m.density_g_cm3).collect::<Vec<_>>()),
        _ => Vec::new(),
    };
    if cfg.method != Method::Fast {
        let main = main_material(paths, &materials);
        let case = stress::Case { cfg: &cfg, material: &main, air };
        // Each takes long on a large print, and they do not need each other.
        let (flow, (ringing, order)) = rayon::join(
            || Flow::new(motion, &plan, &cfg, &materials, &air, &hotend),
            || rayon::join(|| (on.ghosting > 0.0).then(|| Ringing::new(&plan, &cfg.printer, &loads)), || process::Order::of(paths, motion)),
        );
        let job = process::Job {
            paths,
            motion,
            plan: &plan,
            cfg: &cfg,
            flow,
            ringing,
            materials: &materials,
            main,
            hotend,
            grips: case.grips(),
            closed: closed && cfg.printer.chamber_c.is_none(),
            air,
        };
        // The stress needs only the plan, so it is solved beside the process.
        let (printed, bent) = std::thread::scope(|threads| {
            let bent = threads.spawn(|| stress::solve(&nominal(paths), &case, cancel));
            (process::run(&job, order, progress, cancel, show), bent.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        });
        let (mut out, bonds) = printed?;
        if let Some(bent) = bent {
            let strength = STRONG * main.stiffness_gpa * 1e3;
            out.notes.extend(bent.notes(&out.layers, &bonds, strength));
            bent.apply(&mut out);
        }
        progress.report("SIMULATING", 1.0);
        return Ok(out);
    }
    let job = lay::Job {
        motion,
        plan: &plan,
        cfg: &cfg,
        flow: (on.flow > 0.0 || on.stringing > 0.0).then(|| Flow::new(motion, &plan, &cfg, &materials, &air, &hotend)),
        ringing: (on.ghosting > 0.0).then(|| Ringing::new(&plan, &cfg.printer, &loads)),
    };
    let (mut out, mut laid) = lay::apply(paths, &job, nominal(paths));
    stop(0.4)?;
    let mut hung = Vec::new();
    if on.collapse > 0.0 || on.sagging > 0.0 {
        (out, laid, hung) = collapse::apply(out, laid, motion, &materials, &air, &cfg);
    }
    stop(0.5)?;
    if on.gloss > 0.0 || on.layer_lines > 0.0 || on.sagging > 0.0 {
        let mut warmth = heat::warmth(&out, &laid, motion, &materials, &air);
        // What hung in the air has sunk already.
        warmth.sinks.iter_mut().zip(&hung).filter(|(_, hung)| **hung).for_each(|(s, _)| *s = 0.0);
        if on.gloss > 0.0 {
            heat::gloss(&mut out, &laid, &warmth, &materials, on.gloss);
        }
        if on.layer_lines > 0.0 {
            heat::shrink(&mut out, &warmth, &materials, paths, on.layer_lines);
        }
        stop(0.65)?;
        if on.sagging > 0.0 {
            out = surface::sag(out, &warmth, &cfg);
        }
    }
    stop(0.8)?;
    if on.top_surface > 0.0 {
        out = surface::tops(out, &cfg);
    }
    layer_lines::apply(&mut out, &cfg);
    if let Some(flow) = job.flow.as_ref().filter(|_| on.stringing > 0.0) {
        stop(0.9)?;
        out = strings::add(out, motion, &plan, flow, &materials, &air, &cfg);
    }
    // Last, because it depends on all layers.
    if on.warping > 0.0 {
        warping::apply(&mut out, &cfg, &main_material(paths, &materials), &air);
    }
    stop(1.0)?;
    Ok(out)
}

/// The material most of the print is made of.
fn main_material(paths: &Toolpaths, materials: &[MaterialProps]) -> MaterialProps {
    let mut lengths = vec![0.0f64; materials.len()];
    for s in paths.layers.iter().flat_map(|l| &l.segments) {
        if let Some(sum) = lengths.get_mut(s.filament as usize) {
            *sum += f64::from(s.length());
        }
    }
    let most = (0..lengths.len()).max_by(|a, b| lengths[*a].total_cmp(&lengths[*b]));
    most.map_or(GENERIC, |i| materials[i])
}
