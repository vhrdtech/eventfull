//! The event lane's layout (E3, frame 2): an events track's items along the axis as diamonds, bars and merged
//! groups, errors in a pass of their own on top, labels by fitting.
//!
//! The store gives segments of about a pixel ([JoinedReads::segments]); the layout merges neighbours whose gap is
//! under [MERGE_GAP_PX] when one of them is under [MERGE_NARROW_PX] wide. Errors never merge into normal items
//! (TL-42): a segment whose flags hold an error goes to the errors' pass, which merges only errors and is drawn on
//! top. The store's flags say only that a group holds an error, so such a group, a point wide at most, is an error
//! mark whose count of errors is unknown ([GroupMark::exact]). Its label names the kinds of error its flag bits hold
//! ([FlagTable]), at any zoom without a read; a count only where its items were read. A lone item never
//! disappears: an instant is a diamond of a fixed size (TL-44). A group carries its count, its flags ORed and its
//! true extent; one wide enough gets a density histogram, a bar per power of two of ticks, at least [BIN_PX]. Labels are
//! the longest text that fits (TL-43); error labels win.
//!
//! Panning never changes what is shown of the same items: what merges, a group's count, flags, bars and label come
//! from the items and the scale alone, never from where the window starts. Groups never cross a cell line (`cells.rs`:
//! aligned blocks of the item tree whose starts lie within [CELL_PX]), and a lane reads every cell it meets whole, so
//! a group the edge cuts is counted whole; every rule is in ticks against the ticks of a point; a glyph and its label
//! are laid out whole and held to the lane after, cut by its edge; labels are placed within their cell, from the
//! glyphs and labels of the cell alone.
//!
//! What a frame asks the store: the cells meeting the window from the item tree ([JoinedReads::node]), one
//! [JoinedReads::segments] call over them at the ticks of a point, and the payload of each item drawn alone whose
//! label is asked for. The segments count against [SEGMENTS_PER_PX_MAX] per point of the lane and
//! [EDGE_SEGMENTS_MAX] for the two edge cells, so the cost follows the pixels, never the track's length; past it the
//! lane says where it stopped ([EventLane::truncated_at]).
//!
//! The layout answers along the axis and across the lane, as the ruler does: a painter maps both by
//! [Orientation]. Glyphs turn with the axis, text never does.

mod bins;
mod cells;
mod host;
mod labels;
mod layer_reads;
mod layers;
pub(crate) mod merge;
mod moved;
mod pointed;
mod read;
mod rows;
mod states;

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{Answered, Hole, JoinedReads, Segment, Store, StoreError};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::LaneMap;
use crate::axis::{Orientation, TimeAxis};
use crate::dropped::DroppedMark;
use crate::gone::{GoneOverview, GoneReads, says_dropped};
use crate::holes::{HoleKind, HoleMark};
use crate::lane_map::{Place, Shown, Unplaced};
use crate::texts::{Text, Texts};

pub use crate::digits::group_digits;
pub use bins::{Bin, BinCache, BinStats, SHIFT_MAX, TILE_BINS, TILES_MAX, TIMEOUT_DEFAULT, WALK_BELOW_ITEMS_PER_BIN, level_shift};
pub use host::{HOST_BYTES_MAX, HostEvents, HostItem, HostLaneInput, HostRows};
pub use labels::{count_texts, error_texts, group_texts};
pub use layer_reads::LayerReads;
pub use layers::{DAMAGED_CHUNKS_MAX, EventLayer, EventLayers, LayerNumbering};
pub use pointed::{Focus, HOVER_REACH_PX, PICK_MIN_PX_DEFAULT, TORCH_RANGE_PX};
pub use rows::{KEY_BYTES_MAX, KEYS_MAX, KeyOf, Keyed, ROWS_MAX, ROWS_WALK_DEFAULT, RowIndex};
pub(crate) use states::known_from;
pub use states::{STATE_LABEL_MIN_PX, STATE_STEPS_PER_PX_MAX, StateLaneInput, layout_states_into, value_category};

pub(crate) use layers::Part;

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
/// The least points of a bar of a group's density histogram, and the time its height tells the items of. A bar is a
/// power of two of ticks, under twice as many points.
pub const BIN_PX: f64 = 2.0;
/// The items a bar shows lie within this many points of it: two bars of the next level, where they come in.
const BAR_REACH_PX: f64 = 6.0 * BIN_PX;
/// The height of a group or a histogram bar of one item, as a share of the band; more items draw higher by the log
/// of the count, up to 1 at the [CountScale]'s full count.
pub const LEVEL_MIN: f64 = 0.3;
/// The most segments a lane reads per point of its length: the lane's cost bound.
pub const SEGMENTS_PER_PX_MAX: f64 = 8.0;
/// Past the bound, the rest of the window's items are summarised in at most this many blocks and one, for their
/// errors alone: an error never hides.
pub const ERROR_COLUMNS_MAX: u64 = 256;
/// A cell's items start within this many points of each other, or it is a leaf block of the item tree.
///
/// A leaf block is cut finer only where its halves stand apart. Groups never cross a cell line, and a lane reads each
/// cell it meets whole (`cells.rs`).
pub const CELL_PX: f64 = 256.0;
/// The most segments a lane reads in its two edge cells past its own [SEGMENTS_PER_PX_MAX]: a cell is [CELL_PX] wide
/// or a leaf block of 2048 items, at each end.
pub const EDGE_SEGMENTS_MAX: usize = 4096;
/// A lane given a [BinCache] reads it where its window holds at least this many items a point; sparser, the store's
/// segments, which keep long items alone.
pub const BINS_FROM_ITEMS_PER_PX: f64 = 4.0;
/// A leaf block of the item tree narrower than this, in points, is drawn from its summary over a link.
///
/// That is where its chunks may be on another PC: its items evenly over its time. The lane then reads the times of the leaf blocks wider than this alone,
/// so of a few dozen chunks at most, not of every chunk it shows.
pub const AWAY_LEAF_PX: f64 = 32.0;
/// A lane reading a [BinCache] reads its cells' bins at most this many points past each edge: a leaf cell of a sparse
/// stretch may span far more.
pub const BINS_REACH_PX: f64 = 2.0 * CELL_PX;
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
/// The thickness a row of overlapping items asks for with time across, in points (TL-199).
pub const ROW_PX: f64 = 20.0;
/// ... with time down: a column wide enough for a short label.
pub const ROW_COLUMN_PX: f64 = 64.0;

/// The thickness a row of overlapping items asks for with time along `o`, in points: a lane in rows asks for this a
/// row (TL-199).
pub const fn row_px(o: Orientation) -> f64 {
    match o {
        Orientation::Horizontal => ROW_PX,
        Orientation::Vertical => ROW_COLUMN_PX,
    }
}
/// Keys a folded row's head lists by name; the rest are counted after them.
pub const FOLD_KEYS_LISTED_MAX: usize = 6;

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
    /// Its short name: "CRC", "stuff". Empty where the bit says how bad an item is and not what is wrong with it.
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

    /// Whether flags change how an item or a group is drawn: bits of a severity, or colour categories. Where none
    /// does, a mark whose flags are unread draws as one whose flags were read.
    pub fn draws_flags(&self) -> bool {
        self.masks.error | self.masks.warning != 0 || self.category.is_some()
    }

    /// The bits of each severity.
    pub fn masks(&self) -> FlagMasks {
        self.masks
    }

    /// The names of the error bits set in `flags`, in bit order; none for a bit without a name.
    pub fn error_names(&self, flags: u32) -> impl Iterator<Item = &str> + Clone {
        self.bits
            .iter()
            .filter(move |b| b.severity == Severity::Error && 1u32.checked_shl(u32::from(b.bit)).is_some_and(|m| flags & m != 0))
            .map(|b| b.name.as_str())
            .filter(|name| !name.is_empty())
    }
}

/// A block of items whose times are on another PC and not here yet.
///
/// The lane knows when its first item starts, when its last one ends, its count and its flags, and draws its items
/// evenly between. How they lie inside is unknown: no place
/// inside is an item's.
#[derive(Debug, Clone, PartialEq)]
pub struct CoarseMark {
    /// From and to along the axis, held to the lane.
    pub along: (f64, f64),
    /// Its items.
    pub ordinals: Range<u64>,
    /// The worst of their flags; None while they are unknown too: such a block may hold an error ([Mark::unknown]).
    pub severity: Option<Severity>,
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
    /// A density histogram over the group's extent, bars of [BIN_PX] or wider (the design's pick).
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
    /// The track's clock: the axis' clock, or the source of `map`.
    pub clock: &'a Clock,
    /// The map from the track's clock to the axis' clock, for a track on another clock (CORE-28): two-way, each item
    /// drawn by the segment holding its tick; an item in a gap of the map is not drawn. None for a track on the axis'
    /// clock.
    pub map: Option<LaneMap<'a>>,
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
    /// The decoder: lists an item's labels from its ordinal and flags in the texts given, longest first: full,
    /// short, id (TL-43), each by [Texts::list_str] or [Texts::list_fmt]. Asked only for an item drawn alone with room
    /// for a three character label by it, and for every error alone, while labels are on.
    pub look: &'a dyn Fn(u64, u32, &mut Texts),
    /// Where an item drawn alone shows, by its ordinal, when that is not its start: a packet's presentation tick, its
    /// start being its decode tick (TL-142). Asked for each item drawn alone, before labels are placed; an item it
    /// moves keeps its length, a group stays where its items start. None draws every item at its start.
    pub shown_at: Option<&'a dyn Fn(u64) -> Option<Tick>>,
    /// Whether to lay out what the debug overlay shows (TL-68): [EventLane::cells] and [EventLane::answered], left
    /// empty when false.
    pub explain: bool,
    /// Rows for overlapping items (TL-199): None, or an index not ready, lays the lane out in one row.
    pub rows: Option<LaneRows<'a>>,
}

/// How a lane draws its overlapping items in rows (TL-199).
#[derive(Debug, Clone, Copy)]
pub struct LaneRows<'a> {
    /// Each item's row.
    pub index: &'a RowIndex,
    /// The most rows drawn: past it the rest fold into the last ([crate::LaneDef::rows_max]); at least 1.
    pub max: u16,
    /// Every row drawn, none folded ([crate::LaneDef::rows_open]).
    pub open: bool,
}

impl LaneRows<'_> {
    /// The rows a lane draws: every row of the index, or `max` with the last holding the rest.
    pub fn shown(&self) -> u16 {
        let total = self.index.rows();
        if self.open { total } else { total.min(self.max.max(1)) }
    }
}

/// Where an events lane draws an item alone (TL-142), saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ItemTime {
    /// Where its decoder says it shows: a packet at its presentation time, so a keyframe's key sits on its packet.
    #[default]
    Shown,
    /// At its start: a packet at its decode time, the packets in decode order.
    Start,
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
    /// The histogram's bars in its lane's ([EventLane::bins]), one per `bin_px` from `bins_from`, on a grid of ticks
    /// fixed by the scale alone, each a share of the band (0 for an empty bin): the items in [BIN_PX] points of its
    /// time on the lane's [CountScale]. A bar at either end may lie past the group's extent. Empty unless the shape is
    /// [GroupShape::Histogram].
    pub bins: Range<usize>,
    /// Where the first bar starts along the axis, at or before the group's start.
    pub bins_from: f64,
    /// A bar's points along: [BIN_PX] to twice that, more only where one tick is longer.
    pub bin_px: f64,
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
    /// A state of a state track in force (TL-46): a band from its start to the next state's, the full band across.
    State {
        /// Several states start within one point here: the mark stands for them all, in no state's colour.
        mixed: bool,
    },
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
    /// ([eventfull_store::EventSummary::unread]). Drawn as any mark; its card says so ([Mark::checked]).
    pub unread: u32,
    /// Drawn as unknown, hatched across with "?" by its count: some items' flags unread on a track whose flags
    /// change what is drawn ([FlagTable::draws_flags]), so an error or a warning may hide in it.
    pub unknown: bool,
    /// The worst of them.
    pub severity: Severity,
    /// The colour category its flags hold ([FlagTable::with_category]), for an item alone.
    pub category: Option<u8>,
    /// What is drawn.
    pub glyph: Glyph,
    /// Where it is drawn across the lane, from and to: the lane's band, or its row's (TL-199); a group whose items lie
    /// in several rows spans from the first one's band to the last one's.
    pub band: (f64, f64),
    /// The row it is drawn in, its first for a group spanning rows; 0 in a lane of one row.
    pub row: u16,
}

/// How far a mark's items were read: what its card says of it. Its glyph and label show only unread flags that change
/// what is drawn ([Mark::unknown]).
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
    /// The text, in its lane's texts ([EventLane::text]).
    pub text: Text,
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

/// An event lane laid out. Laid out again into the same value ([layout_into]), it keeps its room: a warm frame
/// allocates nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventLane {
    /// The band items are drawn in across the lane, from and to.
    pub band: (f64, f64),
    /// Where a run kept in memory dropped the track's items, drawn as dropped, never as no items.
    pub dropped: Option<DroppedMark>,
    /// Where the track has holes, each drawn with its kind's look (TL-230): in order along the axis. A layout leaves it
    /// empty; [Self::mark_holes] fills it.
    pub holes: Vec<HoleMark>,
    /// What is left of the data a keep rule let go of, drawn under its holes. A layout leaves it empty; [Self::mark_gone] fills it.
    pub gone: GoneOverview,
    /// The glyphs: the normal pass in along order, then the errors' pass.
    pub marks: Vec<Mark>,
    /// Where the errors' pass starts in `marks`.
    pub errors_from: usize,
    /// The labels, drawn after every glyph: normal ones, then the errors' labels.
    pub labels: Vec<Label>,
    /// The blocks drawn coarse, in order: their times are on another PC and not here yet (TL-378). Empty for a lane over
    /// files of this PC.
    pub coarse: Vec<CoarseMark>,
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
    /// The lane's bins were not all built within their cache's budget ([BinCache::set_budget]): it drew the store's
    /// segments this time, and a later layout builds on (TL-94).
    pub bins_pending: bool,
    /// The track holds no item at all: its head says so ([crate::absence::Absence::NoEvents]). Laid out false; set by
    /// the caller that holds the track's reads.
    pub empty: bool,
    /// Its items may show elsewhere than their start, a packet at its presentation tick: its lane's [ItemTime]
    /// matters (TL-142). Laid out false; set by the caller that knows the track's decoder.
    pub moves: bool,
    /// The rows the lane is drawn in, in order across (TL-199); empty for a lane of one row.
    pub rows: Vec<RowMark>,
    /// Items the lane read overlap: one starts before an item before it ends. A host gives such a lane rows
    /// ([RowIndex::want]).
    pub overlaps: bool,
    /// The host's [RowIndex] has not walked the track yet: a later layout draws the lane in rows (TL-199). Laid out
    /// false; set by the caller that holds the index.
    pub rows_pending: bool,
    /// The histograms' bars, each group's at [GroupMark::bins].
    bins: Vec<f64>,
    /// The items of each of [Self::bins]; none for a bar that only shares its neighbours' items.
    bin_items: Vec<Range<u64>>,
    /// The labels' texts, each at [Label::text], and the texts they were chosen from.
    texts: Texts,
    /// What a layout fills anew, its room kept.
    scratch: Scratch,
}

impl EventLane {
    /// The text of `label`, a label of this lane; empty for one of another lane.
    pub fn text(&self, label: &Label) -> &str {
        self.texts.get(label.text)
    }

    /// Gives label `i` the text `text`; false, nothing changed, when the lane has no label `i`.
    pub fn set_text(&mut self, i: usize, text: &str) -> bool {
        let Some(l) = self.labels.get_mut(i) else { return false };
        l.text = self.texts.push(text);
        true
    }

    /// The head of `row`, a row of this lane: its key, or what a folded row holds; empty for a packed row.
    pub fn head(&self, row: &RowMark) -> &str {
        row.head.map_or("", |t| self.texts.get(t))
    }

    /// The row drawn at `across`; None outside every row, or in a lane of one row.
    pub fn row_at(&self, across: f64) -> Option<&RowMark> {
        self.rows.iter().find(|r| across >= r.across.0 && across < r.across.1)
    }

    /// Marks `holes`, the track's holes in order of start ([TimelineTrack::holes](eventfull_store::TimelineTrack::holes)),
    /// on the lane as `input` lays it out (TL-230).
    ///
    /// # Errors
    ///
    /// [EventLaneError::OtherClock] or [EventLaneError::OneWay] when the track's ticks don't place on the axis.
    pub fn mark_holes(&mut self, holes: &[Hole], input: &EventLaneInput<'_>) -> Result<(), EventLaneError> {
        let place = Place::new(input.axis, input.clock, input.map)?;
        crate::holes::marks_into(holes, input.axis, |t| place.x(Tick(t)), &mut self.holes);
        Ok(())
    }

    /// Lays out what is left of what the holes of `of`, a track of `store`, let go of ([GoneReads::lay]), for a lane `on` an axis
    /// through a map. Each mark is as high as a histogram's bar of the items it had, on `scale`. After [Self::mark_holes].
    #[expect(clippy::cast_precision_loss, reason = "a drawn height")]
    pub fn mark_gone(
        &mut self,
        (store, reads): (&Store, &mut GoneReads),
        of: (TrackId, &[Hole]),
        on: (&TimeAxis, &Clock, Option<LaneMap<'_>>),
        scale: CountScale,
    ) {
        reads.lay(store, of, on, &mut self.gone);
        for m in &mut self.gone.marks {
            m.level = level_of(m.count as f64 * BIN_PX / (m.along.1 - m.along.0).max(1.0), scale);
        }
        self.gone.tell(&mut self.holes);
        self.dropped = self.dropped.filter(|d| !says_dropped(&self.holes, *d));
    }

    /// Leaves out each label that reaches past `edge`, the live edge of the track's run, on a lane laid out by `input`
    /// (TL-330): the next item may still come under it. So a label appears once, when its room is known, and stays.
    ///
    /// # Errors
    ///
    /// As [Self::mark_holes].
    pub fn settle_labels(&mut self, edge: Tick, input: &EventLaneInput<'_>) -> Result<(), EventLaneError> {
        let place = Place::new(input.axis, input.clock, input.map)?;
        let edge = place.along(input.axis, edge);
        self.labels.retain(|l| l.inside || l.reach.1 <= edge);
        Ok(())
    }

    /// Marks `holes` on a state lane laid out by `input`, as [Self::mark_holes] does: a gap with no end yet up to
    /// [StateLaneInput::end].
    ///
    /// # Errors
    ///
    /// As [Self::mark_holes].
    pub fn mark_state_holes(&mut self, holes: &[Hole], input: &StateLaneInput<'_>) -> Result<(), EventLaneError> {
        let place = Place::new(input.axis, input.clock, input.map)?;
        crate::holes::marks_into(holes, input.axis, |t| place.x(Tick(t)), &mut self.holes);
        if let Some(end) = input.end {
            let edge = place.along(input.axis, end).clamp(0.0, input.axis.len_px());
            for m in self.holes.iter_mut().filter(|m| m.kind() == HoleKind::Gap && m.span.end().0 == i64::MAX) {
                m.along.1 = m.along.1.min(edge.max(m.along.0));
            }
        }
        Ok(())
    }

    /// The bars of `group`, a group of this lane; empty for one of another lane.
    pub fn bins(&self, group: &GroupMark) -> &[f64] {
        self.bins.get(group.bins.clone()).unwrap_or_default()
    }

    /// The items of each bar of the lane's histograms, by the bar's place in the lane ([GroupMark::bins]), in the lane's
    /// numbering; no items for a bar that only shares those of the bars beside it.
    pub(crate) fn bin_items(&self) -> &[Range<u64>] {
        &self.bin_items
    }

    /// Empties the lane for a layout `across_px` thick, keeping its room.
    fn clear(&mut self, across_px: f64) {
        self.band = band(across_px);
        self.dropped = None;
        self.holes.clear();
        self.gone.clear();
        self.marks.clear();
        self.errors_from = 0;
        self.labels.clear();
        self.coarse.clear();
        self.truncated_at = None;
        self.segments_read = 0;
        self.errors_past = 0;
        self.cells.clear();
        self.answered.clear();
        self.read.clear();
        self.bins_pending = false;
        self.moves = false;
        self.rows.clear();
        self.overlaps = false;
        self.rows_pending = false;
        self.bins.clear();
        self.bin_items.clear();
        self.texts.clear();
    }
}

/// A row of a lane in rows (TL-199).
#[derive(Debug, Clone, PartialEq)]
pub struct RowMark {
    /// Where it lies across the lane, from and to.
    pub across: (f64, f64),
    /// Where its items are drawn across.
    pub band: (f64, f64),
    /// The index's rows it draws: one, or the rows folded into the last row drawn.
    pub rows: Range<u16>,
    /// Its head's text, in the lane's texts ([EventLane::head]): the key of a keyed row, what a folded row holds;
    /// None for a packed row.
    pub head: Option<Text>,
}

impl RowMark {
    /// Whether it holds several of the index's rows folded.
    pub fn folded(&self) -> bool {
        self.rows.end - self.rows.start > 1
    }
}

/// What a layout fills anew and drops after, kept in the lane for its room; not part of what the lane is.
#[derive(Default)]
struct Scratch {
    /// The cells meeting the window, in order.
    cells: Vec<cells::Cell>,
    /// Blocks of the item tree still to look at while finding the cells.
    stack: Vec<cells::Block>,
    /// The segments read, of one layer, in its run's ordinals.
    read: Vec<Segment>,
    /// The segments read of every layer, in the lane's ordinals.
    joined: Vec<Segment>,
    /// Of them, the blocks of items whose times are on another PC and not here.
    coarse: Vec<Segment>,
    /// Room for a layer's bins while they are held to its cells.
    spare: Vec<Segment>,
    /// Each part of a layer meeting the window: its first ordinal in the lane and its cells.
    layer_cells: Vec<(u64, Range<usize>)>,
    /// A layer's cells in its run's ordinals, for its bins.
    run_cells: Vec<cells::Cell>,
    /// Of them, those the lane lays out, then the blocks past the read bound holding errors.
    leaves: Vec<Segment>,
    /// The cell of each leaf.
    cell_of: Vec<usize>,
    /// Where each cell's glyphs may start, then where what follows the last does.
    cell_starts: Vec<f64>,
    /// A state lane's value of the band laid out last, which the next merges into when equal.
    state_value: Vec<u8>,
    /// What laying out the marks of a row fills.
    rowing: Rowing,
}

/// What laying out the marks of one row fills anew ([mark_row]).
#[derive(Default)]
struct Rowing {
    /// The normal pass merged.
    normal: Vec<merge::Merged>,
    /// The errors' pass merged.
    errors: Vec<merge::Merged>,
    /// The cell of each mark of the row.
    mark_cells: Vec<usize>,
    /// The row's marks: its normal pass, then its errors.
    marks: Vec<Mark>,
    /// The errors of every row laid out so far, drawn after every row's normal marks.
    errors_all: Vec<Mark>,
    /// A histogram's counts per bar.
    counts: Vec<f64>,
    /// The labels' own.
    labels: labels::Scratch,
    /// Each leaf by its first row, its index and its last row, sorted.
    order: Vec<(u16, usize, u16)>,
    /// A row's leaves, its cells and the last row of each.
    leaves: Vec<Segment>,
    cell_of: Vec<usize>,
    last: Vec<u16>,
    /// A head's text as it is written.
    head: String,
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

/// The segments `leaves` as read spans, into `out`.
fn read_spans(leaves: &[Segment], along: &dyn Fn(i64) -> f64, out: &mut Vec<ReadSpan>) {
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
    /// The track's clock is not the axis' clock, and no map from it to the axis' clock was given.
    OtherClock,
    /// The map from the track's clock to the axis' is one-way: it may show one range of the axis twice.
    OneWay,
}

impl std::fmt::Display for EventLaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::OtherClock => write!(f, "the track's clock is not the axis' clock"),
            Self::OneWay => write!(f, "the map to the axis' clock is one-way"),
        }
    }
}

impl std::error::Error for EventLaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::OtherClock | Self::OneWay => None,
        }
    }
}

impl From<Unplaced> for EventLaneError {
    fn from(e: Unplaced) -> Self {
        match e {
            Unplaced::OtherClock => Self::OtherClock,
            Unplaced::OneWay => Self::OneWay,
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
    level_of(count as f64, scale)
}

/// [level] of a part of items too: under one item it is that of one.
#[expect(clippy::cast_precision_loss, reason = "a drawn height")]
fn level_of(count: f64, scale: CountScale) -> f64 {
    let share = count.max(1.0).log10() / (scale.full_count() as f64).log10();
    LEVEL_MIN + (1.0 - LEVEL_MIN) * share.clamp(0.0, 1.0)
}

/// Lays out the lane of the events track `reads` over `input.axis`, what a run kept in memory dropped marked.
pub fn layout(reads: &JoinedReads<'_>, input: &EventLaneInput<'_>) -> Result<EventLane, EventLaneError> {
    let mut lane = EventLane::default();
    layout_into(reads, input, None, &mut lane)?;
    Ok(lane)
}

/// Lays out the lane of the events track `reads` over `input.axis` into `lane`, as [layout] does, keeping its room.
///
/// Laid out again, a lane allocates nothing. Given the track's `bins`, a window of at least [BINS_FROM_ITEMS_PER_PX]
/// items a point is read from them, built where they are not kept; a warm frame over kept bins allocates nothing
/// either. Where the bins fail a store read the lane reads the store's segments, as without them. On an error the lane
/// is left empty.
pub fn layout_into(
    reads: &JoinedReads<'_>,
    input: &EventLaneInput<'_>,
    bins: Option<&mut BinCache>,
    lane: &mut EventLane,
) -> Result<(), EventLaneError> {
    let bins = bins.map_or(&mut [][..], core::slice::from_mut);
    layout_by(EventLayers::One(reads), input, (bins, merge::Rule::Glyphs), lane)
}

/// Lays out the lane of an events track over its `layers` into `lane`, as [layout_into] does for one run.
///
/// The lane shows the items each layer shows, numbered on from one layer to the next ([EventLayers]). A group never
/// crosses from one layer to the next.
///
/// `bins` holds a cache per layer, by its index in `layers`: a layer that shows only part of its run's items, or has
/// no cache, reads the store's segments.
pub fn layout_layers_into(
    layers: &[EventLayer<'_>],
    input: &EventLaneInput<'_>,
    bins: &mut [BinCache],
    lane: &mut EventLane,
) -> Result<(), EventLaneError> {
    layout_by(EventLayers::Many(layers), input, (bins, merge::Rule::Glyphs), lane)
}

/// Builds the bins [layout_layers_into] reads for this lane into `bins` and lays nothing out: whether their budget ran
/// out first ([BinCache::set_budget]).
///
/// It reads the store and writes `bins` alone, so a host may build the bins of many lanes on several threads, a lane
/// a thread, and then lay the lanes out in order from bins already built. What it builds is what the layout would
/// have built: the lanes laid out after it come out the same with or without it.
pub fn build_bins(layers: &[EventLayer<'_>], input: &EventLaneInput<'_>, bins: &mut [BinCache]) -> Result<bool, EventLaneError> {
    let mut lane = EventLane::default();
    layout_by(EventLayers::Many(layers), input, (bins, merge::Rule::Glyphs), &mut lane)?;
    Ok(lane.bins_pending)
}

/// Lays out the lane as [layout_layers_into] does, neighbours merged by `rule`: the glyph rule, or the row rule of a
/// packet lane (`crate::packets`).
pub(crate) fn layout_by(
    layers: EventLayers<'_, '_>,
    input: &EventLaneInput<'_>,
    (bins, rule): (&mut [BinCache], merge::Rule),
    lane: &mut EventLane,
) -> Result<(), EventLaneError> {
    lane.clear(input.across_px);
    let place = Place::new(input.axis, input.clock, input.map)?;
    layout_held(layers, (input, &place), (bins, rule), lane)?;
    lane.dropped = crate::dropped::mark_by(layers.dropped(), input.axis, |t| place.x(Tick(t)));
    Ok(())
}

/// The ticks of `px` points at `tpp` ticks a point, at least 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a window of ticks from a drawn scale, at least 1"
)]
fn ticks_of(px: f64, tpp: f64) -> u64 {
    (px * tpp).floor().max(1.0) as u64
}

/// Lays out the items `layers` hold into `lane`, cleared, neighbours merged by `rule`.
///
/// Each layer gives its own cells, so a group never crosses from one layer to the next, and its own segments, in
/// the lane's ordinals; from there the lane is laid out as one track's.
fn layout_held(
    layers: EventLayers<'_, '_>,
    (input, place): (&EventLaneInput<'_>, &Place<'_>),
    (bins, rule): (&mut [BinCache], merge::Rule),
    lane: &mut EventLane,
) -> Result<(), EventLaneError> {
    let axis = input.axis;
    let Some(Shown { lo, hi, per_tick }) = place.shown(axis, input.clock) else {
        return Ok(());
    };
    let Some(first) = layers.first_ordinal() else { return Ok(()) };
    let len = axis.len_px();
    // the ticks of a point: every rule of the merge and the bars is in ticks against it
    let tpp = axis.s_per_px() / per_tick;
    // the items starting in the window, and the one before it, whose glyph may reach in
    let leaf_window = ticks_of(AWAY_LEAF_PX, tpp);
    // and the items a bar in the window takes a share of, so a pan that brings their cell in changes no bar
    #[expect(clippy::cast_possible_truncation, reason = "a reach of ticks from a drawn scale, saturated")]
    let reach = (BAR_REACH_PX * tpp).ceil() as i64;
    // all four before the first that fails: over another PC each asks for what it lacks, and they come together
    let at = [lo.0, hi.0, lo.0.saturating_sub(reach), hi.0.saturating_add(reach)];
    let [at_lo, at_hi, before, after] = at.map(|t| layers.bounds(t, leaf_window));
    let (o_lo, o_hi) = (at_lo?.start, at_hi?.end);
    let near = (before?.start, after?.end);
    let from = near.0.min(if o_lo > first { o_lo - 1 } else { o_lo });
    let want = from..near.1.max(from + 1);
    let s = &mut lane.scratch;
    layer_cells(layers, &want, cells::Grid { tpp, rule }, s)?;
    let (Some(c0), Some(c1)) = (s.cells.first(), s.cells.last()) else {
        return Ok(());
    };
    let held = c0.ordinals.start..c1.ordinals.end;
    let along = |t: i64| place.along(axis, Tick(t));
    let window = ticks_of(1.0, tpp);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the budget from the lane's length"
    )]
    let budget = (len.max(1.0) * SEGMENTS_PER_PX_MAX).ceil() as usize + 2 * EDGE_SEGMENTS_MAX;
    #[expect(clippy::cast_precision_loss, reason = "items against a drawn length")]
    let dense = (o_hi - o_lo) as f64 >= BINS_FROM_ITEMS_PER_PX * len;
    let reading = Reading {
        clock: input.clock.key(),
        ticks: lo.0..hi.0,
        tpp,
        window,
        budget,
        dense,
        error: input.flags.masks().error,
    };
    let stopped = read_layers(layers, &reading, bins, s, &mut lane.bins_pending)?;
    let masks = input.flags.masks();
    lane.coarse.extend(s.coarse.iter().filter_map(|c| {
        let from = along(c.start());
        // an item whose place is not known may be shorter than a point
        let at = (from.max(0.0), along(c.end()).max(from + 1.0).min(len));
        (at.1 > at.0).then(|| CoarseMark {
            along: at,
            ordinals: c.ordinals(),
            severity: c.flags().map(|f| masks.severity(f)),
        })
    }));
    with_cells(s, &held, lo.0);
    let read = s.leaves.len();
    if let Some(stop) = &stopped {
        errors_after(layers, stop, (hi.0, input.flags.masks()), s)?;
    }
    let leaves_read = s.leaves.get(..read).unwrap_or_default();
    if input.explain {
        explained(&s.cells, leaves_read, &s.cell_of, &along, (&mut lane.cells, &mut lane.answered));
        read_spans(&s.leaves, &along, &mut lane.read);
    }
    lane.overlaps = overlapping(leaves_read);
    // labels from every glyph read, the next cell's first item as what comes after the last; then what the lane shows
    // where each cell's glyphs may start, from its first item (an error's diamond reaching before it), and where
    // what follows the last cell read does: no label of a cell reaches the next
    let next = cells::start_at(layers, held.end)?.map_or(f64::INFINITY, |t| along(t) - INSTANT_ERROR_HALF_PX);
    s.cell_starts.clear();
    s.cell_starts.extend(s.cells.iter().map(|c| along(c.first_start) - INSTANT_ERROR_HALF_PX));
    s.cell_starts.push(next);
    let at = Marking { input, along: &along, len, tpp, rule };
    let mut out = Out {
        marks: &mut lane.marks,
        bins: &mut lane.bins,
        bin_items: &mut lane.bin_items,
        texts: &mut lane.texts,
        labels: &mut lane.labels,
    };
    s.rowing.errors_all.clear();
    if let Some(rows) = input.rows.filter(|r| r.index.ready()) {
        lane.overlaps = true;
        rowed(rows, &at, (&s.leaves, &s.cell_of, read, &s.cell_starts), &mut s.rowing, (&mut out, &mut lane.rows));
    } else {
        let row = RowAt { grid: RowGrid { row_px: input.across_px }, row: 0 };
        mark_row(&at, &row, (&s.leaves, &s.cell_of, read, &[]), &s.cell_starts, &mut s.rowing, &mut out);
    }
    let normal = lane.marks.len();
    lane.marks.append(&mut s.rowing.errors_all);
    let shown = |m: &Mark| m.reach.1 >= 0.0 && m.reach.0 <= len;
    lane.errors_from = lane.marks.get(..normal).unwrap_or_default().iter().filter(|m| shown(m)).count();
    lane.marks.retain(shown);
    lane.truncated_at = stopped.map(|(_, st)| along(st.start()).clamp(0.0, len));
    lane.segments_read = s.leaves.len();
    lane.errors_past = s.leaves.len() - read;
    Ok(())
}

/// Whether items of `leaves`, in order of start, overlap: one starts before an item before it ends. An instant ending
/// where the next starts does not overlap it.
fn overlapping(leaves: &[Segment]) -> bool {
    let mut end = i64::MIN;
    for s in leaves {
        if s.start() < end {
            return true;
        }
        end = end.max(s.end());
    }
    false
}

/// How a lane's marks are laid out: the same for every row.
struct Marking<'i, 'a> {
    input: &'i EventLaneInput<'a>,
    /// Ticks along the axis, past the lane's edges too.
    along: &'i dyn Fn(i64) -> f64,
    /// The lane's length along.
    len: f64,
    /// The ticks of a point.
    tpp: f64,
    rule: merge::Rule,
}

/// What laying out marks fills in the lane.
struct Out<'l> {
    marks: &'l mut Vec<Mark>,
    bins: &'l mut Vec<f64>,
    bin_items: &'l mut Vec<Range<u64>>,
    texts: &'l mut Texts,
    labels: &'l mut Vec<Label>,
}

/// Rows of one thickness across a lane.
#[derive(Debug, Clone, Copy)]
struct RowGrid {
    row_px: f64,
}

impl RowGrid {
    /// Where row `r` lies across.
    fn across(self, r: u16) -> (f64, f64) {
        let o = f64::from(r) * self.row_px;
        (o, o + self.row_px)
    }

    /// Where row `r` draws its items across.
    fn band(self, r: u16) -> (f64, f64) {
        let (o, b) = (self.across(r).0, band(self.row_px));
        (o + b.0, o + b.1)
    }
}

/// The row a mark is laid out in.
#[derive(Debug, Clone, Copy)]
struct RowAt {
    grid: RowGrid,
    row: u16,
}

/// Lays out the marks and labels of one row: its `leaves` in order, `cell_of[i]` the cell of `leaves[i]`, the first
/// `read` of them read and the rest errors past the read bound, `last[i]` the last row of `leaves[i]` (empty when each
/// lies in this row alone). Its normal marks go onto `out.marks`, its errors onto `r.errors_all`, its labels onto
/// `out.labels`.
fn mark_row(
    at: &Marking<'_, '_>,
    row: &RowAt,
    (leaves, cell_of, read, last): (&[Segment], &[usize], usize, &[u16]),
    cell_starts: &[f64],
    r: &mut Rowing,
    out: &mut Out<'_>,
) {
    let input = at.input;
    merge::passes(leaves, cell_of, read, (at.tpp, input.flags.masks(), at.rule), (&mut r.normal, &mut r.errors));
    if let Some(shown_at) = input.shown_at {
        merge::show_at(&mut r.normal, shown_at);
        merge::show_at(&mut r.errors, shown_at);
    }
    r.marks.clear();
    for m in r.normal.iter().chain(&r.errors) {
        let to = last.get(m.leaves.clone()).and_then(|l| l.iter().max()).map_or(row.row, |&t| t.max(row.row));
        let band = (row.grid.band(row.row).0, row.grid.band(to).1);
        r.marks
            .push(merge::mark(m, (input.flags.category(m.flags), band, row.row), input, (at.along, at.len, at.tpp)));
    }
    let normal = r.normal.len();
    let (normal_marks, _) = r.marks.split_at_mut(normal);
    read::histograms(
        (normal_marks, &r.normal, leaves.get(..read).unwrap_or_default()),
        input.flags.masks(),
        (at.along, at.tpp),
        input.scale,
        (&mut r.counts, out.bins, out.bin_items),
    );
    if input.labels {
        r.mark_cells.clear();
        r.mark_cells.extend(r.normal.iter().chain(&r.errors).map(|m| m.cell));
        // a row's labels are placed as in a lane of the row's thickness, then moved to the row
        let row_input = EventLaneInput { across_px: row.grid.row_px, ..*input };
        let from = out.labels.len();
        labels::place(
            &r.marks,
            (normal, &r.mark_cells, cell_starts),
            (&row_input, band(row.grid.row_px)),
            &mut r.labels,
            (out.texts, out.labels),
        );
        let offset = row.grid.across(row.row).0;
        for l in out.labels.iter_mut().skip(from) {
            l.across0 += offset;
            l.across1 += offset;
        }
    }
    out.marks.extend(r.marks.drain(..normal));
    r.errors_all.append(&mut r.marks);
}

/// Lays out `leaves` in the rows of `rows` as [mark_row] does a row: each leaf in its row, a leaf of items in several
/// rows in its first, drawn across to its last; rows past the last drawn folded into it. The rows drawn go to `marks`.
fn rowed(
    rows: LaneRows<'_>,
    at: &Marking<'_, '_>,
    (leaves, cell_of, read, cell_starts): (&[Segment], &[usize], usize, &[f64]),
    r: &mut Rowing,
    (out, marks): (&mut Out<'_>, &mut Vec<RowMark>),
) {
    let index = rows.index;
    let shown = rows.shown().max(1);
    let last_row = shown - 1;
    let grid = RowGrid { row_px: at.input.across_px / f64::from(shown) };
    r.order.clear();
    for (i, seg) in leaves.iter().enumerate() {
        let (lo, hi) = match seg {
            Segment::Single { ordinal, .. } => {
                let row = index.row(*ordinal);
                (row, row)
            }
            _ => index.span(&seg.ordinals()),
        };
        r.order.push((lo.min(last_row), i, hi.min(last_row)));
    }
    r.order.sort_unstable();
    let order = std::mem::take(&mut r.order);
    let mut k = 0;
    while let Some(&(row, ..)) = order.get(k) {
        let n = order.get(k..).unwrap_or_default().iter().take_while(|o| o.0 == row).count();
        let mut leaves_of = std::mem::take(&mut r.leaves);
        let (mut cells_of, mut last) = (std::mem::take(&mut r.cell_of), std::mem::take(&mut r.last));
        leaves_of.clear();
        cells_of.clear();
        last.clear();
        let mut row_read = 0;
        for &(_, i, hi) in order.get(k..k + n).unwrap_or_default() {
            if let (Some(seg), Some(c)) = (leaves.get(i), cell_of.get(i)) {
                leaves_of.push(*seg);
                cells_of.push(*c);
                last.push(hi);
                row_read += usize::from(i < read);
            }
        }
        mark_row(at, &RowAt { grid, row }, (&leaves_of, &cells_of, row_read, &last), cell_starts, r, out);
        (r.leaves, r.cell_of, r.last) = (leaves_of, cells_of, last);
        k += n;
    }
    r.order = order;
    for row in 0..shown {
        let folded = row == last_row && shown < index.rows();
        let held = if folded { row..index.rows() } else { row..row + 1 };
        let head = row_head(index, &held, &mut r.head).then(|| out.texts.push(&r.head));
        marks.push(RowMark { across: grid.across(row), band: grid.band(row), rows: held, head });
    }
}

/// The head of a row holding the index's rows `held` into `out`, cleared: false for a packed row of its own. A keyed
/// row's head is its key; a folded row's says what it holds, the keys by name up to [FOLD_KEYS_LISTED_MAX] or the
/// rows' numbers and how many items last at once at most.
fn row_head(index: &RowIndex, held: &Range<u16>, out: &mut String) -> bool {
    use std::fmt::Write as _;
    out.clear();
    let n = held.end - held.start;
    if n <= 1 {
        if !index.keyed() {
            return false;
        }
        out.push_str(index.key(held.start).unwrap_or_default());
        return true;
    }
    let ok = if index.keyed() {
        let listed = usize::from(n).min(FOLD_KEYS_LISTED_MAX);
        for (i, k) in (held.start..held.end).take(listed).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(index.key(k).unwrap_or_default());
        }
        let more = usize::from(n) - listed;
        if more > 0 { write!(out, " and {more} more keys") } else { Ok(()) }
    } else {
        write!(out, "rows {} to {} of {}", held.start + 1, held.end, index.rows())
    };
    debug_assert!(ok.is_ok(), "writing to a String does not fail");
    true
}

/// The cells of each part of `layers` holding the lane's ordinals `want`, in order, into `s.cells`, and each part's
/// first ordinal and cells into `s.layer_cells`, both cleared, cut on `grid`.
fn layer_cells(layers: EventLayers<'_, '_>, want: &Range<u64>, grid: cells::Grid, s: &mut Scratch) -> Result<(), StoreError> {
    s.cells.clear();
    s.layer_cells.clear();
    for part in layers.parts() {
        let r = part.ordinals();
        if r.end <= want.start {
            continue;
        }
        if r.start >= want.end {
            break;
        }
        let at = s.cells.len();
        cells::cells(&part, want, grid, (&mut s.cells, &mut s.stack))?;
        if s.cells.len() > at {
            s.layer_cells.push((part.base, at..s.cells.len()));
        }
    }
    Ok(())
}

/// How a lane reads its layers' segments.
struct Reading {
    /// The track's clock.
    clock: ClockKey,
    /// The window's ticks.
    ticks: Range<i64>,
    /// The ticks of a point.
    tpp: f64,
    /// The ticks of a point, as a window of the store's segments.
    window: u64,
    /// The most segments the lane reads.
    budget: usize,
    /// Whether the window holds enough items a point to read bins.
    dense: bool,
    /// The bits of an error.
    error: u32,
}

/// The segments of each layer's cells (`s.layer_cells`) into `s.joined`, cleared, in the lane's ordinals and in
/// order, until the budget stops a layer: the index in `s.layer_cells` of the layer it stopped in, and the first
/// segment it left out. A layer with a cache in `bins` reads its bins where the window is dense, held to the items it
/// shows; the layers' caches spend one budget, each what the one before left. `pending` is set when a cache ran out of it.
fn read_layers(
    layers: EventLayers<'_, '_>,
    at: &Reading,
    bins: &mut [BinCache],
    s: &mut Scratch,
    pending: &mut bool,
) -> Result<Option<(usize, Segment)>, StoreError> {
    s.joined.clear();
    s.coarse.clear();
    let mut carry: Option<Option<u64>> = None;
    let mut parts = layers.parts();
    for (k, (base, cells)) in s.layer_cells.iter().enumerate() {
        let Some(part) = parts.find(|p| p.base == *base) else { break };
        let cells = s.cells.get(cells.clone()).unwrap_or_default();
        let (Some(c0), Some(c1)) = (cells.first(), cells.last()) else {
            continue;
        };
        let Some(range) = TickSpan::new(Tick(c0.first_start), Tick(c1.last_start.saturating_add(1))) else {
            continue;
        };
        // the bins and the segments number items as the run does
        s.run_cells.clear();
        s.run_cells.extend(cells.iter().map(|c| cells::Cell {
            ordinals: part.run(c.ordinals.start)..part.run(c.ordinals.end),
            ..c.clone()
        }));
        // an exact bin takes the times of nearly every chunk: over another PC the item tree answers
        let away = part.reads.may_be_away();
        let cached = match bins.get_mut(part.index).filter(|_| at.dense && !away && !part.is_cut()) {
            Some(cache) => {
                if let Some(left) = carry {
                    cache.set_budget(left);
                }
                #[expect(clippy::cast_possible_truncation, reason = "a reach in ticks from a drawn scale, saturated")]
                let reach = (BINS_REACH_PX * at.tpp) as i64;
                let cached = read::Cached {
                    clock: at.clock,
                    clip: at.ticks.start.saturating_sub(reach)..at.ticks.end.saturating_add(reach),
                    held: part.run(c0.ordinals.start),
                    window: at.window,
                    tpp: at.tpp,
                    error: at.error,
                };
                let built = read::cached(part.reads, (cache, &s.run_cells), range, &cached, (&mut s.read, &mut s.spare));
                carry = Some(cache.left());
                *pending |= matches!(built, Ok(false));
                built.unwrap_or(false)
            }
            None => false,
        };
        let stop = if cached {
            None
        } else {
            let windows = if away {
                (ticks_of(BIN_PX, at.tpp), ticks_of(AWAY_LEAF_PX, at.tpp))
            } else {
                (at.window, at.window)
            };
            let stop = read::lane(part.reads, range, windows, at.budget.saturating_sub(s.joined.len()), &mut s.read)?;
            if part.reads.run_reads().has_late() {
                // a segment of late items is cut on a grid of ticks: it may reach over a cell line
                let reaching = s.read.partition_point(|x| x.ordinals().start < part.run(c0.ordinals.start));
                read::held_to_cells(part.reads, &s.run_cells, (&mut s.read, reaching), &mut s.spare)?;
            }
            stop
        };
        for seg in s.read.drain(..) {
            // no other group is a bar wide: its times would have cut it ([JoinedReads::segments_by_leaf])
            let is_coarse = away && !part.reads.is_pruned() && (is_wide(&seg, at.tpp) || is_unplaced(&seg));
            if let Some(seg) = held_to_part(seg, &part)? {
                let seg = in_lane(seg, &part);
                if is_coarse {
                    s.coarse.push(seg);
                }
                s.joined.push(seg);
            }
        }
        if let Some(st) = stop {
            return Ok(Some((k, in_lane(st, &part))));
        }
    }
    Ok(None)
}

/// Whether `s` is several items a bar wide or more at `tpp` ticks a point.
fn is_wide(s: &Segment, tpp: f64) -> bool {
    !matches!(s, Segment::Single { .. }) && s.end().saturating_sub(s.start()) >= i64::try_from(ticks_of(BIN_PX, tpp)).unwrap_or(i64::MAX)
}

/// Whether `s` is one late item whose place among the run's items is not known yet ([JoinedReads::segments_by_leaf]).
fn is_unplaced(s: &Segment) -> bool {
    let o = s.ordinals();
    matches!(s, Segment::Group { count: 1, .. }) && o.end - o.start > 1
}

/// The segments of `s.joined` into `s.leaves`, each with its cell of `s.cells` in `s.cell_of`, both cleared: those
/// of items past the cells `held` are left out; those only reaching in from before them never merge, and are kept
/// where they reach tick `lo`.
fn with_cells(s: &mut Scratch, held: &Range<u64>, lo: i64) {
    s.leaves.clear();
    s.cell_of.clear();
    let mut c = 0;
    for seg in s.joined.drain(..) {
        let o = seg.ordinals();
        if o.start >= held.end {
            continue;
        }
        if o.end <= held.start {
            if seg.end() >= lo {
                s.leaves.push(seg);
                s.cell_of.push(merge::ALONE);
            }
            continue;
        }
        while s.cells.get(c).is_some_and(|x| x.ordinals.end <= o.start) {
            c += 1;
        }
        s.leaves.push(seg);
        s.cell_of.push(c);
    }
}

/// Past the budget's `stop`, the errors alone, in a cell of their own after the cells read, added to `s.leaves`: of
/// the layer stopped in and each layer after it that meets the window, up to tick `hi`.
fn errors_after(
    layers: EventLayers<'_, '_>,
    (k, stop): &(usize, Segment),
    (hi, masks): (i64, FlagMasks),
    s: &mut Scratch,
) -> Result<(), StoreError> {
    let mut from = stop.ordinals().start;
    for (base, _) in s.layer_cells.get(*k..).unwrap_or_default() {
        let Some(part) = layers.parts().find(|p| p.base == *base) else {
            break;
        };
        read::errors_past(&part, from, hi, masks, &mut s.leaves)?;
        from = part.ordinals().end;
    }
    s.cell_of.resize(s.leaves.len(), s.cells.len());
    Ok(())
}

/// Segment `seg` of layer `part`, its ordinals the run's, held to the items the part shows: None for one of items
/// before or past them, another layer's to show; one reaching over either end summed again from the store for its
/// items inside. Zoomed out, the store gives whole leaf blocks at the range's ends, and a part ends inside one where
/// its stretch ends, or where a live run's layer is held to the frame's edge.
///
/// # Errors
///
/// The store failed to sum the items inside.
fn held_to_part(seg: Segment, part: &Part<'_, '_>) -> Result<Option<Segment>, StoreError> {
    let o = seg.ordinals();
    let inside = o.start.max(part.own.start)..o.end.min(part.own.end);
    if inside.is_empty() {
        return Ok(None);
    }
    if inside == o {
        return Ok(Some(seg));
    }
    Ok(part.reads.node(inside.clone())?.map(|n| bins::Bin::of(inside, &n).segment()))
}

/// Segment `seg` of layer `part`, its ordinals the run's, with the lane's ordinals.
fn in_lane(seg: Segment, part: &Part<'_, '_>) -> Segment {
    match seg {
        Segment::Single { ordinal, start, end, flags } => Segment::Single { ordinal: part.lane(ordinal), start, end, flags },
        Segment::Group { first, past, count, start, end, flags, unread } => Segment::Group {
            first: part.lane(first),
            past: part.lane(past),
            count,
            start,
            end,
            flags,
            unread,
        },
        Segment::Entries { first, past, count, start, end, flags, unread } => Segment::Entries {
            first: part.lane(first),
            past: part.lane(past),
            count,
            start,
            end,
            flags,
            unread,
        },
    }
}

/// The cells' marks and the segments by the level that answered them, from what the lane read, into `marks` and
/// `answered`: `cell_of[i]` is `leaves[i]`'s cell.
fn explained(
    cells: &[cells::Cell],
    leaves: &[Segment],
    cell_of: &[usize],
    along: &dyn Fn(i64) -> f64,
    (marks, answered): (&mut Vec<CellMark>, &mut Vec<(Answered, usize)>),
) {
    marks.extend(cells.iter().map(|c| CellMark {
        along0: along(c.first_start),
        along1: along(c.last_start),
        items: c.ordinals.end - c.ordinals.start,
        finest: None,
    }));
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
}
