//! Finds plastic that hangs straight down: `plumb <file> [config.json]`. Lists every strand of fallen plastic that is much taller than wide.
use layerlens_beads::{Bead, STRING};
use layerlens_gcode::{Cancel, Options, read_path};
use layerlens_simulate::{config::SimConfig, simulate};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = args.get(1).map_or_else(SimConfig::default, |f| SimConfig::from_json(&std::fs::read_to_string(f).expect("config")).expect("config").0);
    let paths = read_path(&args[0], &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("read the print");
    let print = simulate(&paths, &cfg, &(), &Cancel::new()).expect("simulate");
    let apart = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
    let mut chains: Vec<Vec<&Bead>> = Vec::new();
    for b in print.beads.iter().filter(|b| b.flags & STRING != 0) {
        match chains.last_mut().filter(|c| c.last().is_some_and(|l| l.layer == b.layer && apart(l.b, b.a).min(apart(l.a, b.a)) < 0.6)) {
            Some(c) => c.push(b),
            None => chains.push(vec![b]),
        }
    }
    let mut found = Vec::new();
    for c in &chains {
        // The longest stretch in which the way goes down (or up) steeply.
        for (from, first) in c.iter().enumerate() {
            let mut best = None;
            for (to, l) in c.iter().enumerate().skip(from + 1) {
                let (flat, up) = ((l.b[0] - first.a[0]).hypot(l.b[1] - first.a[1]), (l.b[2] - first.a[2]).abs());
                if flat > 0.25 * up + 0.8 {
                    break;
                }
                if up > 2.0 {
                    best = Some((up, flat, to));
                }
            }
            if let Some((up, flat, to)) = best {
                found.push((up, flat, first.layer, first.a, c[to].b));
                break;
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let fallen: f32 = print.beads.iter().filter(|b| b.flags & STRING != 0).map(|b| apart(b.a, b.b)).sum();
    println!("{} strands, {fallen:.0} mm; {} go straight down", chains.len(), found.len());
    for (up, flat, layer, a, b) in found.iter().take(25) {
        println!("  {up:.1} mm down, {flat:.1} aside, layer {layer}, {a:.1?} to {b:.1?}");
    }
}
