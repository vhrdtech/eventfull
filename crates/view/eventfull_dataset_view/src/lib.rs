//! What a table or a grid without time looks like, laid out in points for a painter (DATA-3 to DATA-6).
//!
//! - [plot]: any column of numbers against any other ([PlotSpec], [PlotData], [Plot]).
//! - [map]: two axes of a grid as a picture, and a cut through a grid as a table ([MapSpec], [MapData], [Map]).
//! - [family]: tables that differ in their conditions alone, and the difference of two ([Family], [Difference]).
//! - [limits]: limits and masks, and the rows outside ([Limits], [Outside]).
//!
//! # Read, then lay out
//!
//! What reads a [TableSource](eventfull_dataset::TableSource) or a [GridSource](eventfull_dataset::GridSource) may wait
//! for a disk and says so: it runs on a job's thread. Laying out what was read is quick enough for every frame.
//!
//! # Points
//!
//! A [Place] is in points from the upper left of the drawing's area, y down. The area is inside the axes: ticks and
//! names have their texts here and their room from the painter.

mod error;
pub mod family;
pub mod limits;
pub mod map;
mod place;
pub mod plot;

/// An axis of values with its scale, range and ticks, and a share of values, as every plot of the view model has them.
pub use eventfull_view::histogram::{Axis as ValueAxis, Fraction, Range as ValueRange, Scale};

pub use error::ViewError;
pub use family::{Candidate, Difference, Family, Member, Method};
pub use limits::{ColumnLimit, Found, Limits, Mask, Outside};
pub use map::{BlockShown, CellPlaces, ColourFit, HeldPlace, Map, MapAxis, MapCell, MapData, MapSpec, Shown};
pub use place::{Area, Place, Size, Tick};
pub use plot::{
    Across, AxisLook, Curve, CurveData, CurveSpec, Drawn, Near, Plot, PlotAxis, PlotData, PlotPoint, PlotSpec, Side, Table, TableData,
};
