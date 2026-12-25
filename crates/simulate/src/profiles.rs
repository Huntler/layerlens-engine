//! What is known about common printers, for the values the config leaves at their default. The numbers are estimates from
//! the way the machines are built, unless a comment says otherwise.

use layerlens_toolpath::Header;

use crate::config::{Axis, Printer};

/// One family of printers.
struct Profile {
    /// Parts of the name in the file, lower case.
    names: &'static [&'static str],
    /// Resonance of X and Y, Hz.
    rings: [f32; 2],
    damping: f32,
    z_pitch_mm: f32,
    bed_mass_g: f32,
    bowden_mm: f32,
    closed: bool,
    /// How well its pressure advance follows the melt. Bambu Lab's does unless `M900 L1000 M10` makes it linear (its staff,
    /// forum.bambulab.com/t/892); how closely is not published.
    curve: f32,
}

const PROFILES: &[Profile] = &[
    Profile {
        names: &["x1 ", "x1c", "x1e", "x2d", "p1s", "p2s", "h2"],
        rings: [62.0, 48.0],
        damping: 0.1,
        z_pitch_mm: 4.0,
        bed_mass_g: 1200.0,
        bowden_mm: 0.0,
        closed: true,
        curve: 1.0,
    },
    Profile { names: &["p1p"], rings: [62.0, 48.0], damping: 0.1, z_pitch_mm: 4.0, bed_mass_g: 1200.0, bowden_mm: 0.0, closed: false, curve: 1.0 },
    Profile { names: &["a1 mini"], rings: [60.0, 45.0], damping: 0.1, z_pitch_mm: 8.0, bed_mass_g: 500.0, bowden_mm: 0.0, closed: false, curve: 1.0 },
    Profile {
        names: &["bambu lab a1"],
        rings: [52.0, 38.0],
        damping: 0.1,
        z_pitch_mm: 8.0,
        bed_mass_g: 900.0,
        bowden_mm: 0.0,
        closed: false,
        curve: 1.0,
    },
    Profile { names: &["voron"], rings: [65.0, 50.0], damping: 0.08, z_pitch_mm: 8.0, bed_mass_g: 1500.0, bowden_mm: 0.0, closed: true, curve: 0.0 },
    Profile { names: &["k1"], rings: [60.0, 48.0], damping: 0.1, z_pitch_mm: 8.0, bed_mass_g: 900.0, bowden_mm: 0.0, closed: true, curve: 0.0 },
    Profile {
        names: &["mk4", "mk3"],
        rings: [55.0, 38.0],
        damping: 0.1,
        z_pitch_mm: 8.0,
        bed_mass_g: 900.0,
        bowden_mm: 0.0,
        closed: false,
        curve: 0.0,
    },
    Profile {
        names: &["ender-3 v3"],
        rings: [52.0, 40.0],
        damping: 0.1,
        z_pitch_mm: 8.0,
        bed_mass_g: 800.0,
        bowden_mm: 0.0,
        closed: false,
        curve: 0.0,
    },
    Profile {
        names: &["ender", "cr-10"],
        rings: [42.0, 34.0],
        damping: 0.12,
        z_pitch_mm: 8.0,
        bed_mass_g: 800.0,
        bowden_mm: 400.0,
        closed: false,
        curve: 0.0,
    },
];

/// The printer the file names, as far as the config does not say otherwise, and whether it is closed.
pub(crate) fn fit(printer: &Printer, header: &Header) -> (Printer, bool) {
    let name =
        ["printer_model", "printer_settings_id"].iter().filter_map(|k| header.pairs.get(*k)).fold(String::new(), |s, v| s + v + " ").to_lowercase();
    let Some(p) = PROFILES.iter().find(|p| p.names.iter().any(|n| name.contains(n))) else { return (*printer, false) };
    let usual = Printer::default();
    let or = |now: f32, usual: f32, known: f32| if now == usual { known } else { now };
    let axis = |now: Axis, usual: Axis, hz: f32| Axis {
        frequency_hz: or(now.frequency_hz, usual.frequency_hz, hz),
        damping: or(now.damping, usual.damping, p.damping),
    };
    let fitted = Printer {
        x: axis(printer.x, usual.x, p.rings[0]),
        y: axis(printer.y, usual.y, p.rings[1]),
        z_pitch_mm: or(printer.z_pitch_mm, usual.z_pitch_mm, p.z_pitch_mm),
        bed_mass_g: or(printer.bed_mass_g, usual.bed_mass_g, p.bed_mass_g),
        bowden_mm: or(printer.bowden_mm, usual.bowden_mm, p.bowden_mm),
        advance_curve: printer.advance_curve.or(Some(p.curve)),
        ..*printer
    };
    (fitted, p.closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_printer_brings_its_values_but_the_config_wins() {
        let mut header = Header::default();
        assert_eq!(fit(&Printer::default(), &header).0, Printer::default());
        header.pairs.insert("printer_model".into(), "Bambu Lab P1S".into());
        let mut printer = Printer { z_pitch_mm: 5.0, ..Default::default() };
        printer.y.frequency_hz = 30.0;
        let (fitted, closed) = fit(&printer, &header);
        assert!(closed && fitted.x.frequency_hz == 62.0 && fitted.y.frequency_hz == 30.0 && fitted.z_pitch_mm == 5.0);
        assert_eq!(fitted.advance_curve, Some(1.0));
        assert_eq!(fit(&Printer { advance_curve: Some(0.0), ..printer }, &header).0.advance_curve, Some(0.0));
        header.pairs.insert("printer_model".into(), "Creality Ender-3".into());
        assert!(fit(&Printer::default(), &header).0.bowden_mm > 100.0);
    }
}
