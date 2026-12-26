//! Chart modules in the app and as programs, honest and hostile.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod host;
mod program;
mod tile;

use std::sync::Arc;

use eventfull_chart_api::{ChartInfoOwned, ChartsOwned};
use eventfull_chart_host::Ask;
use eventfull_chart_testkit::{Twist, asked, tables, under};

/// The chart `id` among `charts`.
fn info(charts: ChartsOwned, id: &str) -> ChartInfoOwned {
    charts.charts.into_iter().find(|info| info.id == id).unwrap()
}

/// An ask for `info` with a plain table, in a tile `width` points wide.
fn ask(info: &ChartInfoOwned, width: f32) -> Ask {
    let ask = asked(info, &tables(&info.inputs, Twist::Plain, false), vec![], width);
    if info.id == "limit" { ask.over(Arc::new(under())) } else { ask }
}
