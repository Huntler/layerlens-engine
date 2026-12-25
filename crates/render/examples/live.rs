//! Replays the live view of a simulation without a window, and says how evenly it grows: `live <file> [WxH]`.
//! `TURN=1` turns the camera all the time, `CANCEL=<s>` stops the run after so many seconds, `SHOTS=<folder>` saves a few
//! pictures on the way.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use layerlens_beads::Bvh;
use layerlens_gcode::{Cancel, HeaderFilaments, Options, Toolpaths, read_path};
use layerlens_optics::{Filament, Library};
use layerlens_render as render;
use layerlens_render::live::{Growth, Live};
use layerlens_simulate::{Laying, config::SimConfig, simulate_live};
use layerlens_voxel as voxel;

/// The largest value and the one below which 95 % are.
fn high(mut v: Vec<f64>) -> [f64; 2] {
    v.sort_by(f64::total_cmp);
    [v.last().copied().unwrap_or(0.0), v.get(v.len() * 95 / 100).copied().unwrap_or(0.0)]
}

/// Runs the simulation and gives its time, and the time of the last beads.
fn run(paths: &Toolpaths, cancel: &Cancel, show: &mut dyn FnMut(Laying)) -> f64 {
    let start = Instant::now();
    let _ = simulate_live(paths, &SimConfig::default(), &(), cancel, show);
    start.elapsed().as_secs_f64()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let size: Vec<u32> = args.get(1).map_or(vec![1280, 800], |s| s.split('x').filter_map(|x| x.parse().ok()).collect());
    let var = |name: &str| std::env::var(name).ok();
    let paths = read_path(&args[0], &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("read the print");
    let (device, queue) = render::headless_device().expect("a GPU");
    let library = Library::builtin();
    let filaments: Vec<Filament> = paths.header_filaments(&library);
    let volume = voxel::build(&paths, voxel::Resolution::Draft, &render::budget(&device), &(), &Cancel::new()).expect("voxels");
    let empty = render::Scene::with_beads(&device, &queue, volume.into(), &Bvh::default(), &filaments, render::Setting::studio());
    let alone = if var("CANCEL").is_none() && var("ALONE").is_some() { run(&paths, &Cancel::new(), &mut |_| ()) } else { f64::NAN };

    let (mut live, mut feed) = Live::new(&device, &queue, &empty, paths.layers.len(), ([0.0; 2], 0.0)).expect("a scene of beads");
    let (cancel, over) = (Cancel::new(), AtomicBool::new(false));
    let mut view = render::Viewport::new(&device, [size[0], size[1]]);
    let mut camera = render::Camera::hero(&empty);
    let light = render::Light::default();
    let (mut pictures, mut gaps, mut layers, mut frames) = (0usize, Vec::new(), Vec::new(), Vec::new());
    let mut stopped = None;
    let start = Instant::now();
    let spent = std::thread::scope(|scope| {
        let work = scope.spawn(|| {
            let mut last = Instant::now();
            let show = &mut |l: Laying| {
                if last.elapsed().as_secs_f64() > 0.2 {
                    println!(
                        "the simulation shows nothing for {:.0} ms until {:.1} s, layer {}, complete {}",
                        last.elapsed().as_secs_f64() * 1e3,
                        start.elapsed().as_secs_f64(),
                        l.layer,
                        l.complete
                    );
                }
                last = Instant::now();
                feed.add(&Growth { layer: l.layer, beads: l.beads, loose: l.loose, complete: l.complete, nozzle: l.nozzle });
            };
            let time = run(&paths, &cancel, show);
            drop(feed);
            over.store(true, Ordering::Relaxed);
            time
        });
        let (mut changed, mut shots) = (Instant::now(), 0);
        loop {
            let frame = Instant::now();
            if let Some(after) = var("CANCEL").and_then(|s| s.parse::<f64>().ok())
                && stopped.is_none()
                && start.elapsed().as_secs_f64() > after
            {
                cancel.cancel();
                stopped = Some(Instant::now());
            }
            let tick = live.tick(&queue);
            if tick.changed {
                if changed.elapsed().as_secs_f64() > 0.25 {
                    println!(
                        "a gap of {:.0} ms at {:.1} s, layer {:?}",
                        changed.elapsed().as_secs_f64() * 1e3,
                        start.elapsed().as_secs_f64(),
                        tick.layer
                    );
                }
                gaps.push(changed.elapsed().as_secs_f64() * 1e3);
                layers.push(tick.layers as f64);
                changed = Instant::now();
                pictures += 1;
                if let Some(folder) = var("SHOTS")
                    && tick.layer.is_some_and(|l| l * 8 / paths.layers.len() >= shots)
                {
                    let opts = render::Still { samples: 16, denoise: true, adaptive: false };
                    let picture = render::still(&device, &queue, live.scene(), &camera, &light, [480, 480], opts).expect("a picture");
                    picture.save_png(format!("{folder}/live-{shots}.png")).expect("save");
                    shots += 1;
                }
            }
            if var("TURN").is_some() {
                camera.yaw += 0.01;
            }
            let moving = var("TURN").is_some();
            view.draw(&device, &queue, live.scene(), &camera, &light, render::Quality::Interactive { moving });
            device.poll(render::wgpu::PollType::wait_indefinitely()).ok();
            frames.push(frame.elapsed().as_secs_f64() * 1e3);
            if tick.done || stopped.is_some() && over.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_micros(16_600).saturating_sub(frame.elapsed()));
        }
        if let Some(s) = stopped {
            println!("stopped after {:.0} ms", s.elapsed().as_secs_f64() * 1e3);
        }
        work.join().expect("the simulation")
    });
    let all = start.elapsed().as_secs_f64();
    let gaps_at_start = gaps.remove(0);
    let ([most, most95], [gap, gap95], [slow, slow95]) = (high(layers), high(gaps), high(frames));
    println!("{pictures} pictures of {} layers in {all:.1} s; simulated in {spent:.2} s, alone {alone:.2} s", paths.layers.len());
    println!("new layers per picture: at most {most}, 95 % {most95}");
    let first = gaps_at_start;
    println!("ms until the first plastic shows: {first:.0}");
    println!("ms without a change: at most {gap:.0}, 95 % {gap95:.0}");
    println!("ms per picture: at most {slow:.0}, 95 % {slow95:.0}");
}
