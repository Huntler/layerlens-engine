//! Randomness without a random-number generator: every value is a hash of the seed and of the print's own
//! quantities, so a run is reproducible no matter how the work is split between threads.

/// Mixes a seed, a stage tag and two quantities into one 64-bit hash. The tag keeps the stages apart, so two stages
/// that ask for randomness at the same point do not get the same numbers.
pub(crate) fn hash(seed: u64, tag: u64, a: u64, b: u64) -> u64 {
    let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
    for part in [tag, a, b] {
        h = (h ^ part).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94D0_49BB_1331_11EB) ^ (h >> 31);
    }
    h
}

/// A hash as a float in [0, 1).
pub(crate) fn unit(h: u64) -> f32 {
    ((h >> 32) as f64 * 2.328_306_4e-10) as f32
}

/// A hash as a float in [-1, 1).
pub(crate) fn signed(h: u64) -> f32 {
    unit(h) * 2.0 - 1.0
}

/// A bounded, bell-shaped number in about [-1.73, 1.73] with a standard deviation of 1: four hashes averaged, then
/// rescaled. Bounded on purpose: no stage may ever produce an infinite or absurd detail.
pub(crate) fn gauss(seed: u64, tag: u64, a: u64, b: u64) -> f32 {
    let h = hash(seed, tag, a, b);
    let sum: f32 = (0..4).map(|i| unit(h.rotate_left(13 * i) ^ hash(seed, 0, i as u64, b))).sum();
    (sum * 0.25 - 0.5) * 3.464_101_6
}

/// Smooth value noise along one axis in [0, 1], with a period of 1: the same hash for every integer, and a quintic
/// ramp between two of them, so the first and second derivative are continuous too.
pub(crate) fn noise1(seed: u64, tag: u64, x: f64) -> f32 {
    let i = x.floor();
    let f = (x - i) as f32;
    let s = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = unit(hash(seed, tag, i as u64, 0));
    let b = unit(hash(seed, tag, (i as u64).wrapping_add(1), 0));
    a + (b - a) * s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_stays_in_range_and_is_stable() {
        for i in 0..1000u64 {
            let h = hash(i, 7, i * 3, i.wrapping_mul(5));
            let u = unit(h);
            assert!((0.0..1.0).contains(&u), "{u}");
            assert_eq!(u, unit(hash(i, 7, i * 3, i.wrapping_mul(5))));
            assert!((-1.0..1.0).contains(&signed(h)), "{}", signed(h));
        }
        // Different seeds and tags must not give the same stream.
        assert_ne!(hash(1, 1, 0, 0), hash(2, 1, 0, 0));
        assert_ne!(hash(1, 1, 0, 0), hash(1, 2, 0, 0));
        assert_ne!(hash(1, 1, 1, 0), hash(1, 1, 2, 0));
    }

    #[test]
    fn gauss_is_bounded_and_centred() {
        let mut sum = 0.0f64;
        let mut count = 0.0f64;
        for i in 0..10_000u64 {
            let g = gauss(42, 3, i, 0);
            assert!(g.abs() <= 1.8, "{g}");
            sum += f64::from(g);
            count += 1.0;
        }
        let mean = sum / count;
        assert!(mean.abs() < 0.05, "{mean}");
    }

    #[test]
    fn noise1_is_smooth_and_in_range() {
        let step = 1e-3;
        let mut previous = noise1(9, 1, 0.0);
        for i in 1..1000 {
            let x = i as f64 * step;
            let v = noise1(9, 1, x);
            assert!((0.0..1.0).contains(&v), "{v}");
            assert!((v - previous).abs() < 0.05, "jump at {x}: {previous} -> {v}");
            previous = v;
        }
        // It is continuous across an integer and changes from one cell to the next.
        assert!((noise1(9, 1, 2.0 - 1e-9) - noise1(9, 1, 2.0)).abs() < 1e-4);
        assert_ne!(noise1(9, 1, 2.5), noise1(9, 1, 3.5));
        assert_ne!(noise1(9, 1, 1.0), noise1(9, 1, 2.0));
        // Negative x works too.
        assert!((0.0..1.0).contains(&noise1(9, 1, -3.5)));
    }
}
