//! Writes the calibration print: `calibration [out.gcode] [nozzle °C] [bed °C]`. What to measure on it is in `CALIBRATION.md`.
//!
//! PLA, a 0.4 mm nozzle, layers of 0.2 mm, plain Marlin commands, absolute coordinates and relative extrusion, on a plate of at
//! least 180 × 180 mm. The start and the end are for a printer without a macro of its own: replace them by those of your slicer.
use std::fmt::Write;

const LAYER: f32 = 0.2;
const WIDTH: f32 = 0.45;
/// Cross-section of a line over that of the filament.
const FEEDS: f32 = (WIDTH - 0.2146 * LAYER) * LAYER / (std::f32::consts::PI * 0.875 * 0.875);
const TRAVEL: f32 = 150.0;
const WALL: f32 = 60.0;

/// A box in one layer: its corners, the speed of its walls, whether it is filled, and whether its lines run along x only.
struct Slab {
    low: [f32; 2],
    high: [f32; 2],
    speed: f32,
    full: bool,
    along: bool,
}

fn slab(low: [f32; 2], size: [f32; 2]) -> Slab {
    Slab { low, high: [low[0] + size[0], low[1] + size[1]], speed: WALL, full: true, along: false }
}

struct Out {
    text: String,
    at: [f32; 2],
}

impl Out {
    fn travel(&mut self, to: [f32; 2]) {
        let long = (to[0] - self.at[0]).hypot(to[1] - self.at[1]);
        if long < 0.01 {
            return;
        }
        let pulls = long > 1.5;
        if pulls {
            self.text += "G1 E-0.8 F2400\n";
        }
        let _ = writeln!(self.text, "G0 X{:.3} Y{:.3} F{:.0}", to[0], to[1], TRAVEL * 60.0);
        if pulls {
            self.text += "G1 E0.8 F2400\n";
        }
        self.at = to;
    }

    fn line(&mut self, to: [f32; 2], speed: f32) {
        let long = (to[0] - self.at[0]).hypot(to[1] - self.at[1]);
        let _ = writeln!(self.text, "G1 X{:.3} Y{:.3} E{:.5} F{:.0}", to[0], to[1], long * FEEDS, speed * 60.0);
        self.at = to;
    }

    fn slab(&mut self, s: &Slab, layer: usize) {
        let speed = if layer == 0 { s.speed.min(25.0) } else { s.speed };
        if !s.along {
            self.text += ";TYPE:External perimeter\n";
            let i = 0.5 * WIDTH;
            let [a, b] = [[s.low[0] + i, s.low[1] + i], [s.high[0] - i, s.high[1] - i]];
            self.travel(a);
            for p in [[b[0], a[1]], b, [a[0], b[1]], a] {
                self.line(p, speed);
            }
        }
        if !s.full {
            return;
        }
        self.text += if s.along { ";TYPE:Bridge infill\n" } else { ";TYPE:Solid infill\n" };
        let i = if s.along { 0.0 } else { 1.4 * WIDTH };
        // Lines along x and along y in turn.
        let k = usize::from(!s.along && layer % 2 == 1);
        let (from, to) = (s.low[1 - k] + i + 0.5 * WIDTH * f32::from(u8::from(s.along)), s.high[1 - k] - i);
        let n = ((to - from) / WIDTH).floor().max(0.0) as usize;
        for j in 0..=n {
            let y = from + j as f32 * WIDTH;
            let ends = if j % 2 == 0 { [s.low[k] + i, s.high[k] - i] } else { [s.high[k] - i, s.low[k] + i] };
            let [p, q] = ends.map(|x| if k == 0 { [x, y] } else { [y, x] });
            if (ends[1] - ends[0]).abs() > 0.1 {
                self.travel(p);
                self.line(q, if s.along { 30.0 } else { speed });
            }
        }
    }
}

/// Everything in the layer from `z` up.
fn parts(z: f32) -> Vec<Slab> {
    let mut out = Vec::new();
    // 1. Bridges of 10 to 50 mm, at a height of 6 mm, one behind the other.
    for (k, gap) in [10.0, 20.0, 30.0, 40.0, 50.0].into_iter().enumerate() {
        let y = 10.0 + 10.0 * k as f32;
        if z < 6.79 {
            out.push(slab([10.0, y], [5.0, 6.0]));
            out.push(slab([15.0 + gap, y], [5.0, 6.0]));
        }
        if (5.99..6.79).contains(&z) {
            // Its first layer lies on both ends.
            out.push(Slab { along: true, ..slab([14.0, y], [gap + 2.0, 6.0]) });
        }
    }
    // 2. Overhangs of 30 to 70° from upright, 10 mm high.
    for (k, turn) in [30.0f32, 45.0, 55.0, 62.0, 70.0].into_iter().enumerate() {
        if z < 9.99 {
            out.push(slab([85.0, 10.0 + 12.0 * k as f32], [8.0 + z * turn.to_radians().tan(), 8.0]));
        }
    }
    // 3. Two towers with 30 mm of air between them, for strings and for the wobble of thin parts.
    for x in [10.0, 45.0] {
        if z < 49.99 {
            out.push(slab([x, 75.0], [5.0, 5.0]));
        }
    }
    // 4. A box with thin walls that are printed at four speeds, from the bottom up, for the ripples behind corners.
    if z < 19.99 {
        let speed = [40.0, 80.0, 140.0, 200.0][((z / 5.0) as usize).min(3)];
        out.push(Slab { speed, full: false, ..slab([10.0, 95.0], [40.0, 40.0]) });
        out.push(Slab { speed, full: false, ..slab([10.0 + WIDTH, 95.0 + WIDTH], [40.0 - 2.0 * WIDTH, 40.0 - 2.0 * WIDTH]) });
    }
    // 5. A long flat bar for warping and shrinking.
    if z < 4.99 {
        out.push(slab([10.0, 150.0], [120.0, 10.0]));
    }
    // 6. A post with lines that end in the air.
    if z < 14.99 {
        out.push(slab([70.0, 95.0], [8.0, 20.0]));
    }
    out
}

/// Lines of 2 to 10 mm that begin on the post and end in the air, at a height of 10 mm.
fn loose(out: &mut Out) {
    out.text += ";TYPE:Bridge infill\n";
    for (k, long) in [2.0, 4.0, 6.0, 8.0, 10.0].into_iter().enumerate() {
        let y = 97.0 + 4.0 * k as f32;
        out.travel([74.0, y]);
        out.line([78.0 + long, y], 30.0);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, usual: f32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(usual);
    let (hot, bed) = (number(1, 215.0), number(2, 60.0));
    assert!((180.0..=250.0).contains(&hot) && (0.0..=70.0).contains(&bed), "these temperatures are not for PLA");
    let mut out = Out { text: String::new(), at: [0.0; 2] };
    let _ = write!(
        out.text,
        "; LayerLens calibration print\n; filament_type = PLA\n; nozzle_diameter = 0.4\n; layer_height = {LAYER}\n\
         M140 S{bed}\nM104 S{hot}\nM190 S{bed}\nM109 S{hot}\nG28\nG90\nM83\nG92 E0\nG1 Z5 F600\nM107\n"
    );
    let layers = (50.0 / LAYER).round() as usize;
    for l in 0..layers {
        let z = l as f32 * LAYER;
        let _ = writeln!(out.text, ";LAYER_CHANGE\n;Z:{:.2}\n;HEIGHT:{LAYER}\n;WIDTH:{WIDTH}\nG1 Z{:.3} F600", z + LAYER, z + LAYER);
        if l == 1 {
            out.text += "M106 S255\n";
        }
        if l == 0 {
            // A line at the edge fills the nozzle.
            out.travel([10.0, 4.0]);
            out.line([120.0, 4.0], 20.0);
        }
        parts(z + 1e-3).iter().for_each(|s| out.slab(s, l));
        if l == 50 {
            loose(&mut out);
        }
    }
    out.text += "G1 E-2 F2400\nG91\nG1 Z10 F600\nG90\nM107\nM104 S0\nM140 S0\nG28 X\nM84\n";
    let path = args.first().map_or("calibration.gcode", String::as_str);
    std::fs::write(path, out.text).expect("write the file");
    println!("{path}");
}
