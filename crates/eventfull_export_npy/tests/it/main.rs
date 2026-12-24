//! NumPy archives, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(CORE-229): the golden file and the round trip
use eventfull_export_host as _;
use eventfull_export_npy as _;
use eventfull_export_testkit as _;
use flate2 as _;
use npyz as _;
use zip as _;
