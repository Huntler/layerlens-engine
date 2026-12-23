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
        let s = Segment { a, b, width: 0.45, z_top: 0.2, height: 0.2, filament: 0, feature: Feature::Top, seam_start: false };
        let mut p = Toolpaths {
            layers: vec![Layer { z_top: 0.2, height: 0.2, segments: vec![s], ..Default::default() }],
            tools: vec![Tool::default()],
            header: Header { nozzle_diameter: 0.4, ..Default::default() },
            bounds: Bounds::EMPTY,
            model_bounds: Bounds::EMPTY,
            report: Report::default(),
            motion: None,
            objects: Vec::new(),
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

/// One 0.2 mm layer of many parallel lines, each printed twice in the same place: a sublayer of filament 0 and a
/// sublayer of filament 1. Every solid voxel takes one of them at random, with odds equal to their heights.
#[test]
fn sublayers_share_the_voxels_by_height() {
    use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Toolpaths};

    let build = |first: (u8, f32), second: (u8, f32)| -> voxel::Volume {
        let mut segments = Vec::new();
        for j in 0..20 {
            let y = 1.0 + j as f32;
            for (filament, z_top, height) in [(first.0, first.1, first.1), (second.0, 0.2, second.1)] {
                segments.push(Segment {
                    a: [1.0, y],
                    b: [19.0, y],
                    width: 0.45,
                    z_top,
                    height,
                    filament,
                    feature: Feature::OuterWall,
                    seam_start: false,
                });
            }
        }
        let mut p = Toolpaths {
            layers: vec![Layer { z_top: 0.2, height: 0.2, segments, ..Default::default() }],
            tools: vec![layerlens_toolpath::Tool::default(); 2],
            header: Header { nozzle_diameter: 0.4, ..Default::default() },
            bounds: Bounds::EMPTY,
            model_bounds: Bounds::EMPTY,
            report: Report::default(),
            motion: None,
            objects: Vec::new(),
        };
        p.update_bounds();
        voxel::build(&p, Resolution::Custom(0.1), &Budget::unlimited(), &(), &Cancel::new()).expect("build")
    };

    let solid_per_filament = |v: &voxel::Volume| {
        let mut c = [0usize; 2];
        for &a in &v.attrs {
            if a & voxel::SHELL == 0 {
                c[(a & 0xF) as usize] += 1;
            }
        }
        c
    };

    // The thin sublayer (0.05 of 0.2) takes its share of the voxels: 0.25 ± 0.05.
    let v = build((0, 0.15), (1, 0.05));
    let c = solid_per_filament(&v);
    let total = c[0] + c[1];
    assert!(total > 1000, "only {total} solid voxels");
    let share = c[1] as f32 / total as f32;
    assert!((share - 0.25).abs() < 0.05, "the thin sublayer took {share} of the voxels");

    // Building twice gives identical attrs.
    let v2 = build((0, 0.15), (1, 0.05));
    assert_eq!(v.attrs, v2.attrs);

    // Swapping the order of the two passes still gives the thin one its share.
    let v3 = build((1, 0.05), (0, 0.15));
    let c3 = solid_per_filament(&v3);
    let share3 = c3[1] as f32 / (c3[0] + c3[1]) as f32;
    assert!((share3 - 0.25).abs() < 0.05, "swapped: the thin sublayer took {share3}");
}

/// Three sublayers of one 0.2 mm layer (0.05, 0.05 and 0.10 mm), each pass drawn twice in a row: six segments
/// cover every cell, and every sublayer shows with odds equal to its height — 0.25 / 0.25 / 0.50.
#[test]
fn three_sublayers_share_the_voxels_by_height() {
    use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Toolpaths};

    let mut segments = Vec::new();
    for j in 0..20 {
        let y = 1.0 + j as f32;
        // Each pass twice in a row: filament 0 and 1 at 0.05 mm, filament 2 at 0.10 mm.
        for (filament, z_top, height) in [(0, 0.05, 0.05), (0, 0.05, 0.05), (1, 0.10, 0.05), (1, 0.10, 0.05), (2, 0.20, 0.10), (2, 0.20, 0.10)] {
            segments.push(Segment {
                a: [1.0, y],
                b: [19.0, y],
                width: 0.45,
                z_top,
                height,
                filament,
                feature: Feature::OuterWall,
                seam_start: false,
            });
        }
    }
    let mut p = Toolpaths {
        layers: vec![Layer { z_top: 0.2, height: 0.2, segments, ..Default::default() }],
        tools: vec![layerlens_toolpath::Tool::default(); 3],
        header: Header { nozzle_diameter: 0.4, ..Default::default() },
        bounds: Bounds::EMPTY,
        model_bounds: Bounds::EMPTY,
        report: Report::default(),
        motion: None,
        objects: Vec::new(),
    };
    p.update_bounds();
    let v = voxel::build(&p, Resolution::Custom(0.1), &Budget::unlimited(), &(), &Cancel::new()).expect("build");

    let mut c = [0usize; 3];
    for &a in &v.attrs {
        if a & voxel::SHELL == 0 {
            c[(a & 0xF) as usize] += 1;
        }
    }
    let total = c.iter().sum::<usize>();
    assert!(total > 1000, "only {total} solid voxels");
    for (i, want) in [(0, 0.25), (1, 0.25), (2, 0.50)] {
        let share = c[i] as f32 / total as f32;
        assert!((share - want).abs() < 0.03, "filament {i} took {share} of the voxels, want {want}");
    }
}

/// The same lines at full height: nothing to sample, every solid voxel carries the filament drawn last.
#[test]
fn full_height_segments_take_the_voxel() {
    use layerlens_toolpath::{Bounds, Feature, Header, Layer, Report, Segment, Toolpaths};

    let mut segments = Vec::new();
    for j in 0..20 {
        let y = 1.0 + j as f32;
        for filament in [0, 1] {
            segments.push(Segment {
                a: [1.0, y],
                b: [19.0, y],
                width: 0.45,
                z_top: 0.2,
                height: 0.2,
                filament,
                feature: Feature::OuterWall,
                seam_start: false,
            });
        }
    }
    let mut p = Toolpaths {
        layers: vec![Layer { z_top: 0.2, height: 0.2, segments, ..Default::default() }],
        tools: vec![layerlens_toolpath::Tool::default(); 2],
        header: Header { nozzle_diameter: 0.4, ..Default::default() },
        bounds: Bounds::EMPTY,
        model_bounds: Bounds::EMPTY,
        report: Report::default(),
        motion: None,
        objects: Vec::new(),
    };
    p.update_bounds();
    let v = voxel::build(&p, Resolution::Custom(0.1), &Budget::unlimited(), &(), &Cancel::new()).expect("build");

    let mut c = [0usize; 2];
    for &a in &v.attrs {
        if a & voxel::SHELL == 0 {
            c[(a & 0xF) as usize] += 1;
        }
    }
    assert_eq!(c[0], 0, "the first pass still shows");
    assert!(c[1] > 1000, "the last pass draws only {} voxels", c[1]);
}
