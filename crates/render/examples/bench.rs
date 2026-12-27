//! Fixed benchmark scenes from both apps: `bench [name filter] [--runs N] [--spp N] [--adaptive] [--beads]
//! [--group N] [--save DIR] [--compare DIR]`.
//!
//! Times a 1440² still and quick preview frames for each scene and prints the medians. `--save` keeps the stills as
//! reference images, `--compare` reports how far they are from saved ones. `--beads` traces extruded beads instead of
//! voxels (`--group N` sets the layers per BVH group); the saved file names stay the same. Run it on an idle GPU.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use layerlens_beads as beads;
use layerlens_gcode as gcode;
use layerlens_heightgrid::{HeightGrid, toolpaths};
use layerlens_optics as optics;
use layerlens_render as render;
use layerlens_voxel as voxel;
use render::wgpu;

const SIDE: u32 = 1440;

/// Toolpaths, filaments, voxel size and scene.
type Print = (gcode::Toolpaths, Vec<optics::Filament>, voxel::Resolution, render::Setting);

/// The large multicolour print. Its licence does not allow to share it, so the repository has no copy.
const FOX: &str = "multi-color-big.gcode.3mf";

fn demo(file: &str) -> String {
    format!("{}/../../demo_assets/{file}", env!("CARGO_MANIFEST_DIR"))
}

/// LayerLens: a sliced file in the studio.
fn sliced(file: &str) -> Print {
    let path = demo(file);
    let paths = gcode::read_path(path, &Default::default(), &(), &gcode::Cancel::new()).expect("read");
    let lib = optics::Library::builtin();
    let filaments = paths.tools.iter().map(|t| lib.resolve(t.color.unwrap_or([240, 240, 240]), None)).collect();
    (paths, filaments, voxel::Resolution::Standard, render::Setting::studio())
}

/// ReliefMark: a 50 × 150 mm bookmark with a frame, a tassel hole and a photo-like relief, set up as in its preview.
fn bookmark() -> Print {
    let (nx, ny, cell) = (200usize, 600usize, 0.25f32);
    let height = |i: usize, j: usize| -> u16 {
        let (x, y) = ((i as f32 + 0.5) * cell, (j as f32 + 0.5) * cell);
        let q = [(x - 25.0).abs() - 22.0, (y - 75.0).abs() - 72.0];
        let outline = 3.0 - q[0].max(0.0).hypot(q[1].max(0.0)) - q[0].max(q[1]).min(0.0);
        if outline.min((x - 25.0).hypot(y - 8.0) - 2.5) <= 0.0 {
            return 0;
        }
        if outline < 1.5 {
            return 16;
        }
        let waves = (x * 0.45).sin() * (y * 0.25).cos() + 0.5 * (x * 1.3 + y * 0.9).sin();
        let grain = (i * 7919 + j * 104_729) % 13 % 2;
        6 + ((waves + 1.5) * 3.0) as u16 + grain as u16
    };
    let layers: Vec<u16> = (0..nx * ny).map(|n| height(n % nx, n / nx)).collect();
    let grid = HeightGrid { size: [nx, ny], cell: [cell; 2], layer_mm: 0.08, layers: &layers, swaps: &[8, 10, 12], nozzle_mm: 0.4 };
    let filaments = [[40, 40, 45], [110, 80, 60], [200, 160, 120], [245, 240, 230]].map(|c| optics::Filament::from_color("PLA", c));
    let mut setting = render::Setting::book();
    let mut def = (*setting.def).clone();
    def.manifest.camera.frame_min = None;
    setting.def = def.into();
    setting.options_mut().imperfections = 0.0;
    setting.options_mut().line_relief = 3.0;
    (toolpaths(&grid), filaments.to_vec(), voxel::Resolution::Custom(cell / 2.0), setting)
}

/// The same scene tracing the beads of `paths`: the tree, the upload, and one line of numbers for the report.
fn bead_scene(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    volume: voxel::Volume,
    paths: &gcode::Toolpaths,
    filaments: &[optics::Filament],
    setting: render::Setting,
    group: u32,
) -> (render::Scene, String) {
    let t = Instant::now();
    let print = beads::nominal(paths);
    let opts = beads::BuildOptions { group_layers: group, ..Default::default() };
    let bvh = beads::build(&print, &opts, &gcode::Cancel::new()).expect("bead tree");
    let build_ms = t.elapsed().as_secs_f64() * 1000.0;
    // The volume stays in the scene for translucency; the beads move into it.
    let scene = render::Scene::with_beads(device, queue, Arc::new(volume), &bvh, filaments, setting);
    let mb = ((bvh.beads.len() * std::mem::size_of::<beads::GpuBead>() + bvh.nodes.len() * std::mem::size_of::<beads::GpuNode>()) as f64) / 1e6;
    (scene, format!("{} beads, {} nodes, {mb:.1} MB, build {build_ms:.0} ms", print.beads.len(), bvh.nodes.len()))
}

fn median(mut ms: Vec<f64>) -> f64 {
    ms.sort_by(f64::total_cmp);
    ms[ms.len() / 2]
}

fn timed(f: impl FnOnce()) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let number = |flag: &str, default: u32| value(flag).map_or(default, |v| v.parse().expect("a number"));
    let filter = args.first().filter(|a| !a.starts_with("--")).map_or("", String::as_str);
    let (runs, spp) = (number("--runs", 5).max(1), number("--spp", 64));
    let adaptive = args.iter().any(|a| a == "--adaptive");
    let (save, compare) = (value("--save").map(PathBuf::from), value("--compare").map(PathBuf::from));
    let with_beads = args.iter().any(|a| a == "--beads");
    let group = number("--group", beads::BuildOptions::default().group_layers).max(1);

    let (device, queue) = render::headless_device().expect("gpu");
    let info = device.adapter_info();
    println!(
        "{} ({:?}), {SIDE}x{SIDE}, {spp} samples{}, median of {runs}{}",
        info.name,
        info.backend,
        if adaptive { ", adaptive" } else { "" },
        if with_beads { format!(", beads in groups of {group} layers") } else { String::new() }
    );
    let close = render::Camera { yaw: 0.3, pitch: 0.8, zoom: 2.5, pan: [0.0, 0.0] };
    type Case<'a> = (&'a str, &'a dyn Fn() -> Print, Option<render::Camera>);
    let cam = |yaw, pitch, zoom| Some(render::Camera { yaw, pitch, zoom, pan: [0.0, 0.0] });
    let cases: [Case; 10] = [
        ("layerlens-benchy", &|| sliced("benchy-medium.gcode.3mf"), None),
        ("layerlens-benchy-wall", &|| sliced("benchy-medium.gcode.3mf"), cam(0.3, 0.15, 9.0)),
        ("layerlens-benchy-top", &|| sliced("benchy-medium.gcode.3mf"), cam(0.3, 1.2, 6.0)),
        ("layerlens-cube", &|| sliced("cube-simple.gcode.3mf"), None),
        ("layerlens-cube-grazing", &|| sliced("cube-simple.gcode.3mf"), cam(0.6, 0.12, 5.0)),
        ("layerlens-cube-corner", &|| sliced("cube-simple.gcode.3mf"), cam(0.785, 0.5, 5.0)),
        ("layerlens-fox", &|| sliced(FOX), None),
        ("layerlens-fox-close", &|| sliced(FOX), Some(render::Camera { zoom: 5.0, ..close })),
        ("reliefmark-default", &bookmark, None),
        ("reliefmark-close", &bookmark, Some(close)),
    ];
    let fox = std::path::Path::new(&demo(FOX)).exists();
    for (name, print, camera) in cases.into_iter().filter(|c| c.0.contains(filter) && (fox || !c.0.contains("fox"))) {
        let (paths, filaments, resolution, setting) = print();
        let volume = voxel::build(&paths, resolution, &render::budget(&device), &(), &gcode::Cancel::new()).expect("voxels");
        let hero = render::Camera::hero_for(&setting.def);
        let (scene, size) = if with_beads {
            bead_scene(&device, &queue, volume, &paths, &filaments, setting, group)
        } else {
            (render::Scene::new(&device, &queue, &volume, &filaments, setting), String::new())
        };
        let (camera, light) = (camera.unwrap_or(hero), render::Light::default());
        let still = |samples| {
            render::still(&device, &queue, &scene, &camera, &light, [SIDE; 2], render::Still { samples, denoise: true, adaptive }).expect("render")
        };
        // The first picture compiles the shaders and wakes the GPU up.
        still(16);
        let mut image = None;
        let still_ms = median((0..runs).map(|_| timed(|| image = Some(still(spp)))).collect());

        let mut viewport = render::Viewport::new(&device, [SIDE; 2]);
        let quick = (0..runs * 10).map(|i| {
            let moved = render::Camera { yaw: camera.yaw + i as f32 * 0.01, ..camera };
            timed(|| {
                viewport.draw(&device, &queue, &scene, &moved, &light, render::Quality::Interactive { moving: true });
                device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            })
        });
        println!("{name:20} still {still_ms:7.0} ms   quick frame {:5.2} ms   {size}", median(quick.collect()));

        let image = image.expect("at least one run");
        let file = format!("{name}.png");
        if let Some(dir) = &save {
            std::fs::create_dir_all(dir).expect("folder");
            image.save_png(dir.join(&file)).expect("save");
        }
        if let Some(dir) = &compare {
            difference(&image, &image::open(dir.join(&file)).expect("reference image").to_rgba8());
        }
    }
}

fn difference(new: &render::Image, old: &image::RgbaImage) {
    assert_eq!((new.width, new.height), old.dimensions(), "reference image size");
    let lab = |p: &[u8]| optics::linear_to_lab(optics::srgb8_to_linear([p[0], p[1], p[2]]));
    let pairs = || new.pixels.chunks(4).zip(old.chunks(4));
    let n = pairs().count() as f32;
    let same = pairs().filter(|(a, b)| a == b).count() as f32;
    let (sum, max) = pairs().map(|(a, b)| optics::delta_e2000(lab(a), lab(b))).fold((0f32, 0f32), |(s, m), d| (s + d, m.max(d)));
    // The mean shift of each channel shows a bias that noise would hide.
    let shift = [0, 1, 2].map(|c| pairs().map(|(a, b)| f64::from(a[c]) - f64::from(b[c])).sum::<f64>() / f64::from(n));
    println!("{:20} identical {:.2} %, mean ΔE {:.3}, max {max:.1}, mean shift {shift:.3?}", "", 100.0 * same / n, sum / n);
}
