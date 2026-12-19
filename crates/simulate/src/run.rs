//! The entry point of a run: [`simulate`] takes the toolpath and the config and gives beads back, and reports the
//! progress and the cancellation the app needs while it runs.

use layerlens_beads::{BeadPrint, nominal};
use layerlens_toolpath::{Cancel, Progress, Toolpaths};

use crate::config::SimConfig;
use crate::plan::plan;
use crate::{Error, ghosting};

/// Simulates a print: the beads `paths` really becomes on the machine `cfg` describes.
///
/// Everything happens in machine axes; the app turns the model itself afterwards with
/// [`BeadPrint::rotate_z`](layerlens_beads::BeadPrint::rotate_z).
///
/// A print without layers is [`Error::Empty`], a cancelled token gives [`Error::Cancelled`], and a run that is off
/// or whose effects are all zero is exactly the plain [`nominal`] beads.
pub fn simulate(paths: &Toolpaths, cfg: &SimConfig, progress: &dyn Progress, cancel: &Cancel) -> Result<BeadPrint, Error> {
    if paths.layers.is_empty() {
        return Err(Error::Empty);
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let cfg = cfg.sanitized();
    progress.report("SIMULATING", 0.0);
    if !cfg.enabled || cfg.is_neutral() {
        let out = nominal(paths);
        progress.report("SIMULATING", 1.0);
        return Ok(out);
    }
    let Some(motion) = paths.motion.as_deref() else { return Err(Error::NoMotion) };
    let mut out = nominal(paths);
    if cfg.effects.ghosting > 0.0 {
        let plan = plan(motion, &cfg.printer);
        progress.report("SIMULATING", 0.3);
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        out = ghosting::apply(paths, motion, &plan, &cfg, out);
    }
    // The stages still to come go here: extrusion, layer lines, heat, sagging, strings and warping.
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    progress.report("SIMULATING", 1.0);
    Ok(out)
}
