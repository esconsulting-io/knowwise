#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    knowwise_core::fuzz_sniff(data);
});
