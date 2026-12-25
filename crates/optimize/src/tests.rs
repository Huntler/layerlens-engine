//! The whole search with a slicer that only walls: it writes a tube with the speed and the width it is told.

use std::io::{Cursor, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// Prints a square tube with one wall. Fast walls ring, slow ones take time.
struct Walls(AtomicUsize);

impl Slicer for Walls {
    fn slice(&self, project: &[u8], plate: u32, _: &Cancel) -> Result<Sliced, String> {
        let n = self.0.fetch_add(1, Ordering::Relaxed);
        let mut zip = zip::ZipArchive::new(Cursor::new(project)).map_err(|e| e.to_string())?;
        let mut text = String::new();
        zip.by_name("Metadata/project_settings.config").map_err(|e| e.to_string())?.read_to_string(&mut text).map_err(|e| e.to_string())?;
        let config: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let number = |v: &serde_json::Value| v.as_str().and_then(|s| s.trim_end_matches('%').parse::<f64>().ok()).unwrap_or(0.0);
        let speed = number(&config["outer_wall_speed"][0]);
        if n == 4 {
            return Err("this one can't be sliced".into());
        }
        let (side, layers) = (20.0, 40);
        let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\nM204 S10000\n");
        for l in 1..=layers {
            let z = f64::from(l) * 0.2;
            g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Outer wall\n;WIDTH:0.42\nG1 Z{z:.1} F3000\nG1 X100 Y100 F12000\n");
            for (x, y) in [(side, 0.0), (side, side), (0.0, side), (0.0, 0.0)] {
                g += &format!("G1 X{} Y{} E{:.4} F{:.0}\n", 100.0 + x, 100.0 + y, side * 0.0332, speed * 60.0);
            }
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(format!("Metadata/plate_{plate}.gcode"), zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        zip.write_all(g.as_bytes()).map_err(|e| e.to_string())?;
        let file = zip.finish().map_err(|e| e.to_string())?.into_inner();
        Ok(Sliced { file, time_s: Some((f64::from(layers) * 4.0 * side / speed) as f32) })
    }
}

fn job(goals: Goals) -> Job {
    let keys = ["outer_wall_speed", "wall_sequence"].map(String::from).to_vec();
    Job { goals, keys, tries: 9, seeds: 1, ..Default::default() }
}

fn run(job: &Job) -> Found {
    let project = Project::read(settings::tests::project(settings::tests::CONFIG_JSON, true)).expect("a project");
    let (mut tried, mut trying) = (0, 0);
    let mut watch = |e: Event| match e {
        Event::Tried(_) => tried += 1,
        Event::Trying(k, of) => {
            assert!(k <= of, "{k} of {of}");
            trying += 1;
        }
        _ => {}
    };
    let found = optimize(&project, job, &Walls(AtomicUsize::new(0)), &mut watch, &Cancel::new()).expect("finds");
    assert!(tried == 9 && trying > 9, "{tried} {trying}");
    found
}

#[test]
fn it_slows_down_for_smooth_walls_and_not_for_a_short_print() {
    let smooth = run(&job(Goals { smooth: 1.0, strength: 0.0, time: 0.0, support: 0.0 }));
    let speed = |f: &Found| f.changes.iter().find(|c| c.setting.key == "outer_wall_speed").map_or(200.0, |c| c.to);
    println!("smooth: {:?} -> {:?} with {:?}", smooth.before, smooth.after, smooth.changes);
    assert!(speed(&smooth) < 150.0, "{}", speed(&smooth));
    assert!(smooth.after.uneven < 0.95 * smooth.before.uneven, "{:?} {:?}", smooth.before, smooth.after);
    // The order of the walls does nothing here, so it stays.
    assert!(smooth.changes.iter().all(|c| c.setting.key != "wall_sequence"), "{:?}", smooth.changes);
    assert_eq!(smooth.trials.iter().filter(|t| t.measures.is_none()).count(), 1, "one version was refused");
    let fast = run(&job(Goals { smooth: 0.0, strength: 0.0, time: 1.0, support: 0.0 }));
    assert!(speed(&fast) >= 200.0, "{}", speed(&fast));
}

#[test]
fn the_same_search_twice_is_the_same() {
    let job = job(Goals::default());
    let (a, b) = (run(&job), run(&job));
    assert_eq!(a.trials, b.trials);
    assert_eq!(a.changes, b.changes);
}

#[test]
fn a_large_print_is_cut_and_stays_a_print() {
    let sliced =
        slice(&Walls(AtomicUsize::new(0)), &settings::tests::project(settings::tests::CONFIG_JSON, true), 1, &Cancel::new()).expect("slices");
    assert_eq!(lower(&sliced.paths, 1.0), None);
    assert_eq!(lower(&sliced.paths, 0.01), Some(20));
    let layers = lower(&sliced.paths, 0.6).expect("cut");
    assert_eq!(layers, 24);
    let low = cut(&sliced.paths, Some(sliced.paths.layers[layers - 1].z_top));
    assert_eq!(low.layers.len(), layers);
    let motion = low.motion.as_ref().expect("a log");
    assert_eq!(motion.segment_moves.len(), layers);
    assert_eq!(motion.segment_moves.iter().flatten().max().map(|m| *m as usize + 1), Some(motion.moves.len()));
    assert!((low.bounds.max[2] - 4.8).abs() < 0.11, "{:?}", low.bounds);
    measure(&low, &SimConfig::default(), 1, Whole::default(), &Cancel::new()).expect("simulates");
}

#[test]
fn it_stops_when_told_and_says_what_is_missing() {
    let project = Project::read(settings::tests::project(settings::tests::CONFIG_JSON, true)).expect("a project");
    let cancel = Cancel::new();
    let mut stop = |e: Event| {
        if matches!(e, Event::Tried(_)) {
            cancel.cancel();
        }
    };
    let slicer = Walls(AtomicUsize::new(0));
    assert!(matches!(optimize(&project, &job(Goals::default()), &slicer, &mut stop, &cancel), Err(Error::Cancelled)));
    assert!(slicer.0.load(Ordering::Relaxed) <= 2);
    let none = Job { keys: vec!["seam_position".into()], ..Default::default() };
    assert!(matches!(optimize(&project, &none, &slicer, &mut |_| (), &Cancel::new()), Err(Error::NoSettings)));
}

/// Prints a block with a shelf at its top that reaches out over nothing, and the supports it is told to.
#[derive(Default)]
struct Shelf {
    /// How many versions had painted supports with paint, and without.
    painted: AtomicUsize,
    unpainted: AtomicUsize,
}

impl Slicer for Shelf {
    fn slice(&self, project: &[u8], plate: u32, _: &Cancel) -> Result<Sliced, String> {
        let mut zip = zip::ZipArchive::new(Cursor::new(project)).map_err(|e| e.to_string())?;
        let mut text = |name: &str| {
            let mut out = String::new();
            zip.by_name(name).map_err(|e| e.to_string())?.read_to_string(&mut out).map_err(|e| e.to_string())?;
            Ok::<_, String>(out)
        };
        let config: serde_json::Value = serde_json::from_str(&text("Metadata/project_settings.config")?).map_err(|e| e.to_string())?;
        let on = config["enable_support"] == "1";
        let manual = on && config["support_type"].as_str().is_some_and(|t| t.ends_with("(manual)"));
        let paint = text("3D/3dmodel.model")?.contains("paint_supports");
        if manual {
            if paint { &self.painted } else { &self.unpainted }.fetch_add(1, Ordering::Relaxed);
        }
        let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\nM104 S220\nM106 S255\nM204 S10000\n");
        let line = |a: [f64; 2], b: [f64; 2]| {
            let long = (b[0] - a[0]).hypot(b[1] - a[1]);
            format!("G1 X{} Y{} F12000\nG1 X{} Y{} E{:.4} F3000\n", 100.0 + a[0], 100.0 + a[1], 100.0 + b[0], 100.0 + b[1], long * 0.0315)
        };
        for l in 1..=40 {
            let z = f64::from(l) * 0.2;
            let far = if l > 30 { 22.0 } else { 10.0 };
            g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Internal solid infill\n;WIDTH:0.42\nG1 Z{z:.1} F3000\n");
            // Along y, so that every line of the shelf lies on nothing.
            (0..(far / 0.4) as usize).for_each(|k| g += &line([k as f64 * 0.4, 0.0], [k as f64 * 0.4, 10.0]));
            if on && (paint || !manual) && l < 30 {
                g += ";TYPE:Support\n;WIDTH:0.42\n";
                (0..17).for_each(|k| g += &line([10.6, f64::from(k) * 0.62], [22.0, f64::from(k) * 0.62]));
            }
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(format!("Metadata/plate_{plate}.gcode"), zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        zip.write_all(g.as_bytes()).map_err(|e| e.to_string())?;
        Ok(Sliced { file: zip.finish().map_err(|e| e.to_string())?.into_inner(), time_s: Some(if on { 1100.0 } else { 1000.0 }) })
    }
}

/// The project of [`Shelf`]: the parts stand where its lines are.
fn shelf() -> Project {
    use crate::paint::tests::{archive, boxes, main_model, on_plate};
    let mesh = boxes(&[[[-28.0, -28.0, 0.0], [-18.0, -18.0, 8.0]], [[-18.0, -28.0, 6.0], [-6.0, -18.0, 8.0]]]);
    let main = main_model(&format!("<object id=\"1\">{mesh}</object>"), "objectid=\"1\"", 128.0);
    let files = [
        ("3D/3dmodel.model", main.as_str()),
        ("Metadata/model_settings.config", &on_plate(1, "normal_part")),
        ("Metadata/project_settings.config", settings::tests::CONFIG_JSON),
    ];
    Project::read(archive(&files)).expect("a project")
}

#[test]
fn it_adds_supports_where_the_print_fails() {
    let keys = [SUPPORTS, "support_top_z_distance"].map(String::from).to_vec();
    let job = Job { keys, tries: 7, seeds: 1, ..Default::default() };
    let slicer = Shelf::default();
    let mut scouted = 0;
    let mut watch = |e: Event| scouted += usize::from(e == Event::Scouting);
    let found = optimize(&shelf(), &job, &slicer, &mut watch, &Cancel::new()).expect("finds");
    println!("{:?} -> {:?} with {:?}", found.before, found.after, found.changes);
    let kind = found.changes.iter().find(|c| c.setting.key == SUPPORTS).expect("supports");
    assert_ne!(Supports::of(kind.to), Supports::Off);
    assert!(found.after.support > 0.0 && found.after.cost(&found.before, &job.goals) < -0.1);
    assert_eq!(scouted, 1);
    assert!(slicer.painted.load(Ordering::Relaxed) > 0 && slicer.unpainted.load(Ordering::Relaxed) == 0);
    // Without supports their distance changes nothing.
    assert!(found.trials.iter().all(|t| t.values[0] > 0.0 || t.values[1] == 0.2), "{:?}", found.trials);
}

#[test]
fn a_print_that_holds_gets_no_supports() {
    let project = Project::read(settings::tests::project(settings::tests::CONFIG_JSON, true)).expect("a project");
    let job =
        Job { keys: [SUPPORTS, "support_top_z_distance", "outer_wall_speed"].map(String::from).to_vec(), tries: 3, seeds: 1, ..Default::default() };
    let slicer = Walls(AtomicUsize::new(0));
    let found = optimize(&project, &job, &slicer, &mut |_| (), &Cancel::new()).expect("finds");
    assert_eq!(found.settings.iter().map(|(s, _)| s.key).collect::<Vec<_>>(), ["outer_wall_speed"]);
    // Parameters of supports that there are none of are nothing to try.
    let none = Job { keys: vec!["support_top_z_distance".into()], ..job };
    assert!(matches!(optimize(&project, &none, &slicer, &mut |_| (), &Cancel::new()), Err(Error::NoSettings)));
}

#[test]
fn the_cut_reaches_above_what_needs_support() {
    let sliced =
        slice(&Walls(AtomicUsize::new(0)), &settings::tests::project(settings::tests::CONFIG_JSON, true), 1, &Cancel::new()).expect("slices");
    assert_eq!(reaching(&sliced.paths, 20, None), Some(20));
    assert_eq!(reaching(&sliced.paths, 20, Some(1.0)), Some(20));
    let layers = reaching(&sliced.paths, 20, Some(4.1)).expect("cut");
    assert!((sliced.paths.layers[layers - 1].z_top - 6.2).abs() < 0.01, "{layers}");
    assert_eq!(reaching(&sliced.paths, 20, Some(7.0)), None);
}
