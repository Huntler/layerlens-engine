//! Plastic that touches nothing: `float <file> [seed]` lists every piece that is not joined to the plate, however indirectly.
use std::collections::HashMap;

use layerlens_beads::Bead;
use layerlens_gcode::{Cancel, Options, read_path};
use layerlens_simulate::{config::SimConfig, simulate};

const CELL: f32 = 1.0;
/// Two pieces this far apart still touch, mm: the beads are stand-ins for rounder shapes.
const TOUCH: f32 = 0.06;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths = read_path(&args[0], &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("read the print");
    let mut cfg = SimConfig { seed: args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1), ..Default::default() };
    cfg.effects.stringing = 0.0;
    let start = std::time::Instant::now();
    let print = simulate(&paths, &cfg, &(), &Cancel::new()).expect("simulate");
    let took = start.elapsed().as_secs_f32();
    // Points along every bead, as ellipsoids.
    let points: Vec<([f32; 3], [f32; 2], usize)> = print
        .beads
        .iter()
        .enumerate()
        .flat_map(|(i, b)| {
            let long = (0..3).map(|k| (b.b[k] - b.a[k]).powi(2)).sum::<f32>().sqrt();
            let n = (long / 0.15).ceil().max(1.0) as usize;
            (0..=n).map(move |k| {
                let f = k as f32 / n as f32;
                let mix = |a: f32, b: f32| a + (b - a) * f;
                ([0, 1, 2].map(|j| mix(b.a[j], b.b[j])), [0.5 * mix(b.width[0], b.width[1]), 0.5 * mix(b.height[0], b.height[1])], i)
            })
        })
        .collect();
    let cell = |p: [f32; 3]| p.map(|v| (v / CELL).floor() as i32);
    let mut cells: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    points.iter().enumerate().for_each(|(i, p)| cells.entry(cell(p.0)).or_default().push(i as u32));
    let touches = |a: &([f32; 3], [f32; 2], usize), b: &([f32; 3], [f32; 2], usize)| {
        let flat = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) / (a.1[0] + b.1[0] + TOUCH);
        flat.hypot((a.0[2] - b.0[2]) / (a.1[1] + b.1[1] + TOUCH)) < 1.15
    };
    let mut joined = vec![false; print.beads.len()];
    let mut own: HashMap<usize, Vec<u32>> = HashMap::new();
    points.iter().enumerate().for_each(|(i, p)| own.entry(p.2).or_default().push(i as u32));
    let mut stack: Vec<usize> = points.iter().filter(|p| p.0[2] - p.1[1] < TOUCH).map(|p| p.2).collect();
    stack.iter().for_each(|i| joined[*i] = true);
    while let Some(i) = stack.pop() {
        for a in own[&i].iter().map(|k| &points[*k as usize]) {
            let c = cell(a.0);
            for k in 0..27 {
                let Some(near) = cells.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1]) else { continue };
                for b in near.iter().map(|k| &points[*k as usize]) {
                    if !joined[b.2] && touches(a, b) {
                        joined[b.2] = true;
                        stack.push(b.2);
                    }
                }
            }
        }
    }
    // How close the rest comes to them.
    let mut near: Vec<(f32, [f32; 3], u32)> = Vec::new();
    for a in points.iter().filter(|p| !joined[p.2]) {
        for b in points.iter().filter(|p| joined[p.2]) {
            let flat = ((a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) - a.1[0] - b.1[0]).max(0.0);
            near.push((flat.hypot(((a.0[2] - b.0[2]).abs() - a.1[1] - b.1[1]).max(0.0)), a.0, b.2 as u32));
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(4);
    }
    for (gap, at, to) in &near {
        let b = &print.beads[*to as usize];
        println!("  {gap:.2} mm between {at:.2?} and bead {to} of layer {} at {:.2?}, flags {:b}", b.layer, b.a, b.flags);
    }
    let loose: Vec<(usize, &Bead)> = print.beads.iter().enumerate().filter(|(i, _)| !joined[*i]).collect();
    let far = |k: usize| print.beads.iter().map(|b| b.a[k]).fold([f32::INFINITY, f32::NEG_INFINITY], |m, v| [m[0].min(v), m[1].max(v)]);
    println!("in {took:.1} s, from {:.0?} to {:.0?}", far(0), far(1));
    println!("{} of {} beads touch nothing", loose.len(), print.beads.len());
    for (i, b) in loose.iter() {
        println!("  {i} layer {} {:.2?} to {:.2?}, {:.2} by {:.2} mm, flags {:b}", b.layer, b.a, b.b, b.width[0], b.height[0], b.flags);
    }
}
