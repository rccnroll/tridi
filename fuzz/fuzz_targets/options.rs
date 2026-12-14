//! What a target's input asks of the reader: its last byte picks the read,
//! the rest is the file. Small budgets, so that a few records already take
//! the paths a thumbnail and the window take past theirs: the sample, the
//! reservoir, the byte budget, the fields skipped, the weld.

use tridi_formats::ReadOptions;

/// The file and the read its last byte asks for: bits 0-2 a budget of 1 to
/// 8; bit 3 no point budget; bit 4 a byte budget of 16 to 128; bit 5 no
/// weld; bit 6 everything, as `parse_cloud` reads; bit 7 the fields.
pub fn split(data: &[u8]) -> Option<(&[u8], ReadOptions)> {
    let (&b, file) = data.split_last()?;
    let small = 1 + usize::from(b & 7);
    let mut opts = ReadOptions::ALL;
    if b & 0x40 == 0 {
        opts.points = (b & 0x08 == 0).then_some(small);
        opts.bytes = (b & 0x10 != 0).then_some(16 * small);
        opts.fields = b & 0x80 != 0;
        opts.triangles = (b & 0x20 == 0).then_some(small);
    }
    Some((file, opts))
}
