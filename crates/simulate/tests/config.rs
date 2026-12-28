//! The config frame: the documented JSON, the repair of what does not fit, the tables and the round trip.

use std::collections::BTreeMap;

use layerlens_simulate::config::{Kinematics, SimConfig};
use layerlens_simulate::materials::{self, MaterialOverride};
use layerlens_toolpath::Header;
use serde_json::{Map, Value, json};

/// The JSON shape from the specification: the defaults, with one material override as an example.
const DEFAULT_JSON: &str = r#"{
  "version": 1,
  "enabled": true,
  "method": "fluid",
  "seed": 1,
  "printer": {
    "kinematics": "bedslinger",
    "x": { "frequency_hz": 45, "damping": 0.1 },
    "y": { "frequency_hz": 38, "damping": 0.1 },
    "input_shaper": { "type": "mzv", "mistuning": 0.05 },
    "bed_mass_g": 900, "head_mass_g": 400, "guide_friction_n": 0.5,
    "pressure_advance_error_s": 0.003,
    "advance_curve": null,
    "bowden_mm": 0,
    "backlash_mm": 0.008,
    "z_stiffness_n_mm": 200,
    "feeds": 1,
    "feeder_eccentricity": 0.004,
    "feeder_circumference_mm": 23,
    "gear_ripple": 0.003,
    "filament_drift": 0.006,
    "filament_wetness": 0.0,
    "z_wobble_mm": 0.01,
    "z_pitch_mm": 8,
    "z_repeatability_mm": 0.005,
    "bed_unevenness_mm": 0.02,
    "first_layer_offset_mm": -0.01,
    "ambient_c": 25,
    "chamber_c": null,
    "nozzle_c": null,
    "bed_adhesion": 1.0,
    "acceleration": null,
    "corner_velocity": null
  },
  "walls": { "softness": 1, "nozzle_push_n_mm": 15, "tears_at": 0.25, "end_bulge": 0.5, "melt_shrink": null, "pull_share": 0.5, "heat_cell_mm": 0.6 },
  "air": { "part_fan_m_s": 3, "side_fan_m_s": 1.5, "chamber_fan_m_s": 0.2, "holds_from": 0.3, "link_mm": 0.5 },
  "fluid": { "face": 2.5, "melt_zone_mm": null, "cells": 4 },
  "materials": { "PLA": { "oozing": 1.0 } },
  "effects": {
    "ghosting": 1, "flow": 1, "layer_lines": 1, "top_surface": 1, "seams": 1,
    "sagging": 1, "collapse": 1, "stringing": 1, "curling": 1, "soft_walls": 1, "wall_pull": 1, "warping": 1, "gloss": 1
  }
}"#;

/// The value at a dotted path.
fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

/// Every number of the JSON, with its path. Material overrides are left out: their names are free.
fn numbers(value: &Value, path: &str, out: &mut Vec<(String, f64)>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                if child.starts_with("materials.") {
                    continue;
                }
                numbers(v, &child, out);
            }
        }
        Value::Number(n) => {
            if let Some(v) = n.as_f64() {
                out.push((path.to_string(), v));
            }
        }
        _ => {}
    }
}

fn header(model: &str, settings: &str) -> Header {
    Header {
        pairs: BTreeMap::from([("printer_model".to_string(), model.to_string()), ("printer_settings_id".to_string(), settings.to_string())]),
        ..Default::default()
    }
}

#[test]
fn the_documented_json_is_the_default() {
    let (config, warnings) = SimConfig::from_json(DEFAULT_JSON).expect("the documented JSON must parse");
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut expected = SimConfig::default();
    expected.printer.kinematics = Some(Kinematics::Bedslinger);
    expected.materials.insert("PLA".to_string(), MaterialOverride { oozing: Some(1.0), ..Default::default() });
    assert_eq!(config, expected);
    assert!(!config.is_neutral());
    assert_eq!(config.material_for("PLA"), materials::PLA);
}

#[test]
fn every_number_has_a_parameter_and_back() {
    let documented: Value = serde_json::from_str(DEFAULT_JSON).expect("valid JSON");
    let config = SimConfig::default();
    let mut found = Vec::new();
    numbers(&documented, "", &mut found);
    assert!(found.len() >= 25, "only {} numbers found", found.len());
    for (path, value) in &found {
        let Some(p) = SimConfig::parameters().iter().find(|p| p.path == *path) else { panic!("no parameter for {path}") };
        assert_eq!(*value as f32 as f64, f64::from(p.default), "the default of {path}");
        assert_eq!(config.get(path), Some(*value as f32), "get({path})");
        assert!(p.min <= p.default && p.default <= p.max, "{path} default outside its range");
    }
    for p in SimConfig::parameters() {
        match at(&documented, p.path) {
            Some(Value::Number(_)) => {}
            // An optional setting: null in the JSON, unset in the default config.
            _ => assert_eq!(config.get(p.path), None, "{} is optional but not unset", p.path),
        }
    }
}

#[test]
fn every_switch_is_documented() {
    let documented: Value = serde_json::from_str(DEFAULT_JSON).expect("valid JSON");
    for choice in SimConfig::choices() {
        assert!(at(&documented, choice.path).is_some(), "{} is missing from the documented JSON", choice.path);
        assert!(!choice.options.is_empty() && !choice.help.is_empty(), "{}", choice.path);
    }
    for field in MaterialOverride::parameters() {
        assert!(!field.help.is_empty() && field.min < field.max, "{}", field.path);
    }
}

#[test]
fn unknown_keys_are_reported_by_path() {
    let (config, warnings) =
        SimConfig::from_json(r#"{"printer": {"foo": 1}, "printer.x": 2, "effects": {"nope": 2}, "nope": true}"#).expect("repairs, does not fail");
    for path in ["printer.foo", "printer.x", "effects.nope", "nope"] {
        assert!(warnings.iter().any(|w| w.starts_with(&format!("{path} is unknown"))), "{warnings:?}");
    }
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert_eq!(config, SimConfig::default());
}

#[test]
fn wrong_types_and_ranges_are_repaired() {
    let text = r#"{
        "enabled": "maybe",
        "printer": { "x": { "frequency_hz": "fast", "damping": 9.0 }, "y": 5, "input_shaper": { "type": "turbo" } },
        "effects": { "warping": -4 }
    }"#;
    let (config, warnings) = SimConfig::from_json(text).expect("repairs, does not fail");
    let says = |path: &str| warnings.iter().any(|w| w.contains(path));
    assert!(says("enabled"), "{warnings:?}");
    assert!(says("printer.x.frequency_hz"), "{warnings:?}");
    assert!(says("printer.x.damping"), "{warnings:?}");
    assert!(says("printer.y"), "{warnings:?}");
    assert!(says("printer.input_shaper.type"), "{warnings:?}");
    assert!(says("effects.warping"), "{warnings:?}");
    assert_eq!(warnings.len(), 6, "{warnings:?}");
    // Everything broken fell back to its default, except what was only clamped.
    assert!(config.enabled);
    assert_eq!(config.printer.x.frequency_hz, 45.0);
    assert_eq!(config.printer.x.damping, 0.7);
    assert_eq!(config.printer.y, SimConfig::default().printer.y);
    assert_eq!(config.printer.input_shaper.kind, Default::default());
    assert_eq!(config.effects.warping, 0.0);
    let (again, warnings) = SimConfig::from_json(&config.to_json()).expect("round trip");
    assert_eq!(again, config);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_partial_object_keeps_the_defaults_of_its_own_kind() {
    let (config, warnings) = SimConfig::from_json(r#"{"printer": {"x": {}, "y": {}}}"#).expect("parses");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(config.printer.x, SimConfig::default().printer.x);
    assert_eq!(config.printer.y, SimConfig::default().printer.y);
    assert_eq!(config.printer.x.frequency_hz, 45.0);
    assert_eq!(config.printer.y.frequency_hz, 38.0);
}

/// The paths whose value a wrong type or range must never make `from_json` fail.
fn every_path() -> Vec<String> {
    let mut paths: Vec<String> = SimConfig::parameters().iter().map(|p| p.path.to_string()).collect();
    paths.extend(SimConfig::choices().iter().map(|c| c.path.to_string()));
    paths.extend(MaterialOverride::parameters().iter().map(|f| format!("materials.PLA.{}", f.path)));
    paths.extend(["printer", "printer.x", "printer.y", "printer.input_shaper", "effects", "materials"].map(str::to_string));
    paths
}

/// One value nested at a dotted path: `{"printer": {"x": {"frequency_hz": value}}}`.
fn nested(path: &str, value: &Value) -> String {
    let mut text = value.to_string();
    for part in path.split('.').rev() {
        text = format!("{{\"{part}\": {text}}}");
    }
    text
}

/// The paths where two JSON values differ. A key that is missing counts as an empty object.
fn differing(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    let empty = Value::Object(Map::new());
    let (a, b) = (if a.is_null() && b.is_object() { &empty } else { a }, if b.is_null() && a.is_object() { &empty } else { b });
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (key, x_value) in x {
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                differing(x_value, y.get(key).unwrap_or(&Value::Null), &child, out);
            }
            for key in y.keys() {
                if !x.contains_key(key) {
                    out.push(if path.is_empty() { key.clone() } else { format!("{path}.{key}") });
                }
            }
        }
        (x, y) => {
            if x != y {
                out.push(path.to_string());
            }
        }
    }
}

#[test]
fn no_value_makes_from_json_fail() {
    let wrong = [Value::Null, json!("x"), json!(-1e9), json!(1e9), json!([]), json!({}), json!(true)];
    let default = serde_json::to_value(SimConfig::default()).expect("serialisable");
    for path in every_path() {
        for value in &wrong {
            let text = nested(&path, value);
            let (config, warnings) = SimConfig::from_json(&text).unwrap_or_else(|e| panic!("{text} failed: {e}"));
            assert!(warnings.is_empty() || warnings.iter().any(|w| w.contains(&path)), "{text}: {warnings:?}");
            let mut changed = Vec::new();
            differing(&serde_json::to_value(&config).expect("serialisable"), &default, "", &mut changed);
            // Only the one value may change, and a change is always reported (except where the value is allowed).
            assert!(changed.is_empty() || changed == [path.clone()], "{text} changed {changed:?}");
        }
    }
}

#[test]
fn only_a_json_object_is_accepted() {
    for text in ["", "not json", "42", "[1, 2]", "\"printer\"", "null", "{"] {
        assert!(SimConfig::from_json(text).is_err(), "accepted {text:?}");
    }
}

#[test]
fn to_json_writes_only_the_differences() {
    let config = SimConfig::default();
    assert_eq!(config.to_json(), "{\n  \"version\": 1\n}");
    let mut config = config;
    config.printer.x.frequency_hz = 60.0;
    config.effects.warping = 0.0;
    config.printer.chamber_c = Some(45.0);
    let json = config.to_json();
    let value: Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(value["version"], json!(1));
    assert_eq!(value["printer"]["x"]["frequency_hz"], json!(60.0));
    assert_eq!(value["printer"]["chamber_c"], json!(45.0));
    assert_eq!(value["effects"]["warping"], json!(0.0));
    assert!(value["printer"]["y"].is_null(), "{json}");
    assert!(value["effects"].as_object().is_some_and(|e| e.len() == 1), "{json}");
    let (back, warnings) = SimConfig::from_json(&json).expect("round trip");
    assert_eq!(back, config);
    assert!(warnings.is_empty(), "{warnings:?}");

    let mut with_material = SimConfig::default();
    with_material.materials.insert("PETG".to_string(), MaterialOverride { oozing: Some(2.0), ..Default::default() });
    let json = with_material.to_json();
    assert_eq!(json, "{\n  \"materials\": {\n    \"PETG\": {\n      \"oozing\": 2.0\n    }\n  },\n  \"version\": 1\n}");
}

#[test]
fn to_json_writes_short_numbers() {
    let mut config = SimConfig::default();
    config.effects.ghosting = 0.3;
    let json = config.to_json();
    assert!(json.contains("\"ghosting\": 0.3\n"), "{json}");
    assert_eq!(SimConfig::from_json(&json).expect("round trip").0, config);
}

#[test]
fn sanitized_clamps_a_config_built_in_code() {
    let mut config = SimConfig::default();
    config.printer.x.frequency_hz = 500.0;
    config.printer.y.damping = -1.0;
    config.seed = u64::MAX;
    config.effects.ghosting = 250.0;
    config.materials.insert("PLA".to_string(), MaterialOverride { density_g_cm3: Some(99.0), oozing: Some(-3.0), ..Default::default() });
    let clean = config.sanitized();
    assert_eq!(clean.get("printer.x.frequency_hz"), Some(200.0));
    assert_eq!(clean.get("printer.y.damping"), Some(0.01));
    assert_eq!(clean.seed, 4_294_967_295);
    assert_eq!(clean.effects.ghosting, 3.0);
    assert_eq!(clean.materials["PLA"].density_g_cm3, Some(3.0));
    assert_eq!(clean.materials["PLA"].oozing, Some(0.0));
    assert_eq!(clean.sanitized(), clean, "sanitising twice changes nothing");
}

#[test]
fn get_and_set_use_the_table() {
    let mut config = SimConfig::default();
    assert!(config.set("printer.x.frequency_hz", 1000.0));
    assert_eq!(config.get("printer.x.frequency_hz"), Some(200.0));
    assert!(config.set("seed", 1.5));
    assert_eq!(config.seed, 2, "the seed is a whole number");
    assert!(config.set("printer.chamber_c", 40.0));
    assert_eq!(config.get("printer.chamber_c"), Some(40.0));
    assert!(!config.set("printer.kinematics", 3.0), "a switch is not a number");
    assert!(!config.set("printer.nope", 1.0));
    assert_eq!(config.get("printer.nope"), None);
    assert_eq!(config.get("enabled"), None);
    for p in SimConfig::parameters() {
        assert!(config.set(p.path, p.max), "{}", p.path);
        assert_eq!(config.get(p.path), Some(p.max), "{}", p.path);
    }
}

#[test]
fn is_neutral_turns_everything_off() {
    let mut config = SimConfig::default();
    for p in SimConfig::parameters() {
        if p.path.starts_with("effects.") {
            assert!(config.set(p.path, 0.0));
        }
    }
    assert!(config.is_neutral());
    assert!(config.effects.all().iter().all(|strength| *strength == 0.0));
}

#[test]
fn kinematics_is_guessed_from_the_header() {
    let config = SimConfig::default();
    assert_eq!(config.kinematics_for(&header("Bambu Lab X1 Carbon", "")), Kinematics::Corexy);
    assert_eq!(config.kinematics_for(&header("Bambu Lab X2D", "")), Kinematics::Corexy);
    assert_eq!(config.kinematics_for(&header("", "0.2mm@Voron 2.4")), Kinematics::Corexy);
    assert_eq!(config.kinematics_for(&header("K1 Max", "")), Kinematics::Corexy);
    assert_eq!(config.kinematics_for(&header("CoreXY DIY", "")), Kinematics::Corexy);
    assert_eq!(config.kinematics_for(&header("Creality Ender-3 V3", "")), Kinematics::Bedslinger);
    assert_eq!(config.kinematics_for(&header("", "")), Kinematics::Bedslinger);
    let mut cartesian = SimConfig::default();
    cartesian.printer.kinematics = Some(Kinematics::Cartesian);
    assert_eq!(cartesian.kinematics_for(&header("Bambu Lab X1 Carbon", "")), Kinematics::Cartesian);
}

#[test]
fn materials_are_loose_and_overridable() {
    let config = SimConfig::default();
    assert_eq!(config.material_for("PLA"), materials::PLA);
    assert_eq!(config.material_for("ABS-GF").set_temp_c, materials::ABS.set_temp_c);
    assert!(config.material_for("ABS-GF").stiffness_gpa > materials::ABS.stiffness_gpa, "glass fibre makes it stiffer");
    assert_eq!(config.material_for("Nylon"), materials::PA);
    assert_eq!(config.material_for("PVA"), materials::GENERIC);
    let mut config = config;
    config.materials.insert("PLA".to_string(), MaterialOverride { oozing: Some(2.5), ..Default::default() });
    assert_eq!(config.material_for("PLA").oozing, 2.5);
    assert_eq!(config.material_for("PLA-CF").oozing, 2.5, "a variant of an overridden material");
    assert_eq!(config.material_for("PETG").oozing, materials::PETG.oozing);
}

#[test]
fn a_seed_above_the_range_survives_unchanged() {
    let config = SimConfig { seed: 4_294_967_290, ..SimConfig::default() }; // a number an f32 cannot hold exactly
    assert_eq!(config.sanitized().seed, 4_294_967_290);
}

#[test]
fn material_numbers_are_checked_too() {
    let (config, warnings) = SimConfig::from_json(r#"{"materials": {"PLA": {"density_g_cm3": "x", "oozing": 9, "gloss": -1}}}"#).expect("parses");
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(config.material_for("PLA").density_g_cm3, materials::PLA.density_g_cm3, "the bad field keeps its default");
    assert_eq!(config.material_for("PLA").oozing, 3.0);
    assert_eq!(config.material_for("PLA").gloss, 0.0);
}

#[test]
fn the_longest_matching_material_name_wins() {
    let mut config = SimConfig::default();
    config.materials.insert("PLA".to_string(), MaterialOverride { oozing: Some(2.5), ..Default::default() });
    config.materials.insert("PLA-CF".to_string(), MaterialOverride { gloss: Some(0.2), ..Default::default() });
    config.materials.insert("".to_string(), MaterialOverride { oozing: Some(0.0), ..Default::default() });
    assert_eq!(config.material_for("PLA").oozing, 2.5, "the empty name matches nothing");
    assert_eq!(config.material_for("PLA-CF").oozing, materials::PLA.oozing, "the longer name wins, and it does not set oozing");
    assert_eq!(config.material_for("PLA-CF").gloss, 0.2, "the longer name wins");
    assert_eq!(config.material_for("PLA-HF").gloss, materials::PLA.gloss, "PLA-CF does not match PLA-HF");
    assert_eq!(config.material_for("").gloss, materials::GENERIC.gloss);
    assert_eq!(config.material_for("PVA").oozing, materials::GENERIC.oozing);
}
