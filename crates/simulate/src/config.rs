//! The configuration of a run: the printer, the materials and one switch per effect. It reads and writes JSON,
//! repairs what it does not understand and says what it changed, so a hand-written config still gives a picture.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use layerlens_toolpath::Header;

use crate::materials::{MaterialOverride, MaterialProps};
use crate::params::{self, Choice, Parameter};
use crate::{Error, materials};

/// How the toolhead reaches a point, which decides how it rings: a bed that moves under a fixed gantry, a gantry that
/// moves with both motors on the frame, or three independent carriages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kinematics {
    /// One axis on the bed, the other on a moving gantry (Ender, Prusa).
    #[default]
    Bedslinger,
    /// Both motors hang on the frame (Bambu X1/X2/P1/P2/H2, Voron, K1).
    Corexy,
    /// One motor per axis (delta and industrial machines).
    Cartesian,
}

/// How the print is simulated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Move by move, in print order: every line reacts to what lies there already.
    #[default]
    Process,
    /// The effects one after the other, each over the whole print.
    Fast,
}

/// Which vibration filter the firmware runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShaperType {
    /// None: every vibration reaches the plastic.
    None,
    /// Zero vibration: cancels one resonance exactly.
    Zv,
    /// Modified zero vibration: cancels the resonance as ZV does, but tolerates a mistuned one better.
    #[default]
    Mzv,
}

/// One axis of the frame as a spring: where it rings and how fast that stops.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Axis {
    /// Resonance frequency in Hz.
    pub frequency_hz: f32,
    /// Damping ratio, 0.01 (rings for many waves) to 0.7 (hardly rings at all).
    pub damping: f32,
}

impl Default for Axis {
    fn default() -> Self {
        Self { frequency_hz: 45.0, damping: 0.1 }
    }
}

/// The firmware's vibration filter and how well it is tuned.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputShaper {
    /// The filter itself.
    #[serde(rename = "type")]
    pub kind: ShaperType,
    /// How far the real resonance sits from the tuned one, −0.5 to 0.5.
    pub mistuning: f32,
}

impl Default for InputShaper {
    fn default() -> Self {
        Self { kind: ShaperType::Mzv, mistuning: 0.05 }
    }
}

/// The machine: its resonances, its extruder's errors, its Z and its temperatures.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Printer {
    /// The kinematics, or `None` to guess it from the file's header.
    pub kinematics: Option<Kinematics>,
    /// The X axis.
    pub x: Axis,
    /// The Y axis.
    pub y: Axis,
    /// The vibration filter.
    pub input_shaper: InputShaper,
    /// Mass of the heated bed in grams.
    pub bed_mass_g: f32,
    /// How far the firmware's pressure advance is off, in seconds of extrusion.
    pub pressure_advance_error_s: f32,
    /// Wobble of the drive gear around the motor shaft, as a fraction of the flow.
    pub feeder_eccentricity: f32,
    /// Circumference of the drive gear, in mm.
    pub feeder_circumference_mm: f32,
    /// How much the filament diameter varies along its length, as a fraction.
    pub filament_drift: f32,
    /// Amplitude of the nozzle's slow up and down wandering, in mm.
    pub z_wobble_mm: f32,
    /// Lead screw pitch in mm.
    pub z_pitch_mm: f32,
    /// Layer-to-layer error of the nozzle height, in mm.
    pub z_repeatability_mm: f32,
    /// Air temperature around the print, °C.
    pub ambient_c: f32,
    /// Air temperature inside an enclosure, °C; `None` takes [`Printer::ambient_c`].
    pub chamber_c: Option<f32>,
    /// Nozzle temperature to use instead of the file's, for every tool, °C; `None` takes the file's.
    pub nozzle_c: Option<f32>,
    /// How hard the first layer grips, 0 to 3.
    pub bed_adhesion: f32,
    /// Acceleration to use instead of the file's, in mm/s²; `None` takes the file's.
    pub acceleration: Option<f32>,
    /// Corner velocity to use instead of the file's, in mm/s; `None` takes the file's.
    pub corner_velocity: Option<f32>,
}

impl Default for Printer {
    fn default() -> Self {
        Self {
            kinematics: None,
            x: Axis { frequency_hz: 45.0, damping: 0.1 },
            y: Axis { frequency_hz: 38.0, damping: 0.1 },
            input_shaper: InputShaper::default(),
            bed_mass_g: 900.0,
            pressure_advance_error_s: 0.001,
            feeder_eccentricity: 0.004,
            feeder_circumference_mm: 23.0,
            filament_drift: 0.006,
            z_wobble_mm: 0.01,
            z_pitch_mm: 8.0,
            z_repeatability_mm: 0.005,
            ambient_c: 25.0,
            chamber_c: None,
            nozzle_c: None,
            bed_adhesion: 1.0,
            acceleration: None,
            corner_velocity: None,
        }
    }
}

/// One effect: 0 off, 1 as it really is, 2 and 3 stronger for the eye.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    /// Ringing left in the wall texture.
    pub ghosting: f32,
    /// Under- and over-extrusion from pressure lag and feeder wobble.
    pub flow: f32,
    /// The steps where each layer overhangs the one below.
    pub layer_lines: f32,
    /// Gaps and ripples on the solid top layers.
    pub top_surface: f32,
    /// The scar where each perimeter loop starts and ends.
    pub seams: f32,
    /// Fresh plastic drooping on overhangs and bridges.
    pub sagging: f32,
    /// Plastic that nothing holds falls down: failed overhangs, spaghetti.
    pub collapse: f32,
    /// Thin threads left across travels.
    pub stringing: f32,
    /// The print curling off the bed as it cools.
    pub warping: f32,
    /// Shine and its variation over the surface.
    pub gloss: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            ghosting: 1.0,
            flow: 1.0,
            layer_lines: 1.0,
            top_surface: 1.0,
            seams: 1.0,
            sagging: 1.0,
            collapse: 1.0,
            stringing: 1.0,
            warping: 1.0,
            gloss: 1.0,
        }
    }
}

impl Effects {
    /// The strength of every effect, in table order.
    pub fn all(self) -> [f32; 10] {
        [
            self.ghosting,
            self.flow,
            self.layer_lines,
            self.top_surface,
            self.seams,
            self.sagging,
            self.collapse,
            self.stringing,
            self.warping,
            self.gloss,
        ]
    }

    /// Whether every effect is off.
    pub fn is_neutral(&self) -> bool {
        self.all().iter().all(|strength| *strength == 0.0)
    }
}

/// Everything a run needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// The config format version; this build writes 1.
    pub version: u32,
    /// Whether the simulation runs at all.
    pub enabled: bool,
    /// How the print is simulated.
    pub method: Method,
    /// Seed of every random detail.
    pub seed: u64,
    /// The printer.
    pub printer: Printer,
    /// Per-material overrides, by filament name ("PLA"); a name the materials do not know is allowed.
    pub materials: BTreeMap<String, MaterialOverride>,
    /// The effects and their strengths.
    pub effects: Effects,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: true,
            method: Method::default(),
            seed: 1,
            printer: Printer::default(),
            materials: BTreeMap::new(),
            effects: Effects::default(),
        }
    }
}

/// `value` inside the range of `p`, and a whole number where the field must be one.
pub(crate) fn clamp(value: f32, p: &Parameter) -> f32 {
    let v = if value.is_finite() { value.clamp(p.min, p.max) } else { p.default };
    if params::is_integer(p) { v.round() } else { v }
}

/// `parent` and `key` as one dotted path.
fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() { key.to_string() } else { format!("{parent}.{key}") }
}

/// Whether `key` is a known setting of the object at `parent`.
fn known(parent: &str, key: &str) -> bool {
    if parent == "materials" {
        return true; // material names are free
    }
    if parent.starts_with("materials.") {
        return !key.contains('.') && params::find_material_field(key).is_some();
    }
    if key.contains('.') {
        return false; // a key is one name, never a dotted path
    }
    let path = join(parent, key);
    params::is_object(&path) || params::find_number(&path).is_some() || params::find_choice(&path).is_some()
}

/// The value at a dotted path.
fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

/// One JSON value as a finite number.
fn finite(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

/// Drops the keys the config does not know and reports them by path.
fn drop_unknown(object: &mut Map<String, Value>, path: &str, warnings: &mut Vec<String>) {
    let unknown: Vec<String> = object.keys().filter(|k| !known(path, k)).map(|k| join(path, k)).collect();
    for path in &unknown {
        warnings.push(format!("{path} is unknown"));
    }
    object.retain(|key, _| known(path, key));
}

/// Whether a null at `name` means "not set": only where the default config itself holds null.
fn unset(defaults: &Value, name: &str) -> bool {
    at(defaults, name).is_some_and(Value::is_null)
}

/// Replaces values that are not numbers, clamps those outside their range and reports all of it. Inside a material
/// override the range table of [`MaterialOverride`](crate::MaterialOverride) applies.
fn fix_numbers(object: &mut Map<String, Value>, path: &str, warnings: &mut Vec<String>, defaults: &Value) {
    let material = path.starts_with("materials.");
    let table = if material { params::MATERIAL_FIELDS } else { params::PARAMETERS };
    for p in table {
        let field = params::field_of(p.path);
        if !material && params::parent_of(p.path) != path {
            continue;
        }
        let name = join(path, field);
        let Some(value) = object.get(field) else { continue }; // missing: the serde default applies
        if value.is_null() {
            if unset(defaults, &name) {
                continue; // "not set" is what the default holds here
            }
            warnings.push(format!("{name} is not a number; the default is used"));
            object.remove(field);
            continue;
        }
        let Some(v) = finite(value) else {
            warnings.push(format!("{name} is not a number; the default is used"));
            object.remove(field);
            continue;
        };
        let v = v as f32;
        if params::is_integer(p) {
            let whole = (clamp(v, p) as u64).min(u64::from(u32::MAX));
            if whole as f32 != v {
                warnings.push(format!("{name} is {v}, not a whole number in {}…{}; it becomes {whole}", p.min, p.max));
            }
            object.insert(field.to_string(), Value::from(whole));
            continue;
        }
        let fixed = clamp(v, p);
        if fixed == v {
            continue;
        }
        warnings.push(format!("{name} is {v}, outside {}…{}; it is clamped to {fixed}", p.min, p.max));
        object.insert(field.to_string(), Value::from(fixed));
    }
}

/// `value` as a boolean, also from "true"/"false" and "on"/"off".
fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" => Some(true),
            "false" | "off" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Replaces switches that hold something else than their choices. A switch is written back as a real boolean, so
/// "on" and "off" also work.
fn fix_choices(object: &mut Map<String, Value>, path: &str, warnings: &mut Vec<String>, defaults: &Value) {
    for choice in params::CHOICES {
        if params::parent_of(choice.path) != path {
            continue;
        }
        let field = params::field_of(choice.path);
        let Some(value) = object.get(field) else { continue };
        let name = join(path, field);
        if choice.options == ["off", "on"] {
            match boolean(value) {
                Some(on) => {
                    object.insert(field.to_string(), Value::from(on));
                }
                None => {
                    warnings.push(format!("{name} is not on or off; the default is used"));
                    object.remove(field);
                }
            }
            continue;
        }
        if value.is_null() && unset(defaults, &name) {
            continue;
        }
        let known = value.as_str().is_some_and(|s| choice.options.contains(&s));
        if !known {
            warnings.push(format!("{name} is not one of {}; the default is used", choice.options.join(", ")));
            object.remove(field);
        }
    }
}

/// Adds the keys an object leaves out, taken from the default config. The axes of the printer are the reason: they
/// are the same type but do not share a default.
fn fill_defaults(object: &mut Map<String, Value>, path: &str, defaults: &Value) {
    if path == "materials" {
        return; // material names are free
    }
    let Some(Value::Object(base)) = at(defaults, path) else { return };
    for (key, value) in base {
        object.entry(key.clone()).or_insert_with(|| value.clone());
    }
}

/// Makes sure every object that holds settings really is one, and descends into it.
fn fix_objects(object: &mut Map<String, Value>, path: &str, warnings: &mut Vec<String>, defaults: &Value) {
    let keys: Vec<String> = object.keys().cloned().collect();
    for key in keys {
        let child = join(path, &key);
        if !(params::is_object(&child) || path == "materials") {
            continue;
        }
        if !object.get(&key).is_some_and(Value::is_object) {
            warnings.push(format!("{child} is not an object; the default is used"));
            object.remove(&key);
            continue;
        }
        if let Some(inner) = object.get_mut(&key).and_then(Value::as_object_mut) {
            fix(inner, &child, warnings, defaults);
        }
    }
}

/// Repairs one level of the JSON: unknown keys, numbers, switches and nested objects.
fn fix(object: &mut Map<String, Value>, path: &str, warnings: &mut Vec<String>, defaults: &Value) {
    drop_unknown(object, path, warnings);
    fix_numbers(object, path, warnings, defaults);
    fix_choices(object, path, warnings, defaults);
    fill_defaults(object, path, defaults);
    fix_objects(object, path, warnings, defaults);
    if path == "materials" {
        object.retain(|_, value| !value.as_object().is_some_and(Map::is_empty)); // drop empty overrides
    }
}

/// Removes everything that equals the default, recursively.
fn drop_defaults(value: &mut Value, default: &Value) {
    let (Value::Object(map), Value::Object(base)) = (value, default) else { return };
    let equal: Vec<String> = map.iter().filter(|(key, v)| base.get(*key).is_some_and(|b| *v == b)).map(|(key, _)| key.clone()).collect();
    for key in equal {
        map.remove(&key);
    }
    for (key, v) in map.iter_mut() {
        if let Some(b) = base.get(key) {
            drop_defaults(v, b);
        }
    }
    let empty: Vec<String> = map.iter().filter(|(_, v)| matches!(v, Value::Object(inner) if inner.is_empty())).map(|(key, _)| key.clone()).collect();
    for key in empty {
        map.remove(&key);
    }
}

/// Writes every `f32` with its own few digits: 0.3, not 0.30000001192092896.
fn shorten(value: &mut Value) {
    match value {
        Value::Object(map) => map.values_mut().for_each(shorten),
        Value::Number(n) if n.is_f64() => {
            if let Some(v) = n.as_f64().and_then(|v| (v as f32).to_string().parse::<f64>().ok()) {
                *value = Value::from(v);
            }
        }
        _ => {}
    }
}

impl SimConfig {
    /// Reads a config from JSON text and lists what had to be changed. Only text that is not a JSON object is an
    /// error: an unknown key, a value of the wrong type or a number outside its range is reported and repaired.
    pub fn from_json(text: &str) -> Result<(Self, Vec<String>), Error> {
        let mut value: Value = serde_json::from_str(text).map_err(|e| Error::Config(format!("this is not valid JSON: {e}")))?;
        if !value.is_object() {
            return Err(Error::Config("the config is a JSON object and nothing else".to_string()));
        }
        let defaults = serde_json::to_value(SimConfig::default()).unwrap_or(Value::Null);
        let mut warnings = Vec::new();
        if let Some(root) = value.as_object_mut() {
            fix(root, "", &mut warnings, &defaults);
        }
        let config: SimConfig = serde_json::from_value(value).map_err(|e| Error::Config(format!("the config does not fit: {e}")))?;
        Ok((config, warnings))
    }

    /// The config as pretty JSON: the version and only what differs from the default.
    pub fn to_json(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Map::new()));
        let default = serde_json::to_value(SimConfig::default()).unwrap_or(Value::Null);
        let version = value.get("version").cloned();
        drop_defaults(&mut value, &default);
        shorten(&mut value);
        if let (Value::Object(root), Some(v)) = (&mut value, version) {
            root.insert("version".to_string(), v);
        }
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    }

    /// A copy with every number inside its range, for a config built in code.
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        // The seed is a 64-bit number: clamping it as a float would change it.
        out.seed = self.seed.min(u64::from(u32::MAX));
        for p in params::PARAMETERS {
            if p.path == "seed" {
                continue;
            }
            if let Some(v) = self.get(p.path) {
                out.set(p.path, v);
            }
        }
        for override_ in out.materials.values_mut() {
            for field in params::MATERIAL_FIELDS {
                if let Some(v) = override_.get(field.path) {
                    override_.set(field.path, v);
                }
            }
        }
        out
    }

    /// Whether every effect is off, which leaves the plain beads of the toolpath.
    pub fn is_neutral(&self) -> bool {
        self.effects.is_neutral()
    }

    /// Every number of the config, with its range, default and help.
    pub fn parameters() -> &'static [Parameter] {
        params::PARAMETERS
    }

    /// Every switch of the config with its choices.
    pub fn choices() -> &'static [Choice] {
        params::CHOICES
    }

    /// The number at `path`, if the config has one; `None` for a switch, an unset optional and an unknown path.
    pub fn get(&self, path: &str) -> Option<f32> {
        match path {
            "version" => Some(self.version as f32),
            "seed" => Some(self.seed as f32),
            "printer.x.frequency_hz" => Some(self.printer.x.frequency_hz),
            "printer.x.damping" => Some(self.printer.x.damping),
            "printer.y.frequency_hz" => Some(self.printer.y.frequency_hz),
            "printer.y.damping" => Some(self.printer.y.damping),
            "printer.input_shaper.mistuning" => Some(self.printer.input_shaper.mistuning),
            "printer.bed_mass_g" => Some(self.printer.bed_mass_g),
            "printer.pressure_advance_error_s" => Some(self.printer.pressure_advance_error_s),
            "printer.feeder_eccentricity" => Some(self.printer.feeder_eccentricity),
            "printer.feeder_circumference_mm" => Some(self.printer.feeder_circumference_mm),
            "printer.filament_drift" => Some(self.printer.filament_drift),
            "printer.z_wobble_mm" => Some(self.printer.z_wobble_mm),
            "printer.z_pitch_mm" => Some(self.printer.z_pitch_mm),
            "printer.z_repeatability_mm" => Some(self.printer.z_repeatability_mm),
            "printer.ambient_c" => Some(self.printer.ambient_c),
            "printer.chamber_c" => self.printer.chamber_c,
            "printer.nozzle_c" => self.printer.nozzle_c,
            "printer.bed_adhesion" => Some(self.printer.bed_adhesion),
            "printer.acceleration" => self.printer.acceleration,
            "printer.corner_velocity" => self.printer.corner_velocity,
            "effects.ghosting" => Some(self.effects.ghosting),
            "effects.flow" => Some(self.effects.flow),
            "effects.layer_lines" => Some(self.effects.layer_lines),
            "effects.top_surface" => Some(self.effects.top_surface),
            "effects.seams" => Some(self.effects.seams),
            "effects.sagging" => Some(self.effects.sagging),
            "effects.collapse" => Some(self.effects.collapse),
            "effects.stringing" => Some(self.effects.stringing),
            "effects.warping" => Some(self.effects.warping),
            "effects.gloss" => Some(self.effects.gloss),
            _ => None,
        }
    }

    /// Writes the number at `path`, clamped to its range, and says whether the path exists.
    pub fn set(&mut self, path: &str, value: f32) -> bool {
        let Some(p) = params::find_number(path) else { return false };
        let v = clamp(value, p);
        match path {
            "version" => self.version = (v as u64).min(u64::from(u32::MAX)) as u32,
            "seed" => self.seed = (v as u64).min(u64::from(u32::MAX)),
            "printer.x.frequency_hz" => self.printer.x.frequency_hz = v,
            "printer.x.damping" => self.printer.x.damping = v,
            "printer.y.frequency_hz" => self.printer.y.frequency_hz = v,
            "printer.y.damping" => self.printer.y.damping = v,
            "printer.input_shaper.mistuning" => self.printer.input_shaper.mistuning = v,
            "printer.bed_mass_g" => self.printer.bed_mass_g = v,
            "printer.pressure_advance_error_s" => self.printer.pressure_advance_error_s = v,
            "printer.feeder_eccentricity" => self.printer.feeder_eccentricity = v,
            "printer.feeder_circumference_mm" => self.printer.feeder_circumference_mm = v,
            "printer.filament_drift" => self.printer.filament_drift = v,
            "printer.z_wobble_mm" => self.printer.z_wobble_mm = v,
            "printer.z_pitch_mm" => self.printer.z_pitch_mm = v,
            "printer.z_repeatability_mm" => self.printer.z_repeatability_mm = v,
            "printer.ambient_c" => self.printer.ambient_c = v,
            "printer.chamber_c" => self.printer.chamber_c = Some(v),
            "printer.nozzle_c" => self.printer.nozzle_c = Some(v),
            "printer.bed_adhesion" => self.printer.bed_adhesion = v,
            "printer.acceleration" => self.printer.acceleration = Some(v),
            "printer.corner_velocity" => self.printer.corner_velocity = Some(v),
            "effects.ghosting" => self.effects.ghosting = v,
            "effects.flow" => self.effects.flow = v,
            "effects.layer_lines" => self.effects.layer_lines = v,
            "effects.top_surface" => self.effects.top_surface = v,
            "effects.seams" => self.effects.seams = v,
            "effects.sagging" => self.effects.sagging = v,
            "effects.collapse" => self.effects.collapse = v,
            "effects.stringing" => self.effects.stringing = v,
            "effects.warping" => self.effects.warping = v,
            "effects.gloss" => self.effects.gloss = v,
            _ => return false,
        }
        true
    }

    /// The kinematics to simulate: the config's own if it sets one, otherwise guessed from the file's header
    /// (`printer_model` and `printer_settings_id`).
    pub fn kinematics_for(&self, header: &Header) -> Kinematics {
        if let Some(kind) = self.printer.kinematics {
            return kind;
        }
        let text = ["printer_model", "printer_settings_id"]
            .iter()
            .filter_map(|key| header.pairs.get(*key))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let corexy = ["x1", "x2", "p1", "p2", "h2", "k1", "voron", "corexy"].iter().any(|model| text.contains(model));
        if corexy { Kinematics::Corexy } else { Kinematics::Bedslinger }
    }

    /// The material of a filament by name: the built-in properties of its kind with the config's override on top. An
    /// override for "PLA" also covers "PLA-CF" and "PLA Silk".
    pub fn material_for(&self, kind: &str) -> MaterialProps {
        let base = materials::for_kind(kind);
        let wanted = materials::normalise(kind);
        let longest = self
            .materials
            .iter()
            .filter(|(name, _)| {
                let key = materials::normalise(name);
                !key.is_empty() && wanted.starts_with(&key)
            })
            .max_by_key(|(name, _)| materials::normalise(name).len());
        match longest {
            Some((_, override_)) => override_.apply(&base),
            None => base,
        }
    }
}
