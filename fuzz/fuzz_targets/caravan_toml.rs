#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| caravan::fuzz::caravan_toml(data));
