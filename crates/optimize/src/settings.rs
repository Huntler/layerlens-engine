//! The slicer settings that are tried, and how they are read from and written to a Bambu Studio project (`.3mf`).

use std::io::{Cursor, Read, Write};

use serde_json::{Map, Value};

/// Where a project keeps its settings, and where those of single objects are.
const CONFIG: &str = "Metadata/project_settings.config";
const OBJECTS: &str = "Metadata/model_settings.config";

/// What a setting may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    /// A number, in steps.
    Number {
        /// Smallest value.
        min: f64,
        /// Largest value.
        max: f64,
        /// Finer than this is not tried.
        step: f64,
    },
    /// One of these: how the slicer writes it, and how a person reads it.
    Choice(&'static [[&'static str; 2]]),
}

/// Whom a setting belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    /// The print. A list has one value per kind of nozzle: they change in the same proportion.
    Process,
    /// Every filament has its own.
    Filament,
}

/// A slicer setting that can be tried.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    /// The slicer's name for it.
    pub key: &'static str,
    /// Its name for people.
    pub label: &'static str,
    /// The unit of its value.
    pub unit: &'static str,
    /// What it may be.
    pub range: Range,
    owner: Owner,
}

const fn number(key: &'static str, label: &'static str, unit: &'static str, [min, max, step]: [f64; 3], owner: Owner) -> Setting {
    Setting { key, label, unit, range: Range::Number { min, max, step }, owner }
}

/// All settings that can be tried.
pub static SETTINGS: [Setting; 10] = [
    number("outer_wall_speed", "Outer wall speed", "mm/s", [25.0, 250.0, 1.0], Owner::Process),
    number("inner_wall_speed", "Inner wall speed", "mm/s", [30.0, 350.0, 1.0], Owner::Process),
    number("slow_down_layer_time", "Minimum layer time", "s", [2.0, 25.0, 1.0], Owner::Filament),
    Setting {
        key: "wall_sequence",
        label: "Order of walls",
        unit: "",
        range: Range::Choice(&[
            ["inner wall/outer wall", "Inner/outer"],
            ["outer wall/inner wall", "Outer/inner"],
            ["inner-outer-inner wall", "Inner/outer/inner"],
        ]),
        owner: Owner::Process,
    },
    number("small_perimeter_threshold", "Small perimeters up to", "mm radius", [0.0, 15.0, 0.5], Owner::Process),
    Setting {
        key: "seam_position",
        label: "Seam position",
        unit: "",
        range: Range::Choice(&[["aligned", "Aligned"], ["nearest", "Nearest"], ["back", "Back"], ["random", "Random"]]),
        owner: Owner::Process,
    },
    // As shares of the nozzle's width; see `Project::settings`.
    number("outer_wall_line_width", "Outer wall line width", "mm", [0.9, 1.4, 0.01], Owner::Process),
    number("inner_wall_line_width", "Inner wall line width", "mm", [0.95, 1.5, 0.01], Owner::Process),
    number("nozzle_temperature", "Nozzle temperature", "°C", [-20.0, 20.0, 1.0], Owner::Filament),
    number("fan_max_speed", "Part fan", "%", [20.0, 100.0, 5.0], Owner::Filament),
];

impl Setting {
    /// The setting the slicer calls `key`.
    pub fn find(key: &str) -> Option<&'static Setting> {
        SETTINGS.iter().find(|s| s.key == key)
    }

    /// A value the way a person reads it.
    pub fn show(&self, value: f64) -> String {
        match self.range {
            Range::Choice(names) => names.get(value as usize).map_or("?", |n| n[1]).to_string(),
            Range::Number { step, .. } if step < 0.1 => format!("{value:.2} {}", self.unit),
            Range::Number { step, .. } if step < 1.0 => format!("{value:.1} {}", self.unit),
            Range::Number { .. } => format!("{value:.0} {}", self.unit),
        }
    }

    /// The nearest value it can have.
    pub fn round(&self, value: f64) -> f64 {
        match self.range {
            Range::Choice(names) => value.round().clamp(0.0, (names.len() - 1) as f64),
            Range::Number { min, max, step } => ((value / step).round() * step * 1e6).round().clamp(min * 1e6, max * 1e6) / 1e6,
        }
    }
}

/// Why a project can't be used.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    /// No `.3mf`, or a broken one.
    #[error("not a project of Bambu Studio: {0}")]
    Archive(String),
    /// Only sliced G-code: nothing that could be sliced again.
    #[error("the file holds no model, only sliced G-code. Open a project that was saved with its model (in Bambu Studio: File, Save Project)")]
    NoModel,
}

/// A project of the slicer: the parts and all settings.
#[derive(Clone)]
pub struct Project {
    bytes: std::sync::Arc<Vec<u8>>,
    config: Map<String, Value>,
    /// The settings of single objects, as text.
    objects: String,
}

/// The single numbers or words of a setting, which is one or a list of them.
fn values(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// A number the way the slicer writes it: "200", "50%"; no number for "nil".
fn parse(text: &str) -> Option<f64> {
    text.trim().trim_end_matches('%').parse().ok()
}

fn write(value: f64) -> String {
    let text = format!("{value:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Project {
    /// Reads a `.3mf` with a model in it.
    pub fn read(bytes: Vec<u8>) -> Result<Project, ProjectError> {
        let bad = |e: &dyn std::fmt::Display| ProjectError::Archive(e.to_string());
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).map_err(|e| bad(&e))?;
        let mut text = |name: &str| -> Result<String, ProjectError> {
            let mut out = String::new();
            zip.by_name(name).map_err(|e| bad(&format!("{name}: {e}")))?.read_to_string(&mut out).map_err(|e| bad(&e))?;
            Ok(out)
        };
        let config = text(CONFIG)?;
        let objects = text(OBJECTS).unwrap_or_default();
        let Ok(Value::Object(config)) = serde_json::from_str(&config) else { return Err(bad(&"its settings can't be read")) };
        // The model itself is in files of its own, or in the main one.
        let has = |name: &str, what: &[u8]| {
            let mut own = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).ok()?;
            let mut data = Vec::new();
            own.by_name(name).ok()?.read_to_end(&mut data).ok()?;
            Some(data.windows(what.len()).any(|w| w == what))
        };
        let parts: Vec<String> = zip.file_names().filter(|n| n.starts_with("3D/Objects/") && n.ends_with(".model")).map(String::from).collect();
        if parts.is_empty() && has("3D/3dmodel.model", b"<triangle ") != Some(true) {
            return Err(ProjectError::NoModel);
        }
        Ok(Project { bytes: std::sync::Arc::new(bytes), config, objects })
    }

    /// The file as it was read.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// How many plates it has.
    pub fn plates(&self) -> u32 {
        self.objects.matches("<plate>").count().max(1) as u32
    }

    /// Diameter of the nozzle, mm.
    fn nozzle(&self) -> f64 {
        self.config.get("nozzle_diameter").and_then(|v| parse(values(v).first()?)).unwrap_or(0.4)
    }

    /// Where the values of a filament are in a list: every filament has the same number of them.
    fn own(&self, key: &str, tool: usize) -> Option<std::ops::Range<usize>> {
        let filaments = values(self.config.get("filament_settings_id")?).len().max(1);
        let all = values(self.config.get(key)?).len();
        let each = all / filaments;
        (each > 0 && all == each * filaments && tool < filaments).then(|| tool * each..(tool + 1) * each)
    }

    /// The first value of a setting for a print that is mostly of filament `tool`.
    fn first(&self, key: &str, owner: Owner, tool: usize) -> Option<&str> {
        let at = if owner == Owner::Filament { self.own(key, tool)?.start } else { 0 };
        values(self.config.get(key)?).get(at).copied()
    }

    /// The settings that can be tried on a print mostly of filament `tool`, within the limits of this printer and
    /// filament, each with its value now. What an object sets for itself is left out: changing it for all would do nothing.
    pub fn settings(&self, tool: usize) -> Vec<(Setting, f64)> {
        SETTINGS.iter().filter(|s| !self.objects.contains(&format!("key=\"{}\"", s.key))).filter_map(|s| self.setting(*s, tool)).collect()
    }

    fn setting(&self, mut s: Setting, tool: usize) -> Option<(Setting, f64)> {
        let text = self.first(s.key, s.owner, tool)?;
        let Range::Number { min, max, step } = &mut s.range else {
            let Range::Choice(names) = s.range else { return None };
            return names.iter().position(|n| n[0] == text).map(|i| (s, i as f64));
        };
        let mut now = parse(text)?;
        match s.key {
            "outer_wall_line_width" | "inner_wall_line_width" => {
                let nozzle = self.nozzle();
                (*min, *max) = (((*min * nozzle) / *step).round() * *step, ((*max * nozzle) / *step).round() * *step);
                if text.ends_with('%') {
                    now *= nozzle / 100.0;
                } else if now == 0.0 {
                    return None; // the slicer chooses
                }
            }
            "nozzle_temperature" => {
                let limit = |key: &str| parse(self.first(key, Owner::Filament, tool)?);
                (*min, *max) = (now + *min, now + *max);
                *min = limit("nozzle_temperature_range_low").map_or(*min, |l| min.max(l));
                *max = limit("nozzle_temperature_range_high").map_or(*max, |h| max.min(h));
            }
            _ => {}
        }
        // What is set now is always possible.
        (*min, *max) = (min.min(now), max.max(now));
        Some((s, now))
    }

    /// The project with other settings: `changes` names them with their new values, for a print mostly of filament `tool`.
    /// Sliced G-code is left out.
    pub fn with(&self, changes: &[(Setting, f64)], tool: usize) -> Result<Vec<u8>, ProjectError> {
        let mut config = self.config.clone();
        for (s, value) in changes {
            self.set(&mut config, s, *value, tool);
        }
        let bad = |e: &dyn std::fmt::Display| ProjectError::Archive(e.to_string());
        let mut from = zip::ZipArchive::new(Cursor::new(self.bytes.as_slice())).map_err(|e| bad(&e))?;
        let mut to = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(self.bytes.len())));
        for i in 0..from.len() {
            let file = from.by_index_raw(i).map_err(|e| bad(&e))?;
            if file.name().ends_with(".gcode") || file.name().ends_with(".gcode.md5") {
                continue;
            }
            if file.name() == CONFIG {
                to.start_file(CONFIG, zip::write::SimpleFileOptions::default()).map_err(|e| bad(&e))?;
                let text = serde_json::to_vec_pretty(&config).map_err(|e| bad(&e))?;
                to.write_all(&text).map_err(|e| bad(&e))?;
            } else {
                to.raw_copy_file(file).map_err(|e| bad(&e))?;
            }
        }
        Ok(to.finish().map_err(|e| bad(&e))?.into_inner())
    }

    fn set(&self, config: &mut Map<String, Value>, s: &Setting, value: f64, tool: usize) {
        if let Range::Choice(names) = s.range {
            if let Some(name) = names.get(value as usize) {
                put(config, s.key, 0..1, &|_| Some(name[0].to_string()));
                differs(config, s.key, None);
            }
            return;
        }
        if s.owner == Owner::Process {
            // The other nozzles go along in proportion.
            let first = self.first(s.key, s.owner, tool).and_then(parse).unwrap_or(0.0);
            put(config, s.key, 0..usize::MAX, &|i| {
                let old = parse(values(self.config.get(s.key)?).get(i)?)?;
                Some(write(if first > 0.0 && i > 0 { old * value / first } else { value }))
            });
            differs(config, s.key, None);
            return;
        }
        // All filaments of the same kind, by as much as the main one.
        let kind = |t: usize| values(self.config.get("filament_type")?).get(t).copied();
        let filaments = self.config.get("filament_settings_id").map_or(0, |v| values(v).len());
        for t in (0..filaments).filter(|t| *t == tool || kind(*t) == kind(tool)) {
            let Some(own) = self.own(s.key, t) else { continue };
            let old = |key: &str, i: usize| parse(values(self.config.get(key)?).get(i)?);
            let now = self.first(s.key, s.owner, tool).and_then(parse).unwrap_or(value);
            put(config, s.key, own.clone(), &|i| Some(write(if s.key == "nozzle_temperature" { old(s.key, i)? + value - now } else { value })));
            differs(config, s.key, Some(t));
            if s.key == "fan_max_speed" {
                // The fan never turns faster on slow layers than on quick ones.
                put(config, "fan_min_speed", own, &|i| Some(write(old("fan_min_speed", i)?.min(value))));
                differs(config, "fan_min_speed", Some(t));
            }
        }
    }
}

/// Writes the values of `which` places of a setting, a list or a single one.
fn put(config: &mut Map<String, Value>, key: &str, which: std::ops::Range<usize>, value: &dyn Fn(usize) -> Option<String>) {
    match config.get_mut(key) {
        Some(Value::Array(a)) => {
            for (i, v) in a.iter_mut().enumerate().filter(|(i, _)| which.contains(i)) {
                if let Some(text) = value(i) {
                    // A percentage stays one.
                    let share = v.as_str().is_some_and(|s| s.ends_with('%'));
                    *v = Value::String(if share { text + "%" } else { text });
                }
            }
        }
        Some(v @ Value::String(_)) => {
            if let Some(text) = value(0) {
                *v = Value::String(text);
            }
        }
        _ => {}
    }
}

/// Tells the slicer that a setting is not the one of the preset any more; it would load the preset's otherwise. The list has the
/// print first, then every filament, then the printer. A project with nothing changed has no list.
fn differs(config: &mut Map<String, Value>, key: &str, filament: Option<usize>) {
    let filaments = config.get("filament_settings_id").map_or(1, |v| values(v).len());
    let lists = config.entry("different_settings_to_system").or_insert_with(|| Value::Array(Vec::new()));
    if !lists.is_array() {
        *lists = Value::Array(Vec::new());
    }
    let Value::Array(lists) = lists else { return };
    if lists.len() < filaments + 2 {
        lists.resize(filaments + 2, Value::String(String::new()));
    }
    let Some(Value::String(list)) = lists.get_mut(filament.map_or(0, |f| f + 1)) else { return };
    if !list.split(';').any(|k| k == key) {
        *list = if list.is_empty() { key.to_string() } else { format!("{list};{key}") };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small project with two PLA filaments and one TPU.
    pub fn project(config: &str, model: bool) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, text: &str| {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).expect("starts");
            zip.write_all(text.as_bytes()).expect("writes");
        };
        add(CONFIG, config);
        add(OBJECTS, r#"<config><object id="1"><metadata key="seam_position" value="back"/></object></config>"#);
        add("Metadata/plate_1.gcode", "G1 X1");
        add("3D/3dmodel.model", if model { "<model><triangle v1=\"0\"/></model>" } else { "<model/>" });
        zip.finish().expect("ends").into_inner()
    }

    pub const CONFIG_JSON: &str = r#"{
        "nozzle_diameter": ["0.4", "0.4"],
        "filament_settings_id": ["A", "B", "C"], "filament_type": ["PLA", "PLA", "TPU"],
        "outer_wall_speed": ["200", "500"], "inner_wall_speed": ["300", "600"],
        "wall_sequence": "inner wall/outer wall", "seam_position": "aligned",
        "outer_wall_line_width": "105%", "inner_wall_line_width": "0",
        "small_perimeter_threshold": ["0", "0"],
        "nozzle_temperature": ["220", "221", "210", "211", "230", "231"],
        "nozzle_temperature_range_low": ["190", "190", "200"], "nozzle_temperature_range_high": ["230", "230", "250"],
        "slow_down_layer_time": ["4", "6", "8"], "fan_max_speed": ["100", "100", "50"], "fan_min_speed": ["80", "50", "30"],
        "different_settings_to_system": ["layer_height", "", "", "", ""]
    }"#;

    fn config(bytes: &[u8]) -> Value {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
        assert!(zip.by_name("Metadata/plate_1.gcode").is_err(), "the old G-code is gone");
        assert!(zip.by_name("3D/3dmodel.model").is_ok());
        serde_json::from_reader(zip.by_name(CONFIG).expect("config")).expect("json")
    }

    #[test]
    fn settings_are_read_within_their_limits() {
        let p = Project::read(project(CONFIG_JSON, true)).expect("reads");
        let all = p.settings(0);
        let get = |key: &str| all.iter().find(|(s, _)| s.key == key);
        assert!(get("seam_position").is_none(), "the object has its own");
        assert!(get("inner_wall_line_width").is_none(), "automatic");
        assert_eq!(get("outer_wall_speed").expect("speed").1, 200.0);
        let (width, now) = get("outer_wall_line_width").expect("width");
        assert!((now - 0.42).abs() < 1e-9, "{now}");
        assert_eq!(width.show(*now), "0.42 mm");
        let (temp, now) = get("nozzle_temperature").expect("temperature");
        assert_eq!((*now, temp.range), (220.0, Range::Number { min: 200.0, max: 230.0, step: 1.0 }));
        assert_eq!(p.settings(2).iter().find(|(s, _)| s.key == "slow_down_layer_time").expect("time").1, 8.0);
        assert_eq!(p.plates(), 1);
        assert!(matches!(Project::read(project(CONFIG_JSON, false)), Err(ProjectError::NoModel)));
        assert!(matches!(Project::read(b"G1 X1".to_vec()), Err(ProjectError::Archive(_))));
    }

    #[test]
    fn changes_reach_the_right_values_and_nothing_else() {
        let p = Project::read(project(CONFIG_JSON, true)).expect("reads");
        let all = p.settings(0);
        let change = |key: &str, v: f64| (all.iter().find(|(s, _)| s.key == key).expect("known").0, v);
        let changes = [
            change("outer_wall_speed", 50.0),
            change("wall_sequence", 1.0),
            change("outer_wall_line_width", 0.5),
            change("nozzle_temperature", 210.0),
            change("fan_max_speed", 60.0),
        ];
        let new = config(&p.with(&changes, 0).expect("writes"));
        let old: Value = serde_json::from_str(CONFIG_JSON).expect("json");
        assert_eq!(new["outer_wall_speed"], serde_json::json!(["50", "125"]));
        assert_eq!(new["wall_sequence"], "outer wall/inner wall");
        assert_eq!(new["outer_wall_line_width"], "0.5");
        assert_eq!(new["nozzle_temperature"], serde_json::json!(["210", "211", "200", "201", "230", "231"]));
        assert_eq!((&new["fan_max_speed"], &new["fan_min_speed"]), (&serde_json::json!(["60", "60", "50"]), &serde_json::json!(["60", "50", "30"])));
        assert_eq!((&new["slow_down_layer_time"], &new["inner_wall_speed"]), (&old["slow_down_layer_time"], &old["inner_wall_speed"]));
        assert_eq!(new["different_settings_to_system"][0], "layer_height;outer_wall_speed;wall_sequence;outer_wall_line_width");
        assert_eq!(new["different_settings_to_system"][1], "nozzle_temperature;fan_max_speed;fan_min_speed");
        assert_eq!(new["different_settings_to_system"][3], "");
    }

    #[test]
    fn a_project_without_changes_gets_the_list_of_changes() {
        let mut fresh: Value = serde_json::from_str(CONFIG_JSON).expect("json");
        fresh.as_object_mut().expect("map").remove("different_settings_to_system");
        let p = Project::read(project(&fresh.to_string(), true)).expect("reads");
        let all = p.settings(0);
        let change = |key: &str, v: f64| (all.iter().find(|(s, _)| s.key == key).expect("known").0, v);
        let new = config(&p.with(&[change("outer_wall_speed", 50.0), change("nozzle_temperature", 210.0)], 0).expect("writes"));
        // The print, three filaments (two of the same kind) and the printer.
        let lists = serde_json::json!(["outer_wall_speed", "nozzle_temperature", "nozzle_temperature", "", ""]);
        assert_eq!(new["different_settings_to_system"], lists);
    }
}
