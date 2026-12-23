//! What an inspection finds in a print: `inspect_info <file> [config.json]`.
use std::sync::Arc;
use std::time::Instant;

use layerlens_beads::{Part, Placement, build, nominal};
use layerlens_gcode::{Cancel, Options, read_path};
use layerlens_inspect::{Looks, Report, Severity, find, look};
use layerlens_simulate::{config::SimConfig, simulate};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = args
        .get(1)
        .map_or_else(SimConfig::default, |f| SimConfig::from_json(&std::fs::read_to_string(f).expect("read the config")).expect("config").0);
    let cancel = Cancel::new();
    let paths = read_path(&args[0], &Options { motion_log: true, ..Default::default() }, &(), &cancel).expect("read the print");
    let print = simulate(&paths, &cfg, &(), &cancel).expect("simulate");
    let start = Instant::now();
    let plan = build(&nominal(&paths), &Default::default(), &cancel).expect("a tree");
    println!("tree of the plan {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
    let start = Instant::now();
    let mut found = find(&print, &plan, &cancel).expect("not cancelled");
    println!("{} beads looked over in {:.0} ms", print.beads.len(), start.elapsed().as_secs_f64() * 1e3);
    let tree = Part { bvh: Arc::new(build(&print, &Default::default(), &cancel).expect("a tree")), placement: Placement::IDENTITY };
    let start = Instant::now();
    let (looks, parts) = (Looks::default(), [tree]);
    found.findings.iter_mut().for_each(|f| look(&looks, &parts, f));
    let mut report = Report { findings: found.findings, joints: Vec::new() };
    report.sort();
    println!("looked at from all sides in {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
    for s in Severity::ALL {
        println!("{}: {}", s.label(), report.count(s));
    }
    for f in &report.findings {
        println!(
            "{:<9} {:<20} {:<20} {:>6.0} mm  layers {:>3}-{:<3} at {:.1?} from {:.1?}{}",
            f.severity.label(),
            f.kind.label(),
            f.kind.describe(f.value),
            f.length,
            f.layers[0] + 1,
            f.layers[1] + 1,
            f.at,
            f.view,
            if f.hidden { " HIDDEN" } else { "" }
        );
    }
}
