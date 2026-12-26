#![doc = include_str!("../README.md")]

mod axes;
mod drawn;
mod grounds;
mod marks;

use std::fmt;

use eventfull_chart_api::{ChartOwned, Checked, DrawnOwned, Flow, MarkOwned, OverOwned, PaneOwned, Place};
use ve_chart as ve;

use axes::Bad;
pub use drawn::{Drawn, Origin};
pub use grounds::Grounds;
use marks::Marks;

/// Why a checked drawing is no chart.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum DrawError {
    /// It is an overlay where a chart was to be, or a chart where an overlay was to be.
    Other,
    /// It goes over a pane that the chart does not have, or that has other units by now.
    Ground {
        /// The pane of the chart.
        pane: usize,
    },
    /// Its data is not what the chart takes.
    Data {
        /// Which pane or layer.
        at: Place,
        /// What is wrong.
        cause: ve::DataError,
    },
    /// A part of it is of a kind that this version does not draw.
    Newer(Place),
    /// The range of an axis has no width.
    Range(Place),
    /// It has no layout: no room, or an axis without a place for the values.
    Layout(ve::ChartError),
    /// A value lies so far outside of its axis that its place on screen is no number.
    Far,
}

impl DrawError {
    fn at(at: Place, bad: Bad) -> Self {
        match bad {
            Bad::Newer => Self::Newer(at),
            Bad::Range => Self::Range(at),
            Bad::Data(cause) => Self::Data { at, cause },
        }
    }
}

impl fmt::Display for DrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other => f.write_str("a chart was sent for an overlay, or an overlay for a chart"),
            Self::Ground { pane } => write!(f, "pane {} of the chart is not the one it was drawn for", pane.saturating_add(1)),
            Self::Data { at, cause } => write!(f, "{at}: {cause}"),
            Self::Newer(at) => write!(f, "{at}: it is of a kind that this version does not draw"),
            Self::Range(at) => write!(f, "{at}: the range of an axis has no width"),
            Self::Layout(cause) => write!(f, "{cause}"),
            Self::Far => f.write_str("a value is too far outside of what its axis shows"),
        }
    }
}

impl std::error::Error for DrawError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Data { cause, .. } => Some(cause),
            Self::Layout(cause) => Some(cause),
            Self::Other | Self::Ground { .. } | Self::Newer(_) | Self::Range(_) | Self::Far => None,
        }
    }
}

/// The chart that a module sent.
///
/// # Errors
///
/// It is an overlay, or the scale of its colours has no place for any of its values: a log scale, all of them below 0.
pub fn chart(checked: &Checked) -> Result<Drawn, DrawError> {
    let DrawnOwned::Chart(ChartOwned { panes, flow, fine_lines, notes }) = &checked.drawing().drawn else {
        return Err(DrawError::Other);
    };
    let mut marks = Marks::new(checked);
    let made = panes.iter().enumerate().map(|(at, PaneOwned { plane, layers, share })| {
        let plane = axes::plane(plane).map_err(|bad| DrawError::at(Place::Pane(at), bad))?;
        let layers = marks.layers(at, layers)?;
        Ok(ve::Pane::new(plane, layers).share(*share))
    });
    let made = made.collect::<Result<Vec<_>, DrawError>>()?;
    let flow = match flow {
        Flow::Down => ve::Flow::Down,
        Flow::Across => ve::Flow::Across,
        Flow::Unknown(_) => return Err(DrawError::Newer(Place::Drawing)),
    };
    let origins = panes
        .iter()
        .enumerate()
        .map(|(at, pane)| (0..pane.layers.len()).map(|layer| of_module(at, layer)).collect());
    let chart = ve::Chart::new(made).flow(flow).fine_lines(*fine_lines).notes(notes.iter().map(String::as_str));
    Ok(Drawn::new(chart, origins.collect()))
}

/// `chart` with the layers that a module sent for its panes.
///
/// The axes stay over what the app's own layers reach, whatever a module adds: its marks outside are cut off. Marks
/// that fill an area lie under all of the app's layers. The others lie over the app's fills and under its lines and
/// points, which also win a click: ask [Drawn::hit].
///
/// A module can still take room, with a scale of colours beside the pane, or have no layout. When this or
/// [Drawn::lay_out] fails, the app draws its own chart alone, which needs nothing of the module.
///
/// # Errors
///
/// It is a chart, or `chart` has other planes, units or scales than those it was drawn for, or has no layout itself.
pub fn overlay(checked: &Checked, chart: &ve::Chart) -> Result<Drawn, DrawError> {
    let DrawnOwned::Overlay(overlay) = &checked.drawing().drawn else {
        return Err(DrawError::Other);
    };
    let grounds = Grounds::of(chart);
    let mut marks = Marks::new(checked);
    let mut made = held(chart)?;
    let of_app = |pane: usize| (0..).map(move |layer| Origin::App { pane, layer, row: None });
    let mut origins: Vec<Vec<Origin>> = chart
        .panes
        .iter()
        .enumerate()
        .map(|(at, pane)| of_app(at).take(pane.layers.len()).collect())
        .collect();
    for (at, OverOwned { pane, on, layers }) in overlay.over.iter().enumerate() {
        let pane = usize::from(*pane);
        let other = DrawError::Ground { pane };
        let ground = grounds.list().get(pane).ok_or(other.clone())?;
        let brings_colours = layers.iter().any(|layer| layer.shades.is_some() || matches!(layer.mark, MarkOwned::Cells(_)));
        if !grounds::fits(on, &ground.on) || (ground.has_colours && brings_colours) {
            return Err(other);
        }
        let (Some(to), Some(origins)) = (made.panes.get_mut(pane), origins.get_mut(pane)) else {
            return Err(other);
        };
        let new = marks.layers(at, layers)?;
        let new = new.into_iter().enumerate().map(|(layer, made)| (made, of_module(at, layer)));
        let (filled, open): (Vec<_>, Vec<_>) = new.partition(|(layer, _)| is_filled(layer));
        let app = std::mem::take(&mut to.layers).into_iter().zip(std::mem::take(origins)).collect::<Vec<_>>();
        // over what fills the pane, else nothing of the module is seen over a map; under each line of the app
        let first_open = app.iter().position(|(layer, _)| !is_filled(layer)).unwrap_or(app.len());
        let mut app = app.into_iter();
        let ground = app.by_ref().take(first_open).collect::<Vec<_>>();
        let all = filled.into_iter().chain(ground).chain(open).chain(app);
        (to.layers, *origins) = all.unzip();
    }
    Ok(Drawn::over(made, origins, chart.clone()))
}

const fn of_module(pane: usize, layer: usize) -> Origin {
    Origin::Module { pane, layer, row: 0 }
}

/// Whether the marks of `layer` hide what is under them.
pub(crate) const fn is_filled(layer: &ve::Layer) -> bool {
    use ve::Mark as M;
    layer.shades.is_some()
        || matches!(
            layer.mark,
            M::Area(_) | M::Bars { .. } | M::Band(_) | M::Region { .. } | M::Cells { .. } | M::Boxes(_)
        )
}

/// `chart` with each axis fixed over what its layers reach now. An axis without any layer stays as it is.
fn held(chart: &ve::Chart) -> Result<ve::Chart, DrawError> {
    let mut chart = chart.clone();
    if chart.panes.iter().all(|pane| pane.layers.is_empty()) {
        return Ok(chart);
    }
    // a square plane widens one of its axes for the size it is drawn at, which is done again then
    let mut plain = chart.clone();
    for pane in &mut plain.panes {
        if let ve::Plane::Xy(xy) = &mut pane.plane {
            xy.square = false;
        }
    }
    let words = ve::Words::default();
    let room = 1000.0 * chart.panes.len() as f32;
    let mut layout = ve::Layout::new();
    let scene = layout.update(&plain, &ve::Canvas::new([room, room], &words)).map_err(DrawError::Layout)?;
    // from the last pane, as an axis is of all the panes after it that share it
    let mut is_used = [false; 2];
    for (pane, area) in chart.panes.iter_mut().zip(scene.panes()).rev() {
        let on = |side| pane.layers.iter().any(|layer| layer.side == side);
        let [left, right_used] = [on(ve::Side::Left), on(ve::Side::Right)];
        match (&mut pane.plane, &area.place) {
            (ve::Plane::Xy(xy), ve::Place::Xy { x, y, right }) => {
                let here = [left || right_used, left];
                let axes = [(&mut xy.x, x), (&mut xy.y, y)];
                for (((axis, placed), here), used) in axes.into_iter().zip(here).zip(&mut is_used) {
                    *used |= here;
                    if let ve::AxisOf::Own(axis) = axis
                        && std::mem::take(used)
                    {
                        axis.range = ve::Range::Fixed(placed.span());
                    }
                }
                if let (Some(axis), Some(placed), true) = (&mut xy.right, right, right_used) {
                    axis.range = ve::Range::Fixed(placed.span());
                }
            }
            (ve::Plane::Polar(polar), ve::Place::Polar { out, .. }) if left || right_used => {
                polar.radius.range = ve::Range::Fixed(out.span());
            }
            _ => {}
        }
    }
    Ok(chart)
}
