//! The bead shape: the signed distance, the surface normal and the ray intersection. The WGSL port copies this
//! maths exactly.
//!
//! In the bead's local frame `x` runs along the centre line from `a`, `y` is across it (to the left seen from
//! above) and `z` is up. The plan view is a stadium (a rectangle with round ends) of the interpolated width, whose
//! height at `s` is the interpolated height, centred on the interpolated centre line z.

use crate::Bead;

/// The bead, reduced to its frame: where the centre line starts, which way it runs and how big it is at both ends.
#[derive(Clone, Copy)]
struct Frame {
    a: [f32; 3],
    /// Unit direction of the centre line in XY.
    u: [f32; 2],
    /// `u` turned 90° counter-clockwise.
    n: [f32; 2],
    /// Centre line length in XY.
    len: f32,
    z0: f32,
    z1: f32,
    w0: f32,
    w1: f32,
    h0: f32,
    h1: f32,
}

/// A point in the bead's local frame, with the sizes interpolated at it.
#[derive(Clone, Copy)]
struct Local {
    /// `x` minus the clamped position along the line: how far past the ends the point is.
    past: f32,
    /// Across the centre line.
    across: f32,
    /// Centre line height here.
    zc: f32,
    w: f32,
    h: f32,
    /// World z of the point.
    pz: f32,
}

/// Bead length below which the direction is undefined.
const FLAT: f32 = 1e-6;

impl Frame {
    fn new(bead: &Bead) -> Self {
        let d = [bead.b[0] - bead.a[0], bead.b[1] - bead.a[1]];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let u = if len < FLAT { [1.0, 0.0] } else { [d[0] / len, d[1] / len] };
        Self {
            a: [bead.a[0], bead.a[1], bead.a[2]],
            u,
            n: [-u[1], u[0]],
            len: if len < FLAT { 0.0 } else { len },
            z0: bead.a[2],
            z1: bead.b[2],
            w0: bead.width[0],
            w1: bead.width[1],
            h0: bead.height[0],
            h1: bead.height[1],
        }
    }

    /// The point in this frame.
    fn at(&self, p: [f32; 3]) -> Local {
        let d = [p[0] - self.a[0], p[1] - self.a[1]];
        let x = d[0] * self.u[0] + d[1] * self.u[1];
        let y = d[0] * self.n[0] + d[1] * self.n[1];
        let s = if self.len < FLAT { 0.0 } else { (x / self.len).clamp(0.0, 1.0) };
        Local {
            past: x - s * self.len,
            across: y,
            zc: self.z0 + s * (self.z1 - self.z0),
            w: self.w0 + s * (self.w1 - self.w0),
            h: self.h0 + s * (self.h1 - self.h0),
            pz: p[2],
        }
    }

    /// Distance from the surface, negative inside.
    fn sdf(&self, p: [f32; 3]) -> f32 {
        let l = self.at(p);
        let e = l.edges();
        (e[0] * e[0] + e[1] * e[1]).sqrt() - l.radius()
    }

    /// [`Frame::sdf`] and its slope when the point moves along `rd`.
    fn sdf_slope(&self, p: [f32; 3], rd: [f32; 3]) -> (f32, f32) {
        let l = self.at(p);
        let e = l.edges();
        let len = (e[0] * e[0] + e[1] * e[1]).sqrt();
        let (ru, rn) = (rd[0] * self.u[0] + rd[1] * self.u[1], rd[0] * self.n[0] + rd[1] * self.n[1]);
        // Between the ends the sizes change with the position along the line.
        let on_line = l.past == 0.0 && self.len >= FLAT;
        let ds = if on_line { ru / self.len } else { 0.0 };
        let (w, h, zc) = (0.5 * ds * (self.w1 - self.w0), 0.5 * ds * (self.h1 - self.h0), ds * (self.z1 - self.z0));
        let r = if l.w < l.h { w } else { h };
        let d2 = (l.past * l.past + l.across * l.across).sqrt().max(1e-12);
        let ex = (l.past * ru + l.across * rn) / d2 - (w - r);
        let ez = if l.pz >= l.zc { rd[2] - zc } else { zc - rd[2] } - (h - r);
        (len - l.radius(), (e[0] * ex + e[1] * ez) / len.max(1e-12) - r)
    }
}

impl Local {
    /// Half the smaller of the two sizes here: the round part of the cross-section.
    fn radius(&self) -> f32 {
        self.w.min(self.h) * 0.5
    }

    /// The two edge distances: out of the plan stadium, and out of the height. One of them is 0 inside a corner
    /// strip, so `hypot` of the pair is the distance to the round edge.
    fn edges(&self) -> [f32; 2] {
        let r = self.radius();
        let d2 = (self.past * self.past + self.across * self.across).sqrt();
        [(d2 - (self.w * 0.5 - r)).max(0.0), ((self.pz - self.zc).abs() - (self.h * 0.5 - r)).max(0.0)]
    }
}

/// Signed distance from the bead's surface at `p`, in mm. Negative inside.
pub fn bead_sdf(bead: &Bead, p: [f32; 3]) -> f32 {
    Frame::new(bead).sdf(p)
}

/// Outward unit normal of the bead's surface at `p`. A point on the centre line has no defined normal; it gets the
/// direction across the centre line.
pub fn bead_normal(bead: &Bead, p: [f32; 3]) -> [f32; 3] {
    let f = Frame::new(bead);
    let l = f.at(p);
    let e = l.edges();
    let d2 = (l.past * l.past + l.across * l.across).sqrt();
    let across = if d2 > 1e-12 { [(f.u[0] * l.past + f.n[0] * l.across) / d2, (f.u[1] * l.past + f.n[1] * l.across) / d2] } else { [f.n[0], f.n[1]] };
    let dz = if l.pz >= l.zc { e[1] } else { -e[1] };
    let v = [across[0] * e[0], across[1] * e[0], dz];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-12 { [v[0] / len, v[1] / len, v[2] / len] } else { [f.n[0], f.n[1], 0.0] }
}

/// Newton steps, the distance that counts as "on the surface", and the one that still does after the last step.
const STEPS: u32 = 12;
const EPS: f32 = 2e-4;
const EPS_LAST: f32 = 1e-3;

/// First hit of the ray `ro + rd * t` (a unit direction) on the bead, its distance, or `None`. `t` stays within
/// `[tmin, tmax]`; a ray that starts inside the bead returns `tmin`.
pub fn bead_hit(bead: &Bead, ro: [f32; 3], rd: [f32; 3], tmin: f32, tmax: f32) -> Option<f32> {
    let f = Frame::new(bead);
    let (lo, hi) = slab(&f, ro, rd)?;
    let exit = hi.min(tmax);
    let mut t = lo.max(tmin);
    if t > exit {
        return None;
    }
    // Where the bead is convex, so is the distance along the ray: Newton steps from outside never pass the surface,
    // and once the distance grows there is nothing more to hit. Where it tapers, a step can end inside. A hit there
    // would lie in its own shadow, so the surface is then searched between that point and the last one outside.
    let mut d = f32::MAX;
    let mut outside = None;
    for _ in 0..STEPS {
        let slope;
        (d, slope) = f.sdf_slope([ro[0] + rd[0] * t, ro[1] + rd[1] * t, ro[2] + rd[2] * t], rd);
        if d < EPS {
            return Some(match outside {
                Some(o) if d < -EPS => enter_between(&f, ro, rd, o, (t, d)),
                _ => t,
            });
        }
        outside = Some((t, d));
        if slope > -1e-5 {
            return None;
        }
        t -= d / slope;
        if t > exit {
            return None;
        }
    }
    (d < EPS_LAST).then_some(t)
}

/// Where the ray enters the bead, between a point outside and one inside (each its `t` and distance).
fn enter_between(f: &Frame, ro: [f32; 3], rd: [f32; 3], mut out: (f32, f32), mut inside: (f32, f32)) -> f32 {
    for _ in 0..STEPS {
        let t = out.0 + (inside.0 - out.0) * out.1 / (out.1 - inside.1);
        let d = f.sdf([ro[0] + rd[0] * t, ro[1] + rd[1] * t, ro[2] + rd[2] * t]);
        if d.abs() < EPS {
            return t;
        }
        if d > 0.0 { out = (t, d) } else { inside = (t, d) }
    }
    out.0
}

/// Ray against the bead's bounding box in the local frame (with z from the start of the centre line too), as `(entry, exit)` or `None` when the box is missed.
fn slab(f: &Frame, ro: [f32; 3], rd: [f32; 3]) -> Option<(f32, f32)> {
    let d = [ro[0] - f.a[0], ro[1] - f.a[1], ro[2] - f.a[2]];
    let o = [d[0] * f.u[0] + d[1] * f.u[1], d[0] * f.n[0] + d[1] * f.n[1], d[2]];
    let r = [rd[0] * f.u[0] + rd[1] * f.u[1], rd[0] * f.n[0] + rd[1] * f.n[1], rd[2]];
    let w = f.w0.max(f.w1) * 0.5;
    let h = f.h0.max(f.h1) * 0.5;
    let bounds = [[-w, f.len + w], [-w, w], [(f.z1 - f.z0).min(0.0) - h, (f.z1 - f.z0).max(0.0) + h]];
    let mut enter = f32::MIN;
    let mut exit = f32::MAX;
    for i in 0..3 {
        if r[i].abs() < 1e-20 {
            if o[i] < bounds[i][0] || o[i] > bounds[i][1] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / r[i];
        let (mut lo, mut hi) = ((bounds[i][0] - o[i]) * inv, (bounds[i][1] - o[i]) * inv);
        if lo > hi {
            std::mem::swap(&mut lo, &mut hi);
        }
        enter = enter.max(lo);
        exit = exit.min(hi);
        if enter > exit {
            return None;
        }
    }
    Some((enter, exit))
}

#[cfg(test)]
mod tests {
    use crate::{Bead, bead_normal, bead_sdf};

    /// A bead along +x: 10 mm long, 0.4 mm wide, 0.2 mm tall, centred on z = 0.
    fn bead() -> Bead {
        Bead {
            a: [0.0, 0.0, 0.0],
            b: [10.0, 0.0, 0.0],
            width: [0.4, 0.4],
            height: [0.2, 0.2],
            joint: [0.0, 0.0],
            layer: 0,
            filament: 0,
            feature: 0,
            flags: 0,
            gloss: 128,
        }
    }

    /// Where the sdf is 0 (on the surface) the normal points away from the centre line, and inside is negative.
    #[test]
    fn sdf_on_the_surface() {
        let b = bead();
        let on = [[5.0, 0.0, 0.1], [5.0, 0.2, 0.0], [5.0, -0.2, 0.0], [10.2, 0.0, 0.0], [-0.2, 0.0, 0.0]];
        for p in on {
            assert!(bead_sdf(&b, p).abs() < 1e-6, "{p:?}: {}", bead_sdf(&b, p));
        }
        // Outside, and inside.
        assert!(bead_sdf(&b, [5.0, 0.5, 0.0]) > 0.0);
        assert!(bead_sdf(&b, [5.0, 0.0, 0.3]) > 0.0);
        assert!(bead_sdf(&b, [5.0, 0.0, 0.0]) < 0.0);
        assert!(bead_sdf(&b, [5.0, 0.15, 0.05]) < 0.0);
        // 45° around the round end, and a point on the top face.
        let c = 0.2 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(bead_sdf(&b, [10.0 + c, c, 0.0]).abs() < 1e-6);
        assert!(bead_sdf(&b, [5.0, 0.05, 0.1]).abs() < 1e-6);

        let side = bead_normal(&b, [5.0, 0.2, 0.0]);
        assert!(close(side, [0.0, 1.0, 0.0]), "{side:?}");
        let top = bead_normal(&b, [5.0, 0.0, 0.1]);
        assert!(close(top, [0.0, 0.0, 1.0]), "{top:?}");
        let end = bead_normal(&b, [10.2, 0.0, 0.0]);
        assert!(close(end, [1.0, 0.0, 0.0]), "{end:?}");
    }

    fn close(v: [f32; 3], want: [f32; 3]) -> bool {
        v.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3)
    }
}
