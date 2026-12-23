//! A grid: each of its axes against time, its mean and most along them, and how its cells spread.

use eventfull_spread::{Along, Cells as Counted, Spread};
use eventfull_store::GridShape;
use ww_tape::FixedAxisOwned;

use super::Count;
use super::numbers::{Bars, BarsScale, TimeSpan, ticks_of, value_text};
use super::series::unit_name;
use crate::heatmap::{AxisTick, Coords, LevelRange, LevelScale, holds_counts, holds_levels, round_step};
use crate::series::DisplayUnit;

/// The most bars of the cells' values.
const VALUE_BARS_MAX: usize = 64;
/// The width of the figure along an axis its coordinates are chosen for, and the room of one, in points.
const COORDS_PX: (f64, f64) = (560.0, 90.0);
/// Lines across the figure along an axis, at most.
const LEVEL_LINES_MAX: f64 = 6.0;

/// The cells of a grid.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cells {
    shape: GridShape,
    unit: String,
}

impl Cells {
    pub(super) fn new(shape: GridShape) -> Self {
        Self { unit: unit_name(shape.unit.as_ref()), shape }
    }

    /// The cells of one time step.
    pub(super) fn per_step(&self) -> u64 {
        self.shape.axes.iter().map(|a| u64::from(a.extent.0)).product()
    }

    /// The numbers in one cell.
    pub(super) fn values(&self) -> usize {
        self.shape.lanes
    }

    /// The levels its colours span over cells from `least` to `most`.
    fn range(&self, least: f64, most: f64) -> Option<LevelRange> {
        if holds_levels(&self.shape) {
            LevelRange::of_levels(least, most, None)
        } else if holds_counts(&self.shape) {
            LevelRange::of_counts(most)
        } else {
            LevelRange::of_stats(least, most, None)
        }
    }
}

/// A grid's figures.
#[derive(Debug, Clone, PartialEq)]
pub struct GridFigure {
    /// The time along every picture.
    pub time: TimeSpan,
    /// The levels at the low and the high end of the colours, as text.
    pub level_texts: (String, String),
    /// Each fixed axis of the grid.
    pub axes: Vec<AxisFigure>,
    /// How often which values come; None where all cells are one value.
    pub bars: Option<Bars>,
    /// The values at the bars' ends, and the width of a bar where all have one.
    pub bar_texts: Option<(String, String, Option<String>)>,
}

/// A grid along one of its axes, over all the others.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisFigure {
    /// The axis' name.
    pub name: String,
    /// Its first and last coordinate: "0 Hz to 96 kHz".
    pub extent: String,
    /// The axis against time.
    pub picture: HeatPicture,
    /// The mean level at places along the axis, 0 to 1 both ways; a gap where nothing is counted.
    pub mean: Vec<[f64; 2]>,
    /// The highest level at the same places.
    pub most: Vec<[f64; 2]>,
    /// Round coordinates along the axis.
    pub coords: Vec<AxisTick>,
    /// Round levels up the figure.
    pub levels: Vec<AxisTick>,
}

/// Colours over time and an axis.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPicture {
    /// Columns along time and rows along the axis.
    pub size: [usize; 2],
    /// Where a cell lies in the colours, 0 to 1, row after row from the axis' far end; NaN where nothing is counted.
    pub cells: Vec<f32>,
    /// Where the first column starts and the last one ends along the time: they may stick out a little.
    pub across: (f64, f64),
}

pub(super) fn figure(cells: &Cells, counted: &Counted, spreads: &[Spread], count: &Count<'_>) -> Option<GridFigure> {
    let (first, last) = counted.axes().first()?.picture().span()?;
    let last = last.saturating_add(ticks_of(cells.shape.period));
    let time = TimeSpan::new(count.clock, first, last);
    let spread = spreads.first()?;
    let range = cells.range(spread.least()? * count.worth, spread.most()? * count.worth)?;
    let unit = DisplayUnit::from(range.scale.unit(&cells.unit));
    let axes = cells.shape.axes.iter().zip(counted.axes());
    let (bars, bar_texts) = value_bars(spread, range.scale, count.worth, unit);
    Some(GridFigure {
        axes: axes.map(|(axis, along)| axis_figure(axis, along, (&range, unit), (first, last, count))).collect(),
        time,
        level_texts: (value_text(range.lo, unit), value_text(range.hi, unit)),
        bars,
        bar_texts,
    })
}

type BarTexts = Option<(String, String, Option<String>)>;

/// The bars of the cells: a power's on a log scale, as its levels are.
fn value_bars(spread: &Spread, scale: LevelScale, worth: f64, unit: DisplayUnit<'_>) -> (Option<Bars>, BarTexts) {
    let along = if scale == LevelScale::Decibels {
        BarsScale::Log
    } else {
        BarsScale::Linear
    };
    let bars = Bars::new(spread, along, VALUE_BARS_MAX, worth);
    let texts = bars.as_ref().map(|b| {
        let end = |v: f64| value_text(scale.level(v), unit);
        (end(b.ends.0), end(b.ends.1), b.width.map(|w| value_text(w, unit)))
    });
    (bars, texts)
}

fn axis_figure(
    axis: &FixedAxisOwned,
    along: &Along,
    (range, unit): (&LevelRange, DisplayUnit<'_>),
    (first, last, count): (i64, i64, &Count<'_>),
) -> AxisFigure {
    let level = |v: Option<f64>| v.map_or(f64::NAN, |v| range.along(range.scale.level(v * count.worth)));
    let coords = Coords::of(axis);
    let name = unit_name(axis.unit.as_ref());
    let of_axis = DisplayUnit::from(name.as_str());
    let cells = f64::from(along.cells().max(1));
    let line = |of: fn(&eventfull_spread::Stat) -> Option<f64>| {
        let places = along.places().iter().zip((0..along.cells()).step_by(along.cells_per_place() as usize));
        let point = |(stat, cell): (&eventfull_spread::Stat, u32)| {
            let end = cell.saturating_add(along.cells_per_place()).min(along.cells());
            [f64::from(cell + end) / 2.0 / cells, level(of(stat))]
        };
        places.map(point).collect()
    };
    let (from, to) = (coords.at(0.5 / cells), coords.at(1.0 - 0.5 / cells));
    AxisFigure {
        name: axis.name.clone(),
        extent: format!("{} to {}", value_text(from, of_axis), value_text(to, of_axis)),
        picture: picture(along, level, (first, last)),
        mean: line(eventfull_spread::Stat::mean),
        most: line(eventfull_spread::Stat::most),
        coords: coords.ticks(COORDS_PX, &name),
        levels: levels(range, unit),
    }
}

fn picture(along: &Along, level: impl Fn(Option<f64>) -> f64, (first, last): (i64, i64)) -> HeatPicture {
    let columns = along.picture();
    let (width, height) = (columns.len(), columns.rows());
    let mut cells = vec![f32::NAN; width * height];
    for (x, column) in columns.iter().enumerate() {
        for (y, mean) in column.iter().enumerate() {
            // the axis' first cells lie at the bottom
            if let Some(cell) = cells.get_mut((height - 1 - y) * width + x) {
                #[expect(clippy::cast_possible_truncation, reason = "a share of the colours")]
                let share = level(mean.mean()) as f32;
                *cell = share;
            }
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "places drawn, not stored")]
    let at = |tick: i64| tick.saturating_sub(first) as f64 / last.saturating_sub(first).max(1) as f64;
    HeatPicture {
        size: [width, height],
        cells,
        across: (at(columns.ticks(0).start), at(columns.ticks(width.saturating_sub(1)).end)),
    }
}

/// Round levels over `range`, from its low end up.
fn levels(range: &LevelRange, unit: DisplayUnit<'_>) -> Vec<AxisTick> {
    let span = range.hi - range.lo;
    if !(span > 0.0 && span.is_finite()) {
        return Vec::new();
    }
    let step = round_step(span / LEVEL_LINES_MAX);
    let first = (range.lo / step).ceil();
    let values = (0..).map(|k| (first + f64::from(k)) * step).take_while(|v| *v <= range.hi);
    values.map(|v| AxisTick { at: (v - range.lo) / span, text: value_text(v, unit) }).collect()
}
