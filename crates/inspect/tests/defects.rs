//! Known flaws are found, where they are, and a print as planned has none.

use std::path::PathBuf;
use std::sync::Arc;

use layerlens_beads::{Bead, BeadPrint, Bvh, FALLEN, Note, NoteKind, Part, Placement, STRING, build, nominal};
use layerlens_gcode::{Cancel, Options, read_bytes, read_path, synth};
use layerlens_inspect::{Finding, Kind, Looks, Severity, find, look, probe};
use layerlens_simulate::{
    config::{Method, SimConfig},
    simulate,
};
use layerlens_toolpath::{Feature, Toolpaths};

fn tree(print: &BeadPrint) -> Bvh {
    build(print, &Default::default(), &Cancel::new()).expect("a tree")
}

fn cylinder() -> BeadPrint {
    let g = synth::cylinder(20.0, 8.0, [50.0, 50.0]);
    nominal(&read_bytes(g.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("parses"))
}

fn wall(b: &Bead) -> bool {
    b.feature == Feature::OuterWall as u8
}

/// The findings after `change` was done to the outer wall of layer 20 where x > 55.
fn spoiled(change: impl Fn(&mut Bead)) -> Vec<Finding> {
    let plan = cylinder();
    let mut print = plan.clone();
    print.beads.iter_mut().filter(|b| wall(b) && b.layer == 20 && b.a[0].min(b.b[0]) > 55.0).for_each(change);
    let found = find(&print, &tree(&plan), &Cancel::new()).expect("not cancelled");
    assert_eq!(found.marks.len(), print.beads.len());
    for (b, mark) in print.beads.iter().zip(&found.marks) {
        assert!(*mark == 0 || b.layer == 20, "{b:?}");
    }
    assert!(found.findings.is_empty() || found.marks.iter().any(|m| *m > 0));
    found.findings
}

#[test]
fn a_print_as_planned_has_no_flaws() {
    assert!(spoiled(|_| ()).is_empty());
}

#[test]
fn every_flaw_gets_its_name_and_size() {
    let only = |kind: Kind, value: f32, severity: Severity, change: &dyn Fn(&mut Bead)| {
        let found = spoiled(change);
        assert!(!found.is_empty(), "{kind:?} not found");
        for f in &found {
            assert!((f.kind, f.severity) == (kind, severity) && (f.value - value).abs() < 0.03, "{f:?}");
            assert!(f.layers == [20, 20] && f.at[0] > 55.0, "{f:?}");
        }
    };
    let down = |dz: f32| {
        move |b: &mut Bead| {
            b.a[2] += dz;
            b.b[2] += dz;
        }
    };
    only(Kind::Sag, 0.4, Severity::Moderate, &down(-0.4));
    only(Kind::Lifted, 0.4, Severity::Moderate, &down(0.4));
    only(Kind::Shift, 0.25, Severity::Moderate, &|b| {
        b.a[0] += 0.25;
        b.b[0] += 0.25;
    });
    let found = spoiled(|b| b.width = b.width.map(|w| w * 0.3));
    assert!(found.iter().any(|f| f.kind == Kind::Thin && f.severity == Severity::Severe), "{found:?}");
    let found = spoiled(|b| b.width = b.width.map(|w| w * 1.7));
    assert!(found.iter().any(|f| f.kind == Kind::Blob && f.severity == Severity::Moderate), "{found:?}");
}

/// In a closed surface one line may have what its neighbour lacks, but not all of them too little.
#[test]
fn a_surface_counts_as_a_whole() {
    let line = |k: usize, width: f32| Bead {
        a: [10.0, 10.0 + 0.45 * k as f32, 0.1],
        b: [20.0, 10.0 + 0.45 * k as f32, 0.1],
        width: [width; 2],
        height: [0.2; 2],
        feature: Feature::Bottom as u8,
        flags: 0,
        ..cylinder().beads[0]
    };
    // In pieces as short as the simulation makes them.
    let surface = |width: &dyn Fn(usize) -> f32| {
        let pieces = |b: Bead| {
            (0..40).map(move |i| Bead { a: [10.0 + 0.25 * i as f32, b.a[1], 0.1], b: [10.25 + 0.25 * i as f32, b.b[1], 0.1], layer: 0, ..b })
        };
        let beads: Vec<Bead> = (0..20).flat_map(|k| pieces(line(k, width(k)))).collect();
        BeadPrint { layer_starts: vec![0, beads.len() as u32], layers: vec![[0.2, 0.2]], beads, ..cylinder() }
    };
    let plan = tree(&surface(&|_| 0.45));
    let found = |width: &dyn Fn(usize) -> f32| find(&surface(width), &plan, &Cancel::new()).expect("not cancelled").findings;
    let split = found(&|k| if k % 2 == 0 { 0.75 } else { 0.15 });
    assert!(split.iter().all(|f| f.kind != Kind::Thin && f.kind != Kind::Blob), "{split:?}");
    let thin = found(&|_| 0.25);
    assert!(thin.iter().any(|f| f.kind == Kind::Thin && f.severity >= Severity::Moderate), "{thin:?}");
}

#[test]
fn what_fell_is_no_string() {
    let fell = spoiled(|b| {
        b.flags = STRING | FALLEN;
        b.a[2] -= 2.0;
        b.b[2] -= 2.0;
    });
    assert!(fell.iter().all(|f| f.kind == Kind::Fallen), "{fell:?}");
    let thread = spoiled(|b| (b.flags, b.feature) = (STRING, Feature::Other as u8));
    assert!(!thread.is_empty() && thread.iter().all(|f| f.kind == Kind::Strings), "{thread:?}");
}

#[test]
fn a_flaw_is_seen_from_its_side() {
    let part = Part { bvh: Arc::new(tree(&cylinder())), placement: Placement::IDENTITY };
    let mut finding = spoiled(|b| {
        b.a[2] -= 0.4;
        b.b[2] -= 0.4;
    })
    .remove(0);
    look(&Looks::default(), std::slice::from_ref(&part), &mut finding);
    assert!(!finding.hidden && finding.view[0] > 0.5, "{finding:?}");
    // In the middle of the infill it hides, and counts less.
    let mut inside = Finding { at: [53.0, 50.0, 4.0], spots: Vec::new(), ..finding.clone() };
    look(&Looks::default(), &[part], &mut inside);
    assert!(inside.hidden && inside.severity == Severity::Minor, "{inside:?}");
}

#[test]
fn a_probe_measures_the_line_it_touches() {
    let plan = cylinder();
    let mut print = plan.clone();
    print.beads.iter_mut().filter(|b| wall(b) && b.layer == 20).for_each(|b| b.width = b.width.map(|w| w + 0.1));
    let b = *print.beads.iter().find(|b| wall(b) && b.layer == 20).expect("a wall");
    let at = [0, 1, 2].map(|i| 0.5 * (b.a[i] + b.b[i]));
    let p = probe(&tree(&print), &tree(&plan), &print.layers, at).expect("a line");
    let was = p.plan.expect("planned");
    assert!(p.layer == 20 && p.feature == Feature::OuterWall && (p.size[0] - was.size[0] - 0.1).abs() < 1e-3, "{p:?}");
    assert!(was.aside < 0.01 && was.up.abs() < 1e-3 && was.flow > 0.15, "{was:?}");
    assert!(probe(&tree(&print), &tree(&plan), &print.layers, [0.0; 3]).is_none());
}

fn demo(name: &str, seed: u64) -> Option<(Toolpaths, BeadPrint)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demo_assets").join(name);
    let paths = path.exists().then(|| read_path(&path, &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("reads"))?;
    // Whole prints many times over: the flow of the melt would take an hour.
    let print = simulate(&paths, &SimConfig { seed, method: Method::Process, ..Default::default() }, &(), &Cancel::new()).expect("simulates");
    Some((paths, print))
}

fn worst(name: &str, seed: u64) -> Option<Vec<Finding>> {
    let (paths, print) = demo(name, seed)?;
    let mut found = find(&print, &tree(&nominal(&paths)), &Cancel::new()).expect("not cancelled").findings;
    let part = Part { bvh: Arc::new(tree(&print)), placement: Placement::IDENTITY };
    found.iter_mut().for_each(|f| look(&Looks::default(), std::slice::from_ref(&part), f));
    Some(found)
}

/// What the simulation noticed becomes a finding when it is bad enough, and an even shrinkage is one and not one per wall.
#[test]
fn notes_become_findings() {
    let plan = cylinder();
    let mut print = plan.clone();
    let note = |kind, value| Note { kind, at: [50.0, 50.0, 2.0], layers: [10, 12], value };
    print.notes = vec![
        note(NoteKind::Weak, 0.85),
        note(NoteKind::Bump, 0.05),
        note(NoteKind::Knocked, 30.0),
        note(NoteKind::Shrunk, 0.02),
        note(NoteKind::Support, 0.5),
    ];
    let small = |p: [f32; 3]| [50.0 + (p[0] - 50.0) * 0.98, 50.0 + (p[1] - 50.0) * 0.98, 2.0 + (p[2] - 2.0) * 0.98];
    print.beads.iter_mut().for_each(|b| (b.a, b.b) = (small(b.a), small(b.b)));
    let found = find(&print, &tree(&plan), &Cancel::new()).expect("not cancelled").findings;
    let got: Vec<(Kind, Severity)> = found.iter().map(|f| (f.kind, f.severity)).collect();
    assert_eq!(
        got,
        [(Kind::Knocked, Severity::Severe), (Kind::Shrunk, Severity::Severe), (Kind::Weak, Severity::Moderate), (Kind::Fused, Severity::Minor)]
    );
    assert!(found[2].bounds.max[0] > 55.0 && found[2].layers == [10, 12]);
}

/// The slab without supports fails, the prints that work do not. How deep the Benchy's roof sags is partly luck and near the
/// limit, so most of the seeds count and not one of them.
#[test]
fn only_the_failed_print_is_severe() {
    if let Some(found) = worst("overhang-fail.gcode.3mf", 1) {
        // How the fallen plastic lies, and so in how many findings, is luck too: the last digit of a logarithm changes it.
        let fallen: f32 = found.iter().filter(|f| f.severity == Severity::Severe && f.kind == Kind::Fallen).map(|f| f.length).sum();
        assert!(fallen > 100.0, "{fallen} mm: {found:?}");
    }
    for name in ["cube-simple.gcode.3mf", "benchy-medium.gcode.3mf"] {
        let runs: Vec<Vec<Finding>> = (1..=5).filter_map(|seed| worst(name, seed)).collect();
        let bad: Vec<Vec<&Finding>> = runs.iter().map(|r| r.iter().filter(|f| f.severity == Severity::Severe).collect()).collect();
        assert!(2 * bad.iter().filter(|b| !b.is_empty()).count() <= runs.len(), "{name}: {bad:?}");
        assert!(bad.iter().flatten().all(|f| f.kind == Kind::Sag), "{name}: {bad:?}");
    }
}
