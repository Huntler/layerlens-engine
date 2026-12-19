//! Denoiser quality: renders a scene denoised at several sample counts and compares each to a converged
//! reference (high-spp, undenoised). Reports mean/max ΔE2000 and the fraction of pixels within a small tolerance.
//!
//! `denoise_quality [name] [--ref N] [--spp 1,8,32,64] [--adaptive] [--save DIR]`. Lower mean ΔE = better denoiser.
//! `--adaptive` applies adaptive sampling (PERFORMANCE.md item 4) to the measured stills; the reference stays
//! uniform. `--save` keeps every rendered image (reference and measured) as PNGs for inspection.
use std::time::Instant;

use layerlens_gcode as gcode;
use layerlens_optics as optics;
use layerlens_render as render;
use layerlens_voxel as voxel;

const SIDE: u32 = 720;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1));
    let ref_spp: u32 = value("--ref").map_or(256, |v| v.parse().expect("num"));
    let spps: Vec<u32> = value("--spp").map_or("1,4,16,64".to_string(), |v| v.to_string()).split(',').filter_map(|s| s.trim().parse().ok()).collect();
    let adaptive = args.iter().any(|a| a == "--adaptive");
    let save = value("--save").map(std::path::PathBuf::from);
    let name = args.first().filter(|a| !a.starts_with("--")).map_or("benchy", String::as_str);

    let (device, queue) = render::headless_device().expect("gpu");
    let file = match name {
        "fox" => "multi-color-big.gcode.3mf",
        "cube" => "cube-simple.gcode.3mf",
        _ => "benchy-medium.gcode.3mf",
    };
    let path = format!("{}/../../demo_assets/{file}", env!("CARGO_MANIFEST_DIR"));
    let paths = gcode::read_path(path, &Default::default(), &(), &gcode::Cancel::new()).expect("read");
    let lib = optics::Library::builtin();
    let filaments: Vec<_> = paths.tools.iter().map(|t| lib.resolve(t.color.unwrap_or([240, 240, 240]), None)).collect();
    let volume = voxel::build(&paths, voxel::Resolution::Standard, &render::budget(&device), &(), &gcode::Cancel::new()).expect("voxels");
    let scene = render::Scene::new(&device, &queue, &volume, &filaments, render::Setting::studio());
    let cam = render::Camera::hero(&scene);
    let light = render::Light::default();

    let still = |spp: u32, denoise: bool| {
        let t = Instant::now();
        // The reference stays uniform; adaptive sampling applies to the measured stills only.
        let img =
            render::still(&device, &queue, &scene, &cam, &light, [SIDE; 2], render::Still { samples: spp, denoise, adaptive: adaptive && denoise })
                .expect("render");
        (t.elapsed().as_secs_f64() * 1000.0, img)
    };

    let (_, reference) = still(ref_spp, false);
    if let Some(dir) = &save {
        std::fs::create_dir_all(dir).expect("folder");
        reference.save_png(dir.join(format!("{name}-ref{ref_spp}.png"))).expect("save");
    }
    let lab = |p: &[u8]| optics::linear_to_lab(optics::srgb8_to_linear([p[0], p[1], p[2]]));
    println!("{name} {SIDE}x{SIDE}, reference {ref_spp} spp undenoised");

    for spp in spps {
        let (ms, img) = still(spp, true);
        if let Some(dir) = &save {
            img.save_png(dir.join(format!("{name}-{spp}spp{}.png", if adaptive { "-adaptive" } else { "" }))).expect("save");
        }
        let mut sum = 0.0f64;
        let mut max = 0.0f32;
        let mut within = 0u32;
        let pairs = || img.pixels.chunks(4).zip(reference.pixels.chunks(4));
        let n = pairs().count() as f64;
        for (a, b) in pairs() {
            let d = optics::delta_e2000(lab(a), lab(b)) as f64;
            sum += d;
            max = max.max(d as f32);
            if d < 1.0 {
                within += 1;
            }
        }
        println!("  denoised {spp:4} spp: mean ΔE {:6.3}  max {:5.1}  within-1.0 {:5.1} %  ({ms:6.0} ms)", sum / n, max, 100.0 * within as f64 / n,);
    }
}
