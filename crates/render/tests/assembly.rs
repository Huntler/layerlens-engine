//! Printed parts put together. The tests skip with a message when no GPU is available.

use std::sync::Arc;

use layerlens_beads::{self as beads, Part, Placement};
use layerlens_gcode::{self as gcode, Bounds, Cancel, HeaderFilaments, synth};
use layerlens_optics::Library;
use layerlens_render::{self as render, Camera, ColorBy, Light, Quality, Scene, Setting, View, Viewport};
use layerlens_voxel::{self as voxel, Resolution};

/// Upright: the print's y points up, its z towards −y.
const UPRIGHT: Placement = Placement([[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 0.0], [0.0, 1.0, 0.0, 0.0]]);

struct Stage {
    device: render::wgpu::Device,
    queue: render::wgpu::Queue,
    paths: gcode::Toolpaths,
    bvh: Arc<beads::Bvh>,
}

impl Stage {
    fn new() -> Option<Stage> {
        let (device, queue) = render::headless_device().map_err(|e| eprintln!("skipping GPU test: {e}")).ok()?;
        let g = synth::cylinder(20.0, 6.0, [30.0, 30.0]);
        let paths = gcode::read_bytes(g.as_bytes(), &Default::default(), &(), &Cancel::new()).expect("parse");
        let bvh = Arc::new(beads::build(&beads::nominal(&paths), &Default::default(), &Cancel::new()).expect("tree"));
        Some(Stage { device, queue, paths, bvh })
    }

    fn part(&self, placement: Placement) -> Part {
        Part { bvh: self.bvh.clone(), placement }
    }

    fn assembly(&self, parts: Vec<Part>, bounds: Bounds) -> Scene {
        let filaments = self.paths.header_filaments(&Library::builtin());
        let empty = Scene::assembly(&self.device, &self.queue, bounds, &filaments, Setting::studio());
        empty.with_parts(&self.device, parts).expect("fits")
    }

    fn picture(&self, scene: &Scene) -> render::Image {
        let opts = render::Still { samples: 16, denoise: false, adaptive: false };
        render::still(&self.device, &self.queue, scene, &Camera::hero(scene), &Light::default(), [96, 96], opts).expect("a picture")
    }

    /// The pick at the middle of the view.
    fn pick(&self, scene: &Scene, camera: Camera) -> Option<render::Hit> {
        let mut view = Viewport::new(&self.device, [96, 96]);
        view.draw(&self.device, &self.queue, scene, &camera, &Light::default(), Quality::Progressive);
        view.pick(scene, [48.0, 48.0])
    }
}

/// How many pixels differ clearly.
fn differing(a: &render::Image, b: &render::Image) -> usize {
    a.pixels.chunks(4).zip(b.pixels.chunks(4)).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 6)).count()
}

fn by_feature(scene: Scene) -> Scene {
    scene.set_view(View { color_by: ColorBy::Feature, ..Default::default() });
    scene
}

#[test]
fn a_part_in_place_looks_like_the_print() {
    let Some(s) = Stage::new() else { return };
    let volume = voxel::build(&s.paths, Resolution::Standard, &render::budget(&s.device), &(), &Cancel::new()).expect("voxels");
    let filaments = s.paths.header_filaments(&Library::builtin());
    let print = by_feature(Scene::with_beads(&s.device, &s.queue, Arc::new(volume), &s.bvh, &filaments, Setting::studio()));
    let want = s.picture(&print);
    let far = Placement::IDENTITY.moved([500.0, 0.0, 0.0]);
    // A second part far away: the first one must not depend on being alone, nor on being first.
    for parts in [vec![s.part(Placement::IDENTITY), s.part(far)], vec![s.part(far), s.part(Placement::IDENTITY)]] {
        let got = s.picture(&by_feature(s.assembly(parts, print.bounds())));
        let n = differing(&want, &got);
        assert!(n < 96 * 96 / 33, "{n} pixels differ");
    }
    assert!(print.with_parts(&s.device, Vec::new()).is_none(), "a print is no assembly");
}

/// An upright part shows its printed top to the front, and picking finds the bead there.
#[test]
fn the_beads_turn_with_their_part() {
    let Some(s) = Stage::new() else { return };
    let part = s.part(UPRIGHT);
    let bounds = part.bounds();
    let size = bounds.size();
    assert!(size[2] > 19.0 && size[1] < 7.0, "{size:?}");
    let scene = s.assembly(vec![part], bounds);
    let empty = s.assembly(Vec::new(), bounds);
    let n = differing(&s.picture(&scene), &s.picture(&empty));
    assert!(n > 900, "only {n} pixels show the part");
    // From the front one looks at the print's top.
    let hit = s.pick(&scene, Camera { yaw: 0.0, pitch: 0.0, ..Camera::hero(&scene) }).expect("a hit");
    assert_eq!(hit.part, Some(0));
    let p = UPRIGHT.inverse().apply(hit.world);
    let b = s.paths.model_bounds;
    assert!((p[2] - b.max[2]).abs() < 0.3 && (p[0] - 30.0).abs() < 1.0 && (p[1] - 30.0).abs() < 1.0, "{p:?}");
    assert_eq!(hit.layer as usize, s.paths.layers.len() - 1);
}

#[test]
fn the_nearer_part_is_picked() {
    let Some(s) = Stage::new() else { return };
    for (offset, first) in [(40.0, 0), (-40.0, 1)] {
        let parts = vec![s.part(UPRIGHT), s.part(UPRIGHT.moved([0.0, offset, 0.0]))];
        let bounds = parts[0].bounds().union(&parts[1].bounds());
        let scene = s.assembly(parts, bounds);
        let hit = s.pick(&scene, Camera { yaw: 0.0, pitch: 0.0, ..Camera::hero(&scene) }).expect("a hit");
        assert_eq!(hit.part, Some(first));
    }
}

/// Marks of an inspection show as colours, a section takes away what is in front of it, and a close frame comes near.
#[test]
fn an_inspection_marks_cuts_and_comes_close() {
    let Some(s) = Stage::new() else { return };
    let mut print = beads::nominal(&s.paths);
    print.beads.iter_mut().for_each(|b| b.mark(3));
    let bvh = Arc::new(beads::build(&print, &Default::default(), &Cancel::new()).expect("tree"));
    let part = Part { bvh, placement: Placement::IDENTITY };
    let bounds = part.bounds();
    let scene = s.assembly(vec![part], bounds);
    let red = |scene: &Scene| s.picture(scene).pixels.chunks(4).filter(|p| p[0] > 90 && p[1] < p[0] / 3).count();
    assert_eq!(red(&scene), 0);
    let marked = View { color_by: ColorBy::Findings, ..Default::default() };
    scene.set_view(marked);
    let whole = red(&scene);
    assert!(whole > 800, "{whole} red pixels");

    // Cut through the middle, the front half taken away: the pick lands on the cut face.
    // Not quite level: a level ray would slip through between two layers.
    let front = Camera { yaw: 0.0, pitch: 0.05, ..Camera::hero(&scene) };
    let outside = s.pick(&scene, front).expect("a hit").world;
    let y = bounds.center()[1];
    scene.set_view(View { section: Some([0.0, -1.0, 0.0, -y]), ..marked });
    let inside = s.pick(&scene, front).expect("a hit").world;
    assert!(outside[1] < y - 9.0 && inside[1] > y - 0.01 && inside[1] < y + 9.0, "{outside:?} {inside:?}");
    assert!(red(&scene) > 400);
    // All of it cut away.
    scene.set_view(View { section: Some([0.0, 0.0, 1.0, -1.0]), ..marked });
    assert_eq!(red(&scene), 0);
    assert!(s.pick(&scene, front).is_none());

    // Close to the edge at the right the part fills one half of the picture.
    let edge = [bounds.max[0], y, bounds.center()[2]];
    let spot = Bounds { min: edge.map(|v| v - 1.0), max: edge.map(|v| v + 1.0) };
    scene.set_view(View { frame: Some(spot), ..marked });
    let mut view = Viewport::new(&s.device, [96, 96]);
    view.draw(&s.device, &s.queue, &scene, &front, &Light::default(), Quality::Progressive);
    let at = view.last_frame().and_then(|f| f.project(edge)).expect("in front");
    assert!((at[0] - 48.0).abs() < 1.0 && (at[1] - 48.0).abs() < 1.0, "{at:?}");
    assert!(view.pick(&scene, [40.0, 48.0]).is_some() && view.pick(&scene, [70.0, 48.0]).is_none());
}
