//! Pictures, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

// TODO(TL-61): the golden file and the round trip
use egui as _;
use eventfull_export_host as _;
use eventfull_export_picture as _;
use png as _;
use usvg as _;
