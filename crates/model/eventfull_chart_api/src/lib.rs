#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]

mod axis;
mod chart;
mod check;
mod click;
mod data;
mod layer;
mod limits;
mod mark;
mod offered;
mod refused;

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
pub use layer::{Dash, Layer, Look, Role, Shades, Side, Symbol};
#[cfg(feature = "std")]
pub use layer::{LayerOwned, ShadesOwned};
pub use limits::*;
pub use mark::{Arrows, Band, Bars, Boxes, Cells, Circles, Contours, Error, Gap, GapWhy, Grow, Mark, Names, RegionMark, Rule, Series};
#[cfg(feature = "std")]
pub use mark::{CellsOwned, ContoursOwned, MarkOwned, NamesOwned, SeriesOwned};
pub use offered::{Ground, Offered, OfferedTable, Property};
pub use refused::{AxisAt, Place, Refused, What, Why};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();
