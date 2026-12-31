//! Whether a frame came whole.

use crate::format::Format;

/// What starts a JPEG picture.
const JPEG_START: [u8; 2] = [0xff, 0xd8];

/// What ends one.
const JPEG_END: [u8; 2] = [0xff, 0xd9];

/// Whether a frame of `format` ends early: a JPEG without its start or its end, a raw picture with fewer bytes than its
/// rows take. False for a format whose end cannot be told from its bytes.
///
/// Zero bytes after a JPEG's end are no fault: some cameras fill a frame up with them.
pub fn is_cut(format: &Format, bytes: &[u8]) -> bool {
    if format.pixels.is_jpeg() {
        let end = bytes.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        return !(bytes.starts_with(&JPEG_START) && bytes.get(..end).is_some_and(|whole| whole.ends_with(&JPEG_END)));
    }
    let raw = format.stride.and_then(|stride| format.pixels.raw_bytes(stride, format.height));
    raw.is_some_and(|raw| (bytes.len() as u64) < raw.get())
}
