//! Any column of numbers of a table against any other (DATA-3).
//!
//! A [PlotSpec] says what is drawn, by the names of the columns, so it fits every table of a family and the next
//! version of the same one. [PlotData::read] reads what it needs, reduced to the width, on a job's thread.
//! [Plot::layout] places that in a drawing of a given size, quick enough for every frame.
//!
//! ```
//! # fn main() -> Result<(), eventfull_dataset_view::ViewError> {
//! use eventfull_dataset::{MemoryTable, TableSource};
//! use eventfull_dataset_view::{Plot, PlotData, PlotSpec, Scale, Size, Table};
//!
//! let table = MemoryTable::sweep();
//! let mut spec = PlotSpec::first(table.columns())?;
//! spec.bottom.scale = Scale::Log;
//! let tables = [Table { name: "loop gain", source: &table }];
//! let data = PlotData::read(&tables, &spec, 800)?;
//! let plot = Plot::layout(&data, &spec, Size { width: 800.0, height: 300.0 })?;
//! assert_eq!(plot.bottom.title, "frequency (Hz)");
//! assert_eq!(plot.right.as_ref().unwrap().title, "phase (°)");
//! # Ok(())
//! # }
//! ```

mod data;
mod layout;
mod spec;

pub use data::{PlotData, Table};
pub use layout::{Curve, Near, Plot, PlotAxis, PlotPoint};
pub use spec::{Across, AxisLook, CurveSpec, Drawn, PlotSpec, Side};
