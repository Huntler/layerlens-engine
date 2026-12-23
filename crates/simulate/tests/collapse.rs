//! Print failure: what nothing holds falls, and a print that works stays whole.

use std::path::PathBuf;

use layerlens_beads::{Bead, BeadPrint, STRING};
use layerlens_gcode::{Cancel, Options, read_bytes, read_path};
use layerlens_simulate::config::{Method, SimConfig};
use layerlens_simulate::simulate;
use layerlens_toolpath::Toolpaths;

/// The default config without strings, so that every `STRING` bead is fallen plastic.
fn config(collapse: f32) -> SimConfig {
    let mut cfg = SimConfig::default();
    cfg.effects.stringing = 0.0;
    cfg.effects.collapse = collapse;
    cfg
}

fn run(paths: &Toolpaths, cfg: &SimConfig) -> BeadPrint {
    simulate(paths, cfg, &(), &Cancel::new()).expect("runs")
}

fn length(b: &Bead) -> f32 {
    (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]).hypot(b.b[2] - b.a[2])
}

/// The share of the print's line length that fell.
fn fallen(print: &BeadPrint) -> f32 {
    let all: f32 = print.beads.iter().map(length).sum();
    print.beads.iter().filter(|b| b.flags & STRING != 0).map(length).sum::<f32>() / all
}

fn options() -> Options {
    Options { motion_log: true, ..Default::default() }
}

fn demo(name: &str) -> Option<Toolpaths> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demo_assets").join(name);
    path.exists().then(|| read_path(&path, &options(), &(), &Cancel::new()).expect("reads"))
}

/// Two walls 20 mm long with `gap` mm between them, 50 layers high, and one line across on top.
fn across(gap: f32, held: bool) -> Toolpaths {
    printed(gap, held, 220, 255)
}

/// The same at a nozzle temperature and a fan speed (0 to 255).
fn printed(gap: f32, held: bool, nozzle: u32, fan: u32) -> Toolpaths {
    let mut g = format!("; nozzle_diameter = 0.4\nG90\nM83\nM104 S{nozzle}\nM106 S{fan}\n");
    for l in 1..=50 {
        g += &format!(";LAYER_CHANGE\n;Z:{:.1}\n;HEIGHT:0.2\n;TYPE:Perimeter\nG1 Z{:.1} F3000\n", l as f32 * 0.2, l as f32 * 0.2);
        for x in [50.0, 50.0 + gap] {
            g += &format!("G1 X{x} Y10 F6000\nG1 X{x} Y30 E0.7 F3000\n");
        }
    }
    let end = if held { 50.0 + gap } else { 50.0 + gap * 0.8 };
    g += &format!(
        ";LAYER_CHANGE\n;Z:10.2\n;HEIGHT:0.2\n;TYPE:Bridge infill\nG1 Z10.2 F3000\nG1 X50 Y20 F6000\nG1 X{end} Y20 E{:.3} F1800\n",
        gap * 0.035
    );
    read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses")
}

#[test]
fn a_bridge_holds_and_a_loose_line_falls() {
    assert_eq!(fallen(&run(&across(20.0, true), &config(1.0))), 0.0, "a 20 mm bridge fell");
    assert!(fallen(&run(&across(80.0, true), &config(1.0))) > 0.0, "an 80 mm bridge held");
    assert!(fallen(&run(&across(20.0, false), &config(1.0))) > 0.0, "a line that ends in the air held");
    assert_eq!(fallen(&run(&across(20.0, false), &config(0.0))), 0.0, "it fell with the effect off");
}

/// A loose line that starts on a wall stays on it, and hangs lower the hotter it is and the slower it cools.
#[test]
fn heat_and_cooling_decide_how_far_a_loose_line_droops() {
    let droop = |nozzle, fan| {
        let mut cfg = config(1.0);
        cfg.effects.warping = 0.0;
        let print = run(&printed(10.0, false, nozzle, fan), &cfg);
        let strand: Vec<&Bead> = print.beads.iter().filter(|b| b.flags & STRING != 0).collect();
        assert!(strand.iter().any(|b| b.a[2] > 9.5), "it came off the wall");
        10.1 - strand.iter().map(|b| b.a[2].min(b.b[2])).fold(f32::INFINITY, f32::min)
    };
    let (cool, hot, still) = (droop(200, 255), droop(240, 255), droop(200, 0));
    println!("droop: 200 °C with fan {cool} mm, 240 °C with fan {hot} mm, 200 °C without {still} mm");
    assert!(cool > 0.1 && hot > cool && still > cool, "{cool} {hot} {still}");
}

/// The nozzle, the chamber and the room of the config reach the sag of a bridge.
#[test]
fn the_temperatures_of_the_config_decide_how_deep_a_bridge_sags() {
    let paths = across(20.0, true);
    let sag = |path: &str, value: f32| {
        let mut cfg = config(1.0);
        cfg.effects.warping = 0.0;
        assert!(cfg.set(path, value));
        let print = run(&paths, &cfg);
        10.1 - print.layer(50).iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min)
    };
    let usual = sag("printer.ambient_c", 25.0);
    assert!(usual > 0.2 && usual < 1.6, "{usual}");
    assert!(sag("printer.nozzle_c", 245.0) > 1.1 * usual && sag("printer.nozzle_c", 190.0) < 0.9 * usual);
    assert!(sag("printer.chamber_c", 50.0) > 1.02 * usual && sag("printer.ambient_c", 0.0) < 0.98 * usual);
}

/// A 40 mm slab on a 12 mm block without supports: its underside droops from the block, the block stands, and the
/// layers on top find hold on what froze below them.
#[test]
fn a_wide_block_on_a_narrow_one_droops_and_recovers() {
    let Some(paths) = demo("overhang-fail.gcode.3mf") else { return };
    let print = run(&paths, &config(1.0));
    assert!(fallen(&print) > 0.05, "only {} fell", fallen(&print));
    let stands = |l: usize| print.layer(l).iter().all(|b| b.flags & STRING == 0);
    assert!((0..60).all(stands), "the block fell too");
    let first = print.layer(60).iter().filter(|b| b.flags & STRING != 0).map(|b| b.a[2]);
    let (low, high) = first.fold((f32::INFINITY, 0.0f32), |(l, h), z| (l.min(z), h.max(z)));
    assert!(low < 8.0 && high > 11.5, "the first layer of the slab hangs from {high} to {low} mm");
    assert!(stands(99), "the top did not recover");
    assert!(print.beads.iter().all(|b| b.a.iter().chain(&b.b).all(|v| v.is_finite()) && b.a[2] < 21.0));
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().expect("pool");
    assert!(pool.install(|| run(&paths, &config(1.0))).beads == print.beads, "another number of threads, another print");
}

/// How far the lowest plastic reaches below the plate.
fn below_the_plate(print: &BeadPrint) -> f32 {
    print.beads.iter().flat_map(|b| [0.5 * b.height[0] - b.a[2], 0.5 * b.height[1] - b.b[2]]).fold(0.0, f32::max)
}

/// The second layer sticks out past the first on a long side: its wall hangs on the line beside it, above the plate.
#[test]
fn nothing_gets_below_the_plate() {
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\n");
    for (l, out) in [(1, 0.0), (2, 0.42)] {
        let z = f64::from(l) * 0.2;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Outer wall\n;WIDTH:0.42\nG1 Z{z:.1} F3000\n");
        // The ends stand on the first layer, the long middle does not.
        for y in [20.8, 20.4, 20.0 - out] {
            g += &format!("G1 X10 Y20.4 F6000\nG1 X12 Y{y} E0.07 F3000\nG1 X100 Y{y} E3.1\nG1 X102 Y20.4 E0.07\n");
        }
    }
    let paths = read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses");
    for method in [Method::Process, Method::Fast] {
        let print = run(&paths, &SimConfig { method, ..config(1.0) });
        assert!(below_the_plate(&print) < 1e-4, "{method:?}: {}", below_the_plate(&print));
        let Some(slab) = demo("overhang-fail.gcode.3mf").filter(|_| method == Method::Process) else { continue };
        assert!(below_the_plate(&run(&slab, &config(1.0))) < 1e-4, "fallen plastic");
    }
}

/// At most this share of a print that works may fall.
fn stays_whole(name: &str, most: f32) {
    let Some(paths) = demo(name) else { return };
    let fell = fallen(&run(&paths, &config(1.0)));
    assert!(fell <= most, "{name}: {fell} fell");
}

#[test]
fn a_cube_stays_whole() {
    stays_whole("cube-simple.gcode.3mf", 0.0);
}

#[test]
fn a_benchy_stays_whole() {
    stays_whole("benchy-medium.gcode.3mf", 0.001);
}

#[test]
fn a_big_print_stays_whole() {
    stays_whole("multi-color-big.gcode.3mf", 0.001);
}

/// A wall 20 mm long and 10 mm high, then a 10 mm line in the air 20 mm away from it. `next`: the nozzle then goes on with
/// the wall, in the same layer or in the next one.
fn beside(next: Option<bool>) -> Toolpaths {
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\n");
    let layer = |z: f32| format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Perimeter\nG1 Z{z:.1} F3000\n");
    for l in 1..=50 {
        g += &layer(l as f32 * 0.2);
        g += "G1 X50 Y10 F6000\nG1 X50 Y30 E0.7 F3000\n";
    }
    g += &layer(10.2);
    g += "G1 X80 Y20 F6000\nG1 X70 Y20 E0.35 F1800\n";
    if let Some(same) = next {
        if !same {
            g += &layer(10.4);
        }
        g += "G1 E-0.8 F1800\nG1 X50 Y10 F6000\nG1 E0.8 F1800\nG1 X50 Y30 E0.7 F3000\n";
    }
    read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses")
}

/// A line in the air stays on the nozzle, which takes it to the next place where it sticks.
#[test]
fn a_line_in_the_air_goes_where_the_nozzle_goes() {
    for method in [Method::Process, Method::Fast] {
        for same in [true, false] {
            let mut cfg = SimConfig { method, ..config(1.0) };
            cfg.effects.warping = 0.0;
            let print = run(&beside(Some(same)), &cfg);
            let layer = if same { 50 } else { 51 };
            let strand: Vec<&Bead> = print.beads.iter().filter(|b| b.flags & STRING != 0).collect();
            assert!(!strand.is_empty() && strand.iter().all(|b| usize::from(b.layer) == layer), "{method:?} {same}: in another layer");
            assert_eq!(print.layer(layer).iter().filter(|b| b.flags & STRING != 0).count(), strand.len());
            let near = strand.iter().map(|b| (b.b[0] - 50.0).hypot(b.b[1] - 10.0).hypot(b.b[2] - 10.2)).fold(f32::INFINITY, f32::min);
            assert!(near < 0.5, "{method:?} {same}: its end is {near} mm away from the wall");
            for b in strand {
                assert!((b.a[0] - 50.0).hypot(b.a[1] - 10.0) < 12.0 && b.a[2] > 0.5, "{method:?} {same}: left behind at {:?}", b.a);
            }
        }
    }
    // With nothing left to stick to it falls when the print is over.
    let left = run(&beside(None), &config(1.0));
    let low = left.beads.iter().filter(|b| b.flags & STRING != 0).map(|b| b.a[2]).fold(f32::INFINITY, f32::min);
    assert!(low < 0.6, "it hangs at {low} mm");
}
