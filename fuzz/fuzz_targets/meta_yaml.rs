#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| caravan::fuzz::meta_yaml(data));
