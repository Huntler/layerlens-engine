//! The tree contains every bead once, and tracing it finds what testing every bead finds.

use layerlens_beads::{Bead, BeadPrint, BuildOptions, Bvh, GpuNode, bead_hit, build, nominal, trace};
use layerlens_gcode::{Cancel, Options, read_bytes, synth};

fn print() -> BeadPrint {
    let g = synth::cylinder(20.0, 4.0, [100.0, 100.0]);
    nominal(&read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("parses"))
}

fn tree(p: &BeadPrint, group_layers: u32) -> Bvh {
    build(p, &BuildOptions { group_layers, ..Default::default() }, &Cancel::new()).expect("not cancelled")
}

struct Rand(u64);
impl Rand {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn rays() -> Vec<([f32; 3], [f32; 3])> {
    let mut r = Rand(7);
    let mut out = Vec::new();
    for i in 0..2500 {
        let to = [90.0 + 20.0 * r.next(), 90.0 + 20.0 * r.next(), 4.0 * r.next()];
        let d = if i < 2000 {
            [r.next() - 0.5, r.next() - 0.5, r.next() - 0.5]
        } else {
            let mut d = [0.0; 3];
            d[i % 3] = if i % 2 == 0 { 1.0 } else { -1.0 };
            d
        };
        let l = d.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-3);
        let d = d.map(|x| x / l);
        out.push(([0, 1, 2].map(|k| to[k] - 40.0 * d[k]), d));
    }
    out
}

#[test]
fn trace_matches_brute_force() {
    let p = print();
    for group in [1, 8, 10_000] {
        let t = tree(&p, group);
        let beads: Vec<Bead> = t.beads.iter().map(|b| b.unpack()).collect();
        let mut hits = 0;
        for (ro, rd) in rays() {
            let want = beads.iter().filter_map(|b| bead_hit(b, ro, rd, 0.0, 1e3)).min_by(f32::total_cmp);
            let got = trace(&t, ro, rd, 0.0, 1e3, |_| true).map(|h| h.t);
            hits += u32::from(want.is_some());
            match (want, got) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 2e-3, "{a} {b}"),
                (a, b) => assert_eq!(a, b, "{ro:?} {rd:?}"),
            }
        }
        assert!(hits > 800, "{hits}");
    }
}

fn byte(n: &GpuNode, at: usize, s: usize) -> u32 {
    n.0[at + s / 4] >> (8 * (s % 4)) & 255
}

/// Checks a subtree against the box its parent stores for it and counts its beads.
fn walk(t: &Bvh, node: usize, parent: Option<([f32; 3], [f32; 3])>, seen: &mut [u32]) {
    let n = &t.nodes[node];
    let mut inner = n.0[4] as usize;
    for s in 0..8 {
        let side =
            |at: usize| [0, 1, 2].map(|i| f32::from_bits(n.0[i]) + byte(n, at + 2 * i, s) as f32 * 2f32.powi((n.0[3] >> (8 * i) & 255) as i32 - 128));
        let (lo, hi) = (side(8), side(14));
        if n.0[3] >> (24 + s) & 1 == 1 {
            walk(t, inner, Some((lo, hi)), seen);
            inner += 1;
        } else if byte(n, 6, s) != 0 {
            let m = byte(n, 6, s);
            for i in n.0[5] + (m & 31)..=n.0[5] + (m & 31) + (m >> 5 & 3) {
                seen[i as usize] += 1;
                let b = t.beads[i as usize].unpack();
                for (p, w, h) in [(b.a, b.width[0], b.height[0]), (b.b, b.width[1], b.height[1])] {
                    let r = [w, w, h].map(|x| x * 0.5);
                    for k in 0..3 {
                        assert!(lo[k] <= p[k] - r[k] && p[k] + r[k] <= hi[k], "bead {i} leaves its box");
                        if let Some((l, h)) = parent {
                            assert!(l[k] <= p[k] - r[k] && p[k] + r[k] <= h[k], "bead {i} leaves its parent's box");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn every_bead_is_in_one_leaf() {
    for group in [1, 8, 10_000] {
        let t = tree(&print(), group);
        let mut seen = vec![0; t.beads.len()];
        walk(&t, 0, None, &mut seen);
        assert!(seen.iter().all(|&n| n == 1));
    }
}

#[test]
fn thread_count_changes_nothing() {
    let p = print();
    let with = |n: usize| rayon::ThreadPoolBuilder::new().num_threads(n).build().expect("pool").install(|| tree(&p, 4));
    let (a, b) = (with(1), with(8));
    assert_eq!(a.nodes, b.nodes);
    assert!(a.beads.iter().zip(&b.beads).all(|(x, y)| x.unpack() == y.unpack()));
}

#[test]
fn empty_print() {
    let t = tree(&BeadPrint::default(), 8);
    assert!(trace(&t, [0.0; 3], [0.0, 0.0, 1.0], 0.0, 1e3, |_| true).is_none());
}
