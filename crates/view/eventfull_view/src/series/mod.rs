//! The series lane's layout (E4, frame 4).
//!
//! A series track's samples along the axis as a min-max envelope with a mean line where samples share a point, or a
//! line through each sample, with a dot once samples are [DOTS_FROM_PX] apart.
//!
//! A track is opened once ([SeriesTrack::open], or over its layers by [SeriesTrack::open_merged], each stretch from the
//! layer owning its ticks and read from that layer's chain, a seam marked where layers meet ([SeriesLane::seams])):
//! its stretches between restarts and rescales, its summary levels,
//! and its value axes, linear and log, around the data of every scale from its top summaries. Each frame, the window
//! becomes a range of samples per stretch, each stretch on its own grid and period. Zoomed out, the lane reads the
//! summary level whose nodes hold at most a point's samples (`series_summaries`) and folds the nodes into columns a
//! point wide; parts no node covers are read raw. Where no level is that fine and a point holds more samples than the
//! raw bound, it reads the finest level. Zoomed in, it reads the samples. A gap never draws as data: a
//! restart cuts every line and band and is marked as a [Cut]. Every stretch is drawn on the lane's one axis, linear or
//! log ([ValueScale]): a change of the track's scale (an autoranging meter switching from milliamperes to
//! microamperes) shows as the change it is, and is marked where it happens ([SeriesLane::rescales]).
//!
//! What a frame reads is bounded by the lane's length: the nodes and raw bytes per point its [SeriesBudget] allows,
//! and [STRETCHES_PER_PX_MAX] stretches; past a bound the lane says where it stopped ([SeriesLane::truncated_at]).
//!
//! A series of bits draws as a digital lane: a thin row per channel, filled where a bit is set ([BitRun]). Zoomed out,
//! it folds the track's bit summaries into groups of samples as an envelope folds statistics, the same level picked;
//! samples are read only where no node covers.
//!
//! A series of angles that wraps ([Wrap]) draws on the wrap's range: a line and an envelope that pass one end go on from
//! the other, never across the lane ([Wrap] says how its columns are folded from summaries).
//!
//! Channels share one lane (overlay) or get one lane each (lanes): a setting per lane (S5), lanes from
//! [LANES_FROM_CHANNELS] channels by default. The layout answers along the axis and across the lane, higher values
//! up a horizontal lane and to the right in a vertical one; a painter maps both by [Orientation].

mod axis_state;
mod bits;
mod card;
mod cursor;
mod ease;
mod edges;
mod lane_digits;
mod moved;
mod of_items;
mod range;
pub(crate) mod read;
mod row_ranges;
mod scale;
mod through;
mod units;
mod wrap;
mod zero;

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{
    Answered, ChainReader, GROUP_SHIFT_MAX, Hole, LayerStretch, NumberBufs, PieceSources, SeriesColumns, SeriesMerge, StoreError,
    SummaryRead,
};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};
use exact_units::format::Held;
use shrink_wrap::prelude::*;
use ww_tape::{Element, Magnitude, TrackKindOwned};

use crate::axis::{Orientation, TimeAxis};
use crate::digits::Grouped;
use crate::dropped::DroppedMark;
use crate::gone::{GoneOverview, GoneReads, hull, says_dropped};
use crate::holes::HoleMark;
use crate::lane_map::Unplaced;
use crate::{LaneMap, Text, TextList, Texts};
use lane_digits::{Steady, decade_shown, worth_shown};

pub use axis_state::ValueAxisState;
pub use bits::{BIT_ROW_GAP_PX, BIT_ROW_MAX_PX, BitRun};
pub use cursor::{CursorReadout, CursorSample, CursorValue, HeldSample, covered_to};
pub(crate) use cursor::{held_values, next_values};
pub use lane_digits::{LaneDigits, decade_text, worth_text};
pub use of_items::{Between, ItemNumbers, NumberBlocks, layout_items_into};
pub use range::{AutoRange, RANGE_RAW_BYTES_MAX, RangeRule, ValueBounds, Widening};
pub use scale::{
    Digits, DigitsFrom, Extents, FIGURE_SPACE, LOG_DECADES_MAX, NumberWidth, Padding, ROUND_SLACK, ROUND_TENTHS, Round, ValueAxis,
    ValueMap, ValueRange, ValueScale, round_up,
};
pub(crate) use units::UnitTree;
pub use units::{DisplayUnit, LaneUnit, UNPREFIXED, radians_per, takes_prefix};
pub use wrap::Wrap;
pub use zero::Zero;

/// More samples than this per point draw as an envelope, fewer as a line through each sample.
pub const ENVELOPE_FROM_SAMPLES_PER_PX: f64 = 1.0;
/// A scale this close under a power of two samples a point counts as that power: the scale's last bits move with
/// where the window starts, and must not move a column's width ([column_width]).
pub const COLUMN_WIDTH_SLACK: f64 = 1e-9;
/// Samples this many points apart or more get a dot each.
pub const DOTS_FROM_PX: f64 = 6.0;
/// A followed pan of more than this part of the samples' spacing in a frame leaves the dots out.
///
/// The eye matches each dot with the nearest one of the frame before, behind it ([SeriesLane::hide_moving_dots]).
pub const DOTS_MOVE_SPACING_MAX: f64 = 0.5;
/// The most summary nodes a lane reads per point of its length, by default ([SeriesBudget::nodes_per_px]).
pub const NODES_PER_PX_DEFAULT: f64 = 16.0;
/// The most bytes of raw samples a lane reads per point of its length, by default ([SeriesBudget::raw_bytes_per_px]):
/// 64 samples of one `f64`.
pub const RAW_BYTES_PER_PX_DEFAULT: f64 = 512.0;
/// A lane shorter than this folds the newest samples of its track as one of this length does, in points.
///
/// The samples no stored summary block holds yet are folded into nodes once and kept ([ChainReader::fold_series_tail]).
/// They are a block's of level 0 at most, whatever the lane's length, so a short lane's own bound would stop it before the
/// newest. At this length the default bound is 512 KiB of samples, as many as a block of 64 KiB with every statistic covers: the
/// largest block by default, a stream file's (`eventfull_store::write::SUMMARY_BLOCK_BYTES_DEFAULT`).
pub const FOLD_LEN_MIN_PX: f64 = 1024.0;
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

/// What a series lane may read per point of its length in one frame (TL-172): past a bound it reads coarser summaries
/// or stops ([SeriesLane::truncated_at]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeriesBudget {
    /// The most summary nodes read per point.
    pub nodes_per_px: f64,
    /// The most bytes of raw samples read per point, as the track stores them: where no summary level is fine enough
    /// or none covers. A sample of wide values or many channels counts more bytes, so fewer samples are read.
    pub raw_bytes_per_px: f64,
}

impl Default for SeriesBudget {
    fn default() -> Self {
        Self {
            nodes_per_px: NODES_PER_PX_DEFAULT,
            raw_bytes_per_px: RAW_BYTES_PER_PX_DEFAULT,
        }
    }
}

impl SeriesBudget {
    /// The most raw samples of `track` read per point.
    pub fn raw_samples_per_px(&self, track: &SeriesTrack) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a sample's size in bytes")]
        let bytes = track.sample_bytes() as f64;
        self.raw_bytes_per_px / bytes
    }
}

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

    /// Its name in a menu: "auto", "overlaid", "a lane each".
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto | Self::Unknown(_) => "auto",
            Self::Overlay => "overlaid",
            Self::Lanes => "a lane each",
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
    /// The map from the track's clock to the axis' is one-way, which an icon lane cannot draw through (TL-391).
    OneWay,
    /// The track is not a series track of the chain.
    NotSeries,
    /// Samples of this element are not drawn: past the channels a lane can hold.
    Element(Element),
    /// No chain was given for this source of the track's layers.
    NoSource(usize),
}

impl std::fmt::Display for SeriesLaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::OtherClock => write!(f, "the track's clock is not the axis' clock"),
            Self::OneWay => write!(f, "the map to the axis' clock is one-way"),
            Self::NotSeries => write!(f, "not a series track of the chain"),
            Self::Element(e) => write!(f, "{e:?} samples are not drawn"),
            Self::NoSource(i) => write!(f, "no chain for source {i} of the track's layers"),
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

impl From<Unplaced> for SeriesLaneError {
    fn from(e: Unplaced) -> Self {
        match e {
            Unplaced::OtherClock => Self::OtherClock,
            Unplaced::OneWay => Self::OneWay,
        }
    }
}

impl From<StoreError> for SeriesLaneError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// The chains a series track's layers are read from, by source ([SeriesMerge::sources]): one chain is the one
/// source of a track read from a single run.
pub trait SeriesChains<P: PieceSources> {
    /// The chain of source `source`.
    fn chain(&self, source: usize) -> Option<&ChainReader<P>>;
}

impl<P: PieceSources> SeriesChains<P> for ChainReader<P> {
    fn chain(&self, source: usize) -> Option<&Self> {
        (source == 0).then_some(self)
    }
}

impl<P: PieceSources> SeriesChains<P> for [&ChainReader<P>] {
    fn chain(&self, source: usize) -> Option<&ChainReader<P>> {
        self.get(source).copied()
    }
}

/// The chain of `source` in `chains`, or why there is none.
fn chain_of<P: PieceSources, C: SeriesChains<P> + ?Sized>(chains: &C, source: usize) -> Result<&ChainReader<P>, SeriesLaneError> {
    chains.chain(source).ok_or(SeriesLaneError::NoSource(source))
}

/// What a series track's lanes need of it beyond a frame: opened once, read by every frame.
///
/// Its stretches come from one chain ([Self::open]) or from the layers of a timeline track, each stretch from the
/// layer owning its ticks ([Self::open_merged]); every list below that is per source is indexed by
/// [LayerStretch::source].
///
/// A track being written may hold samples past the edge a frame shows: [Self::hold_to] keeps its lanes, cursor and
/// axes to the samples up to that edge, whatever the chains have gained since (TRK-2).
#[derive(Debug, Clone)]
pub struct SeriesTrack {
    track: TrackId,
    /// The stretches shown: [Self::taken] up to [Self::edge].
    stretches: Vec<LayerStretch>,
    /// Every stretch the chains hold, as last taken.
    taken: Vec<LayerStretch>,
    /// The tick its samples are held to, inclusive; None holds every sample taken.
    edge: Option<i64>,
    element: Element,
    /// Values drawn per sample: each channel's parts in turn (I, Q of a complex element).
    channels: usize,
    /// Parts of a value: 2 for a complex element, else 1.
    parts: usize,
    /// Each source's summary levels, ascending.
    levels: Vec<Vec<(u8, u64)>>,
    /// The data's extent per scale, of the samples before [Self::seen].
    extents: Extents,
    /// The extent of each value of a sample, low and high in the unit, of the samples before [Self::seen]; empty
    /// before any (TL-162).
    value_extents: Vec<(f64, f64)>,
    /// The axes drawn, linear then log.
    axes: [ValueAxis; 2],
    rule: RangeRule,
    /// Per source, samples before this one are in [Self::extents].
    seen: Vec<u64>,
    /// Samples before [Self::seen] that are not in [Self::extents] yet.
    unread: VecDeque<range::Unread>,
    widened: Vec<Widening>,
    /// What the samples that went lay between, over all that went ([Self::show_gone]).
    gone: Option<(f64, f64)>,
    /// ... each value of a sample over those a lane shows.
    gone_shown: Vec<Option<(f64, f64)>>,
}

/// The stretches of series track `track` of `chain` as the one source of a track.
fn single_stretches<P: PieceSources>(chain: &ChainReader<P>, track: TrackId) -> Result<Vec<LayerStretch>, StoreError> {
    let (timeline, _) = chain.series_timeline(track)?;
    let owned = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered");
    let period = timeline.period();
    Ok(timeline
        .stretches()
        .iter()
        .map(|s| LayerStretch { source: 0, stretch: *s, period, owned, seam: false, joins: false })
        .collect())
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
        let mut t = Self::empty(chain, track, rule, 1)?;
        t.take(chain, single_stretches(chain, track)?, true)?;
        Ok(t)
    }

    /// Opens series track `track` over its layers as `merge` gives them, each source read from its chain in
    /// `chains`, as [Self::open] does one chain.
    pub fn open_merged<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        chains: &C,
        track: TrackId,
        merge: &SeriesMerge,
        rule: RangeRule,
    ) -> Result<Self, SeriesLaneError> {
        let newest = merge.sources.len().checked_sub(1).ok_or(SeriesLaneError::NotSeries)?;
        let mut t = Self::empty(chain_of(chains, newest)?, track, rule, merge.sources.len())?;
        t.take(chains, merge.stretches.clone(), true)?;
        Ok(t)
    }

    /// A track of `sources` sources with no stretches yet, its element and channels from `chain`'s definition.
    fn empty<P: PieceSources>(chain: &ChainReader<P>, track: TrackId, rule: RangeRule, sources: usize) -> Result<Self, SeriesLaneError> {
        let def = chain.described().track_by_id(track).ok_or(SeriesLaneError::NotSeries)?;
        let (TrackKindOwned::Series(s), ww_tape::ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
            return Err(SeriesLaneError::NotSeries);
        };
        let element = element.element().ok_or(SeriesLaneError::NotSeries)?;
        let parts = parts_of(element);
        let channels = usize::try_from(s.channels.0)
            .ok()
            .and_then(|c| c.checked_mul(parts))
            .ok_or(SeriesLaneError::Element(element))?;
        let extents = Extents::default();
        let axes = [ValueScale::Linear, ValueScale::Log].map(|scale| match rule {
            RangeRule::Bounds(b) => b.axis(scale),
            _ => extents.axis(scale),
        });
        Ok(Self {
            track,
            stretches: Vec::new(),
            taken: Vec::new(),
            edge: None,
            element,
            channels,
            parts,
            levels: vec![Vec::new(); sources],
            extents,
            value_extents: Vec::new(),
            axes,
            rule,
            seen: vec![0; sources],
            unread: VecDeque::new(),
            widened: Vec::new(),
            gone: None,
            gone_shown: Vec::new(),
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

    /// The element one value is stored as.
    pub fn element(&self) -> Element {
        self.element
    }

    /// The bytes one sample takes as the track stores it, its channels' values together: at least 1.
    pub fn sample_bytes(&self) -> u64 {
        let bits = u64::from(ww_tape::ElementDesc::of(self.element).bits);
        (u64::try_from(self.channels).unwrap_or(u64::MAX).saturating_mul(bits)).div_ceil(8).max(1)
    }

    /// Whether its lanes drawn by `channels` give each value a lane: I and Q of a complex element by default.
    fn lane_each(&self, channels: Channels) -> bool {
        match channels {
            Channels::Auto | Channels::Unknown(_) if self.parts > 1 => true,
            c => c.lanes(self.channels),
        }
    }

    /// The stretches between restarts, rescales and seams, in tick order.
    pub fn stretches(&self) -> &[LayerStretch] {
        &self.stretches
    }

    /// The axis its lanes draw on, spaced by `scale`, around every scale's data up to its edge: the axis before the
    /// first sample past the edge that widened it.
    pub fn axis(&self, scale: ValueScale) -> ValueAxis {
        let past = |w: &&Widening| {
            let tick = self
                .taken
                .iter()
                .find(|s| s.source == w.source && s.samples().contains(&w.index))
                .and_then(|s| s.tick(w.index));
            self.edge.zip(tick).is_some_and(|(edge, t)| t > edge)
        };
        let of_samples = self
            .widened
            .iter()
            .filter(|w| w.from.scale() == scale)
            .find(past)
            .map_or(*self.axis_ref(scale), |w| w.from);
        let (Some((lo, hi)), false) = (self.gone, matches!(self.rule, RangeRule::Bounds(_))) else {
            return of_samples;
        };
        let (from, to) = (of_samples.range.lo.value(), of_samples.range.hi.value());
        if from <= lo && hi <= to {
            return of_samples;
        }
        let mut all = self.extents.clone();
        all.add(self.scale_shown(), lo, hi);
        all.axis(scale)
    }

    /// The scale of its newest samples.
    fn scale_shown(&self) -> Magnitude {
        self.stretches.last().map_or(Magnitude::ONE, |s| s.stretch.grid.scale)
    }

    /// Has its lanes leave room for what is left of samples that went: `reads` those of a lane, `shown` as it lays them out.
    ///
    /// The range that follows the whole track holds what all of them lay between, one that follows the window what is shown. A range
    /// set by hand stays.
    pub fn show_gone(&mut self, reads: &GoneReads, shown: &GoneOverview) {
        self.gone = (0..reads.numbers()).filter_map(|n| reads.bounds(n)).reduce(hull);
        self.gone_shown.clear();
        self.gone_shown.extend((0..shown.numbers()).map(|n| shown.bounds(n)));
    }

    /// What the samples that went lay between, for a range that lanes share: as an extent beside [Self::extents], which holds
    /// samples alone.
    pub fn gone_extents(&self) -> Extents {
        let mut of = Extents::default();
        if let Some((lo, hi)) = self.gone {
            of.add(self.scale_shown(), lo, hi);
        }
        of
    }

    /// Holds its samples to tick `edge`, inclusive: those past it are not shown, as if not yet written. None shows
    /// every sample taken. Answers whether the samples shown changed.
    pub fn hold_to(&mut self, edge: Option<i64>) -> bool {
        if self.edge == edge {
            return false;
        }
        self.edge = edge;
        self.clip()
    }

    /// The tick its samples are held to ([Self::hold_to]).
    pub fn edge(&self) -> Option<i64> {
        self.edge
    }

    /// Sets the stretches shown from those taken, held to the edge; answers whether they changed.
    fn clip(&mut self) -> bool {
        let before = self.stretches.len();
        let last = self.stretches.last().copied();
        self.stretches.clone_from(&self.taken);
        if let Some(edge) = self.edge {
            let keep = self.stretches.partition_point(|s| s.first_tick().is_some_and(|t| t <= edge));
            self.stretches.truncate(keep);
            if let Some(ls) = self.stretches.last_mut() {
                let to = TickSpan::new(Tick(i64::MIN), Tick(edge.saturating_add(1))).expect("ordered");
                let end = ls.samples_in(to).end;
                ls.stretch.end_item = ww_tape::ItemNum::new(end);
            }
        }
        self.stretches.len() != before || self.stretches.last().copied() != last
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

    /// The extent of the values `values` of each sample, by their index in a sample ([Self::channels]), low and high
    /// in the unit: a pose's x and y without its heading (TL-162). None where none of them has data yet.
    pub fn value_range(&self, values: &[usize]) -> Option<(f64, f64)> {
        values
            .iter()
            .filter_map(|v| self.value_extents.get(*v).filter(|(lo, hi)| lo <= hi))
            .copied()
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }

    /// The samples from the last at or before tick `lo` to the first after tick `hi`, over the stretches between of
    /// the source of the first, with that source: what a lane of that window reads of it, for the store's explain of it
    /// ([SeriesReads::explain](eventfull_store::SeriesReads::explain)).
    pub fn samples_in(&self, lo: i64, hi: i64) -> Option<(usize, Range<u64>)> {
        let mut v = Vec::new();
        read::visible(&self.stretches, (lo, hi), usize::MAX, &mut v);
        let source = self.stretches.get(v.first()?.stretch)?.source;
        let mut of = v.iter().filter(|x| self.stretches.get(x.stretch).is_some_and(|s| s.source == source));
        let first = of.next()?.range.clone();
        let last = of.next_back().map_or(first.end, |x| x.range.end);
        Some((source, first.start..last))
    }

    /// The tick of sample `i` of source `source`, from the stretch holding it; None for a sample no stretch holds or
    /// past i64.
    pub fn tick_of(&self, source: usize, i: u64) -> Option<i64> {
        let s = self.stretches.iter().find(|s| s.source == source && s.samples().contains(&i))?;
        s.tick(i)
    }

    /// The tick of the first sample shown.
    pub fn first_tick(&self) -> Option<i64> {
        self.stretches.first()?.first_tick()
    }

    /// Where in source `source`'s levels the highest summary level is whose nodes hold at most `samples` samples.
    fn level_for(&self, source: usize, samples: f64) -> Option<usize> {
        #[expect(clippy::cast_precision_loss, reason = "node sizes against a drawn scale")]
        self.levels.get(source)?.iter().rposition(|(_, n)| (*n as f64) <= samples)
    }

    /// The levels of source `source`, ascending.
    fn levels_of(&self, source: usize) -> &[(u8, u64)] {
        self.levels.get(source).map_or(&[], Vec::as_slice)
    }
}

/// Writes the name of value `i` of `channels` values, `parts` per channel, into `texts`: see [value_name].
fn lane_name(texts: &mut Texts, i: usize, values: (usize, usize), names: &[String]) -> Text {
    texts.push_fmt(format_args!("{}", value_name(i, values, names.get(i).map(String::as_str))))
}

/// The name of value `i` of `channels` values, `parts` per channel.
///
/// It is its channel's `name`, else `[i]`; or `I`, `Q` of a complex channel, `[c] I` where there are more.
pub fn value_name(i: usize, (channels, parts): (usize, usize), name: Option<&str>) -> impl std::fmt::Display + '_ {
    std::fmt::from_fn(move |f| {
        if parts != 2 {
            return match name {
                Some(name) => f.write_str(name),
                None => write!(f, "[{i}]"),
            };
        }
        let part = if i.is_multiple_of(2) { "I" } else { "Q" };
        if channels > 2 {
            write!(f, "[{}] {part}", i / 2)
        } else {
            f.write_str(part)
        }
    })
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
        Element::Bool => (0.0, 1.0),
        _ => (-1.0, 1.0),
    };
    (lo * scale, hi * scale)
}

/// What a series lane is laid out from, besides the track.
pub struct SeriesLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock: the axis' clock, or the source of `map`.
    pub clock: &'a Clock,
    /// The map from the track's clock to the axis' clock, when they differ: a route of the store's clock graph. A
    /// one-way map draws each piece the window shows, a replay twice. The cursor and the pointer are ticks of the
    /// axis' clock; the lane gives the value of the earliest track tick there.
    pub map: Option<LaneMap<'a>>,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// How channels are drawn.
    pub channels: Channels,
    /// The values' unit, for the value ticks and marks: "A", or empty; with whether it takes a prefix (TL-160).
    pub unit: DisplayUnit<'a>,
    /// The channels' names, by channel: a lane of its own is named by its channel's, and the value at the cursor
    /// starts with it. A channel past the end is named by its index (`[0]`).
    pub names: &'a [String],
    /// The value axis: its scale, and a range fitted to a window ([ValueAxisState]).
    pub value: &'a ValueAxisState,
    /// The cursor, whose value the lane gives when it lies on the axis.
    pub cursor: Option<Tick>,
    /// The tick under the pointer, whose value the lane gives as the cursor's when it lies on the axis: a host's
    /// tooltip of each channel's value there.
    pub hover: Option<Tick>,
    /// The range the values wrap in, for a series of angles: the lane draws on it, whatever `value` says.
    pub wrap: Option<Wrap>,
    /// The lane's significant digits ([crate::LaneDef::digits]): the value at the cursor and under the pointer takes
    /// one more ([Digits::readout]).
    pub digits: Digits,
    /// Where the lane counts its digits: at its range's larger bound, or over its span ([crate::LaneDef::digits_from]).
    pub digits_from: DigitsFrom,
    /// How wide its numbers are: natural, or fixed by its range's bound ([crate::LaneDef::width]): the value ticks, the
    /// value at the cursor and under the pointer.
    pub width: NumberWidth,
    /// What the value at the cursor and under the pointer writes between two samples ([crate::LaneDef::cursor_readout]).
    pub readout: CursorReadout,
    /// Where the run ends on the track's clock, a live run's newest tick: from the track's last sample up to it, the
    /// value at the cursor and under the pointer holds the last sample ([CursorSample::Past]). None holds none past it.
    pub end: Option<Tick>,
    /// What the lane may read per point ([SeriesBudget::default], or a host's setting).
    pub budget: SeriesBudget,
}

/// A value tick on a lane's axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ValueTick {
    /// Its point across.
    pub across: f64,
    /// Its text, exact: the upper bound carries the unit. In the lane's texts ([SeriesLane::text]).
    pub text: Text,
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
    /// Its name, in lanes: `[0]`. In the lane's texts ([SeriesLane::text]).
    pub name: Option<Text>,
    /// Its value ticks in [SeriesLane::ticks] ([SeriesLane::ticks_of]), for the range at the lane's start; none on a
    /// lane under [LANE_TICKS_MIN_PX] ([LANE_TICKS_MIN_V_PX] in a vertical lane).
    pub ticks: Range<usize>,
    /// Where zero lies against its range, however thick it is; None in a row of bits.
    pub zero: Option<Zero>,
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
    /// Its columns in [SeriesLane::columns] ([SeriesLane::columns_of]), in along order.
    pub columns: Range<usize>,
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
    /// Its samples in [SeriesLane::points] ([SeriesLane::points_of]), from the last at or before the window to the
    /// first after it.
    pub points: Range<usize>,
    /// Where it comes in from the lane's edge before its first sample: a wrapping series' line on from the other end of
    /// its range ([Wrap]).
    pub from_edge: Option<WrapEnd>,
    /// Where it goes out to the lane's edge after its last sample, to go on from the other end.
    pub to_edge: Option<WrapEnd>,
}

/// Where a wrapping series' line meets an end of its range, between two samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WrapEnd {
    /// Along the axis.
    pub along: f64,
    /// The end's value, in the unit.
    pub value: f64,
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

    /// Where the sample `x`, not a finite number, is marked.
    pub(crate) fn of(x: f64) -> Self {
        if x.is_nan() {
            Self::NotANumber
        } else if x > 0.0 {
            Self::Above
        } else {
            Self::Below
        }
    }

    /// The word for it: "over", "under", "NaN".
    pub fn word(self) -> &'static str {
        match self {
            Self::Above => "over",
            Self::Below => "under",
            Self::NotANumber => "NaN",
        }
    }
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
    /// Its texts, longest first, for a painter to draw the longest that fits: "3 NaN", "3"; "NaN" without a count. In
    /// the lane's texts ([SeriesLane::list]).
    pub texts: TextList,
}

/// Writes an edge mark's texts for `count` samples of kind `off` into `texts`, longest first.
fn edge_texts(texts: &mut Texts, off: Off, count: Option<u64>) -> TextList {
    let start = texts.list_start();
    match count {
        Some(n) => {
            texts.list_fmt(format_args!("{} {}", Grouped(n), off.word()));
            texts.list_fmt(format_args!("{}", Grouped(n)));
        }
        None => texts.list_str(off.word()),
    }
    texts.list_since(start)
}

/// A mark across the lane at one point along it: where a growing track's range widened, at its first sample past the
/// range before, or where the track's scale changes.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeMark {
    /// Along the axis.
    pub along: f64,
    /// Its texts, longest first, for a painter to draw the longest that fits: "range ±1 V → ±3 V", "→ ±3 V". In the
    /// lane's texts ([SeriesLane::list]).
    pub texts: TextList,
}

/// A restart: no samples between its last sample before and its first after, along the axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    /// The last sample before it.
    pub along0: f64,
    /// The first sample after it.
    pub along1: f64,
    /// Their ticks on the track's clock.
    pub span: TickSpan,
}

/// How a host draws the lane of a series track whose numbers carry no names or unit of their own (TL-128).
///
/// It says what each channel is, the unit the values are in, how the channels share the lane, and the value axis the
/// lane starts with. A host gives one per track label through
/// [Decoders::set_series_looks](crate::decode::Decoders::set_series_looks).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesLook {
    /// The channels' names, by channel: the fields of the record a sample holds.
    pub names: Vec<String>,
    /// The values' unit, as the ticks and the cursor's value write it: "dB", "LUFS", or empty. Of a symbol that names
    /// several (TL-160) its kind decides: "g" of an acceleration (`units::Acceleration::DIM`) takes no SI prefix, of a mass
    /// (`units::Gram::DIM`) it does.
    pub unit: LaneUnit,
    /// How the channels share the lane.
    pub channels: Channels,
    /// The value axis a lane starts with: its scale.
    pub value: ValueAxisState,
    /// The range the values wrap in, for angles: a heading from −π to π. None for values that do not wrap.
    pub wrap: Option<Wrap>,
    /// Whether an envelope of the track draws the line of its means.
    pub mean: MeanLine,
}

/// Whether an envelope draws the line of its columns' means (TL-221).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MeanLine {
    /// Drawn: the middle of noisy values, such as a current or a temperature.
    #[default]
    Drawn,
    /// Left out, for a wave that swings around zero, such as sound: a column's mean is what is left of the periods it
    /// cuts, so the line wiggles and takes another shape at every zoom.
    Hidden,
}

/// A series lane laid out.
///
/// Laid out again into the same value ([layout_into]), its lists are cleared and refilled: a frame over summary blocks
/// and chunks the store keeps allocates nothing. Envelopes, traces and lanes name their columns, points and ticks by
/// ranges into the lane's own lists, and every text is in [Self::texts].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesLane {
    /// The lanes across the lane.
    pub lanes: Vec<Lane>,
    /// The axis each channel's name names, by channel ([crate::colour::axes_of], TL-161): its colour where the lane
    /// keeps the axis convention.
    pub axes: Vec<Option<crate::colour::Axis>>,
    /// The lanes' value ticks ([Lane::ticks]).
    pub ticks: Vec<ValueTick>,
    /// Where a run kept in memory dropped the track's samples, drawn as dropped, never as no data.
    pub dropped: Option<DroppedMark>,
    /// Where the track has holes, each drawn with its kind's look (TL-230): in order along the axis. A layout leaves it
    /// empty; [Self::mark_holes] fills it.
    pub holes: Vec<HoleMark>,
    /// What is left of the data a keep rule let go of, drawn under its holes ([Self::mark_gone]). A layout leaves it empty.
    pub gone: GoneOverview,
    /// Envelopes, zoomed out.
    pub envelopes: Vec<Envelope>,
    /// The envelopes' columns ([Envelope::columns]).
    pub columns: Vec<Column>,
    /// Whether the envelopes draw their mean line: a host sets it after the layout, from [SeriesLook::mean].
    pub mean: MeanLine,
    /// Lines through samples, zoomed in.
    pub traces: Vec<Trace>,
    /// The traces' samples ([Trace::points]).
    pub points: Vec<TracePoint>,
    /// Whether each sample of a trace gets a dot.
    pub dots: bool,
    /// A series of bits: a row per channel ([Self::lanes]), drawn from [Self::bits], not as envelopes or lines.
    pub digital: bool,
    /// Where a channel of bits is set, zoomed out also where it is set and clear both.
    pub bits: Vec<BitRun>,
    /// Samples drawn as marks at a lane's edge: NaN and infinities, never folded into an envelope or a line, and
    /// values past the lane's range, drawn clipped.
    pub marks: Vec<EdgeMark>,
    /// Where a growing track's range widened ([RangeRule::Widen]), on the axis drawn when it follows the whole track.
    pub widenings: Vec<RangeMark>,
    /// Where the track's scale changes, with or without a restart: what one stored number is worth before and after.
    pub rescales: Vec<RangeMark>,
    /// The axis over every channel: the one each lane draws on, but where the range follows the window and channels at
    /// different levels have rows of their own ([Self::axis_of]).
    pub axis: Option<ValueAxis>,
    /// The data drawn, per scale: what autoscale fits to ([ValueAxisState::autoscale]).
    pub seen: Extents,
    /// The lines' values at the window's ends, between two samples, per scale: with [Self::seen] what a range that follows
    /// the window holds ([AutoRange]).
    at_ends: Extents,
    /// The value at the cursor, when the cursor lies on the axis.
    pub cursor: Option<CursorValue>,
    /// The value at the pointer's tick ([SeriesLaneInput::hover]), when it lies on the axis.
    pub hover: Option<CursorValue>,
    /// What the lane's card says of the pointer's tick ([Self::card]).
    pointed: Option<card::Pointed>,
    /// Restarts in or touching the window.
    pub cuts: Vec<Cut>,
    /// Seams in or touching the window: from the last sample of one layer's stretch to the first of another's.
    pub seams: Vec<Cut>,
    /// Every text of the lane: names, ticks, marks and the cursor's value.
    pub texts: Texts,
    /// Samples per point of true time.
    pub samples_per_px: f64,
    /// [TimeAxis::pan_anchor] of the axis the lane was laid out on: the painter rounds the lane's place relative to
    /// it, so a pan moves the lane's picture by whole pixels and changes none (TL-184).
    pub pan_anchor: f64,
    /// The summary level read; None when samples were read.
    pub level: Option<u8>,
    /// Summary nodes read.
    pub nodes_read: usize,
    /// Raw samples read, within the raw bound ([SeriesBudget]).
    pub samples_read: usize,
    /// Newest samples folded into nodes for this frame and the next ones, beside the raw bound: a lane's of at least
    /// [FOLD_LEN_MIN_PX]. A reader folds each sample once.
    pub samples_folded: usize,
    /// Samples a column of the envelope's grid holds; 0 for lines through samples.
    pub column_samples: u64,
    /// The store level that answered the envelope's columns ([Answered::Nodes]) or the lines ([Answered::Samples]).
    pub answered: Option<Answered>,
    /// Where along the axis the lane stopped at a bound: nothing past it is drawn.
    pub truncated_at: Option<f64>,
    /// The track's value range is the one of the samples read so far, not of all it holds: it may widen with no new
    /// sample ([SeriesTrack::is_range_whole]).
    pub range_unread: bool,
    /// Why no sample of [Self::range_unread] is read before bytes of another PC come. A layout leaves it None; whoever
    /// reads the range on sets it.
    pub range_waits: Option<eventfull_store::Missed>,
    /// The layout's own buffers, kept for the next frame.
    scratch: Scratch,
}

impl SeriesLane {
    /// Marks `holes`, the track's holes in order of start ([SeriesMerge::holes]), on the lane as `input` lays it out
    /// (TL-230).
    pub fn mark_holes(&mut self, holes: &[Hole], input: &SeriesLaneInput<'_>) {
        crate::holes::marks_into(holes, input.axis, through::seconds_of(input), &mut self.holes);
    }

    /// Takes `gone`, what is left of what the track's holes let go of, as it was given to the track before the layout
    /// ([SeriesTrack::show_gone]). After [Self::mark_holes].
    pub fn mark_gone(&mut self, gone: GoneOverview, input: &SeriesLaneInput<'_>) {
        self.gone = gone;
        self.gone.tell(&mut self.holes);
        self.dropped = self.dropped.filter(|d| !says_dropped(&self.holes, *d));
        if let Some(w) = input.wrap {
            self.gone.wrap(w);
        }
        if let Some(axis) = self.axis.filter(|_| !self.gone.is_empty()) {
            let digits = LaneDigits::of_lane(axis.range, (input.digits.readout(), input.digits_from), input.unit);
            self.gone.written = Some((digits, LaneUnit::of(input.unit)));
        }
    }

    /// The map of lane `lane`'s values across, as drawn: what is left of the data that went is drawn by it.
    pub fn value_map(&self, lane: usize) -> Option<&ValueMap> {
        self.scratch.maps.get(lane)
    }

    /// Leaves the dots out while a frame moves the lane's samples by `moved_px` points, by pan or zoom, more than
    /// [DOTS_MOVE_SPACING_MAX] of their spacing (TL-197, while [crate::FollowStyle::Scroll] follows). Dots that move
    /// most of their spacing each frame seem to crawl back, unevenly when the movement varies (the wagon-wheel effect);
    /// the line through the samples stays. 0, a view at rest, keeps them.
    pub fn hide_moving_dots(&mut self, moved_px: f64) {
        if self.dots && moved_px > DOTS_MOVE_SPACING_MAX / self.samples_per_px {
            self.dots = false;
        }
    }

    /// The values the lane shows, per scale: its samples', and its lines' at the window's ends where its range follows the
    /// window ([AutoRange]).
    pub fn shown(&self) -> &Extents {
        if self.at_ends.whole().is_some() {
            &self.at_ends
        } else {
            &self.seen
        }
    }

    /// The columns of envelope `e`.
    pub fn columns_of(&self, e: &Envelope) -> &[Column] {
        self.columns.get(e.columns.clone()).unwrap_or_default()
    }

    /// The samples of trace `t`.
    pub fn points_of(&self, t: &Trace) -> &[TracePoint] {
        self.points.get(t.points.clone()).unwrap_or_default()
    }

    /// The value ticks of lane `l`.
    pub fn ticks_of(&self, l: &Lane) -> &[ValueTick] {
        self.ticks.get(l.ticks.clone()).unwrap_or_default()
    }

    /// Text `t` of the lane.
    pub fn text(&self, t: Text) -> &str {
        self.texts.get(t)
    }

    /// The values at `a` and `b` points across the lane, on the axis of the lane nearest their middle, past its ends
    /// too; none for a lane of bits or without lanes (TL-207).
    pub fn values_at(&self, (a, b): (f64, f64)) -> Option<(f64, f64)> {
        if self.digital {
            return None;
        }
        let mid = f64::midpoint(a, b);
        let gap = |l: &Lane| (l.across0 - mid).max(mid - l.across1).max(0.0);
        let (at, _) = self.lanes.iter().enumerate().min_by(|(_, x), (_, y)| gap(x).total_cmp(&gap(y)))?;
        self.scratch.maps.get(at).map(|m| (m.value(a), m.value(b)))
    }

    /// The points across of values `a` and `b` on the axis of the first lane whose range holds both, else the first
    /// lane's; none for a lane of bits or without lanes (TL-207).
    pub fn across_of(&self, (a, b): (f64, f64)) -> Option<(f64, f64)> {
        if self.digital {
            return None;
        }
        let holds = |m: &&ValueMap| {
            let (lo, hi) = m.bounds();
            (lo..=hi).contains(&a) && (lo..=hi).contains(&b)
        };
        let m = self.scratch.maps.iter().find(holds).or_else(|| self.scratch.maps.first())?;
        Some((m.across(a), m.across(b)))
    }

    /// The axis lane `lane` draws on ([Self::lanes]): [Self::axis], or in a row whose range is its own channel's
    /// ([AutoRange]) one of the same span around it.
    pub fn axis_of(&self, lane: usize) -> Option<ValueAxis> {
        self.scratch.maps.get(lane).map(ValueMap::axis)
    }

    /// The name of lane `l`, in lanes.
    pub fn name(&self, l: &Lane) -> Option<&str> {
        l.name.map(|t| self.texts.get(t))
    }

    /// The texts of list `l` of the lane, longest first.
    pub fn list(&self, l: TextList) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.texts.list(l)
    }

    /// Adds the channels folded for one stretch ([Scratch::chans]) whose values are worth `scale`: their edge marks,
    /// then their columns as envelopes or their points as traces, one per run, in a lane each when the lane has more.
    /// A wrapping series' lines are split where they cross an end of its range.
    fn add_chans(&mut self, scale: Magnitude, (envelope, wrap): (bool, Option<Wrap>), len: f64) {
        let Self {
            lanes,
            marks,
            texts,
            seen,
            at_ends,
            columns,
            envelopes,
            points,
            traces,
            scratch,
            ..
        } = self;
        let each = lanes.len() > 1;
        for (c, chan) in scratch.chans.iter().enumerate() {
            let lane = if each { c } else { 0 };
            let (hi, lo) = scratch.edges.get(lane).copied().unwrap_or_default();
            for r in chan.marks.iter().filter(|r| r.along1 >= 0.0 && r.along0 <= len) {
                marks.push(EdgeMark {
                    channel: c,
                    lane,
                    off: r.off,
                    along0: r.along0,
                    along1: r.along1,
                    count: r.count,
                    across: if r.off == Off::Above { hi } else { lo },
                    texts: edge_texts(texts, r.off, r.count),
                });
            }
            let Some(map) = scratch.maps.get(lane).copied() else { continue };
            let Some(shown) = scratch.shown.get_mut(lane) else { continue };
            if envelope {
                for col in &chan.columns {
                    seen.add(scale, col.min, col.max);
                    widen(shown, col.min, col.max);
                }
                for run in chan.runs(chan.columns.len()) {
                    let from = columns.len();
                    columns.extend_from_slice(chan.columns.get(run).unwrap_or_default());
                    envelopes.push(Envelope { channel: c, lane, map, columns: from..columns.len() });
                }
            } else {
                for p in chan.points.iter().filter(|p| (0.0..=len).contains(&p.along)) {
                    seen.add(scale, p.value, p.value);
                    widen(shown, p.value, p.value);
                }
                // a line between two samples shows its values at the window's ends too
                for (p, q) in chan.points.iter().zip(chan.points.iter().skip(1)) {
                    for end in [0.0, len].into_iter().filter(|e| p.along < *e && *e < q.along) {
                        let v = p.value + (q.value - p.value) * ((end - p.along) / (q.along - p.along));
                        at_ends.add(scale, v, v);
                        widen(shown, v, v);
                    }
                }
                for run in chan.runs(chan.points.len()) {
                    let part = chan.points.get(run).unwrap_or_default();
                    let mut add = |r: Range<usize>, from_edge, to_edge| {
                        let from = points.len();
                        points.extend_from_slice(part.get(r).unwrap_or_default());
                        traces.push(Trace {
                            channel: c,
                            lane,
                            map,
                            points: from..points.len(),
                            from_edge,
                            to_edge,
                        });
                    };
                    match wrap {
                        Some(w) => w.split_line(part, add),
                        None => add(0..part.len(), None, None),
                    }
                }
            }
        }
    }

    /// Takes what is left of the samples that went as values the lane shows.
    fn take_gone(&mut self, track: &SeriesTrack) {
        let each = self.lanes.len() > 1;
        for (c, (lo, hi)) in track.gone_shown.iter().enumerate().filter_map(|(c, of)| Some((c, (*of)?))) {
            self.seen.add(track.scale_shown(), lo, hi);
            if let Some(shown) = self.scratch.shown.get_mut(if each { c } else { 0 }) {
                widen(shown, lo, hi);
            }
        }
    }

    /// Puts the envelopes and lines laid out on the axis around the values they show, as `input`'s value axis says
    /// ([AutoRange]), each row's around its own channel's where they lie at different levels ([row_ranges]); answers
    /// the axis over all of them, None where they show none.
    fn follow_shown(&mut self, input: &SeriesLaneInput<'_>) -> Option<ValueAxis> {
        self.at_ends.merge(&self.seen);
        self.at_ends.whole()?;
        let axis = input.value.axis_around(&self.at_ends);
        let shown = std::mem::take(&mut self.scratch.shown);
        match input.value.row_ranges(&shown, axis) {
            Some(rows) => value_maps(self, |k| ValueAxis::linear(rows.range(shown.get(k).copied().flatten())), input),
            None => value_maps(self, |_| axis, input),
        }
        self.scratch.shown = shown;
        let maps = &self.scratch.maps;
        let envelopes = self.envelopes.iter_mut().map(|e| (e.lane, &mut e.map));
        for (lane, map) in envelopes.chain(self.traces.iter_mut().map(|t| (t.lane, &mut t.map))) {
            if let Some(m) = maps.get(lane) {
                *map = *m;
            }
        }
        Some(axis)
    }

    /// Empties every list and text, keeping their room and the layout's buffers.
    fn clear(&mut self) {
        let Self {
            lanes,
            axes,
            ticks,
            dropped,
            holes,
            gone,
            envelopes,
            columns,
            mean,
            traces,
            points,
            dots,
            digital,
            bits,
            marks,
            widenings,
            rescales,
            axis,
            seen,
            at_ends,
            cursor,
            hover,
            pointed,
            cuts,
            seams,
            texts,
            samples_per_px,
            pan_anchor,
            level,
            nodes_read,
            samples_read,
            samples_folded,
            column_samples,
            answered,
            truncated_at,
            range_unread,
            range_waits,
            scratch: _,
        } = self;
        lanes.clear();
        axes.clear();
        ticks.clear();
        holes.clear();
        gone.clear();
        envelopes.clear();
        columns.clear();
        traces.clear();
        points.clear();
        bits.clear();
        marks.clear();
        widenings.clear();
        rescales.clear();
        cuts.clear();
        seams.clear();
        seen.clear();
        at_ends.clear();
        texts.clear();
        (*dropped, *dots, *digital, *axis, *samples_per_px, *level) = (None, false, false, None, 0.0, None);
        (*cursor, *hover, *pointed, *pan_anchor, *mean) = (None, None, None, 0.0, MeanLine::default());
        (*nodes_read, *samples_read, *samples_folded, *column_samples) = (0, 0, 0, 0);
        (*answered, *truncated_at) = (None, None);
        (*range_unread, *range_waits) = (false, None);
    }
}

/// A layout's buffers, kept by the lane from frame to frame: none of it is a result, so a copy starts empty and any
/// two are equal.
#[derive(Default)]
struct Scratch {
    visible: Vec<read::Visible>,
    /// The ranges of the track's ticks the window shows, each with its line.
    drawn: Vec<through::Drawn>,
    maps: Vec<ValueMap>,
    /// Each lane's edge of its highest values and of its lowest, across.
    edges: Vec<(f64, f64)>,
    /// The lowest and highest value each lane shows, its lines' at the window's ends among them; None for none.
    shown: Vec<Option<(f64, f64)>>,
    pieces: read::Pieces,
    chans: Vec<read::Chan>,
    block: Vec<read::Acc>,
    raw: NumberBufs,
    bits: bits::FoldBufs,
    bit_nodes: bits::NodeList,
    columns: SeriesColumns,
    summary: SummaryRead,
    /// The samples at the cursor.
    values: Vec<f64>,
    /// What each channel reads at the cursor, and at the pointer.
    at_cursor: Vec<cursor::Reading>,
    at_pointer: Vec<cursor::Reading>,
    /// The value range each lane draws on its way to the one laid out ([SeriesLane::ease_range]).
    eased: Vec<ease::Eased>,
    /// What the numbers written hold from the frame before.
    steady: Steady,
}

impl Clone for Scratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Scratch {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Scratch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Scratch")
    }
}

/// Points along `axis` at `s` seconds, outside the axis on its scale: a sample before or after the window still
/// gets the place a line to it needs.
fn along_ext(axis: &TimeAxis, s: f64) -> f64 {
    if s < axis.start().get() {
        (s - axis.start().get()) / axis.s_per_px()
    } else if s > axis.end().get() {
        axis.len_px() + (s - axis.end().get()) / axis.s_per_px()
    } else {
        axis.along_clamped(FloatSecs::of(s))
    }
}

/// The lanes of a lane `across_px` thick for `channels` values of `parts` parts each channel, one per value or one
/// for all, into `out`, their names, from `names` where it has them, into `texts`.
fn lanes(out: &mut Vec<Lane>, texts: &mut Texts, across_px: f64, (channels, parts, names): (usize, usize, &[String]), each: bool) {
    let n = if each { channels.max(1) } else { 1 };
    #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
    let nf = n as f64;
    let h = ((across_px - LANE_GAP_PX * (nf - 1.0)) / nf).max(1.0);
    for i in 0..n {
        #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
        let a = i as f64 * (h + LANE_GAP_PX);
        out.push(Lane {
            across0: a,
            across1: a + h,
            channels: if each { i..i + 1 } else { 0..channels },
            name: each.then(|| lane_name(texts, i, (channels, parts), names)),
            ticks: 0..0,
            zero: None,
        });
    }
}

/// The value ticks of `map` into `out`, their texts into `texts`: on a linear axis its upper bound with `unit`, zero
/// inside it, its lower bound, with a unit in the lane's prefix ([LaneDigits]), as wide as `width` says; on a log axis
/// [log_ticks], labels `gap_px` apart at least.
fn ticks(
    (out, texts, held): (&mut Vec<ValueTick>, &mut Texts, &mut Held),
    map: &ValueMap,
    (unit, width): (DisplayUnit<'_>, NumberWidth),
    gap_px: f64,
) {
    if let Some(floor) = map.axis().log_floor {
        return log_ticks(out, texts, map, (floor, gap_px), unit);
    }
    let r = map.range();
    // without a unit the bounds are plain decimals, in no prefix
    let d = if unit.is_empty() {
        LaneDigits::of_counts(r, None, width)
    } else {
        LaneDigits::of_lane_held(held, r, (Digits::DEFAULT.get(), DigitsFrom::Bound), (unit, width))
    };
    // the bounds in the lane's prefix, the upper with the prefixed unit: "250 mm", "−250"; round, written exactly
    let hi = texts.push_fmt(format_args!("{}{}", d.round_shown(r.hi, unit), d.unit_shown(unit)));
    let lo = texts.push_fmt(format_args!("{}", d.round_shown(r.lo, unit)));
    out.push(ValueTick { across: map.across(r.hi.value()), text: hi });
    if r.lo.value() < 0.0 && r.hi.value() > 0.0 {
        let zero = texts.push_fmt(format_args!("{}", d.round_shown(Round::ZERO, unit)));
        out.push(ValueTick { across: map.across(0.0), text: zero });
    }
    out.push(ValueTick { across: map.across(r.lo.value()), text: lo });
}

/// Room between labelled decades of a log axis, in points: decades closer than this are ticked, every few labelled.
pub const LOG_LABEL_GAP_PX: f64 = 18.0;
/// ... in a vertical lane, where the labels lie side by side across the lane.
pub const LOG_LABEL_GAP_V_PX: f64 = 48.0;

/// The ticks of a log axis with its floor at `10^floor` into `out`: zero where the range holds it, and each decade of
/// either sign from the floor out to the bounds, its text with a prefixed `unit` ("10 mA"). Where decades lie closer
/// than `gap_px` ([LOG_LABEL_GAP_PX]), every second, fifth or tenth is labelled, counted from the floor; the others are
/// ticks without text.
fn log_ticks(out: &mut Vec<ValueTick>, texts: &mut Texts, map: &ValueMap, (floor, gap_px): (i32, f64), unit: DisplayUnit<'_>) {
    let (lo, hi) = map.bounds();
    let decade =
        (map.across(Round { mantissa: 1, exp10: floor + 1 }.value()) - map.across(Round { mantissa: 1, exp10: floor }.value())).abs();
    let every = [1, 2, 5, 10].into_iter().find(|k| f64::from(*k) * decade >= gap_px).unwrap_or(10);
    let inside = |v: f64| v >= lo - lo.abs() * ROUND_SLACK && v <= hi + hi.abs() * ROUND_SLACK;
    let top = map.range().lo.decade().max(map.range().hi.decade()).unwrap_or(floor);
    if inside(0.0) {
        out.push(ValueTick { across: map.across(0.0), text: texts.push("0") });
    }
    for e in floor..=top {
        let labelled = (e - floor) % every == 0;
        for sign in [1, -1] {
            let r = Round { mantissa: sign, exp10: e };
            let v = r.value();
            if inside(v) {
                let t = decade_shown(e, unit);
                let text = match (labelled, sign) {
                    (false, _) => Text::EMPTY,
                    (true, 1) => texts.push_fmt(format_args!("{t}")),
                    (true, _) => texts.push_fmt(format_args!("{}{t}", crate::ruler::MINUS)),
                };
                out.push(ValueTick { across: map.across(v), text });
            }
        }
    }
}

/// The value ticks of `map` for a series wrapping in `wrap` into `out`, their texts into `texts`: the range's upper
/// bound with `unit`, zero inside it, its lower bound.
fn wrap_ticks(out: &mut Vec<ValueTick>, texts: &mut Texts, map: &ValueMap, wrap: Wrap, unit: DisplayUnit<'_>) {
    let (lo, hi) = wrap.bound_texts();
    out.push(ValueTick {
        across: map.across(wrap.hi()),
        text: texts.push_fmt(format_args!("{hi}{}", scale::Unit(unit.symbol()))),
    });
    if wrap.lo() < 0.0 {
        out.push(ValueTick { across: map.across(0.0), text: texts.push("0") });
    }
    out.push(ValueTick { across: map.across(wrap.lo()), text: texts.push(lo) });
}

/// A bound from the lane's length: `per_px` of a thing per point.
fn budget(len_px: f64, per_px: f64) -> usize {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bound from a drawn length")]
    let n = (len_px.max(1.0) * per_px).ceil() as usize;
    n
}

/// A mark where `track`'s axis as `value` draws it widened, at each widening inside the lane's length `len`, into `out`,
/// their texts into `texts`.
fn widenings(
    (out, texts): (&mut Vec<RangeMark>, &mut Texts),
    track: &SeriesTrack,
    value: &ValueAxisState,
    (along, len): (&impl Fn(i64) -> f64, f64),
    unit: DisplayUnit<'_>,
) {
    for w in track.widened.iter().filter(|w| w.to.scale() == value.scale) {
        let (from, to) = (value.balanced(w.from), value.balanced(w.to));
        // one side widened within the other's magnitude: a symmetric axis stays
        if from == to {
            continue;
        }
        let Some(a) = track.tick_of(w.source, w.index).map(along) else {
            continue;
        };
        if (0.0..=len).contains(&a) {
            let to = to.shown(unit);
            let start = texts.list_start();
            texts.list_fmt(format_args!("range {} \u{2192} {to}", from.shown(unit)));
            texts.list_fmt(format_args!("\u{2192} {to}"));
            out.push(RangeMark { along: a, texts: texts.list_since(start) });
        }
    }
}

/// Lays out the lane of `track` from `chains` over `input.axis`: [layout_into] a new lane.
pub fn layout<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    input: &SeriesLaneInput<'_>,
) -> Result<SeriesLane, SeriesLaneError> {
    let mut out = SeriesLane::default();
    layout_into(chains, track, input, &mut out)?;
    Ok(out)
}

/// Lays out the lane of `track` from `chains` over `input.axis` into `out`, refilling its lists and texts in place.
///
/// Each stretch is read from the chain of its source, a seam marked where a stretch follows another layer's
/// ([SeriesLane::seams]). A frame over summary blocks and chunks the store keeps allocates nothing once the lists have grown.
pub fn layout_into<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    input: &SeriesLaneInput<'_>,
    out: &mut SeriesLane,
) -> Result<(), SeriesLaneError> {
    out.clear();
    out.range_unread = !track.is_range_whole();
    let axis = input.axis;
    out.pan_anchor = axis.pan_anchor();
    let digital = track.element == Element::Bool;
    through::drawn(input, &mut out.scratch.drawn)?;
    lay_lanes(out, track, input, digital);
    let seconds = through::seconds_of(input);
    let newest = track.levels.len().saturating_sub(1);
    let dropped = chains.chain(newest).map(|c| c.dropped(track.track)).transpose()?.flatten();
    out.dropped = crate::dropped::mark_by(dropped, axis, &seconds);
    let Some(&first_drawn) = out.scratch.drawn.first() else {
        return Ok(());
    };
    let along = |t: i64| along_ext(axis, seconds(t));
    let stretches = track.stretches.as_slice();
    let len = axis.len_px();
    let first_cut = read::visible(
        stretches,
        (first_drawn.lo, first_drawn.hi),
        budget(len, STRETCHES_PER_PX_MAX),
        &mut out.scratch.visible,
    );
    // the scale of the first stretch drawn: layers of one track may differ in period
    let first = out.scratch.visible.first().and_then(|v| stretches.get(v.stretch)).or(stretches.last());
    out.samples_per_px = first.map_or(0.0, |s| {
        let (p_num, p_den) = s.period.parts();
        #[expect(clippy::cast_precision_loss, reason = "a drawn scale")]
        let sample_s = p_num as f64 / p_den as f64 * first_drawn.aff.per_tick.abs();
        axis.s_per_px() / sample_s
    });
    let mut value_axis = input.wrap.map_or_else(|| input.value.axis(track), Wrap::axis);
    // the range follows the samples drawn: it is known once they are read
    let follows = input.value.auto.follows() && input.value.fitted.is_none() && input.wrap.is_none() && !digital;
    // a wrapping series' values all lie on its axis, and a range that follows the window holds all it shows
    let fit = if input.wrap.is_some() || follows {
        (f64::NEG_INFINITY, f64::INFINITY)
    } else {
        value_axis.fit_bounds()
    };
    value_maps(out, |_| value_axis, input);
    out.scratch.shown.clear();
    out.scratch.shown.resize(out.lanes.len(), None);
    let envelope = out.samples_per_px > ENVELOPE_FROM_SAMPLES_PER_PX;
    out.dots = !digital && !envelope && 1.0 / out.samples_per_px >= DOTS_FROM_PX;
    let width = column_width(out.samples_per_px);
    let raw_per_px = input.budget.raw_samples_per_px(track);
    let past_raw = out.samples_per_px > raw_per_px;
    let mut reads = Reads {
        nodes_left: budget(len, input.budget.nodes_per_px),
        raw_left: budget(len, raw_per_px),
        ..Reads::default()
    };
    // past the raw bound the newest samples come from the tail's nodes, folded first; under it they are read raw and
    // the tail folds after, with what the frame left
    let fold_first = envelope && past_raw;
    let (with_tail, mut folded) = if fold_first {
        // beside the frame's raw bound: what is folded once is not read again
        fold_tails(chains, track, budget(len.max(FOLD_LEN_MIN_PX), raw_per_px))?
    } else {
        (None, 0)
    };
    let shown_by = track;
    let track = with_tail.as_ref().unwrap_or(track);
    // a level whose nodes fit a column; where none does and the raw samples pass the bound, the finest level, its
    // nodes wider than a point
    #[expect(clippy::cast_precision_loss, reason = "a power of two samples, against node sizes")]
    let level_of = |source: usize| {
        if envelope {
            let finest = (past_raw && !track.levels_of(source).is_empty()).then_some(0);
            track.level_for(source, width.get() as f64).or(finest)
        } else {
            None
        }
    };
    if let Some(s) = first {
        out.level = level_of(s.source).and_then(|i| track.levels_of(s.source).get(i)).map(|(l, _)| *l);
    }
    if !envelope {
        out.answered = Some(Answered::Samples);
    }
    let first_shown = out.scratch.visible.first().map(|v| v.stretch);
    let group = if envelope { width.get() } else { 1 };
    if digital {
        out.column_samples = if envelope { group } else { 0 };
    }
    let how = Lay { envelope, width, fit, level_of: &level_of };
    for p in 0..out.scratch.drawn.len() {
        let Some(&d) = out.scratch.drawn.get(p) else { continue };
        let piece_along = |t: i64| along_ext(axis, d.aff.x(Tick(t)));
        let cut_at = if p == 0 {
            first_cut
        } else {
            read::visible(stretches, (d.lo, d.hi), budget(len, STRETCHES_PER_PX_MAX), &mut out.scratch.visible)
        };
        reads.stop = reads.stop.or_else(|| cut_at.map(piece_along));
        if digital {
            fold_bits(chains, track, (group, input.end.map(|e| e.0), &level_of), (&piece_along, &mut reads), out)?;
        } else {
            lay_stretches(chains, (track, input), &how, (&piece_along, &mut reads), out)?;
        }
    }
    out.take_gone(shown_by);
    if follows {
        value_axis = out.follow_shown(input).unwrap_or(value_axis);
    }
    out.axis = Some(value_axis);
    value_ticks(out, input);
    if !fold_first {
        folded = fold_tails(chains, track, reads.raw_left)?.1;
    }
    out.nodes_read = reads.nodes;
    out.samples_read = reads.samples;
    out.samples_folded = folded;
    cuts((&mut out.cuts, &mut out.seams), stretches, (&along, len), first_shown);
    if input.value.fitted.is_none() && input.wrap.is_none() && !follows {
        widenings((&mut out.widenings, &mut out.texts), track, input.value, (&along, len), input.unit);
    }
    rescales((&mut out.rescales, &mut out.texts), stretches, (&along, len), input.unit);
    out.truncated_at = reads.stop;
    let value_at = |t: Option<Tick>, pointer: bool, out: &mut SeriesLane| -> Result<Option<CursorValue>, StoreError> {
        let Some(shown) = t else { return Ok(None) };
        let Some(t) = through::track_tick(input, shown) else {
            return Ok(None);
        };
        let a = along(t.0);
        if !(0.0..=len).contains(&a) {
            return Ok(None);
        }
        let at = cursor::locate(track, t.0, input.end.map(|e| e.0));
        let Scratch { maps, values, raw, steady, at_cursor, at_pointer, .. } = &mut out.scratch;
        // a row's channel on the row's axis, channels of one lane on the lane's
        let axis_of = |c: usize| {
            let row = if c < maps.len() { c } else { 0 };
            (row, maps.get(row).map_or(value_axis, ValueMap::axis))
        };
        let mut forms = cursor::Forms {
            unit: input.unit,
            digits: input.digits,
            from: input.digits_from,
            width: input.width,
            axis_of: &axis_of,
            rows: &mut steady.rows,
            channels: if pointer { &mut steady.pointer } else { &mut steady.cursor },
            made: &mut steady.made,
        };
        let (texts, held) = cursor::texts(
            chains,
            track,
            (t.0, at.0, at.1, input.readout),
            (input.names, &mut forms),
            (&mut out.texts, values, raw, if pointer { at_pointer } else { at_cursor }),
        )?;
        let ls = at.1;
        let held = held.map(|(index, tick)| {
            let age = input.clock.ticks_per_second().map(|rate| {
                let (per_s, den) = rate.parts();
                #[expect(clippy::cast_precision_loss, reason = "a sample's age, shown to two digits")]
                let age = (t.0 - tick) as f64 * den as f64 / per_s as f64;
                FloatSecs::of(age)
            });
            // the next sample is due a period on: until then the held one is no older than the track is fast
            let late = ls.and_then(|ls| ls.tick(index + 1)).is_some_and(|due| t.0 >= due);
            let age = age.filter(|_| late).map(|age| {
                let kept = if pointer { &mut steady.pointer_age } else { &mut steady.cursor_age };
                out.texts.push_fmt(format_args!("{}", cursor::age_shown(kept, age)))
            });
            HeldSample { index, tick: Tick(tick), along: along(tick), age }
        });
        Ok(Some(CursorValue { tick: shown, along: a, at: at.0, texts, held }))
    };
    out.cursor = value_at(input.cursor, false, out)?;
    out.hover = value_at(input.hover, true, out)?;
    out.pointed = card::pointed(chains, (track, input), envelope, out)?;
    Ok(())
}

/// How a frame lays its stretches out: as envelopes or lines, its column width, the values it fits, and the summary
/// level of each source.
struct Lay<'a> {
    envelope: bool,
    width: NonZeroU64,
    fit: (f64, f64),
    level_of: &'a dyn Fn(usize) -> Option<usize>,
}

/// Lays out the stretches `out` shows, placed by `along`, as `how` says, within what `reads` has left.
fn lay_stretches<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    (track, input): (&SeriesTrack, &SeriesLaneInput<'_>),
    how: &Lay<'_>,
    (along, reads): (&dyn Fn(i64) -> f64, &mut Reads),
    out: &mut SeriesLane,
) -> Result<(), SeriesLaneError> {
    let stretches = track.stretches.as_slice();
    let len = input.axis.len_px();
    for k in 0..out.scratch.visible.len() {
        let scratch = &mut out.scratch;
        let Some(v) = scratch.visible.get(k).cloned() else { continue };
        let Some(ls) = stretches.get(v.stretch) else { continue };
        let (s, chain) = (&ls.stretch, chain_of(chains, ls.source)?);
        let at = |i: u64| ls.tick(i).map(|t| (along(t), t));
        // a stretch that continues the one drawn before goes on with its channels' lines
        let continues = |w: Option<&read::Visible>, i: usize| {
            w.is_some_and(|w| w.stretch + 1 == i)
                && i.checked_sub(1)
                    .and_then(|h| stretches.get(h))
                    .zip(stretches.get(i))
                    .is_some_and(|(b, a)| joined(b, a))
        };
        let goes_on = continues(k.checked_sub(1).and_then(|h| scratch.visible.get(h)), v.stretch);
        let to_next = scratch.visible.get(k + 1).is_some_and(|n| continues(Some(&v), n.stretch));
        if !goes_on {
            read::Chan::reset(&mut scratch.chans, track.channels);
        }
        if how.envelope {
            let (answered, width) = fold_stretch(
                chain,
                (track, track.levels_of(ls.source)),
                (s, v.range.clone(), how.width),
                ((how.level_of)(ls.source), how.fit, input.wrap),
                (&at, len, input.axis.pan_anchor()),
                (&mut *reads, !to_next),
                scratch,
            )?;
            // the first stretch's: what the store answered and the grid it drew, never a guess from the width asked
            if out.answered.is_none() {
                out.answered = Some(answered);
                out.column_samples = width;
            }
        } else {
            let r = reads.clip_raw(v.range.clone(), &at);
            let mut lines = read::Lines::new(&mut scratch.chans, (s.grid.scale.to_f64(), how.fit), &at, len).wrapping(input.wrap);
            let ch = track.channels.max(1);
            let mut took = 0;
            chain.visit_numbers(track.track, r, &mut scratch.raw, &mut |first, values| {
                took += values.len() / ch;
                lines.add(first, values);
            })?;
            reads.took_raw(took);
        }
        if !to_next {
            out.add_chans(s.grid.scale, (how.envelope, input.wrap), len);
        }
    }
    Ok(())
}

/// The lanes of `track` across `out`: a row per channel of bits where `digital`, else as the input's channels say.
fn lay_lanes(out: &mut SeriesLane, track: &SeriesTrack, input: &SeriesLaneInput<'_>, digital: bool) {
    if digital {
        bits::rows(&mut out.lanes, &mut out.texts, input.across_px, (track.channels, input.names));
    } else {
        let each = track.lane_each(input.channels);
        lanes(&mut out.lanes, &mut out.texts, input.across_px, (track.channels, track.parts, input.names), each);
    }
    crate::colour::axes_into(input.names, &mut out.axes);
    out.digital = digital;
}

/// Widens `shown`, the values a lane shows, to hold those from `lo` to `hi`; not finite ones are left out.
fn widen(shown: &mut Option<(f64, f64)>, lo: f64, hi: f64) {
    if lo.is_finite() && hi.is_finite() {
        *shown = Some(shown.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
    }
}

/// Each lane's value map on its axis, `axis_of` its index, and its edges, into `out`.
fn value_maps(out: &mut SeriesLane, axis_of: impl Fn(usize) -> ValueAxis, input: &SeriesLaneInput<'_>) {
    let scratch = &mut out.scratch;
    scratch.maps.clear();
    let map_of = |(k, l): (usize, &Lane)| ValueMap::new(axis_of(k), (l.across0, l.across1), VALUE_PAD_PX, input.orientation);
    scratch.maps.extend(out.lanes.iter().enumerate().map(map_of));
    scratch.edges.clear();
    scratch.edges.extend(out.lanes.iter().zip(&scratch.maps).map(|(l, m)| lane_edge(l, m)));
}

/// Where zero lies in each lane on its map ([value_maps]), and its value ticks where it is thick enough, into `out`.
fn value_ticks(out: &mut SeriesLane, input: &SeriesLaneInput<'_>) {
    let (ticks_min, log_gap) = match input.orientation {
        Orientation::Horizontal => (LANE_TICKS_MIN_PX, LOG_LABEL_GAP_PX),
        Orientation::Vertical => (LANE_TICKS_MIN_V_PX, LOG_LABEL_GAP_V_PX),
    };
    let Scratch { maps, steady, .. } = &mut out.scratch;
    let channels = out.lanes.iter().map(|l| l.channels.end).max().unwrap_or(0);
    steady.start((input.unit.symbol(), input.digits.get()), out.lanes.len(), channels);
    for ((l, map), held) in out.lanes.iter_mut().zip(maps.iter()).zip(&mut steady.rows) {
        l.zero = (!out.digital).then(|| Zero::on(map));
        if l.across1 - l.across0 >= ticks_min {
            let from = out.ticks.len();
            match input.wrap {
                Some(w) => wrap_ticks(&mut out.ticks, &mut out.texts, map, w, input.unit),
                None => ticks((&mut out.ticks, &mut out.texts, held), map, (input.unit, input.width), log_gap),
            }
            l.ticks = from..out.ticks.len();
        }
    }
}

/// Folds the samples of every stretch `out` shows into its bits, `group` samples a group, within what `reads` has
/// left: whole groups on the grid from sample 0, each sample holding until the next. A stretch where `level` names a
/// summary level folds that level's bit summaries, merged in groups as wide as a column where whole blocks lie in
/// range; samples are read only where no node covers. The first stretch's answer goes to `out.answered`.
fn fold_bits<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (group, end, level): (u64, Option<i64>, &dyn Fn(usize) -> Option<usize>),
    (along, reads): (&dyn Fn(i64) -> f64, &mut Reads),
    out: &mut SeriesLane,
) -> Result<(), SeriesLaneError> {
    let Scratch { visible, raw, bits: bufs, summary, bit_nodes, .. } = &mut out.scratch;
    let last = track.stretches.len().checked_sub(1);
    for v in visible.iter() {
        let Some(ls) = track.stretches.get(v.stretch) else { continue };
        let chain = chain_of(chains, ls.source)?;
        let samples = ls.samples();
        let at = |i: u64| ls.tick(i).map(|t| (along(t), t));
        // the track's last sample holds to its coverage, as the cursor's value does
        let end_at = (Some(v.stretch) == last).then(|| cursor::covered_to(ls, end)).flatten().map(|(to, _)| along(to));
        let stretch_end = samples.end;
        let along_of = |i: u64| {
            if i == stretch_end && end_at.is_some() {
                end_at
            } else {
                at(i).map(|(a, _)| a)
            }
        };
        let start = (v.range.start / group * group).max(samples.start);
        let end = v.range.end.div_ceil(group).saturating_mul(group).min(samples.end);
        let range = start..end.max(start);
        let levels = track.levels_of(ls.source);
        let ch = track.channels.max(1);
        bit_nodes.clear();
        let mut answered = Answered::Samples;
        match level(ls.source).and_then(|i| levels.get(i)) {
            Some(&(lvl, size)) => {
                let most = u64::try_from(reads.nodes_left).unwrap_or(u64::MAX).saturating_mul(size);
                let r = reads.clip(range, most, &at);
                // a column's worth of nodes merged: at most the store's largest group
                let g = u8::try_from((group / size.max(1)).checked_ilog2().unwrap_or(0))
                    .unwrap_or(u8::MAX)
                    .min(GROUP_SHIFT_MAX);
                answered = Answered::Nodes { level: lvl, group: g };
                let mut n = 0;
                chain.series_reads(track.track)?.visit_grouped(lvl, r.clone(), g, summary, |node| {
                    n += 1;
                    bit_nodes.push(node.first_item, node.items, node.bits, &samples);
                })?;
                reads.took_nodes(n);
                bit_nodes.uncovered(&summary.uncovered, &r);
            }
            None => bit_nodes.uncovered(std::slice::from_ref(&range), &range),
        }
        if out.answered.is_none() {
            out.answered = Some(answered);
        }
        let mut fold = bits::Fold::new(bufs, &mut out.bits, (track.channels, group), samples, &along_of);
        for piece in bit_nodes.in_order() {
            match piece {
                bits::NodePiece::Node(first, items, b) => fold.add_node(first, items, b),
                bits::NodePiece::Raw(r) => {
                    let r = reads.clip_raw(r, &at);
                    let mut took = 0;
                    chain.visit_numbers(track.track, r, raw, &mut |first, values| {
                        took += values.len() / ch;
                        fold.add(first, values);
                    })?;
                    reads.took_raw(took);
                }
            }
        }
        fold.finish();
    }
    Ok(())
}

/// Summarises the newest samples of `track` in each source's chain, a run being written's, reading at most `most` of
/// them (TL-290): each frame folds what came since the last, so a lane zoomed out past the raw bound finds them
/// summarised. Returns the track with the levels of a source that had none and now has a tail's: the
/// first take's, before a refresh lists them; and the samples read.
fn fold_tails<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    most: usize,
) -> Result<(Option<SeriesTrack>, usize), StoreError> {
    let mut with_tail: Option<SeriesTrack> = None;
    let mut read = 0_usize;
    for source in 0..track.levels.len() {
        let Some(chain) = chains.chain(source) else { continue };
        let left = u64::try_from(most.saturating_sub(read)).unwrap_or(u64::MAX);
        let took = chain.fold_series_tail(track.track, left)?;
        read = read.saturating_add(usize::try_from(took).unwrap_or(usize::MAX));
        if took > 0 && track.levels_of(source).is_empty() {
            let levels = chain.series_levels(track.track)?;
            let t = with_tail.get_or_insert_with(|| track.clone());
            if let Some(l) = t.levels.get_mut(source) {
                *l = levels;
            }
        }
    }
    Ok((with_tail, read))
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

/// A lane's edge of its highest values and of its lowest, across, as `map` places values in it.
fn lane_edge(l: &Lane, m: &ValueMap) -> (f64, f64) {
    if m.across_hi() < m.across_lo() {
        (l.across0, l.across1)
    } else {
        (l.across1, l.across0)
    }
}

/// The samples of a column of the store's grid at `samples_per_px`.
///
/// It is the largest power of two not above it, within [COLUMN_WIDTH_SLACK], and at least 1: a point's samples hold
/// one or two columns of the grid, which the lane folds into one. The store's columns take the same, so the two
/// grids are one.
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

/// Where sample `i` of a stretch lies: along the axis, and its tick.
type At<'a> = &'a dyn Fn(u64) -> Option<(f64, i64)>;

/// Folds samples `range` of stretch `s` into columns of `width` samples per channel on the track's column grid
/// ([read::Grid]), read whole: from summary level `levels[at]` down, or raw where no level is given, within
/// what `reads` has left, into the scratch's channels ([read::Chan]). A node falls in the column of its middle
/// sample; values outside `fit` are marked. The channels' runs end with the stretch where `ends` says so, else the
/// next stretch's columns continue them. Returns the level that answered: the store's column read's, nodes one by
/// one (group 0) where it fell back to summary reads, or samples; and the samples a column of the grid drawn holds. A
/// wrapping series' columns are folded unwrapped ([Wrap]): a node or column wider than [Wrap::span_max] is
/// read from below.
fn fold_stretch<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, levels): (&SeriesTrack, &[(u8, u64)]),
    (s, range, width): (&ww_tape::SeriesStretch, Range<u64>, NonZeroU64),
    (level, fit, wrap): (Option<usize>, (f64, f64), Option<Wrap>),
    (at, len_px, anchor): (At<'_>, f64, f64),
    (reads, ends): (&mut Reads, bool),
    scratch: &mut Scratch,
) -> Result<(Answered, u64), StoreError> {
    let channels = track.channels.max(1);
    let mut grid = read::Grid { width };
    let along = |i: u64| at(i).map(|(a, _)| a);
    let whole = grid.whole(range);
    let range = whole.start..whole.end.min(s.end_item.get());
    let Scratch { pieces, chans, block, raw, columns: column_read, summary, .. } = scratch;
    pieces.reset(track.parts, wrap.map_or(f64::INFINITY, Wrap::span_max));
    let mut answered = Answered::Samples;
    match level {
        Some(i) => {
            let size = levels.get(i).map_or(1, |(_, n)| *n);
            let most = u64::try_from(reads.nodes_left).unwrap_or(u64::MAX).saturating_mul(size);
            let r = reads.clip(range, most, at);
            // as many columns as make the store's width this one: its samples per column from [width, 2 width)
            let columns = usize::try_from((r.end - r.start) / width).unwrap_or(usize::MAX).max(1);
            let stretch = s.first_item.get()..s.end_item.get();
            let n = if let Some((n, width, a)) =
                read::column_pieces(chain, track.track, levels, (r.clone(), columns), &stretch, (pieces, (column_read, summary)))?
            {
                // the store's grid is drawn as it is: its columns, from sample 0, a power of two wide
                grid = read::Grid { width };
                answered = a;
                n
            } else {
                // nodes wider than a column get columns as wide as they are: on a finer grid the empty columns between
                // them would break the band at every node (TL-220)
                grid = read::Grid { width: width.max(NonZeroU64::new(size).unwrap_or(width)) };
                if let Some(&(level, _)) = levels.get(i) {
                    answered = Answered::Nodes { level, group: 0 };
                }
                read::pieces(chain, track.track, (levels, i), r, &stretch, (pieces, summary))?
            };
            reads.took_nodes(n);
        }
        None => pieces.raw_range(range),
    }
    pieces.sort();
    let mut cols = read::Columns::new((grid, true), len_px, (chans, block), &along, fit)
        .anchored(anchor)
        .wrapping(wrap);
    let scale = s.grid.scale.to_f64();
    for p in pieces.in_order() {
        match p {
            read::Piece::Column(r, stats) => {
                #[expect(clippy::cast_precision_loss, reason = "a sample count, for a mean")]
                let items = (r.end - r.start) as f64;
                for (c, (mn, mx, sum)) in stats.iter().enumerate() {
                    cols.add((r.start, r.end - 1), c, (*mn, *mx, *sum, items));
                }
            }
            read::Piece::Node(n, stats) => {
                #[expect(clippy::cast_precision_loss, reason = "a sample count, for a mean")]
                let items = n.items as f64;
                for (c, (mn, mx, sum)) in stats.iter().enumerate() {
                    if mn <= mx {
                        cols.add((n.first, n.first + n.items - 1), c, (*mn, *mx, *sum, items));
                    }
                }
            }
            read::Piece::Raw(r) => {
                let r = reads.clip_raw(r, at);
                let mut took = 0;
                chain.visit_numbers(track.track, r, raw, &mut |first, values| {
                    took += values.len() / channels;
                    cols.add_samples(first, values, channels, scale);
                })?;
                reads.took_raw(took);
            }
        }
    }
    if ends {
        cols.end_runs();
    } else {
        cols.close_column();
    }
    Ok((answered, grid.width.get()))
}

/// Whether stretch `a` continues `b`, the stretch before it, as one line: another run's that abuts it
/// ([LayerStretch::joins]), on the same scale.
fn joined(b: &LayerStretch, a: &LayerStretch) -> bool {
    a.joins && a.stretch.grid.scale == b.stretch.grid.scale
}

/// Marks where the scale of `stretches` changes inside a lane `len_px` long into `out`, at the first sample of the new
/// scale: what one stored number is worth before and after, with `unit`; their texts into `texts`.
fn rescales(
    (out, texts): (&mut Vec<RangeMark>, &mut Texts),
    stretches: &[LayerStretch],
    (along, len_px): (&dyn Fn(i64) -> f64, f64),
    unit: DisplayUnit<'_>,
) {
    for w in stretches.windows(2) {
        let [b, a] = w else { continue };
        if a.stretch.grid.scale == b.stretch.grid.scale {
            continue;
        }
        let Some(at) = a.first_tick().map(along) else {
            continue;
        };
        if at > len_px {
            break;
        }
        if at >= 0.0 {
            let (from, to) = (worth_shown(b.stretch.grid.scale, unit), worth_shown(a.stretch.grid.scale, unit));
            let start = texts.list_start();
            texts.list_fmt(format_args!("rescaled: {from} \u{2192} {to} a count"));
            texts.list_fmt(format_args!("{from} \u{2192} {to}"));
            texts.list_fmt(format_args!("\u{2192} {to}"));
            out.push(RangeMark { along: at, texts: texts.list_since(start) });
        }
    }
}

/// The restarts and seams of `stretches` that touch a lane `len_px` long into `cuts` and `seams`, looked for from
/// stretch `from` on, or all. A restart is a new grid of one source; a seam is a stretch after another layer's.
fn cuts(
    (cuts, seams): (&mut Vec<Cut>, &mut Vec<Cut>),
    s: &[LayerStretch],
    (along, len_px): (&dyn Fn(i64) -> f64, f64),
    from: Option<usize>,
) {
    for k in from.unwrap_or(1).max(1)..s.len() {
        let (Some(b), Some(a)) = (s.get(k - 1), s.get(k)) else { continue };
        if joined(b, a) {
            continue;
        }
        let seam = a.seam || (a.source != b.source && !a.joins);
        if !seam && b.stretch.grid.same_grid(&a.stretch.grid) {
            continue;
        }
        let (Some(t0), Some(t1)) = (b.last_tick(), a.first_tick()) else {
            continue;
        };
        let Some(span) = TickSpan::new(Tick(t0), Tick(t1)) else { continue };
        let (along0, along1) = (along(t0), along(t1));
        if along0 > len_px {
            break;
        }
        if along1 >= 0.0 {
            let out = if seam { &mut *seams } else { &mut *cuts };
            out.push(Cut { along0, along1, span });
        }
    }
}
