//! Stage-by-stage pipeline profiling: CPU stages (parse, voxelise, scene) and GPU stages (trace, denoise filter,
//! develop, readback), by timing `still` with different configurations.
//!
//! `profile [name filter] [--runs N]`. Run with `LAYERLENS_DEBUG=faces` to isolate the primary trace (no bounces,
//! NEE or shadow rays); with `LAYERLENS_DEBUG=normals` for primary trace + normals only.
use std::time::Instant;

use layerlens_gcode as gcode;
use layerlens_optics as optics;
use layerlens_render as render;
use layerlens_voxel as voxel;

const SIDE: u32 = 1080;

fn median(mut ms: Vec<f64>) -> f64 {
    ms.sort_by(f64::total_cmp);
    ms[ms.len() / 2]
}

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let v = f();
    (t.elapsed().as_secs_f64() * 1000.0, v)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let number = |flag: &str, default: u32| value(flag).map_or(default, |v| v.parse().expect("a number"));
    let filter = args.first().filter(|a| !a.starts_with("--")).map_or("", String::as_str);
    let runs = number("--runs", 3).max(1);

    let (device, queue) = render::headless_device().expect("gpu");
    println!("{} | LAYERLENS_DEBUG={:?} | {}x{}", device.adapter_info().name, std::env::var("LAYERLENS_DEBUG"), SIDE, SIDE);

    let cases: [(&str, &str); 3] = [("benchy", "benchy-medium.gcode.3mf"), ("fox", "multi-color-big.gcode.3mf"), ("cube", "cube-simple.gcode.3mf")];
    for (name, file) in cases.into_iter().filter(|c| c.0.contains(filter)) {
        let path = format!("{}/../../demo_assets/{file}", env!("CARGO_MANIFEST_DIR"));
        // The fox may not be shared, so the repository has no copy.
        if !std::path::Path::new(&path).exists() {
            println!("skipping {name}: no {file}");
            continue;
        }
        let (t_parse, paths) = timed(|| gcode::read_path(&path, &Default::default(), &(), &gcode::Cancel::new()).expect("read"));
        let (t_voxel, volume) =
            timed(|| voxel::build(&paths, voxel::Resolution::Standard, &render::budget(&device), &(), &gcode::Cancel::new()).expect("voxels"));
        let lib = optics::Library::builtin();
        let filaments: Vec<_> = paths.tools.iter().map(|t| lib.resolve(t.color.unwrap_or([240, 240, 240]), None)).collect();
        let setting = render::Setting::studio();
        let camera = render::Camera::hero_for(&setting.def);
        let (t_scene, scene) = timed(|| render::Scene::new(&device, &queue, &volume, &filaments, setting));
        let light = render::Light::default();

        // Trace + develop + readback, no denoise.
        let raw = |spp: u32| {
            let (ms, img) = timed(|| {
                render::still(&device, &queue, &scene, &camera, &light, [SIDE; 2], render::Still { samples: spp, denoise: false, adaptive: false })
                    .expect("render")
            });
            (ms, img)
        };
        let den = |spp: u32| {
            let (ms, img) = timed(|| {
                render::still(&device, &queue, &scene, &camera, &light, [SIDE; 2], render::Still { samples: spp, denoise: true, adaptive: false })
                    .expect("render")
            });
            (ms, img)
        };

        // Warm-up (shader compile, clocks).
        let _ = raw(4);
        let _ = den(4);

        // Interleave raw and denoised so thermal drift hits both equally.
        let mut raws = Vec::new();
        let mut dens = Vec::new();
        if std::env::var("LAYERLENS_SEQ").is_ok() {
            // Print each 64-spp run in order to expose thermal/sequence effects.
            for i in 0..(runs * 2) {
                let which = if i % 2 == 0 { "raw" } else { "den" };
                let ms = if i % 2 == 0 { raw(64).0 } else { den(64).0 };
                println!("  seq {which} #{i}: {ms:.1} ms");
                if i % 2 == 0 {
                    raws.push(ms);
                } else {
                    dens.push(ms);
                }
            }
        } else {
            for _ in 0..runs {
                raws.push(raw(64).0);
                dens.push(den(64).0);
            }
        }
        let (m64, d64) = (median(raws), median(dens));
        let m1 = median((0..runs).map(|_| raw(1).0).collect());
        let d1 = median((0..runs).map(|_| den(1).0).collect());

        println!(
            "{name:8} parse {t_parse:7.1} ms  voxel {t_voxel:7.1} ms  scene {t_scene:6.1} ms\n\
            {name:8} raw   1 spp {m1:8.1} ms   64 spp {m64:8.1} ms   |  denoise 1 spp {d1:8.1} ms   64 spp {d64:8.1} ms\n\
            {name:8} filter cost: {:.1} ms (64 spp) / {:.1} ms (1 spp)   per-sample trace: {:.2} ms   fixed: {:.1} ms",
            d64 - m64,
            d1 - m1,
            (m64 - m1) / 63.0,
            m1 - (m64 - m1) / 63.0,
        );
    }
}
