//! Runs a search with the command line of Bambu Studio as a flatpak, for trying out the optimizer without the app.
//!
//! `cargo run --release -p layerlens-optimize --example search -- PROJECT.3mf PLATE TRIES SMOOTH STRENGTH TIME SUPPORT [KEY,KEY...]`

use layerlens_gcode::Cancel;
use layerlens_optimize::{Event, Goals, Job, Project, Sliced, Slicer, optimize};

struct Flatpak(std::path::PathBuf);

impl Slicer for Flatpak {
    fn slice(&self, project: &[u8], plate: u32, _: &Cancel) -> Result<Sliced, String> {
        let dir = self.0.display().to_string();
        std::fs::write(self.0.join("in.3mf"), project).map_err(|e| e.to_string())?;
        let mut run = std::process::Command::new("flatpak");
        run.args(["run", &format!("--filesystem={dir}"), "com.bambulab.BambuStudio", "--datadir", &format!("{dir}/data")]);
        run.args(["--slice", &plate.to_string(), "--outputdir", &dir, "--export-3mf", "out.gcode.3mf", &format!("{dir}/in.3mf")]);
        let out = run.output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default().to_string());
        }
        Ok(Sliced { file: std::fs::read(self.0.join("out.gcode.3mf")).map_err(|e| e.to_string())?, time_s: None })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, or: f32| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(or);
    let project = Project::read(std::fs::read(&args[0]).expect("the file")).expect("a project");
    let mut job = Job { plate: number(1, 1.0) as u32, tries: number(2, 20.0) as u32, ..Default::default() };
    job.goals = Goals { smooth: number(3, 1.0), strength: number(4, 0.3), time: number(5, 0.3), support: number(6, 0.3) };
    if let Some(keys) = args.get(7) {
        job.keys = keys.split(',').map(String::from).collect();
    }
    let dir = std::env::temp_dir().join(format!("layerlens-search-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let start = std::time::Instant::now();
    let mut watch = |e: Event| match e {
        Event::Settings(s) => s.iter().for_each(|(s, v)| println!("{}: {} in {:?}", s.label, s.show(*v), s.range)),
        Event::Tried(t) => println!("{:5.0} s  cost {:+.3}  {:?}  {:.2?}", start.elapsed().as_secs_f32(), t.cost, t.values, t.measures),
        Event::Trying(..) => {}
        e => println!("{e:?}"),
    };
    let found = optimize(&project, &job, &Flatpak(dir.clone()), &mut watch, &Cancel::new());
    let _ = std::fs::remove_dir_all(&dir);
    let found = found.expect("finds");
    println!("before {:?}\nafter  {:?}", found.before, found.after);
    found.changes.iter().for_each(|c| println!("{}: {} -> {}", c.setting.label, c.setting.show(c.from), c.setting.show(c.to)));
}
