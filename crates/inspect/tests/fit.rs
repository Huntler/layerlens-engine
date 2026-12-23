//! Parts of known size put together: the measured fit is the one they were made with.

use std::sync::Arc;

use layerlens_beads::{Bead, BeadPrint, Part, Placement, build};
use layerlens_inspect::{FitPart, Joint, Tolerances, Verdict, measure};
use layerlens_toolpath::{Cancel, Feature};

const W: f32 = 0.45;
const H: f32 = 0.2;

/// A square ring of walls between two half sizes, `layers` high, its middle at (50, 50).
fn ring(inner: f32, outer: f32, layers: usize) -> BeadPrint {
    let mut print = BeadPrint { layer_starts: vec![0], ..Default::default() };
    let step = W - 0.2146 * H;
    let count = ((outer - inner - W) / step).round().max(0.0) as usize;
    for l in 0..layers {
        let z = (l as f32 + 0.5) * H;
        for k in 0..=count {
            let r = outer - 0.5 * W - (outer - inner - W) * k as f32 / count.max(1) as f32;
            let corners = [[-r, -r], [r, -r], [r, r], [-r, r], [-r, -r]].map(|c| [50.0 + c[0], 50.0 + c[1], z]);
            for c in corners.windows(2) {
                print.beads.push(Bead {
                    a: c[0],
                    b: c[1],
                    width: [W; 2],
                    height: [H; 2],
                    joint: [0.0; 2],
                    layer: l as u16,
                    filament: 0,
                    feature: if k == 0 || k == count { Feature::OuterWall } else { Feature::InnerWall } as u8,
                    flags: 0,
                    gloss: 128,
                });
            }
        }
        print.layer_starts.push(print.beads.len() as u32);
        print.layers.push([z + 0.5 * H, H]);
        print.layer_time.push(1.0);
    }
    print
}

fn part(print: &BeadPrint, placement: Placement) -> Part {
    Part { bvh: Arc::new(build(print, &Default::default(), &Cancel::new()).expect("a tree")), placement }
}

/// A peg in a hole with `plan` and `real` mm of room on each side.
fn peg(plan: f32, real: f32, flexible: bool) -> Joint {
    let hole = part(&ring(5.0, 9.0, 40), Placement::IDENTITY);
    let peg = |room: f32| part(&ring(0.3, 5.0 - room, 40), Placement::IDENTITY.moved([0.0, 0.0, 0.04]));
    let parts = [FitPart { plan: hole.clone(), print: hole, flexible: false }, FitPart { plan: peg(plan), print: peg(real), flexible }];
    let mut joints = measure(&parts, &(), &Cancel::new()).expect("not cancelled");
    assert_eq!(joints.len(), 1);
    joints.remove(0)
}

#[test]
fn a_peg_has_the_room_it_was_given() {
    for room in [0.1, 0.2, 0.35] {
        let j = peg(room, room, false);
        assert_eq!(j.print.press, 0.0);
        for play in [j.print.play[0], j.print.play[1]] {
            let play = play.expect("held on both sides");
            assert!((play - 2.0 * room).abs() < 0.06, "{play} of {}", 2.0 * room);
        }
        assert_eq!(j.print.play[2], None);
    }
}

#[test]
fn a_peg_that_came_out_too_thick_does_not_fit() {
    let t = Tolerances::default();
    let j = peg(0.1, -0.25, false);
    assert!((j.print.press - 0.25).abs() < 0.05 && j.plan.press == 0.0, "{:?} {:?}", j.plan, j.print);
    assert_eq!(j.verdict(&t), Verdict::Clash);
    assert_eq!(peg(-0.25, -0.25, false).verdict(&t), Verdict::Overlap);
    assert_eq!(peg(0.1, -0.1, false).verdict(&t), Verdict::Tight);
    assert_eq!(peg(0.1, 0.1, false).verdict(&t), Verdict::Good);
    assert_eq!(peg(0.1, 0.4, false).verdict(&t), Verdict::Loose);
    assert_eq!(peg(-0.25, -0.25, true).verdict(&t), Verdict::Squeezed);
}

/// Two blocks side by side that overlap a little only push each other away.
#[test]
fn an_overlap_on_one_side_is_no_clash() {
    let block = ring(0.3, 5.0, 40);
    let upright = Placement([[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 54.0], [0.0, 1.0, 0.0, -46.0]]);
    for turned in [false, true] {
        let at = if turned { upright } else { Placement::IDENTITY };
        let a = part(&block, at);
        let b = part(&block, at.moved([9.9, 0.0, 0.0]));
        let parts = [a, b].map(|p| FitPart { plan: p.clone(), print: p, flexible: false });
        let joints = measure(&parts, &(), &Cancel::new()).expect("not cancelled");
        let j = &joints[0];
        assert!(j.print.press == 0.0 && (j.print.seat[0] - 0.1).abs() < 0.03, "{:?}", j.print);
        assert!(j.normal[0] > 0.99 && (j.at[0] - 54.95).abs() < 0.1, "{:?} {:?}", j.normal, j.at);
        // 10 mm along and 8 mm up.
        assert!(j.area > 55.0 && j.area < 100.0, "{}", j.area);
    }
}

#[test]
fn parts_apart_make_no_joint() {
    let block = part(&ring(0.3, 5.0, 10), Placement::IDENTITY);
    let far = Part { placement: Placement::IDENTITY.moved([11.0, 0.0, 0.0]), ..block.clone() };
    let parts = [block, far].map(|p| FitPart { plan: p.clone(), print: p, flexible: false });
    assert!(measure(&parts, &(), &Cancel::new()).expect("not cancelled").is_empty());
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(measure(&[parts[0].clone(), parts[0].clone()], &(), &cancel).is_none());
}

/// A lid that sinks in by a hair lies on a thin shell: its inner side is no second contact.
#[test]
fn a_thin_shell_is_touched_from_outside_only() {
    let mut shell = ring(5.0, 9.0, 3);
    // Three layers with nothing below, as over sparse infill.
    shell.beads.iter_mut().for_each(|b| (b.a[2], b.b[2]) = (b.a[2] + 2.0, b.b[2] + 2.0));
    for sunk in [0.0, 0.03] {
        let parts = [part(&shell, Placement::IDENTITY), part(&ring(5.0, 9.0, 10), Placement::IDENTITY.moved([0.0, 0.0, 2.6 - sunk]))];
        let joints = measure(&parts.map(|p| FitPart { plan: p.clone(), print: p, flexible: false }), &(), &Cancel::new()).expect("not cancelled");
        assert!(joints[0].print.press == 0.0 && joints[0].print.gap[0] > -0.05, "{:?}", joints[0].print);
    }
}

/// Loose lines in the hole are in the way, but no reason to print the part again.
#[test]
fn a_clump_in_the_way_is_a_spot() {
    let (hole, peg) = (ring(5.0, 9.0, 60), ring(0.3, 4.8, 60));
    let mut print = hole.clone();
    let pattern = print.beads[0];
    // A clump on each side, 1 mm high.
    for (x, y, k) in (0..5).flat_map(|k| [(51.0, 45.2, k), (48.0, 54.8, k)]) {
        let z = 4.7 + H * k as f32;
        print.beads.push(Bead { a: [x, y, z], b: [x + 1.8, y, z], layer: 59, ..pattern });
        *print.layer_starts.last_mut().expect("layers") += 1;
    }
    let up = Placement::IDENTITY.moved([0.0, 0.0, 0.04]);
    let parts = [
        FitPart { plan: part(&hole, Placement::IDENTITY), print: part(&print, Placement::IDENTITY), flexible: false },
        FitPart { plan: part(&peg, up), print: part(&peg, up), flexible: false },
    ];
    let joints = measure(&parts, &(), &Cancel::new()).expect("not cancelled");
    let t = Tolerances::default();
    assert_eq!(joints[0].verdict(&t), Verdict::Blocked, "{:?} {}", joints[0].print, joints[0].blocked(&t));
    assert!(joints[0].blocked(&t) > 0.0 && (joints[0].at[2] - 5.1).abs() < 0.8, "{:?}", joints[0].at);
}
