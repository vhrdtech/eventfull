//! What the export formats are tested with (CORE-222): a table with a column of every kind, samples of every type with a
//! gap, exports in memory and golden files. For tests only: it panics where a test should fail.

mod clip;
mod table;

use core::ops::ControlFlow;
use std::io::Cursor;
use std::path::Path;

use eventfull_export_base::{Format, Options, Progress, SampleFormat, Samples, Source, export_samples_to, export_to};

pub use clip::{Clip, clip};
pub use table::{Table, column, every_kind, fact};

/// A pace that never stops.
pub fn on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

/// `source` as `format` in memory.
///
/// # Panics
///
/// When the export fails.
pub fn written(source: &mut dyn Source, format: &dyn Format, options: Options) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    export_to(source, format, options, &mut out, &on).expect("an export to memory");
    out.into_inner()
}

/// `source` as `format` in memory, as text.
///
/// # Panics
///
/// When the export fails or is no UTF-8.
pub fn text(source: &mut dyn Source, format: &dyn Format, options: Options) -> String {
    String::from_utf8(written(source, format, options)).expect("text in UTF-8")
}

/// `samples` as `format` in memory.
///
/// # Panics
///
/// When the export fails.
pub fn written_samples(samples: &mut dyn Samples, format: &dyn SampleFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    export_samples_to(samples, format, &mut out, &on).expect("an export to memory");
    out.into_inner()
}

/// Compares `got` with the golden file at `path`, or writes it there under `UPDATE_SNAPSHOTS=1`. Give the path from the
/// test's own crate: `concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/small.json")`.
///
/// # Panics
///
/// When the file is missing or differs, with the first place where it does.
pub fn golden(path: impl AsRef<Path>, got: &[u8]) {
    let path = path.as_ref();
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
        }
        std::fs::write(path, got).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
    let want = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    if let (Ok(got), Ok(want)) = (str::from_utf8(got), str::from_utf8(&want)) {
        assert_eq!(got, want, "{}", path.display());
    }
    let differs = got.iter().zip(&want).position(|(a, b)| a != b);
    let lengths = (got.len(), want.len());
    assert!(got == want, "{}: byte {differs:?} differs, lengths {lengths:?}", path.display());
}
