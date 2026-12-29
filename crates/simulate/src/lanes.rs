//! Eight numbers at a time. Plain arrays and loops of a fixed length, which the compiler turns into the vector instructions of whatever
//! processor the code around them is built for ([`fast`]). No step is fused or reordered, so every processor gives the same numbers.

#![allow(clippy::needless_range_loop)] // plain loops are what the compiler turns into vectors

use std::ops::{Add, Div, Mul, Neg, Sub};

/// Numbers in a lane.
pub(crate) const WIDE: usize = 8;

/// Runs `work` with the widest vectors this processor has.
#[inline]
pub(crate) fn fast<T>(work: impl FnOnce() -> T) -> T {
    pulp::Arch::new().dispatch(work)
}

/// The lanes.
#[derive(Clone, Copy, Debug)]
#[repr(align(32))]
pub(crate) struct F8(pub [f32; WIDE]);

/// Which lanes something holds for.
#[derive(Clone, Copy, Debug)]
#[repr(align(32))]
pub(crate) struct Mask([u32; WIDE]);

#[inline(always)]
fn map(a: F8, f: impl Fn(f32) -> f32) -> F8 {
    let mut out = [0.0; WIDE];
    for k in 0..WIDE {
        out[k] = f(a.0[k]);
    }
    F8(out)
}

#[inline(always)]
fn zip(a: F8, b: F8, f: impl Fn(f32, f32) -> f32) -> F8 {
    let mut out = [0.0; WIDE];
    for k in 0..WIDE {
        out[k] = f(a.0[k], b.0[k]);
    }
    F8(out)
}

#[inline(always)]
fn test(a: F8, b: F8, f: impl Fn(f32, f32) -> bool) -> Mask {
    let mut out = [0; WIDE];
    for k in 0..WIDE {
        out[k] = if f(a.0[k], b.0[k]) { u32::MAX } else { 0 };
    }
    Mask(out)
}

impl F8 {
    pub const ZERO: F8 = F8([0.0; WIDE]);

    #[inline(always)]
    pub fn all(v: f32) -> F8 {
        F8([v; WIDE])
    }

    /// The lanes from `at` on.
    #[inline(always)]
    pub fn load(from: &[f32], at: usize) -> F8 {
        let mut out = [0.0; WIDE];
        out.copy_from_slice(&from[at..at + WIDE]);
        F8(out)
    }

    #[inline(always)]
    pub fn store(self, to: &mut [f32], at: usize) {
        to[at..at + WIDE].copy_from_slice(&self.0);
    }

    #[inline(always)]
    pub fn max(self, o: F8) -> F8 {
        zip(self, o, |a, b| if a > b { a } else { b })
    }

    #[inline(always)]
    pub fn min(self, o: F8) -> F8 {
        zip(self, o, |a, b| if a < b { a } else { b })
    }

    #[inline(always)]
    pub fn abs(self) -> F8 {
        map(self, f32::abs)
    }

    #[inline(always)]
    pub fn sqrt(self) -> F8 {
        map(self, f32::sqrt)
    }

    #[inline(always)]
    pub fn gt(self, o: F8) -> Mask {
        test(self, o, |a, b| a > b)
    }

    #[inline(always)]
    pub fn lt(self, o: F8) -> Mask {
        test(self, o, |a, b| a < b)
    }

    /// All lanes together.
    #[inline(always)]
    pub fn sum(self) -> f32 {
        let a = self.0;
        ((a[0] + a[4]) + (a[2] + a[6])) + ((a[1] + a[5]) + (a[3] + a[7]))
    }

    /// The largest.
    #[inline(always)]
    pub fn most(self) -> f32 {
        let mut out = self.0[0];
        for k in 1..WIDE {
            out = if self.0[k] > out { self.0[k] } else { out };
        }
        out
    }

    /// Whole part and rest of numbers from 0 to a million; the rest of a whole number may be 1 and not 0. Cheaper than a cast, which has to look
    /// for numbers that do not fit.
    #[inline(always)]
    pub fn split(self) -> ([u32; WIDE], F8) {
        // So large that the bits after the point fall away.
        const LARGE: f32 = 8_388_608.0;
        let (mut whole, mut rest) = ([0; WIDE], [0.0; WIDE]);
        for k in 0..WIDE {
            let up = (self.0[k] - 0.5).max(0.0) + LARGE;
            whole[k] = up.to_bits() & 0x007f_ffff;
            rest[k] = self.0[k] - (up - LARGE);
        }
        (whole, F8(rest))
    }

    /// Logarithm to the base of 2 of positive numbers, to 1.2e-4: a viscosity needs no more, and is needed often.
    #[inline(always)]
    pub fn log(self) -> F8 {
        map(self, |x| {
            let bits = x.to_bits();
            let m = f32::from_bits(bits & 0x007f_ffff | 0x3f80_0000);
            let part = -3.519_825_5 + m * (4.086_372_4 + m * (-2.134_124 + m * (0.649_706_96 - m * 0.082_129_93)));
            (bits >> 23) as i32 as f32 - 126.0 + part
        })
    }

    /// 2 to the power of each, to 1e-5 of it.
    #[inline(always)]
    pub fn power(self) -> F8 {
        let (whole, f) = (self.max(F8::all(-120.0)).min(F8::all(120.0)) + F8::all(128.0)).split();
        let mut out = [0.0; WIDE];
        for k in 0..WIDE {
            let f = f.0[k];
            let part = 1.000_002_6 + f * (0.693_003_83 + f * (0.241_442_75 + f * (0.052_011_46 + f * 0.013_534_17)));
            out[k] = f32::from_bits((whole[k] - 1) << 23) * part;
        }
        F8(out)
    }
}

impl Mask {
    #[inline(always)]
    pub fn and(self, o: Mask) -> Mask {
        let mut out = [0; WIDE];
        for k in 0..WIDE {
            out[k] = self.0[k] & o.0[k];
        }
        Mask(out)
    }

    #[inline(always)]
    pub fn or(self, o: Mask) -> Mask {
        let mut out = [0; WIDE];
        for k in 0..WIDE {
            out[k] = self.0[k] | o.0[k];
        }
        Mask(out)
    }

    #[inline(always)]
    pub fn not(self) -> Mask {
        let mut out = [0; WIDE];
        for k in 0..WIDE {
            out[k] = !self.0[k];
        }
        Mask(out)
    }

    /// `a` where it holds, else `b`.
    #[inline(always)]
    pub fn pick(self, a: F8, b: F8) -> F8 {
        let mut out = [0.0; WIDE];
        for k in 0..WIDE {
            out[k] = f32::from_bits(a.0[k].to_bits() & self.0[k] | b.0[k].to_bits() & !self.0[k]);
        }
        F8(out)
    }

    #[inline(always)]
    pub fn any(self) -> bool {
        let mut out = 0;
        for k in 0..WIDE {
            out |= self.0[k];
        }
        out != 0
    }
}

macro_rules! op {
    ($($name:ident $f:ident $op:tt),*) => {$(
        impl $name for F8 {
            type Output = F8;
            #[inline(always)]
            fn $f(self, o: F8) -> F8 {
                zip(self, o, |a, b| a $op b)
            }
        }
    )*};
}
op!(Add add +, Sub sub -, Mul mul *, Div div /);

impl Neg for F8 {
    type Output = F8;
    #[inline(always)]
    fn neg(self) -> F8 {
        map(self, |a| -a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powers_and_logarithms_are_near_enough() {
        for k in 0..2000 {
            let x = -100.0 + 0.1 * k as f32;
            let [plain, wide] = [F8::all(x).power(), fast(|| F8::all(x).power())];
            assert_eq!(plain.0, wide.0, "{x}");
            assert!((f64::from(plain.0[3]) / 2f64.powf(f64::from(x)) - 1.0).abs() < 2e-5, "{x}: {}", plain.0[3]);
            assert!((plain.log().0[5] - x).abs() < 2e-4, "{x}: {}", plain.log().0[5]);
        }
    }
}
