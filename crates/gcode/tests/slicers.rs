//! Parser fixtures (§16 A1): files sliced by PrusaSlicer, OrcaSlicer and CuraEngine, see `data/README.md`.
//!
//! Every expected value is the slicer's own statistic or the geometry of the model, never a parser result.

use std::path::PathBuf;

use layerlens_gcode::{self as gcode, Cancel, Feature, Flavour, Options, Toolpaths};

const LAYER: f32 = 0.2;

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(format!("{name}.gcode"))
}

fn text(name: &str) -> String {
    std::fs::read_to_string(path(name)).expect("fixture")
}

fn read(name: &str) -> Toolpaths {
    gcode::read_path(path(name), &Options::default(), &(), &Cancel::new()).expect("read")
}

/// Volume of `mm` of 1.75 mm filament, in mm³.
fn volume(mm: f64) -> f64 {
    mm * std::f64::consts::PI * 0.875 * 0.875
}

/// The PrusaSlicer/OrcaSlicer statistic `; filament used [mm] = a, b`, as mm³ over all filaments.
fn filament_used(name: &str) -> f64 {
    let t = text(name);
    let v = t.lines().find_map(|l| l.strip_prefix("; filament used [mm] = ")).expect("statistic");
    volume(v.split(',').map(|x| x.trim().parse::<f64>().expect("number")).sum())
}

#[track_caller]
fn close(name: &str, got: f64, want: f64) {
    let err = (got - want).abs() / want;
    assert!(err < 0.02, "{name}: {got:.1} mm³, the slicer reports {want:.1} ({:.1}%)", err * 100.0);
}

/// How far a line of CuraEngine reaches past its plan on each side. It plans lines as boxes, `width × height`; the same plastic
/// with round sides is wider by `(1 − π/4) · height`. The other slicers plan with round sides.
const CURA_WIDER: f32 = 0.5 * (1.0 - std::f32::consts::FRAC_PI_4) * LAYER;

/// Layer count, layer Z and the model's box, all from the geometry. `origin` is where the slicer put the
/// 20 × 20 mm footprint on its bed.
#[track_caller]
fn check_shape(name: &str, p: &Toolpaths, origin: f32, height: f32) {
    let layers = (height / LAYER).round() as usize;
    assert_eq!(p.layers.len(), layers, "{name}: layers");
    for (i, l) in p.layers.iter().enumerate() {
        assert!((l.z_top - (i + 1) as f32 * LAYER).abs() < 1e-3 && (l.height - LAYER).abs() < 1e-3, "{name}: layer {i} {} {}", l.z_top, l.height);
    }
    let past = if p.report.flavour == Flavour::Cura { CURA_WIDER } else { 0.0 };
    let (min, max) = ([origin - past, origin - past, 0.0], [origin + 20.0 + past, origin + 20.0 + past, height]);
    for k in 0..3 {
        let b = p.model_bounds;
        assert!((b.min[k] - min[k]).abs() < 0.01 && (b.max[k] - max[k]).abs() < 0.01, "{name}: bounds {b:?}");
    }
}

/// A single-filament print: shape, flavour and no tool changes.
#[track_caller]
fn single(name: &str, flavour: Flavour, origin: f32, height: f32) -> Toolpaths {
    let p = read(name);
    assert_eq!(p.report.flavour, flavour, "{name}");
    check_shape(name, &p, origin, height);
    assert_eq!((p.report.tool_changes, p.report.colour_changes, p.tools.len()), (0, 0, 1), "{name}: tools");
    assert!(p.report.unknown_features.is_empty() && p.report.unknown_commands.is_empty(), "{name}: {:?}", p.report);
    p
}

/// OrcaSlicer counts the two intro lines of the "Generic Marlin" start G-code (59.5 mm of filament, 143.1 mm³,
/// feature "Custom" in its statistics) as used filament; they are printed before the first layer, not part of
/// the model, and the parser leaves them out.
const ORCA_INTRO_MM: f64 = 19.0 + 19.0 + 9.0 + 12.5;

#[test]
fn prusaslicer_cube() {
    let p = single("prusa_cube", Flavour::Prusa, 100.0, 20.0);
    close("prusa_cube", p.report.deposited_mm3, filament_used("prusa_cube"));
}

#[test]
fn orcaslicer_cube() {
    let p = single("orca_cube", Flavour::Orca, 115.0, 20.0);
    assert_eq!(p.header.layer_count, Some(100));
    close("orca_cube", p.report.deposited_mm3, filament_used("orca_cube") - volume(ORCA_INTRO_MM));
}

/// CuraEngine's command line leaves placeholders in the header; its statistics go to the log
/// (`Filament (mm^3): N`, per extruder), copied here.
#[test]
fn curaengine_cube() {
    let p = single("cura_cube", Flavour::Cura, 100.0, 20.0);
    assert_eq!(p.header.layer_count, Some(100), ";LAYER_COUNT comes after the start G-code");
    close("cura_cube", p.report.deposited_mm3, 3203.0);
}

/// The 20 × 20 × 3 mm block with a round hole of radius 6, sliced with and without arc fitting.
#[track_caller]
fn holed(name: &str, flavour: Flavour, origin: f32, arcs: bool, want: f64) {
    let p = single(name, flavour, origin, 3.0);
    assert_eq!(text(name).lines().any(|l| l.starts_with("G2 ") || l.starts_with("G3 ")), arcs, "{name}: arcs");
    close(name, p.report.deposited_mm3, want);
    // Every path goes around the hole, so arcs must bulge the right way.
    let c = origin + 10.0;
    for s in p.layers.iter().flat_map(|l| &l.segments).filter(|s| s.feature != Feature::SkirtBrim) {
        for q in [s.a, s.b, [(s.a[0] + s.b[0]) * 0.5, (s.a[1] + s.b[1]) * 0.5]] {
            // Bridges and solid infill may overlap the innermost wall, never reach past its centre line.
            assert!((q[0] - c).hypot(q[1] - c) > 6.1, "{name}: {s:?} crosses the hole");
        }
    }
}

#[test]
fn arcs_on_and_off() {
    holed("prusa_holed_noarcs", Flavour::Prusa, 100.0, false, filament_used("prusa_holed_noarcs"));
    holed("prusa_holed_arcs", Flavour::Prusa, 100.0, true, filament_used("prusa_holed_arcs"));
    holed("orca_holed_noarcs", Flavour::Orca, 115.0, false, filament_used("orca_holed_noarcs") - volume(ORCA_INTRO_MM));
    holed("orca_holed_arcs", Flavour::Orca, 115.0, true, filament_used("orca_holed_arcs") - volume(ORCA_INTRO_MM));
    // CuraEngine has no arc fitting.
    holed("cura_holed", Flavour::Cura, 100.0, false, 769.0);
}

#[test]
fn m600_colour_change() {
    for (name, origin, intro) in [("prusa_slab_m600", 100.0, 0.0), ("orca_slab_m600", 115.0, ORCA_INTRO_MM)] {
        let p = read(name);
        check_shape(name, &p, origin, 3.0);
        assert_eq!((p.report.colour_changes, p.report.tool_changes, p.tools.len()), (1, 0, 2), "{name}");
        // The change was set for Z 1.6: that layer is the first in the new colour.
        for l in &p.layers {
            let want = u8::from(l.z_top > 1.5);
            assert!(l.segments.iter().all(|s| s.filament == want), "{name}: filament at Z {}", l.z_top);
        }
        close(name, p.report.deposited_mm3, filament_used(name) - volume(intro));
    }
}

/// Two 10 × 20 × 3 mm halves, one per filament, both in every layer: the order alternates, so there is one
/// tool change per layer.
#[track_caller]
fn check_halves(name: &str, p: &Toolpaths, origin: f32, changes: u32) {
    check_shape(name, p, origin, 3.0);
    assert_eq!((p.report.tool_changes, p.report.colour_changes, p.tools.len()), (changes, 0, 2), "{name}");
    for l in &p.layers {
        for f in 0..2u8 {
            assert!(l.segments.iter().any(|s| s.filament == f), "{name}: filament {f} missing at Z {}", l.z_top);
        }
        for s in l.segments.iter().filter(|s| !matches!(s.feature, Feature::SkirtBrim | Feature::WipeTower)) {
            let x = (s.a[0] + s.b[0]) * 0.5 - origin;
            assert_eq!(s.filament, u8::from(x > 10.0), "{name}: {s:?}");
        }
    }
}

#[test]
fn tool_changes_without_tower() {
    for (name, origin, intro) in [("prusa_two_notower", 100.0, 0.0), ("orca_two_notower", 115.0, ORCA_INTRO_MM)] {
        let p = read(name);
        check_halves(name, &p, origin, 15);
        close(name, p.report.deposited_mm3, filament_used(name) - volume(intro));
    }
    let p = read("cura_two");
    check_halves("cura_two", &p, 100.0, 15);
    close("cura_two", p.report.deposited_mm3, 520.0 + 522.0);
}

/// A single nozzle that changes filament over a wipe tower (MMU). The loading moves push 90 mm of filament with
/// XY motion but put nothing down.
#[test]
fn tool_changes_on_a_wipe_tower() {
    // PrusaSlicer: 2 changes while priming before the first layer, then one per layer.
    let p = read("prusa_two");
    check_halves("prusa_two", &p, 100.0, 17);
    // Model: the same two halves without a tower. Tower: "total filament used for wipe tower [g] = 3.10" at
    // the 1.24 g/cm³ it was sliced with. ("filament used" also counts the priming lines.)
    let tower = 3.10 / 1.24 * 1000.0;
    close("prusa_two", p.report.deposited_mm3, filament_used("prusa_two_notower") + tower);

    // OrcaSlicer: `--export-statistics` gives the model's features (the same in both slicings) and the tower.
    let p = read("orca_two");
    check_halves("orca_two", &p, 115.0, 15);
    let model = 257.802 + 124.751 + 85.024 + 222.433 + 53.736 + 50.356 + 73.445;
    let tower = 1372.307 + 970.981;
    close("orca_two", p.report.deposited_mm3, model + tower);
}
