//! A well-formed archive around fuzzed files: random bytes rarely get past the zip checksums, so the XML and JSON
//! readers behind them need their own way in. The input is the four files, separated by zero bytes.
#![no_main]

use std::io::{Cursor, Write};

use layerlens_gcode::{Cancel, Options, assembly_3mf, read_3mf};
use libfuzzer_sys::fuzz_target;

const FILES: [&str; 4] = ["3D/3dmodel.model", "Metadata/model_settings.config", "Metadata/project_settings.config", "Metadata/plate_1.gcode"];

fuzz_target!(|data: &[u8]| {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in FILES.iter().zip(data.splitn(FILES.len(), |&b| b == 0)) {
        zip.start_file(*name, stored).expect("start");
        zip.write_all(content).expect("write");
    }
    let bytes = zip.finish().expect("finish").into_inner();
    let _ = assembly_3mf(&bytes);
    let _ = read_3mf(&bytes, 1, &Options::default(), &(), &Cancel::new());
});
