//! The motion log: the moves and states a snippet produces, and that turning the log on changes nothing else.

use std::path::PathBuf;

use layerlens_gcode::{self as gcode, Cancel, JunctionKind, Options, move_flags};

fn opts(motion_log: bool) -> Options {
    Options { motion_log, ..Default::default() }
}

/// Parses a snippet with the motion log on.
fn log(g: &str) -> gcode::Toolpaths {
    gcode::read_bytes(g.as_bytes(), &opts(true), &(), &Cancel::new()).expect("parses")
}

/// Parses a file with the log on or off.
fn read(path: &std::path::Path, motion_log: bool) -> gcode::Toolpaths {
    gcode::read_path(path, &opts(motion_log), &(), &Cancel::new()).expect("read")
}

fn demo(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demo_assets").join(name);
    p.exists().then_some(p)
}

/// The moves of a snippet as `(to, e, feed, flags)`, for compact assertions.
fn summary(p: &gcode::Toolpaths) -> Vec<([f32; 3], f32, f32, u8)> {
    let m = p.motion.as_ref().expect("motion log");
    m.moves.iter().map(|mv| (mv.to, mv.e, mv.feed, mv.flags)).collect()
}

#[test]
fn bambu_like_snippet() {
    let g = "; nozzle_diameter = 0.4\nG90\nM83\nM204 S10000\nM106 S127\nM104 S220\nM140 S60\nG4 P500\nM400\n\
             G1 X10 Y10 F3000\nG92 E0\nG1 E-0.8 F1800\nG1 E0.8 F1800\nG1 X20 Y10 Z0.2 E0.5 F1200\n";
    let p = log(g);
    let s = summary(&p);
    assert_eq!(s.len(), 5, "{s:?}");
    // The wait, then the travel that M400 makes synchronous.
    assert_eq!(s[0], ([0.0, 0.0, 0.0], 0.0, 0.5, move_flags::WAIT));
    assert_eq!(s[1], ([10.0, 10.0, 0.0], 0.0, 50.0, move_flags::SYNC));
    // Retraction and recovery in place, then the extrusion.
    assert_eq!(s[2], ([10.0, 10.0, 0.0], -0.8, 30.0, 0));
    assert_eq!(s[3], ([10.0, 10.0, 0.0], 0.8, 30.0, 0));
    assert_eq!(s[4], ([20.0, 10.0, 0.2], 0.5, 20.0, 0));
    // One state for the whole file: nothing changed in between.
    let m = p.motion.as_ref().expect("log");
    assert_eq!(m.states.len(), 1);
    let st = m.states[0];
    assert_eq!(st.accel_print, 10_000.0);
    assert_eq!(st.accel_travel, 10_000.0);
    assert!((st.fan - 127.0 / 255.0).abs() < 1e-6);
    assert_eq!(st.nozzle_c, 220.0);
    assert_eq!(st.bed_c, 60.0);
    assert_eq!(st.junction_kind, JunctionKind::Unknown);
    assert!(m.moves.iter().all(|mv| mv.state == 0));
    assert_eq!(m.start, [0.0, 0.0, 0.0]);
    assert_eq!(m.segment_moves, vec![vec![4u32]]);
    // The one deposited segment is the last move's target.
    let seg = &p.layers[0].segments[0];
    assert_eq!((seg.a, seg.b), ([10.0, 10.0], [20.0, 10.0]));
}

#[test]
fn klipper_set_velocity_limit() {
    let g = "; gcode_flavor = klipper\nG90\nM83\n;LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\n\
             SET_VELOCITY_LIMIT ACCEL=5000 SQUARE_CORNER_VELOCITY=5.2 VELOCITY=200\nG1 X10 F6000\n\
             SET_VELOCITY_LIMIT VELOCITY=300\nG1 X20 E0.4\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    assert_eq!(m.moves.len(), 2);
    // Klipper's default corner velocity is replaced by the one the file sets.
    assert_eq!(m.states.len(), 2);
    assert_eq!(m.states[0].accel_print, 5000.0);
    assert_eq!(m.states[0].accel_travel, 5000.0);
    assert_eq!((m.states[0].junction, m.states[0].junction_kind), (5.2, JunctionKind::SquareCorner));
    assert_eq!((m.states[0].max_speed[0], m.states[0].max_speed[1]), (200.0, 200.0));
    assert_eq!(m.states[1].max_speed[0], 300.0);
    assert_eq!((m.moves[0].state, m.moves[1].state), (0, 1));
    assert_eq!(m.moves[1].to, [20.0, 0.0, 0.0]);
}

#[test]
fn prusa_settings() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\nM204 P800 T1200 R400\nM201 X9000 Y9000 Z400 E5000\n\
             M203 X200 Y200 Z20 E30\nM205 X8 Y8 Z0.4 E5 J0.02\nG1 X10 Y10 E0.4 F3000\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    assert_eq!(m.moves.len(), 1);
    assert_eq!(m.moves[0].feed, 50.0);
    assert_eq!(m.states.len(), 1);
    let st = m.states[0];
    assert_eq!((st.accel_print, st.accel_travel, st.accel_retract), (800.0, 1200.0, 400.0));
    assert_eq!(st.max_accel, [9000.0, 9000.0, 400.0, 5000.0]);
    assert_eq!(st.max_speed, [200.0, 200.0, 20.0, 30.0]);
    assert_eq!(st.jerk, [8.0, 8.0, 0.4, 5.0]);
    assert_eq!((st.junction, st.junction_kind), (0.02, JunctionKind::Deviation));
}

#[test]
fn cura_header_and_layer_markers() {
    let g = "; material_print_temperature = 210\n; acceleration_print = 500\n; jerk_print = 8\n;LAYER:0\n;TYPE:External perimeter\n\
             G1 X1 Y1 Z0.2 F1800\nM204 S500\nM205 X8 Y8\nG1 X10 Y0 E0.4 F1800\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    assert_eq!(m.moves.len(), 2);
    assert_eq!(m.segment_moves, vec![vec![1u32]]);
    // Cura's `jerk_print` fills the XY jerk limits, so the first state already has them.
    assert_eq!((m.states[0].jerk, m.states[0].junction_kind), ([8.0, 8.0, 0.0, 0.0], JunctionKind::Jerk));
    assert_eq!((m.states[0].accel_print, m.states[0].nozzle_c), (500.0, 210.0));
    // M204 S500 sets print travel acceleration too; M205 X8 Y8 changes nothing the header did not say.
    assert_eq!(m.states.len(), 2);
    assert_eq!(m.moves[0].state, 0);
    assert_eq!(m.moves[1].state, 1);
    assert_eq!(m.states[1].accel_travel, 500.0);
    assert_eq!(m.states[1].jerk, [8.0, 8.0, 0.0, 0.0]);
}

#[test]
fn waits_and_firmware_retraction() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\n; retraction_length = 1.2\nG4 S2\nG4\nG10\nG11\nM220 S50\nG1 X10 E0.4 F2000\n";
    let p = log(g);
    let s = summary(&p);
    assert_eq!(s[0], ([0.0, 0.0, 0.0], 0.0, 2.0, move_flags::WAIT));
    assert_eq!(s[1], ([0.0, 0.0, 0.0], 0.0, 0.0, move_flags::WAIT), "G4 without a parameter waits 0 s");
    // Firmware retraction: stationary, at 40 mm/s, with the header's length.
    assert_eq!(s[2], ([0.0, 0.0, 0.0], -1.2, 40.0, 0));
    assert_eq!(s[3], ([0.0, 0.0, 0.0], 1.2, 40.0, 0));
    // M220 S50 halves the requested speed.
    assert_eq!(s[4], ([10.0, 0.0, 0.0], 0.4, 2000.0 / 60.0 / 2.0, 0));
}

#[test]
fn jumps_homing_and_wipes() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:External perimeter\nG90\nM83\nG1 X10 Y10 Z0.2\nG28\nG1 X20\n;WIPE_START\nG1 X21\n;WIPE_END\n\
             G1 X30 E0.3\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    // Homing makes the next move a jump and a sync.
    assert_eq!(m.moves[1].flags, move_flags::JUMP | move_flags::SYNC);
    assert_eq!(m.moves[2].flags, move_flags::WIPE);
    assert_eq!(m.moves[3].flags, 0, "the wipe is over");
    // The wipe marker suppresses deposition, so only the last move deposits.
    assert_eq!(m.segment_moves, vec![vec![3u32]]);
}

#[test]
fn arcs_log_their_pieces() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\nG1 X10 Y0 Z0.2\nG3 X-10 Y0 I-10 J0 E2 F600\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    assert!(m.moves.len() > 10, "{}", m.moves.len());
    let last = m.moves.len() - 1;
    // The travel comes first, then the arc's pieces, all but the last one marked as an inner piece.
    assert!(m.moves[1..last].iter().all(|mv| mv.flags & move_flags::ARC != 0));
    assert_eq!(m.moves[last].flags & move_flags::ARC, 0);
    assert_eq!(m.moves[0].to, [10.0, 0.0, 0.2]);
    assert!((m.moves[last].to[0] + 10.0).abs() < 1e-4);
    // The pieces share the e of the whole arc.
    let e: f32 = m.moves[1..].iter().map(|mv| mv.e).sum();
    assert!((e - 2.0).abs() < 1e-4, "{e}");
    // Every deposited segment belongs to one piece and ends where that piece ends.
    assert_eq!(m.segment_moves[0].len(), p.layers[0].segments.len());
    for (i, seg) in p.layers[0].segments.iter().enumerate() {
        let mv = m.moves[m.segment_moves[0][i] as usize];
        assert!((mv.to[0] - seg.b[0]).abs() < 1e-4 && (mv.to[1] - seg.b[1]).abs() < 1e-4, "{i}: {mv:?} {seg:?}");
    }
}

#[test]
fn z_hops_are_moves() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\nG1 X10 Y0 Z0.2 E0.4 F1800\nG1 Z0.6\nG1 X20\nG1 Z0.2\n\
             G1 X30 E0.4\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    let zs: Vec<f32> = summary(&p).iter().map(|s| s.0[2]).collect();
    assert_eq!(zs, vec![0.2, 0.6, 0.6, 0.2, 0.2]);
    assert_eq!(m.moves.len(), 5);
    // The hop moves deposit nothing; the two extrusions do, in order.
    assert_eq!(m.segment_moves, vec![vec![0u32, 4]]);
}

#[test]
fn arc_after_m400_syncs_once() {
    let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\nG1 X10 Y0 Z0.2\nM400\nG3 X-10 Y0 I-10 J0 E2 F600\n";
    let p = log(g);
    let m = p.motion.as_ref().expect("log");
    let last = m.moves.len() - 1;
    assert!(last > 3, "{last} pieces");
    assert_eq!(m.moves[0].flags, 0);
    // The sync describes the arc as a whole: it is on its first piece only.
    assert_eq!(m.moves[1].flags, move_flags::SYNC | move_flags::ARC);
    assert!(m.moves[2..].iter().all(|mv| mv.flags & move_flags::SYNC == 0));
}

#[test]
fn two_objects_keep_their_move_indices() {
    // Object A and object B are printed one after the other, so their layers share a Z and get merged.
    let mut g = String::from("; nozzle_diameter = 0.4\nG90\nM83\n");
    for layer in 0..3 {
        let z = 0.2 * (layer + 1) as f32;
        for x0 in [0.0f32, 100.0] {
            g.push_str(&format!(";LAYER_CHANGE\n;Z:{z:.3}\n;TYPE:External perimeter\n"));
            g.push_str(&format!("G1 X{x0:.1} Y0 Z{z:.3} F3000\n"));
            g.push_str(&format!("G1 X{:.1} Y0 E0.4 F1800\n", x0 + 10.0));
            g.push_str(&format!("G1 X{:.1} Y10 E0.4 F1800\n", x0 + 10.0));
        }
    }
    let p = log(&g);
    let m = p.motion.as_ref().expect("log");
    assert_eq!(p.layers.len(), 3);
    assert_eq!(m.segment_moves.len(), p.layers.len());
    for (li, l) in p.layers.iter().enumerate() {
        // Both objects print at this Z, so their layers were merged into one.
        assert_eq!(l.segments.len(), 4, "layer {li}");
        assert_eq!(m.segment_moves[li].len(), l.segments.len());
        for (si, seg) in l.segments.iter().enumerate() {
            let mv = m.moves[m.segment_moves[li][si] as usize];
            assert!((mv.to[0] - seg.b[0]).abs() < 1e-4 && (mv.to[1] - seg.b[1]).abs() < 1e-4, "{li}/{si}: {mv:?} {seg:?}");
            assert!(mv.e > 0.0);
        }
    }
    // Both objects are on the plate: the merged layer holds the segments of A and then of B.
    let xs: Vec<f32> = p.layers[0].segments.iter().map(|s| s.b[0]).collect();
    assert!(xs[0] < 20.0 && xs[1] < 20.0 && xs[2] > 100.0 && xs[3] > 100.0, "{xs:?}");
}

/// Everything the report says, for comparing two parses.
fn report_key(p: &gcode::Toolpaths) -> String {
    format!("{:?}", p.report)
}

/// Same layers, segments, travels and report with the log on and off; the log matches the segments.
fn check_demo(name: &str) {
    let Some(path) = demo(name) else {
        eprintln!("skipping: {name} not found");
        return;
    };
    let on = read(&path, true);
    let off = read(&path, false);
    assert_eq!(on.layers.len(), off.layers.len(), "{name}: layers");
    assert_eq!(report_key(&on), report_key(&off), "{name}: report");
    for (i, (a, b)) in on.layers.iter().zip(&off.layers).enumerate() {
        assert_eq!(a.z_top, b.z_top, "{name}: layer {i} z");
        assert_eq!(a.height, b.height, "{name}: layer {i} height");
        assert_eq!(a.segments.len(), b.segments.len(), "{name}: layer {i} segments");
        assert_eq!(a.travels.len(), b.travels.len(), "{name}: layer {i} travels");
        for (j, (x, y)) in a.segments.iter().zip(&b.segments).enumerate() {
            assert_eq!(x, y, "{name}: layer {i} segment {j}");
        }
        for (j, (x, y)) in a.travels.iter().zip(&b.travels).enumerate() {
            assert_eq!(x, y, "{name}: layer {i} travel {j}");
        }
    }

    let m = on.motion.as_ref().expect("motion log");
    assert_eq!(m.segment_moves.len(), on.layers.len(), "{name}: one list per layer");
    let mut segments = 0usize;
    for (li, l) in on.layers.iter().enumerate() {
        assert_eq!(m.segment_moves[li].len(), l.segments.len(), "{name}: layer {li}");
        for (si, seg) in l.segments.iter().enumerate() {
            let mv = m.moves[m.segment_moves[li][si] as usize];
            assert!((mv.to[0] - seg.b[0]).abs() < 1e-4 && (mv.to[1] - seg.b[1]).abs() < 1e-4, "{name}: {li}/{si}");
            assert!(mv.e > 0.0, "{name}: {li}/{si} deposits");
            segments += 1;
        }
    }
    assert_eq!(segments, off.report.segments as usize, "{name}: every segment has a move");

    // All positive e, as volume, is what the report calls extruded.
    let area = std::f64::consts::PI * (off.header.filament_diameter as f64 * 0.5).powi(2);
    let pos_e: f64 = m.moves.iter().filter(|mv| mv.e > 0.0).map(|mv| mv.e as f64).sum();
    let v = pos_e * area;
    let rel = (v - off.report.extruded_mm3).abs() / off.report.extruded_mm3;
    assert!(rel < 1e-3, "{name}: log {v:.1} mm3 vs report {:.1} mm3", off.report.extruded_mm3);
    eprintln!("{name}: {} moves, {} states", m.moves.len(), m.states.len());
}

#[test]
fn demo_files_match_without_the_log() {
    for name in ["cube-simple.gcode.3mf", "benchy-medium.gcode.3mf"] {
        check_demo(name);
    }
}

#[test]
fn demo_file_big_matches_without_the_log() {
    check_demo("multi-color-big.gcode.3mf");
}

#[test]
fn garbage_never_panics_with_the_log() {
    let mut s: u64 = 0x1234_5678;
    let mut next = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 33) as u32
    };
    let words = [
        "G1",
        "G0",
        "G2",
        "G3",
        "G4",
        "G10",
        "G11",
        "G28",
        "G92",
        "X",
        "Y",
        "Z",
        "E",
        "F",
        "P",
        "S",
        "T",
        "R",
        "J",
        "I",
        "-",
        ".",
        "9",
        "1e9",
        "M400",
        "M204",
        "M205",
        "M201",
        "M203",
        "M220",
        "M106",
        "M107",
        "M104",
        "M140",
        "M190",
        "SET_VELOCITY_LIMIT",
        "ACCEL=1",
        ";",
        "\n",
        " ",
        "T",
        "M600",
        "G91",
        "NaN",
        "inf",
    ];
    for _ in 0..300 {
        let mut text = String::new();
        for _ in 0..(next() % 400) {
            text.push_str(words[(next() as usize) % words.len()]);
            if next() % 3 == 0 {
                text.push_str(&format!("{}", next() % 1000));
            }
        }
        let _ = gcode::read_bytes(text.as_bytes(), &opts(true), &(), &Cancel::new());
        let raw: Vec<u8> = (0..(next() % 2000)).map(|_| next() as u8).collect();
        let _ = gcode::read_bytes(&raw, &opts(true), &(), &Cancel::new());
    }
}
