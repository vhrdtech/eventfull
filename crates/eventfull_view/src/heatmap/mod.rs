//! The heat-map lane of a grid track: one fixed axis (a spectrogram's frequency) across the lane against time along
//! it, each point coloured by its level.
//!
//! A lane is a raster of a column per pixel along time and a row per point along the fixed axis, row 0 at its low end.
//! The columns start at times that stay put while the view pans, so a pan moves the same picture ([HeatmapLane::start_px]).
//! Each cell holds the highest level of the grid's cells it covers, so a click or a line a pixel wide stays in view at any
//! zoom. Zoomed in, the cells come from the grid's chunks, at the space overview level whose cells are no finer than a
//! row; zoomed out in time, from its tiles' summary nodes, at the level whose nodes are no longer than a column. Either
//! way a layout reads the blocks meeting the window, never the whole track.
//!
//! The levels' range comes from the grid's statistics: its tiles' summary nodes give the highest value, the lowest and
//! the noise floor, a low percentile of their means ([HeatmapFloor]). A power is drawn in decibels, as is a grid of levels in
//! dB (a spectrogram's compact form); the colours from a [ColourMap] the host picks for its background.

mod card;
mod colour;
mod direction;
mod layers;
mod strip;

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::{RunId, TrackId, TrackNoteOwned};
use eventfull_store::{ChainReader, GridBlocks, GridIndex, GridShape, PieceSources, StoreError};
use eventfull_time::{Clock, Tick};
use ww_tape::{AxisCoordsOwned, Element, ElementDesc, FixedAxisOwned};

pub use colour::{ColourMap, DB_SPAN_NO_FLOOR, LEVEL_SPANS, LevelFloor, LevelRange, LevelScale, LevelSpan, LevelsShown};
pub use direction::AxisDirection;
pub use layers::{HeatmapLayer, LayerClock, layout_layers_into};

use crate::lane_map::{Place, Shown, Unplaced};
use crate::series::{DisplayUnit, LaneDigits};
use crate::{LaneMap, Orientation, TimeAxis};
use strip::{Canvas, Reading, StripKey, Strips};

/// Cells a lane's raster holds at most along each side: a longer lane's columns are several pixels wide.
pub const RASTER_SIDE_MAX: usize = 8192;
/// Share of a column a time may lie past a column's edge and still count as on it: rounding of where times lie along
/// must not move an edge into the next column from a frame to the next.
const COLUMN_SLACK: f64 = 1e-3;
/// Share a summary node may be longer than a column and still be drawn, for the same rounding.
const NODE_SLACK: f64 = 1e-6;
/// Layouts made in the process, for [HeatmapLane::version]: one counter, so no two lanes' layouts share a version.
static LAYOUTS: AtomicU64 = AtomicU64::new(0);
/// Significant digits of the level under the pointer, counted at the levels' larger bound: "\u{2007}−31.4 dB" down to −120.
const LEVEL_DIGITS: u8 = 4;
/// Significant digits of the width of an axis' cell that the coordinate under the pointer keeps.
const CELL_DIGITS: u8 = 2;
/// Summary nodes along a grid's time at least whose means set the levels' floor ([range_of]).
const FLOOR_NODES: u64 = 64;
/// Decibels the mean level of noise lies below the level of its mean power: 10·γ/ln 10, γ Euler's constant, for the
/// exponentially distributed powers of a periodogram of Gaussian noise. A grid of levels keeps their mean, which this
/// raises to the floor a grid of the same powers gives ([range_of]). An average of frames spreads less: its floor
/// lies up to this much higher than its powers' would.
const MEAN_LEVEL_BELOW_POWER_DB: f64 = 2.506_8;
/// Blocks a layout reads at most by default: some 3 ms of chunks.
const BLOCKS_DEFAULT: usize = 256;
/// Points a preview's summary node spans at most, when a level's nodes are this short.
const PREVIEW_NODE_PX_MAX: f64 = 64.0;
/// Points between two coordinate ticks at least, with time along: their texts lie one above the other.
const TICK_GAP_PX: f64 = 20.0;
/// Points between two coordinate ticks at least, with time down: their texts lie side by side.
const TICK_GAP_DOWN_PX: f64 = 48.0;

/// What a heat-map lane is laid out from, besides the track.
pub struct HeatmapLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock: the axis' clock, or the source of `map`.
    pub clock: &'a Clock,
    /// The map from the track's clock to the axis' clock, when they differ: a two-way route of the store's clock
    /// graph.
    pub map: Option<LaneMap<'a>>,
    /// Which way time runs.
    pub orientation: Orientation,
    /// Which way the fixed axis runs across the lane (TL-270).
    pub direction: AxisDirection,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// Pixels per point of the screen the lane is drawn on: a column is a pixel wide.
    pub pixels_per_point: f32,
    /// What one layout may read.
    pub budget: HeatmapBudget,
    /// Where the levels' range starts.
    pub floor: HeatmapFloor,
}

/// Where a heat-map lane's levels' range starts.
///
/// By default it starts at the grid's lowest level: every level the data holds has a colour of its own. Else it starts
/// at the average of the quietest area, a low percentile of the grid's whole tiles' mean levels: the noise floor. With
/// a span set it starts that far below the top if that is higher. A tile cut short by the grid's edge is left out: one bin wide, its mean wanders far from the floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatmapFloor {
    /// The percentile of the tiles' mean levels the range starts at unless it shows all, 0 the lowest to 100 the highest:
    /// [FLOOR_PERCENTILE_DEFAULT] by default.
    pub percentile: f64,
    /// Which levels have colours of their own (TL-294).
    pub levels: LevelsShown,
}

/// The percentile [HeatmapFloor] takes by default: the 5th.
pub const FLOOR_PERCENTILE_DEFAULT: f64 = 5.0;

impl Default for HeatmapFloor {
    fn default() -> Self {
        Self { percentile: FLOOR_PERCENTILE_DEFAULT, levels: LevelsShown::All }
    }
}

/// What one layout of a heat-map lane may read (TL-231): past it the lane shows what it read so far, a coarser
/// picture where it has none, and is pending ([HeatmapLane::pending]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeatmapBudget {
    /// Blocks read at most, chunks or summary blocks; a read takes a band of tiles of a slice of columns at least.
    pub blocks: usize,
}

impl Default for HeatmapBudget {
    fn default() -> Self {
        Self { blocks: BLOCKS_DEFAULT }
    }
}

/// Why a heat-map lane could not be laid out.
#[derive(Debug)]
pub enum HeatmapError {
    /// The store refused a read.
    Store(StoreError),
    /// The track is not a grid of one fixed axis and one value per cell.
    Shape,
    /// The track's ticks don't land on the axis: another clock without a two-way map to it.
    Unplaced,
}

impl std::fmt::Display for HeatmapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Shape => f.write_str("not a grid of one fixed axis and one value per cell"),
            Self::Unplaced => f.write_str("the track's clock doesn't land on the axis"),
        }
    }
}

impl std::error::Error for HeatmapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Shape | Self::Unplaced => None,
        }
    }
}

impl From<StoreError> for HeatmapError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<Unplaced> for HeatmapError {
    fn from(_: Unplaced) -> Self {
        Self::Unplaced
    }
}

/// Where a lane's cells came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// Nothing: the window shows none of the grid.
    #[default]
    None,
    /// The grid's chunks at space overview level `level` (0: as written).
    Cells {
        /// The overview level.
        level: u8,
    },
    /// The tiles' summary nodes of level `level`.
    Nodes {
        /// The summary level.
        level: u8,
    },
}

/// A coordinate tick across the lane.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisTick {
    /// Where it lies across, 0 at the fixed axis' low end to 1 at its high end.
    pub at: f64,
    /// Its text, with the unit: "20 kHz".
    pub text: String,
}

/// What the lane shows at one point.
#[derive(Debug, Clone, PartialEq)]
pub struct Pointed {
    /// The coordinate of the point's row, with the unit: "12.4 kHz".
    pub coordinate: String,
    /// The level there, with its unit: "−42.1 dB"; the highest of the cells the point covers.
    pub level: String,
}

/// A laid-out heat-map lane: its raster of levels, their range and the fixed axis' ticks.
#[derive(Debug, Clone, Default)]
pub struct HeatmapLane {
    /// Columns along time, [Self::column_px] wide each from [Self::start_px].
    pub columns: usize,
    /// Where the first column starts, in points along from the axis' start: 0 or less than a column before it. The
    /// columns keep whole columns from [TimeAxis::pan_anchor], so each holds the same times while the view pans; the
    /// painter puts the start on a whole pixel, and the picture moves as one.
    pub start_px: f64,
    /// Points a column is wide: a pixel, or whole pixels of a lane longer than [RASTER_SIDE_MAX] of them.
    pub column_px: f64,
    /// Rows across, row 0 at the fixed axis' low end.
    pub rows: usize,
    /// Which way the fixed axis runs across the lane, as laid out (TL-270).
    pub direction: AxisDirection,
    /// The level of each cell, row by row: NaN where the grid has none.
    pub levels: Vec<f32>,
    /// The levels the colours span.
    pub range: LevelRange,
    /// The fixed axis' name: "frequency".
    pub name: String,
    /// The fixed axis' unit: "Hz"; empty without one.
    pub unit: String,
    /// The coordinate ticks across.
    pub ticks: Vec<AxisTick>,
    /// Where the cells came from.
    pub source: Source,
    /// Blocks the layout read: chunks or summary blocks; those read before for the window are kept.
    pub blocks: usize,
    /// Blocks that met the window but didn't read: their cells are missing.
    pub unread: usize,
    /// Blocks the levels' range was folded from in the layout: of a grown grid, those past the steps folded before.
    pub range_blocks: usize,
    /// Blocks of the window are left to read, past the layout's budget: a coarser picture stands in for them, and
    /// the next layout of the same view reads on (TL-231).
    pub pending: bool,
    /// Names each layout, never the same twice in a process: a painter keeps the raster's picture while it stays.
    pub version: u64,
    /// The producer's note on why the track holds nothing over a span ([TrackNote](eventfull_core::TrackNote)), where
    /// the window shows that span; none without one.
    pub note: Option<HeatmapNote>,
    /// The axis as the lane reads it, for the pointer
    coords: Coords,
    /// What the lane was laid out from
    kept: Option<Kept>,
    /// The levels read, by time step
    strips: Strips,
    /// The means the levels' range was taken from, for a grown grid's to be folded on
    fold: RangeFold,
    /// The lane of each layer, of a lane over several (TL-255)
    parts: Vec<Self>,
    /// What a lane over several layers was drawn from, while it stands
    composed: Option<layers::Composed>,
}

/// A producer's note on a heat-map lane: its text over the span it is about.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatmapNote {
    /// "shorter than one frame: 1000 of 4096 samples".
    pub text: String,
    /// Where its span starts and ends along the lane, points from the lane's start, past its edges too.
    pub along: (f64, f64),
}

/// The minimum, maximum and means a grid's levels' range is taken from ([range_of]), kept for the grid's next index:
/// one that holds more of the same steps folds on from them.
#[derive(Debug, Clone, Default)]
struct RangeFold {
    /// The grid, a track of a run, and its steps folded; None before a fold
    grid: Option<(TrackId, Option<RunId>)>,
    items: Range<u64>,
    /// The summary level the means are of; None for the tiles' chunks as written
    level: Option<u8>,
    lo: f64,
    hi: f64,
    /// The lowest value that has a level: of the nodes and chunks without a cell of no power
    lowest: f64,
    /// Each node's or chunk's mean by the first cell of its tile and its first step, and whether its tile is whole
    means: BTreeMap<(u32, u64), (f64, bool)>,
    /// The first step of each tile's last node or chunk, by the tile's first cell: a refresh may make it longer
    last: BTreeMap<u32, u64>,
}

impl RangeFold {
    /// Ready to fold grid `grid` over `index` at summary level `level`: on from the steps folded before where `index`
    /// holds more of them at the same level, else from none. The first step whose nodes or chunks are read.
    fn renew(&mut self, grid: (TrackId, Option<RunId>), index: &GridIndex, level: Option<u8>) -> u64 {
        let items = index.items();
        let on = self.grid == Some(grid) && self.level == level && items.start == self.items.start && items.end >= self.items.end;
        if !on {
            *self = Self {
                grid: Some(grid),
                level,
                lo: f64::INFINITY,
                hi: f64::NEG_INFINITY,
                lowest: f64::INFINITY,
                ..Self::default()
            };
        }
        self.items = items.clone();
        self.last.values().min().copied().unwrap_or(items.start)
    }
}

/// What a lane was laid out from: the grid's index and the range taken from it, and the view while a layout over it
/// stands.
#[derive(Debug, Clone)]
struct Kept {
    index: Arc<GridIndex>,
    range: LevelRange,
    /// The floor the range was found with
    floor: HeatmapFloor,
    /// The direction the lane was laid out in
    direction: AxisDirection,
    /// The axis, the lane's thickness and the pixels per point of the last layout; None after one that failed or went
    /// through a map
    view: Option<(TimeAxis, f64, f32)>,
    /// The lane's thickness and the gap between ticks its ticks were laid out for
    ticks_for: (f64, f64),
    /// The producer's note on the track it took
    note: Option<TrackNoteOwned>,
}

impl HeatmapLane {
    /// The level at `column` and `row`; NaN where the grid has none.
    pub fn level(&self, column: usize, row: usize) -> f32 {
        self.levels.get(row * self.columns + column).copied().unwrap_or(f32::NAN)
    }

    /// The colour of `column` and `row`, from colour map `map` along the range; None where the grid has no level.
    pub fn colour(&self, map: ColourMap, column: usize, row: usize) -> Option<[u8; 3]> {
        map.colour(self.range.along(f64::from(self.level(column, row))))
    }

    /// What the lane shows at `along` points along time and `across` points across, from the lane's start: the
    /// coordinate and the level; None off the lane or where the grid has no level.
    pub fn pointed(&self, along: f64, across: f64, across_px: f64, orientation: Orientation) -> Option<Pointed> {
        let (column, row) = self.cell_at(along, across, across_px, orientation)?;
        let level = f64::from(self.level(column, row));
        let coordinate = self.coords.at((row as f64 + 0.5) / self.rows as f64);
        let unit = DisplayUnit::new(&self.unit, None);
        Some(Pointed {
            coordinate: self.coords.digits(unit).value_text(coordinate, unit),
            level: self.level_digits().value_text(level, self.level_unit()),
        })
    }

    /// The column and the row of the raster at `along` points along time and `across` points across a lane `across_px`
    /// thick; None off the lane or where the grid has no level.
    fn cell_at(&self, along: f64, across: f64, across_px: f64, orientation: Orientation) -> Option<(usize, usize)> {
        if !(along >= 0.0 && across >= 0.0 && across < across_px && self.rows > 0) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a point of the lane, not below 0"
        )]
        let column = ((along - self.start_px) / self.column_px).floor() as usize;
        let at = self.direction.across(across / across_px, orientation).clamp(0.0, 1.0);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a row of the raster")]
        let row = ((at * self.rows as f64).floor() as usize).min(self.rows - 1);
        (column < self.columns && !self.level(column, row).is_nan()).then_some((column, row))
    }

    /// The lowest and the highest level it colours, whole, for a legend: "−95", "−20 dB".
    pub fn range_texts(&self) -> (String, String) {
        let unit = self.level_unit();
        let (lo, hi) = (self.range.lo.round(), self.range.hi.round());
        let digits = LaneDigits::of_span((lo, hi), Some(1.0), 1, unit);
        let bare = DisplayUnit::new("", None);
        (digits.tick_shown(lo, bare).to_string(), digits.tick_shown(hi, unit).to_string())
    }

    /// The unit of its levels.
    fn level_unit(&self) -> DisplayUnit<'_> {
        DisplayUnit::new(self.range.scale.unit(""), None)
    }

    /// The digits of every level in its range: counts whole, others to [LEVEL_DIGITS].
    fn level_digits(&self) -> LaneDigits {
        let counts = self.kept.as_ref().is_some_and(|k| holds_counts(k.index.shape()));
        let (step, digits) = if counts { (Some(1.0), 1) } else { (None, LEVEL_DIGITS) };
        LaneDigits::of_span((self.range.lo, self.range.hi), step, digits, self.level_unit())
    }

    /// Empty, `columns` along by `rows`, keeping the range taken from the grid.
    fn clear(&mut self, along: Columns, rows: usize) {
        let columns = along.count;
        self.columns = columns;
        self.start_px = along.start_px;
        self.column_px = along.column_px;
        self.rows = rows;
        self.levels.clear();
        self.levels.resize(columns * rows, f32::NAN);
        self.ticks.clear();
        self.source = Source::None;
        self.blocks = 0;
        self.unread = 0;
        self.range_blocks = 0;
        self.pending = false;
        self.note = None;
        self.version = LAYOUTS.fetch_add(1, Ordering::Relaxed) + 1;
    }
}

/// A raster's columns along the lane.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Columns {
    count: usize,
    /// Where the first starts, points along
    start_px: f64,
    /// Points a column is wide
    column_px: f64,
}

impl Columns {
    /// The columns over `axis` on a screen of `pixels_per_point`: a pixel wide, or the fewest whole pixels that keep
    /// them to [RASTER_SIDE_MAX], whole columns from the axis' pan anchor, one more than the axis at its end: the
    /// painter may move the picture back by half a pixel.
    fn over(axis: &TimeAxis, pixels_per_point: f32) -> Self {
        let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
            f64::from(pixels_per_point)
        } else {
            1.0
        };
        let len = axis.len_px().max(0.0);
        // two columns at most past the axis' own
        let wide = (len * ppp / (RASTER_SIDE_MAX - 2) as f64).ceil().max(1.0);
        let column_px = wide / ppp;
        let phase = (axis.pan_anchor() / column_px).rem_euclid(1.0);
        // an anchor on a column's edge but for rounding is on it
        let phase = if phase > 1.0 - COLUMN_SLACK || phase < COLUMN_SLACK {
            0.0
        } else {
            phase
        };
        let start_px = if phase > 0.0 { (phase - 1.0) * column_px } else { 0.0 };
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to the raster")]
        let count = if len > 0.0 {
            (((len - start_px) / column_px).ceil() as usize + 1).min(RASTER_SIDE_MAX)
        } else {
            0
        };
        Self { count, start_px, column_px }
    }

    /// The columns points `a` to `b` along meet, at least one where they meet the raster; none off it or for NaN.
    fn meeting(&self, a: f64, b: f64) -> Range<usize> {
        let (a, b) = ((a - self.start_px) / self.column_px, (b - self.start_px) / self.column_px);
        if a.is_nan() || b.is_nan() || b <= 0.0 || a >= self.count as f64 {
            return 0..0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "columns of the raster, held to it"
        )]
        let (first, end) = ((a + COLUMN_SLACK).max(0.0).floor() as usize, (b - COLUMN_SLACK).max(0.0).ceil() as usize);
        first..end.max(first + 1).min(self.count)
    }
}

/// A fixed axis as a lane reads it: the coordinate of each cell, in the axis' unit.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Coords {
    /// The coordinates of the cells, by cell
    cells: Vec<f64>,
}

impl Coords {
    /// The coordinates of `axis`' cells; the cell numbers where its coordinates are of a kind this build doesn't know.
    pub(crate) fn of(axis: &FixedAxisOwned) -> Self {
        let scale = axis.scale.to_f64();
        let n = axis.extent.0;
        #[expect(clippy::cast_precision_loss, reason = "a coordinate drawn, not stored")]
        let cells = match &axis.coords {
            AxisCoordsOwned::Regular { origin, step } => (0..n).map(|i| (*origin as f64 + f64::from(i) * *step as f64) * scale).collect(),
            AxisCoordsOwned::Listed(v) => v.iter().map(|c| *c as f64 * scale).collect(),
            AxisCoordsOwned::Unknown(_) => (0..n).map(f64::from).collect(),
        };
        Self { cells }
    }

    /// The coordinate at `at` across, 0 the low end of the first cell to 1 the high end of the last, between the
    /// cells' centres in proportion.
    pub(crate) fn at(&self, at: f64) -> f64 {
        let n = self.cells.len();
        let x = at * n as f64 - 0.5;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to the cells")]
        let i = (x.floor().max(0.0) as usize).min(n.saturating_sub(2));
        let (Some(a), Some(b)) = (self.cells.get(i), self.cells.get(i + 1).or(self.cells.get(i))) else {
            return f64::NAN;
        };
        a + (b - a) * (x - i as f64)
    }

    /// The digits of every coordinate from the low end to the high one: two neighbouring cells read apart.
    pub(crate) fn digits(&self, unit: DisplayUnit<'_>) -> LaneDigits {
        let (lo, hi) = (self.at(0.0), self.at(1.0));
        #[expect(clippy::cast_precision_loss, reason = "a width shown to a few digits")]
        let cell = (hi - lo).abs() / self.cells.len().max(1) as f64;
        LaneDigits::of_span((lo, hi), (cell > 0.0).then_some(cell), CELL_DIGITS, unit)
    }

    /// Ticks at round coordinates at least `gap` points apart over `across_px`, each where its coordinate lies,
    /// all in one prefix with as many decimals as the step between them needs.
    pub(crate) fn ticks(&self, (across_px, gap): (f64, f64), unit: &str) -> Vec<AxisTick> {
        let (lo, hi) = (self.at(0.0), self.at(1.0));
        let span = (hi - lo).abs();
        if !(span > 0.0 && across_px > 0.0) {
            return Vec::new();
        }
        let step = round_step(span * gap / across_px);
        let first = (lo.min(hi) / step).ceil();
        let u = DisplayUnit::new(unit, None);
        let digits = LaneDigits::of_span((lo, hi), Some(step), 1, u);
        (0..)
            .map(|k| (first + f64::from(k)) * step)
            .take_while(|v| *v <= lo.max(hi) + step * 1e-9)
            .take(usize::try_from((across_px / gap).ceil() as i64 + 1).unwrap_or(0))
            .map(|v| AxisTick {
                at: ((v - lo) / (hi - lo)).clamp(0.0, 1.0),
                text: digits.tick_shown(v, u).to_string(),
            })
            .collect()
    }
}

/// The smallest of 1, 2 and 5 times a power of ten at least `min`, which is above zero.
pub fn round_step(min: f64) -> f64 {
    let p = 10f64.powf(min.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|s| *s >= min).unwrap_or(10.0 * p)
}

/// The coordinates of the first cell of `axis` and the last, with the axis' unit.
pub(crate) fn axis_ends(axis: &FixedAxisOwned) -> [String; 2] {
    let coords = Coords::of(axis);
    let unit = unit_of(axis);
    let u = DisplayUnit::new(&unit, None);
    let first = coords.cells.first().copied().unwrap_or(f64::NAN);
    let last = coords.cells.last().copied().unwrap_or(f64::NAN);
    let digits = LaneDigits::of_span((first, last), None, CELL_DIGITS, u);
    [first, last].map(|v| digits.tick_shown(v, u).to_string())
}

/// The unit of `axis`' coordinates by its path, an exact_units unit: "Hz"; empty for plain numbers.
fn unit_of(axis: &FixedAxisOwned) -> String {
    axis.unit
        .as_ref()
        .map_or_else(String::new, |u| u.path.rsplit("::").next().unwrap_or_default().to_owned())
}

/// Whether grid `shape` holds levels in decibels: its items' unit is `dB`, as exact_units names it.
pub(crate) fn holds_levels(shape: &GridShape) -> bool {
    shape.unit.as_ref().is_some_and(|u| u.path.rsplit("::").next() == Some("dB"))
}

/// Whether a grid holds counts: whole numbers from 0, a histogram's.
pub(crate) fn holds_counts(shape: &GridShape) -> bool {
    shape.shape.element == ElementDesc::of(Element::U32)
}

/// The grid of `track`, the one fixed axis and its unit, where it is one a heat-map lane draws.
fn axis_of(index: &GridIndex) -> Result<(&FixedAxisOwned, String), HeatmapError> {
    let shape = index.shape();
    let [axis] = shape.axes.as_slice() else {
        return Err(HeatmapError::Shape);
    };
    if shape.lanes != 1 {
        return Err(HeatmapError::Shape);
    }
    Ok((axis, unit_of(axis)))
}

/// Lays out the heat-map lane of grid track `track` of `chain` into `lane`, as `input` says.
pub fn layout_into<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    input: &HeatmapLaneInput<'_>,
    lane: &mut HeatmapLane,
) -> Result<(), HeatmapError> {
    let index = chain.grid_index(track)?;
    let note = chain.described().track_notes.get(&track);
    let standing = |k: &Kept| {
        Arc::ptr_eq(&k.index, &index)
            && k.note.as_ref() == note
            && k.floor == input.floor
            && k.direction == input.direction
            && k.view
                .as_ref()
                .is_some_and(|(a, x, ppp)| a == input.axis && *x == input.across_px && *ppp == input.pixels_per_point)
    };
    if !lane.pending && lane.kept.as_ref().is_some_and(standing) {
        return Ok(());
    }
    let fresh = !lane.kept.as_ref().is_some_and(|k| Arc::ptr_eq(&k.index, &index));
    lane.strips.renew((track, chain.described().id), &index, fresh);
    let (axis, unit) = axis_of(&index)?;
    let place = Place::new(input.axis, input.clock, input.map)?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "points of a lane, held to the raster"
    )]
    let side = |px: f64| (px.ceil().max(0.0) as usize).min(RASTER_SIDE_MAX);
    let gap = match input.orientation {
        Orientation::Horizontal => TICK_GAP_PX,
        Orientation::Vertical => TICK_GAP_DOWN_PX,
    };
    // the ticks' texts take a unit's parse each: kept while the grid and the lane's thickness are the same
    let ticks_for = (input.across_px, gap);
    let ticks = std::mem::take(&mut lane.ticks);
    let ticks = if !fresh && lane.kept.as_ref().is_some_and(|k| k.ticks_for == ticks_for) {
        Some(ticks)
    } else {
        None
    };
    lane.clear(Columns::over(input.axis, input.pixels_per_point), side(input.across_px));
    lane.direction = input.direction;
    lane.name.clone_from(&axis.name);
    lane.unit.clone_from(&unit);
    if fresh {
        lane.coords = Coords::of(axis);
    }
    lane.ticks = ticks.unwrap_or_else(|| lane.coords.ticks(ticks_for, &unit));
    lane.range = range_of(chain, (track, &index), lane, input.floor)?;
    lane.kept = Some(Kept {
        index: Arc::clone(&index),
        range: lane.range,
        floor: input.floor,
        direction: input.direction,
        view: None,
        ticks_for,
        note: note.cloned(),
    });
    lane.note = note.and_then(|n| {
        let along = (place.along(input.axis, n.span.start()), place.along(input.axis, n.span.end()));
        (!along.0.is_nan() && !along.1.is_nan()).then(|| HeatmapNote { text: n.text.clone(), along })
    });
    if let Some(shown) = place.shown(input.axis, input.clock) {
        fill(chain, &index, (input, &place, shown), lane)?;
    }
    // a map's segments may change under the same axis: a lane drawn through one is laid out again
    if input.map.is_none()
        && let Some(k) = &mut lane.kept
    {
        k.view = Some((input.axis.clone(), input.across_px, input.pixels_per_point));
    }
    Ok(())
}

/// The levels' range of grid `index`, kept in `lane` while the grid's index and `floor` are the same: up to its
/// maximum, down to its lowest level, or unless all are shown to the floor's percentile of its whole tiles' mean
/// levels; down to its minimum where a value is below zero; of a grid of counts, from none. The means are those of the
/// coarsest summary level with [FLOOR_NODES] nodes along the grid's time: a mean over a longer stretch takes in every transient's power, never the floor's. Of a grid
/// of levels a tile's mean level is raised by [MEAN_LEVEL_BELOW_POWER_DB]: the level of the mean power of the same
/// cells; a node or block whose maximum is an i16 grid's least value, no power (eventfull_spectrogram's `level_of`),
/// holds no level and is left out, and one whose minimum is it doesn't say its lowest level. A grid without a summary
/// level yet takes the means of its chunks' tiles; one without a cell or a level, [LevelRange::default]'s span in its own scale.
fn range_of<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, index): (TrackId, &Arc<GridIndex>),
    lane: &mut HeatmapLane,
    floor: HeatmapFloor,
) -> Result<LevelRange, HeatmapError> {
    if let Some(k) = &lane.kept
        && Arc::ptr_eq(&k.index, index)
        && k.floor == floor
    {
        return Ok(k.range);
    }
    let holds_levels = holds_levels(index.shape());
    let counts = holds_counts(index.shape());
    let none = if holds_levels {
        LevelRange { scale: LevelScale::Levels, ..LevelRange::default() }
    } else if counts {
        LevelRange { scale: LevelScale::Linear, lo: 0.0, hi: 1.0 }
    } else {
        LevelRange::default()
    };
    let steps = index.items().end.saturating_sub(index.items().start);
    let levels = || index.summary_levels();
    let (axis, _) = axis_of(index)?;
    let (extent, tile) = (axis.extent.0, axis.tile_extent.0);
    // the minimum and the maximum are the same at every level
    let level = levels()
        .filter(|(_, shift)| steps >> shift >= FLOOR_NODES)
        .last()
        .or_else(|| levels().next())
        .map(|(l, _)| l);
    let fold = &mut lane.fold;
    let from = fold.renew((track, chain.described().id), index, level);
    // the nodes and chunks from the first step of each tile's last: one a refresh made longer replaces its mean
    let time = index.tick_of(from).unwrap_or(i64::MIN)..i64::MAX;
    let scale = index.shape().scale.to_f64();
    // the value of no power: digital silence, read as it is, gave the range -3277.8 to -3276.8 dB
    let no_power = (holds_levels && index.shape().shape.element == ElementDesc::of(Element::I16)).then_some(f64::from(i16::MIN));
    let mut add = |(min, max, sum): (f64, f64, f64), (first_cell, across): (u32, u32), (first, items): (u64, u64)| {
        let last = fold.last.entry(first_cell).or_insert(first);
        *last = (*last).max(first);
        if no_power == Some(max) {
            return;
        }
        fold.lo = fold.lo.min(min * scale);
        fold.hi = fold.hi.max(max * scale);
        // no power has no level: of a node holding some, the lowest level is not known
        if no_power != Some(min) && (holds_levels || min > 0.0) {
            fold.lowest = fold.lowest.min(min * scale);
        }
        #[expect(clippy::cast_precision_loss, reason = "a mean's count of cells")]
        let cells = u64::from(across).saturating_mul(items) as f64;
        if cells > 0.0 {
            fold.means.insert((first_cell, first), (sum * scale / cells, across >= tile));
        }
    };
    let all = 0..extent;
    let box_ = std::slice::from_ref(&all);
    let visit = if let Some(level) = level {
        chain.grid_nodes(index, time, box_, level, |n| {
            if let (Some(c), Some(cells)) = (n.stats.channels.first(), n.cells.first()) {
                let across = n.cells.iter().map(|r| r.end - r.start).product::<u32>();
                add((c.min[0].as_f64(), c.max[0].as_f64(), c.sum[0]), (cells.start, across), (n.first_item, n.items));
            }
        })?
    } else {
        // no summary tree is placed before a piece's cut or the run's close: a live grid's first piece
        strip::read_cells(chain, index, (time, box_, 0), &mut |(first, count), cells, values| {
            let (min, max) = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
            add((min, max, values.iter().sum()), (cells.start, cells.end - cells.start), (first, count));
        })?
    };
    lane.range_blocks = visit.blocks;
    let fold = &lane.fold;
    if counts {
        return Ok(LevelRange::of_counts(fold.hi).unwrap_or(none));
    }
    // the mean of each whole tile's node or block, then of each where no tile is whole
    let any_whole = fold.means.values().any(|(_, whole)| *whole);
    let mut means: Vec<f64> = fold.means.values().filter(|(_, whole)| *whole == any_whole).map(|(m, _)| *m).collect();
    let (all, span) = (floor.levels == LevelsShown::All, floor.levels.span());
    let floor = percentile(&mut means, floor.percentile);
    if holds_levels {
        let lo = if all { fold.lowest } else { floor + MEAN_LEVEL_BELOW_POWER_DB };
        return Ok(LevelRange::of_levels(lo, fold.hi, span).unwrap_or(none));
    }
    let lo = if fold.lo < 0.0 {
        fold.lo
    } else if all && fold.lowest.is_finite() {
        fold.lowest
    } else if floor.is_finite() {
        floor.max(fold.lo)
    } else {
        fold.lo
    };
    Ok(LevelRange::of_stats(lo, fold.hi, span).unwrap_or(none))
}

/// The `p`th percentile of `values`, by nearest rank, NaN left out: the least value at least `p` percent of them are
/// no greater than. NaN without one.
fn percentile(values: &mut Vec<f64>, p: f64) -> f64 {
    values.retain(|v| !v.is_nan());
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a rank among the values"
    )]
    let rank = ((p.clamp(0.0, 100.0) / 100.0 * n as f64).ceil() as usize).clamp(1, n);
    let (_, v, _) = values.select_nth_unstable_by(rank - 1, f64::total_cmp);
    *v
}

/// Fill `lane`'s raster with the grid's levels over the window `shown` gives: from summary nodes where a node is no
/// longer than a column, else from chunks; kept by time step for the next layouts, read up to the input's budget, a
/// coarser summary level standing in where the window's steps are not read yet.
fn fill<P: PieceSources>(
    chain: &ChainReader<P>,
    index: &Arc<GridIndex>,
    (input, place, shown): (&HeatmapLaneInput<'_>, &Place<'_>, Shown),
    lane: &mut HeatmapLane,
) -> Result<(), HeatmapError> {
    let shape = index.shape();
    let extent = axis_of(index)?.0.extent.0;
    let period = shape.period.num as f64 / shape.period.den as f64;
    let raster = Columns {
        count: lane.columns,
        start_px: lane.start_px,
        column_px: lane.column_px,
    };
    // ticks a column spans, and the time steps in it
    let column_ticks = raster.column_px * input.axis.s_per_px() / shown.per_tick.max(f64::MIN_POSITIVE);
    let steps_per_column = column_ticks / period.max(f64::MIN_POSITIVE);
    #[expect(clippy::cast_possible_truncation, reason = "ticks of half a step")]
    let half = (period / 2.0).ceil() as i64;
    // a period past each end, and the columns that overhang the window whole: each holds the same steps as it did inside
    #[expect(clippy::cast_possible_truncation, reason = "ticks of a window")]
    let past = (period + 2.0 * column_ticks).ceil() as i64;
    let time = shown.lo.0.saturating_sub(past)..shown.hi.0.saturating_add(past).saturating_add(1);
    let columns = lane.columns;
    let along = |t: i64| place.along(input.axis, Tick(t));
    let key_of = |blocks, shift| StripKey { blocks, shift, rows: lane.rows, scale: lane.range.scale };
    let node = index
        .summary_levels()
        .filter(|(_, shift)| f64::from(1u32 << (*shift).min(31)) <= steps_per_column * (1.0 + NODE_SLACK))
        .last();
    let cells = {
        let wanted = (f64::from(extent) / (lane.rows as f64).max(1.0)).max(1.0).log2().floor();
        index.levels().filter(|l| f64::from(*l) <= wanted).last().unwrap_or(0)
    };
    let key = if let Some((level, shift)) = node {
        lane.source = Source::Nodes { level };
        key_of(GridBlocks::Nodes(level), shift)
    } else {
        lane.source = Source::Cells { level: cells };
        key_of(GridBlocks::Cells(cells), 0)
    };
    // the coarsest summary level whose nodes span a few points at most, else the finest
    let short = |shift: u8| f64::from(1u32 << shift.min(31)) * raster.column_px / steps_per_column <= PREVIEW_NODE_PX_MAX;
    let preview = (index.summary_levels().filter(|(_, s)| short(*s)).last())
        .or_else(|| index.summary_levels().next())
        .map(|(level, shift)| key_of(GridBlocks::Nodes(level), shift))
        .filter(|p| *p != key);
    let items = window_items(index, &time);
    let reading = Reading { index, extent, value_scale: shape.scale.to_f64(), half };
    let mut budget = input.budget.blocks;
    let wanted = key.columns(&items);
    // the steps past the nodes every tile holds, read from the chunks: a grid's last summary block is placed once full,
    // or at the project file's close, and its nodes alone left the top right corner empty. Drawn over the window: a
    // summary block placed since ends the tail later, and its columns stand in until the nodes are read
    let tail = matches!(key.blocks, GridBlocks::Nodes(_)).then(|| {
        let from = (index.whole_end(key.blocks) >> key.shift) << key.shift;
        let tail = key_of(GridBlocks::Cells(cells), 0);
        (tail, tail.columns(&(items.start.max(from)..items.end.max(from))), tail.columns(&items))
    });
    let tail = tail.filter(|(_, columns, _)| !columns.is_empty());
    let strips = &mut lane.strips;
    let whole = |s: &Strips| s.whole(&key, &wanted) && tail.as_ref().is_none_or(|(t, columns, _)| s.whole(t, columns));
    // the preview first while the window's blocks left are past the budget: a coarse picture of it in whole columns
    // within a few layouts, the window's own columns read on with what the budget has left
    let left = strips.left(&reading, &key, &wanted) + tail.as_ref().map_or(0, |(t, columns, _)| strips.left(&reading, t, columns));
    if let Some(p) = preview.as_ref().filter(|_| left > budget) {
        lane.blocks += strips.read(chain, &reading, *p, &p.columns(&items), &mut budget)?;
    }
    lane.blocks += strips.read(chain, &reading, key, &wanted, &mut budget)?;
    if let Some((t, columns, _)) = &tail {
        lane.blocks += strips.read(chain, &reading, *t, columns, &mut budget)?;
    }
    lane.pending = !whole(strips);
    let mut covered = vec![0; columns];
    // drawn a column after another, each column's rows side by side, then turned into the raster's rows
    let mut by_column = vec![f32::NAN; lane.levels.len()];
    let mut canvas = Canvas {
        levels: &mut by_column,
        span: |lo: i64, hi: i64| raster.meeting(along(lo), along(hi)),
        covered: &mut covered,
    };
    lane.unread = strips.draw((&key, &wanted), &mut canvas, false);
    if let Some((t, _, shown)) = &tail {
        lane.unread += strips.draw((t, shown), &mut canvas, false);
    }
    if let Some(p) = preview.filter(|_| lane.pending) {
        strips.draw((&p, &p.columns(&items)), &mut canvas, true);
    }
    let rows = lane.rows;
    for (r, line) in lane.levels.chunks_mut(columns.max(1)).enumerate() {
        for (x, at) in line.iter_mut().enumerate() {
            *at = by_column.get(x * rows + r).copied().unwrap_or(f32::NAN);
        }
    }
    strips.trim();

    Ok(())
}

/// The time steps of grid `index` whose ticks lie in `time`.
fn window_items(index: &GridIndex, time: &Range<i64>) -> Range<u64> {
    let held = index.items();
    let start = index
        .item_at(time.start.saturating_sub(1))
        .map_or(held.start, |i| i.saturating_add(1))
        .max(held.start);
    let end = index.item_at(time.end.saturating_sub(1)).map_or(held.start, |i| i.saturating_add(1)).min(held.end);
    start..end.max(start)
}

/// The level of value `v` as `scale` draws it, as a raster holds it.
#[expect(clippy::cast_possible_truncation, reason = "a level drawn, not stored")]
fn lane_level(scale: LevelScale, v: f64) -> f32 {
    scale.level(v) as f32
}

/// The tick of a grid's time step nearest `t` (TL-156), the earlier of two as near; None for a grid without one.
pub fn grid_nearest(index: &GridIndex, t: i64) -> Option<Tick> {
    let at = index.item_at(t);
    let before = at.and_then(|i| index.tick_of(i));
    let next = at.map_or(Some(index.items().start), |i| i.checked_add(1));
    let after = next.and_then(|i| index.tick_of(i));
    match (before, after) {
        (Some(b), Some(a)) => Some(Tick(if a.abs_diff(t) < b.abs_diff(t) { a } else { b })),
        (b, a) => b.or(a).map(Tick),
    }
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn a_percentile_is_a_value_by_nearest_rank() {
        let mut v: Vec<f64> = (1..=20).rev().map(f64::from).chain([f64::NAN]).collect();
        assert_eq!(percentile(&mut v, 5.0), 1.0, "the 1st of 20");
        assert_eq!(percentile(&mut v, 6.0), 2.0, "the 2nd: 1.2 rounds up");
        assert_eq!(percentile(&mut v, 50.0), 10.0);
        assert_eq!((percentile(&mut v, 0.0), percentile(&mut v, 100.0), percentile(&mut v, 250.0)), (1.0, 20.0, 20.0));
        assert!(percentile(&mut vec![f64::NAN], 5.0).is_nan(), "none");
    }
}
