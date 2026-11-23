//! The series lane's layout (E4, frame 4).
//!
//! A series track's samples along the axis as a min-max envelope with a mean line where samples share a point, or a
//! line through each sample, with a dot once samples are [DOTS_FROM_PX] apart.
//!
//! A track is opened once ([SeriesTrack::open]): its stretches between restarts and rescales, its summary levels,
//! and its value axes, linear and log, around the data of every scale from its top summaries. Each frame, the window
//! becomes a range of samples per stretch, each stretch on its own grid and period. Zoomed out, the lane reads the
//! summary level whose nodes hold at most a point's samples (`series_summaries`) and folds the nodes into columns a
//! point wide; parts no node covers are read raw. Zoomed in, it reads the samples. A gap never draws as data: a
//! restart cuts every line and band and is marked as a [Cut]. Every stretch is drawn on the lane's one axis, linear or
//! log ([ValueScale]): a change of the track's scale (an autoranging meter switching from milliamperes to
//! microamperes) shows as the change it is, and is marked where it happens ([SeriesLane::rescales]).
//!
//! What a frame reads is bounded by the lane's length: at most [NODES_PER_PX_MAX] nodes and [RAW_SAMPLES_PER_PX_MAX]
//! raw samples per point, and [STRETCHES_PER_PX_MAX] stretches; past a bound the lane says where it stopped
//! ([SeriesLane::truncated_at]).
//!
//! Channels share one lane (overlay) or get one lane each (lanes): a setting per lane (S5), lanes from
//! [LANES_FROM_CHANNELS] channels by default. The layout answers along the axis and across the lane, higher values
//! up a horizontal lane and to the right in a vertical one; a painter maps both by [Orientation].

mod cursor;
mod range;
mod read;
mod scale;

use std::num::NonZeroU64;
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{Answered, ChainReader, PieceSources, StoreError};
use eventfull_time::{Clock, Rounding, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{Element, SeriesTimeline, TrackKindOwned};

use crate::axis::{Orientation, TimeAxis};
use crate::dropped::DroppedMark;

pub use cursor::{CursorSample, CursorValue, value_text};
pub use range::{RangeRule, Widening};
pub use scale::{
    Extents, LOG_DECADES_MAX, ROUND_SLACK, ROUND_TENTHS, Round, ValueAxis, ValueMap, ValueRange, ValueScale, decade_text, round_up,
    worth_text,
};

/// More samples than this per point draw as an envelope, fewer as a line through each sample.
pub const ENVELOPE_FROM_SAMPLES_PER_PX: f64 = 1.0;
/// A scale this close under a power of two samples a point counts as that power: the scale's last bits move with
/// where the window starts, and must not move a column's width ([column_width]).
pub const COLUMN_WIDTH_SLACK: f64 = 1e-9;
/// Samples this many points apart or more get a dot each.
pub const DOTS_FROM_PX: f64 = 6.0;
/// The most summary nodes a lane reads per point of its length.
pub const NODES_PER_PX_MAX: f64 = 16.0;
/// The most raw samples a lane reads per point of its length: where no summary level is fine enough, or none covers.
pub const RAW_SAMPLES_PER_PX_MAX: f64 = 64.0;
/// The most stretches a lane draws per point of its length.
pub const STRETCHES_PER_PX_MAX: f64 = 1.0;
/// Channels from which a lane draws one lane per channel by default (S5, OQ5).
pub const LANES_FROM_CHANNELS: usize = 3;
/// Between two lanes, in points.
pub const LANE_GAP_PX: f64 = 4.0;
/// Values keep this clear of a lane's edges, in points.
pub const VALUE_PAD_PX: f64 = 3.0;
/// A lane this thick or more carries its value ticks, in points.
pub const LANE_TICKS_MIN_PX: f64 = 36.0;
/// ... in a vertical lane, where the ticks' texts lie side by side across the lane.
pub const LANE_TICKS_MIN_V_PX: f64 = 120.0;

/// How a lane draws its channels (S5), saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum Channels {
    /// Lanes from [LANES_FROM_CHANNELS] channels, overlaid below (the design's pick); I and Q of a complex
    /// element in lanes of their own.
    #[default]
    Auto,
    /// All channels in one lane on one scale.
    Overlay,
    /// One lane per channel, each on the same scale.
    Lanes,
}

impl Channels {
    /// Whether a track of `channels` channels draws one lane each.
    pub fn lanes(self, channels: usize) -> bool {
        match self {
            Self::Auto | Self::Unknown(_) => channels >= LANES_FROM_CHANNELS,
            Self::Overlay => false,
            Self::Lanes => true,
        }
    }
}

/// Why a series lane could not be laid out.
#[derive(Debug)]
pub enum SeriesLaneError {
    /// The store failed a read.
    Store(StoreError),
    /// The track's clock is not the axis' clock.
    OtherClock,
    /// The track is not a series track of the chain.
    NotSeries,
    /// Samples of this element are not drawn as a line: complex and bit samples.
    Element(Element),
}

impl std::fmt::Display for SeriesLaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::OtherClock => write!(f, "the track's clock is not the axis' clock"),
            Self::NotSeries => write!(f, "not a series track of the chain"),
            Self::Element(e) => write!(f, "{e:?} samples are not drawn as a line"),
        }
    }
}

impl std::error::Error for SeriesLaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for SeriesLaneError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// What a series track's lanes need of it beyond a frame: opened once, read by every frame.
#[derive(Debug, Clone)]
pub struct SeriesTrack {
    track: TrackId,
    timeline: SeriesTimeline,
    element: Element,
    /// Values drawn per sample: each channel's parts in turn (I, Q of a complex element).
    channels: usize,
    /// Parts of a value: 2 for a complex element, else 1.
    parts: usize,
    levels: Vec<(u8, u64)>,
    /// The data's extent per scale, of the samples before [Self::seen].
    extents: Extents,
    /// The axes drawn, linear then log.
    axes: [ValueAxis; 2],
    rule: RangeRule,
    /// Samples before this one are in [Self::ranges].
    seen: u64,
    widened: Vec<Widening>,
}

impl SeriesTrack {
    /// Opens series track `track` of `chain`: its stretches, levels, and its axes around the data of every scale from
    /// its top summary level, or the element's whole range where it keeps no summaries; the axes follow new samples by
    /// [RangeRule::default].
    pub fn open<P: PieceSources>(chain: &ChainReader<P>, track: TrackId) -> Result<Self, SeriesLaneError> {
        Self::open_with(chain, track, RangeRule::default())
    }

    /// [Self::open], the range following new samples by `rule`.
    pub fn open_with<P: PieceSources>(chain: &ChainReader<P>, track: TrackId, rule: RangeRule) -> Result<Self, SeriesLaneError> {
        let def = chain.described().track_by_id(track).ok_or(SeriesLaneError::NotSeries)?;
        let TrackKindOwned::Series(s) = &def.kind else {
            return Err(SeriesLaneError::NotSeries);
        };
        let element = s.shape.element;
        if element == Element::Bool {
            return Err(SeriesLaneError::Element(element));
        }
        let parts = parts_of(element);
        let channels = usize::try_from(s.shape.channels.0)
            .ok()
            .and_then(|c| c.checked_mul(parts))
            .ok_or(SeriesLaneError::Element(element))?;
        let (timeline, _) = chain.series_timeline(track)?;
        let mut levels = chain.series_levels(track)?;
        levels.sort_unstable();
        let mut extents = Extents::default();
        for st in timeline.stretches() {
            let (lo, hi) = match levels.len().checked_sub(1) {
                Some(top) => stretch_extent(chain, (track, element), st, st.first_item..st.end_item, (&levels, top))?,
                None => element_extent(element, st.grid.scale.to_f64()),
            };
            extents.add(st.grid.scale, lo, hi);
        }
        let axes = [extents.axis(ValueScale::Linear), extents.axis(ValueScale::Log)];
        let seen = timeline.stretches().last().map_or(0, |s| s.end_item);
        Ok(Self {
            track,
            timeline,
            element,
            channels,
            parts,
            levels,
            extents,
            axes,
            rule,
            seen,
            widened: Vec::new(),
        })
    }

    /// The track.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// Values drawn per sample: each channel's parts in turn, so a complex channel draws its I and Q apart.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Whether its lanes drawn by `channels` give each value a lane: I and Q of a complex element by default.
    fn lane_each(&self, channels: Channels) -> bool {
        match channels {
            Channels::Auto | Channels::Unknown(_) if self.parts > 1 => true,
            c => c.lanes(self.channels),
        }
    }

    /// The stretches between restarts and rescales.
    pub fn timeline(&self) -> &SeriesTimeline {
        &self.timeline
    }

    /// The axis its lanes draw on, spaced by `scale`, around every scale's data.
    pub fn axis(&self, scale: ValueScale) -> ValueAxis {
        *self.axis_ref(scale)
    }

    /// The axis spaced by `scale`, to change.
    fn axis_mut(&mut self, scale: ValueScale) -> &mut ValueAxis {
        let [linear, log] = &mut self.axes;
        match scale {
            ValueScale::Linear | ValueScale::Unknown(_) => linear,
            ValueScale::Log => log,
        }
    }

    fn axis_ref(&self, scale: ValueScale) -> &ValueAxis {
        let [linear, log] = &self.axes;
        match scale {
            ValueScale::Linear | ValueScale::Unknown(_) => linear,
            ValueScale::Log => log,
        }
    }

    /// The data's extent per scale.
    pub fn extents(&self) -> &Extents {
        &self.extents
    }

    /// The samples from the last at or before tick `lo` to the first after tick `hi`, over every stretch between: what
    /// a lane of that window reads, for the store's explain of it ([SeriesReads::explain](eventfull_store::SeriesReads::explain)).
    pub fn samples_in(&self, lo: i64, hi: i64) -> Range<u64> {
        let (v, _) = read::visible(self.timeline.stretches(), self.timeline.period(), lo, hi, usize::MAX);
        match (v.first(), v.last()) {
            (Some(a), Some(b)) => a.range.start..b.range.end,
            _ => 0..0,
        }
    }

    /// The tick of sample `i`, from the stretch holding it; None for a sample no stretch holds or past i64.
    pub fn tick_of(&self, i: u64) -> Option<i64> {
        let ss = self.timeline.stretches();
        let s = ss.get(ss.partition_point(|s| s.end_item <= i))?;
        (s.first_item <= i).then(|| read::tick(s, self.timeline.period(), i)).flatten()
    }

    /// Where in [Self::levels] the highest summary level is whose nodes hold at most `samples` samples.
    fn level_for(&self, samples: f64) -> Option<usize> {
        #[expect(clippy::cast_precision_loss, reason = "node sizes against a drawn scale")]
        self.levels.iter().rposition(|(_, n)| (*n as f64) <= samples)
    }
}

/// The lowest minimum and highest maximum over every channel of samples `part` of stretch `s`, in the unit, finite
/// samples only: from its nodes at summary level `levels[top]`, the level below at its ends, and its samples under
/// level 0.
fn stretch_extent<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, element): (TrackId, Element),
    s: &ww_tape::SeriesStretch,
    part: Range<u64>,
    (levels, top): (&[(u8, u64)], usize),
) -> Result<(f64, f64), StoreError> {
    let parts = parts_of(element);
    let mut pieces = read::Pieces::new(parts);
    read::pieces(chain, track, (levels, top), part, &(s.first_item..s.end_item), &mut pieces)?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut take = |a: f64, b: f64| {
        if a <= b {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    };
    for p in pieces.in_order() {
        match p {
            read::Piece::Column(_, stats) => stats.into_iter().for_each(|(a, b, _)| take(a, b)),
            read::Piece::Node(n) => {
                read::node_values(&n, parts).for_each(|(a, b, _)| take(a, b));
            }
            read::Piece::Raw(r) => {
                let k = s.grid.scale.to_f64();
                for (_, values) in read::samples(chain, track, element, r)? {
                    for v in values {
                        if v.is_finite() {
                            take(v * k, v * k);
                        }
                    }
                }
            }
        }
    }
    Ok((lo, hi))
}

/// The name of value `i` of `channels` values, `parts` per channel: `[i]`, or `I`, `Q` of a complex channel, `[c] I`
/// where there are more.
fn lane_name(i: usize, (channels, parts): (usize, usize)) -> String {
    if parts != 2 {
        return format!("[{i}]");
    }
    let part = if i.is_multiple_of(2) { "I" } else { "Q" };
    if channels > 2 {
        format!("[{}] {part}", i / 2)
    } else {
        part.to_owned()
    }
}

/// Parts of a value of `element`: 2 for a complex element (I, Q), else 1.
fn parts_of(element: Element) -> usize {
    if element.parts() == 2 { 2 } else { 1 }
}

/// The whole range of `element` at `scale`, in the unit; -1 to 1 for floats.
fn element_extent(element: Element, scale: f64) -> (f64, f64) {
    let (lo, hi) = match element.scalar() {
        Element::I8 => (f64::from(i8::MIN), f64::from(i8::MAX)),
        Element::I16 => (f64::from(i16::MIN), f64::from(i16::MAX)),
        Element::I32 => (f64::from(i32::MIN), f64::from(i32::MAX)),
        Element::U8 => (0.0, f64::from(u8::MAX)),
        Element::U16 => (0.0, f64::from(u16::MAX)),
        Element::U32 => (0.0, f64::from(u32::MAX)),
        _ => (-1.0, 1.0),
    };
    (lo * scale, hi * scale)
}

/// What a series lane is laid out from, besides the track.
pub struct SeriesLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// How channels are drawn.
    pub channels: Channels,
    /// The values' unit, for the value ticks and marks: "A", or empty.
    pub unit: &'a str,
    /// The value axis: its scale, and a range fitted to a window ([ValueAxisState]).
    pub value: &'a ValueAxisState,
    /// The cursor, whose value the lane gives when it lies on the axis.
    pub cursor: Option<Tick>,
}

/// A value tick on a lane's axis.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueTick {
    /// Its point across.
    pub across: f64,
    /// Its text, exact: the upper bound carries the unit.
    pub text: String,
}

/// A lane across the lane.
#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    /// Its extent across, from.
    pub across0: f64,
    /// ... to.
    pub across1: f64,
    /// The channels drawn in it.
    pub channels: Range<usize>,
    /// Its name, in lanes: `[0]`.
    pub name: Option<String>,
    /// Its value ticks, for the range at the lane's start; none on a lane under [LANE_TICKS_MIN_PX] ([LANE_TICKS_MIN_V_PX] in a vertical lane).
    pub ticks: Vec<ValueTick>,
}

/// One column a point wide of an envelope, in the unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    /// Its middle along the axis.
    pub along: f64,
    /// The lowest value in it.
    pub min: f64,
    /// The highest.
    pub max: f64,
    /// The mean of its samples.
    pub mean: f64,
    /// Its first sample's index in the track.
    pub first: u64,
    /// Its last sample's.
    pub last: u64,
}

/// A channel's envelope over a run of columns without a gap.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    /// The channel.
    pub channel: usize,
    /// Its lane.
    pub lane: usize,
    /// Where its values fall across.
    pub map: ValueMap,
    /// The columns, in along order.
    pub columns: Vec<Column>,
}

/// A sample on a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TracePoint {
    /// Along the axis.
    pub along: f64,
    /// Its value, in the unit.
    pub value: f64,
    /// Its index in the track.
    pub index: u64,
    /// Its tick.
    pub tick: i64,
}

/// A channel's line through consecutive samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    /// The channel.
    pub channel: usize,
    /// Its lane.
    pub lane: usize,
    /// Where its values fall across.
    pub map: ValueMap,
    /// The samples, from the last at or before the window to the first after it.
    pub points: Vec<TracePoint>,
}

/// What a mark at a lane's edge stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Off {
    /// Samples above the lane's range, positive infinity among them.
    Above,
    /// Samples below it, negative infinity among them.
    Below,
    /// Samples that are not a number.
    NotANumber,
}

impl Off {
    /// Every kind, in index order.
    pub const ALL: [Self; 3] = [Self::Above, Self::Below, Self::NotANumber];
}

/// Samples a lane cannot draw, marked at its edge instead: [Off::Above] at the edge of its highest values, the others
/// at the edge of its lowest.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeMark {
    /// The channel.
    pub channel: usize,
    /// Its lane.
    pub lane: usize,
    /// What the samples are.
    pub off: Off,
    /// Where the first of them lies along the axis: the middle of its column, zoomed out.
    pub along0: f64,
    /// ... the last.
    pub along1: f64,
    /// How many samples; None where they were not read one by one.
    pub count: Option<u64>,
    /// The lane's edge it is drawn at, across; a painter draws it inward from there.
    pub across: f64,
    /// Its texts, longest first, for a painter to draw the longest that fits: "3 NaN", "3"; "NaN" without a count.
    pub texts: Vec<String>,
}

/// An edge mark's texts for `count` samples of kind `off`, longest first.
pub fn edge_texts(off: Off, count: Option<u64>) -> Vec<String> {
    let word = match off {
        Off::Above => "over",
        Off::Below => "under",
        Off::NotANumber => "NaN",
    };
    match count {
        Some(n) => {
            let g = crate::digits::group_digits(n);
            vec![format!("{g} {word}"), g]
        }
        None => vec![word.to_owned()],
    }
}

/// A mark across the lane at one point along it: where a growing track's range widened, at its first sample past the
/// range before, or where the track's scale changes.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeMark {
    /// Along the axis.
    pub along: f64,
    /// Its texts, longest first, for a painter to draw the longest that fits: "range ±1 V → ±3 V", "→ ±3 V".
    pub texts: Vec<String>,
}

/// A restart: no samples between its last sample before and its first after, along the axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    /// The last sample before it.
    pub along0: f64,
    /// The first sample after it.
    pub along1: f64,
}

/// A lane's value axis as a person set it from its head: how values are spaced, and the data its range was fitted to.
///
/// Lanes that share a scale share one state. Fitting keeps the data, not a range, so the toggle between linear and
/// log keeps the fit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueAxisState {
    /// How values are spaced.
    pub scale: ValueScale,
    /// The data in the window the range was last fitted to (autoscale); None follows the whole track.
    pub fitted: Option<Extents>,
}

impl ValueAxisState {
    /// The axis a lane of `track` draws on.
    pub fn axis(&self, track: &SeriesTrack) -> ValueAxis {
        match &self.fitted {
            Some(e) if e.whole().is_some() => e.axis(self.scale),
            _ => track.axis(self.scale),
        }
    }

    /// Switches between linear and log.
    pub fn toggle(&mut self) {
        self.scale = self.scale.toggled();
    }

    /// Fits the range to the data `lane` drew: its window. A window without data follows the whole track again.
    pub fn autoscale(&mut self, lane: &SeriesLane) {
        self.fitted = lane.seen.whole().is_some().then(|| lane.seen.clone());
    }

    /// Follows the whole track's data again.
    pub fn whole_track(&mut self) {
        self.fitted = None;
    }

    /// The state in words: "linear", "log · fitted".
    pub fn text(&self) -> String {
        match self.fitted {
            Some(_) => format!("{} \u{b7} fitted", self.scale.name()),
            None => self.scale.name().to_owned(),
        }
    }
}

/// A series lane laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesLane {
    /// The lanes across the lane.
    pub lanes: Vec<Lane>,
    /// Where a run kept in memory dropped the track's samples, drawn as dropped, never as no data.
    pub dropped: Option<DroppedMark>,
    /// Envelopes, zoomed out.
    pub envelopes: Vec<Envelope>,
    /// Lines through samples, zoomed in.
    pub traces: Vec<Trace>,
    /// Whether each sample of a trace gets a dot.
    pub dots: bool,
    /// Samples drawn as marks at a lane's edge: NaN and infinities, never folded into an envelope or a line, and
    /// values past the lane's range, drawn clipped.
    pub marks: Vec<EdgeMark>,
    /// Where a growing track's range widened ([RangeRule::Widen]), on the axis drawn when it follows the whole track.
    pub widenings: Vec<RangeMark>,
    /// Where the track's scale changes, with or without a restart: what one stored number is worth before and after.
    pub rescales: Vec<RangeMark>,
    /// The axis every lane draws on.
    pub axis: Option<ValueAxis>,
    /// The data drawn, per scale: what autoscale fits to ([ValueAxisState::autoscale]).
    pub seen: Extents,
    /// The value at the cursor, when the cursor lies on the axis.
    pub cursor: Option<CursorValue>,
    /// Restarts in or touching the window.
    pub cuts: Vec<Cut>,
    /// Samples per point of true time.
    pub samples_per_px: f64,
    /// The summary level read; None when samples were read.
    pub level: Option<u8>,
    /// Summary nodes read.
    pub nodes_read: usize,
    /// Raw samples read.
    pub samples_read: usize,
    /// Samples a column of the envelope's grid holds; 0 for lines through samples.
    pub column_samples: u64,
    /// The store level that answered the envelope's columns ([Answered::Nodes]) or the lines ([Answered::Samples]).
    pub answered: Option<Answered>,
    /// Where along the axis the lane stopped at a bound: nothing past it is drawn.
    pub truncated_at: Option<f64>,
}

/// Points along `axis` at `s` seconds, outside the axis on its scale: a sample before or after the window still
/// gets the place a line to it needs.
fn along_ext(axis: &TimeAxis, s: f64) -> f64 {
    if s < axis.start_s() {
        (s - axis.start_s()) / axis.s_per_px()
    } else if s > axis.end_s() {
        axis.len_px() + (s - axis.end_s()) / axis.s_per_px()
    } else {
        axis.along_clamped(s)
    }
}

/// The lanes of a lane `across_px` thick for `channels` values of `parts` parts each channel, one per value or one
/// for all.
fn lanes(across_px: f64, (channels, parts): (usize, usize), each: bool) -> Vec<Lane> {
    let n = if each { channels.max(1) } else { 1 };
    #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
    let nf = n as f64;
    let h = ((across_px - LANE_GAP_PX * (nf - 1.0)) / nf).max(1.0);
    (0..n)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
            let a = i as f64 * (h + LANE_GAP_PX);
            Lane {
                across0: a,
                across1: a + h,
                channels: if each { i..i + 1 } else { 0..channels },
                name: each.then(|| lane_name(i, (channels, parts))),
                ticks: Vec::new(),
            }
        })
        .collect()
}

/// The value ticks of `map`: on a linear axis its upper bound with `unit`, zero inside it, its lower bound; on a log
/// axis [log_ticks], labels `gap_px` apart at least.
fn ticks(map: &ValueMap, unit: &str, gap_px: f64) -> Vec<ValueTick> {
    if let Some(floor) = map.axis().log_floor {
        return log_ticks(map, (floor, gap_px), unit);
    }
    let r = map.range();
    let mut out = vec![ValueTick {
        across: map.across(r.hi.value()),
        text: scale::with_unit(r.hi.text(), unit),
    }];
    if r.lo.value() < 0.0 && r.hi.value() > 0.0 {
        out.push(ValueTick { across: map.across(0.0), text: "0".into() });
    }
    out.push(ValueTick { across: map.across(r.lo.value()), text: r.lo.text() });
    out
}

/// Room between labelled decades of a log axis, in points: decades closer than this are ticked, every few labelled.
pub const LOG_LABEL_GAP_PX: f64 = 18.0;
/// ... in a vertical lane, where the labels lie side by side across the lane.
pub const LOG_LABEL_GAP_V_PX: f64 = 48.0;

/// The ticks of a log axis with its floor at `10^floor`: zero where the range holds it, and each decade of either sign
/// from the floor out to the bounds, its text with a prefixed `unit` ("10 mA"). Where decades lie closer than
/// `gap_px` ([LOG_LABEL_GAP_PX]), every second, fifth or tenth is labelled, counted from the floor; the others are ticks
/// without text.
fn log_ticks(map: &ValueMap, (floor, gap_px): (i32, f64), unit: &str) -> Vec<ValueTick> {
    let (lo, hi) = map.bounds();
    let decade =
        (map.across(Round { mantissa: 1, exp10: floor + 1 }.value()) - map.across(Round { mantissa: 1, exp10: floor }.value())).abs();
    let every = [1, 2, 5, 10].into_iter().find(|k| f64::from(*k) * decade >= gap_px).unwrap_or(10);
    let inside = |v: f64| v >= lo - lo.abs() * ROUND_SLACK && v <= hi + hi.abs() * ROUND_SLACK;
    let top = map.range().lo.exp10.max(map.range().hi.exp10);
    let mut out = Vec::new();
    if inside(0.0) {
        out.push(ValueTick { across: map.across(0.0), text: "0".into() });
    }
    for e in floor..=top {
        let labelled = (e - floor) % every == 0;
        for sign in [1, -1] {
            let r = Round { mantissa: sign, exp10: e };
            let v = r.value();
            if inside(v) {
                let t = decade_text(e, unit);
                let text = match (labelled, sign) {
                    (false, _) => String::new(),
                    (true, 1) => t,
                    (true, _) => format!("{}{t}", crate::ruler::MINUS),
                };
                out.push(ValueTick { across: map.across(v), text });
            }
        }
    }
    out
}

/// A bound from the lane's length: `per_px` of a thing per point.
fn budget(len_px: f64, per_px: f64) -> usize {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bound from a drawn length")]
    let n = (len_px.max(1.0) * per_px).ceil() as usize;
    n
}

/// A mark where `track`'s axis spaced by `scale` widened, at each widening inside the lane's length `len`.
fn widenings(track: &SeriesTrack, scale: ValueScale, along: &impl Fn(i64) -> f64, len: f64, unit: &str) -> Vec<RangeMark> {
    let stretches = track.timeline.stretches();
    let period = track.timeline.period();
    let mut out = Vec::new();
    for w in track.widened.iter().filter(|w| w.to.scale() == scale) {
        let Some(s) = stretches.iter().find(|s| (s.first_item..s.end_item).contains(&w.index)) else {
            continue;
        };
        let Some(a) = read::tick(s, period, w.index).map(along) else {
            continue;
        };
        if (0.0..=len).contains(&a) {
            let to = w.to.text(unit);
            out.push(RangeMark {
                along: a,
                texts: vec![format!("range {} \u{2192} {to}", w.from.text(unit)), format!("\u{2192} {to}")],
            });
        }
    }
    out
}

/// Lays out the lane of `track` from `chain` over `input.axis`.
pub fn layout<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    input: &SeriesLaneInput<'_>,
) -> Result<SeriesLane, SeriesLaneError> {
    let axis = input.axis;
    let aff = axis.anchor().same_clock(input.clock).ok_or(SeriesLaneError::OtherClock)?;
    let anchor = axis.anchor();
    let each = track.lane_each(input.channels);
    let mut out = SeriesLane {
        lanes: lanes(input.across_px, (track.channels, track.parts), each),
        dropped: crate::dropped::mark(chain.dropped(track.track), axis, &aff),
        ..SeriesLane::default()
    };
    let (Some(lo), Some(hi)) = (
        anchor.tick_at(input.clock, axis.start_s(), Rounding::Floor),
        anchor.tick_at(input.clock, axis.end_s(), Rounding::Ceil),
    ) else {
        return Ok(out);
    };
    let period = track.timeline.period();
    let (p_num, p_den) = period.parts();
    #[expect(clippy::cast_precision_loss, reason = "a drawn scale")]
    let sample_s = p_num as f64 / p_den as f64 * aff.per_tick;
    out.samples_per_px = axis.s_per_px() / sample_s;
    let along = |t: i64| along_ext(axis, aff.x(Tick(t)));
    let stretches = track.timeline.stretches();
    let (visible, cut_at) = read::visible(stretches, period, lo.0, hi.0, budget(axis.len_px(), STRETCHES_PER_PX_MAX));
    let value_axis = input.value.axis(track);
    out.axis = Some(value_axis);
    let maps: Vec<ValueMap> = out
        .lanes
        .iter()
        .map(|l| ValueMap::new(value_axis, (l.across0, l.across1), VALUE_PAD_PX, input.orientation))
        .collect();
    let (ticks_min, log_gap) = match input.orientation {
        Orientation::Horizontal => (LANE_TICKS_MIN_PX, LOG_LABEL_GAP_PX),
        Orientation::Vertical => (LANE_TICKS_MIN_V_PX, LOG_LABEL_GAP_V_PX),
    };
    for (l, map) in out.lanes.iter_mut().zip(&maps) {
        if l.across1 - l.across0 >= ticks_min {
            l.ticks = ticks(map, input.unit, log_gap);
        }
    }
    let edges = lane_edges(&out.lanes, &maps);
    let envelope = out.samples_per_px > ENVELOPE_FROM_SAMPLES_PER_PX;
    out.dots = !envelope && 1.0 / out.samples_per_px >= DOTS_FROM_PX;
    let width = column_width(out.samples_per_px);
    #[expect(clippy::cast_precision_loss, reason = "a power of two samples, against node sizes")]
    let level = if envelope { track.level_for(width.get() as f64) } else { None };
    out.level = level.and_then(|i| track.levels.get(i)).map(|(l, _)| *l);
    if !envelope {
        out.answered = Some(Answered::Samples);
    }
    let mut reads = Reads {
        nodes_left: budget(axis.len_px(), NODES_PER_PX_MAX),
        raw_left: budget(axis.len_px(), RAW_SAMPLES_PER_PX_MAX),
        stop: cut_at.map(along),
        ..Reads::default()
    };
    let lane_of = |c: usize| if each { c } else { 0 };
    for v in &visible {
        let Some(s) = stretches.get(v.stretch) else { continue };
        let at = |i: u64| read::tick(s, period, i).map(|t| (along(t), t));
        if envelope {
            let Folded { runs, marks, answered, width } = fold_stretch(
                chain,
                track,
                (s, v.range.clone(), width),
                (level, value_axis.fit_bounds()),
                &at,
                axis.len_px(),
                &mut reads,
            )?;
            // the first stretch's: what the store answered and the grid it drew, never a guess from the width asked
            if out.answered.is_none() {
                out.answered = Some(answered);
                out.column_samples = width;
            }
            out.marks.extend(edge_marks(marks, &lane_of, &edges, axis.len_px()));
            for (c, runs) in runs.into_iter().enumerate() {
                let Some(map) = maps.get(lane_of(c)).copied() else { continue };
                let lane = lane_of(c);
                for col in runs.iter().flatten() {
                    out.seen.add(s.grid.scale, col.min, col.max);
                }
                out.envelopes.extend(
                    runs.into_iter()
                        .filter(|r| !r.is_empty())
                        .map(|columns| Envelope { channel: c, lane, map, columns }),
                );
            }
        } else {
            let r = reads.clip_raw(v.range.clone(), &at);
            let runs = read::samples(chain, track.track, track.element, r)?;
            reads.took_raw(runs.iter().map(|(_, v)| v.len() / track.channels.max(1)).sum());
            let (traces, marks) = read::points(&runs, track.channels, (s.grid.scale.to_f64(), value_axis.fit_bounds()), &at, axis.len_px());
            out.marks.extend(edge_marks(marks, &lane_of, &edges, axis.len_px()));
            for (c, traces) in traces.into_iter().enumerate() {
                let Some(map) = maps.get(lane_of(c)).copied() else { continue };
                let lane = lane_of(c);
                for p in traces.iter().flatten().filter(|p| (0.0..=axis.len_px()).contains(&p.along)) {
                    out.seen.add(s.grid.scale, p.value, p.value);
                }
                out.traces.extend(traces.into_iter().map(|points| Trace { channel: c, lane, map, points }));
            }
        }
    }
    out.nodes_read = reads.nodes;
    out.samples_read = reads.samples;
    let stop = reads.stop;
    out.cuts = cuts(&track.timeline, &along, axis.len_px(), visible.first().map(|v| v.stretch));
    if input.value.fitted.is_none() {
        out.widenings = widenings(track, input.value.scale, &along, axis.len_px(), input.unit);
    }
    out.rescales = rescales(&track.timeline, &along, axis.len_px(), input.unit);
    out.truncated_at = stop;
    if let Some(t) = input.cursor {
        let a = along(t.0);
        if (0.0..=axis.len_px()).contains(&a) {
            let at = cursor::locate(track, t.0);
            let texts = cursor::texts(chain, track, at, input.unit)?;
            out.cursor = Some(CursorValue { along: a, at: at.0, texts });
        }
    }
    Ok(out)
}

/// What a frame may still read and what it read.
#[derive(Debug, Default)]
struct Reads {
    nodes_left: usize,
    raw_left: usize,
    nodes: usize,
    samples: usize,
    /// Where along the axis a bound stopped the reads, the first stop.
    stop: Option<f64>,
}

impl Reads {
    /// `r` cut to `most` samples; where it was cut goes to [Self::stop].
    fn clip(&mut self, mut r: Range<u64>, most: u64, at: &dyn Fn(u64) -> Option<(f64, i64)>) -> Range<u64> {
        if r.end - r.start > most {
            r.end = r.start + most;
            self.stop = self.stop.or_else(|| at(r.end).map(|(a, _)| a));
        }
        r
    }

    /// `r` cut to the raw samples left.
    fn clip_raw(&mut self, r: Range<u64>, at: &dyn Fn(u64) -> Option<(f64, i64)>) -> Range<u64> {
        let most = u64::try_from(self.raw_left).unwrap_or(u64::MAX);
        self.clip(r, most, at)
    }

    fn took_raw(&mut self, n: usize) {
        self.raw_left = self.raw_left.saturating_sub(n);
        self.samples += n;
    }

    fn took_nodes(&mut self, n: usize) {
        self.nodes_left = self.nodes_left.saturating_sub(n);
        self.nodes += n;
    }
}

/// A stretch folded into columns.
struct Folded {
    /// Per channel, its runs of columns.
    runs: Vec<Vec<Vec<Column>>>,
    /// Per channel, its samples left out of the columns.
    marks: Vec<Vec<read::OffRun>>,
    /// The level that answered: the store's column read's, nodes one by one (group 0) where it fell back to
    /// summary reads, or samples.
    answered: Answered,
    /// Samples a column of the grid drawn holds.
    width: u64,
}

/// The marks of each channel's samples left out, in its lane, those touching a lane `len_px` long.
/// `edges` gives each lane's edge of its highest values and of its lowest, across.
fn edge_marks<'a>(
    marks: Vec<Vec<read::OffRun>>,
    lane_of: &'a dyn Fn(usize) -> usize,
    edges: &'a [(f64, f64)],
    len_px: f64,
) -> impl Iterator<Item = EdgeMark> + 'a {
    marks.into_iter().enumerate().flat_map(move |(channel, runs)| {
        let lane = lane_of(channel);
        let (hi, lo) = edges.get(lane).copied().unwrap_or_default();
        runs.into_iter().filter(move |r| r.along1 >= 0.0 && r.along0 <= len_px).map(move |r| EdgeMark {
            channel,
            lane,
            off: r.off,
            along0: r.along0,
            along1: r.along1,
            count: r.count,
            across: if r.off == Off::Above { hi } else { lo },
            texts: edge_texts(r.off, r.count),
        })
    })
}

/// Each lane's edge of its highest values and of its lowest, across, as `maps` place values in it.
fn lane_edges(lanes: &[Lane], maps: &[ValueMap]) -> Vec<(f64, f64)> {
    lanes
        .iter()
        .zip(maps)
        .map(|(l, m)| {
            if m.across_hi() < m.across_lo() {
                (l.across0, l.across1)
            } else {
                (l.across1, l.across0)
            }
        })
        .collect()
}

/// The samples of an envelope's column at `samples_per_px`: the largest power of two not above it, within
/// [COLUMN_WIDTH_SLACK], and at least 1. The store's columns take the same, so the two grids are one.
pub fn column_width(samples_per_px: f64) -> NonZeroU64 {
    let x = samples_per_px * (1.0 + COLUMN_WIDTH_SLACK);
    if x.is_nan() || x < 2.0 {
        return NonZeroU64::MIN;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "at least 2, floored, held under 2^62"
    )]
    let n = x.min(4.6e18) as u64;
    let two = NonZeroU64::MIN.saturating_add(1);
    two.saturating_pow(n.ilog2())
}

/// Folds samples `range` of stretch `s` into columns of `width` samples per channel on the track's column grid
/// ([read::Grid]), read whole: from summary level `track.levels[at]` down, or raw where no level is given, within
/// what `reads` has left. A node falls in the column of its middle sample; values outside `fit` are marked.
fn fold_stretch<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (s, range, width): (&ww_tape::SeriesStretch, Range<u64>, NonZeroU64),
    (level, fit): (Option<usize>, (f64, f64)),
    at: &dyn Fn(u64) -> Option<(f64, i64)>,
    len_px: f64,
    reads: &mut Reads,
) -> Result<Folded, StoreError> {
    let channels = track.channels.max(1);
    let mut grid = read::Grid { width };
    let along = |i: u64| at(i).map(|(a, _)| a);
    let whole = grid.whole(range);
    let range = whole.start..whole.end.min(s.end_item);
    let mut pieces = read::Pieces::new(track.parts);
    let mut answered = Answered::Samples;
    match level {
        Some(i) => {
            let size = track.levels.get(i).map_or(1, |(_, n)| *n);
            let most = u64::try_from(reads.nodes_left).unwrap_or(u64::MAX).saturating_mul(size);
            let r = reads.clip(range, most, at);
            // as many columns as make the store's width this one: its samples per column from [width, 2 width)
            let columns = usize::try_from((r.end - r.start) / width).unwrap_or(usize::MAX).max(1);
            let stretch = s.first_item..s.end_item;
            let n = if let Some((n, width, a)) =
                read::column_pieces(chain, track.track, &track.levels, (r.clone(), columns), &stretch, &mut pieces)?
            {
                // the store's grid is drawn as it is: its columns, from sample 0, a power of two wide
                grid = read::Grid { width };
                answered = a;
                n
            } else {
                if let Some(&(level, _)) = track.levels.get(i) {
                    answered = Answered::Nodes { level, group: 0 };
                }
                read::pieces(chain, track.track, (&track.levels, i), r, &stretch, &mut pieces)?
            };
            reads.took_nodes(n);
        }
        None => pieces.raw_range(range),
    }
    let mut cols = read::Columns::new(grid, len_px, track.channels, &along, fit);
    let scale = s.grid.scale.to_f64();
    for p in pieces.in_order() {
        match p {
            read::Piece::Column(r, stats) => {
                #[expect(clippy::cast_precision_loss, reason = "a sample count, for a mean")]
                let items = (r.end - r.start) as f64;
                for (c, (mn, mx, sum)) in stats.into_iter().enumerate() {
                    cols.add((r.start, r.end - 1), c, (mn, mx, sum, items));
                }
            }
            read::Piece::Node(n) => {
                #[expect(clippy::cast_precision_loss, reason = "a sample count, for a mean")]
                let items = n.items as f64;
                for (c, (mn, mx, sum)) in read::node_values(&n, track.parts).enumerate() {
                    if mn <= mx {
                        cols.add((n.first_item, n.first_item + n.items - 1), c, (mn, mx, sum, items));
                    }
                }
            }
            read::Piece::Raw(r) => {
                let r = reads.clip_raw(r, at);
                let runs = read::samples(chain, track.track, track.element, r)?;
                for (first, values) in &runs {
                    reads.took_raw(values.len() / channels);
                    cols.add_samples(*first, values, channels, scale);
                }
            }
        }
    }
    cols.end_runs();
    Ok(Folded {
        runs: cols.runs,
        marks: cols.marks,
        answered,
        width: grid.width.get(),
    })
}

/// A mark where `timeline`'s scale changes inside a lane `len_px` long, at the first sample of the new scale: what one
/// stored number is worth before and after, with `unit`.
fn rescales(timeline: &SeriesTimeline, along: &dyn Fn(i64) -> f64, len_px: f64, unit: &str) -> Vec<RangeMark> {
    let period = timeline.period();
    let mut out = Vec::new();
    for w in timeline.stretches().windows(2) {
        let [b, a] = w else { continue };
        if a.grid.scale == b.grid.scale {
            continue;
        }
        let Some(at) = read::tick(a, period, a.first_item).map(along) else {
            continue;
        };
        if at > len_px {
            break;
        }
        if at >= 0.0 {
            let (from, to) = (worth_text(b.grid.scale, unit), worth_text(a.grid.scale, unit));
            out.push(RangeMark {
                along: at,
                texts: vec![
                    format!("rescaled: {from} \u{2192} {to} a count"),
                    format!("{from} \u{2192} {to}"),
                    format!("\u{2192} {to}"),
                ],
            });
        }
    }
    out
}

/// The restarts of `timeline` that touch a lane `len_px` long, looked for from stretch `from` on, or all.
fn cuts(timeline: &SeriesTimeline, along: &dyn Fn(i64) -> f64, len_px: f64, from: Option<usize>) -> Vec<Cut> {
    let period = timeline.period();
    let s = timeline.stretches();
    let mut out = Vec::new();
    for k in from.unwrap_or(1).max(1)..s.len() {
        let (Some(b), Some(a)) = (s.get(k - 1), s.get(k)) else { continue };
        if !timeline.gap_before(k) {
            continue;
        }
        let (Some(t0), Some(t1)) = (read::tick(b, period, read::last(b)), read::tick(a, period, a.first_item)) else {
            continue;
        };
        let (along0, along1) = (along(t0), along(t1));
        if along0 > len_px {
            break;
        }
        if along1 >= 0.0 {
            out.push(Cut { along0, along1 });
        }
    }
    out
}
