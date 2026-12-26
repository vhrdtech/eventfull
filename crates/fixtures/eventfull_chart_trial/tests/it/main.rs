//! Charts of a module: drawn, refused, clicked on, and the seeds of the fuzz target.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod clicks;
mod extremes;
mod hostile;
mod limits;
mod overlays;
mod pictures;
mod seeds;

/// Counts what each test takes.
#[global_allocator]
static ALLOCATOR: eventfull_testalloc::Counting = eventfull_testalloc::Counting;

/// The tables of the app: 60 frames and 4 points.
struct Known;

impl eventfull_chart_api::Tables for Known {
    fn column(&self, table: u64, column: u16) -> Option<eventfull_table_api::ValuesOwned> {
        use eventfull_chart_trial::{FRAMES, POINTS};
        use eventfull_table_api::ValuesOwned;
        match (table, column) {
            (FRAMES, 0) => Some(ValuesOwned::F64((0..60).map(f64::from).collect())),
            (FRAMES, 2) => Some(ValuesOwned::I64((0..60).collect())),
            (POINTS, 0) => Some(ValuesOwned::F64(vec![4.0, 11.0, 18.0, 26.0])),
            (POINTS, 1) => Some(ValuesOwned::F32(vec![3.0, 2.5, 4.0, 3.5])),
            _ => None,
        }
    }
}
