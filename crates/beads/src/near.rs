//! The beads around a spot.

use crate::bvh::EXP_BIAS;
use crate::{Bvh, GpuBead};

/// Calls `each` with every bead near the box from `lo` to `hi`: all that touch it, and some that only come close.
pub fn near(bvh: &Bvh, lo: [f32; 3], hi: [f32; 3], mut each: impl FnMut(&GpuBead)) {
    if bvh.nodes.is_empty() || bvh.beads.is_empty() {
        return;
    }
    let mut stack = vec![0u32];
    while let Some(at) = stack.pop() {
        let w = &bvh.nodes[at as usize].0;
        let byte = |at: usize, s: usize| (w[at + s / 4] >> (8 * (s % 4)) & 255) as f32;
        let imask = w[3] >> 24;
        for s in 0..8 {
            let inner = imask >> s & 1 == 1;
            let meta = w[6 + s / 4] >> (8 * (s % 4)) & 255;
            let meets = (0..3).all(|i| {
                let step = 2f32.powi((w[3] >> (8 * i) & 255) as i32 - EXP_BIAS);
                let origin = f32::from_bits(w[i]);
                origin + byte(8 + 2 * i, s) * step <= hi[i] && origin + byte(14 + 2 * i, s) * step >= lo[i]
            });
            if !(inner || meta != 0) || !meets {
                continue;
            }
            if inner {
                stack.push(w[4] + (imask & ((1 << s) - 1)).count_ones());
            } else {
                let first = w[5] + (meta & 31);
                bvh.beads[first as usize..=(first + (meta >> 5 & 3)) as usize].iter().for_each(&mut each);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use layerlens_gcode::{Cancel, Options, read_bytes, synth};

    use super::*;
    use crate::{bead_sdf, build, nominal};

    #[test]
    fn it_misses_nothing() {
        let g = synth::cylinder(20.0, 8.0, [50.0, 50.0]);
        let paths = read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("parses");
        let bvh = build(&nominal(&paths), &Default::default(), &Cancel::new()).expect("a tree");
        for p in [[59.8, 50.0, 3.1], [50.0, 50.0, 0.1], [45.0, 53.0, 7.9], [80.0, 50.0, 1.0]] {
            let all = bvh.beads.iter().filter(|b| bead_sdf(&b.unpack(), p) < 0.0).count();
            let (mut found, mut seen) = (0, 0);
            near(&bvh, p, p, |b| {
                seen += 1;
                found += usize::from(bead_sdf(&b.unpack(), p) < 0.0);
            });
            assert_eq!(found, all, "{p:?}");
            assert!(seen * 20 < bvh.beads.len(), "{seen} of {}", bvh.beads.len());
        }
        near(&Bvh::default(), [0.0; 3], [1.0; 3], |_| panic!("no beads"));
    }
}
