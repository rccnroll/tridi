#![no_main]
// the readers alone: the viewer's stack does not build with the sanitizers

mod options;

// the first byte picks the extension, the rest is the file and the read
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&k, rest)) = data.split_first() else {
        return;
    };
    if let Some((file, opts)) = options::split(rest) {
        let _ = tridi_formats::parse_cloud_with_fields(file, ["xyz", "xyzrgb", "pts"][usize::from(k) % 3], opts);
    }
});
