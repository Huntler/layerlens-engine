//! The frame of a run: what `simulate` gives back when there is nothing to change, the errors it reports and the
//! progress it reports.

use std::sync::Mutex;

use layerlens_beads::{BeadPrint, nominal};
use layerlens_gcode::{Bounds, Cancel, Options, read_bytes};
use layerlens_simulate::config::{Effects, SimConfig};
use layerlens_simulate::{Error, simulate};
use layerlens_toolpath::{Progress, Toolpaths};

/// A snippet with three layers, one extrusion each.
const GCODE: &str = "; nozzle_diameter = 0.4\nG90\nM83\n\
                     ;LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG1 X10 Y10 F3000\nG1 X20 Y10 E0.5 F1200\n\
                     ;LAYER_CHANGE\n;Z:0.4\n;TYPE:Perimeter\nG1 X20 Y20 E0.5\n\
                     ;LAYER_CHANGE\n;Z:0.6\n;TYPE:Perimeter\nG1 X10 Y20 E0.5\n";

/// The snippet as toolpaths, with or without the motion log.
fn paths(motion_log: bool) -> Toolpaths {
    let opts = Options { motion_log, ..Default::default() };
    read_bytes(GCODE.as_bytes(), &opts, &(), &Cancel::new()).expect("parses")
}

/// A print with no layers at all.
fn empty() -> Toolpaths {
    Toolpaths {
        layers: Vec::new(),
        tools: Vec::new(),
        header: Default::default(),
        bounds: Bounds::EMPTY,
        model_bounds: Bounds::EMPTY,
        report: Default::default(),
        motion: None,
        objects: Vec::new(),
    }
}

/// The default config with every effect off.
fn off() -> SimConfig {
    SimConfig { effects: zero(), ..Default::default() }
}

/// Every effect at 0.
fn zero() -> Effects {
    Effects {
        ghosting: 0.0,
        flow: 0.0,
        layer_lines: 0.0,
        top_surface: 0.0,
        seams: 0.0,
        sagging: 0.0,
        collapse: 0.0,
        stringing: 0.0,
        warping: 0.0,
        gloss: 0.0,
    }
}

/// Records what a run reports, as `(stage, fraction)` pairs.
#[derive(Default)]
struct Log(Mutex<Vec<(String, f32)>>);

impl Progress for Log {
    fn report(&self, stage: &str, fraction: f32) {
        self.0.lock().unwrap().push((stage.to_string(), fraction));
    }
}

/// The reports a `Log` collected.
fn reports(log: &Log) -> Vec<(String, f32)> {
    std::mem::take(&mut *log.0.lock().unwrap())
}

/// Whether two runs produced the same beads.
fn same(a: &BeadPrint, b: &BeadPrint) {
    assert_eq!(a.beads.len(), b.beads.len(), "{} vs {} beads", a.beads.len(), b.beads.len());
    assert_eq!(a.layer_starts, b.layer_starts);
    assert_eq!(a.layers, b.layers);
    assert_eq!(a.layer_time, b.layer_time);
    for (i, (got, want)) in a.beads.iter().zip(&b.beads).enumerate() {
        assert_eq!(got, want, "bead {i}");
    }
}

#[test]
fn zero_effects_are_the_nominal_beads() {
    let cfg = off();
    for motion_log in [false, true] {
        let p = paths(motion_log);
        let out = simulate(&p, &cfg, &(), &Cancel::new()).expect("runs");
        same(&out, &nominal(&p));
    }
}

#[test]
fn a_disabled_run_is_the_nominal_beads() {
    let cfg = SimConfig { enabled: false, ..Default::default() };
    for motion_log in [false, true] {
        let p = paths(motion_log);
        let out = simulate(&p, &cfg, &(), &Cancel::new()).expect("runs");
        same(&out, &nominal(&p));
    }
}

#[test]
fn the_default_effects_need_the_motion_log() {
    let p = paths(false);
    assert!(p.motion.is_none());
    assert!(matches!(simulate(&p, &SimConfig::default(), &(), &Cancel::new()), Err(Error::NoMotion)));
}

/// The default effects move the beads, the same way on any number of threads, and leave every layer in place.
#[test]
fn ghosting_moves_the_beads_and_is_reproducible() {
    let g = layerlens_gcode::synth::cylinder(20.0, 4.0, [100.0, 100.0]);
    let opts = Options { motion_log: true, ..Default::default() };
    let p = read_bytes(g.as_bytes(), &opts, &(), &Cancel::new()).expect("parses");
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().expect("pool");
        pool.install(|| simulate(&p, &SimConfig::default(), &(), &Cancel::new()).expect("runs"))
    };
    let one = run(1);
    same(&one, &run(16));
    let plain = nominal(&p);
    assert_ne!(one.beads, plain.beads);
    assert_eq!(one.layers, plain.layers);
    assert_eq!(one.layer_starts.len(), plain.layer_starts.len());
}

#[test]
fn a_cancelled_token_stops_the_run() {
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(matches!(simulate(&paths(true), &SimConfig::default(), &(), &cancel), Err(Error::Cancelled)));
}

#[test]
fn a_print_without_layers_is_empty() {
    let p = empty();
    assert!(matches!(simulate(&p, &SimConfig::default(), &(), &Cancel::new()), Err(Error::Empty)));
    // No layers comes first, so a cancelled token reports nothing but the empty print.
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(matches!(simulate(&p, &SimConfig::default(), &(), &cancel), Err(Error::Empty)));
}

#[test]
fn the_run_reports_simulating_from_zero_to_one() {
    let log = Log::default();
    simulate(&paths(true), &off(), &log, &Cancel::new()).expect("runs");
    assert_eq!(reports(&log), vec![("SIMULATING".to_string(), 0.0), ("SIMULATING".to_string(), 1.0)]);
}
