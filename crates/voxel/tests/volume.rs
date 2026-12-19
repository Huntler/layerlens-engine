//! Volume tests (§16 A2, A6) and determinism.

use std::path::PathBuf;

use layerlens_gcode::{self as gcode, Cancel, Options};
use layerlens_voxel::{self as voxel, Budget, Resolution};

fn demo(name: &str) -> Option<gcode::Toolpaths> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demo_assets").join(name);
    if !p.exists() {
        eprintln!("skipping: {name} not found");
        return None;
    }
    Some(gcode::read_path(&p, &Options::default(), &(), &Cancel::new()).expect("read"))
}

/// A2: voxel volume vs extruded volume at Standard, within 5%.
#[test]
fn volume_matches_extrusion() {
    let g = gcode::synth::four_colour_fixture();
    let p = gcode::read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("read");
    let v = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("build");
    let err = (v.stats.volume_mm3 / p.report.deposited_mm3 - 1.0).abs();
    assert!(err < 0.05, "synthetic: {:.1}%", err * 100.0);
    if let Some(p) = demo("cube-simple.gcode.3mf") {
        let v = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("build");
        let err = (v.stats.volume_mm3 / p.report.deposited_mm3 - 1.0).abs();
        assert!(err < 0.05, "cube: {:.1}%", err * 100.0);
    }
}

/// Same input → bit-identical volume.
#[test]
fn deterministic() {
    let g = gcode::synth::cylinder(20.0, 5.0, [50.0, 50.0]);
    let p = gcode::read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("read");
    let a = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("a");
    let b = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("b");
    assert_eq!(a.attrs, b.attrs);
    assert_eq!(a.masks, b.masks);
    assert_eq!(a.solid_masks, b.solid_masks);
    assert_eq!(a.brick_grid, b.brick_grid);
}

/// The solid mask marks exactly the stored voxels without `SHELL`, and never a bit the occupancy mask misses
/// (PERFORMANCE.md item 3: rays away from the origin trust it over the attributes).
#[test]
fn solid_masks_match_the_attributes() {
    let g = gcode::synth::four_colour_fixture();
    let p = gcode::read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("read");
    let v = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("build");
    assert_eq!(v.masks.len(), v.solid_masks.len());
    for (ri, (m, sm)) in v.masks.iter().zip(&v.solid_masks).enumerate() {
        let mut k = v.offsets[ri] as usize;
        for (wi, &word) in m.iter().enumerate() {
            assert_eq!(sm[wi] & !word, 0, "solid bit outside the occupancy mask, record {ri}");
            let mut w = word;
            while w != 0 {
                let bit = w.trailing_zeros();
                w &= w - 1;
                let solid = v.attrs[k] & voxel::SHELL == 0;
                k += 1;
                assert_eq!(sm[wi] >> bit & 1 == 1, solid, "record {ri}, word {wi}, bit {bit}");
            }
        }
    }
}

/// A6: on a device with 128 MB bindings the fox at Hero drops to a coarser preset with a message.
#[test]
fn memory_guard_downgrades() {
    let Some(p) = demo("multi-color-big.gcode.3mf") else { return };
    let budget = Budget::for_limits(256 << 20, 128 << 20);
    let v = voxel::build(&p, Resolution::Hero, &budget, &(), &Cancel::new()).expect("fits at a coarser preset");
    assert_ne!(v.resolution, Resolution::Hero);
    assert!(v.downgrade.is_some());
    assert!(v.stats.bytes <= budget.max_bytes);
    // Far too small: an error, never a panic.
    let tiny = Budget::for_limits(1 << 20, 1 << 20);
    assert!(matches!(voxel::build(&p, Resolution::Draft, &tiny, &(), &Cancel::new()), Err(voxel::Error::OutOfBudget { .. })));
}

/// Flags: a solid synthetic slab has tops, bottoms and walls where expected.
#[test]
fn classification() {
    let g = gcode::synth::four_colour_fixture();
    let p = gcode::read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("read");
    let v = voxel::build(&p, Resolution::Standard, &Budget::unlimited(), &(), &Cancel::new()).expect("build");
    let x = ((115.0 - v.origin[0]) / v.r) as i64;
    let y = ((120.0 - v.origin[1]) / v.r) as i64;
    let top = v.voxel(x, y, 5).expect("top voxel");
    assert!(top & voxel::TOP != 0 && top & voxel::WALL == 0);
    let bottom = v.voxel(x, y, 0).expect("bottom voxel");
    assert!(bottom & voxel::BOTTOM != 0);
    assert_eq!(voxel::decode(v.voxel(((205.0 - v.origin[0]) / v.r) as i64, y, 0).expect("red")).filament, 2);
}

/// Printing a line the other way round gives the same voxels: direction and side of the line are stored alike.
#[test]
fn a_line_looks_the_same_in_both_directions() {
    use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Tool, Toolpaths};
    let build = |a, b| {
        let s = Segment { a, b, width: 0.45, filament: 0, feature: Feature::Top, seam_start: false };
        let mut p = Toolpaths {
            layers: vec![Layer { z_top: 0.2, height: 0.2, segments: vec![s], ..Default::default() }],
            tools: vec![Tool::default()],
            header: Header { nozzle_diameter: 0.4, ..Default::default() },
            bounds: Bounds::EMPTY,
            model_bounds: Bounds::EMPTY,
            report: Report::default(),
            motion: None,
        };
        p.update_bounds();
        voxel::build(&p, Resolution::Custom(0.1), &Budget::unlimited(), &(), &Cancel::new()).expect("build")
    };
    for (a, b) in [([1.0, 1.0], [5.0, 4.0]), ([1.0, 4.0], [5.0, 1.0]), ([1.0, 1.0], [5.0, 1.0]), ([1.0, 1.0], [1.0, 5.0])] {
        let (one, other) = (build(a, b), build(b, a));
        assert_eq!(one.attrs.len(), other.attrs.len());
        for (x, y) in one.attrs.iter().zip(&other.attrs) {
            // Where the voxel lies from the line's middle, as the renderer works it out.
            let off = |a: u32| {
                let d = voxel::decode(a);
                [d.line * d.dir.sin(), -d.line * d.dir.cos()]
            };
            let (x, y) = (off(*x), off(*y));
            assert!((x[0] - y[0]).hypot(x[1] - y[1]) < 0.1, "{a:?} to {b:?}: {x:?} and {y:?}");
        }
    }
}
