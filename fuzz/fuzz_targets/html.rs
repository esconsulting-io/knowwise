#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    knowwise_core::fuzz_input("page.html", data);
});
