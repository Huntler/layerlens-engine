//! The `.gcode.3mf` reader on raw bytes: broken archives.
#![no_main]

use layerlens_gcode::{Cancel, Options, assembly_3mf, plates_3mf, read_3mf};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(plates) = plates_3mf(data) {
        for plate in plates.into_iter().take(2) {
            let _ = read_3mf(data, plate, &Options::default(), &(), &Cancel::new());
        }
    }
    let _ = assembly_3mf(data);
});
