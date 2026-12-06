#![no_main]

use klar_edit_core::{decode_bytes, encode_text};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((text, encoding)) = decode_bytes(data) {
        let reencoded = encode_text(&text, encoding);
        assert_eq!(reencoded, data, "lossless round-trip violated");
    }
});
