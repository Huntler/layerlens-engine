//! The simulation's JSON config: whatever is read is repaired, and survives a round trip.
#![no_main]

use layerlens_simulate::config::SimConfig;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok((config, _)) = SimConfig::from_json(text) else { return };
    let _ = config.sanitized();
    SimConfig::from_json(&config.to_json()).expect("its own JSON reads back");
});
