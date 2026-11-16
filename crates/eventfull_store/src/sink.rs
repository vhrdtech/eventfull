//! Where a run's pieces go: piece files, by ww_tape's [Files] factory.

use std::path::Path;

use ww_tape::{FileSink, Files, TapeWriter};

use crate::error::{StoreError, io};

/// The factory of a store's pieces.
pub(crate) type Sinks = Files;

/// A piece writer on a sink of [Sinks].
pub(crate) type Writer = TapeWriter<FileSink>;

/// Make the folder `path` of a run or a chain; refused when it is there.
pub(crate) fn create_dir(path: &Path) -> Result<(), StoreError> {
    std::fs::create_dir(path).map_err(io("creating a folder", path))
}
