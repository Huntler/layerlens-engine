//! # layerlens-optics
//!
//! The filament optics model of LayerLens (no GPU, no UI):
//!
//! - colour maths: sRGB ↔ linear, CIELAB, ΔE;
//! - filaments with a transmission distance (TD) and a surface type;
//! - per-channel absorption, Beer–Lambert transmission and the front-lit "over" fold of stacked layers;
//! - the filament library (built-in presets plus a user TOML file).
#![deny(missing_docs)]

use serde::{Deserialize, Serialize};

/// Surface finish of a filament; sets roughness and sheen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    /// Matte, roughness 0.75.
    Matte,
    /// Basic, roughness 0.45.
    #[default]
    Basic,
    /// Silk, roughness 0.25 with an anisotropic sheen along the lines.
    Silk,
    /// Translucent, roughness 0.30 with more pronounced transport.
    Translucent,
}

impl Surface {
    /// All surfaces in display order.
    pub const ALL: [Surface; 4] = [Surface::Matte, Surface::Basic, Surface::Silk, Surface::Translucent];

    /// GGX roughness.
    pub fn roughness(self) -> f32 {
        match self {
            Surface::Matte => 0.75,
            Surface::Basic => 0.45,
            Surface::Silk => 0.25,
            Surface::Translucent => 0.30,
        }
    }
    /// Upper-case label.
    pub fn label(self) -> &'static str {
        match self {
            Surface::Matte => "MATTE",
            Surface::Basic => "BASIC",
            Surface::Silk => "SILK",
            Surface::Translucent => "TRANSLUCENT",
        }
    }
    /// Parses a lower- or upper-case name.
    pub fn parse(s: &str) -> Option<Surface> {
        Surface::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(s.trim()))
    }
    /// A stable id for GPU tables.
    pub fn id(self) -> u32 {
        self as u32
    }
}

/// A filament: colour, transmission distance and surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filament {
    /// Display name, for example "PLA Basic Jade White".
    pub name: String,
    /// sRGB colour.
    #[serde(with = "hex")]
    pub color: [u8; 3],
    /// Transmission distance in mm: the thickness at which 5% of the light still gets through.
    pub td_mm: f32,
    /// Surface finish.
    #[serde(default)]
    pub surface: Surface,
    /// Whether the TD was estimated from lightness instead of measured.
    #[serde(default)]
    pub td_estimated: bool,
    /// Where the values come from ("built-in", "header", "library", "user").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl Filament {
    /// A filament with an estimated TD.
    pub fn from_color(name: impl Into<String>, color: [u8; 3]) -> Filament {
        Filament { name: name.into(), color, td_mm: estimate_td(color), surface: Surface::Basic, td_estimated: true, source: None }
    }
    /// Linear-light colour.
    pub fn linear(&self) -> [f32; 3] {
        srgb8_to_linear(self.color)
    }
    /// Absorption per mm per channel.
    pub fn absorption(&self) -> [f32; 3] {
        absorption(self.linear(), self.td_mm)
    }
    /// "#RRGGBB".
    pub fn hex(&self) -> String {
        to_hex(self.color)
    }
}

mod hex {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(c: &[u8; 3], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::to_hex(*c))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 3], D::Error> {
        let s = String::deserialize(d)?;
        super::parse_hex(&s).ok_or_else(|| serde::de::Error::custom(format!("bad colour {s:?}")))
    }
}

/// "#RRGGBB" from sRGB bytes.
pub fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Parses "#RRGGBB" / "RRGGBB" / "#RRGGBBAA".
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 && s.len() != 8 {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

/// sRGB transfer function, one channel in [0, 1].
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Inverse sRGB transfer function.
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB bytes to linear RGB.
pub fn srgb8_to_linear(c: [u8; 3]) -> [f32; 3] {
    c.map(|x| srgb_to_linear(x as f32 / 255.0))
}

/// Linear RGB to sRGB bytes.
pub fn linear_to_srgb8(c: [f32; 3]) -> [u8; 3] {
    c.map(|x| (linear_to_srgb(x) * 255.0 + 0.5) as u8)
}

/// Linear RGB (D65) to CIELAB.
pub fn linear_to_lab(c: [f32; 3]) -> [f32; 3] {
    let x = 0.4124564 * c[0] + 0.3575761 * c[1] + 0.1804375 * c[2];
    let y = 0.2126729 * c[0] + 0.7151522 * c[1] + 0.0721750 * c[2];
    let z = 0.0193339 * c[0] + 0.119_192 * c[1] + 0.9503041 * c[2];
    let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIE76 colour difference between two Lab colours.
pub fn delta_e76(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// CIEDE2000 colour difference between two Lab colours.
pub fn delta_e2000(lab1: [f32; 3], lab2: [f32; 3]) -> f32 {
    use std::f64::consts::PI;
    let (l1, a1, b1) = (lab1[0] as f64, lab1[1] as f64, lab1[2] as f64);
    let (l2, a2, b2) = (lab2[0] as f64, lab2[1] as f64, lab2[2] as f64);
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cb = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = (a1p * a1p + b1 * b1).sqrt();
    let c2p = (a2p * a2p + b2 * b2).sqrt();
    let hp = |b: f64, a: f64| {
        if b == 0.0 && a == 0.0 {
            0.0
        } else {
            let h = b.atan2(a).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let h1p = hp(b1, a1p);
    let h2p = hp(b2, a2p);
    let dlp = l2 - l1;
    let dcp = c2p - c1p;
    let dhp = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhp_big = 2.0 * (c1p * c2p).sqrt() * (dhp.to_radians() / 2.0).sin();
    let lbp = (l1 + l2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hbp = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hbp - 30.0).to_radians().cos() + 0.24 * (2.0 * hbp).to_radians().cos() + 0.32 * (3.0 * hbp + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hbp - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hbp - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lbp - 50.0).powi(2) / (20.0 + (lbp - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dtheta * PI / 180.0).sin() * rc;
    let v = (dlp / sl).powi(2) + (dcp / sc).powi(2) + (dhp_big / sh).powi(2) + rt * (dcp / sc) * (dhp_big / sh);
    v.max(0.0).sqrt() as f32
}

/// ΔE2000 between two sRGB colours.
pub fn delta_e_srgb(a: [u8; 3], b: [u8; 3]) -> f32 {
    delta_e2000(linear_to_lab(srgb8_to_linear(a)), linear_to_lab(srgb8_to_linear(b)))
}

/// Estimates TD from lightness when unknown: `0.6 + 5 · L*/100` mm.
pub fn estimate_td(color: [u8; 3]) -> f32 {
    let l = linear_to_lab(srgb8_to_linear(color))[0];
    0.6 + 5.0 * l / 100.0
}

/// Estimates the TD of a translucent filament as three times [`estimate_td`]. The five measured Panchroma translucent
/// PLAs lie at 2 to 4 times the estimate for solid colours.
pub fn estimate_translucent_td(color: [u8; 3]) -> f32 {
    3.0 * estimate_td(color)
}

/// Absorption per mm and channel: the brightest channel at the TD rate, darker channels faster.
pub fn absorption(linear: [f32; 3], td_mm: f32) -> [f32; 3] {
    let base = -(0.05f32.ln()) / td_mm.max(0.01);
    let m = linear[0].max(linear[1]).max(linear[2]);
    linear.map(|c| base * (1.0 + 1.5 * (m - c)))
}

/// Transmission through `t` mm: `exp(−k·t)` per channel.
pub fn transmission(k: [f32; 3], t: f32) -> [f32; 3] {
    k.map(|k| (-k * t).exp())
}

/// One front-lit layer of thickness `t` over what lies below: `c·(1 − T²) + below·T²`.
pub fn over(color: [f32; 3], k: [f32; 3], t: f32, below: [f32; 3]) -> [f32; 3] {
    let tr = transmission(k, t);
    [0, 1, 2].map(|i| {
        let t2 = tr[i] * tr[i];
        color[i] * (1.0 - t2) + below[i] * t2
    })
}

/// Front-lit colour of a stack, folded from the bottom up. `stack` is bottom → top as (filament, thickness mm);
/// `under` is the linear colour of what lies under the print.
pub fn column_color(stack: &[(&Filament, f32)], under: [f32; 3]) -> [f32; 3] {
    stack.iter().fold(under, |below, (f, t)| over(f.linear(), f.absorption(), *t, below))
}

/// The colour beneath prints in the book setting (white paper), linear.
pub const PAPER_UNDER: [f32; 3] = [0.82, 0.80, 0.75];

/// Error reading or writing a library file.
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// Filesystem error.
    #[error("couldn't access the filament library: {0}")]
    Io(#[from] std::io::Error),
    /// The TOML could not be parsed.
    #[error("couldn't read the filament library: {0}")]
    Parse(#[from] toml::de::Error),
    /// The TOML could not be written.
    #[error("couldn't write the filament library: {0}")]
    Write(#[from] toml::ser::Error),
}

/// A list of filaments with lookup by colour.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    /// The filaments, in display order.
    #[serde(default, rename = "filament")]
    pub filaments: Vec<Filament>,
}

/// Built-in filament presets.
///
/// The colours come from the makers' tables: Bambu Studio's colour table, Polymaker's wiki and Prusa's OpenPrintTag
/// database. The TDs of Panchroma and Prusament are the makers' own, the others are community measurements. The Bambu
/// translucent ones are estimates: the community lists only numbers near the end of the meter's scale, so PLA takes
/// 21 mm, what Polymaker measures for unpigmented PLA, and PETG 44 mm, Prusament's transparent orange. Clear PETG
/// reads 100, the end of the scale.
const BUILTIN: &[(&str, &str, f32, bool, Surface)] = &[
    ("PLA Basic Jade White", "#FFFFFF", 5.6, false, Surface::Basic),
    ("PLA Basic Black", "#000000", 0.6, false, Surface::Basic),
    ("PLA Basic Light Gray", "#D1D3D5", 1.7, false, Surface::Basic),
    ("PLA Basic Gray", "#8E9089", 3.0, false, Surface::Basic),
    ("PLA Basic Dark Gray", "#545454", 1.0, true, Surface::Basic),
    ("PLA Basic Blue Grey", "#5B6579", 3.08, false, Surface::Basic),
    ("PLA Basic Beige", "#F7E6DE", 8.0, false, Surface::Basic),
    ("PLA Basic Red", "#C12E1F", 4.0, false, Surface::Basic),
    ("PLA Basic Orange", "#FF6A13", 5.28, false, Surface::Basic),
    ("PLA Basic Yellow", "#F4EE2A", 6.0, false, Surface::Basic),
    ("PLA Basic Green", "#00AE42", 2.1, false, Surface::Basic),
    ("PLA Basic Cobalt Blue", "#0056B8", 1.2, false, Surface::Basic),
    ("PLA Basic Blue", "#0A2989", 4.0, false, Surface::Basic),
    ("PLA Basic Brown", "#9D432C", 1.1, false, Surface::Basic),
    ("PLA Basic Magenta", "#EC008C", 3.0, false, Surface::Basic),
    ("PLA Basic Pink", "#F55A74", 5.3, false, Surface::Basic),
    ("PLA Matte Ivory White", "#FFFFFF", 3.4, false, Surface::Matte),
    ("PLA Matte Charcoal", "#000000", 0.6, false, Surface::Matte),
    ("PLA Matte Ash Gray", "#9B9EA0", 1.5, true, Surface::Matte),
    ("PLA Matte Marine Blue", "#0078BF", 0.5, false, Surface::Matte),
    ("PLA Matte Scarlet Red", "#DE4343", 1.8, false, Surface::Matte),
    ("PLA Matte Mandarin Orange", "#F99963", 3.0, false, Surface::Matte),
    ("PLA Translucent Red", "#B50011", 21.0, true, Surface::Translucent),
    ("PLA Translucent Cherry Pink", "#F5B6CD", 21.0, true, Surface::Translucent),
    ("PLA Translucent Orange", "#F74E02", 21.0, true, Surface::Translucent),
    ("PLA Translucent Mellow Yellow", "#F5DBAB", 21.0, true, Surface::Translucent),
    ("PLA Translucent Light Jade", "#96D8AF", 21.0, true, Surface::Translucent),
    ("PLA Translucent Ice Blue", "#B8CDE9", 21.0, true, Surface::Translucent),
    ("PLA Translucent Blue", "#0047BB", 21.0, true, Surface::Translucent),
    ("PLA Translucent Teal", "#009FA1", 21.0, true, Surface::Translucent),
    ("PLA Translucent Purple", "#8344B0", 21.0, true, Surface::Translucent),
    ("PLA Translucent Lavender", "#B8ACD6", 21.0, true, Surface::Translucent),
    ("PETG Translucent Orange", "#FF911A", 44.0, true, Surface::Translucent),
    ("PETG Translucent Light Blue", "#61B0FF", 44.0, true, Surface::Translucent),
    ("PETG Translucent Clear", "#E4E7E5", 100.0, true, Surface::Translucent),
    ("PETG Translucent Gray", "#8E8E8E", 44.0, true, Surface::Translucent),
    ("PETG Translucent Olive", "#748C45", 44.0, true, Surface::Translucent),
    ("PETG Translucent Teal", "#77EDD7", 44.0, true, Surface::Translucent),
    ("PETG Translucent Brown", "#C9A381", 44.0, true, Surface::Translucent),
    ("PETG Translucent Purple", "#D6ABFF", 44.0, true, Surface::Translucent),
    ("PETG Translucent Pink", "#F9C1BD", 44.0, true, Surface::Translucent),
    ("PLA Basic Pumpkin Orange", "#FF9016", 5.5, false, Surface::Basic),
    ("PLA Basic Sunflower Yellow", "#FEC600", 4.8, false, Surface::Basic),
    ("PLA Basic Gold", "#E4BD68", 3.5, false, Surface::Basic),
    ("PLA Basic Bronze", "#847D48", 0.5, false, Surface::Basic),
    ("PLA Basic Cocoa Brown", "#6F5034", 0.3, false, Surface::Basic),
    ("PLA Basic Maroon Red", "#9D2235", 3.0, false, Surface::Basic),
    ("PLA Basic Hot Pink", "#F5547C", 3.7, false, Surface::Basic),
    ("PLA Basic Purple", "#5E43B7", 5.0, false, Surface::Basic),
    ("PLA Basic Indigo Purple", "#482960", 2.0, false, Surface::Basic),
    ("PLA Basic Cyan", "#0086D6", 8.0, false, Surface::Basic),
    ("PLA Basic Turquoise", "#00B1B7", 1.6, false, Surface::Basic),
    ("PLA Basic Mistletoe Green", "#3F8E43", 5.0, false, Surface::Basic),
    ("PLA Basic Bright Green", "#BECF00", 4.0, false, Surface::Basic),
    ("PLA Basic Silver", "#A6A9AA", 0.5, false, Surface::Basic),
    ("PLA Matte Apple Green", "#C2E189", 1.2, false, Surface::Matte),
    ("PLA Matte Caramel", "#AE835B", 1.5, false, Surface::Matte),
    ("PLA Matte Dark Blue", "#042F56", 1.0, false, Surface::Matte),
    ("PLA Matte Dark Brown", "#7D6556", 2.0, false, Surface::Matte),
    ("PLA Matte Dark Chocolate", "#4D3324", 0.1, false, Surface::Matte),
    ("PLA Matte Dark Green", "#68724D", 1.0, false, Surface::Matte),
    ("PLA Matte Dark Red", "#BB3D43", 0.2, false, Surface::Matte),
    ("PLA Matte Desert Tan", "#E8DBB7", 1.1, false, Surface::Matte),
    ("PLA Matte Grass Green", "#61C680", 2.0, false, Surface::Matte),
    ("PLA Matte Ice Blue", "#A3D8E1", 3.5, false, Surface::Matte),
    ("PLA Matte Latte Brown", "#D3B7A7", 2.0, false, Surface::Matte),
    ("PLA Matte Lemon Yellow", "#F7D959", 4.0, false, Surface::Matte),
    ("PLA Matte Lilac Purple", "#AE96D4", 2.0, false, Surface::Matte),
    ("PLA Matte Nardo Gray", "#757575", 1.5, false, Surface::Matte),
    ("PLA Matte Plum", "#950051", 2.0, false, Surface::Matte),
    ("PLA Matte Sakura Pink", "#E8AFCF", 2.4, false, Surface::Matte),
    ("PLA Matte Sky Blue", "#56B7E6", 1.0, false, Surface::Matte),
    ("PLA Matte Terracotta", "#B15533", 0.8, false, Surface::Matte),
    ("PLA Silk+ Gold", "#F4A925", 3.0, false, Surface::Silk),
    ("PLA Silk+ Silver", "#C8C8C8", 1.0, false, Surface::Silk),
    ("PLA Silk+ Titan Gray", "#5F6367", 0.3, false, Surface::Silk),
    ("PLA Silk+ White", "#FFFFFF", 5.0, true, Surface::Silk),
    ("PLA Silk+ Champagne", "#F3CFB2", 3.7, true, Surface::Silk),
    ("PLA Silk+ Rose Gold", "#BA9594", 0.9, false, Surface::Silk),
    ("PLA Silk+ Pink", "#F7ADA6", 3.0, false, Surface::Silk),
    ("PLA Silk+ Candy Red", "#D02727", 2.0, false, Surface::Silk),
    ("PLA Silk+ Purple", "#8671CB", 1.0, false, Surface::Silk),
    ("PLA Silk+ Blue", "#008BDA", 0.1, false, Surface::Silk),
    ("PLA Silk+ Baby Blue", "#A8C6EE", 2.1, false, Surface::Silk),
    ("PLA Silk+ Mint", "#96DCB9", 2.5, false, Surface::Silk),
    ("PLA Silk+ Candy Green", "#018814", 0.2, false, Surface::Silk),
    ("Panchroma Translucent Cyan", "#08ABFB", 8.0, false, Surface::Translucent),
    ("Panchroma Translucent Magenta", "#D93B90", 7.8, false, Surface::Translucent),
    ("Panchroma Translucent Yellow", "#F9ED3D", 14.0, false, Surface::Translucent),
    ("Panchroma Translucent Grey", "#9199A4", 11.5, false, Surface::Translucent),
    ("Panchroma Translucent Natural", "#E8E6D0", 21.0, false, Surface::Translucent),
    ("Panchroma Silk Black", "#363538", 0.1, false, Surface::Silk),
    ("Panchroma Silk Blue", "#4999C9", 1.3, false, Surface::Silk),
    ("Panchroma Silk Brass", "#968162", 0.8, false, Surface::Silk),
    ("Panchroma Silk Bronze", "#AF6B4C", 0.7, false, Surface::Silk),
    ("Panchroma Silk Chrome", "#85898B", 0.3, false, Surface::Silk),
    ("Panchroma Silk Gold", "#C49449", 2.2, false, Surface::Silk),
    ("Panchroma Silk Green", "#55B687", 1.0, false, Surface::Silk),
    ("Panchroma Silk Light Blue", "#4CC1CB", 1.9, false, Surface::Silk),
    ("Panchroma Silk Lime", "#C4CF4C", 2.9, false, Surface::Silk),
    ("Panchroma Silk Magenta", "#AA538E", 2.1, false, Surface::Silk),
    ("Panchroma Silk Orange", "#EB6232", 3.0, false, Surface::Silk),
    ("Panchroma Silk Peridot Green", "#7F865B", 0.1, false, Surface::Silk),
    ("Panchroma Silk Quartz Pink", "#DBBBBB", 3.5, false, Surface::Silk),
    ("Panchroma Silk Purple", "#786BB0", 1.2, false, Surface::Silk),
    ("Panchroma Silk Red", "#C1443F", 1.3, false, Surface::Silk),
    ("Panchroma Silk Rose", "#CF6076", 2.5, false, Surface::Silk),
    ("Panchroma Silk Rose Gold", "#CBB0B1", 2.2, false, Surface::Silk),
    ("Panchroma Silk Silver", "#BCC2C8", 2.4, false, Surface::Silk),
    ("Panchroma Silk Teal", "#66C2B6", 1.8, false, Surface::Silk),
    ("Panchroma Silk White", "#DFE4E4", 4.2, false, Surface::Silk),
    ("Panchroma Silk Yellow", "#EEC810", 3.6, false, Surface::Silk),
    ("Panchroma Silk Dark Blue", "#23599A", 0.6, false, Surface::Silk),
    ("Panchroma Silk Gunmetal Grey", "#676B6A", 0.5, false, Surface::Silk),
    ("Panchroma Silk Periwinkle", "#768EC7", 1.3, false, Surface::Silk),
    ("Prusament PETG Clear", "#E4E7E5", 100.0, true, Surface::Translucent),
    ("Prusament PETG Neon Green", "#A6EC5F", 75.0, false, Surface::Translucent),
    ("Prusament PETG Orange Transparent", "#F17231", 44.2, false, Surface::Translucent),
    ("Prusament PETG Ultramarine Blue", "#2B3B61", 8.2, false, Surface::Translucent),
    ("Prusament PETG Carmine Red", "#B54230", 6.2, false, Surface::Translucent),
];

/// The surface named in a preset name ("Bambu PLA Matte @BBL A1" → matte), if any.
pub fn surface_from_name(name: &str) -> Option<Surface> {
    let n = name.to_ascii_lowercase();
    if n.contains("matte") {
        Some(Surface::Matte)
    } else if n.contains("silk") {
        Some(Surface::Silk)
    } else if n.contains("translucent") || n.contains("transparent") || n.contains("clear") {
        Some(Surface::Translucent)
    } else if n.contains("basic") || n.contains("pla") || n.contains("petg") {
        Some(Surface::Basic)
    } else {
        None
    }
}

/// ΔE2000 below which a library entry is taken as the same filament (its name is used too).
pub const SAME_FILAMENT_DE: f32 = 6.0;

/// Fallback colours for tools without a header colour.
pub const DEFAULT_PALETTE: [[u8; 3]; 8] = [
    [0xF2, 0xF0, 0xEA],
    [0xFF, 0x6A, 0x13],
    [0x00, 0x56, 0xB8],
    [0x00, 0xAE, 0x42],
    [0xC1, 0x2E, 0x1F],
    [0xF4, 0xEE, 0x2A],
    [0x54, 0x54, 0x54],
    [0xEC, 0x00, 0x8C],
];

impl Library {
    /// The built-in presets (manufacturer hex values, community TD measurements).
    pub fn builtin() -> Library {
        Library {
            filaments: BUILTIN
                .iter()
                .map(|&(name, hex, td, est, surface)| Filament {
                    name: name.to_string(),
                    color: parse_hex(hex).unwrap_or([255; 3]),
                    td_mm: td,
                    surface,
                    td_estimated: est,
                    source: Some("built-in".into()),
                })
                .collect(),
        }
    }

    /// The closest filament by colour (ΔE2000 in CIELAB), with its distance.
    pub fn closest(&self, color: [u8; 3]) -> Option<(&Filament, f32)> {
        self.closest_matching(color, |_| true)
    }

    /// The closest filament among the entries passing `want`, with its distance.
    fn closest_matching(&self, color: [u8; 3], want: impl Fn(&Filament) -> bool) -> Option<(&Filament, f32)> {
        let lab = linear_to_lab(srgb8_to_linear(color));
        self.filaments.iter().filter(|f| want(f)).map(|f| (f, delta_e2000(lab, linear_to_lab(f.linear())))).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The closest filament among the entries passing `want`, if it is within `SAME_FILAMENT_DE`.
    fn closest_within(&self, color: [u8; 3], want: impl Fn(&Filament) -> bool) -> Option<&Filament> {
        self.closest_matching(color, want).filter(|(_, de)| *de <= SAME_FILAMENT_DE).map(|(f, _)| f)
    }

    /// Builds the filament for a header colour: the colour from the header, TD and surface from the library.
    /// `want` is the surface named in the header name, else `Surface::Basic`. First the closest entry of that surface
    /// is taken if it is close enough (ΔE2000 ≤ `SAME_FILAMENT_DE`); else the closest entry with the same translucency,
    /// so an opaque filament never takes the TD of a translucent one or the other way round. Otherwise
    /// the TD is estimated from lightness and flagged, three times as much when `want` is translucent.
    pub fn resolve(&self, color: [u8; 3], header_name: Option<&str>) -> Filament {
        let want = header_name.and_then(surface_from_name).unwrap_or_default();
        let same_surface = |f: &Filament| f.surface == want;
        let same_translucency = |f: &Filament| (f.surface == Surface::Translucent) == (want == Surface::Translucent);
        let hit = self.closest_within(color, same_surface).or_else(|| self.closest_within(color, same_translucency));
        if let Some(f) = hit {
            return Filament {
                name: f.name.clone(),
                color,
                td_mm: f.td_mm,
                surface: header_name.and_then(surface_from_name).unwrap_or(f.surface),
                td_estimated: f.td_estimated,
                source: Some("library".into()),
            };
        }
        if !self.filaments.is_empty() || want == Surface::Translucent {
            return Filament {
                name: header_name.map(str::to_string).unwrap_or_else(|| to_hex(color)),
                color,
                td_mm: if want == Surface::Translucent { estimate_translucent_td(color) } else { estimate_td(color) },
                surface: want,
                td_estimated: true,
                source: Some("header".into()),
            };
        }
        Filament::from_color(header_name.unwrap_or("Filament"), color)
    }

    /// Parses a library from TOML.
    pub fn from_toml(s: &str) -> Result<Library, LibraryError> {
        Ok(toml::from_str(s)?)
    }

    /// Serialises the library to TOML.
    pub fn to_toml(&self) -> Result<String, LibraryError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads the user library at `path`, appending built-in presets that are missing (by name).
    /// A missing file yields the built-in library. The file itself is never written here.
    pub fn load_merged(path: &std::path::Path) -> Result<Library, LibraryError> {
        let mut lib = match std::fs::read_to_string(path) {
            Ok(s) => Library::from_toml(&s)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Library::default(),
            Err(e) => return Err(e.into()),
        };
        for b in Library::builtin().filaments {
            if !lib.filaments.iter().any(|f| f.name == b.name) {
                lib.filaments.push(b);
            }
        }
        Ok(lib)
    }

    /// Saves the library (explicit user action only).
    pub fn save(&self, path: &std::path::Path) -> Result<(), LibraryError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml()?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_roundtrip() {
        for v in [0u8, 1, 10, 100, 128, 200, 255] {
            let l = srgb8_to_linear([v; 3]);
            assert_eq!(linear_to_srgb8(l), [v; 3]);
        }
    }

    #[test]
    fn td_definition() {
        // At the TD, the brightest channel transmits 5%.
        let f = Filament { name: "w".into(), color: [255, 255, 255], td_mm: 2.0, surface: Surface::Basic, td_estimated: false, source: None };
        let t = transmission(f.absorption(), 2.0);
        assert!((t[0] - 0.05).abs() < 1e-4);
    }

    #[test]
    fn darker_channels_absorb_faster() {
        let k = absorption(srgb8_to_linear([255, 106, 19]), 5.28);
        assert!(k[0] < k[1] && k[1] < k[2]);
    }

    #[test]
    fn thick_layer_is_opaque_and_thin_is_clear() {
        let lib = Library::builtin();
        let red = &lib.filaments[7];
        let c = column_color(&[(red, 50.0)], [1.0; 3]);
        for (got, want) in c.iter().zip(red.linear()) {
            assert!((got - want).abs() < 1e-4);
        }
        let c = column_color(&[(red, 0.0)], [0.3; 3]);
        assert!((c[0] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn library_lookup_and_estimates() {
        let lib = Library::builtin();
        let (f, de) = lib.closest([0xFF, 0x6A, 0x14]).expect("some");
        assert_eq!(f.name, "PLA Basic Orange");
        assert!(de < 1.0);
        let r = lib.resolve([0x80, 0x00, 0xFF], Some("Purple"));
        assert!(r.td_estimated);
        assert_eq!(r.name, "Purple");
        assert!((estimate_td([255, 255, 255]) - 5.6).abs() < 0.01);
    }

    #[test]
    fn translucent_header_takes_the_translucent_entry() {
        let lib = Library::builtin();
        let r = lib.resolve([0x00, 0x47, 0xBB], Some("Bambu PLA Translucent @BBL X2D 0.4 nozzle"));
        assert_eq!(r.name, "PLA Translucent Blue");
        assert_eq!(r.surface, Surface::Translucent);
        assert!((r.td_mm - 21.0).abs() < f32::EPSILON);
        assert!(r.td_estimated);
    }

    #[test]
    fn opaque_header_never_takes_a_translucent_td() {
        let lib = Library::builtin();
        // #B8CDE9 is exactly "PLA Translucent Ice Blue".
        for header in [Some("Bambu PLA Basic @BBL X2D 0.4 nozzle"), None] {
            let r = lib.resolve([0xB8, 0xCD, 0xE9], header);
            assert_ne!(r.surface, Surface::Translucent);
            assert!(r.td_mm < 10.0, "{}", r.td_mm);
        }
    }

    #[test]
    fn translucent_far_from_any_entry_is_estimated() {
        let lib = Library::builtin();
        let r = lib.resolve([0x76, 0xD9, 0xF4], Some("Bambu PLA Translucent @BBL X2D 0.4 nozzle"));
        assert_eq!(r.surface, Surface::Translucent);
        assert!(r.td_mm > 8.0, "{}", r.td_mm);
    }

    #[test]
    fn white_follows_the_surface_in_the_header() {
        let lib = Library::builtin();
        let white = [0xFF, 0xFF, 0xFF];
        assert_eq!(lib.resolve(white, Some("Bambu PLA Matte @BBL X1C")).name, "PLA Matte Ivory White");
        assert_eq!(lib.resolve(white, Some("Bambu PLA Basic")).name, "PLA Basic Jade White");
    }

    #[test]
    fn builtin_table_is_sane() {
        let lib = Library::builtin();
        let mut names: Vec<&str> = Vec::new();
        for (name, hex, td, _, _) in BUILTIN {
            assert!(!names.contains(name), "duplicate {name}");
            names.push(name);
            assert!(parse_hex(hex).is_some(), "bad hex {hex}");
            assert!(*td > 0.0 && *td <= 100.0, "{name}: {td}");
        }
        assert_eq!(names.len(), lib.filaments.len());
    }

    #[test]
    fn delta_e2000_reference() {
        // Sharma et al. test pair 1.
        let d = delta_e2000([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]);
        assert!((d - 2.0425).abs() < 1e-3, "{d}");
    }

    #[test]
    fn toml_roundtrip() {
        let lib = Library::builtin();
        let s = lib.to_toml().expect("ser");
        let back = Library::from_toml(&s).expect("de");
        assert_eq!(lib, back);
    }
}
