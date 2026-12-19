//! Size, build time and ray cost of a print's beads: `bead_info FILE [group_layers] [max_waste]`.
use std::time::Instant;

use layerlens_beads::{BuildOptions, Cost, build, nominal, trace_counted};
use layerlens_gcode::{Cancel, Options, read_path};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = BuildOptions::default();
    opts.group_layers = args.get(1).map_or(opts.group_layers, |v| v.parse().expect("group_layers"));
    opts.max_waste_mm2 = args.get(2).map_or(opts.max_waste_mm2, |v| v.parse().expect("max_waste"));
    let paths = read_path(args.first().expect("usage: bead_info FILE"), &Options::default(), &(), &Cancel::new()).expect("read");
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let time = |f: &mut dyn FnMut()| {
        let t = Instant::now();
        f();
        t.elapsed().as_secs_f64() * 1e3
    };
    let mut print = nominal(&paths);
    let t_nominal = median((0..5).map(|_| time(&mut || print = nominal(&paths))).collect());
    let mut bvh = None;
    let t_build = median((0..5).map(|_| time(&mut || bvh = build(&print, &opts, &Cancel::new()))).collect());
    let bvh = bvh.expect("not cancelled");
    println!(
        "{} segments, {} beads, {} nodes ({} top); nodes {:.1} MB, beads {:.1} MB; nominal {t_nominal:.0} ms, build {t_build:.0} ms",
        paths.segment_count(),
        bvh.beads.len(),
        bvh.nodes.len(),
        bvh.top_nodes,
        bvh.nodes.len() as f64 * 80e-6,
        bvh.beads.len() as f64 * 40e-6
    );
    let (mut cost, mut hits, mut seed) = (Cost::default(), 0, 1u64);
    let mut rnd = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    const N: u64 = 20_000;
    for _ in 0..N {
        let to = [0, 1, 2].map(|i| bvh.min[i] + (bvh.max[i] - bvh.min[i]) * rnd());
        let d = [rnd() - 0.5, rnd() - 0.5, 0.5 * rnd() - 0.4];
        let l = d.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-3);
        let d = d.map(|x| x / l);
        hits += u32::from(trace_counted(&bvh, [0, 1, 2].map(|i| to[i] - 400.0 * d[i]), d, [0.0, 1e4], |_| true, &mut cost).is_some());
    }
    println!("per ray: {:.1} nodes, {:.1} beads; {hits} of {N} hit", cost.nodes as f64 / N as f64, cost.beads as f64 / N as f64);
}
