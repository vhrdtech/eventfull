//! The measurement file, read back by another reader than its writer.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(CORE-233): `check_module`, `check_program`, the golden files and the round trip
use eventfull_export_mf4 as _;
use eventfull_export_module as _;
use eventfull_export_program as _;
use eventfull_export_testkit as _;
use mdf4_rs as _;
