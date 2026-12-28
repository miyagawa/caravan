#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| caravan::fuzz::unpack_zip(data));
