//! The event lane's layout (E3, frame 2): an events track's items along the axis as diamonds, bars and merged
//! groups, errors in a pass of their own on top, labels by fitting.
//!
//! The store gives segments of about a pixel ([EventReads::segments]); the layout merges neighbours whose gap is
//! under [MERGE_GAP_PX] when one of them is under [MERGE_NARROW_PX] wide. Errors never merge into normal items
//! (TL-42): a segment whose flags hold an error goes to the errors' pass, which merges only errors and is drawn on
//! top. The store's flags say only that a group holds an error, so such a group, a point wide at most, is an error
//! mark whose count of errors is unknown ([GroupMark::exact]). Its label names the kinds of error its flag bits hold
//! ([FlagTable]), at any zoom without a read; a count only where its items were read. A lone item never
//! disappears: an instant is a diamond of a fixed size (TL-44). A group carries its count, its flags ORed and its
//! true extent; one wide enough gets a density histogram, a bar per [BIN_PX] of time on a grid of ticks. Labels are
//! the longest text that fits (TL-43); error labels win.
//!
//! Panning never changes what is shown of the same items: what merges, a group's count, flags, bars and label come
//! from the items and the scale alone, never from where the window starts. Groups never cross a cell line (`cells.rs`:
//! aligned blocks of the item tree whose starts lie within [CELL_PX]), and a lane reads every cell it meets whole, so
//! a group the edge cuts is counted whole; every rule is in ticks against the ticks of a point; a glyph and its label
//! are laid out whole and held to the lane after, cut by its edge; labels are placed within their cell, from the
//! glyphs and labels of the cell alone.
//!
//! What a frame asks the store: the cells meeting the window from the item tree ([EventReads::node]), one
//! [EventReads::segments] call over them at the ticks of a point, and the payload of each item drawn alone whose
//! label is asked for. The segments count against [SEGMENTS_PER_PX_MAX] per point of the lane and
//! [EDGE_SEGMENTS_MAX] for the two edge cells, so the cost follows the pixels, never the track's length; past it the
//! lane says where it stopped ([EventLane::truncated_at]).
//!
//! The layout answers along the axis and across the lane, as the ruler does: a painter maps both by
//! [Orientation]. Glyphs turn with the axis, text never does.

mod cells;
mod labels;
mod merge;
mod read;

use std::ops::Range;

use eventfull_store::{Answered, EventReads, StoreError};
use eventfull_time::{Clock, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::axis::{Orientation, TimeAxis};
use crate::dropped::DroppedMark;

pub use crate::digits::group_digits;
pub use labels::{count_texts, error_texts, group_texts};

/// Neighbours merge when the gap between them is under this, in points.
pub const MERGE_GAP_PX: f64 = 3.0;
/// ... and one of them is under this wide, in points.
pub const MERGE_NARROW_PX: f64 = 4.0;
/// An item alone drawn narrower than this is an instant's diamond, in points.
pub const INSTANT_BELOW_PX: f64 = 3.0;
/// Half the size of an instant's diamond, in points; never smaller (TL-44).
pub const INSTANT_HALF_PX: f64 = 4.0;
/// Half the size of an error instant's diamond, in points.
pub const INSTANT_ERROR_HALF_PX: f64 = 5.0;
/// A group is drawn at least this wide, in points.
pub const GROUP_MIN_PX: f64 = 2.0;
/// A group narrower than this is a solid bar whose height is the log of its count, in points.
pub const HISTOGRAM_MIN_PX: f64 = 4.0;
/// One bar of a group's density histogram, in points.
pub const BIN_PX: f64 = 2.0;
/// The height of a group or a histogram bar of one item, as a share of the band; more items draw higher by the log
/// of the count, up to 1 at the [CountScale]'s full count.
pub const LEVEL_MIN: f64 = 0.3;
/// The most segments a lane reads per point of its length: the lane's cost bound.
pub const SEGMENTS_PER_PX_MAX: f64 = 8.0;
/// Past the bound, the rest of the window's items are summarised in at most this many blocks and one, for their
/// errors alone: an error never hides.
pub const ERROR_COLUMNS_MAX: u64 = 256;
/// A cell's items start within this many points of each other (or it is a leaf block of the item tree): groups never
/// cross a cell line, and a lane reads each cell it meets whole (`cells.rs`).
pub const CELL_PX: f64 = 256.0;
/// The most segments a lane reads in its two edge cells past its own [SEGMENTS_PER_PX_MAX]: a cell is [CELL_PX] wide
/// or a leaf block of 2048 items, at each end.
pub const EDGE_SEGMENTS_MAX: usize = 4096;
/// Labels are laid out for marks starting this far before the lane too, in points: a label reaching in from a glyph
/// past the edge is drawn, cut by the edge as its glyph is.
pub const LABEL_REACH_PX: f64 = 256.0;
/// Between a glyph and its label, and between a label and the next glyph, in points.
pub const LABEL_GAP_PX: f64 = 4.0;
/// Labels keep this clear of the lane's edges, along and across, in points.
pub const EDGE_PAD_PX: f64 = 2.0;
/// A count goes inside its group only when this many points of the group stay clear of it.
pub const COUNT_INSIDE_KEEP_PX: f64 = 24.0;
/// Items keep this clear of a lane's edges across, in points.
pub const BAND_PAD_PX: f64 = 5.0;
/// ... on a lane under [BAND_THIN_BELOW_PX] thick.
pub const BAND_PAD_THIN_PX: f64 = 2.0;
/// Lanes thinner than this get the thin pad.
pub const BAND_THIN_BELOW_PX: f64 = 24.0;

/// Which flag bits mean an error and a warning on this track. The store's flags are plain bits; the track's
/// decoder knows their meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FlagMasks {
    /// Bits of an error.
    pub error: u32,
    /// Bits of a warning.
    pub warning: u32,
}

impl FlagMasks {
    /// The severity flags `flags` say.
    pub fn severity(&self, flags: u32) -> Severity {
        if flags & self.error != 0 {
            Severity::Error
        } else if flags & self.warning != 0 {
            Severity::Warning
        } else {
            Severity::Normal
        }
    }
}

/// What one flag bit means on a track: its short name and severity, from the track's decoder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlagBit {
    /// The bit, 0 to 31.
    pub bit: u8,
    /// Its short name: "CRC", "stuff".
    pub name: String,
    /// What it says of an item.
    pub severity: Severity,
}

/// A track's flag bits by name and severity. A store group ORs its items' flags, so the names of the error bits it
/// holds say what kinds of error are in it at any zoom, without a read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FlagTable {
    bits: Vec<FlagBit>,
    masks: FlagMasks,
    category: Option<CategoryBits>,
}

/// Where an item's colour category sits in its flags: `width` bits from bit `shift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CategoryBits {
    /// The lowest bit.
    pub shift: u8,
    /// How many bits, 1 to 8.
    pub width: u8,
}

/// A flag bit past bit 31.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagBitError(pub u8);

impl std::fmt::Display for FlagBitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "flag bit {} is past bit 31", self.0)
    }
}

impl std::error::Error for FlagBitError {}

impl FlagTable {
    /// The table of `bits`, in bit order.
    pub fn new(bits: impl IntoIterator<Item = FlagBit>) -> Result<Self, FlagBitError> {
        let mut bits: Vec<FlagBit> = bits.into_iter().collect();
        bits.sort_by_key(|b| b.bit);
        let mut masks = FlagMasks::default();
        for b in &bits {
            let m = 1u32.checked_shl(u32::from(b.bit)).ok_or(FlagBitError(b.bit))?;
            match b.severity {
                Severity::Error => masks.error |= m,
                Severity::Warning => masks.warning |= m,
                Severity::Normal => {}
            }
        }
        Ok(Self { bits, masks, category: None })
    }

    /// The table of `names`, each bit's severity from `masks`.
    pub fn named(names: &[(u8, &str)], masks: FlagMasks) -> Result<Self, FlagBitError> {
        let bits = names.iter().map(|&(bit, name)| {
            let severity = 1u32.checked_shl(u32::from(bit)).map_or(Severity::Normal, |m| masks.severity(m));
            FlagBit { bit, name: name.to_owned(), severity }
        });
        Self::new(bits)
    }

    /// The table with colour categories read from `bits` of the flags; refused past bit 31 or wider than 8 bits.
    pub fn with_category(mut self, bits: CategoryBits) -> Result<Self, FlagBitError> {
        if bits.width == 0 || bits.width > 8 || u32::from(bits.shift) + u32::from(bits.width) > 32 {
            return Err(FlagBitError(bits.shift.saturating_add(bits.width)));
        }
        self.category = Some(bits);
        Ok(self)
    }

    /// The colour category `flags` hold; None without category bits.
    pub fn category(&self, flags: u32) -> Option<u8> {
        let c = self.category?;
        let mask = (1u32 << c.width) - 1;
        u8::try_from((flags >> c.shift) & mask).ok()
    }

    /// The bits of each severity.
    pub fn masks(&self) -> FlagMasks {
        self.masks
    }

    /// The names of the error bits set in `flags`, in bit order.
    pub fn error_names(&self, flags: u32) -> Vec<&str> {
        self.bits
            .iter()
            .filter(|b| b.severity == Severity::Error && 1u32.checked_shl(u32::from(b.bit)).is_some_and(|m| flags & m != 0))
            .map(|b| b.name.as_str())
            .collect()
    }
}

/// How bad an item or a group is: the worst of its flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Nothing wrong.
    Normal,
    /// A warning, ORed in.
    Warning,
    /// An error: drawn in the errors' pass on top.
    Error,
}

/// How a group is drawn (OQ1), saved per lane ([crate::LaneDef]); a group narrower than [HISTOGRAM_MIN_PX] is a solid
/// bar in each.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum GroupGlyph {
    /// A density histogram over the group's extent, a bar per [BIN_PX] (the design's pick).
    #[default]
    Histogram,
    /// A block shaded by the log of its count.
    Block,
    /// A hatched block.
    Hatched,
}

/// The count a group draws at full height (S31), saved per lane ([crate::LaneDef]): a group of one item draws at
/// [LEVEL_MIN], each decade above it higher by the same step, a count past the full one at the top.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum CountScale {
    /// Full at 10^4 items: a step of 0.175 a decade.
    To10k,
    /// Full at 10^6 items: a step of about 0.117 a decade (the pick).
    #[default]
    To1M,
    /// Full at 10^9 items: a step of about 0.078 a decade.
    To1G,
}

impl CountScale {
    /// The count drawn at full height; the default's for a scale this build does not know.
    pub fn full_count(self) -> u64 {
        match self {
            Self::To10k => 10_000,
            Self::To1M | Self::Unknown(_) => 1_000_000,
            Self::To1G => 1_000_000_000,
        }
    }
}

/// What an event lane is laid out from, besides the track's reads.
pub struct EventLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// What the track's flag bits mean.
    pub flags: &'a FlagTable,
    /// How groups are drawn.
    pub glyph: GroupGlyph,
    /// The count a group draws at full height.
    pub scale: CountScale,
    /// Whether to lay out labels.
    pub labels: bool,
    /// A label's width in points, in the label font.
    pub width: &'a dyn Fn(&str) -> f64,
    /// A label line's height in points.
    pub line_px: f64,
    /// The decoder: an item's labels from its ordinal and flags, longest first: full, short, id (TL-43). Asked only
    /// for an item drawn alone with room for a three character label by it, and for every error alone, while labels
    /// are on.
    pub look: &'a dyn Fn(u64, u32) -> Vec<String>,
    /// Whether to lay out what the debug overlay shows (TL-68): [EventLane::cells] and [EventLane::answered], left
    /// empty when false.
    pub explain: bool,
}

/// A merged group's glyph.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupMark {
    /// How it is drawn.
    pub shape: GroupShape,
    /// Its height as a share of the band, the log of its count on the lane's [CountScale]: [LEVEL_MIN] to 1.
    pub level: f64,
    /// Its count is past the [CountScale]'s full count: drawn full height with an overflow tick.
    pub over: bool,
    /// The histogram's bars, one per [BIN_PX] of time from `bins_from`, on a grid of ticks fixed by the scale alone,
    /// each a share of the band (0 for an empty bin); empty unless the shape is [GroupShape::Histogram].
    pub bins: Vec<f64>,
    /// Where the first bar starts along the axis, at or before the group's start.
    pub bins_from: f64,
    /// Whether the count is known: a store group holding an error also holds normal items, and its errors are not
    /// counted.
    pub exact: bool,
}

/// How a merged group is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupShape {
    /// Too narrow for a histogram: a bar from the band's foot, [GroupMark::level] high.
    Solid,
    /// A density histogram.
    Histogram,
    /// A block shaded by [GroupMark::level].
    Block,
    /// A hatched block.
    Hatched,
}

/// A glyph.
#[derive(Debug, Clone, PartialEq)]
pub enum Glyph {
    /// An item alone, drawn narrower than [INSTANT_BELOW_PX]: a diamond this half size around the mark's middle.
    Instant {
        /// Half its size, in points.
        half_px: f64,
    },
    /// An item alone: a bar over its extent.
    Span,
    /// Items merged.
    Group(GroupMark),
}

/// One glyph of the lane.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// Where it is drawn along the axis, from, held to the lane.
    pub along0: f64,
    /// ... to.
    pub along1: f64,
    /// Where the whole glyph lies along the axis, past the lane's edges too: a glyph the edge cuts is drawn to it, its
    /// label anchored to the whole glyph; an instant's diamond is centred in it.
    pub reach: (f64, f64),
    /// Its first item's start.
    pub start: Tick,
    /// Its items' latest end.
    pub end: Tick,
    /// The ordinals of its items.
    pub ordinals: Range<u64>,
    /// Items it stands for; an error mark counts only the errors it knows of, none of a store group holding one,
    /// whose items the normal glyph under it counts.
    pub count: u64,
    /// Its items' flags, ORed; of those whose flags are known.
    pub flags: u32,
    /// Whether every item's flags are known: a chunk the store gives from its directory alone, unread
    /// ([eventfull_store::Segment::Entries]), has none, and is drawn without them.
    pub flags_known: bool,
    /// Chunks of its items no read has checked: their count and flags come from the stored item tree, unverified
    /// ([eventfull_store::EventSummary::unread]). Drawn as unknown, as unread flags are.
    pub unread: u32,
    /// The worst of them.
    pub severity: Severity,
    /// The colour category its flags hold ([FlagTable::with_category]), for an item alone.
    pub category: Option<u8>,
    /// What is drawn.
    pub glyph: Glyph,
}

/// How far a mark's items were read: what its glyph and label say of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Checked {
    /// Every item read and checked.
    Read,
    /// Flags known, but some chunks counted from the stored item tree with no read having checked them.
    Unchecked,
    /// Some items' flags unknown: a chunk known from its directory alone.
    FlagsUnread,
}

impl Mark {
    /// How far its items were read.
    pub fn checked(&self) -> Checked {
        if !self.flags_known {
            Checked::FlagsUnread
        } else if self.unread > 0 {
            Checked::Unchecked
        } else {
            Checked::Read
        }
    }
}

/// What a label names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelKind {
    /// An item alone, in the decoder's words.
    Item,
    /// A group's count.
    Count,
}

/// A label, in a box along and across the lane; text never turns.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// Its box along the axis, from, held to the lane: a label anchored to a glyph the edge cuts is cut there too.
    pub along0: f64,
    /// ... to.
    pub along1: f64,
    /// Where the whole text lies along the axis, past the lane's edges too: drawn from here, clipped to the box.
    pub reach: (f64, f64),
    /// Its box across the lane, from.
    pub across0: f64,
    /// ... to.
    pub across1: f64,
    /// The text.
    pub text: String,
    /// The mark's severity.
    pub severity: Severity,
    /// What it names.
    pub kind: LabelKind,
    /// Inside its glyph: on a span's bar or over a group's bars.
    pub inside: bool,
    /// Drawn on a backing over what is under it: an error's label that found no free room.
    pub backed: bool,
    /// The ordinals of the mark it names.
    pub ordinals: Range<u64>,
}

/// An event lane laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventLane {
    /// The band items are drawn in across the lane, from and to.
    pub band: (f64, f64),
    /// Where a run kept in memory dropped the track's items, drawn as dropped, never as no items.
    pub dropped: Option<DroppedMark>,
    /// The glyphs: the normal pass in along order, then the errors' pass.
    pub marks: Vec<Mark>,
    /// Where the errors' pass starts in `marks`.
    pub errors_from: usize,
    /// The labels, drawn after every glyph: normal ones, then the errors' labels.
    pub labels: Vec<Label>,
    /// Where along the axis the lane stopped reading, having read [SEGMENTS_PER_PX_MAX] per point: nothing past it is
    /// drawn.
    pub truncated_at: Option<f64>,
    /// Segments read, all reads counted.
    pub segments_read: usize,
    /// Of them, blocks of items past [Self::truncated_at] that hold errors: their marks are drawn there alone.
    pub errors_past: usize,
    /// The cells read, in order: the grid groups never cross, with the level that answered them.
    pub cells: Vec<CellMark>,
    /// Segments read by the level that answered them ([Answered::of_segment]), finest first, each level once.
    pub answered: Vec<(Answered, usize)>,
    /// The segments read, neighbours answered from one level by blocks of one size joined, in order: what the debug
    /// overlay marks as read this frame (TL-76). Empty unless the input asks to explain.
    pub read: Vec<ReadSpan>,
}

/// Neighbouring segments a lane read, answered from one level by blocks of one size.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadSpan {
    /// The level that answered them.
    pub answered: Answered,
    /// Items of the block each stands for: the smallest power of two holding its ordinals.
    pub block: u64,
    /// Their ordinals.
    pub ordinals: Range<u64>,
    /// Where the first starts along the axis.
    pub along0: f64,
    /// Where the latest end is along the axis.
    pub along1: f64,
}

/// The segments `leaves` as read spans.
fn read_spans(leaves: &[eventfull_store::Segment], along: &dyn Fn(i64) -> f64) -> Vec<ReadSpan> {
    let mut out: Vec<ReadSpan> = Vec::new();
    for s in leaves {
        let (answered, ordinals) = (Answered::of_segment(s), s.ordinals());
        let block = (ordinals.end - ordinals.start).max(1).next_power_of_two();
        let (a, z) = (along(s.start()), along(s.end().max(s.start())));
        match out.last_mut() {
            Some(r) if r.answered == answered && r.block == block && r.ordinals.end == ordinals.start => {
                r.ordinals.end = ordinals.end;
                r.along1 = r.along1.max(z);
            }
            _ => out.push(ReadSpan { answered, block, ordinals, along0: a, along1: z }),
        }
    }
    out
}

/// A cell of the lane ([CELL_PX]): where its items start along the axis, past the lane's edges too, and the finest level
/// that answered one of its segments; None for a cell no segment was read in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMark {
    /// Its first item's start.
    pub along0: f64,
    /// Its last item's start.
    pub along1: f64,
    /// Its items.
    pub items: u64,
    /// The finest level that answered a segment of it.
    pub finest: Option<Answered>,
}

/// Why a lane could not be laid out.
#[derive(Debug)]
pub enum EventLaneError {
    /// The store failed a read.
    Store(StoreError),
    /// The track's clock is not the axis' clock.
    OtherClock,
}

impl std::fmt::Display for EventLaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::OtherClock => write!(f, "the track's clock is not the axis' clock"),
        }
    }
}

impl std::error::Error for EventLaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::OtherClock => None,
        }
    }
}

impl From<StoreError> for EventLaneError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// The band across a lane `across_px` thick.
pub fn band(across_px: f64) -> (f64, f64) {
    let pad = if across_px < BAND_THIN_BELOW_PX {
        BAND_PAD_THIN_PX
    } else {
        BAND_PAD_PX
    };
    (pad, (across_px - pad).max(pad))
}

/// The height share of a group of `count` items on `scale`: [LEVEL_MIN] for one item, rising by the log of the count
/// to 1 at the scale's full count, held there past it.
#[expect(clippy::cast_precision_loss, reason = "a drawn height")]
pub fn level(count: u64, scale: CountScale) -> f64 {
    let share = (count.max(1) as f64).log10() / (scale.full_count() as f64).log10();
    LEVEL_MIN + (1.0 - LEVEL_MIN) * share.clamp(0.0, 1.0)
}

/// Lays out the lane of the events track `reads` over `input.axis`, what a run kept in memory dropped marked.
pub fn layout(reads: &EventReads<'_>, input: &EventLaneInput<'_>) -> Result<EventLane, EventLaneError> {
    let aff = input.axis.anchor().same_clock(input.clock).ok_or(EventLaneError::OtherClock)?;
    let mut lane = layout_held(reads, input)?;
    lane.dropped = crate::dropped::mark(reads.dropped(), input.axis, &aff);
    Ok(lane)
}

/// The lane of the items `reads` holds.
fn layout_held(reads: &EventReads<'_>, input: &EventLaneInput<'_>) -> Result<EventLane, EventLaneError> {
    let axis = input.axis;
    let empty = || Ok(EventLane { band: band(input.across_px), ..EventLane::default() });
    let aff = axis.anchor().same_clock(input.clock).ok_or(EventLaneError::OtherClock)?;
    let anchor = axis.anchor();
    let (Some(lo), Some(hi)) = (
        anchor.tick_at(input.clock, axis.start_s(), Rounding::Floor),
        anchor.tick_at(input.clock, axis.end_s(), Rounding::Ceil),
    ) else {
        return empty();
    };
    let Some(first) = reads.first_ordinal() else { return empty() };
    let len = axis.len_px();
    // the ticks of a point: every rule of the merge and the bars is in ticks against it
    let tpp = axis.s_per_px() / aff.per_tick;
    // the items starting in the window, and the one before it, whose glyph may reach in
    let (o_lo, o_hi) = (reads.lower_bound(lo.0)?, reads.lower_bound(hi.0)?);
    let from = if o_lo > first { o_lo - 1 } else { o_lo };
    let want = from..o_hi.max(from + 1);
    let cells = cells::cells(reads, &want, CELL_PX * tpp)?;
    let (Some(c0), Some(c1)) = (cells.first(), cells.last()) else {
        return empty();
    };
    let held = c0.ordinals.start..c1.ordinals.end;
    let Some(range) = TickSpan::new(Tick(c0.first_start), Tick(c1.last_start.saturating_add(1))) else {
        return empty();
    };
    let (start_s, end_s, s_per_px) = (axis.start_s(), axis.end_s(), axis.s_per_px());
    // past the edges along runs on at the true-time scale; drawn, a glyph is held to the lane
    let beyond = |s: f64| {
        if s < start_s {
            (s - start_s) / s_per_px
        } else if s > end_s {
            len + (s - end_s) / s_per_px
        } else {
            axis.along_clamped(s)
        }
    };
    let along = |t: i64| beyond(aff.x(Tick(t)));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a window of ticks from a drawn scale, at least 1"
    )]
    let window = tpp.floor().max(1.0) as u64;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the budget from the lane's length"
    )]
    let budget = (len.max(1.0) * SEGMENTS_PER_PX_MAX).ceil() as usize + 2 * EDGE_SEGMENTS_MAX;
    let (read_all, stopped) = read::lane(reads, range, window, budget)?;
    // the cells' segments, each with its cell; what only reaches in from before them never merges, and is kept where
    // it reaches the window
    let mut leaves = Vec::with_capacity(read_all.len());
    let mut cell_of = Vec::with_capacity(read_all.len());
    let mut c = 0;
    for s in read_all {
        let o = s.ordinals();
        if o.start >= held.end {
            continue;
        }
        if o.end <= held.start {
            if s.end() >= lo.0 {
                leaves.push(s);
                cell_of.push(merge::ALONE);
            }
            continue;
        }
        while cells.get(c).is_some_and(|x| x.ordinals.end <= o.start) {
            c += 1;
        }
        leaves.push(s);
        cell_of.push(c);
    }
    let read = leaves.len();
    if let Some(s) = &stopped {
        // past the bound, errors alone in a cell of their own after the cells read
        let past = read::errors_past(reads, s.ordinals().start, hi.0, input.flags.masks())?;
        cell_of.extend(std::iter::repeat_n(cells.len(), past.len()));
        leaves.extend(past);
    }
    let (cell_marks, answered) = if input.explain {
        explained(&cells, leaves.get(..read).unwrap_or_default(), &cell_of, &along)
    } else {
        (Vec::new(), Vec::new())
    };
    let read_spans = if input.explain { read_spans(&leaves, &along) } else { Vec::new() };
    let (normal, errors) = merge::passes(&leaves, &cell_of, read, tpp, input.flags.masks());
    let mut marks = Vec::with_capacity(normal.len() + errors.len());
    for m in normal.iter().chain(&errors) {
        marks.push(merge::mark(m, input.flags.category(m.flags), input, (&along, len, tpp)));
    }
    read::histograms(
        &mut marks,
        &normal,
        leaves.get(..read).unwrap_or_default(),
        input.flags.masks(),
        (&along, tpp),
        input.scale,
    );
    let band = band(input.across_px);
    // labels from every glyph read, the next cell's first item as what comes after the last; then what the lane shows
    // where each cell's glyphs may start, from its first item (an error's diamond reaching before it), and where
    // what follows the last cell read does: no label of a cell reaches the next
    let next = cells::start_at(reads, held.end)?.map_or(f64::INFINITY, |t| along(t) - INSTANT_ERROR_HALF_PX);
    let mut cell_starts: Vec<f64> = cells.iter().map(|c| along(c.first_start) - INSTANT_ERROR_HALF_PX).collect();
    cell_starts.push(next);
    let cell_of: Vec<usize> = normal.iter().chain(&errors).map(|m| m.cell).collect();
    let labels = if input.labels {
        labels::place(&marks, (normal.len(), &cell_of, &cell_starts), input, band)
    } else {
        Vec::new()
    };
    let shown = |m: &Mark| m.reach.1 >= 0.0 && m.reach.0 <= len;
    let errors_from = marks.get(..normal.len()).unwrap_or_default().iter().filter(|m| shown(m)).count();
    marks.retain(shown);
    Ok(EventLane {
        band,
        marks,
        errors_from,
        labels,
        truncated_at: stopped.map(|s| along(s.start()).clamp(0.0, len)),
        segments_read: leaves.len(),
        errors_past: leaves.len() - read,
        cells: cell_marks,
        answered,
        dropped: None,
        read: read_spans,
    })
}

/// The cells' marks and the segments by the level that answered them, from what the lane read: `cell_of[i]` is
/// `leaves[i]`'s cell.
fn explained(
    cells: &[cells::Cell],
    leaves: &[eventfull_store::Segment],
    cell_of: &[usize],
    along: &dyn Fn(i64) -> f64,
) -> (Vec<CellMark>, Vec<(Answered, usize)>) {
    let mut marks: Vec<CellMark> = cells
        .iter()
        .map(|c| CellMark {
            along0: along(c.first_start),
            along1: along(c.last_start),
            items: c.ordinals.end - c.ordinals.start,
            finest: None,
        })
        .collect();
    let mut answered: Vec<(Answered, usize)> = Vec::new();
    for (s, c) in leaves.iter().zip(cell_of) {
        let a = Answered::of_segment(s);
        match answered.iter_mut().find(|(x, _)| *x == a) {
            Some((_, n)) => *n += 1,
            None => answered.push((a, 1)),
        }
        if let Some(m) = marks.get_mut(*c) {
            m.finest = Some(m.finest.map_or(a, |f| f.min(a)));
        }
    }
    answered.sort_unstable();
    (marks, answered)
}
