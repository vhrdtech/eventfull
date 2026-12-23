//! Which stored values a definition reads, by wire version.

use ww_version::WireVersion;

/// Whether a definition on wire `reads` reads a value of the same crate's type stored on wire `file`.
///
/// It does on the same stable line, at its own revision or an older one. No wire stated, the design line (`w0`),
/// another line and a newer revision do not read. A newer revision may hold a variant this definition does not know,
/// whose bytes shift every field after it.
///
/// [StoredType::check_read](ww_tape::StoredType::check_read) checks the line alone and lets a newer revision through.
pub fn reads_wire(reads: WireVersion, file: Option<WireVersion>) -> bool {
    file.is_some_and(|f| !f.is_design_line() && f.same_line(&reads) && f <= reads)
}
