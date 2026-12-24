//! The dump, against a golden file and read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(CORE-232): `check_module`, the golden files and the round trip
use eventfull_export_module as _;
use eventfull_export_testkit as _;
use eventfull_export_vcd as _;
use vcd as _;
