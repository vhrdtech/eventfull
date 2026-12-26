//! Any column of numbers of a table against any other (DATA-3).
//!
//! A [PlotSpec] says what is drawn, by the names of the columns, so it fits every table of a family and the next
//! version of the same one. [PlotData::read] reads what it needs, reduced to the width, on a job's thread.
//! [Plot::layout] places that in a drawing of a given size, quick enough for every frame.
//!
//! ```
//! # fn main() -> Result<(), eventfull_dataset_view::ViewError> {
//! use eventfull_dataset::{MemoryTable, TableSource};
//! use eventfull_dataset_view::{Plot, PlotData, PlotSpec, Scale, Size, Table, ValueRange};
//!
//! let table = MemoryTable::sweep();
//! let mut spec = PlotSpec::first(table.columns())?;
//! spec.bottom.scale = Scale::Log;
//! let tables = [Table { name: "loop gain", source: &table }];
//! let data = PlotData::read(&tables, &spec, 800)?;
//! let plot = Plot::layout(&data, &spec, Size { width: 800.0, height: 300.0 })?;
//! assert_eq!(plot.bottom.title, "frequency (Hz)");
//! assert_eq!(plot.right.as_ref().unwrap().title, "phase (°)");
//!
//! // zoomed in to a decade: what the whole read learned of the columns is kept, the rows there are read anew
//! let decade = ValueRange { lo: 1e4, hi: 1e5 };
//! spec.bottom.range = Some(decade);
//! let part = data.zoomed(&tables, &spec, decade, 800)?;
//! let plot = Plot::layout(&part, &spec, Size { width: 800.0, height: 300.0 })?;
//! // its 101 rows and the one beside each end
//! assert_eq!(plot.curves[0].strokes[0].len(), 103);
//! # Ok(())
//! # }
//! ```

mod data;
mod layout;
mod range;
mod spec;

pub use data::{CurveData, PlotData, Table, TableData};
pub use layout::{Curve, Near, Plot, PlotAxis, PlotPoint};
pub(crate) use spec::check_range;
pub use spec::{Across, AxisLook, CurveSpec, Drawn, PlotSpec, Side};
