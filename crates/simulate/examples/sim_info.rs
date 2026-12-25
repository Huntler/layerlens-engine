//! What a simulation does to a print: `sim_info <file> [config.json]`. Beads, time and the spread of their sizes.
use std::time::Instant;

use layerlens_beads::{Bead, STRING, nominal};
use layerlens_gcode::{Cancel, Feature, Options, read_path};
use layerlens_simulate::{config::SimConfig, simulate};

/// Prints what the stages log about their time.
struct Tell;

impl log::Log for Tell {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("layerlens_simulate")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            println!("{}", r.args());
        }
    }
    fn flush(&self) {}
}

/// The 1 %, 50 % and 99 % values.
fn spread(mut v: Vec<f32>) -> String {
    v.sort_by(f32::total_cmp);
    let at = |q: f32| v.get((v.len().max(1) as f32 * q) as usize).copied().unwrap_or(f32::NAN);
    format!("{:.3} / {:.3} / {:.3}", at(0.01), at(0.5), at(0.99))
}

fn main() {
    log::set_logger(&Tell).expect("the only logger");
    log::set_max_level(log::LevelFilter::Debug);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = args.get(1).map_or_else(SimConfig::default, |f| {
        let (cfg, warnings) = SimConfig::from_json(&std::fs::read_to_string(f).expect("read the config")).expect("config");
        warnings.iter().for_each(|w| println!("warning: {w}"));
        cfg
    });
    let paths = read_path(&args[0], &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("read the print");
    let plain = nominal(&paths);
    let start = Instant::now();
    let print = simulate(&paths, &cfg, &(), &Cancel::new()).expect("simulate");
    println!("took {:.2} s", start.elapsed().as_secs_f64());
    println!("beads {} -> {}", plain.beads.len(), print.beads.len());
    let volume = |beads: &[Bead]| {
        let one = |b: &Bead| {
            let (w, h) = ((b.width[0] + b.width[1]) * 0.5, (b.height[0] + b.height[1]) * 0.5);
            f64::from((w - 0.2146 * h) * h * (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]))
        };
        beads.iter().map(one).sum::<f64>()
    };
    println!("volume {:.1} -> {:.1} mm³", volume(&plain.beads), volume(&print.beads));
    let loose: Vec<&Bead> = print.beads.iter().filter(|b| b.flags & STRING != 0).collect();
    let long: f32 = loose.iter().map(|b| (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]).hypot(b.b[2] - b.a[2])).sum();
    println!("strings and fallen plastic: {} beads, {long:.0} mm", loose.len());
    println!("(1 % / median / 99 %)");
    for f in [Feature::OuterWall, Feature::Top, Feature::Bridge] {
        let of = |each: &dyn Fn(&Bead) -> f32| spread(print.beads.iter().filter(|b| b.feature == f as u8).map(each).collect());
        println!("{:<10} width {}  height {}", f.label(), of(&|b| b.width[0]), of(&|b| b.height[0]));
        println!(
            "           z {}  gloss {}",
            of(&|b| b.a[2] - (print.layers[b.layer as usize][0] - print.layers[b.layer as usize][1] * 0.5)),
            of(&|b| f32::from(b.gloss))
        );
    }
    for n in &print.notes {
        println!("{:?} {:.2} at {:.1?}, layers {:?}", n.kind, n.value, n.at, n.layers);
    }
    println!("finite: {}", print.beads.iter().all(|b| b.a.iter().chain(&b.b).chain(&b.width).chain(&b.height).all(|x| x.is_finite())));
}
