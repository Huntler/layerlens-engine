//! The tree contains every bead once, and tracing it finds what testing every bead finds.

use layerlens_beads::{Bead, BeadPrint, BuildOptions, Bvh, GpuNode, bead_hit, bead_sdf, build, nominal, trace};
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

/// `bead_hit` against small steps along the ray that only use the distance function, for beads well above the plate.
#[test]
fn hits_match_the_distance_function() {
    let p = print();
    let mut r = Rand(3);
    let mut hits = 0;
    for (i, (_, rd)) in rays().into_iter().enumerate() {
        let b = &p.beads[(i * 37 + 11) % p.beads.len()];
        let f = r.next();
        let ro = [0, 1, 2].map(|k| b.a[k] + (b.b[k] - b.a[k]) * f + 0.4 * (r.next() - 0.5) - 2.0 * rd[k]);
        let d = |t: f32| bead_sdf(b, [0, 1, 2].map(|k| ro[k] + rd[k] * t));
        let walked = (0..8000).map(|k| k as f32 * 5e-4).find(|&t| d(t) < 0.0);
        let got = bead_hit(b, ro, rd, 0.0, 4.0);
        if let Some(t) = walked {
            let got = got.unwrap_or_else(|| panic!("missed a bead at z {}", b.a[2]));
            // A grazing ray comes within the tolerance a little before it goes in.
            assert!(got <= t + 1e-3 && d(got) < 3e-4, "{got} {t}");
            hits += 1;
        } else if let Some(t) = got {
            assert!(d(t) < 3e-4);
        }
    }
    assert!(hits > 500, "{hits}");
}

/// A bead that quickly gets wider is not convex; a hit must still lie on its surface, not under it.
#[test]
fn hits_on_a_tapered_bead_are_not_inside_it() {
    let mut b = print().beads[0];
    (b.a, b.b, b.width, b.height) = ([0.0, 0.0, 0.0], [0.32, 0.0, 0.0], [0.44, 0.55], [0.25, 0.25]);
    let mut r = Rand(5);
    let mut hits = 0;
    for _ in 0..20_000 {
        let (yaw, up) = (r.next() * std::f32::consts::TAU, 0.6 * (r.next() - 0.5));
        let rd = [yaw.cos() * (1.0 - up * up).sqrt(), yaw.sin() * (1.0 - up * up).sqrt(), up];
        let to = [r.next() * 0.9 - 0.3, r.next() * 0.6 - 0.3, r.next() * 0.25 - 0.125];
        let ro = [0, 1, 2].map(|k| to[k] - 20.0 * rd[k]);
        if let Some(t) = bead_hit(&b, ro, rd, 0.0, 1e3) {
            let d = bead_sdf(&b, [0, 1, 2].map(|k| ro[k] + rd[k] * t));
            assert!(d.abs() < 1e-3, "{d} {ro:?} {rd:?}");
            hits += 1;
        }
    }
    assert!(hits > 10_000, "{hits}");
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
