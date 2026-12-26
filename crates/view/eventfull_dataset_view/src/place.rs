//! Places and areas of a drawing, in points.

use eventfull_dataset::Unit;
use eventfull_view::histogram::{Lies, Measured};

use crate::ValueAxis;

/// A place in points from the upper left of the drawing's area, y down.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    /// To the right.
    pub x: f64,
    /// Down.
    pub y: f64,
}

/// The room a drawing has, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    /// How wide it is.
    pub width: f64,
    /// How high it is.
    pub height: f64,
}

/// A box drawn over a plot, from any corner to the one across.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// The corner it began at.
    pub from: Place,
    /// The corner it ends at.
    pub to: Place,
}

/// A tick of an axis.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    /// Where it is along the axis, in points of the drawing: from the left, or from the top.
    pub at: f64,
    /// Its text. The unit, in the axis' prefix, stands at the highest number: `1.0 MHz`.
    pub text: String,
}

/// The ticks of an axis, and where its fine lines are, both from the left or from the top.
pub(crate) struct Ticks {
    pub(crate) main: Vec<Tick>,
    pub(crate) fine: Vec<f64>,
}

/// The ticks of `axis` in `unit`: from the left for one that lies across, from the top for one that stands.
pub(crate) fn ticks_of(axis: &ValueAxis, unit: &Unit, lies: Lies) -> Ticks {
    let place = |v| axis.px(v).map(|at| if lies == Lies::Up { axis.len_px - at } else { at });
    let ticks = axis.ticks(lies, Measured::In(unit.symbol().into()));
    Ticks {
        main: ticks.main.into_iter().filter_map(|(v, text)| Some(Tick { at: place(v)?, text })).collect(),
        fine: ticks.fine.into_iter().filter_map(place).collect(),
    }
}
