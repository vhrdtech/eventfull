//! A frame's draw list: the lanes a frame asks for, laid out in that frame on the UI thread (TL-181).
//!
//! [ListLayout] follows the store and keeps the track catalogue. Each frame takes in what the store changed, lays its
//! request out and draws the list: a lane holds what the store held as the frame began, on the window the frame draws.
//! The request carries the live edges the frame read, and every read of a run being written stops at its edge
//! ([Readers::pin]).
//!
//! A frame whose request is the one laid out last, with no change in the store and no bins to build, keeps its list:
//! a still frame lays nothing out, and a warm frame allocates nothing.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use web_time::Instant;

use egui::{Context, FontId};
use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::LaneTrack;
use eventfull_store::{Apart, Catalogue, ItemTimes, LayerPlace, Store, StoreError, Subscription, TrackFacts, TrackShape, Tracks};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, FloatSecs, Rounding, Tick, TickSpan};
use eventfull_view::card::GroupCard;
use eventfull_view::decode::{Decoders, Group, ItemLooks, LaneDecoder, LayerDecoders, Tooltip, listed_near};
use eventfull_view::events::{
    BinCache, CountScale, EventLane, EventLaneError, EventLaneInput, EventLayer, EventLayers, FlagTable, Focus, GroupGlyph, ItemTime,
    KeyOf, LaneRows, RowIndex, StateLaneInput,
};
use eventfull_view::heatmap::{AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelsShown};
use eventfull_view::icons::{IconKey, IconLane, IconLaneInput, IconSource, IconStates, IconTrack, LaneForm};
use eventfull_view::jump::{Neighbours, Step, StepClock};
use eventfull_view::packets::{LaneLook, PacketLane, PacketLaneInput, RowRule};
use eventfull_view::series::{
    AutoRange, Channels, CursorReadout, Digits, DigitsFrom, DisplayUnit, NumberWidth, RangeRule, SeriesBudget, SeriesLane, SeriesLaneInput,
    ValueAxisState,
};
use eventfull_view::status::StoreFacts;
use eventfull_view::tape::Tape;
use eventfull_view::unrecorded::UnrecordedMark;
use eventfull_view::{
    IdleMode, LaneDef, LaneEdges, LaneMap, LayoutOwned, NO_SPANS, Orientation, ROWS_SHOWN_DEFAULT, Spans, TimeAxis, ViewState, Viewport,
    Window, WindowError,
};

use super::applies::LaneKind;
use super::clips::{ClipAsk, ClipInput, ClipLane};
use super::convert::{self, ConvertAsk, Converted};
use super::glyphs::Glyphs;
use super::pictures::Pictured;
use super::quiet::Quiet;
use super::ranges::{RangeKey, share_ranges, share_shown};
use super::reads::{Edge, LaneError, Readers, Runs, StateReads};
use super::routes::Routes;
use super::settings::SnapAsk;
use super::tape::{self, TapeFinder};
use super::unrecorded::{UnrecordedScratch, unrecorded};
use crate::wake::Waker;
use rayon::iter::{IntoParallelRefMutIterator, ParallelIterator};

/// What one list may spend building bins from the store over all its lanes, in items walked (TL-94), and what each
/// lane whose bins are built on the pool before the list may (TL-181).
///
/// A lane whose bins are not built by then draws the store's segments, and the next list builds on.
pub const BIN_BUILD_COST_PER_LIST: u64 = 200_000;

/// One lane a frame asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LaneAsk {
    /// The track.
    pub track: LaneTrack,
    /// The lane body's thickness across the axis, in points.
    pub across_px: f32,
    /// Where its part starts across its lane's body, in points: after an icon row or the layers before it.
    pub at_px: f32,
    /// The value range it shares with the other asks of this key: an overlay lane's series of one value type, drawn
    /// as one lane of channels (TRK-18): the lane's host and which of its ranges. None follows its own track.
    pub range: Option<RangeKey>,
    /// The clock of its lane group when that clock has no map to the view's (TL-23): the lane is laid out on that
    /// clock's own axis. None is the view's axis.
    pub clock: Option<ClockKey>,
    /// How an events track draws: glyphs or packet rows (E14).
    pub look: LaneLook,
    /// How its glyph lane draws a merged group: a histogram, a block or hatched (TL-30).
    pub glyph: GroupGlyph,
    /// The count its groups and packet rows draw at full height (S31).
    pub scale: CountScale,
    /// Which way a heat-map lane's fixed axis runs across it (TL-270).
    pub direction: AxisDirection,
    /// Which of its levels a heat-map lane of a power or of levels shows (TL-294).
    pub levels: LevelsShown,
    /// How a growing series track's value range follows its samples.
    pub follow: RangeRule,
    /// Whether a series lane's value range follows the samples the window shows (TL-308).
    pub auto: AutoRange,
    /// Its value range keeps zero in its middle (TL-308).
    pub symmetric: bool,
    /// Where its packet rows merge (S8).
    pub rows: RowRule,
    /// Where its glyph lane draws an item alone: where it shows, or at its start (TL-142).
    pub time: ItemTime,
    /// The significant digits it writes values with, its readout one more (TL-45).
    pub digits: Digits,
    /// Where a series lane counts them: at its range's larger bound, or over its span (TL-45).
    pub digits_from: DigitsFrom,
    /// What a series lane writes at the cursor between two samples (TRK-2).
    pub readout: CursorReadout,
    /// How a series lane draws its channels (TL-292): Auto follows the host's look of the track, else its count.
    pub channels: Channels,
    /// How wide a series lane writes its numbers (TL-157).
    pub width: NumberWidth,
    /// How the lane draws its track: as its kind draws it, or as icons (TL-162).
    pub form: LaneForm,
    /// The thickness of its icon row in points, drawn before its body across the axis (TL-186): a lane drawn as icons
    /// and data; 0 for any other.
    pub icons_px: f32,
    /// The host handed frames for its track: the lane shows them as tiles (TL-38).
    pub pictures: bool,
    /// How many rows of overlapping items its event lane shows before the rest fold, and whether the fold is open
    /// (TL-199).
    pub fold: (u16, bool),
}

impl LaneAsk {
    /// The lane of `track` drawn as its entry of the layout `def` says, no size given yet; a power's or a level's heat
    /// map without a choice shows `levels`.
    pub(crate) fn of(track: LaneTrack, def: Option<&LaneDef>, levels: LevelsShown) -> Self {
        Self {
            track,
            across_px: 0.0,
            at_px: 0.0,
            range: None,
            clock: None,
            look: def.map_or(LaneLook::Auto, |d| d.look),
            glyph: def.map_or_else(GroupGlyph::default, |d| d.glyph),
            scale: def.map_or_else(CountScale::default, |d| d.scale),
            direction: def.map_or_else(AxisDirection::default, |d| d.fixed_axis),
            levels: def.and_then(LaneDef::levels).unwrap_or(levels),
            follow: def.map_or_else(RangeRule::default, |d| d.range),
            auto: def.map_or(AutoRange::Off, |d| d.auto_range),
            symmetric: def.is_some_and(|d| d.symmetric),
            rows: def.map_or(RowRule::Line, |d| d.rows),
            time: def.map_or(ItemTime::Shown, |d| d.time),
            digits: def.map_or(Digits::DEFAULT, LaneDef::digits),
            digits_from: def.map_or(DigitsFrom::Span, |d| d.digits_from),
            readout: def.map_or(CursorReadout::Held, |d| d.cursor_readout),
            channels: def.map_or(Channels::Auto, |d| d.channels),
            width: def.map_or(NumberWidth::Natural, |d| d.width),
            form: def.map_or(LaneForm::Auto, |d| d.form),
            icons_px: 0.0,
            pictures: false,
            fold: def.map_or((ROWS_SHOWN_DEFAULT, false), |d| (d.rows_shown_max(), d.rows_open)),
        }
    }
}

/// What a frame asks the layout to lay out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    /// The view's reference clock.
    pub clock: Clock,
    /// The view's window.
    pub window: Window,
    /// The idle stretches the view folds, and whether it folds them (TL-50): the lanes' axis is the window's.
    pub idle: (FoldingRef, IdleMode),
    /// Where the run starts on the view's clock: a lane group on a clock of its own has its first item there (TL-23).
    /// None puts it at the window's anchor.
    pub origin: Option<Tick>,
    /// Where the run ends on the view's clock, a live run's newest tick: a state track's last state runs to it (TL-46).
    /// None runs it to the window's end. A run being written without an edge in [Self::edges] shows up to it.
    pub end: Option<Tick>,
    /// The host gives its time now: a lane marks the ticks past its track's last stopped run as not recording with no
    /// end, held to the host's now as each frame paints (TL-277). Else it marks them up to [Self::end].
    pub to_now: bool,
    /// The live edge of each run being written that the lanes show, read when the frame was built
    /// ([Store::covered]): its tracks show nothing past it, whatever the store has gained since (TRK-2).
    pub edges: Vec<Edge>,
    /// The lanes' length along the axis, in points.
    pub along_px: f64,
    /// Pixels per point of the screen: a heat map's columns are a pixel wide.
    pub pixels_per_point: f32,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The cursor, for a series lane's value at it.
    pub cursor: Option<eventfull_time::Tick>,
    /// Whether event lanes lay out labels.
    pub labels: bool,
    /// The label font and its line height in points.
    pub font: (FontId, f64),
    /// The visible lanes, in paint order.
    pub lanes: Vec<LaneAsk>,
    /// The tracks of the folded groups on screen, for the state each group's light shows (TL-313).
    pub folded: Vec<LaneTrack>,
    /// The items under the pointer, to read for a tooltip.
    pub hover: Option<HoverAsk>,
    /// The series lane under the pointer and the tick of the view's clock there, for its channels' values in a
    /// tooltip (TL-131).
    pub pointed: Option<(LaneTrack, eventfull_time::Tick)>,
    /// The other tracks drawn in that lane, read at the same tick for the same card (TL-350).
    pub pointed_beside: Vec<LaneTrack>,
    /// What decodes the items of event lanes.
    pub decoders: DecodersRef,
    /// The selected item: its packet row is outlined and its card laid out.
    pub selected: Option<(LaneTrack, u64)>,
    /// The step along the lane under the pointer, for where its jump buttons go (TL-27).
    pub jump: Option<JumpAsk>,
    /// The point of an event lane under the pointer where no item is, for the items on both sides of it (TL-325).
    pub empty: Option<JumpAsk>,
    /// A selection to turn into another form (IX-2).
    pub convert: Option<ConvertAsk>,
    /// Items whose spans on their tracks' clocks a comment's anchors need, sorted (MRK-5).
    pub spans: Vec<ItemRef>,
    /// A tick the pointer gave the cursor and the track whose nearest sample or item it snaps to (TL-156).
    pub snap: Option<SnapAsk>,
    /// The clips of each visible lane on the view's clock, by track (TL-163).
    pub clips: Vec<ClipAsk>,
    /// The tracks the host handed frames for, sorted: a clip of one shows its pictures.
    pub framed: Vec<LaneTrack>,
    /// The series drawn for a sound source's clips, by source.
    pub waveforms: BTreeMap<TrackId, TrackId>,
    /// The most points a frame of the last few moved a time on screen, by pan or zoom, while follow scrolls; 0 at rest
    /// (TL-197). A series lane leaves its dots out when it moves them more than half their spacing.
    pub moved_px: f64,
    /// A lane shown as its hidden layer of one run instead of its merged one, by host (TRK-23).
    pub instead: Vec<(LaneTrack, RunId)>,
    /// The span of the view's clock a lane is computed over alone, by track (TL-363).
    pub computed: Vec<(LaneTrack, TickSpan)>,
}

/// The idle stretches a view folds, compared by identity: the view replaces them when they change
/// ([ViewState::folding](eventfull_view::ViewState::folding)).
#[derive(Debug, Clone, Default)]
pub(crate) struct FoldingRef(pub Arc<Spans>);

impl PartialEq for FoldingRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Decoders compared by identity: a request changes when they are replaced.
#[derive(Debug, Clone, Default)]
pub(crate) struct DecodersRef(pub Arc<Decoders>);

impl PartialEq for DecodersRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Items under the pointer: a mark of an event lane.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HoverAsk {
    /// The lane's track.
    pub track: LaneTrack,
    /// The mark's items.
    pub ordinals: core::ops::Range<u64>,
    /// One item picked alone: only its mark lights (TL-206). Else the beam over the mark's items.
    pub alone: bool,
    /// Where on a group the pointer is, in points from the lanes' start: its card lists the items there (TL-219). 0 on
    /// a lone item.
    pub along: f64,
}

impl HoverAsk {
    /// The mark of `track` holding `ordinals`, the pointer `along` the lane.
    pub fn new(track: LaneTrack, (ordinals, alone): (core::ops::Range<u64>, bool), along: f64) -> Self {
        // a lone item's card is the same wherever the pointer is on it
        let group = ordinals.end.saturating_sub(ordinals.start) > 1;
        Self { track, ordinals, alone, along: if group { along } else { 0.0 } }
    }

    /// Its item where the mark holds one alone.
    pub fn lone(&self) -> Option<u64> {
        (self.ordinals.end.checked_sub(self.ordinals.start) == Some(1)).then_some(self.ordinals.start)
    }

    /// What its lane draws in focus.
    pub fn focus(&self) -> Focus {
        Focus { alone: self.alone, ..Focus::beam(&self.ordinals) }
    }

    /// What its card is about: it stays the same while the pointer moves over one mark and while a group's newest items
    /// join it (TL-219).
    pub fn subject(&self) -> ItemsSubject {
        ItemsSubject {
            track: self.track,
            first: self.ordinals.start,
            group: self.ordinals.end.saturating_sub(self.ordinals.start) > 1,
        }
    }
}

/// The mark of an event lane that a card is about, by its first item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemsSubject {
    /// The lane's track.
    pub track: LaneTrack,
    /// The mark's first item.
    pub first: u64,
    /// The mark holds more items than that one.
    pub group: bool,
}

/// The items under the pointer, read.
#[derive(Debug, Default)]
pub(crate) struct Hovered {
    /// What was asked; none when nothing is under the pointer.
    pub ask: Option<HoverAsk>,
    /// Those of them listed: the ones nearest the pointer ([listed_near]).
    pub items: Vec<ItemTimes>,
    /// The item the pointer is over, or the last one before it.
    pub near: u64,
    /// Where each shows when its decoder says that is not its start: a packet's presentation tick (TL-142).
    pub shown: Vec<Option<Tick>>,
    /// Their decoded lines.
    pub tooltip: Tooltip,
    /// What a group holds of each kind; none for a lone item.
    pub group: Option<GroupCard>,
}

impl Hovered {
    /// What was read when it is about the mark that `now` names: the pointer may have moved over it and its group
    /// may have grown since.
    pub fn read_for(&self, now: Option<&HoverAsk>) -> Option<&HoverAsk> {
        self.ask.as_ref().filter(|a| now.is_some_and(|n| n.subject() == a.subject()))
    }
}

impl Request {
    /// The digits the lane of `track` writes its values with.
    pub(crate) fn digits_of(&self, track: LaneTrack) -> Digits {
        self.lanes.iter().find(|a| a.track == track).map_or(Digits::DEFAULT, |a| a.digits)
    }

    /// Those of the lane under the pointer.
    fn hover_digits(&self) -> Digits {
        self.hover.as_ref().map_or(Digits::DEFAULT, |h| self.digits_of(h.track))
    }

    /// Makes this `other`, keeping its room: a warm copy allocates nothing.
    fn copy_from(&mut self, other: &Self) {
        if self.clock != other.clock {
            self.clock.clone_from(&other.clock);
        }
        self.window = other.window;
        if self.idle != other.idle {
            self.idle.clone_from(&other.idle);
        }
        self.origin = other.origin;
        self.end = other.end;
        self.to_now = other.to_now;
        if self.edges != other.edges {
            self.edges.clone_from(&other.edges);
        }
        self.along_px = other.along_px;
        self.pixels_per_point = other.pixels_per_point;
        self.orientation = other.orientation;
        self.cursor = other.cursor;
        self.labels = other.labels;
        if self.font != other.font {
            self.font.clone_from(&other.font);
        }
        self.lanes.clone_from(&other.lanes);
        self.folded.clone_from(&other.folded);
        self.hover.clone_from(&other.hover);
        self.pointed = other.pointed;
        self.pointed_beside.clone_from(&other.pointed_beside);
        if self.decoders != other.decoders {
            self.decoders.clone_from(&other.decoders);
        }
        self.selected = other.selected;
        self.jump = other.jump;
        self.empty = other.empty;
        self.convert.clone_from(&other.convert);
        if self.spans != other.spans {
            self.spans.clone_from(&other.spans);
        }
        self.snap = other.snap;
        if self.clips != other.clips {
            self.clips.clone_from(&other.clips);
        }
        if self.framed != other.framed {
            self.framed.clone_from(&other.framed);
        }
        if self.waveforms != other.waveforms {
            self.waveforms.clone_from(&other.waveforms);
        }
        self.moved_px = other.moved_px;
        self.instead.clone_from(&other.instead);
        self.computed.clone_from(&other.computed);
    }
}

/// A lane body laid out, its room kept between frames.
#[derive(Debug, Default)]
pub(crate) enum LaneBody {
    /// Nothing laid out yet.
    #[default]
    Empty,
    /// An event lane.
    Events(Box<EventLane>),
    /// A series lane.
    Series(Box<SeriesLane>),
    /// A packet lane (E14).
    Packets(Box<PacketLane>),
    /// An icon lane (TL-162).
    Icons(Box<IconLane>),
    /// A picture lane, tiled each frame it is drawn from what the layout found (TL-38).
    Pictures(Box<Pictured>),
    /// An edit track's lane: what each clip shows (TL-163).
    Clips(Box<ClipLane>),
    /// A grid track's heat-map lane (TL-223).
    Heatmap(Box<HeatmapLane>),
    /// Why it could not be laid out.
    Failed(Arc<LaneError>),
}

/// What a track is, for its lane's head.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TrackWords {
    /// Its kind and item type: `packets · eventfull_core Packet`.
    pub kind: String,
    /// What its data is, in a few words: `48 kS/s · 2 ch · i16`.
    pub facts: String,
    /// Its items hold until the next: its lane draws states.
    pub states: bool,
    /// No icon says anything of its values: its lane draws them as its kind does, whatever its form.
    pub no_icon: bool,
}

/// The lanes of one request, laid out.
#[derive(Debug)]
pub(crate) struct DrawList {
    /// The tracks it was laid out from.
    pub tracks: Arc<Tracks>,
    /// Each track's body, kept for tracks out of view too until the catalogue drops them.
    pub lanes: BTreeMap<LaneTrack, LaneBody>,
    /// The icon row of each lane drawn as icons and data, its data in [Self::lanes] (TL-186): an icon lane, or why it
    /// failed.
    pub icon_rows: BTreeMap<LaneTrack, LaneBody>,
    /// The items under the pointer.
    pub hovered: Hovered,
    /// The window of each lane group on a clock of its own that the request asked for (TL-23).
    pub clocks: Vec<OwnClock>,
    /// A lane's bins were not all built within the list's budget: the next frame lays the request out again (TL-94).
    pub pending: bool,
    /// A lane's value range is on its way to a new one: the next frame lays the request out again (TL-340).
    pub easing: bool,
    /// How long it took to lay out.
    pub took: Duration,
    /// Of it, how long the lanes' bins took to build on the pool's threads.
    pub bins_took: Duration,
    /// How long each lane it laid out took, its reads included, in the request's order.
    pub lane_times: Vec<(LaneTrack, Duration)>,
    /// What each laid out track is in words, kept until the catalogue drops it.
    pub words: BTreeMap<LaneTrack, TrackWords>,
    /// The decoders the words were written with, whose icons they name.
    words_of: DecodersRef,
    /// What each laid out track's lane draws, which its menu's settings follow (TL-298); kept like [Self::words].
    pub lane_kinds: BTreeMap<LaneTrack, LaneKind>,
    /// Where the jumps of the lane the request named go (TL-27).
    pub jump: Option<Jump>,
    /// The items on both sides of the empty point the request named (TL-325).
    pub empty: Option<Jump>,
    /// The selection the request asked to convert, converted (IX-2).
    pub converted: Option<Converted>,
    /// The spans of the items the request named, in its order: none for an item that did not read (MRK-5).
    pub spans: Vec<(ItemRef, Option<TickSpan>)>,
    /// The snap the request asked for and where it goes: the nearest sample or item, none where the track has none
    /// on the view's clock (TL-156).
    pub snapped: Option<(SnapAsk, Option<Tick>)>,
    /// What the store says of each lane's track the request asked for, for its light (TL-243).
    pub statuses: BTreeMap<LaneTrack, StoreFacts>,
    /// The stretches of each lane on the view's clock that no run of its track recorded, within the project's
    /// tape (TL-277, TL-311); none for a lane without.
    pub unrecorded: BTreeMap<LaneTrack, Vec<UnrecordedMark>>,
    /// What the runs of a lane recorded and the stretches between, kept so a warm frame allocates nothing (TL-277).
    unrecorded_scratch: UnrecordedScratch,
    /// The project's tape on the view's clock and where its last known end lies along the axis (TL-311).
    pub tape: Option<(Tape, f64)>,
}

/// The lane whose jumps a frame asks for and what they count from (TL-27, TL-297).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct JumpAsk {
    /// The lane's track.
    pub track: LaneTrack,
    /// The tick of the view's clock they count from.
    pub from: Tick,
    /// The seconds the window shows, by their bits: how near two items draw as one.
    pub span_bits: u64,
}

impl JumpAsk {
    /// For the jumps of `track` as `view` stands.
    ///
    /// # Errors
    ///
    /// A window whose ticks do not form.
    pub fn of(track: LaneTrack, view: &ViewState) -> Result<Self, WindowError> {
        Ok(Self {
            track,
            from: view.step_from()?,
            span_bits: view.window().span().get().to_bits(),
        })
    }
}

/// Where the jumps of a lane go (TL-27), as the layout read them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Jump {
    /// What they were asked for.
    pub ask: JumpAsk,
    /// The ticks they go to, or why the track did not read.
    pub ends: Result<Neighbours, String>,
}

/// A lane group's clock without a map to the view's, and the window its lanes were laid out over (TL-23).
#[derive(Debug, Clone)]
pub(crate) struct OwnClock {
    /// The clock.
    pub clock: Clock,
    /// Its window: the view's span and offset in seconds, from the group's own origin.
    pub window: Window,
}

impl DrawList {
    /// The body of track `track`'s first lane: its merged lane where shown, else its first project's own (TRK-21).
    pub(crate) fn track_body(&self, track: TrackId) -> Option<&LaneBody> {
        self.lanes.range(LaneTrack::of(track)..).next().filter(|(l, _)| l.track == track).map(|(_, b)| b)
    }

    pub(crate) fn new(tracks: Arc<Tracks>) -> Self {
        Self {
            tracks,
            lanes: BTreeMap::new(),
            icon_rows: BTreeMap::new(),
            hovered: Hovered::default(),
            clocks: Vec::new(),
            pending: false,
            easing: false,
            took: Duration::ZERO,
            bins_took: Duration::ZERO,
            lane_times: Vec::new(),
            words: BTreeMap::new(),
            words_of: DecodersRef::default(),
            lane_kinds: BTreeMap::new(),
            jump: None,
            empty: None,
            converted: None,
            spans: Vec::new(),
            snapped: None,
            statuses: BTreeMap::new(),
            unrecorded: BTreeMap::new(),
            unrecorded_scratch: (Vec::new(), Vec::new()),
            tape: None,
        }
    }
}

self_cell::self_cell!(
    /// The runs opened while their files stay as they are, and the reads kept over them.
    struct Epoch {
        owner: Runs,
        #[not_covariant]
        dependent: Readers,
    }
);

/// The runs `tracks` name, opened, with no read yet; `pinned` names a hidden layer's run a lane peeks at (TRK-23).
fn open(store: &Store, tracks: &Tracks, pinned: &BTreeSet<RunId>) -> Epoch {
    Epoch::new(Runs::open(store, tracks, pinned), |runs| Readers::new(runs))
}

/// The layout of a timeline's draw lists, kept across frames.
pub(crate) struct ListLayout {
    ctx: Context,
    /// Asks the window drawn in for a repaint when the store changes.
    waker: Waker,
    sub: Subscription,
    /// The store raised a change since [Self::follow] last looked.
    changed: Arc<AtomicBool>,
    /// How many times [Self::follow] took in a change.
    changes: u64,
    catalogue: Catalogue,
    epoch: Epoch,
    /// The runs of a hidden layer a lane peeks at (TRK-23), opened alongside the catalogue's own: a lane's own ask
    /// is never one of these.
    pinned: BTreeSet<RunId>,
    /// [Self::pinned] changed since the epoch's runs were last opened.
    pins_changed: bool,
    /// The request laid out last.
    laid: Option<Request>,
    /// The store changed since the last list was laid out.
    stale: bool,
    /// The axis of the last request, kept for its room.
    axis: Option<TimeAxis>,
    /// Each events lane's bins, a cache per layer, kept across epochs: a cache sees new and dropped items itself.
    bins: BTreeMap<LaneTrack, LayerBins>,
    /// Label glyph widths, measured once each.
    glyphs: Glyphs,
    /// The shared value ranges of the request, by key, kept for their room.
    ranges: Vec<(RangeKey, ValueAxisState)>,
    /// The lane groups on clocks of their own, kept across epochs: each keeps its origin once found.
    own: Vec<OwnAxis>,
    /// The maps from the lanes' clocks to the view's (TL-23).
    routes: Routes,
    /// Where no track has data, for the view to fold (TL-50).
    quiet: Quiet,
    /// Where the project starts and ends (TL-311).
    tape: TapeFinder,
    /// What a list may spend building bins.
    bin_build_cost: u64,
    /// What a series lane may read per point.
    series_budget: SeriesBudget,
    /// Called before and after each list laid out.
    around: Option<super::AroundLayout>,
    /// Lists laid out so far.
    lists: u64,
    /// The origin of the caches' time.
    started: Instant,
}

impl ListLayout {
    /// The layout over `store`; a change in the store asks `ctx` for a repaint.
    pub(crate) fn new(store: &Store, ctx: &Context, options: super::TimelineOptions) -> Self {
        let sub = store.subscribe();
        let changed = Arc::new(AtomicBool::new(true));
        let waker = Waker::default();
        waker.aim(ctx);
        let (raised, woken) = (Arc::clone(&changed), waker.clone());
        sub.on_change(move || {
            raised.store(true, Ordering::Release);
            woken.wake();
        });
        let catalogue = Catalogue::new();
        let pinned = BTreeSet::new();
        let epoch = open(store, catalogue.tracks(), &pinned);
        Self {
            ctx: ctx.clone(),
            waker,
            sub,
            changed,
            changes: 0,
            catalogue,
            epoch,
            pinned,
            pins_changed: false,
            laid: None,
            stale: true,
            axis: None,
            bins: BTreeMap::new(),
            glyphs: Glyphs::new(),
            ranges: Vec::new(),
            own: Vec::new(),
            routes: Routes::default(),
            quiet: Quiet::default(),
            tape: TapeFinder::default(),
            bin_build_cost: options.bin_build_cost,
            series_budget: options.series_budget,
            around: options.around_layout,
            lists: 0,
            started: Instant::now(),
        }
    }

    /// Lays out in `ctx` from the next frame on, its glyphs measured again; a change in the store asks it for a repaint.
    pub(crate) fn moved(&mut self, ctx: &Context) {
        self.drawn_in(ctx);
        self.ctx = ctx.clone();
        self.glyphs = Glyphs::new();
        self.laid = None;
        self.stale = true;
    }

    /// Says the frame drawn now is in the window of `ctx`, the one a change in the store wakes.
    pub(crate) fn drawn_in(&self, ctx: &Context) {
        self.waker.aim(ctx);
    }

    /// Keeps the layers of each project in `apart` apart from the next look on: each such project's tracks get lanes of
    /// their own (TRK-21).
    pub(crate) fn keep_apart(&mut self, apart: &Apart) {
        if self.catalogue.set_apart(apart) {
            self.changed.store(true, Ordering::Release);
        }
    }

    /// Opens the runs of `pinned` alongside the catalogue's own: a hidden layer a lane peeks at (TRK-23).
    pub(crate) fn set_pinned(&mut self, pinned: &BTreeSet<RunId>) {
        if self.pinned != *pinned {
            self.pinned.clone_from(pinned);
            self.pins_changed = true;
            self.changed.store(true, Ordering::Release);
        }
    }

    /// Takes in what the store changed since the last look: new items and samples of the runs being written, the
    /// catalogue's tracks, and the runs opened anew when their files or the puts moved. `list` takes the tracks.
    pub(crate) fn follow(&mut self, store: &Store, list: &mut DrawList) {
        if self.changed.swap(false, Ordering::AcqRel) {
            self.stale = true;
            self.changes += 1;
            let changes = self.sub.take();
            self.epoch.with_dependent_mut(|_, readers| readers.changed(store));
            // a failed snapshot leaves the catalogue as it was; the next change tries again
            let moved = self.catalogue.refresh(store, &changes).unwrap_or(false);
            self.tape.changed(moved, &changes);
            if moved || self.epoch.borrow_owner().touched(&changes) || self.pins_changed {
                // what the epoch read is let go before the runs are opened again
                self.epoch = Epoch::new(Runs::default(), |runs| Readers::new(runs));
                self.epoch = open(store, self.catalogue.tracks(), &self.pinned);
                self.pins_changed = false;
                self.quiet.changed();
            }
        }
        let tracks = self.catalogue.tracks();
        if !Arc::ptr_eq(&list.tracks, tracks) {
            list.tracks = Arc::clone(tracks);
            list.lanes.retain(|t, _| tracks.get(*t).is_some());
            list.icon_rows.retain(|t, _| tracks.get(*t).is_some());
            list.words.retain(|t, _| tracks.get(*t).is_some());
            list.lane_kinds.retain(|t, _| tracks.get(*t).is_some());
            self.bins.retain(|t, _| tracks.get(*t).is_some());
        }
    }

    /// How many changes of the store were taken in: what was read at another count may be old.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Where no track of the catalogue has data on the view's clock `to` (TL-50), found again only after a change of
    /// the store's timeline or of `to`.
    pub(crate) fn quiet(&mut self, to: ClockKey) -> &Arc<Spans> {
        self.quiet.spans((self.epoch.borrow_owner(), self.catalogue.tracks()), &mut self.routes, to)
    }

    /// The stretches where a lane of `picked`, else a lane `layout` shows, has data (TL-359), and where any one of
    /// them starts and ends, on the clock [Self::quiet] was last asked for; `run`, the frame's, where nothing of the shown
    /// lanes is known.
    pub(crate) fn stretches(
        &mut self,
        layout: &LayoutOwned,
        picked: &[LaneTrack],
        run: Option<TickSpan>,
    ) -> (&Arc<Spans>, &Arc<LaneEdges>) {
        self.quiet.stretches(self.catalogue.tracks(), layout, (picked, run))
    }

    /// The whole span of the data on the clock [Self::quiet] was last asked for (TL-139), what is being written reaching
    /// to the end of `run`, the frame's; `run` itself where the data's extent is not known.
    pub(crate) fn data(&self, run: Option<TickSpan>) -> Option<TickSpan> {
        self.quiet.data(run).or(run)
    }

    /// Lays `r` out into `list`, as of the store now; false when `list` already answers it: the request is the one
    /// laid out last, the store has not changed since, no bins are left to build and no value range is on its way.
    /// `ease` is the wall time gone since the last frame and how long a value range moves (TL-340).
    pub(crate) fn lay_out(&mut self, store: &Store, r: &Request, ease: (Duration, Duration), list: &mut DrawList) -> bool {
        // the frame read its edges after the last look: a writer on another thread may have moved the store since
        self.follow(store, list);
        if !self.stale && !list.pending && !list.easing && self.laid.as_ref() == Some(r) {
            return false;
        }
        let started = Instant::now();
        if !self.stale && !list.pending && !list.easing && self.only_hover_moved(r) {
            self.read_hovered(store, r, list);
            list.took = started.elapsed();
            return true;
        }
        if let Some(around) = self.around {
            (around.before)();
        }
        self.lists += 1;
        let Self { ctx, epoch, axis, bins, glyphs, ranges, own, routes, tape, .. } = self;
        let lanes = Lanes {
            list: self.lists,
            axis,
            bins,
            glyphs,
            ranges,
            own,
            routes,
            tape,
            budget: self.bin_build_cost,
            series: self.series_budget,
            now: self.started.elapsed(),
            ease,
        };
        epoch.with_dependent_mut(|_, readers| lay_out(store, ctx, readers, lanes, r, list));
        list.took = started.elapsed();
        match &mut self.laid {
            Some(laid) => laid.copy_from(r),
            None => self.laid = Some(r.clone()),
        }
        self.stale = false;
        if let Some(around) = self.around {
            (around.after)();
        }
        true
    }

    /// Whether `r` asks for what was laid out last but for the items under the pointer, or beside it where none is. It
    /// leaves the request laid out last asking for those of `r`.
    fn only_hover_moved(&mut self, r: &Request) -> bool {
        let Some(laid) = &mut self.laid else { return false };
        laid.hover.clone_from(&r.hover);
        laid.empty = r.empty;
        laid == r
    }

    /// Reads the items under or beside the pointer that `r` names into `list`, whose lanes stay as they are (TL-219).
    fn read_hovered(&mut self, store: &Store, r: &Request, list: &mut DrawList) {
        let Self { epoch, axis, own, routes, .. } = self;
        let Some(axis) = axis.as_ref() else { return };
        let tracks = &Arc::clone(&list.tracks);
        let at = hover_tick(r, (axis, own), &list.clocks);
        epoch.with_dependent_mut(|_, readers| {
            hover(store, (readers, tracks), (r, r.hover_digits()), (r.hover.as_ref(), at), &mut list.hovered);
            list.empty = jump(store, (readers, tracks), (r, &list.clocks), routes, r.empty);
        });
    }

    /// Reads the items `ordinals` of `track` with their decoded lines as `r` decodes them,
    /// [TOOLTIP_ITEMS_MAX](eventfull_view::decode::TOOLTIP_ITEMS_MAX) at most from the first, values with `digits`; none
    /// when they do not read.
    pub(crate) fn items(
        &mut self,
        store: &Store,
        (r, tracks): (&Request, &Tracks),
        (track, ordinals, digits): (LaneTrack, core::ops::Range<u64>, Digits),
    ) -> Hovered {
        let mut out = Hovered::default();
        let ask = HoverAsk::new(track, (ordinals, false), 0.0);
        self.epoch
            .with_dependent_mut(|_, readers| hover(store, (readers, tracks), (r, digits), (Some(&ask), None), &mut out));
        out
    }
}

/// What every lane of a request is laid out with.
struct Common<'a> {
    /// The view's axis.
    main: &'a TimeAxis,
    /// The catalogue's tracks: an icon lane binds its renderer's inputs among them.
    tracks: &'a Tracks,
    r: &'a Request,
    width: &'a dyn Fn(&str) -> f64,
    flags: &'a FlagTable,
    value: &'a ValueAxisState,
    /// What a series lane may read per point.
    series: SeriesBudget,
}

/// What is kept for laying lanes out, across requests.
struct Lanes<'a> {
    /// The list's number among those laid out.
    list: u64,
    axis: &'a mut Option<TimeAxis>,
    bins: &'a mut BTreeMap<LaneTrack, LayerBins>,
    glyphs: &'a mut Glyphs,
    ranges: &'a mut Vec<(RangeKey, ValueAxisState)>,
    own: &'a mut Vec<OwnAxis>,
    routes: &'a mut Routes,
    tape: &'a mut TapeFinder,
    /// What the list may spend building bins.
    budget: u64,
    /// What a series lane may read per point.
    series: SeriesBudget,
    /// Time since the layout began.
    now: Duration,
    /// The wall time gone since the last frame, and how long a value range moves.
    ease: (Duration, Duration),
}

/// Lays out every lane `r` asks for into `list`.
fn lay_out(store: &Store, ctx: &Context, readers: &mut Readers, lanes: Lanes<'_>, r: &Request, list: &mut DrawList) {
    let Lanes {
        list: number,
        axis,
        bins,
        glyphs,
        ranges,
        own,
        routes,
        tape,
        budget,
        series,
        now,
        ease,
    } = lanes;
    let tracks = &Arc::clone(&list.tracks);
    list.pending = false;
    list.easing = false;
    list.jump = None;
    readers.pin(&r.edges, r.end, r.clock.key());
    readers.follow(r.lanes.iter().map(|a| (a.track, a.follow)));
    convert::convert(store, (readers, tracks), (r.convert.as_ref(), r.clock.key()), &mut list.converted);
    convert::item_spans(store, (readers, tracks), &r.spans, &mut list.spans);
    for b in bins.values_mut() {
        b.caches.iter_mut().for_each(|c| c.set_now(now));
    }
    let Some(vp) = Viewport::new(r.along_px) else { return };
    let renewed = match axis {
        Some(a) => a.renew(&r.clock, r.window, vp, &r.idle.0.0, r.idle.1).is_ok(),
        None => TimeAxis::new(&r.clock, r.window, vp, &r.idle.0.0, r.idle.1).map(|a| *axis = Some(a)).is_ok(),
    };
    let Some(axis) = axis.as_ref().filter(|_| renewed) else { return };
    own_axes(store, readers, (tracks, r, vp), own, &mut list.clocks);
    glyphs.use_font(ctx, &r.font.0);
    let glyphs = RefCell::new(glyphs);
    let width = |text: &str| Glyphs::text(&glyphs, ctx, text);
    share_ranges(store, readers, tracks, &r.lanes, ranges);
    let mut budget = budget;
    let common = Common {
        main: axis,
        tracks,
        r,
        width: &width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
        series,
    };
    list.lane_times.clear();
    let started = Instant::now();
    // what the lanes' own builds spent is not spent again by the list
    budget = budget.saturating_sub(build_bins(store, readers, (&common, own, routes), (bins, budget, number)));
    list.bins_took = started.elapsed();
    share_shown(&r.lanes, ranges, |ask, shown| {
        let Some(facts) = tracks.get(ask.track).filter(|f| matches!(f.kind, TrackShape::Series { .. })) else {
            return;
        };
        let on = match ask.clock {
            None => Some(axis),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()),
        };
        let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
        let map = routes.get(tracks.clock_graph(), facts.clock, to).map_err(LaneError::Route);
        let body = list.lanes.entry(ask.track).or_default();
        // a lane that fails adds nothing here; the loop below shows why
        let laid = on.map(|on| {
            let lane = (facts, f64::from(ask.across_px), None);
            lay_out_lane(store, readers, (&common, on, map), (lane, ask), (&mut *body, &mut *bins, &mut budget))
        });
        if let (Some(Ok(())), LaneBody::Series(lane)) = (laid, &*body) {
            shown.merge(lane.shown());
        }
    });
    if list.words_of != r.decoders {
        list.words.clear();
        list.words_of = r.decoders.clone();
    }
    for ask in &r.lanes {
        let Some(facts) = tracks.get(ask.track) else { continue };
        name_lane(store, readers, facts, &r.decoders.0, list);
        let started = Instant::now();
        let body = list.lanes.entry(ask.track).or_default();
        let value = ask.range.and_then(|k| ranges.iter().find(|(r, _)| *r == k)).map(|(_, v)| v);
        let lane = (facts, f64::from(ask.across_px), value);
        let on = match ask.clock {
            None => Ok(axis),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()).ok_or(LaneError::NoClock),
        };
        // a lane of the view's group on another clock is drawn through its route to the view's clock
        let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
        if ask.icons_px > 0.0 {
            let row = list.icon_rows.entry(ask.track).or_default();
            // without the lane's clock the data row shows why; the icon row stays empty
            match on {
                Ok(on) => {
                    if let Err(e) = lay_out_icon_row(store, readers, (&common, on), (facts, f64::from(ask.icons_px), value), row) {
                        *row = LaneBody::Failed(Arc::new(e));
                    }
                }
                Err(_) => *row = LaneBody::Empty,
            }
        } else {
            list.icon_rows.remove(&ask.track);
        }
        let map = routes.get(tracks.clock_graph(), facts.clock, to).map_err(LaneError::Route);
        let laid = on.and_then(|on| lay_out_lane(store, readers, (&common, on, map), (lane, ask), (body, &mut *bins, &mut budget)));
        list.lane_times.push((ask.track, started.elapsed()));
        if let Err(e) = laid {
            *body = LaneBody::Failed(Arc::new(e));
        }
        list.easing |= ease_range(body, (ask, value), ease);
        list.pending |= match body {
            LaneBody::Events(l) => l.bins_pending || l.rows_pending,
            LaneBody::Packets(l) => l.events().bins_pending,
            LaneBody::Heatmap(l) => l.pending,
            LaneBody::Series(_)
            | LaneBody::Icons(_)
            | LaneBody::Pictures(_)
            | LaneBody::Clips(_)
            | LaneBody::Empty
            | LaneBody::Failed(_) => false,
        };
    }
    statuses(store, (readers, tracks), r, &mut list.statuses);
    let found = tape.find(store, (readers, tracks), routes, r.clock.key());
    list.tape = tape::laid(found, axis, &r.clock);
    let scratch = &mut list.unrecorded_scratch;
    unrecorded((readers, tracks, &list.statuses), (r, axis, found), routes, (&mut list.unrecorded, scratch));
    let at = hover_tick(r, (axis, own), &list.clocks);
    hover(store, (readers, tracks), (r, r.hover_digits()), (r.hover.as_ref(), at), &mut list.hovered);
    list.jump = jump(store, (readers, tracks), (r, &list.clocks), routes, r.jump);
    list.empty = jump(store, (readers, tracks), (r, &list.clocks), routes, r.empty);
    list.snapped = r.snap.map(|ask| (ask, snap(store, (readers, tracks), &r.clock, ask)));
}

/// Says in `list` what the track of `facts` is, once for each track and set of `decoders`.
fn name_lane(store: &Store, readers: &mut Readers, facts: &TrackFacts, decoders: &Decoders, list: &mut DrawList) {
    let lane = facts.lane();
    if !list.words.contains_key(&lane)
        && let Ok(d) = readers.described(store, facts.run)
        && let Some(def) = d.track_by_id(facts.id)
    {
        let clock = d.clocks.values().find(|k| k.key() == facts.clock);
        let words = TrackWords {
            kind: format!(
                "{} · {}",
                eventfull_view::inspect::words::kind_name(def),
                eventfull_view::inspect::words::item_type_name(def)
            ),
            facts: eventfull_view::inspect::words::facts_line(def, clock),
            states: def.repeat.state().is_some(),
            no_icon: !icons_fit(decoders, facts, IconTrack::of_def(def)),
        };
        list.words.insert(lane, words);
        let items = match def.repeat.state() {
            _ if eventfull_view::clips::is_clip_track(def) => LaneKind::Clips,
            Some(_) => LaneKind::States,
            None => LaneKind::Events,
        };
        list.lane_kinds.insert(lane, LaneKind::of(facts, items));
    }
}

/// Moves the value range of `ask`'s lane, if it draws a series, on to the one laid out, the shared `value` where it has
/// one (TL-340); whether it is still on its way.
fn ease_range(body: &mut LaneBody, (ask, value): (&LaneAsk, Option<&ValueAxisState>), (dt, length): (Duration, Duration)) -> bool {
    let LaneBody::Series(lane) = body else { return false };
    // a range a person holds follows their hand
    let held = matches!(ask.follow, RangeRule::Bounds(_));
    lane.ease_range(value.and_then(|v| v.fitted.as_ref()), (dt, if held { Duration::ZERO } else { length }));
    lane.easing()
}

/// Fills `out` with what `store` says of the track of each lane `r` asks for and of those in its folded groups (TL-243,
/// TL-313). A warm frame allocates nothing: entries are replaced in place, and lanes without a light take none.
fn statuses(store: &Store, (readers, tracks): (&mut Readers, &Tracks), r: &Request, out: &mut BTreeMap<LaneTrack, StoreFacts>) {
    out.retain(|t, _| r.lanes.iter().any(|a| a.track == *t) || r.folded.contains(t));
    let unsaved = if store.has_unsaved() {
        store.unsaved_tracks()
    } else {
        BTreeMap::new()
    };
    for t in r.lanes.iter().map(|a| a.track).chain(r.folded.iter().copied()) {
        let Some(facts) = tracks.get(t) else { continue };
        let f = readers.store_facts(store, tracks, facts, unsaved.contains_key(&facts.id));
        if f == StoreFacts::default() {
            out.remove(&t);
        } else {
            out.insert(t, f);
        }
    }
}

/// The tick under the pointer of the lane `r` hovers, on the lane's clock: along the view's axis, or its group's own,
/// whose windows `clocks` lists. None without a hover or where the axis has no tick there.
fn hover_tick(r: &Request, (main, own): (&TimeAxis, &[OwnAxis]), clocks: &[OwnClock]) -> Option<Tick> {
    let ask = r.hover.as_ref()?;
    let lane = r.lanes.iter().find(|l| l.track == ask.track)?;
    let (axis, clock, window) = match lane.clock {
        None => (main, &r.clock, r.window),
        Some(key) => {
            let c = clocks.iter().find(|c| c.clock.key() == key)?;
            (own.iter().find(|o| o.key == key)?.axis.as_ref()?, &c.clock, c.window)
        }
    };
    window.tick_at(clock, axis.offset_at(ask.along), Rounding::NearestEven).ok()
}

/// The item of `ordinals` at tick `at`: the last one starting by then, the first when none does or they do not read.
fn item_at(reads: EventLayers<'_, '_>, ordinals: &core::ops::Range<u64>, at: Option<Tick>) -> u64 {
    let Some(past) = at.and_then(|t| t.0.checked_add(1)).filter(|_| ordinals.end - ordinals.start > 1) else {
        return ordinals.start;
    };
    let after = reads.lower_bound(past).unwrap_or(ordinals.start);
    after.saturating_sub(1).clamp(ordinals.start, ordinals.end - 1)
}

/// Reads the items `ask` names into `out`, those at tick `at` of a group, with their decoded lines as `r` decodes
/// them, values with `digits`; nothing when they do not read.
fn hover(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, digits): (&Request, Digits),
    (ask, at): (Option<&HoverAsk>, Option<Tick>),
    out: &mut Hovered,
) {
    out.items.clear();
    out.shown.clear();
    out.tooltip.clear();
    out.group = None;
    out.ask = ask.cloned();
    let Some(ask) = ask else { return };
    let Some(facts) = tracks.get(ask.track) else { return };
    let Ok(decoders) = readers.decoders(store, facts, (&r.decoders.0, digits)) else {
        return;
    };
    let Ok(layers) = readers.reads(store, facts) else { return };
    let reads = EventLayers::Many(layers);
    out.near = item_at(reads, &ask.ordinals, at);
    // an item that does not read is left out of the list
    out.items.extend(listed_near(&ask.ordinals, out.near).filter_map(|o| reads.times(o).ok().flatten()));
    let lane = LaneDecoder::new(&*decoders, reads);
    if lane.moves() {
        out.shown.extend(out.items.iter().map(|t| lane.shown_at(t.ordinal)));
    }
    // lines that do not read are left out; the items' times still show
    lane.tooltip(ask.ordinals.clone(), out.near, &mut out.tooltip).ok();
    if ask.ordinals.end - ask.ordinals.start > 1 {
        let mut group = Group::default();
        lane.group(&ask.ordinals, &mut group);
        out.group = Some(GroupCard::of(&group, &r.clock));
    }
}

/// The sample or item start of `track` nearest `t` of `clock`, the view's; none when the track counts another clock,
/// has none or does not read (TL-156).
fn snap(store: &Store, (readers, tracks): (&mut Readers, &Tracks), clock: &Clock, (track, t, _): SnapAsk) -> Option<Tick> {
    let facts = tracks.parts(track).next().filter(|f| f.clock == clock.key())?;
    readers.nearest(store, facts, t.0).ok().flatten()
}

/// Where the steps `ask` names, one of `r`, go; none when it names none.
fn jump(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, own): (&Request, &[OwnClock]),
    routes: &mut Routes,
    ask: Option<JumpAsk>,
) -> Option<Jump> {
    let ask = ask?;
    let facts = tracks.get(ask.track)?;
    let ends = step(store, (readers, tracks), (r, own), routes, (facts, ask.from));
    Some(Jump { ask, ends })
}

/// Where a step from `from` of the view's clock goes on the lane of `facts`, through its clock's map to the view's, or
/// by its group's window of `own` where it has none (TL-297).
fn step(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, own): (&Request, &[OwnClock]),
    routes: &mut Routes,
    (facts, from): (&TrackFacts, Tick),
) -> Result<Neighbours, String> {
    let described = readers.described(store, facts.run).map_err(|e| e.to_string())?;
    let lane = described
        .clocks
        .values()
        .find(|k| k.key() == facts.clock)
        .ok_or_else(|| LaneError::NoClock.to_string())?;
    let clock = if facts.clock == r.clock.key() {
        StepClock::Same
    } else if let Some(o) = own.iter().find(|o| o.clock.key() == facts.clock) {
        StepClock::Own { view: (&r.clock, r.window), lane: (&o.clock, o.window) }
    } else {
        let map = routes.get(tracks.clock_graph(), facts.clock, r.clock.key()).map_err(|e| e.to_string())?;
        match map {
            Some(m) => StepClock::Mapped(LayerPlace::new(Arc::clone(m))),
            None => return Err("the track's clock has no map to the view's".to_owned()),
        }
    };
    let s_per_px = r.window.span().get() / r.along_px;
    let step = Step {
        from,
        view_ticks_per_px: s_per_px * ticks_per_second(&r.clock),
        lane_ticks_per_px: s_per_px * ticks_per_second(lane),
        clock,
    };
    readers.neighbours(store, facts, &step).map_err(|e| e.to_string())
}

/// The rate of `clock` as a float.
#[expect(clippy::cast_precision_loss, reason = "a distance on screen")]
fn ticks_per_second(clock: &Clock) -> f64 {
    let (n, d) = clock.ticks_per_second().parts();
    n as f64 / d as f64
}

/// How far the run of `facts` holds its tracks' values on the track's clock, as the request's frame read it: the live
/// edge its writer said ([Request::edges]), else the run's end the frame gives, which counts the view's clock and
/// serves only a lane on it (`main`). A closed run holds no further than its own end ([Readers::holds_to]): the frame's
/// may lie as far as a later run reaches (TRK-2).
fn run_end(readers: &Readers<'_>, c: &Common<'_>, (facts, main): (&TrackFacts, bool)) -> Option<Tick> {
    let frame = readers.edge(facts.run, facts.clock).or(c.r.end.filter(|_| main && facts.clock == c.r.clock.key()));
    if facts.live {
        return frame;
    }
    match (readers.holds_to(facts), frame) {
        (Some(own), Some(f)) => Some(own.min(f)),
        (own, f) => own.or(f),
    }
}

/// The lane of `facts` alone along the axis `main`, `across_px` thick, for a picture of its track: its marks as glyphs, its
/// channels in one lane, its bins built whole. `r` has the decoders and the font; `width` measures its texts.
pub(super) fn lay_out_alone(
    store: &Store,
    readers: &mut Readers,
    (r, main, tracks): (&Request, &TimeAxis, &Tracks),
    (facts, across_px): (&TrackFacts, f32),
    width: &dyn Fn(&str) -> f64,
) -> Result<LaneBody, LaneError> {
    let ask = LaneAsk {
        across_px,
        look: LaneLook::Glyphs,
        channels: Channels::Overlay,
        fold: (1, false),
        ..LaneAsk::of(facts.lane(), None, LevelsShown::default())
    };
    let common = Common {
        main,
        tracks,
        r,
        width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
        series: SeriesBudget::default(),
    };
    let (mut body, mut bins, mut budget) = (LaneBody::Empty, BTreeMap::new(), u64::MAX);
    loop {
        lay_out_lane(
            store,
            readers,
            (&common, main, Ok(None)),
            ((facts, f64::from(across_px), None), &ask),
            (&mut body, &mut bins, &mut budget),
        )?;
        // a heat map reads a frame's budget of blocks a layout: no frame waits here, so it goes on until it is whole
        if !matches!(&body, LaneBody::Heatmap(l) if l.pending && l.blocks > 0) {
            return Ok(body);
        }
    }
}

/// Lays out the lane of `facts`, `across_px` thick, into `body`; a series on the shared range `value` draws its
/// channels in one lane; an events track with time down draws packet rows where `ask` or its decoder says so. A series
/// on another clock than its axis' is drawn through `map`, its route to the axis' clock.
fn lay_out_lane(
    store: &Store,
    readers: &mut Readers,
    (c, axis, map): (&Common<'_>, &TimeAxis, Result<Option<&Arc<ClockMap>>, LaneError>),
    ((facts, across_px, value), ask): ((&TrackFacts, f64, Option<&ValueAxisState>), &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let described = readers.described(store, facts.run)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let pinned = ask.track.run.or_else(|| c.r.instead.iter().find(|(t, _)| *t == ask.track).map(|(_, run)| *run));
    if let Some(run) = pinned {
        let through = map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock });
        return lay_out_peek(store, readers, (c, axis, clock, through), (facts, across_px, ask), (body, run));
    }
    if ask.pictures {
        return lay_out_pictures((clock, map), ask.clock, body);
    }
    let def = described.track_by_id(facts.id);
    if def.is_some_and(eventfull_view::clips::is_clip_track) {
        lay_out_clips(store, readers, (c, axis), (facts, across_px), body);
        return Ok(());
    }
    let states = def.is_some_and(|d| d.repeat.state().is_some());
    if ask.form == LaneForm::Icons && def.is_some_and(|d| IconTrack::drawable(d) && icons_fit(&c.r.decoders.0, facts, IconTrack::of_def(d)))
    {
        return lay_out_icons(store, readers, (c, axis, clock), (facts, across_px, value), body);
    }
    match facts.kind {
        TrackShape::Events { .. } if c.r.orientation == Orientation::Vertical && packets(store, readers, (c, facts), ask.look)? => {
            around_damage(readers, facts.lane(), |readers| {
                lay_out_packets(store, readers, (c, axis, clock), (facts, across_px, ask), (&mut *body, &mut *bins, &mut *budget))
            })
        }
        TrackShape::Events { .. } if states => {
            let through = map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock });
            around_damage(readers, facts.lane(), |readers| {
                lay_out_states(store, readers, (c, axis, clock, through), (facts, across_px, ask.digits), &mut *body)
            })
        }
        TrackShape::Events { .. } => {
            let through = map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock });
            around_damage(readers, facts.lane(), |readers| {
                lay_out_events(
                    store,
                    readers,
                    (c, axis, clock, through),
                    (facts, across_px, ask),
                    (&mut *body, &mut *bins, &mut *budget),
                )
            })
        }
        TrackShape::Series { .. } => {
            if !matches!(body, LaneBody::Series(_)) {
                *body = LaneBody::Series(Box::default());
            }
            let LaneBody::Series(lane) = body else {
                unreachable!("set to a series lane above")
            };
            // the cursor and the pointer's tick count the view's clock, which a lane on a clock of its own cannot read
            let main = core::ptr::eq(axis, c.main);
            let cursor = c.r.cursor.filter(|_| main);
            let reads = |t: LaneTrack| t == facts.lane() || c.r.pointed_beside.contains(&facts.lane());
            let hover = c.r.pointed.filter(|(t, _)| main && reads(*t)).map(|(_, tick)| tick);
            // the host's look of the track: its channels' names, unit, how they share the lane, its value scale
            let look = c.r.decoders.0.series_look(&facts.label);
            let own = ValueAxisState {
                auto: ask.auto,
                symmetric: ask.symmetric,
                ..look.as_ref().map_or_else(|| c.value.clone(), |l| l.value.clone())
            };
            let input = SeriesLaneInput {
                budget: c.series,
                digits: ask.digits,
                digits_from: ask.digits_from,
                readout: ask.readout,
                width: ask.width,
                end: run_end(readers, c, (facts, main)),
                axis,
                clock,
                map: map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock }),
                orientation: c.r.orientation,
                across_px,
                channels: match (value, ask.channels, look.as_ref()) {
                    (Some(_), _, _) => Channels::Overlay,
                    (None, Channels::Overlay | Channels::Lanes, _) => ask.channels,
                    (None, _, Some(l)) => l.channels,
                    (None, _, None) => Channels::Auto,
                },
                unit: look.as_ref().map_or(DisplayUnit::default(), |l| DisplayUnit::new(&l.unit, l.kind)),
                names: look.as_ref().map_or(&[], |l| l.names.as_slice()),
                value: value.unwrap_or(&own),
                cursor,
                hover,
                wrap: look.as_ref().and_then(|l| l.wrap),
            };
            readers.series(store, facts, &input, lane)?;
            lane.hide_moving_dots(c.r.moved_px);
            lane.mean = look.as_ref().map_or_else(Default::default, |l| l.mean);
            Ok(())
        }
        TrackShape::Grid { .. } => {
            if !matches!(body, LaneBody::Heatmap(_)) {
                *body = LaneBody::Heatmap(Box::default());
            }
            let LaneBody::Heatmap(lane) = body else {
                unreachable!("set to a heat-map lane above")
            };
            let input = HeatmapLaneInput {
                axis,
                clock,
                map: map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock }),
                orientation: c.r.orientation,
                direction: ask.direction,
                across_px,
                pixels_per_point: c.r.pixels_per_point,
                budget: HeatmapBudget::default(),
                floor: HeatmapFloor { levels: ask.levels, ..HeatmapFloor::default() },
            };
            readers.heatmap(store, facts, &input, lane)
        }
    }
}

/// Lays out the lane of `facts`, an edit track, `across_px` thick, into `body` (TL-163): what each of its clips on the
/// request's list shows. Its clips are on the view's clock, so a lane on another axis shows none.
fn lay_out_clips(
    store: &Store,
    readers: &mut Readers,
    (c, axis): (&Common<'_>, &TimeAxis),
    (facts, across_px): (&TrackFacts, f64),
    body: &mut LaneBody,
) {
    if !matches!(body, LaneBody::Clips(_)) {
        *body = LaneBody::Clips(Box::default());
    }
    let LaneBody::Clips(lane) = body else {
        unreachable!("set to a clip lane above")
    };
    let main = core::ptr::eq(axis, c.main);
    let clips = c.r.clips.iter().find(|(t, _)| *t == facts.lane() && main).map_or(&[][..], |(_, l)| l.as_slice());
    let input = ClipInput {
        axis,
        view: &c.r.clock,
        tracks: c.tracks,
        framed: &c.r.framed,
        waveforms: &c.r.waveforms,
        across_px,
        orientation: c.r.orientation,
        budget: c.series,
        decoders: &c.r.decoders.0,
    };
    super::clips::lay_out(store, readers, &input, clips, lane);
}

/// Finds what a picture lane is tiled from each frame, into `body` (TL-38): its track's `clock`, which its frames
/// count, the route `map` to the view's clock, and its group's `own` clock when it is laid out on that clock's axis.
fn lay_out_pictures(
    (clock, map): (&Clock, Result<Option<&Arc<ClockMap>>, LaneError>),
    own: Option<ClockKey>,
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    let map = map?.cloned();
    match body {
        LaneBody::Pictures(p) => {
            if p.clock != *clock {
                p.clock.clone_from(clock);
            }
            p.map = map;
            p.own = own;
        }
        _ => *body = LaneBody::Pictures(Box::new(Pictured { clock: clock.clone(), map, own })),
    }
    Ok(())
}

/// Lays out the icon row of `facts`' lane drawn as icons and data, `across_px` thick, into `row` (TL-186): an icon lane
/// where the track draws as icons, else nothing.
fn lay_out_icon_row(
    store: &Store,
    readers: &mut Readers,
    (c, axis): (&Common<'_>, &TimeAxis),
    lane: (&TrackFacts, f64, Option<&ValueAxisState>),
    row: &mut LaneBody,
) -> Result<(), LaneError> {
    let facts = lane.0;
    let described = readers.described(store, facts.run)?;
    if !described.track_by_id(facts.id).is_some_and(IconTrack::drawable) {
        *row = LaneBody::Empty;
        return Ok(());
    }
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    lay_out_icons(store, readers, (c, axis, clock), lane, row)
}

/// Lays out the icon lane of `facts`, a series or an events track, `across_px` thick, into `body` (TL-162, TL-203): its renderer
/// the one the request's decoders give it, a series on the shared range `value` read on that range.
fn lay_out_icons(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, value): (&TrackFacts, f64, Option<&ValueAxisState>),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Icons(_)) {
        *body = LaneBody::Icons(Box::default());
    }
    let LaneBody::Icons(lane) = body else {
        unreachable!("set to an icon lane above")
    };
    // the cursor counts the view's clock, which a lane on a clock of its own cannot read
    let main = core::ptr::eq(axis, c.main);
    let decoders = &c.r.decoders.0;
    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
    let mut track = icon_track(decoders, facts, IconTrack::of_def(def));
    // an icon stands for a value of the track, never for its place in the window
    if let Some(v) = value.filter(|v| !v.auto.follows()).and_then(|v| v.fitted.as_ref()).and_then(|e| e.whole()) {
        track.range = Some(v);
    }
    let renderer = Arc::clone(decoders.icon_renderer(&track));
    let inputs = bind_inputs(store, readers, (c.tracks, decoders), facts, renderer.inputs());
    track.inputs = inputs.iter().map(|(t, _)| t.clone()).collect();
    let cursor = c.r.cursor.filter(|_| main);
    let input = IconLaneInput {
        axis,
        clock,
        across_px,
        cursor,
        end: run_end(readers, c, (facts, main)),
        track: &track,
    };
    match (facts.kind, track.source) {
        (TrackShape::Series { .. }, _) => readers.icons(store, facts, &input, lane)?,
        (_, IconSource::Events) => {
            read_states(store, readers, (facts, decoders), |layers, states| lane.layout_events(layers, &input, states))?;
        }
        _ => read_states(store, readers, (facts, decoders), |layers, states| lane.layout_states(layers, &input, states))?,
    }
    for (k, (input_track, bound)) in inputs.iter().enumerate() {
        let Some(f) = bound.and_then(|id| c.tracks.get(id)) else { continue };
        let at = (cursor, run_end(readers, c, (f, main)));
        match (f.kind, input_track.source) {
            (TrackShape::Series { .. }, _) => readers.icon_input(store, f, (k, at), lane)?,
            (_, IconSource::Events) => {
                read_states(store, readers, (f, decoders), |layers, states| lane.read_input_events(k, layers, at, states))?;
            }
            _ => read_states(store, readers, (f, decoders), |layers, states| lane.read_input_states(k, layers, at, states))?,
        }
    }
    if !lane.renderer.as_ref().is_some_and(|r| Arc::ptr_eq(r, &renderer)) {
        lane.renderer = Some(renderer);
    }
    Ok(())
}

/// Whether an icon says something of the values of `facts`' track, `base` from its definition. Only a series can have
/// none.
fn icons_fit(decoders: &Decoders, facts: &TrackFacts, base: IconTrack) -> bool {
    !matches!(facts.kind, TrackShape::Series { .. }) || decoders.icons_fit(&icon_track(decoders, facts, base))
}

/// What renderers know of `facts`' track: `base`, from its definition, with its label and its look's names, unit
/// and wrap.
fn icon_track(decoders: &Decoders, facts: &TrackFacts, base: IconTrack) -> IconTrack {
    let mut track = IconTrack { label: facts.label.clone(), ..base };
    if let Some(look) = decoders.series_look(&facts.label) {
        track.names.clone_from(&look.names);
        track.unit.clone_from(&look.unit);
        track.kind = look.kind;
        track.wrap = look.wrap;
    }
    track
}

/// Binds each of `keys`, a renderer's inputs, to a track that draws as icons on `facts`' clock, by label or by type,
/// one of `facts`' run first: what renderers know of it, and its id; an input with no such track is empty.
fn bind_inputs(
    store: &Store,
    readers: &mut Readers,
    (tracks, decoders): (&Tracks, &Arc<Decoders>),
    facts: &TrackFacts,
    keys: &[IconKey],
) -> Vec<(IconTrack, Option<LaneTrack>)> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(IconTrack, Option<LaneTrack>)> = keys.iter().map(|_| (IconTrack::default(), None)).collect();
    // a lane kept apart binds its own project's tracks (TRK-21)
    let mut candidates: Vec<&TrackFacts> = tracks
        .facts()
        .filter(|f| f.id != facts.id && f.clock == facts.clock && f.project == facts.project)
        .collect();
    // a track of the lane's own run before one of another
    candidates.sort_by_key(|f| f.run != facts.run);
    for f in candidates {
        let Ok(described) = readers.described(store, f.run) else { continue };
        let Some(def) = described.track_by_id(f.id).filter(|d| IconTrack::drawable(d)) else {
            continue;
        };
        let track = icon_track(decoders, f, IconTrack::of_def(def));
        for (key, slot) in keys.iter().zip(found.iter_mut()) {
            if slot.1.is_none() && track.is(key) {
                *slot = (track.clone(), Some(f.lane()));
            }
        }
    }
    found
}

/// Reads the events track of `facts`, of states or not, through `read`, its labels and categories from its decoder in `decoders`.
fn read_states(
    store: &Store,
    readers: &mut Readers,
    (facts, decoders): (&TrackFacts, &Arc<Decoders>),
    read: impl FnOnce(EventLayers<'_, '_>, IconStates<'_>) -> Result<(), eventfull_store::StoreError>,
) -> Result<(), LaneError> {
    let decoders = readers.decoders(store, facts, (decoders, Digits::DEFAULT))?;
    let StateReads { layers: reads, unknown, .. } = readers.state_reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&*decoders, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = LayerDecoders::Each(&decoders).registered();
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    read(EventLayers::Many(reads), IconStates { look: &look, category: &category, unknown }).map_err(LaneError::from)
}

/// Whether the events track `facts` draws packet rows: as `look` says, by its decoder when automatic.
fn packets(store: &Store, readers: &mut Readers, (c, facts): (&Common<'_>, &TrackFacts), look: LaneLook) -> Result<bool, LaneError> {
    Ok(match look {
        LaneLook::Packets => true,
        LaneLook::Glyphs => false,
        LaneLook::Auto | LaneLook::Unknown(_) => {
            LayerDecoders::Each(&readers.decoders(store, facts, (&c.r.decoders.0, Digits::DEFAULT))?).packets()
        }
    })
}

/// Lays out the packet lane of the events track `facts`, `across_px` wide, into `body` as `ask` says: its rows merged
/// by its rule, its fields' floats to its digits, its counts on its scale.
fn lay_out_packets(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let (rows, digits) = (ask.rows, ask.digits);
    if !matches!(body, LaneBody::Packets(_)) {
        *body = LaneBody::Packets(Box::default());
    }
    let LaneBody::Packets(lane) = body else {
        unreachable!("set to a packet lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.r.decoders.0, digits))?;
    let runs = bins.entry(facts.lane()).or_default().sync(readers.layer_runs(facts), (&c.r.decoders.0, digits));
    let reads = readers.reads(store, facts)?;
    let input = PacketLaneInput {
        axis,
        clock,
        across_px,
        flags: c.flags,
        scale: ask.scale,
        rows,
        width: c.width,
        selected: c.r.selected.filter(|(t, _)| *t == facts.lane()).map(|(_, o)| o),
    };
    let caches = bins.entry(facts.lane()).or_default().caches(runs, *budget);
    let laid = eventfull_view::packets::layout_layers_into(reads, &input, &*decoders, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    laid?;
    if LayerDecoders::Each(&decoders).registered() {
        // a row's id colour from its payload where its flags give none (TL-40)
        let looks = bins.entry(facts.lane()).or_default().take_looks();
        let lane_decoder = LaneDecoder::new(&*decoders, reads).with_looks(&looks);
        for r in lane.rows.iter_mut().filter(|r| r.category.is_none()) {
            r.category = lane_decoder.category(r.ordinal).ok().flatten();
        }
        bins.entry(facts.lane()).or_default().looks = looks;
    }
    Ok(())
}

/// The most damaged chunks a lane's layout finds before it fails on the next (TL-232).
const DAMAGE_FOUND_MAX: usize = 8;

/// `lay_out` of events lane `lane`, again while it fails on a damaged chunk its layers do not read around: taken
/// again, they read around it, the chunk a hole (TL-232). A read finds a chunk damaged the first time it reads it.
fn around_damage<'r>(
    readers: &mut Readers<'r>,
    lane: LaneTrack,
    mut lay_out: impl FnMut(&mut Readers<'r>) -> Result<(), LaneError>,
) -> Result<(), LaneError> {
    let mut laid = lay_out(readers);
    for _ in 0..DAMAGE_FOUND_MAX {
        let damage = match &laid {
            Err(LaneError::Store(StoreError::Damaged(d)) | LaneError::Events(EventLaneError::Store(StoreError::Damaged(d)))) => *d,
            _ => break,
        };
        if !readers.forget_damaged(lane, &damage) {
            break;
        }
        laid = lay_out(readers);
    }
    laid
}

/// Lays out the glyph lane of the events track `facts`, `across_px` thick, into `body`, each item alone drawn where
/// `time` says, its labels' floats to `digits`.
fn lay_out_events(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let (time, digits) = (ask.time, ask.digits);
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.r.decoders.0, digits))?;
    let runs = bins.entry(facts.lane()).or_default().sync(readers.layer_runs(facts), (&c.r.decoders.0, digits));
    let edge = readers.edge(facts.run, facts.clock).filter(|_| facts.live);
    let (reads, holes) = readers.reads_with_holes(store, facts)?;
    // the lane's kept looks, out of its bins while the bins' caches are lent to the layout
    let looks = bins.entry(facts.lane()).or_default().take_looks();
    let lane_decoder = LaneDecoder::new(&*decoders, reads).with_looks(&looks);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let shown_at = |o: u64| lane_decoder.shown_at(o);
    let moved = time == ItemTime::Shown && lane_decoder.moves();
    // the rows of overlapping items (TL-199), out of the bins as the looks are
    let mut rows = bins.entry(facts.lane()).or_default().take_rows();
    let keyed = lane_decoder.keyed();
    let key = |o: u64, f: u32, out: &mut String| lane_decoder.key(o, f, out);
    let walked = if rows.wanted() || keyed {
        rows.walk(EventLayers::from(reads), keyed.then_some(&key as KeyOf<'_>))
    } else {
        Ok(true)
    };
    let (max, open) = ask.fold;
    let input = EventLaneInput {
        axis,
        clock,
        map,
        orientation: c.r.orientation,
        across_px,
        flags: c.flags,
        glyph: ask.glyph,
        scale: ask.scale,
        labels: c.r.labels,
        width: c.width,
        line_px: c.r.font.1,
        look: &look,
        shown_at: moved.then_some(&shown_at as &dyn Fn(u64) -> Option<Tick>),
        explain: false,
        rows: Some(LaneRows { index: &rows, max, open }),
    };
    let caches = bins.entry(facts.lane()).or_default().caches(runs, *budget);
    let laid = eventfull_view::events::layout_layers_into(reads, &input, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    if laid.is_ok() {
        lane.mark_holes(holes, &input)?;
        if let Some(edge) = edge {
            lane.settle_labels(edge, &input)?;
        }
        lane.moves = lane_decoder.moves();
        lane.empty = EventLayers::from(reads).is_empty();
        if LayerDecoders::Each(&decoders).registered() {
            // a lone item's category from its payload where its flags give none (TL-40)
            for m in lane.marks.iter_mut().filter(|m| m.count == 1 && m.category.is_none()) {
                m.category = lane_decoder.category(m.ordinals.start).ok().flatten();
            }
        }
    }
    if laid.is_ok() {
        // a lane whose own items overlap asks for rows; the next list draws them once walked
        if lane.overlaps && !rows.wanted() {
            rows.want();
        }
        lane.rows_pending = rows.wanted() && !rows.done();
    }
    let lane_bins = bins.entry(facts.lane()).or_default();
    lane_bins.looks = looks;
    lane_bins.rows = rows;
    walked?;
    laid?;
    Ok(())
}

/// Lays out the lane of `facts`' events track in run `run` alone, not merged with its other layers, into `body`: a
/// hidden layer peeked from the sources opener, instead of a lane's top layer or as one of its own (TRK-23). Items
/// show as their flags and times alone, groups by `ask`'s glyph and scale: no decoder, no bins, no folded rows. A run
/// on another clock than the track's reads through its place, its items at their ticks on the track's clock (TL-263).
fn lay_out_peek(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, run): (&mut LaneBody, RunId),
) -> Result<(), LaneError> {
    if !matches!(facts.kind, TrackShape::Events { .. }) {
        return Err(LaneError::NotReadable);
    }
    let reads = readers.pinned_reads(store, facts, run)?;
    let place = readers.peek_place(facts, run);
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis,
        clock,
        map,
        orientation: c.r.orientation,
        across_px,
        flags: c.flags,
        glyph: ask.glyph,
        scale: ask.scale,
        labels: false,
        width: c.width,
        line_px: c.r.font.1,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    match place {
        // a run on another clock reads through its place, every time on the track's clock as a layer's (TL-263)
        Some(p) => {
            let layer = EventLayer::placed(reads, Some(p), i64::MIN, None)?;
            eventfull_view::events::layout_layers_into(&[layer], &input, &mut [], lane)?;
        }
        None => **lane = eventfull_view::events::layout(&reads, &input)?,
    }
    Ok(())
}

/// Lays out the lane of the state events track `facts`, `across_px` thick, into `body`: each state a band to the next
/// state's start within the stretch its run owns, the last of a stretch reaching the track's end to the run's end on
/// the view's axis (TL-46, TL-180); its labels' floats to `digits`.
fn lay_out_states(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, digits): (&TrackFacts, f64, Digits),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.r.decoders.0, digits))?;
    let end = run_end(readers, c, (facts, core::ptr::eq(axis, c.main)));
    let StateReads { layers: reads, holes, unknown } = readers.state_reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&*decoders, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = LayerDecoders::Each(&decoders).registered();
    // a state's category from its payload where its decoder gives one (TL-40)
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    let input = StateLaneInput {
        axis,
        clock,
        map,
        across_px,
        labels: c.r.labels,
        width: c.width,
        line_px: c.r.font.1,
        look: &look,
        category: &category,
        end,
        unknown,
    };
    eventfull_view::events::layout_states_into(EventLayers::Many(reads), &input, lane)?;
    lane.mark_state_holes(holes, &input)?;
    Ok(())
}

/// Where an events lane's bins were built whole: a lane laid out in the list before this one at the same scale has
/// its bins but for the tiles a pan or new items add.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Built {
    /// The seconds of a point they were built for.
    s_per_px: f64,
    /// The last list that laid the lane out.
    list: u64,
}

/// A lane whose bins [build_bins] builds.
struct ColdLane<'a> {
    track: LaneTrack,
    axis: &'a TimeAxis,
    described: Arc<eventfull_store::Described>,
    clock: ClockKey,
    /// The route from the lane's clock to the view's, for a lane of the view's group on another clock.
    map: Option<(Arc<ClockMap>, &'a Clock)>,
    across_px: f64,
    kind: BinsLane,
}

/// A lane that reads bins.
#[derive(Debug, Clone, Copy)]
enum BinsLane {
    /// A glyph lane.
    Glyphs,
    /// A packet lane, its rows merged by this rule.
    Rows(RowRule),
}

/// A cold lane's bins being built on one thread.
struct BinsJob<'a, 'r> {
    lane: &'a ColdLane<'a>,
    layers: &'a [EventLayer<'r>],
    caches: &'a mut [BinCache],
    orientation: Orientation,
    /// Whether the caches' budget ran out; true for bins that failed a read.
    pending: bool,
}

impl BinsJob<'_, '_> {
    /// Builds the lane's bins as its layout would.
    fn run(&mut self) {
        let lane = self.lane;
        let Some(clock) = lane.described.clocks.values().find(|k| k.key() == lane.clock) else {
            return;
        };
        let (flags, width) = (FlagTable::default(), |_: &str| 0.0);
        let built = match lane.kind {
            BinsLane::Rows(rows) => {
                let input = PacketLaneInput {
                    axis: lane.axis,
                    clock,
                    across_px: lane.across_px,
                    flags: &flags,
                    scale: CountScale::default(),
                    rows,
                    width: &width,
                    selected: None,
                };
                eventfull_view::packets::build_bins(self.layers, &input, self.caches)
            }
            BinsLane::Glyphs => {
                let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
                let input = EventLaneInput {
                    axis: lane.axis,
                    clock,
                    map: lane.map.as_ref().map(|(map, axis_clock)| LaneMap { map, axis_clock }),
                    orientation: self.orientation,
                    across_px: lane.across_px,
                    flags: &flags,
                    glyph: GroupGlyph::default(),
                    scale: CountScale::default(),
                    labels: false,
                    width: &width,
                    line_px: 0.0,
                    look: &look,
                    shown_at: None,
                    explain: false,
                    rows: None,
                };
                eventfull_view::events::build_bins(self.layers, &input, self.caches)
            }
        };
        self.pending = built.unwrap_or(true);
    }
}

/// Builds the bins of the glyph and packet lanes the request asks for that do not hold them: lanes new to the list,
/// back in it, or at another scale. Each such lane's bins are built on a thread of rayon's pool, the lanes taken by
/// work stealing, each within `budget`, and the frame goes on when all are done. Answers what they spent.
///
/// Nothing a lane draws depends on it or on the threads' order: a job reads the store and writes its own lane's bins,
/// and the lanes are laid out after it in the request's order, from those bins or building what is missing.
fn build_bins(
    store: &Store,
    readers: &mut Readers,
    (c, own, routes): (&Common<'_>, &[OwnAxis], &mut Routes),
    (bins, budget, list): (&mut BTreeMap<LaneTrack, LayerBins>, u64, u64),
) -> u64 {
    let mut cold: Vec<ColdLane<'_>> = Vec::new();
    for ask in &c.r.lanes {
        let Some(facts) = c.tracks.get(ask.track) else { continue };
        let axis = match ask.clock {
            None => Some(c.main),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()),
        };
        let (Some(axis), Ok(Some(kind))) = (axis, bins_of(store, readers, (c, facts), ask)) else {
            continue;
        };
        let lane = bins.entry(facts.lane()).or_default();
        lane.sync(readers.layer_runs(facts), (&c.r.decoders.0, ask.digits));
        let now = Built { s_per_px: axis.s_per_px(), list };
        let warm = lane.built.is_some_and(|b| b.s_per_px == now.s_per_px && b.list + 1 >= list);
        lane.built = Some(now);
        if warm || readers.reads(store, facts).is_err() {
            continue;
        }
        let Ok(described) = readers.described(store, facts.run) else {
            continue;
        };
        // a lane of the view's group on another clock builds its bins through its route, as its layout reads them
        let to = if ask.clock.is_none() { c.r.clock.key() } else { facts.clock };
        let Ok(map) = routes.get(c.tracks.clock_graph(), facts.clock, to) else {
            continue;
        };
        cold.push(ColdLane {
            track: facts.lane(),
            axis,
            described,
            clock: facts.clock,
            map: map.map(|m| (Arc::clone(m), &c.r.clock)),
            across_px: f64::from(ask.across_px),
            kind,
        });
    }
    if cold.is_empty() {
        return 0;
    }
    cold.sort_by_key(|l| l.track);
    cold.dedup_by_key(|l| l.track);
    let readers = &*readers;
    let mut jobs: Vec<(BinsJob<'_, '_>, &mut Option<Built>)> = Vec::with_capacity(cold.len());
    for (track, lane) in bins.iter_mut() {
        let Ok(at) = cold.binary_search_by_key(track, |l| l.track) else {
            continue;
        };
        let (Some(cold), Some(layers)) = (cold.get(at), readers.layers(*track)) else {
            continue;
        };
        let LayerBins { caches, built, .. } = lane;
        for c in caches.iter_mut() {
            c.set_budget(Some(budget));
        }
        let job = BinsJob {
            lane: cold,
            layers,
            caches,
            orientation: c.r.orientation,
            pending: true,
        };
        jobs.push((job, built));
    }
    jobs.par_iter_mut().for_each(|(job, _)| job.run());
    let mut spent = 0u64;
    for (job, built) in jobs {
        spent = spent.saturating_add(job.caches.iter().map(BinCache::spent).sum());
        if job.pending {
            // built on by the lists after this one
            *built = None;
        }
    }
    spent
}

/// The lane `ask` asks for of `facts` as one that reads bins; None for a lane of another kind.
fn bins_of(
    store: &Store,
    readers: &mut Readers,
    (c, facts): (&Common<'_>, &TrackFacts),
    ask: &LaneAsk,
) -> Result<Option<BinsLane>, LaneError> {
    if !matches!(facts.kind, TrackShape::Events { .. }) {
        return Ok(None);
    }
    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id);
    if ask.form == LaneForm::Icons && def.is_some_and(IconTrack::drawable) {
        return Ok(None);
    }
    if c.r.orientation == Orientation::Vertical && packets(store, readers, (c, facts), ask.look)? {
        return Ok(Some(BinsLane::Rows(ask.rows)));
    }
    Ok(def.is_none_or(|d| d.repeat.state().is_none()).then_some(BinsLane::Glyphs))
}

/// An events lane's bins: a cache per layer, each with the run it serves; and its items' looks, kept while its
/// layers keep their runs and the decoders stay the same.
#[derive(Default)]
pub(crate) struct LayerBins {
    runs: Vec<RunId>,
    caches: Vec<BinCache>,
    looks: RefCell<ItemLooks>,
    /// Where its bins were last built whole.
    built: Option<Built>,
    /// The decoders the looks were decoded by.
    decoders: Weak<Decoders>,
    /// The digits the looks' floats were written to.
    digits: Digits,
    /// Each item's row where the lane's items overlap (TL-199).
    rows: RowIndex,
}

impl LayerBins {
    /// Takes the runs of the lane's layers, in order, and the decoders of the request with the lane's digits: a cache
    /// whose layer's run changed is emptied, one per layer kept; the looks are let go when any layer's run, the
    /// decoders or the digits changed. Answers how many layers there are.
    fn sync(&mut self, runs: impl Iterator<Item = RunId>, (decoders, digits): (&Arc<Decoders>, Digits)) -> usize {
        let mut n = 0;
        let mut changed = !std::ptr::eq(self.decoders.as_ptr(), Arc::as_ptr(decoders)) || self.digits != digits;
        for run in runs {
            match self.runs.get_mut(n) {
                Some(r) if *r == run => {}
                Some(r) => {
                    *r = run;
                    changed = true;
                    self.built = None;
                    if let Some(c) = self.caches.get_mut(n) {
                        c.clear();
                    }
                }
                None => {
                    self.runs.push(run);
                    self.caches.push(BinCache::default());
                    self.built = None;
                }
            }
            n += 1;
        }
        changed |= self.runs.len() != n;
        self.runs.truncate(n);
        self.caches.truncate(n);
        if changed {
            self.looks.get_mut().clear();
            self.rows.clear();
            self.decoders = Arc::downgrade(decoders);
            self.digits = digits;
        }
        n
    }

    /// The lane's kept looks, taken out to be lent to a layout beside its caches; put back after.
    fn take_looks(&mut self) -> RefCell<ItemLooks> {
        std::mem::take(&mut self.looks)
    }

    /// The lane's row index, taken out to be lent to a layout beside its caches; put back after.
    fn take_rows(&mut self) -> RowIndex {
        std::mem::take(&mut self.rows)
    }

    /// The caches of the first `n` layers, each allowed to spend `budget` building bins; a layout spends it once over
    /// them all.
    fn caches(&mut self, n: usize, budget: u64) -> &mut [BinCache] {
        let caches = self.caches.get_mut(..n).unwrap_or_default();
        for c in caches.iter_mut() {
            c.set_budget(Some(budget));
        }
        caches
    }
}

/// A lane group on a clock without a map to the view's, as the layout keeps it (TL-23).
struct OwnAxis {
    key: ClockKey,
    /// Its first item, once found: the tick at the run's start on the view's axis.
    origin: Option<Tick>,
    /// Its axis for the request served last, kept for its room.
    axis: Option<TimeAxis>,
}

/// Lays out the axis of each lane group `r` asks for on a clock of its own into `own`, and lists their windows in `out`.
///
/// A group's window has the view's span and its offset in seconds from the run's start, counted from the group's own
/// origin: its first item. A group whose clock no run defines, or whose window does not form, lays out no axis; its
/// lanes fail with [LaneError::NoClock].
fn own_axes(
    store: &Store,
    readers: &mut Readers,
    (tracks, r, vp): (&Tracks, &Request, Viewport),
    own: &mut Vec<OwnAxis>,
    out: &mut Vec<OwnClock>,
) {
    own.retain(|o| r.lanes.iter().any(|a| a.clock == Some(o.key)));
    out.retain(|c| own.iter().any(|o| o.key == c.clock.key()));
    let main_off = r.origin.and_then(|t| r.window.offset_of(&r.clock, t).ok()).unwrap_or(FloatSecs::of(0.0));
    for ask in &r.lanes {
        let Some(key) = ask.clock else { continue };
        let at = own.iter().position(|o| o.key == key).unwrap_or_else(|| {
            own.push(OwnAxis { key, origin: None, axis: None });
            own.len() - 1
        });
        let Some(o) = own.get_mut(at) else { continue };
        if o.origin.is_none() {
            o.origin = first_tick(store, readers, tracks, (&r.lanes, key));
        }
        let Some(facts) = tracks.get(ask.track) else { continue };
        let Ok(described) = readers.described(store, facts.run) else {
            continue;
        };
        let Some(clock) = described.clocks.values().find(|k| k.key() == key) else {
            continue;
        };
        let anchor = AxisAnchor::new(key, o.origin.unwrap_or(Tick(0)));
        let Ok(window) = Window::new(anchor, r.window.start() - main_off, r.window.span()) else {
            o.axis = None;
            continue;
        };
        let renewed = match &mut o.axis {
            Some(a) => a.renew(clock, window, vp, NO_SPANS, IdleMode::Folded).is_ok(),
            None => TimeAxis::new(clock, window, vp, NO_SPANS, IdleMode::Folded).map(|a| o.axis = Some(a)).is_ok(),
        };
        if !renewed {
            o.axis = None;
        }
        match out.iter_mut().find(|c| c.clock.key() == key) {
            Some(c) => {
                if c.clock != *clock {
                    c.clock.clone_from(clock);
                }
                c.window = window;
            }
            None => out.push(OwnClock { clock: clock.clone(), window }),
        }
    }
}

/// The earliest first item of the tracks `asks` lay out on clock `key`; none while none holds an item.
fn first_tick(store: &Store, readers: &mut Readers, tracks: &Tracks, (asks, key): (&[LaneAsk], ClockKey)) -> Option<Tick> {
    let mut first: Option<Tick> = None;
    for ask in asks.iter().filter(|a| a.clock == Some(key)) {
        let Some(facts) = tracks.get(ask.track) else { continue };
        let t = tape::first_item(store, readers, facts);
        if let Some(t) = t {
            first = Some(first.map_or(t, |f| f.min(t)));
        }
    }
    first
}
