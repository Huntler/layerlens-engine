//! Plain G-code from memory, with and without the motion log.
#![no_main]

use layerlens_gcode::{Cancel, Options, read_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let plain = read_bytes(data, &Options::default(), &(), &Cancel::new());
    let logged = read_bytes(data, &Options { motion_log: true, ..Options::default() }, &(), &Cancel::new());
    // The log must not change what is parsed.
    assert_eq!(plain.is_ok(), logged.is_ok());
    if let (Ok(a), Ok(b)) = (plain, logged) {
        assert_eq!(a.segment_count(), b.segment_count());
        assert_eq!(a.layers.len(), b.layers.len());
    }
});
