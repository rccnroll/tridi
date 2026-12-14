#![no_main]
// the readers alone: the viewer's stack does not build with the sanitizers

mod options;

// whole, as the window reads it, or welded, as a thumbnail does
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Some((file, opts)) = options::split(data) {
        let _ = tridi_formats::parse_obj(file, opts.triangles);
    }
});
