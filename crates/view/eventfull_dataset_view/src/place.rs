//! Places and areas of a drawing, in points.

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
    /// Its text, without the unit: `0.5`.
    pub text: String,
}

/// The ticks of `axis`: from the left for one that lies across, from the top for one that stands.
pub(crate) fn ticks_of(axis: &crate::ValueAxis, stands: bool) -> Vec<Tick> {
    let place = |v| axis.px(v).map(|at| if stands { axis.len_px - at } else { at });
    axis.tick_texts().into_iter().filter_map(|(v, text)| Some(Tick { at: place(v)?, text })).collect()
}
