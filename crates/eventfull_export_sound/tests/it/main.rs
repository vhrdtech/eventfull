//! Sound files, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(CORE-227): the golden file and the round trip
use eventfull_export_base as _;
use eventfull_export_sound as _;
use eventfull_export_testkit as _;
use eventfull_symphonia as _;
use flac_codec as _;
