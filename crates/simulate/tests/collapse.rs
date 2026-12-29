//! Print failure: what nothing holds falls, and a print that works stays whole.

use std::path::PathBuf;

use layerlens_beads::{Bead, BeadPrint, NoteKind, STRING};
use layerlens_gcode::{Cancel, Options, read_bytes, read_path};
use layerlens_simulate::config::{Method, SimConfig};
use layerlens_simulate::simulate;
use layerlens_toolpath::Toolpaths;

/// The default config without strings, so that every `STRING` bead is fallen plastic.
fn config(collapse: f32) -> SimConfig {
    // The older of the two, which is much faster: `fluid.rs` has the tests of the other.
    let mut cfg = SimConfig { method: Method::Process, ..Default::default() };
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

/// The same at a nozzle temperature and a fan speed (0 to 255). The width is given, so that the plastic in a line does not hang on how
/// the parser reads it from E.
fn printed(gap: f32, held: bool, nozzle: u32, fan: u32) -> Toolpaths {
    let mut g = format!("; nozzle_diameter = 0.4\nG90\nM83\nM104 S{nozzle}\nM106 S{fan}\n");
    for l in 1..=50 {
        g += &format!(";LAYER_CHANGE\n;Z:{:.1}\n;HEIGHT:0.2\n;TYPE:Perimeter\n;WIDTH:0.421\nG1 Z{:.1} F3000\n", l as f32 * 0.2, l as f32 * 0.2);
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
    // The nozzle draws a bridge taut, so that even a long one of PLA holds, with and without the fan. No piece of it hangs lower than its neighbours.
    let low = |gap: f32, fan| 10.1 - run(&printed(gap, true, 220, fan), &config(1.0)).layer(50).iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min);
    let (short, long, still) = (low(20.0, 255), low(80.0, 255), low(80.0, 0));
    println!("20 mm sag {short} mm, 80 mm {long} mm, without a fan {still} mm");
    assert!(short > 0.1 && short <= long && long < 0.6 && still < 1.0, "{short} {long} {still}");
    assert!(fallen(&run(&across(20.0, false), &config(1.0))) > 0.0, "a line that ends in the air held");
    assert_eq!(fallen(&run(&across(20.0, false), &config(0.0))), 0.0, "it fell with the effect off");
}

/// A loose line that starts on a wall stays on it, and hangs lower the hotter it is. How a single one swings and folds is
/// a matter of chance, so the mean of a dozen lengths counts. The fan is no matter of more or less: it sets the line sooner, but its
/// air also pushes harder than the weight pulls.
#[test]
fn heat_decides_how_far_a_loose_line_droops() {
    let droop = |nozzle: u32, fan: u32| {
        let mut cfg = config(1.0);
        cfg.effects.warping = 0.0;
        let lengths = [3.0, 3.5, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0, 7.5, 8.0, 8.5];
        let sum: f32 = lengths
            .iter()
            .map(|long| {
                let print = run(&printed(long / 0.8, false, nozzle, fan), &cfg);
                let strand = print.layer(50);
                assert!(strand.iter().any(|b| b.a[2] > 9.5), "it came off the wall");
                10.1 - strand.iter().map(|b| b.a[2].min(b.b[2])).fold(f32::INFINITY, f32::min)
            })
            .sum();
        sum / lengths.len() as f32
    };
    let (cool, hot, still) = (droop(175, 255), droop(240, 255), droop(175, 0));
    println!("droop: 175 °C with fan {cool} mm, 240 °C with fan {hot} mm, 175 °C without {still} mm");
    assert!(cool > 0.5 && hot > cool && still > 0.5, "{cool} {hot} {still}");
}

/// The nozzle of the config decides the sag of a bridge, the chamber and the room hardly do. A single strand swings by chance, so the median of
/// a few lengths and seeds counts.
#[test]
fn the_temperatures_of_the_config_decide_how_deep_a_bridge_sags() {
    const SEEDS: u64 = 8;
    let spans = [20.0, 30.0, 40.0, 50.0, 60.0, 70.0].map(|gap| printed(gap, true, 220, 0));
    let sag = |path: &str, value: f32| {
        let mut cfg = config(1.0);
        cfg.effects.warping = 0.0;
        assert!(cfg.set(path, value));
        let low = |paths: &Toolpaths, cfg: &SimConfig| 10.1 - run(paths, cfg).layer(50).iter().map(|b| b.b[2]).fold(f32::INFINITY, f32::min);
        let mut lows: Vec<f32> = (1..=SEEDS).flat_map(|seed| spans.each_ref().map(|p| low(p, &SimConfig { seed, ..cfg.clone() }))).collect();
        lows.sort_by(f32::total_cmp);
        println!("{path} {value}: {lows:.2?}");
        // Single ones come off the wall.
        lows[lows.len() / 2]
    };
    let usual = sag("printer.ambient_c", 25.0);
    let (hot, cool) = (sag("printer.nozzle_c", 245.0), sag("printer.nozzle_c", 190.0));
    let (chamber, winter) = (sag("printer.chamber_c", 50.0), sag("printer.ambient_c", 0.0));
    println!("usual {usual}, 245 °C {hot}, 190 °C {cool}, chamber {chamber}, winter {winter}");
    assert!(usual > 0.1 && usual < 1.0 && hot > 1.5 * usual && cool < 0.85 * usual);
    // It sags in the moment when it is hot, whatever the room is like.
    assert!((chamber - winter).abs() < 0.1 * usual.max(0.5));
}

/// A 40 mm slab on a 12 mm block without supports: its underside droops from the block, the block stands, and the
/// layers on top find hold on what froze below them.
#[test]
fn a_wide_block_on_a_narrow_one_droops_and_recovers() {
    let Some(paths) = demo("overhang-fail.gcode.3mf") else { return };
    let print = run(&paths, &config(1.0));
    // At 10 mm/s with the fan a line is cold and stiff a few millimetres behind the nozzle. The first tail swings down to the
    // plate and may prop up the rest, so how much falls is luck.
    let fell: f32 = (2..=4).map(|seed| fallen(&run(&paths, &SimConfig { seed, ..config(1.0) }))).sum::<f32>() + fallen(&print);
    assert!(fell > 4.0 * 0.001, "only {} fell", 0.25 * fell);
    let stands = |l: usize| print.layer(l).iter().all(|b| b.flags & STRING == 0);
    assert!((0..60).all(stands), "the block fell too");
    let first = print.layer(60).iter().filter(|b| b.flags & STRING != 0).map(|b| b.a[2]);
    let (low, high) = first.fold((f32::INFINITY, 0.0f32), |(l, h), z| (l.min(z), h.max(z)));
    assert!(low < 8.0 && high > 11.5, "the first layer of the slab hangs from {high} to {low} mm");
    // The nozzle may still wipe off a drop there, but no line falls.
    let loose: Vec<&Bead> = print.layer(99).iter().filter(|b| b.flags & STRING != 0).collect();
    println!("loose in the top layer: {loose:?}");
    assert!(loose.len() <= 2 && loose.iter().all(|b| length(b) < 0.01 && b.width[0] < 3.0), "the top did not recover");
    assert!(print.beads.iter().all(|b| b.a.iter().chain(&b.b).all(|v| v.is_finite()) && b.a[2] < 21.0));
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().expect("pool");
    assert!(pool.install(|| run(&paths, &config(1.0))).beads == print.beads, "another number of threads, another print");
}

/// What the nozzle takes along and wipes off is the same plastic. When it could be taken twice it doubled every time, until a drop
/// was wider than the print.
#[test]
fn the_nozzle_makes_no_plastic() {
    let Some(paths) = demo("overhang-fail.gcode.3mf") else { return };
    for seed in [2, 7, 9, 10] {
        let print = run(&paths, &SimConfig { seed, ..config(1.0) });
        let widest = print.beads.iter().flat_map(|b| b.width).fold(0.0, f32::max);
        assert!(widest < 4.0, "a drop of {widest} mm with seed {seed}");
    }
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
    for method in [Method::Fluid, Method::Process, Method::Fast] {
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
    // Ends of inner walls and infill that have nothing below them hang into the hull, where nobody sees them.
    stays_whole("benchy-medium.gcode.3mf", 0.003);
}

#[test]
fn a_big_print_stays_whole() {
    // As in the Benchy: ends of infill and inner walls that hang a few tenths of a millimetre deep, inside.
    stays_whole("multi-color-big.gcode.3mf", 0.003);
}

/// A wall 20 mm long and 10 mm high, then a 10 mm line in the air 20 mm away from it. `next`: the nozzle then goes on with
/// the wall, in the same layer or in the next one. `back`: filament it retracts for the way, mm.
fn beside(next: Option<bool>, back: f32) -> Toolpaths {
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
        g += &format!("G1 E-{back} F1800\nG1 X50 Y10 F6000\nG1 E{back} F1800\nG1 X50 Y30 E0.7 F3000\n");
    }
    read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses")
}

/// A line in the air stays on the nozzle, which takes it to the next place where it sticks.
#[test]
fn a_line_in_the_air_goes_where_the_nozzle_goes() {
    for method in [Method::Fluid, Method::Process, Method::Fast] {
        for same in [true, false] {
            let mut cfg = SimConfig { method, ..config(1.0) };
            cfg.effects.warping = 0.0;
            let print = run(&beside(Some(same), 0.1), &cfg);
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
    // A long retraction draws the melt off it, and it falls where it is.
    let cut = run(&beside(Some(true), 0.8), &config(1.0));
    let fell: Vec<&Bead> = cut.beads.iter().filter(|b| b.flags & STRING != 0).collect();
    assert!(fell.iter().any(|b| b.a[0] > 65.0 && b.a[2] < 0.5), "it did not fall");
    // With nothing left to stick to it leaves with the nozzle when the print is over.
    let left = run(&beside(None, 0.0), &config(1.0));
    assert!(left.beads.iter().all(|b| b.flags & STRING == 0), "it stayed behind");
}

/// Supports 5 mm high below a plate of four layers that starts `gap` mm above them.
fn propped(gap: f32) -> Toolpaths {
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\n");
    for l in 1..=29 {
        let part = l > 25;
        let z = l as f32 * 0.2 + if part { gap } else { 0.0 };
        let kind = if part { "Solid infill" } else { "Support material" };
        g += &format!(";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.2\n;TYPE:{kind}\nG1 Z{z:.2} F3000\n");
        for k in 0..20 {
            let v = 50.2 + 0.42 * k as f32;
            let [a, b] = if l % 2 == 0 { [[50.0, v], [58.4, v]] } else { [[v, 50.0], [v, 58.4]] };
            g += &format!("G1 X{:.2} Y{:.2} F6000\nG1 X{:.2} Y{:.2} E0.29 F3000\n", a[0], a[1], b[0], b[1]);
        }
    }
    read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses")
}

#[test]
fn a_gap_makes_supports_come_off() {
    let holds = |gap: f32| {
        let print = run(&propped(gap), &config(1.0));
        let notes: Vec<_> = print.notes.iter().filter(|n| n.kind == NoteKind::Support).collect();
        assert_eq!(notes.len(), 1, "{:?}", print.notes);
        notes[0].value
    };
    let (none, usual) = (holds(0.0), holds(0.2));
    println!("supports hold by {none} without a gap, {usual} with 0.2 mm");
    assert!(none > 0.4 && usual < 0.5 * none, "{none} {usual}");
    assert!(run(&across(20.0, true), &config(1.0)).notes.iter().all(|n| n.kind != NoteKind::Support), "there is no support");
}

/// Walls of a few layers, from x 50 to 80 with a gap of `gap` mm in the middle, and one line on top, `aside` mm beside them.
fn on_edge(gap: f32, aside: f32) -> Toolpaths {
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\n");
    for l in 1..=10 {
        let z = l as f32 * 0.2;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Perimeter\n;WIDTH:0.42\nG1 Z{z:.1} F3000\n");
        for [a, b] in [[50.0, 65.0 - 0.5 * gap], [65.0 + 0.5 * gap, 80.0]] {
            g += &format!("G1 X{a} Y20 F6000\nG1 X{b} Y20 E{:.4} F3000\n", (b - a) * 0.0324);
        }
    }
    g += ";LAYER_CHANGE\n;Z:2.2\n;HEIGHT:0.2\n;TYPE:Perimeter\n;WIDTH:0.42\nG1 Z2.2 F3000\n";
    g += &format!("G1 X50 Y{y} F6000\nG1 X80 Y{y} E0.972 F1800\n", y = 20.0 + aside);
    read_bytes(g.as_bytes(), &options(), &(), &Cancel::new()).expect("parses")
}

/// The share of the top line that is a round free strand instead of a flat line.
fn hung(paths: &Toolpaths, holds_from: f32) -> f32 {
    let mut cfg = config(1.0);
    assert!(cfg.set("air.holds_from", holds_from));
    let print = run(paths, &cfg);
    let top = print.layer(10);
    top.iter().filter(|b| b.height[0] > 0.9 * b.width[0]).map(length).sum::<f32>() / top.iter().map(length).sum::<f32>()
}

#[test]
fn the_config_says_how_much_of_a_line_must_be_held() {
    // A sixth of the line lies on the one below. A free strand sticks to that edge for most of its way, and is flat there.
    let steep = on_edge(0.0, 0.35);
    let (holds, loose) = (hung(&steep, 0.2), hung(&steep, 0.7));
    println!("free: {holds} and {loose}");
    assert!(holds < 0.001 && loose > 0.02, "{holds} {loose}");
}

#[test]
fn a_short_gap_stays_part_of_the_line() {
    // The round ends of the walls reach 0.2 mm into it on both sides.
    let (short, long) = (hung(&on_edge(1.2, 0.0), 0.3), hung(&on_edge(6.0, 0.0), 0.3));
    println!("free: {short} over 1.2 mm, {long} over 6 mm");
    assert!(short < 0.01 && long > 0.1 && long < 0.25, "{short} {long}");
}
