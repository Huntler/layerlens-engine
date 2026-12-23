//! Known flaws are found, where they are, and a print as planned has none.

use std::path::PathBuf;
use std::sync::Arc;

use layerlens_beads::{Bead, BeadPrint, Bvh, FALLEN, Part, Placement, STRING, build, nominal};
use layerlens_gcode::{Cancel, Options, read_bytes, read_path, synth};
use layerlens_inspect::{Finding, Kind, Looks, Severity, find, look, probe};
use layerlens_simulate::{config::SimConfig, simulate};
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

fn demo(name: &str) -> Option<(Toolpaths, BeadPrint)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demo_assets").join(name);
    let paths = path.exists().then(|| read_path(&path, &Options { motion_log: true, ..Default::default() }, &(), &Cancel::new()).expect("reads"))?;
    let print = simulate(&paths, &SimConfig::default(), &(), &Cancel::new()).expect("simulates");
    Some((paths, print))
}

fn worst(name: &str) -> Option<Vec<Finding>> {
    let (paths, print) = demo(name)?;
    let mut found = find(&print, &tree(&nominal(&paths)), &Cancel::new()).expect("not cancelled").findings;
    let part = Part { bvh: Arc::new(tree(&print)), placement: Placement::IDENTITY };
    found.iter_mut().for_each(|f| look(&Looks::default(), std::slice::from_ref(&part), f));
    Some(found)
}

/// The slab without supports fails, the prints that work do not.
#[test]
fn only_the_failed_print_is_severe() {
    if let Some(found) = worst("overhang-fail.gcode.3mf") {
        assert!(found.iter().any(|f| f.kind == Kind::Fallen && f.severity == Severity::Severe && f.length > 1000.0));
    }
    for name in ["cube-simple.gcode.3mf", "benchy-medium.gcode.3mf"] {
        let Some(found) = worst(name) else { continue };
        let bad: Vec<_> = found.iter().filter(|f| f.severity == Severity::Severe).collect();
        assert!(bad.is_empty(), "{name}: {bad:?}");
    }
}
