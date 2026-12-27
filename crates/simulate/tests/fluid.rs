//! What the melt does where lines meet: small prints with the flow of the melt solved, and nothing else switched on.

use layerlens_beads::{Bead, BeadPrint, STRING};
use layerlens_gcode::{Cancel, Options, Toolpaths, read_bytes};
use layerlens_simulate::config::{Effects, SimConfig};
use layerlens_simulate::simulate;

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
    let read: Toolpaths = read_bytes(g.as_bytes(), &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("parses");
    simulate(&read, cfg, &(), &Cancel::new()).expect("runs")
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

#[test]
fn a_wall_gets_as_high_and_wide_as_asked() {
    let got = print(8, 1.0, &|_| vec![vec![[20.0, 20.0], [35.0, 20.0]]], &quiet());
    for l in 0..8 {
        let [w, h, z, y] = mean(got.layer(l), &|b| b.a[0] > 22.0 && b.b[0] < 33.0);
        println!("layer {l}: {w:.3} by {h:.3}, top {z:.3}, y {y:.4}, volume {:.3}", volume(got.layer(l)));
    }
}

#[test]
fn a_solid_field() {
    for flow in [0.85, 1.0, 1.15] {
        let lines = |l: usize| {
            (0..10)
                .map(|i| {
                    let c = 20.0 + i as f32 * APART;
                    if l % 2 == 0 { vec![[20.0, c], [23.7, c]] } else { vec![[c, 20.0], [c, 23.7]] }
                })
                .collect()
        };
        let got = print(6, flow, &lines, &quiet());
        let inside = |b: &Bead| [b.a, b.b].iter().all(|p| p[0] > 20.8 && p[0] < 23.2 && p[1] > 20.8 && p[1] < 23.2);
        for l in 0..6 {
            let [w, h, z, _] = mean(got.layer(l), &inside);
            println!("flow {flow} layer {l}: {w:.3} by {h:.3}, top {z:.3}, volume {:.3} of {:.3}", volume(got.layer(l)), flow * AREA * 37.0);
        }
    }
}

#[test]
fn a_line_beside_another() {
    for apart in [0.30, 0.34, 0.407, 0.5, 0.6] {
        let got = print(1, 1.0, &|_| vec![vec![[20.0, 20.0], [30.0, 20.0]], vec![[20.0, 20.0 + apart], [30.0, 20.0 + apart]]], &quiet());
        let of = |second: bool| mean(&got.beads, &|b| (b.a[1] > 20.0 + 0.5 * apart) == second && b.a[0] > 22.0 && b.b[0] < 28.0);
        println!("{apart}: first {:.3?}, second {:.3?}", of(false), of(true));
    }
}

#[test]
fn a_loop() {
    let square = vec![[20.0, 20.0], [26.0, 20.0], [26.0, 26.0], [20.0, 26.0], [20.0, 20.0]];
    let got = print(3, 1.0, &|_| vec![square.clone()], &quiet());
    for b in got.layer(2) {
        println!(
            "{:.2} {:.2} -> {:.2} {:.2} w {:.3} {:.3} h {:.3} top {:.3}",
            b.a[0],
            b.a[1],
            b.b[0],
            b.b[1],
            b.width[0],
            b.width[1],
            b.height[1],
            top(b)
        );
    }
}
