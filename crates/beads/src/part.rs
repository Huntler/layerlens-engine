//! Printed parts put together: a tree in its own coordinates, and where it goes.

use std::sync::Arc;

use layerlens_toolpath::Bounds;

use crate::Bvh;

/// A rigid placement: the rows of the matrix from a part's coordinates to the world,
/// x' = `m[0][0]` x + `m[0][1]` y + `m[0][2]` z + `m[0][3]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement(pub [[f32; 4]; 3]);

impl Placement {
    /// Leaves everything where it is.
    pub const IDENTITY: Placement = Placement([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    /// A direction in the world.
    pub fn turn(&self, v: [f32; 3]) -> [f32; 3] {
        self.0.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
    }

    /// A point in the world.
    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let t = self.turn(p);
        [t[0] + self.0[0][3], t[1] + self.0[1][3], t[2] + self.0[2][3]]
    }

    /// From the world back to the part.
    pub fn inverse(&self) -> Placement {
        let m = &self.0;
        Placement([0, 1, 2].map(|i| [m[0][i], m[1][i], m[2][i], -(m[0][i] * m[0][3] + m[1][i] * m[1][3] + m[2][i] * m[2][3])]))
    }

    /// The same, then moved by `offset`.
    pub fn moved(&self, offset: [f32; 3]) -> Placement {
        let mut m = self.0;
        (0..3).for_each(|i| m[i][3] += offset[i]);
        Placement(m)
    }

    /// The box around a placed box.
    pub fn bounds(&self, b: &Bounds) -> Bounds {
        let mut out = Bounds::EMPTY;
        if !b.is_empty() {
            for k in 0..8 {
                out.add(self.apply([0, 1, 2].map(|i| if k >> i & 1 == 0 { b.min[i] } else { b.max[i] })));
            }
        }
        out
    }
}

/// A printed part and where it goes. Beads are only defined with z up, so they stay in the part's own coordinates.
#[derive(Clone, Debug)]
pub struct Part {
    /// The part's beads.
    pub bvh: Arc<Bvh>,
    /// From the part's coordinates to the world.
    pub placement: Placement,
}

impl Part {
    /// The part's box in the world, empty without beads.
    pub fn bounds(&self) -> Bounds {
        if self.bvh.beads.is_empty() { Bounds::EMPTY } else { self.placement.bounds(&Bounds { min: self.bvh.min, max: self.bvh.max }) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placements_go_there_and_back() {
        // Upright: y becomes z.
        let upright = Placement([[1.0, 0.0, 0.0, 5.0], [0.0, 0.0, -1.0, 6.0], [0.0, 1.0, 0.0, 7.0]]);
        assert_eq!(upright.apply([1.0, 2.0, 3.0]), [6.0, 3.0, 9.0]);
        assert_eq!(upright.inverse().apply([6.0, 3.0, 9.0]), [1.0, 2.0, 3.0]);
        assert_eq!(upright.moved([1.0, 0.0, -7.0]).apply([1.0, 2.0, 3.0]), [7.0, 3.0, 2.0]);
        let b = upright.bounds(&Bounds { min: [0.0; 3], max: [1.0, 2.0, 3.0] });
        assert_eq!((b.min, b.max), ([5.0, 3.0, 7.0], [6.0, 6.0, 9.0]));
        assert!(upright.bounds(&Bounds::EMPTY).is_empty());
    }
}
