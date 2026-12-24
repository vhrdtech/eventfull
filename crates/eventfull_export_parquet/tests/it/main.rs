//! Parquet files, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(CORE-228): the golden file and the round trip
use eventfull_export_host as _;
use eventfull_export_parquet as _;
use eventfull_export_testkit as _;
