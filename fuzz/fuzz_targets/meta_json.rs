#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| bead::fuzz::meta_json(data));
