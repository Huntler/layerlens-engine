//! A Gaussian process: from the few settings that were tried it guesses what others would give, and how sure that is.
//!
//! The kernel is a Matérn 5/2 with a length of its own for every setting, so a setting that hardly matters is found out by its
//! long length. Settings that are a choice are alike or not. The lengths, the height and the noise are the ones under which what
//! was seen is most likely (with a mild prior, because the first guesses come from few points).

/// Pseudo-random numbers (splitmix64): the same seed, the same search.
pub(crate) struct Dice(pub u64);

impl Dice {
    /// From 0 to 1.
    pub fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Normally distributed around 0 with a spread of 1.
    pub fn normal(&mut self) -> f64 {
        (-2.0 * self.roll().max(1e-300).ln()).sqrt() * (std::f64::consts::TAU * self.roll()).cos()
    }
}

/// Lengths, height and noise of the kernel, all as logarithms.
#[derive(Clone, Debug)]
struct Shape {
    lengths: Vec<f64>,
    height: f64,
    noise: f64,
}

/// What was seen, and the process through it.
pub(crate) struct Gauss {
    points: Vec<Vec<f64>>,
    choice: Vec<bool>,
    shape: Shape,
    /// Cholesky factor of the kernel matrix, row by row, and the weights.
    lower: Vec<Vec<f64>>,
    weights: Vec<f64>,
    mean: f64,
    scale: f64,
}

fn covers(shape: &Shape, choice: &[bool], a: &[f64], b: &[f64]) -> f64 {
    let mut d = 0.0;
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let far = if choice[i] { f64::from(u8::from(x != y)) } else { x - y };
        d += (far * (-shape.lengths[i]).exp()).powi(2);
    }
    let r = (5.0 * d).sqrt();
    shape.height.exp() * (1.0 + r + r * r / 3.0) * (-r).exp()
}

/// The Cholesky factor; `None` when the matrix is none that can be.
fn factor(points: &[Vec<f64>], choice: &[bool], shape: &Shape) -> Option<Vec<Vec<f64>>> {
    let mut l: Vec<Vec<f64>> = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let mut row = Vec::with_capacity(i + 1);
        for j in 0..=i {
            let mut v = covers(shape, choice, &points[i], &points[j]);
            if i == j {
                v += shape.noise.exp() + 1e-8;
                v -= row.iter().map(|x: &f64| x * x).sum::<f64>();
                if v <= 0.0 {
                    return None;
                }
                row.push(v.sqrt());
            } else {
                v -= row.iter().zip(&l[j]).map(|(a, b)| a * b).sum::<f64>();
                row.push(v / l[j][j]);
            }
        }
        l.push(row);
    }
    Some(l)
}

/// Solves `L x = b`.
fn down(l: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let mut x: Vec<f64> = Vec::with_capacity(b.len());
    for (row, b) in l.iter().zip(b) {
        let known: f64 = row.iter().zip(&x).map(|(a, x)| a * x).sum();
        x.push((b - known) / row[x.len()]);
    }
    x
}

/// Solves `Lᵀ x = b`.
fn up(l: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let mut x = b.to_vec();
    for i in (0..b.len()).rev() {
        x[i] /= l[i][i];
        for j in 0..i {
            x[j] -= l[i][j] * x[i];
        }
    }
    x
}

/// How likely what was seen is under a shape, as a logarithm, with the prior.
fn likely(points: &[Vec<f64>], choice: &[bool], seen: &[f64], shape: &Shape) -> f64 {
    let Some(l) = factor(points, choice, shape) else { return f64::NEG_INFINITY };
    let z = down(&l, seen);
    let fit = -0.5 * z.iter().map(|v| v * v).sum::<f64>() - l.iter().map(|r| r[r.len() - 1].ln()).sum::<f64>();
    let bell = |v: f64, at: f64, wide: f64| -0.5 * ((v - at) / wide).powi(2);
    let lengths: f64 = shape.lengths.iter().map(|v| bell(*v, 0.7f64.ln(), 0.9)).sum();
    fit + lengths + bell(shape.height, 0.0, 1.0) + bell(shape.noise, 0.02f64.ln(), 1.5)
}

impl Gauss {
    /// Fits the process to `points`, each from 0 to 1 in every setting, and what they gave.
    pub fn fit(points: &[Vec<f64>], seen: &[f64], choice: &[bool], dice: &mut Dice) -> Gauss {
        let n = seen.len().max(1) as f64;
        let mean = seen.iter().sum::<f64>() / n;
        let scale = (seen.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt().max(1e-6);
        let seen: Vec<f64> = seen.iter().map(|v| (v - mean) / scale).collect();
        let start = Shape { lengths: vec![0.7f64.ln(); choice.len()], height: 0.0, noise: 0.02f64.ln() };
        let mut best = (likely(points, choice, &seen, &start), start);
        // From a few places, step by step towards the more likely; the steps shrink when they lead nowhere.
        for round in 0..6 {
            let mut at = best.clone();
            if round > 0 {
                at.1.lengths.iter_mut().for_each(|l| *l = 0.7f64.ln() + 0.8 * dice.normal());
                at.1.noise = 0.02f64.ln() + dice.normal();
                at.0 = likely(points, choice, &seen, &at.1);
            }
            let mut step = 0.8;
            while step > 0.05 {
                let mut better = false;
                for k in 0..choice.len() + 2 {
                    for way in [step, -step] {
                        let mut shape = at.1.clone();
                        match k.checked_sub(choice.len()) {
                            None => shape.lengths[k] += way,
                            Some(0) => shape.height += way,
                            Some(_) => shape.noise = (shape.noise + way).max(-14.0),
                        }
                        let l = likely(points, choice, &seen, &shape);
                        if l > at.0 + 1e-6 {
                            at = (l, shape);
                            better = true;
                            break;
                        }
                    }
                }
                if !better {
                    step *= 0.5;
                }
            }
            if at.0 > best.0 {
                best = at;
            }
        }
        let shape = best.1;
        // The start is always one that works: noise keeps the matrix away from none.
        let lower = factor(points, choice, &shape).unwrap_or_default();
        let weights = up(&lower, &down(&lower, &seen));
        Gauss { points: points.to_vec(), choice: choice.to_vec(), shape, lower, weights, mean, scale }
    }

    /// What a point is expected to give, and how unsure that is (one standard deviation, without the noise of a single try).
    pub fn guess(&self, at: &[f64]) -> [f64; 2] {
        let near: Vec<f64> = self.points.iter().map(|p| covers(&self.shape, &self.choice, p, at)).collect();
        let expected: f64 = near.iter().zip(&self.weights).map(|(a, b)| a * b).sum();
        let known: f64 = down(&self.lower, &near).iter().map(|v| v * v).sum();
        let unsure = (self.shape.height.exp() - known).max(1e-12).sqrt();
        [self.mean + self.scale * expected, self.scale * unsure]
    }

    /// How much less than `best` a point is expected to give, counting only where it is less.
    pub fn gain(&self, at: &[f64], best: f64) -> f64 {
        let [expected, unsure] = self.guess(at);
        let z = (best - expected) / unsure;
        let bell = (-0.5 * z * z).exp() / std::f64::consts::TAU.sqrt();
        (best - expected) * below(z) + unsure * bell
    }

    /// Spread of a single try, in the units of what was seen.
    pub fn noise(&self) -> f64 {
        self.scale * (0.5 * self.shape.noise).exp()
    }
}

/// Share of a normal distribution below `z` (Abramowitz and Stegun 7.1.26, good to 1e-7).
fn below(z: f64) -> f64 {
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let sum = t * (0.254_829_592 + t * (-0.284_496_736 + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let tail = 0.5 * sum * (-x * x).exp();
    if z > 0.0 { 1.0 - tail } else { tail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_guesses_what_it_saw_and_is_unsure_elsewhere() {
        let mut dice = Dice(3);
        let f = |p: &[f64]| (6.0 * p[0]).sin() + 0.5 * p[1];
        let points: Vec<Vec<f64>> = (0..25).map(|_| vec![dice.roll(), f64::from(u8::from(dice.roll() > 0.5)), dice.roll()]).collect();
        let seen: Vec<f64> = points.iter().map(|p| f(p)).collect();
        let g = Gauss::fit(&points, &seen, &[false, true, false], &mut dice);
        for _ in 0..50 {
            let at = vec![0.1 + 0.8 * dice.roll(), f64::from(u8::from(dice.roll() > 0.5)), dice.roll()];
            let [expected, _] = g.guess(&at);
            assert!((expected - f(&at)).abs() < 0.3, "{at:?}: {expected} instead of {}", f(&at));
        }
        // The third setting does nothing, and that shows.
        assert!(g.shape.lengths[2] > g.shape.lengths[0] + 0.7, "{:?}", g.shape);
        assert!(g.guess(&points[0])[1] < 0.2 * g.guess(&[8.0, 1.0, 0.5])[1]);
        assert!(g.noise() < 0.2);
    }

    #[test]
    fn the_normal_distribution() {
        for (z, share) in [(0.0, 0.5), (1.0, 0.841_344_7), (-1.96, 0.024_997_9), (3.0, 0.998_650_1)] {
            assert!((below(z) - share).abs() < 1e-6, "{z}");
        }
    }
}
