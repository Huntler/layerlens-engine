//! What the melt does where lines meet: small prints with the flow of the melt solved, and nothing else switched on.

use std::sync::Mutex;
use std::time::Instant;

use layerlens_beads::{Bead, BeadPrint, STRING};
use layerlens_gcode::{Cancel, Options, Toolpaths, read_bytes};
use layerlens_simulate::config::{Effects, Method, SimConfig};
use layerlens_simulate::{Error, simulate};

const FILAMENT: f32 = 2.405;
/// Cross-section of a line of 0.45 by 0.2 mm, mm², and how far such lines lie apart.
const AREA: f32 = 0.0814;
const APART: f32 = 0.407;

fn quiet() -> SimConfig {
    let effects = Effects {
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
        // With nothing at all switched on a print is what the slicer planned.
        gloss: 1.0,
    };
    SimConfig { effects, ..Default::default() }
}

/// Layers of 0.2 mm, each of paths through points, at 50 mm/s. `flow`: filament against what a line of 0.45 mm takes.
fn print(layers: usize, flow: f32, paths: &dyn Fn(usize) -> Vec<Vec<[f32; 2]>>, cfg: &SimConfig) -> BeadPrint {
    simulate(&read(layers, flow, paths), cfg, &(), &Cancel::new()).expect("runs")
}

fn read(layers: usize, flow: f32, paths: &dyn Fn(usize) -> Vec<Vec<[f32; 2]>>) -> Toolpaths {
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S215\nM140 S60\nM106 S255\n");
    for l in 1..=layers {
        let z = l as f32 * 0.2;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Inner wall\n;WIDTH:0.45\nG1 Z{z:.1} F3000\n");
        for path in paths(l) {
            g += &format!("G1 X{} Y{} F9000\n", path[0][0], path[0][1]);
            for w in path.windows(2) {
                let long = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                g += &format!("G1 X{} Y{} E{} F3000\n", w[1][0], w[1][1], flow * AREA * long / FILAMENT);
            }
        }
        g += "G4 P5000\n";
    }
    read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses")
}

fn volume(beads: &[Bead]) -> f32 {
    let one = |b: &Bead| {
        let area = |k: usize| (b.width[k] - 0.2146 * b.height[k]) * b.height[k];
        0.5 * (area(0) + area(1)) * (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1])
    };
    beads.iter().map(one).sum()
}

fn top(b: &Bead) -> f32 {
    b.b[2] + 0.5 * b.height[1]
}

/// Means over the beads that pass: width, height, top, y.
fn mean(beads: &[Bead], takes: &dyn Fn(&Bead) -> bool) -> [f32; 4] {
    let (mut sum, mut n) = ([0.0; 4], 0.0);
    for b in beads.iter().filter(|b| b.flags & STRING == 0 && takes(b)) {
        let long = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
        [b.width[1], b.height[1], top(b), b.b[1]].iter().zip(&mut sum).for_each(|(v, s)| *s += v * long);
        n += long;
    }
    sum.map(|s| s / n)
}

fn middle(b: &Bead) -> [f32; 2] {
    [0, 1].map(|k| 0.5 * (b.a[k] + b.b[k]))
}

#[test]
fn a_wall_gets_as_high_and_wide_as_asked() {
    let got = print(8, 1.0, &|_| vec![vec![[20.0, 20.0], [35.0, 20.0]]], &quiet());
    for l in 0..8 {
        let [w, h, z, y] = mean(got.layer(l), &|b| (22.0..33.0).contains(&middle(b)[0]));
        println!("layer {l}: {w:.3} by {h:.3}, top {z:.3}, y {y:.4}, volume {:.3}", volume(got.layer(l)));
        assert!((y - 20.0).abs() < 0.01, "layer {l}: {y}");
        // The melt is a tenth larger than the plastic: every layer ends that much below the nozzle, so the next one finds more room.
        assert!((z - 0.2 * l as f32 - 0.181).abs() < 0.006, "layer {l}: {z}");
        assert!(l == 0 || (w - 0.45).abs() < 0.03 && (h - 0.2).abs() < 0.012, "layer {l}: {w} by {h}");
        // The round ends are not counted.
        let share = volume(got.layer(l)) / (AREA * 15.0);
        assert!((share - 0.99).abs() < 0.02, "layer {l}: {share} of the plastic");
    }
}

#[test]
fn a_solid_field_shows_the_flow() {
    let field = |flow: f32| {
        let lines = |l: usize| {
            let line = |c: f32| if l.is_multiple_of(2) { vec![[20.0, c], [23.7, c]] } else { vec![[c, 20.0], [c, 23.7]] };
            (0..10).map(|i| line(20.0 + i as f32 * APART)).collect()
        };
        let got = print(5, flow, &lines, &quiet());
        let inside = |b: &Bead| middle(b).iter().all(|c| (20.8..23.0).contains(c));
        let [w, h, z, _] = mean(got.layer(4), &inside);
        println!("flow {flow}: {w:.3} by {h:.3}, top {z:.3}, volume {:.3} of {:.3}", volume(got.layer(4)), flow * AREA * 37.0);
        let share = volume(got.layer(4)) / (flow * AREA * 37.0);
        assert!((share - 0.95).abs() < 0.04, "flow {flow}: {share} of the plastic");
        [w, z]
    };
    let [little, right, much] = [0.85, 1.0, 1.15].map(field);
    // Too little leaves gaps, too much has nowhere to go: the nozzle ploughs through it and it ends up as high as the nozzle or higher.
    assert!(little[0] < right[0] - 0.03 && right[0] < much[0] - 0.03, "{little:?} {right:?} {much:?}");
    assert!((right[1] - 0.98).abs() < 0.01 && much[1] >= right[1] - 0.004 && much[1] < 1.1, "{little:?} {right:?} {much:?}");
}

#[test]
fn a_line_beside_another_is_pushed_aside() {
    let second = |apart: f32| {
        let got = print(1, 1.0, &|_| vec![vec![[20.0, 20.0], [30.0, 20.0]], vec![[20.0, 20.0 + apart], [30.0, 20.0 + apart]]], &quiet());
        let half = got.beads.len() / 2;
        let [w, _, z, y] = mean(&got.beads[half..], &|b| (23.0..28.0).contains(&middle(b)[0]) && middle(b)[1] > 20.0 + 0.5 * apart);
        println!("{apart} mm: {w:.3} wide, top {z:.3}, {:.3} aside", y - 20.0 - apart);
        [z, y - 20.0 - apart]
    };
    let [tight, near, free] = [0.32, 0.407, 0.6].map(second);
    assert!(free[1].abs() < 0.01, "{free:?}");
    assert!(tight[1] > near[1] + 0.02 && near[1] > 0.01 && tight[1] < 0.2, "{tight:?} {near:?}");
}

#[test]
fn a_loop_starts_thin_and_ends_thick() {
    let square = vec![[20.0, 20.0], [26.0, 20.0], [26.0, 26.0], [20.0, 26.0], [20.0, 20.0]];
    let got = print(3, 1.0, &|_| vec![square.clone()], &quiet());
    // The melt has to fill the room below the nozzle first, and all of it stays at the end.
    let loops = got.layer(2);
    let (first, last) = (loops.first().expect("a line"), loops.last().expect("a line"));
    let [side, ..] = mean(loops, &|b| (22.0..24.0).contains(&middle(b)[0]));
    println!("{} at the start, {side} on a side, {} at the end", first.width[0], last.width[0]);
    assert!(first.width[0] < side - 0.05 && last.width[0] > side + 0.03);
}

/// Walls in x, and lines from one to the other in the last layer.
#[test]
fn a_bridge_hangs_between_its_ends() {
    let mut cfg = quiet();
    (cfg.effects.collapse, cfg.effects.sagging) = (1.0, 1.0);
    let walls = |x: f32| (0..3).map(move |i| vec![[x + i as f32 * APART, 20.0], [x + i as f32 * APART, 22.0]]);
    let paths = |l: usize| if l < 5 { walls(20.0).chain(walls(28.0)).collect() } else { vec![vec![[20.0, 21.0], [28.8, 21.0]]] };
    let got = print(5, 1.0, &paths, &cfg);
    let low = |from: f32, to: f32| {
        let z = got.layer(4).iter().filter(|b| (from..to).contains(&middle(b)[0])).map(|b| b.b[2]);
        z.fold(f32::INFINITY, f32::min)
    };
    let (held, hangs) = (low(20.0, 20.7), low(22.0, 27.0));
    println!("{held} on the wall, {hangs} between");
    assert!((held - 0.88).abs() < 0.06 && hangs < held && hangs > 0.3, "{held} {hangs}");
    assert!((volume(got.layer(4)) / (AREA * 8.8) - 1.0).abs() < 0.12, "{}", volume(got.layer(4)));
}

/// A thin wall of 20 mm, a loop and a line in it, printed so fast that it stays warm: lumps grow where the loops begin and end. A real one
/// has them too, and the model of lines shows hardly any.
#[test]
fn a_thin_wall_gets_lumps_at_its_end() {
    let long = 20.0;
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\nM204 S5000\nG1 X20 Y20 F6000\n");
    let e = |long: f32| (0.42 - 0.2146 * 0.2) * 0.2 * long / FILAMENT;
    for l in 1..=22 {
        let z = l as f32 * 0.2;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Outer wall\n;WIDTH:0.42\nG1 Z{z:.1} F3000\nG1 X20 Y20 F30000\n");
        for (x, y, far) in [(20.0 + long, 20.0, long), (20.0 + long, 20.78, 0.78), (20.0, 20.78, long), (20.0, 20.06, 0.72)] {
            g += &format!("G1 X{x} Y{y} E{} F12000\n", e(far));
        }
        g += &format!(";TYPE:Inner wall\n;WIDTH:0.42\nG1 X20.4 Y20.39 F30000\nG1 X{} Y20.39 E{} F12000\n", 19.6 + long, e(long - 0.8));
    }
    let read = read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses");
    let uneven = |method: Method| {
        let mut cfg = quiet();
        (cfg.method, cfg.effects.soft_walls, cfg.effects.flow) = (method, 1.0, 1.0);
        cfg.printer.pressure_advance_error_s = 0.005;
        let got = simulate(&read, &cfg, &(), &Cancel::new()).expect("runs");
        let near = |l: usize| got.layer(l).iter().flat_map(|b| [(b.a, b.width[0]), (b.b, b.width[1])]).filter(|(p, _)| p[0] < 21.0);
        let side: Vec<f32> = (8..22).map(|l| near(l).map(|(p, w)| p[1] + 0.5 * w).fold(f32::NEG_INFINITY, f32::max)).collect();
        let end: Vec<f32> = (8..22).map(|l| near(l).map(|(p, _)| p[0]).fold(f32::INFINITY, f32::min)).collect();
        [side, end].iter().map(|v| v.windows(3).map(|w| (w[1] - 0.5 * (w[0] + w[2])).abs()).sum::<f32>() / 12.0).sum::<f32>()
    };
    let [fluid, lines] = [Method::Fluid, Method::Process].map(uneven);
    println!("fluid {fluid}, lines {lines}");
    assert!(fluid > 0.006 && fluid > 1.3 * lines, "{fluid} {lines}");
}

/// Pressure and pressure advance move plastic along the path, and end up with what the feeder brought.
#[test]
fn as_much_is_laid_as_was_fed() {
    let mut cfg = quiet();
    (cfg.effects.flow, cfg.effects.seams) = (1.0, 1.0);
    let square = |a: f32, b: f32| vec![[a, a], [b, a], [b, b], [a, b], [a, a]];
    let got = print(12, 1.0, &|_| vec![square(20.4, 24.6), square(20.0, 25.0)], &cfg);
    let share = |layers: std::ops::Range<usize>| {
        let n = layers.len() as f32;
        layers.map(|l| volume(got.layer(l))).sum::<f32>() / (n * AREA * 36.8)
    };
    println!("{:.3} of it in the first layers, {:.3} in the last", share(1..5), share(8..12));
    assert!((share(1..5) - 1.0).abs() < 0.04 && (share(8..12) - 1.0).abs() < 0.04);
}

/// A block in walls, its lines laid as one path to and fro, crosswise from layer to layer, with a tenth too much filament: what the nozzle
/// ploughs up must be taken from the lines that lose it, also when plastic can fall and the beads get other numbers.
#[test]
fn a_crowded_block_neither_grows_nor_makes_plastic() {
    let mut cfg = quiet();
    (cfg.effects.collapse, cfg.effects.curling) = (1.0, 1.0);
    const FAR: f32 = 26.0;
    let paths = |l: usize| {
        let lines = ((FAR - 20.0) / APART) as usize - 1;
        let fill: Vec<[f32; 2]> = (0..lines)
            .flat_map(|i| {
                let c = 20.0 + (i as f32 + 1.0) * APART;
                let ends = if i % 2 == 0 { [20.0 + APART, FAR - APART] } else { [FAR - APART, 20.0 + APART] };
                ends.map(|e| if l.is_multiple_of(2) { [e, c] } else { [c, e] })
            })
            .collect();
        vec![vec![[20.0, 20.0], [FAR, 20.0], [FAR, FAR], [20.0, FAR], [20.0, 20.0]], fill]
    };
    let got = print(4, 1.1, &paths, &cfg);
    let long = |p: &Vec<[f32; 2]>| p.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum::<f32>();
    let fed: f32 = paths(1).iter().map(long).sum();
    for l in 0..4 {
        let share = volume(got.layer(l)) / (1.1 * AREA * fed);
        let most = |of: &dyn Fn(&Bead) -> f32| got.layer(l).iter().map(of).fold(0.0, f32::max);
        let (wide, high, up) = (most(&|b| b.width[1]), most(&|b| b.height[1]), most(&top));
        println!("layer {l}: {share:.3} of the filament, up to {wide:.2} wide and {high:.2} high, top {up:.2}");
        assert!((share - 1.0).abs() < 0.015, "layer {l}: {share}");
        assert!(wide < 1.35 && high < 0.6 && up < 0.2 * (l + 1) as f32 + 0.4, "layer {l}: {wide} {high} {up}");
        assert!(got.layer(l).iter().all(|b| b.width[1] > 0.0 && b.height[1] > 0.0));
    }
}

/// Slow lines and fast ones across them, with travels between: pressure advance pulls back on a travel what it had pushed, and that must not
/// count as melt that has run out.
#[test]
fn fast_lines_that_cross_get_what_is_fed() {
    const FAR: f32 = 24.0;
    // 0.5 by 0.25 mm.
    const WIDE: f32 = 0.1227;
    let mut g = String::from(
        "; printer_model = Bambu Lab A1\n; nozzle_volume = 92\n; nozzle_diameter = 0.4\nG90\nM83\nM204 S12000\nM205 X20 Y20\nM104 S220\nM140 S60\nM106 S255\n",
    );
    for l in 1..=4 {
        let z = l as f32 * 0.25;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.25\n;TYPE:Sparse infill\n;WIDTH:0.5\nG1 Z{z:.2} F3000\n");
        for i in 0..6 {
            let c = 22.0 + (i % 3) as f32 * 4.5;
            let ends = if i % 2 == 0 { [20.0, 20.0 + FAR] } else { [20.0 + FAR, 20.0] };
            let [a, b] = ends.map(|e| if i < 3 { [e, c] } else { [c, e] });
            g += &format!("G1 X{} Y{} F42000\nG1 X{} Y{} E{} F{}\n", a[0], a[1], b[0], b[1], WIDE * FAR / FILAMENT, if i < 3 { 3600 } else { 26880 });
        }
    }
    let read: Toolpaths = read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses");
    let mut cfg = quiet();
    (cfg.effects.flow, cfg.effects.seams) = (1.0, 1.0);
    let got = simulate(&read, &cfg, &(), &Cancel::new()).expect("runs");
    for l in 0..4 {
        let share = volume(got.layer(l)) / (WIDE * FAR * 6.0);
        println!("layer {l}: {share:.3} of the filament");
        assert!((share - 1.0).abs() < 0.015, "layer {l}: {share}");
    }
}

/// After a sharp turn the nozzle comes back past what it has just laid, whose melt is still in the film below it.
#[test]
fn a_line_is_whole_up_to_a_sharp_turn() {
    // To and back at 25°, 30° from the axes, so that no side of the grid helps.
    let turn = [28.0, 24.6];
    let back = |deg: f32| [turn[0] - 8.0 * deg.to_radians().cos(), turn[1] - 8.0 * deg.to_radians().sin()];
    // In short pieces, as slicers write curves.
    let pieces = |a: [f32; 2], b: [f32; 2]| (0..40).map(move |i| [0, 1].map(|k| a[k] + (b[k] - a[k]) * i as f32 / 40.0));
    let path: Vec<[f32; 2]> = pieces(back(30.0), turn).chain(pieces(turn, back(55.0))).chain([back(55.0)]).collect();
    let got = print(2, 1.0, &|_| vec![path.clone()], &quiet());
    for l in 0..2 {
        let area = |b: &Bead| 0.5 * (0..2).map(|k| (b.width[k] - 0.2146 * b.height[k]) * b.height[k]).sum::<f32>();
        // Away from the two ends.
        let far = |b: &Bead| [back(30.0), back(55.0)].iter().all(|e| (middle(b)[0] - e[0]).hypot(middle(b)[1] - e[1]) > 1.0);
        let least = got.layer(l).iter().filter(|b| far(b)).map(area).fold(f32::INFINITY, f32::min);
        println!("layer {l}: at least {:.2} of the planned cross-section, {:.3} of the filament", least / AREA, volume(got.layer(l)) / (16.0 * AREA));
        assert!(least > 0.4 * AREA, "layer {l}: {least}");
    }
}

/// A path to and fro at 45°, in lines of `long` mm.
fn slanted(long: f32, lines: usize) -> Vec<[f32; 2]> {
    let half = long / 8f32.sqrt();
    let end = |i: usize, k: usize| {
        let (aside, along) = (i as f32 * APART / 2f32.sqrt(), if (i + k).is_multiple_of(2) { half } else { -half });
        [70.0 + along - aside, 70.0 + along + aside]
    };
    (0..lines).flat_map(|i| [end(i, 0), end(i, 1)]).collect()
}

/// A single path can take a minute: who does not want it any more must not wait for its end, and sees it go on.
#[test]
fn a_long_path_can_be_cancelled_and_tells_how_far_it_is() {
    let paths = read(1, 1.0, &|_| vec![slanted(60.0, 150)]);
    let (cancel, start) = (Cancel::new(), Instant::now());
    let told = Mutex::new(Vec::new());
    let look = |stage: &str, share: f32| {
        if !stage.starts_with("PRINTING") {
            return;
        }
        let mut told = told.lock().expect("no panic");
        told.push(share);
        if told.iter().filter(|s| **s > 0.0).count() == 3 {
            cancel.cancel();
        }
    };
    assert!(matches!(simulate(&paths, &quiet(), &look, &cancel), Err(Error::Cancelled)));
    let told = told.lock().expect("no panic");
    assert!(told.windows(2).all(|w| w[0] <= w[1]) && told.last().is_some_and(|s| *s < 0.9), "{told:?} after {:?}", start.elapsed());
}

/// Pieces of the paths are laid at the same time: how many at once must not show.
#[test]
fn any_number_of_threads_lays_the_same() {
    // Crowded, so that the pieces depend on each other and are laid more than once.
    let field = |l: usize| {
        let line = |c: f32| if l.is_multiple_of(2) { vec![[20.0, c], [32.0, c]] } else { vec![[c, 20.0], [c, 32.0]] };
        let mut paths: Vec<_> = (0..12).map(|i| line(20.0 + i as f32 * APART)).collect();
        // Long lines are cut in another way.
        paths.push(slanted(35.0, 8));
        paths
    };
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().expect("pool");
        pool.install(|| print(3, 1.15, &field, &SimConfig::default()))
    };
    let one = run(1);
    assert!([2, 7].into_iter().all(|n| run(n).beads == one.beads), "another number of threads, another print");
}
