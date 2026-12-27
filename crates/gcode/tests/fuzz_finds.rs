//! Inputs that once broke the parser (§16 A10): found by the fuzz targets in `fuzz/`, or by reading the code with the
//! same question in mind.

use layerlens_gcode::{self as gcode, Cancel, Options, Toolpaths};

fn read(text: &str) -> Result<Toolpaths, gcode::Error> {
    gcode::read_bytes(text.as_bytes(), &Options::default(), &(), &Cancel::new())
}

/// An arc smaller than the smallest chord error: `f64::clamp` panicked with `min > max` (fuzzer).
#[test]
fn arc_with_a_tiny_radius() {
    assert!(matches!(read("G2I.00001"), Err(gcode::Error::NoExtrusion)));
    assert!(matches!(read("G2i.00002"), Err(gcode::Error::NoExtrusion)));
    let p = read(";LAYER_CHANGE\n;TYPE:Perimeter\nM83\nG3 I.00001 E1\nG1 X5 E1\n").expect("the line after the arc prints");
    assert_eq!(p.layers.len(), 1);
}

/// A command number with many decimals overflowed (fuzzer).
#[test]
fn command_with_many_decimals() {
    assert!(read("M83.0999999999999999993\nG1.99999999999999999999 X1 E1\n").is_err());
}

/// Each object name was searched among all before it: this file took minutes.
#[test]
fn very_many_objects() {
    let mut g = String::from("M83\n;LAYER_CHANGE\n;TYPE:Perimeter\n");
    for id in 0..300_000 {
        g += &format!(";OBJECT_ID:{id}\n");
    }
    g += "G1 X5 Z0.2 E1\n";
    let start = std::time::Instant::now();
    assert_eq!(read(&g).expect("reads").objects.len(), 1);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[cfg(feature = "gcode-3mf")]
mod archives {
    use std::io::{Cursor, Write};

    use super::*;

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).expect("start");
            zip.write_all(content).expect("write");
        }
        zip.finish().expect("finish").into_inner()
    }

    /// The archive claims a size for each file; that claim was reserved unchecked and never limited what unpacks.
    #[test]
    fn a_file_that_claims_to_be_huge() {
        let mut bytes = pack(&[("Metadata/plate_1.gcode", b"G1 X1\n")]);
        // The unpacked size is at byte 24 of the central directory entry.
        let entry = bytes.windows(4).position(|w| w == b"PK\x01\x02").expect("central directory");
        bytes[entry + 24..entry + 28].copy_from_slice(&0xFFFF_FFF0_u32.to_le_bytes());
        assert!(matches!(gcode::plate_bytes_3mf(&bytes, 1), Err(gcode::Error::Archive(_))));
    }

    /// Deeply nested XML was walked with a path per element, quadratic in the depth.
    #[test]
    fn deeply_nested_xml() {
        let xml = "<a>".repeat(200_000);
        let bytes =
            pack(&[("3D/3dmodel.model", xml.as_bytes()), ("Metadata/model_settings.config", xml.as_bytes()), ("Metadata/plate_1.gcode", b"")]);
        let start = std::time::Instant::now();
        assert!(matches!(gcode::assembly_3mf(&bytes), Err(gcode::Error::Archive(_))));
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
