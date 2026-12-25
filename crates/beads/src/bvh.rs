//! An 8-wide BVH over the beads, with boxes quantised to 8 bits (80 bytes per node, CWBVH style). It is built per
//! group of layers and put under a small top tree, so groups can be added one at a time.
//!
//! The slot of a child says on which side of its parent it lies (bit 0/1/2 = the high side in x/y/z); a ray visits
//! the slots in the order `slot ^ oct`, with bit i of `oct` set when the ray runs towards −i, roughly front to back.

use layerlens_toolpath::Cancel;
use rayon::prelude::*;

use crate::{Bead, BeadPrint, GpuBead, SEAM};

/// Most beads in a leaf.
const LEAF: usize = 3;
const BINS: usize = 16;
/// Below this depth the binary tree splits at the median, so it can't degenerate.
const MAX_SAH_DEPTH: u32 = 40;
/// Bias of the stored step exponents.
pub(crate) const EXP_BIAS: i32 = 128;

/// One node, 20 words:
/// - 0–2: origin (f32)
/// - 3: step exponents of x, y, z (a byte each, biased by 128), then `imask`: the slots holding inner nodes
/// - 4: index of the first inner child; the others follow in slot order
/// - 5: index of the first bead of the node's leaves
/// - 6–7: a byte per slot: 0, or for a leaf `0x80 | (count − 1) << 5 | offset` from word 5
/// - 8–19: child boxes, a byte per slot: low x, y, z, then high x, y, z; a box side is origin + byte · step
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuNode(pub [u32; 20]);

/// How to build the tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildOptions {
    /// Layers per group.
    pub group_layers: u32,
    /// Diagonal beads are cut until the XY box of a piece is at most this big (mm²).
    pub max_waste_mm2: f32,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions { group_layers: 32, max_waste_mm2: 4.0 }
    }
}

/// The tree over some layers, with indices local to the group. Node 0 is the root.
#[derive(Clone, Debug, Default)]
pub struct Group {
    /// Nodes.
    pub nodes: Vec<GpuNode>,
    /// Beads in leaf order.
    pub beads: Vec<GpuBead>,
    /// Min corner.
    pub min: [f32; 3],
    /// Max corner.
    pub max: [f32; 3],
}

/// The whole tree. Node 0 is the root.
#[derive(Clone, Debug, Default)]
pub struct Bvh {
    /// Nodes: the top region, then the rest of each group.
    pub nodes: Vec<GpuNode>,
    /// Beads in leaf order.
    pub beads: Vec<GpuBead>,
    /// Min corner.
    pub min: [f32; 3],
    /// Max corner.
    pub max: [f32; 3],
    /// Size of the top region: the top tree and the group roots.
    pub top_nodes: u32,
}

#[derive(Clone, Copy, Debug)]
struct Aabb {
    lo: [f32; 3],
    hi: [f32; 3],
}

impl Aabb {
    const EMPTY: Aabb = Aabb { lo: [f32::MAX; 3], hi: [f32::MIN; 3] };

    fn add(&mut self, o: &Aabb) {
        for i in 0..3 {
            self.lo[i] = self.lo[i].min(o.lo[i]);
            self.hi[i] = self.hi[i].max(o.hi[i]);
        }
    }
    fn half_area(&self) -> f32 {
        let d = [0, 1, 2].map(|i| (self.hi[i] - self.lo[i]).max(0.0));
        d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
    }
    fn center(&self, i: usize) -> f32 {
        0.5 * (self.lo[i] + self.hi[i])
    }
}

#[derive(Clone, Copy)]
struct Item {
    bb: Aabb,
    id: u32,
}

/// Node of the binary tree: a run of items, or two children.
enum Bin {
    Leaf { start: u32, count: u32 },
    Inner(u32, u32),
}

struct Binary {
    nodes: Vec<(Aabb, Bin)>,
    leaf: usize,
}

impl Binary {
    /// Builds the tree over `items`, sorting them into leaf order.
    fn new(items: &mut [Item], leaf: usize) -> Binary {
        let mut t = Binary { nodes: Vec::with_capacity(items.len()), leaf };
        if !items.is_empty() {
            t.split(items, 0, 0);
        }
        t
    }

    fn split(&mut self, items: &mut [Item], start: u32, depth: u32) -> u32 {
        let mut bb = Aabb::EMPTY;
        items.iter().for_each(|i| bb.add(&i.bb));
        let at = self.nodes.len();
        self.nodes.push((bb, Bin::Leaf { start, count: items.len() as u32 }));
        if items.len() > self.leaf {
            let mid = if depth < MAX_SAH_DEPTH { sah_split(items) } else { None }.unwrap_or_else(|| median_split(items, &bb));
            let (a, b) = items.split_at_mut(mid);
            let l = self.split(a, start, depth + 1);
            let r = self.split(b, start + mid as u32, depth + 1);
            self.nodes[at].1 = Bin::Inner(l, r);
        }
        at as u32
    }

    /// Up to eight descendants of a node that replace it in the wide tree.
    fn open(&self, root: u32) -> Vec<u32> {
        let mut out = match self.nodes[root as usize].1 {
            Bin::Leaf { .. } => return vec![root],
            Bin::Inner(l, r) => vec![l, r],
        };
        while out.len() < 8 {
            let inner = out.iter().enumerate().filter_map(|(k, &n)| match self.nodes[n as usize] {
                (bb, Bin::Inner(l, r)) => Some((k, bb.half_area(), l, r)),
                _ => None,
            });
            let Some((k, _, l, r)) = inner.max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
            out[k] = l;
            out.push(r);
        }
        out
    }
}

/// Partitions the items at the best of 15 planes per axis; `None` when no plane separates them.
fn sah_split(items: &mut [Item]) -> Option<usize> {
    let mut c = Aabb::EMPTY;
    for it in items.iter() {
        let p = [0, 1, 2].map(|i| it.bb.center(i));
        c.add(&Aabb { lo: p, hi: p });
    }
    let mut best: Option<(f32, usize, usize)> = None;
    for axis in 0..3 {
        let extent = c.hi[axis] - c.lo[axis];
        if extent < 1e-6 {
            continue;
        }
        let mut bins = [(Aabb::EMPTY, 0u32); BINS];
        for it in items.iter() {
            let b = &mut bins[bin_of(it, axis, c.lo[axis], extent)];
            b.0.add(&it.bb);
            b.1 += 1;
        }
        // Cost of everything right of each plane, then sweep from the left.
        let mut right = [0f32; BINS];
        let (mut bb, mut n) = (Aabb::EMPTY, 0);
        for k in (1..BINS).rev() {
            bb.add(&bins[k].0);
            n += bins[k].1;
            right[k] = if n > 0 { bb.half_area() * n as f32 } else { f32::INFINITY };
        }
        let (mut bb, mut n) = (Aabb::EMPTY, 0);
        for k in 1..BINS {
            bb.add(&bins[k - 1].0);
            n += bins[k - 1].1;
            let cost = if n > 0 { bb.half_area() * n as f32 + right[k] } else { f32::INFINITY };
            if cost < best.map_or(f32::INFINITY, |b| b.0) {
                best = Some((cost, axis, k));
            }
        }
    }
    let (_, axis, plane) = best?;
    let extent = c.hi[axis] - c.lo[axis];
    let mut mid = 0;
    for i in 0..items.len() {
        if bin_of(&items[i], axis, c.lo[axis], extent) < plane {
            items.swap(i, mid);
            mid += 1;
        }
    }
    (mid > 0 && mid < items.len()).then_some(mid)
}

fn bin_of(it: &Item, axis: usize, lo: f32, extent: f32) -> usize {
    (((it.bb.center(axis) - lo) / extent * BINS as f32) as usize).min(BINS - 1)
}

fn median_split(items: &mut [Item], bb: &Aabb) -> usize {
    let size = |i: usize| bb.hi[i] - bb.lo[i];
    let axis = (0..3).max_by(|&a, &b| size(a).total_cmp(&size(b))).unwrap_or(0);
    let mid = items.len() / 2;
    items.select_nth_unstable_by(mid, |a, b| a.bb.center(axis).total_cmp(&b.bb.center(axis)).then(a.id.cmp(&b.id)));
    mid
}

/// Gives each child the free slot on its side of the node, the clearest cases first.
fn assign_slots(children: &[Aabb], node: &Aabb) -> [Option<usize>; 8] {
    let mut pairs = Vec::with_capacity(64);
    for (c, bb) in children.iter().enumerate() {
        let d = [0, 1, 2].map(|i| bb.center(i) - node.center(i));
        for slot in 0..8usize {
            let score: f32 = (0..3).map(|i| if slot >> i & 1 == 1 { d[i] } else { -d[i] }).sum();
            pairs.push((score, c, slot));
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut slots = [None; 8];
    let mut placed = [false; 8];
    for (_, c, slot) in pairs {
        if !placed[c] && slots[slot].is_none() {
            slots[slot] = Some(c);
            placed[c] = true;
        }
    }
    slots
}

/// The smallest step exponent, and the low and high bytes, whose decoded boxes contain the real ones.
fn quantise(children: &[(usize, Aabb)], node: &Aabb, axis: usize) -> (i32, [u8; 8], [u8; 8]) {
    let origin = node.lo[axis];
    let extent = (node.hi[axis] - origin).max(1e-12);
    let mut e = ((extent / 255.0).log2().ceil() as i32).clamp(-60, 60);
    'step: loop {
        let step = 2f32.powi(e);
        let (mut lo, mut hi) = ([255u8; 8], [0u8; 8]);
        for &(slot, bb) in children {
            let mut a = ((bb.lo[axis] - origin) / step).floor().clamp(0.0, 255.0);
            while a > 0.0 && origin + a * step > bb.lo[axis] {
                a -= 1.0;
            }
            let mut b = ((bb.hi[axis] - origin) / step).ceil().max(0.0);
            while b <= 255.0 && origin + b * step < bb.hi[axis] {
                b += 1.0;
            }
            if b > 255.0 {
                e += 1;
                continue 'step;
            }
            lo[slot] = a as u8;
            hi[slot] = b as u8;
        }
        return (e, lo, hi);
    }
}

fn words(b: [u8; 8]) -> [u32; 2] {
    [u32::from_le_bytes([b[0], b[1], b[2], b[3]]), u32::from_le_bytes([b[4], b[5], b[6], b[7]])]
}

/// A node without its child references: the boxes of the children in their slots.
fn encode(slots: &[(usize, Aabb)], node: &Aabb) -> GpuNode {
    let mut w = [0u32; 20];
    for axis in 0..3 {
        w[axis] = node.lo[axis].to_bits();
        let (e, lo, hi) = quantise(slots, node, axis);
        w[3] |= ((e + EXP_BIAS) as u32) << (8 * axis);
        w[8 + 2 * axis..10 + 2 * axis].copy_from_slice(&words(lo));
        w[14 + 2 * axis..16 + 2 * axis].copy_from_slice(&words(hi));
    }
    GpuNode(w)
}

/// Writes the wide nodes breadth first. `leaf` stores the items of a leaf: either as beads of the node, or, when it
/// returns a node, as an inner child.
struct Wide<'a> {
    tree: &'a Binary,
    items: &'a [Item],
    nodes: Vec<GpuNode>,
}

impl Wide<'_> {
    fn build(tree: &Binary, items: &[Item], roots: Option<&[GpuNode]>) -> Vec<GpuNode> {
        let mut w = Wide { tree, items, nodes: vec![GpuNode([0; 20])] };
        let mut queue = vec![(0u32, 0usize)];
        let mut beads = 0u32;
        let mut head = 0;
        while head < queue.len() {
            let (bin, at) = queue[head];
            head += 1;
            w.node(bin, at, &mut beads, &mut queue, roots);
        }
        w.nodes
    }

    fn node(&mut self, bin: u32, at: usize, beads: &mut u32, queue: &mut Vec<(u32, usize)>, roots: Option<&[GpuNode]>) {
        let tree = self.tree;
        let bb = tree.nodes[bin as usize].0;
        let open = tree.open(bin);
        let boxes: Vec<Aabb> = open.iter().map(|&n| tree.nodes[n as usize].0).collect();
        let slots = assign_slots(&boxes, &bb);
        let filled: Vec<(usize, usize)> = slots.iter().enumerate().filter_map(|(s, c)| c.map(|c| (s, c))).collect();
        let mut node = encode(&filled.iter().map(|&(s, c)| (s, boxes[c])).collect::<Vec<_>>(), &bb);
        node.0[4] = self.nodes.len() as u32;
        node.0[5] = *beads;
        let mut meta = [0u8; 8];
        for (slot, c) in filled {
            let inner = match (&tree.nodes[open[c] as usize].1, roots) {
                (Bin::Inner(..), _) => {
                    queue.push((open[c], self.nodes.len()));
                    GpuNode([0; 20])
                }
                (Bin::Leaf { start, .. }, Some(roots)) => roots[self.items[*start as usize].id as usize],
                (Bin::Leaf { count, .. }, None) => {
                    meta[slot] = 0x80 | ((*count as u8 - 1) << 5) | (*beads - node.0[5]) as u8;
                    *beads += count;
                    continue;
                }
            };
            node.0[3] |= 1 << (24 + slot);
            self.nodes.push(inner);
        }
        node.0[6..8].copy_from_slice(&words(meta));
        self.nodes[at] = node;
    }
}

/// The beads in the order in which [`Wide`] numbers them: its nodes breadth first, each node's leaves by slot.
fn leaf_order(tree: &Binary, items: &[Item], nodes: &[GpuNode]) -> Vec<u32> {
    let mut out = Vec::with_capacity(items.len());
    let mut queue = vec![0u32];
    let mut head = 0;
    while head < queue.len() && !nodes.is_empty() {
        let bin = queue[head];
        head += 1;
        let open = tree.open(bin);
        let boxes: Vec<Aabb> = open.iter().map(|&n| tree.nodes[n as usize].0).collect();
        for c in assign_slots(&boxes, &tree.nodes[bin as usize].0).into_iter().flatten() {
            match tree.nodes[open[c] as usize].1 {
                Bin::Inner(..) => queue.push(open[c]),
                Bin::Leaf { start, count } => out.extend(items[start as usize..(start + count) as usize].iter().map(|i| i.id)),
            }
        }
    }
    out
}

fn bead_box(b: &Bead) -> Aabb {
    // A little more than the size, for the rounding of the packed one.
    let end = |p: [f32; 3], w: f32, h: f32| {
        let r = [0.5 * w + 2e-4, 0.5 * w + 2e-4, 0.5 * h + 2e-4];
        Aabb { lo: [0, 1, 2].map(|i| p[i] - r[i]), hi: [0, 1, 2].map(|i| p[i] + r[i]) }
    };
    let mut bb = end(b.a, b.width[0], b.height[0]);
    bb.add(&end(b.b, b.width[1], b.height[1]));
    bb
}

/// Cuts a diagonal bead into pieces with tighter boxes.
fn cut(b: &Bead, max_waste: f32, out: &mut Vec<Bead>) {
    let waste = ((b.b[0] - b.a[0]) * (b.b[1] - b.a[1])).abs();
    let k = (waste / max_waste.max(1e-3)).sqrt().ceil().clamp(1.0, 64.0) as u32;
    if k <= 1 {
        out.push(*b);
        return;
    }
    let mix = |x: f32, y: f32, f: f32| x + (y - x) * f;
    let at = |i: u32| {
        let f = i as f32 / k as f32;
        ([0, 1, 2].map(|c| mix(b.a[c], b.b[c], f)), mix(b.width[0], b.width[1], f), mix(b.height[0], b.height[1], f))
    };
    for i in 0..k {
        let (p, q) = (at(i), if i + 1 == k { (b.b, b.width[1], b.height[1]) } else { at(i + 1) });
        out.push(Bead {
            a: p.0,
            b: q.0,
            width: [p.1, q.1],
            height: [p.2, q.2],
            joint: [if i == 0 { b.joint[0] } else { 0.0 }, if i + 1 == k { b.joint[1] } else { 0.0 }],
            flags: if i == 0 { b.flags } else { b.flags & !SEAM },
            ..*b
        });
    }
}

/// The tree over the beads of some layers.
pub fn build_group(beads: &[Bead], opts: &BuildOptions) -> Group {
    let mut pieces = Vec::with_capacity(beads.len() * 5 / 4);
    beads.iter().for_each(|b| cut(b, opts.max_waste_mm2, &mut pieces));
    if pieces.is_empty() {
        return Group::default();
    }
    let mut items: Vec<Item> = pieces.iter().enumerate().map(|(i, b)| Item { bb: bead_box(b), id: i as u32 }).collect();
    let tree = Binary::new(&mut items, LEAF);
    let nodes = Wide::build(&tree, &items, None);
    let beads = leaf_order(&tree, &items, &nodes).into_iter().map(|i| GpuBead::pack(&pieces[i as usize])).collect();
    let bb = tree.nodes[0].0;
    Group { nodes, beads, min: bb.lo, max: bb.hi }
}

impl Group {
    /// The root and the other nodes as they are when local node 1 lands on `node_at` and the first bead on `bead_at`.
    pub fn placed(&self, node_at: u32, bead_at: u32) -> (GpuNode, Vec<GpuNode>) {
        let shift = |n: &GpuNode| {
            let mut n = *n;
            // An empty node has no children to shift to; the wrapping never shows.
            n.0[4] = n.0[4].wrapping_add(node_at).wrapping_sub(1);
            n.0[5] += bead_at;
            n
        };
        match self.nodes.split_first() {
            Some((root, rest)) => (shift(root), rest.iter().map(shift).collect()),
            None => (GpuNode([0; 20]), Vec::new()),
        }
    }
}

/// The top tree over groups that lie in their places already ([`Group::placed`]): the nodes from index 0 on, and the box of
/// everything. Without groups it is one empty node.
pub fn top_tree(groups: &[(GpuNode, [f32; 3], [f32; 3])]) -> (Vec<GpuNode>, [[f32; 3]; 2]) {
    if groups.is_empty() {
        let none = Aabb { lo: [0.0; 3], hi: [0.0; 3] };
        return (vec![encode(&[], &none)], [none.lo, none.hi]);
    }
    let mut items: Vec<Item> = groups.iter().enumerate().map(|(i, g)| Item { bb: Aabb { lo: g.1, hi: g.2 }, id: i as u32 }).collect();
    let tree = Binary::new(&mut items, 1);
    let roots: Vec<GpuNode> = groups.iter().map(|g| g.0).collect();
    let nodes = if let [root] = roots[..] { vec![root] } else { Wide::build(&tree, &items, Some(&roots)) };
    let bb = tree.nodes[0].0;
    (nodes, [bb.lo, bb.hi])
}

/// Puts groups under one top tree. Apart from the top region, the result is each group's data with shifted indices.
pub fn assemble(groups: &[Group]) -> Bvh {
    let groups: Vec<&Group> = groups.iter().filter(|g| !g.nodes.is_empty()).collect();
    if groups.is_empty() {
        return Bvh { nodes: top_tree(&[]).0, top_nodes: 1, ..Default::default() };
    }
    // The top region's size is needed for the shifts: build it once with placeholder roots.
    let blank: Vec<_> = groups.iter().map(|g| (GpuNode([0; 20]), g.min, g.max)).collect();
    let top_nodes = top_tree(&blank).0.len() as u32;
    let (mut node_at, mut bead_at) = (top_nodes, 0u32);
    let mut roots = Vec::with_capacity(groups.len());
    let mut rest = Vec::with_capacity(groups.iter().map(|g| g.nodes.len() - 1).sum());
    let mut beads = Vec::with_capacity(groups.iter().map(|g| g.beads.len()).sum());
    for g in &groups {
        let (root, more) = g.placed(node_at, bead_at);
        roots.push((root, g.min, g.max));
        rest.extend(more);
        beads.extend_from_slice(&g.beads);
        node_at += g.nodes.len() as u32 - 1;
        bead_at += g.beads.len() as u32;
    }
    let (mut nodes, [min, max]) = top_tree(&roots);
    nodes.extend(rest);
    Bvh { nodes, beads, min, max, top_nodes }
}

/// Builds the tree of a print, groups in parallel. `None` when cancelled.
pub fn build(print: &BeadPrint, opts: &BuildOptions, cancel: &Cancel) -> Option<Bvh> {
    let layers = print.layer_starts.len().saturating_sub(1);
    let step = opts.group_layers.max(1) as usize;
    let groups = (0..layers.div_ceil(step))
        .into_par_iter()
        .map(|g| {
            let end = ((g + 1) * step).min(layers);
            let (from, to) = (print.layer_starts[g * step] as usize, print.layer_starts[end] as usize);
            (!cancel.is_cancelled()).then(|| build_group(&print.beads[from..to], opts))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(assemble(&groups))
}
