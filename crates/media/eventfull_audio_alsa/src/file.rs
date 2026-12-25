//! Files of the kernel's text interfaces (`/proc`, sysfs), read with a bound.

use std::fs;
use std::io::Read;
use std::path::Path;

use exact_units::Bytes;

/// A file's text, at most `max` bytes of it; `None` when it cannot be read or is not UTF-8.
pub(crate) fn text(path: &Path, max: Bytes<u64>) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path).ok()?.take(max.get()).read_to_string(&mut text).ok()?;
    Some(text)
}
