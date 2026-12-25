//! A print on the screen while it grows. The simulation hands its layers to a [`Feed`] and never waits; a thread of its
//! own builds a small tree per layer and puts it into large buffers on the GPU, each at a fixed place; the window calls
//! [`Live::tick`] before every picture, which shows what is ready at an even pace.
//!
//! Only new plastic is uploaded. A picture rewrites just the small tree on top of all others. Finished layers are merged
//! into larger groups on the side, so that tracing stays fast.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use layerlens_beads::{Bead, BeadPrint, BuildOptions, GpuBead, GpuNode, Group, build_group, top_tree};
use layerlens_toolpath::Feature;
use rayon::prelude::*;

use crate::Scene;

/// Nodes kept free at the start of the buffer for the tree on top, and the most groups that surely fit under it.
const TOP: u32 = 4096;
const GROUPS: usize = 1900;
/// Room to begin with, in beads and nodes; it doubles when it is full.
const BEADS: u32 = 1 << 19;
const NODES: u32 = 1 << 18;
/// What waits is shown within about this time, s: long enough to even out layers of different size.
const LAG: f32 = 0.25;
/// How fast the pace follows, s, and its least value while something waits, 1/s.
const FOLLOWS: f32 = 0.15;
const LEAST: f32 = 8.0;
/// Most new pieces in one picture while the print still grows.
const MOST: f32 = 4.0;
/// Threads that build the trees. They are apart from those of the simulation: one of these that waits for its share of a step would
/// take over the merging of 32 layers meanwhile, and the print would stand still for a second.
const BUILDERS: usize = 3;
/// Once the print is done, the rest is shown within this time, s.
const REST: f32 = 1.2;
/// And not slower than this, 1/s.
const LAST: f32 = 60.0;

/// One look at the print while it is laid.
#[derive(Clone, Copy, Debug)]
pub struct Growth<'a> {
    /// The layer.
    pub layer: usize,
    /// What the layer got since the last complete one; until it is complete, the list only gets longer.
    pub beads: &'a [Bead],
    /// Plastic that still moves; the next look replaces it.
    pub loose: &'a [Bead],
    /// The beads are final and take the place of all looks at this layer since the last complete one.
    pub complete: bool,
    /// Where the nozzle is, mm.
    pub nozzle: [f32; 3],
}

/// What goes to the thread that builds.
enum Message {
    Part { layer: usize, beads: Vec<Bead>, loose: Vec<Bead>, nozzle: [f32; 3] },
    Layer { layer: usize, beads: Vec<Bead>, loose: Vec<Bead>, nozzle: [f32; 3] },
    Merged { gone: Vec<u64>, layer: usize, group: Group },
    End,
}

/// Where the simulation puts its layers. When it is dropped, the print is done.
pub struct Feed {
    to: Sender<Message>,
    /// Beads of the layer in progress that are on their way already.
    sent: usize,
}

impl Feed {
    /// Takes a look over; it only copies what is new.
    pub fn add(&mut self, g: &Growth) {
        let from = self.sent.min(g.beads.len());
        let (layer, loose, nozzle) = (g.layer, g.loose.to_vec(), g.nozzle);
        let message = if g.complete {
            self.sent = 0;
            Message::Layer { layer, beads: g.beads.to_vec(), loose, nozzle }
        } else {
            self.sent = g.beads.len();
            Message::Part { layer, beads: g.beads[from..].to_vec(), loose, nozzle }
        };
        let _ = self.to.send(message); // nobody watches any more
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.to.send(Message::End);
    }
}

/// A stretch of both buffers: first and count.
#[derive(Clone, Copy, Debug)]
struct Place {
    nodes: [u32; 2],
    beads: [u32; 2],
}

/// A group in its place.
#[derive(Clone, Copy)]
struct Item {
    id: u64,
    root: GpuNode,
    min: [f32; 3],
    max: [f32; 3],
    place: Place,
}

/// A change of the picture.
struct Event {
    show: Vec<Item>,
    gone: Vec<u64>,
    /// How much of the pace it takes: 0 for what does not show.
    weight: f32,
    layer: usize,
    new_layer: bool,
}

/// What the thread that builds and the window share.
struct Shared {
    scene: Scene,
    /// The buffers have moved: the window has to take the new scene.
    moved: bool,
    waiting: VecDeque<Event>,
    freed: Vec<Place>,
    closed: bool,
}

/// Free stretches of a buffer, by place.
#[derive(Debug)]
struct Space {
    size: u32,
    free: Vec<[u32; 2]>,
}

impl Space {
    fn new(from: u32, size: u32) -> Self {
        Space { size, free: vec![[from, size - from]] }
    }

    fn take(&mut self, n: u32) -> Option<u32> {
        let i = self.free.iter().position(|f| f[1] >= n)?;
        let at = self.free[i][0];
        self.free[i] = [at + n, self.free[i][1] - n];
        if self.free[i][1] == 0 {
            self.free.remove(i);
        }
        Some(at)
    }

    fn give(&mut self, [at, n]: [u32; 2]) {
        if n == 0 {
            return;
        }
        let i = self.free.partition_point(|f| f[0] < at);
        self.free.insert(i, [at, n]);
        if self.free.get(i + 1).is_some_and(|f| f[0] == at + n) {
            self.free[i][1] += self.free.remove(i + 1)[1];
        }
        if i > 0 && self.free[i - 1][0] + self.free[i - 1][1] == at {
            self.free[i - 1][1] += self.free.remove(i)[1];
        }
    }

    fn grow(&mut self, size: u32) {
        let from = self.size;
        self.size = size;
        self.give([from, size - from]);
    }
}

/// The thread that builds.
struct Builder {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shared: Arc<Mutex<Shared>>,
    pool: Arc<rayon::ThreadPool>,
    back: Sender<Message>,
    /// Turns the print about this point, by radians.
    turn: ([f32; 2], f32),
    layers: usize,
    nodes: (Space, wgpu::Buffer),
    beads: (Space, wgpu::Buffer),
    next: u64,
    /// Looks at the layer in progress, and the plastic that moves and the nozzle.
    parts: Vec<u64>,
    loose: Vec<u64>,
    /// Finished layers that are not merged yet, per block of layers.
    single: BTreeMap<usize, (Vec<u64>, Vec<Vec<Bead>>)>,
    /// It does not fit this GPU: the picture stays as it is.
    full: bool,
}

fn storage(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
}

impl Builder {
    fn turned(&self, beads: Vec<Bead>) -> Vec<Bead> {
        let mut print = BeadPrint { beads, ..Default::default() };
        print.rotate_z(self.turn.0, self.turn.1);
        print.beads
    }

    fn run(mut self, from: &Receiver<Message>) {
        while let Ok(first) = from.recv() {
            let mut batch = vec![first];
            batch.extend(from.try_iter());
            // Where the whole layer has come already, looks at how it was laid are too late.
            let done: Vec<bool> = {
                let mut later = false;
                let mut done: Vec<bool> = batch
                    .iter()
                    .rev()
                    .map(|m| {
                        later |= matches!(m, Message::Layer { .. });
                        later && matches!(m, Message::Part { .. })
                    })
                    .collect();
                done.reverse();
                done
            };
            let work: Vec<Message> = batch.into_iter().zip(done).filter(|(_, done)| !done).map(|(m, _)| m).collect();
            let opts = BuildOptions::default();
            let pool = self.pool.clone();
            let build = || {
                work.into_par_iter()
                    .map(|m| match m {
                        Message::Part { layer, beads, loose, nozzle } => {
                            let (beads, loose) = (self.turned(beads), self.turned(with_nozzle(loose, nozzle, layer)));
                            let groups = (build_group(&beads, &opts), build_group(&loose, &opts));
                            (Message::Part { layer, beads: Vec::new(), loose: Vec::new(), nozzle }, groups.0, groups.1)
                        }
                        Message::Layer { layer, beads, loose, nozzle } => {
                            let (beads, loose) = (self.turned(beads), self.turned(with_nozzle(loose, nozzle, layer)));
                            let groups = (build_group(&beads, &opts), build_group(&loose, &opts));
                            (Message::Layer { layer, beads, loose: Vec::new(), nozzle }, groups.0, groups.1)
                        }
                        other => (other, Group::default(), Group::default()),
                    })
                    .collect::<Vec<(Message, Group, Group)>>()
            };
            let built = pool.install(build);
            for (message, group, loose) in built {
                if matches!(message, Message::End) {
                    self.close();
                    return;
                }
                self.take(message, &group, &loose);
            }
        }
        self.close();
    }

    fn close(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.closed = true;
        }
    }

    fn take(&mut self, message: Message, group: &Group, loose: &Group) {
        let (event, merge) = match message {
            Message::Part { layer, .. } => {
                let (Some(part), Some(moves)) = (self.put(group), self.put(loose)) else { return };
                self.parts.extend(part.iter().map(|i| i.id));
                let gone = std::mem::replace(&mut self.loose, moves.iter().map(|i| i.id).collect());
                (Event { show: part.into_iter().chain(moves).collect(), gone, weight: 1.0, layer, new_layer: false }, None)
            }
            Message::Layer { layer, beads, .. } => {
                let (Some(whole), Some(moves)) = (self.put(group), self.put(loose)) else { return };
                let mut gone = std::mem::take(&mut self.parts);
                // What its parts showed already needs no time of its own.
                let weight = if gone.is_empty() { 1.0 } else { 0.0 };
                gone.append(&mut self.loose);
                self.loose = moves.iter().map(|i| i.id).collect();
                let step = BuildOptions::default().group_layers.max(1) as usize;
                let block = self.single.entry(layer / step).or_default();
                block.0.extend(whole.iter().map(|i| i.id));
                block.1.push(beads);
                let due = block.1.len() >= step.min(self.layers.saturating_sub(layer / step * step)).max(2);
                let merge = due.then(|| self.single.remove(&(layer / step))).flatten();
                let event = Event { show: whole.into_iter().chain(moves).collect(), gone, weight, layer, new_layer: true };
                (event, merge.map(|m| (layer, m)))
            }
            Message::Merged { gone, layer, group } => {
                let Some(all) = self.put(&group) else { return };
                (Event { show: all.into_iter().collect(), gone, weight: 0.0, layer, new_layer: false }, None)
            }
            Message::End => return,
        };
        if let Ok(mut s) = self.shared.lock() {
            s.waiting.push_back(event);
        }
        if let Some((layer, (gone, beads))) = merge {
            let back = self.back.clone();
            self.pool.spawn(move || {
                let group = build_group(&beads.concat(), &BuildOptions::default());
                let _ = back.send(Message::Merged { gone, layer, group });
            });
        }
    }

    /// Puts a group into the buffers: `Some(None)` for an empty one, `None` when there is no room on this GPU.
    fn put(&mut self, group: &Group) -> Option<Option<Item>> {
        if group.nodes.is_empty() {
            return Some(None);
        }
        if let Ok(mut s) = self.shared.lock() {
            for p in s.freed.drain(..) {
                self.nodes.0.give(p.nodes);
                self.beads.0.give(p.beads);
            }
        }
        let (n, b) = (group.nodes.len() as u32 - 1, group.beads.len() as u32);
        let (node_at, bead_at) = (self.room(true, n)?, self.room(false, b)?);
        let (root, rest) = group.placed(node_at, bead_at);
        self.queue.write_buffer(&self.nodes.1, u64::from(node_at) * size_of::<GpuNode>() as u64, bytemuck::cast_slice(&rest));
        self.queue.write_buffer(&self.beads.1, u64::from(bead_at) * size_of::<GpuBead>() as u64, bytemuck::cast_slice(&group.beads));
        self.next += 1;
        Some(Some(Item { id: self.next, root, min: group.min, max: group.max, place: Place { nodes: [node_at, n], beads: [bead_at, b] } }))
    }

    /// Finds `n` places in the buffer of nodes or beads, which grows when it has to.
    fn room(&mut self, nodes: bool, n: u32) -> Option<u32> {
        if self.full {
            return None;
        }
        let each = if nodes { size_of::<GpuNode>() } else { size_of::<GpuBead>() } as u64;
        let (space, buffer) = if nodes { &mut self.nodes } else { &mut self.beads };
        if n == 0 {
            return Some(0);
        }
        if let Some(at) = space.take(n) {
            return Some(at);
        }
        let most = self.device.limits().max_storage_buffer_binding_size.min(self.device.limits().max_buffer_size) / each;
        let size = (u64::from(space.size) * 2).max(u64::from(space.size + n)).min(most);
        if size < u64::from(space.size + n) {
            log::warn!("the growing print does not fit this GPU; its picture stands still until it is done");
            self.full = true;
            return None;
        }
        let new = storage(&self.device, if nodes { "ll live nodes" } else { "ll live beads" }, size * each);
        let mut copy = self.device.create_command_encoder(&Default::default());
        copy.copy_buffer_to_buffer(buffer, 0, &new, 0, u64::from(space.size) * each);
        self.queue.submit([copy.finish()]);
        *buffer = new;
        space.grow(size as u32);
        let at = space.take(n);
        if let Ok(mut s) = self.shared.lock() {
            s.scene = s.scene.with_bead_buffers(&self.device, &self.nodes.1, &self.beads.1);
            s.moved = true;
        }
        at
    }
}

/// The nozzle as beads, with what hangs on it: a flat tip, a cone and a block, in the grey of the last filament slot.
fn with_nozzle(mut loose: Vec<Bead>, [x, y, z]: [f32; 3], layer: usize) -> Vec<Bead> {
    const SHAPE: [[f32; 2]; 9] = [[0.02, 1.0], [0.3, 1.5], [0.6, 2.1], [0.9, 2.7], [1.2, 3.3], [1.5, 3.9], [1.8, 4.5], [2.1, 5.1], [2.4, 5.6]];
    for [up, wide] in SHAPE {
        let at = [x, y, z + up + 0.15];
        loose.push(Bead {
            a: at,
            b: [x + 1e-3, y, at[2]],
            width: [wide; 2],
            height: [0.34; 2],
            joint: [0.0; 2],
            layer: layer as u16,
            filament: 15,
            feature: Feature::Other as u8,
            flags: 0,
            gloss: 200,
        });
    }
    loose
}

/// What [`Live::tick`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    /// The picture changed.
    pub changed: bool,
    /// [`Live::scene`] is another one than before.
    pub moved: bool,
    /// New layers in this picture.
    pub layers: usize,
    /// The newest layer that shows.
    pub layer: Option<usize>,
    /// Everything is shown, and nothing comes any more.
    pub done: bool,
}

/// The growing print, as the window has it.
pub struct Live {
    shared: Arc<Mutex<Shared>>,
    scene: Scene,
    shown: Vec<Item>,
    layer: Option<usize>,
    last: Instant,
    /// Pieces per second, and what of it is saved up.
    pace: f32,
    credit: f32,
    /// The pace since the print is done.
    last_pace: Option<f32>,
}

impl Live {
    /// Begins with `empty`, a scene of beads without any. `turn`: the print is turned about this point, by radians.
    /// `None` when `empty` shows no beads.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, empty: &Scene, layers: usize, turn: ([f32; 2], f32)) -> Option<(Live, Feed)> {
        let nodes = storage(device, "ll live nodes", u64::from(NODES) * size_of::<GpuNode>() as u64);
        let beads = storage(device, "ll live beads", u64::from(BEADS) * size_of::<GpuBead>() as u64);
        queue.write_buffer(&nodes, 0, bytemuck::cast_slice(&top_tree(&[]).0));
        if !empty.0.beads || empty.is_assembly() {
            return None;
        }
        let scene = empty.with_bead_buffers(device, &nodes, &beads);
        let shared = Shared { scene: scene.clone(), moved: false, waiting: VecDeque::new(), freed: Vec::new(), closed: false };
        let shared = Arc::new(Mutex::new(shared));
        let pool = rayon::ThreadPoolBuilder::new().num_threads(BUILDERS).thread_name(|i| format!("live {i}")).build().ok()?;
        let (to, from) = channel();
        let builder = Builder {
            device: device.clone(),
            queue: queue.clone(),
            shared: shared.clone(),
            pool: Arc::new(pool),
            back: to.clone(),
            turn,
            layers,
            nodes: (Space::new(TOP, NODES), nodes),
            beads: (Space::new(0, BEADS), beads),
            next: 0,
            parts: Vec::new(),
            loose: Vec::new(),
            single: BTreeMap::new(),
            full: false,
        };
        std::thread::spawn(move || builder.run(&from));
        let live = Live { shared, scene, shown: Vec::new(), layer: None, last: Instant::now(), pace: 0.0, credit: 0.0, last_pace: None };
        Some((live, Feed { to, sent: 0 }))
    }

    /// The scene to draw. Its beads change in place.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Brings the picture up to date; call it before every picture.
    pub fn tick(&mut self, queue: &wgpu::Queue) -> Tick {
        let passed = self.last.elapsed().as_secs_f32().min(0.25);
        self.last = Instant::now();
        let mut out = Tick { layer: self.layer, ..Default::default() };
        let Ok(mut shared) = self.shared.lock() else { return Tick { done: true, ..out } };
        if std::mem::take(&mut shared.moved) {
            self.scene = shared.scene.clone();
            (out.moved, out.changed) = (true, true);
        }
        let waits: f32 = shared.waiting.iter().map(|e| e.weight).sum();
        let least = if waits <= 0.0 { 0.0 } else { LEAST };
        self.pace += (waits / LAG - self.pace) * (passed / FOLLOWS).min(1.0);
        if shared.closed {
            // An even pace to the end, which gets everything on the screen in time.
            self.pace = *self.last_pace.get_or_insert((waits / REST).max(LAST));
        }
        self.pace = self.pace.max(least);
        self.credit = (self.credit + self.pace * passed).min(if shared.closed { f32::INFINITY } else { MOST });
        let mut gone: Vec<Place> = Vec::new();
        while let Some(e) = shared.waiting.front() {
            if e.weight > self.credit || self.shown.len() + e.show.len() > GROUPS {
                break;
            }
            self.credit -= e.weight;
            let Some(e) = shared.waiting.pop_front() else { break };
            self.shown.retain(|i| {
                let stays = !e.gone.contains(&i.id);
                if !stays {
                    gone.push(i.place);
                }
                stays
            });
            self.shown.extend(e.show);
            out.changed = true;
            out.layers += usize::from(e.new_layer);
            out.layer = Some(e.layer);
        }
        if waits <= 0.0 {
            self.credit = 0.0;
        }
        if out.changed {
            self.layer = out.layer;
            let roots: Vec<_> = self.shown.iter().map(|i| (i.root, i.min, i.max)).collect();
            queue.write_buffer(self.scene.bead_nodes(), 0, bytemuck::cast_slice(&top_tree(&roots).0));
            self.scene.grow();
        }
        // From here on nothing points to these places, so they may be written again.
        shared.freed.extend(gone);
        out.done = shared.closed && shared.waiting.is_empty();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_is_used_again_and_grows() {
        let mut s = Space::new(10, 100);
        let (a, b, c) = (s.take(30), s.take(30), s.take(30));
        assert_eq!((a, b, c, s.take(1)), (Some(10), Some(40), Some(70), None));
        s.give([10, 30]);
        s.give([70, 30]);
        s.give([40, 30]);
        assert_eq!(s.free, [[10, 90]]);
        s.grow(200);
        assert_eq!(s.take(190), Some(10));
    }
}
