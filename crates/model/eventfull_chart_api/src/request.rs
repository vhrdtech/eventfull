//! What an app asks of a chart.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
#[cfg(feature = "std")]
use eventfull_table_api::InputOwned;
use eventfull_table_api::{Input, Region};
use shrink_wrap::prelude::*;

use crate::On;
#[cfg(feature = "std")]
use crate::OnOwned;

/// A picture to draw: the chart, what it is drawn from, and all that it may name. The rows of the tables follow in blocks.
///
/// A place in a drawing counts in the lists here. A module is told of nothing else, and never of a key or an address.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Request<'i> {
    /// The id of the chart.
    pub chart: &'i str,
    /// The tables, those of the chart's first input first. A drawing may use their columns of numbers without sending
    /// them, and its clicks may select their rows.
    pub tables: RefVec<'i, Input<'i>>,
    /// The values of every settings group the chart names, each once.
    pub settings: RefVec<'i, GroupValue<'i>>,
    /// The names of the tracks that a click may show.
    pub tracks: RefVec<'i, &'i str>,
    /// The properties that a click may set. None unless it [may](Self::may_set).
    pub properties: RefVec<'i, PropertyInfo<'i>>,
    /// Whether a person allowed this module to set them. A drawing with [Click::Set](crate::Click::Set) is refused where
    /// not, and always over a chart of the app.
    pub may_set: bool,
    /// The panes of the app's chart, for an overlay. None for a tile.
    pub grounds: RefVec<'i, GroundInfo<'i>>,
    /// What is seen of the picture.
    pub view: View<'i>,
}

/// A property of a device, as a module is told of it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PropertyInfo<'i> {
    /// Its name.
    pub name: &'i str,
    /// Its unit, empty for none.
    pub unit: &'i str,
    /// The least value.
    pub min: f64,
    /// The most.
    pub max: f64,
}

/// A pane of a chart that the app draws.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct GroundInfo<'i> {
    /// Its plane, units and scales. An overlay says the same of the pane it means.
    pub on: On<'i>,
    /// Whether it has colours by a value already. Then a layer over it may not have any.
    pub has_colours: bool,
}

/// What is seen of a picture: how large it is, and where the person zoomed in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct View<'i> {
    /// Its width in points.
    pub width: f32,
    /// Its height in points.
    pub height: f32,
    /// The panes a person zoomed or moved, each once. A chart may send finer numbers for them, and fixes its axes over
    /// them.
    pub windows: RefVec<'i, Window>,
}

/// The part of a pane that is seen.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Window {
    /// The pane: of the chart's last drawing, or of the app's chart under an overlay.
    pub pane: u16,
    /// From where to where across, in the unit of the axis. `None`: all of it.
    pub x: Option<Region>,
    /// The same up, or outwards.
    pub y: Option<Region>,
}
