//! The mark Windows has for files that come from outside.

use std::path::Path;

/// The stream of a file that holds the mark, behind the file's name.
const STREAM: &str = ":Zone.Identifier";
/// The mark: from the internet, as browsers and mail programs write it.
const OUTSIDE: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// Marks `file` on Windows as one from outside: programs there open it with care, such as Office without its macros. The
/// mark stays with the file when it gets another name. A disk that holds no marks, such as an exFAT stick, leaves the file
/// without one, as a browser does. Other systems have no such mark.
pub(crate) fn mark_outside(file: &Path) {
    if cfg!(windows) {
        let mut stream = file.as_os_str().to_owned();
        stream.push(STREAM);
        // a disk without marks is no reason to lose the export
        drop(std::fs::write(stream, OUTSIDE));
    }
}
