//! What chart modules are tested with (DATA-13). For tests only: it panics where a test should fail.
#![forbid(unsafe_code)]

mod charts;
mod under;

pub use charts::{Given, asked, check_charts, check_charts_program, draw};
pub use under::under;

/// Made tables for the needs of a chart.
pub use eventfull_table_testkit::{Table, Twist, tables};
