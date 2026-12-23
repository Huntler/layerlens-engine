//! The one line at a spot, measured.

use layerlens_beads::{Bvh, bead_sdf, near};
use layerlens_toolpath::Feature;

use crate::defects::{area, planned};

/// A line as it lies and as it was planned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probe {
    /// The slicer's feature.
    pub feature: Feature,
    /// Layer index.
    pub layer: u32,
    /// Width and height as printed, mm.
    pub size: [f32; 2],
    /// Width and height as planned, how far aside and how far up the line lies, mm, and how much more plastic it has (0.1 =
    /// 10 %); `None` when nothing was planned near.
    pub plan: Option<Planned>,
}

/// What the plan says about a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planned {
    /// Width and height, mm.
    pub size: [f32; 2],
    /// Sideways, mm.
    pub aside: f32,
    /// Up, mm.
    pub up: f32,
    /// Plastic more than planned, as a share.
    pub flow: f32,
}

/// Measures the line at `at`, on or near its surface. `layers`: top and height of each layer.
pub fn probe(print: &Bvh, plan: &Bvh, layers: &[[f32; 2]], at: [f32; 3]) -> Option<Probe> {
    let mut best = None;
    near(print, at.map(|v| v - 0.3), at.map(|v| v + 0.3), |g| {
        let b = g.unpack();
        let d = bead_sdf(&b, at).abs();
        if best.is_none_or(|(_, e)| d < e) {
            best = Some((b, d));
        }
    });
    let (b, _) = best?;
    let mean = |v: [f32; 2]| 0.5 * (v[0] + v[1]);
    let layer = *layers.get(usize::from(b.layer))?;
    let plan = planned(&b, layer, plan).map(|(q, aside, _)| Planned {
        size: [mean(q.width), mean(q.height)],
        aside,
        up: 0.5 * (b.a[2] + b.b[2] - q.a[2] - q.b[2]),
        flow: area(&b) / area(&q).max(1e-6) - 1.0,
    });
    Some(Probe { feature: Feature::from_id(b.feature), layer: b.layer.into(), size: [mean(b.width), mean(b.height)], plan })
}
