#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]

mod answer;
mod axis;
mod chart;
mod check;
mod click;
mod data;
mod info;
mod layer;
mod limits;
mod mark;
#[cfg(feature = "std")]
mod messages;
mod offered;
mod refused;
mod request;
#[cfg(feature = "std")]
mod turns;

use core::time::Duration;

use eventfull_module_api::Contract;
use eventfull_table_api::{Block as Rows, JobError, JobId};
use ww_api::prelude::*;

#[cfg(feature = "std")]
pub use answer::AnswerOwned;
pub use answer::{Answer, Next};
pub use axis::{AngleUnit, Axis, AxisOf, DecibelOf, Distribution, Relation, Scale, Second, Shown, TimeOrigin};
#[cfg(feature = "std")]
pub use axis::{AxisOfOwned, AxisOwned, SecondOwned};
pub use chart::{Chart, Counted, Drawing, Drawn, Flow, On, Over, Overlay, Pane, Plane, Polar, Smith, Triangle, Xy, Zero, names_key};
#[cfg(feature = "std")]
pub use chart::{
    ChartOwned, CountedOwned, DrawingOwned, DrawnOwned, OnOwned, OverOwned, OverlayOwned, PaneOwned, PlaneOwned, PolarOwned, TriangleOwned,
    XyOwned,
};
#[cfg(feature = "std")]
pub use check::{Checked, Filler, Numbers, Tables, blocks};
#[cfg(feature = "std")]
pub use click::{Card, ClickOwned, Deed, FieldOwned, FieldValuesOwned, Reading};
pub use click::{Click, Field, FieldValues, Track};
#[cfg(feature = "std")]
pub use data::BlockOwned;
pub use data::{Block, ColumnInfo, Data};
pub use info::{ChartInfo, ChartKind, Charts};
#[cfg(feature = "std")]
pub use info::{ChartInfoOwned, ChartsOwned};
pub use layer::{Dash, Layer, Look, Role, Shades, Side, Symbol};
#[cfg(feature = "std")]
pub use layer::{LayerOwned, ShadesOwned};
pub use limits::*;
#[cfg(feature = "local")]
pub use local::{ChartModule, ChartModuleDyn};
pub use mark::{Arrows, Band, Bars, Boxes, Cells, Circles, Contours, Error, Gap, GapWhy, Grow, Mark, Names, RegionMark, Rule, Series};
#[cfg(feature = "std")]
pub use mark::{CellsOwned, ContoursOwned, MarkOwned, NamesOwned, SeriesOwned};
#[cfg(feature = "std")]
pub use messages::Keys;
pub use offered::{Ground, Offered, OfferedTable, Property};
pub use refused::{AxisAt, Place, Refused, What, Why};
pub use request::{GroundInfo, PropertyInfo, Request, View, Window};
#[cfg(feature = "std")]
pub use request::{GroundInfoOwned, PropertyInfoOwned, RequestOwned, ViewOwned};
#[cfg(feature = "std")]
pub use turns::JobCheck;

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a chart module: 5 s per call, no safe stop, no devices.
pub const CONTRACT: Contract = Contract::new("eventfull_chart_api", VERSION, Duration::from_secs(5));

/// Draws charts from tables.
#[ww_api_root]
pub trait ChartModuleApi {
    /// What the module says about itself. Its charts are in there too, see [Charts::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// Starts one picture, or says why the chart cannot be drawn of these tables with these settings.
    #[effect(edit)]
    fn begin(request: Request<'i>) -> Result<JobId, JobError<'i>>;
    /// Takes the next block of a table's rows. The host sends one at a time.
    #[effect(edit)]
    fn write(job: JobId, block: Rows<'i>) -> Result<Answer<'i>, JobError<'i>>;
    /// No block follows. After it the module sends the drawing, then its columns.
    #[effect(edit)]
    fn finish(job: JobId) -> Result<Answer<'i>, JobError<'i>>;
    /// Lets the module go on, after `Next::Take`.
    #[effect(edit)]
    fn take(job: JobId) -> Result<Answer<'i>, JobError<'i>>;
    /// Drops a picture at any point. One that is not there is no error.
    #[effect(edit)]
    fn cancel(job: JobId);
}

/// `ChartModule`, the contract as an async trait, and `ChartModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::ChartModuleApi, local_trait = "ChartModule");
}
