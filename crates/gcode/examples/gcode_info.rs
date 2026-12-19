//! Prints a summary of a G-code file: `cargo run --release --example gcode_info -- file.gcode.3mf`
use layerlens_gcode::Options;

fn options(motion_log: bool) -> Options {
    Options { motion_log, ..Default::default() }
}

/// The median parse time of `n` runs, with the motion log on or off.
fn median(path: &str, motion_log: bool, n: usize) -> std::time::Duration {
    let mut times: Vec<f64> = (0..n)
        .map(|_| {
            let t = std::time::Instant::now();
            layerlens_gcode::read_path(path, &options(motion_log), &(), &layerlens_gcode::Cancel::new()).expect("read");
            t.elapsed().as_secs_f64()
        })
        .collect();
    times.sort_by(f64::total_cmp);
    std::time::Duration::from_secs_f64(times[times.len() / 2])
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: gcode_info <file>");
    let t = std::time::Instant::now();
    let p = layerlens_gcode::read_path(&path, &options(true), &(), &layerlens_gcode::Cancel::new()).expect("read");
    let r = p.report();
    println!("parsed in {:?}", t.elapsed());
    if let Some(m) = &p.motion {
        println!("motion log: {} moves, {} states", m.moves.len(), m.states.len());
    }
    println!(
        "flavour {:?} lines {} moves {} segments {} layers {} (header {:?})",
        r.flavour,
        r.lines,
        r.moves,
        r.segments,
        p.layers.len(),
        r.header_layer_count
    );
    println!("bounds {:?}\nmodel  {:?}", p.bounds, p.model_bounds);
    println!("extruded {:.0} mm3, deposited {:.0} mm3, est widths {}", r.extruded_mm3, r.deposited_mm3, r.estimated_widths);
    println!("tools {:?}", p.tools);
    println!("nozzle {} fil {} bed {:?}", p.header.nozzle_diameter, p.header.filament_diameter, p.header.bed_type);
    println!("first layers: {:?}", p.layers.iter().take(3).map(|l| (l.z_top, l.height, l.segments.len())).collect::<Vec<_>>());
    println!("last layer: {:?}", p.layers.last().map(|l| (l.z_top, l.height, l.segments.len())));
    println!(
        "warnings {:?}\nunknown cmds {:?}\nunknown features {:?}",
        r.warnings,
        r.unknown_commands.iter().take(12).collect::<Vec<_>>(),
        r.unknown_features
    );
    let mut per = std::collections::BTreeMap::new();
    for l in &p.layers {
        for s in &l.segments {
            *per.entry(s.feature).or_insert(0usize) += 1;
        }
    }
    println!("features {per:?}");
    let off = median(&path, false, 5);
    let on = median(&path, true, 5);
    let overhead = (on.as_secs_f64() / off.as_secs_f64() - 1.0) * 100.0;
    println!("median of 5: log off {off:?}, log on {on:?} ({overhead:+.1} %)");
}
