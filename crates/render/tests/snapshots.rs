//! Small renders at 16 spp, compared with the pictures in `snapshots/` by ΔE2000. They skip with a message when no
//! GPU is available. The pictures were rendered on one GPU; the tolerance is for drivers and compilers, not for changes
//! of the look. After an intended change write them again with `LAYERLENS_UPDATE_SNAPSHOTS=1`, and look at them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use layerlens_beads as beads;
use layerlens_gcode::{self as gcode, Cancel, HeaderFilaments, synth};
use layerlens_optics::{self as optics, Library};
use layerlens_render::{self as render, Camera, Light, Scene, Setting, wgpu};
use layerlens_simulate::{
    self as simulate,
    config::{Method, SimConfig},
};
use layerlens_voxel::{self as voxel, Resolution};

const SIZE: [u32; 2] = [256, 192];
/// The limits: the mean and the 95th percentile of ΔE.
const MEAN_DE: f32 = 1.0;
const P95_DE: f32 = 3.0;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Gpu {
    fn new() -> Option<Gpu> {
        let (device, queue) = render::headless_device().map_err(|e| eprintln!("skipping GPU test: {e}")).ok()?;
        Some(Gpu { device, queue })
    }

    fn volume(&self, paths: &gcode::Toolpaths) -> voxel::Volume {
        voxel::build(paths, Resolution::Standard, &render::budget(&self.device), &(), &Cancel::new()).expect("voxels")
    }

    fn scene(&self, g: &str, setting: Setting) -> Scene {
        let paths = gcode::read_bytes(g.as_bytes(), &Default::default(), &(), &Cancel::new()).expect("parse");
        let filaments = paths.header_filaments(&Library::builtin());
        Scene::new(&self.device, &self.queue, &self.volume(&paths), &filaments, setting)
    }

    /// Renders the scene and holds it against `snapshots/<name>.png`.
    fn compare(&self, name: &str, scene: &Scene, camera: Camera) {
        assert!(scene.setting_error().is_none(), "{:?}", scene.setting_error());
        let still = render::Still { samples: 16, denoise: true, adaptive: false };
        let image = render::still(&self.device, &self.queue, scene, &camera, &Light::default(), SIZE, still).expect("render");
        check(name, &image);
    }
}

fn lab(p: &[u8]) -> [f32; 3] {
    optics::linear_to_lab(optics::srgb8_to_linear([p[0], p[1], p[2]]))
}

fn save(path: &Path, rgb: Vec<u8>) {
    image::RgbImage::from_raw(SIZE[0], SIZE[1], rgb).expect("size").save(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

fn check(name: &str, image: &render::Image) {
    let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots").join(format!("{name}.png"));
    let rgb: Vec<u8> = image.pixels.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    if std::env::var_os("LAYERLENS_UPDATE_SNAPSHOTS").is_some_and(|v| v == "1") {
        save(&stored, rgb);
        eprintln!("{name}: written to {}", stored.display());
        return;
    }
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let new = out.join(format!("{name}.new.png"));
    let want = match image::open(&stored) {
        Ok(i) => i.to_rgb8(),
        Err(e) => {
            save(&new, rgb);
            panic!("{name}: no snapshot at {} ({e}); the picture of this run is {}", stored.display(), new.display());
        }
    };
    assert_eq!([want.width(), want.height()], SIZE, "{name}: size of {}", stored.display());
    let de: Vec<f32> = want.pixels().zip(rgb.chunks(3)).map(|(a, b)| optics::delta_e2000(lab(&a.0), lab(b))).collect();
    let mean = de.iter().sum::<f32>() / de.len() as f32;
    let mut sorted = de.clone();
    sorted.sort_by(f32::total_cmp);
    let p95 = sorted[sorted.len() * 95 / 100];
    eprintln!("{name}: mean ΔE {mean:.3}, 95th percentile {p95:.3}");
    if mean < MEAN_DE && p95 < P95_DE {
        return;
    }
    save(&new, rgb);
    // Black where equal, white from ΔE 10.
    let diff = out.join(format!("{name}.diff.png"));
    save(&diff, de.iter().flat_map(|d| [(d * 25.5).min(255.0) as u8; 3]).collect());
    panic!(
        "{name}: mean ΔE {mean:.3} (< {MEAN_DE}), 95th percentile {p95:.3} (< {P95_DE}) against {}; the picture of this run is {}, the difference {}",
        stored.display(),
        new.display(),
        diff.display()
    );
}

#[test]
fn studio() {
    let Some(gpu) = Gpu::new() else { return };
    let scene = gpu.scene(&synth::cylinder(16.0, 6.0, [100.0, 100.0]), Setting::studio());
    gpu.compare("studio", &scene, Camera::hero(&scene));
}

#[test]
fn bed() {
    let Some(gpu) = Gpu::new() else { return };
    let mut catalog = render::Catalog::builtin();
    let errors = catalog.load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/bed_scene"));
    assert!(errors.is_empty(), "{errors:?}");
    let scene = gpu.scene(&synth::cylinder(16.0, 3.0, [100.0, 100.0]), Setting::new(catalog.get("bed").expect("bed")));
    gpu.compare("bed", &scene, Camera::hero(&scene));
}

#[cfg(feature = "settings-book")]
#[test]
fn book() {
    let Some(gpu) = Gpu::new() else { return };
    let scene = gpu.scene(&synth::four_colour_fixture(), Setting::book());
    gpu.compare("book", &scene, Camera::hero(&scene));
}

/// Four filaments side by side, stepped in height so that the walls of each show.
#[test]
fn multi_colour() {
    let Some(gpu) = Gpu::new() else { return };
    let step = |i: usize, stack: Vec<u8>| {
        let x = 100.0 + 6.0 * i as f32;
        synth::Plateau { min: [x, 100.0], max: [x + 6.0, 112.0], stack }
    };
    let steps = [step(0, vec![0; 5]), step(1, vec![1; 10]), step(2, vec![2; 15]), step(3, [vec![0; 10], vec![3; 10]].concat())];
    let g = synth::plateaus(&["#F2F0EA", "#0A2989", "#C12E1F", "#F4EE2A"], &steps, 0.2);
    let scene = gpu.scene(&g, Setting::studio());
    gpu.compare("multi_colour", &scene, Camera::hero(&scene));
}

/// The beads of the simulation instead of the voxels.
#[test]
fn bead_simulation() {
    let Some(gpu) = Gpu::new() else { return };
    // Two small blocks, one filled in two colours; the fan is on, as a slicer would have it (the synthetic print sets none).
    let block = |x: f32, stack: Vec<u8>| synth::Plateau { min: [x, 100.0], max: [x + 9.0, 112.0], stack };
    let blocks = [block(100.0, vec![0; 15]), block(113.0, [vec![0; 5], vec![1; 5]].concat())];
    let g = format!("M106 S255\n{}", synth::plateaus(&["#F2F0EA", "#C12E1F"], &blocks, 0.2));
    let options = gcode::Options { motion_log: true, ..Default::default() };
    let paths = gcode::read_bytes(g.as_bytes(), &options, &(), &Cancel::new()).expect("parse");
    let print = simulate::simulate(&paths, &SimConfig { method: Method::Process, ..Default::default() }, &(), &Cancel::new()).expect("simulate");
    let bvh = beads::build(&print, &Default::default(), &Cancel::new()).expect("tree");
    let filaments = paths.header_filaments(&Library::builtin());
    let scene = Scene::with_beads(&gpu.device, &gpu.queue, Arc::new(gpu.volume(&paths)), &bvh, &filaments, Setting::studio());
    gpu.compare("bead_simulation", &scene, Camera::hero(&scene));
}
