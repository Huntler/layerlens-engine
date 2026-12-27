//! The frame of a run: what `simulate` gives back when there is nothing to change, the errors it reports and the
//! progress it reports.

use std::sync::Mutex;

use layerlens_beads::{BeadPrint, nominal};
use layerlens_gcode::{Bounds, Cancel, Options, read_bytes};
use layerlens_simulate::config::{Effects, Method, SimConfig};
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

/// The model of lines: much faster than the fluid, which has its own tests.
fn lines() -> SimConfig {
    SimConfig { method: Method::Process, ..Default::default() }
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
        curling: 0.0,
        soft_walls: 0.0,
        wall_pull: 0.0,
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
        pool.install(|| simulate(&p, &lines(), &(), &Cancel::new()).expect("runs"))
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

/// Hollow boxes of PLA, one line thick, as Heuer et al. printed them (Manufacturing Rev. 8, 32, 2021: 22 mm, line 0.5 × 0.3 mm, 30 mm/s,
/// bed 60 °C, full fan). `wait`: how long the nozzle is elsewhere in every layer, s.
fn boxed(nozzle: u32, wait: f32) -> Toolpaths {
    let mut g = format!("; nozzle_diameter = 0.4\nG90\nM83\nM104 S{nozzle}\nM140 S60\nM106 S255\n");
    for l in 1..=60 {
        let z = 0.3 * l as f32;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.3\n;TYPE:External perimeter\nG1 Z{z:.1} F3000\nG1 X50 Y50 F6000\n");
        for [x, y] in [[72, 50], [72, 72], [50, 72], [50, 50]] {
            g += &format!("G1 X{x} Y{y} E1.196 F1800\n");
        }
        if wait > 0.0 {
            g += &format!("G4 P{:.0}\n", 1e3 * wait);
        }
    }
    read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses")
}

/// There a hotter nozzle welds better and a longer layer worse, most of it within the first ten seconds, and no weld gets as strong as
/// solid plastic. The model does not know the last for the fastest layers: they lie on plastic so hot that it takes them for healed.
#[test]
fn welds_depend_on_heat_and_time_as_measured() {
    let weld = |nozzle: u32, wait: f32| {
        let print = simulate(&boxed(nozzle, wait), &lines(), &(), &Cancel::new()).expect("runs");
        print.bonds[20..50].iter().sum::<f32>() / 30.0
    };
    let found = [190, 210, 230].map(|nozzle| [0.3, 6.3, 10.8, 15.6, 20.5].map(|wait| weld(nozzle, wait)));
    found.iter().zip([190, 210, 230]).for_each(|(f, n)| println!("{n} °C: {f:.2?} after 3.2, 9.2, 13.7, 18.5 and 23.4 s"));
    assert!((1..5).all(|t| found[0][t] < found[1][t] && found[1][t] < found[2][t]), "{found:?}");
    assert!(found.iter().all(|f| f[0] > f[1] && f[0] - f[1] > 2.0 * (f[1] - f[4])), "{found:?}");
    assert!(found.iter().all(|f| f[1..].iter().all(|f| *f < 1.0)), "{found:?}");
}

/// "3 exaggerated" has to show, or the wizard of LayerLens has nothing to offer to a printer with bad seams.
#[test]
fn stronger_seams_stand_out_where_the_loops_start() {
    let paths = boxed(210, 0.0);
    // How much wider the first millimetre of the loops is than their sides, mm.
    let blob = |seams: f32| {
        let mut cfg = lines();
        assert!(cfg.set("effects.seams", seams));
        let print = simulate(&paths, &cfg, &(), &Cancel::new()).expect("runs");
        let mean = |near: &dyn Fn(f32) -> bool| {
            let of = (10..50).flat_map(|l| print.layer(l)).filter(|b| b.a[1] < 50.3 && b.b[1] < 50.3 && near(0.5 * (b.a[0] + b.b[0])));
            let (sum, n) = of.fold((0.0, 0), |(s, n), b| (s + b.width[0].max(b.width[1]), n + 1));
            sum / n.max(1) as f32
        };
        mean(&|x| x > 50.1 && x < 51.0) - mean(&|x| x > 58.0 && x < 64.0)
    };
    let found = [1.0, 2.0, 3.0].map(blob);
    println!("wider at the seam: {found:.3?} mm");
    assert!(found[0] < 0.05 && found[1] > found[0] + 0.03 && found[2] > found[1] + 0.03 && found[2] < 0.3, "{found:?}");
}
