//! A frame's draw list: the lanes a frame asks for, laid out in that frame on the UI thread (TL-181).
//!
//! [ListLayout] follows the store and keeps the track catalogue. Each frame takes in what the store changed, lays its
//! request out and draws the list: a lane holds what the store held as the frame began, on the window the frame draws.
//! The request carries the live edges the frame read, and every read of a run being written stops at its edge
//! ([Readers::pin]).
//!
//! A frame whose request is the one laid out last, with no change in the store and no bins to build, keeps its list:
//! a still frame lays nothing out, and a warm frame allocates nothing.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use web_time::Instant;

use egui::{Context, FontId};
use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::LaneTrack;
use eventfull_store::{
    Apart, Came, Catalogue, FieldFacts, LayerPlace, Missed, ReadView, RouteRefused, RunOpener, Store, StoreError, Subscription, TrackFacts,
    TrackShape, Tracks,
};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, FloatSecs, Moment, Tick, TickSpan};
use eventfull_view::decode::{Decoders, LayerDecoders};
use eventfull_view::events::{BinCache, CountScale, EventLaneInput, EventLayer, EventLayers, FlagTable, GroupGlyph};
use eventfull_view::filter::{MatchEnds, NoMatch};
use eventfull_view::icons::{IconTrack, LaneForm, OrientationPart};
use eventfull_view::jump::{NeighbourMoments, Step, StepClock, StepMoment};
use eventfull_view::packets::{PacketLaneInput, RowRule};
use eventfull_view::series::{Digits, Extents, SeriesBudget, ValueAxisState};
use eventfull_view::snap::FineClock;
use eventfull_view::status::StoreFacts;
use eventfull_view::tape::Tape;
use eventfull_view::unrecorded::UnrecordedMark;
use eventfull_view::{
    IdleMode, LaneEdges, LaneMap, LayoutOwned, NO_SPANS, Orientation, Spans, TimeAxis, ViewState, Viewport, Window, WindowError,
};

use self::away::{AwayLane, RemoteLane, Remotes, Waits};
use self::filters::FilterAsk;
use self::turns::{TurnAsk, TurnRead};
use super::applies::LaneKind;
use super::bank_reach::BankData;
use super::clips::ClipAsk;
use super::convert::{self, ConvertAsk, Converted};
use super::hovered::{HoverAsk, HoverAt, HoverAxis, Hovered, hover, place_of};
use super::quiet::Quiet;
use super::ranges::{share_ranges, share_shown};
use super::settings::SnapAsk;
use super::splits::{HeldNumbers, Splits, graphs_of};
use super::tape::{self, TapeFinder};
use super::unrecorded::{UnrecordedScratch, unrecorded};
use crate::lane::glyphs::Glyphs;
use crate::lane::layout::{
    Built, Common, DecodersRef, IconAsk, LaneAsk, LaneBody, LayerBins, RangeKey, ease_range, icons_fit, lay_out_icon_row, lay_out_lane,
    packets,
};
use crate::lane::orientation::LaneOrientation;
use crate::lane::reads::{Edge, LaneError, Readers, Runs, WaitsFor};
use crate::lane::refine::Refine;
use crate::lane::routes::Routes;
use crate::lane::shade::Filtered;
use crate::lane::{is_pending, is_range_waiting};
use crate::wake::Waker;
use logweaver_marks::MarkId;
use rayon::iter::{IntoParallelRefMutIterator, ParallelIterator};

pub(crate) mod away;
pub(crate) mod filters;
pub(crate) mod turns;

/// What one list may spend building bins from the store over all its lanes, in items walked (TL-94), and what each
/// lane whose bins are built on the pool before the list may (TL-181).
///
/// A lane whose bins are not built by then draws the store's segments, and the next list builds on.
pub const BIN_BUILD_COST_PER_LIST: u64 = 200_000;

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
    /// The clocks without a map to the view's that view lanes count (TL-394), each with its first tick there.
    pub own_clocks: Vec<(Clock, Tick)>,
    /// The tracks of the folded groups on screen, for the state each group's light shows (TL-313).
    pub folded: Vec<LaneTrack>,
    /// The tracks an inspector window is open for, in sight or not, for the state it shows (TL-370).
    pub inspected: Vec<LaneTrack>,
    /// The tracks whose menu is open, or its button focused, for the numbers it offers (TL-389).
    pub menus: Vec<LaneTrack>,
    /// The items under the pointer, to read for a tooltip.
    pub hover: Option<HoverAsk>,
    /// The series lane under the pointer and the tick of the view's clock there, for its channels' values in a
    /// tooltip (TL-131).
    pub pointed: Option<(LaneTrack, eventfull_time::Tick)>,
    /// The orientations a card shows turned (TL-390): the one under the pointer, and the one beside the playhead while a hand
    /// drags it.
    pub turned: [Option<TurnAsk>; 2],
    /// The other tracks drawn in that lane, read at the same tick for the same card (TL-350).
    pub pointed_beside: Vec<LaneTrack>,
    /// What decodes the items of event lanes.
    pub decoders: DecodersRef,
    /// How many answers they had when the frame was built: one more lays the lanes out again (TL-375).
    pub answered: u64,
    /// The selected item: its packet row is outlined and its card laid out.
    pub selected: Option<(LaneTrack, ItemRef)>,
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
    /// The filters of the lanes asked for, and of the one whose jumps are (TL-387), by track.
    pub filters: Vec<FilterAsk>,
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

impl Request {
    /// The digits the lane of `track` writes its values with.
    pub(crate) fn digits_of(&self, track: LaneTrack) -> Digits {
        self.lanes.iter().find(|a| a.track == track).map_or(Digits::DEFAULT, |a| a.digits)
    }

    /// Those of the lane under the pointer.
    pub(crate) fn hover_digits(&self) -> Digits {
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
        if self.own_clocks != other.own_clocks {
            self.own_clocks.clone_from(&other.own_clocks);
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
        self.inspected.clone_from(&other.inspected);
        self.menus.clone_from(&other.menus);
        self.hover.clone_from(&other.hover);
        self.pointed = other.pointed;
        self.turned = other.turned;
        self.pointed_beside.clone_from(&other.pointed_beside);
        if self.decoders != other.decoders {
            self.decoders.clone_from(&other.decoders);
        }
        self.answered = other.answered;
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
        self.filters.clone_from(&other.filters);
    }
}

/// What a track is, for its lane's head.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct TrackWords {
    /// Its kind and item type: `packets · eventfull_core Packet`.
    pub kind: String,
    /// What its data is, in a few words: `48 kS/s · 2 ch · i16`.
    pub facts: String,
    /// Its items hold until the next: its lane draws states.
    pub states: bool,
    /// No icon says anything of its values: its lane draws them as its kind does, whatever its form.
    pub no_icon: bool,
    /// The numbers its items hold, which can draw as graphs (TRK-9); those of its track for the lane of one.
    pub numbers: HeldNumbers,
    /// What its numbers say of an orientation (TL-389); none for the lane of one number and before its run reads.
    pub orientation: Option<Arc<LaneOrientation>>,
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
    /// How the things of [Request::turned] stand there (TL-390).
    pub turns: [TurnRead; 2],
    /// The window of each lane group on a clock of its own that the request asked for (TL-23).
    pub clocks: Vec<OwnClock>,
    /// A lane's bins were not all built within the list's budget: the next frame lays the request out again (TL-94).
    pub pending: bool,
    /// A lane's value range is of a part of its samples and the next are on another PC: they ask for the next list when
    /// they come (TL-383).
    pub range_waits: bool,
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
    /// The numbers each menu the request named offers for an orientation (TL-389).
    pub offered: Vec<(LaneTrack, Arc<[OrientationPart]>)>,
    /// What each laid out track's lane draws, which its menu's settings follow (TL-298); kept like [Self::words].
    pub lane_kinds: BTreeMap<LaneTrack, LaneKind>,
    /// Why the items of a laid out lane are shown by their plain fields only, where what shows them failed (TL-375).
    pub show_faults: BTreeMap<LaneTrack, Arc<str>>,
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
    pub snapped: Option<(SnapAsk, Option<Moment>)>,
    /// The clocks of the lanes that are not the view's, with their maps to it: the places the pointer may take (TL-396).
    pub fine: Arc<Vec<FineClock>>,
    /// The clocks and maps [Self::fine] was made of.
    fine_of: KeyedMaps,
    /// What the store says of each lane's track the request asked for, for its light (TL-243).
    pub statuses: BTreeMap<LaneTrack, StoreFacts>,
    /// The stretches of each lane on the view's clock that no run of its track recorded, within the project's
    /// tape (TL-277, TL-311); none for a lane without.
    pub unrecorded: BTreeMap<LaneTrack, Vec<UnrecordedMark>>,
    /// What the runs of a lane recorded and the stretches between, kept so a warm frame allocates nothing (TL-277).
    unrecorded_scratch: UnrecordedScratch,
    /// The project's tape on the view's clock and where its last known end lies along the axis (TL-311).
    pub tape: Option<(Tape, f64)>,
    /// The lanes that are not whole, their bytes on another PC (TL-378); empty over files of this PC.
    pub away: BTreeMap<LaneTrack, AwayLane>,
    /// What the filter of each lane that has one says of it (TL-387).
    pub filters: BTreeMap<LaneTrack, Filtered>,
    /// The worst answer a read of the list got from another PC; None while every byte it asked for was here.
    pub missed: Option<Missed>,
}

/// The lane whose jumps a frame asks for and what they count from (TL-27, TL-297).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct JumpAsk {
    /// The lane's track.
    pub track: LaneTrack,
    /// The place on the view's clock they count from.
    pub from: Moment,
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
            from: view.step_from_moment()?,
            span_bits: view.window().span().get().to_bits(),
        })
    }
}

/// Where the jumps of a lane go (TL-27), as the layout read them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Jump {
    /// What they were asked for.
    pub ask: JumpAsk,
    /// The places they go to, or why the track did not read.
    pub ends: Result<NeighbourMoments, String>,
    /// The matches of the lane's filter on both sides, or why it has none (TL-387); None without a filter.
    pub matches: Option<Result<MatchEnds, NoMatch>>,
}

/// A lane group's clock without a map to the view's, and the window its lanes were laid out over (TL-23).
#[derive(Debug, Clone)]
pub(crate) struct OwnClock {
    /// The clock.
    pub clock: Clock,
    /// Its window: the view's span and offset in seconds, from the group's own origin.
    pub window: Window,
}

impl OwnClock {
    /// Its axis, as long as `main`.
    pub(crate) fn axis(&self, main: &TimeAxis) -> Option<TimeAxis> {
        let vp = Viewport::new(main.len_px())?;
        TimeAxis::new(&self.clock, self.window, vp, NO_SPANS, IdleMode::Folded).ok()
    }

    /// `span` of its clock on the view's, as many seconds into the window `r` was laid out over: where it is drawn.
    pub(crate) fn on_view(&self, r: &Request, span: TickSpan) -> Option<TickSpan> {
        let step = StepClock::Own { view: (&r.clock, r.window), lane: (&self.clock, self.window) };
        TickSpan::new(Tick(step.on_view(span.start().0)?), Tick(step.on_view(span.end().0)?))
    }
}

impl DrawList {
    /// The clock the lane of `track` counts as `r` laid it out, where its group has one of its own; none on the view's.
    pub(crate) fn own_clock(&self, r: &Request, track: LaneTrack) -> Option<&OwnClock> {
        let key = r.lanes.iter().find(|l| l.track == track)?.clock?;
        self.clocks.iter().find(|c| c.clock.key() == key)
    }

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
            turns: Default::default(),
            clocks: Vec::new(),
            pending: false,
            range_waits: false,
            easing: false,
            took: Duration::ZERO,
            bins_took: Duration::ZERO,
            lane_times: Vec::new(),
            words: BTreeMap::new(),
            words_of: DecodersRef::default(),
            offered: Vec::new(),
            lane_kinds: BTreeMap::new(),
            show_faults: BTreeMap::new(),
            jump: None,
            empty: None,
            converted: None,
            spans: Vec::new(),
            snapped: None,
            fine: Arc::default(),
            fine_of: Vec::new(),
            statuses: BTreeMap::new(),
            unrecorded: BTreeMap::new(),
            unrecorded_scratch: (Vec::new(), Vec::new()),
            tape: None,
            away: BTreeMap::new(),
            filters: BTreeMap::new(),
            missed: None,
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

/// An epoch with no run open.
fn nothing_open() -> Epoch {
    Epoch::new(Runs::default(), |runs| Readers::new(runs))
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
    /// The tracks that open into graphs of their numbers (TRK-9).
    splits: Splits,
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
    /// What makes coarse blocks of another PC exact, and the bytes a view may spend on it.
    refine: Refine,
    refine_bytes: u64,
    /// Called before and after each list laid out.
    around: Option<super::AroundLayout>,
    /// The layout leaves no marks, on the pool's threads too ([super::TimelineOptions::untraced]).
    untraced: bool,
    /// Lists laid out so far.
    lists: u64,
    /// The origin of the caches' time.
    started: Instant,
    /// What the frame reads for beside its lanes: heads, cards, the overview, the tape. A read of it never waits, and its
    /// opener opens the runs, on threads of the store where there is much to open (CORE-250).
    reads: FrameReads,
    /// What came over the link since the last list, where nothing else of the store changed.
    arrived: Arrived,
    /// [FrameReads::answered] and what had come at the last look at the store.
    heard: (u64, Came),
    /// What is kept of each lane laid out over files of another PC, or while runs are being opened; else empty.
    remotes: Remotes,
    /// The worst that a read lacked since [Self::came]: the lanes read again once some of it came.
    missed: Option<Missed>,
    came: Came,
    /// The worst that opening the epoch's runs lacked, and what had come before: they are taken again once some of it came.
    runs_missed: (Option<Missed>, Came),
}

/// What came of another PC since a list was laid out.
#[derive(Debug, Clone, Copy, Default)]
struct Arrived {
    /// Something did: the lanes that lacked some of it are laid out again.
    any: bool,
    /// Something that what is read beside the lanes lacked, or a run opened.
    besides: bool,
    /// The runs were opened again.
    reopened: bool,
}

/// What a frame reads for, in which no read waits and no run is opened that takes long.
#[derive(Clone)]
pub(crate) struct FrameReads {
    view: ReadView,
    opener: RunOpener,
}

impl FrameReads {
    pub(crate) fn new(store: &Store) -> Self {
        Self { view: ReadView::new(), opener: store.run_opener() }
    }

    /// What opens the runs of the frame.
    pub(crate) fn opener(&self) -> &RunOpener {
        &self.opener
    }

    /// [ReadView::take_missed] of the reads made here.
    pub(crate) fn take_missed(&self) -> Option<Missed> {
        self.view.take_missed()
    }

    /// [ReadView::answered] of the reads made here.
    pub(crate) fn answered(&self) -> u64 {
        self.view.answered()
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce() -> R) -> R {
        self.view.read(|| self.opener.read(f))
    }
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
        let came = store.came();
        Self {
            ctx: ctx.clone(),
            waker,
            sub,
            changed,
            changes: 0,
            catalogue,
            splits: Splits::default(),
            epoch: nothing_open(),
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
            refine: Refine::default(),
            refine_bytes: options.refine_bytes,
            around: options.around_layout,
            untraced: options.untraced,
            lists: 0,
            started: Instant::now(),
            reads: FrameReads::new(store),
            arrived: Arrived::default(),
            heard: (0, came),
            remotes: Remotes::default(),
            missed: None,
            came,
            // the first look opens them
            runs_missed: (None, came),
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

    /// Opens tracks into graphs of their numbers as `layout` says from the next look on (TRK-9), their types known to
    /// `decoders`; `alone` is the one lane shown, if one is.
    pub(crate) fn split(&mut self, layout: &LayoutOwned, decoders: &DecodersRef, alone: Option<LaneTrack>) {
        self.splits.ask(layout, decoders, alone);
    }

    /// Why the last look at the store left runs unopened: their tracks may come in as lanes. None once every run is open.
    pub(crate) fn runs_wait(&self) -> Option<Missed> {
        runs_wait((&self.catalogue, self.runs_missed.0), &self.epoch)
    }

    /// Takes in what the store changed since the last look: new items and samples of the runs being written, the
    /// catalogue's tracks, and the runs opened anew when their files or the puts moved. `list` takes the tracks.
    pub(crate) fn follow(&mut self, store: &Store, list: &mut DrawList) {
        self.reads().read(|| self.follow_in(store, list));
    }

    /// [Self::follow], no read of it waiting.
    fn follow_in(&mut self, store: &Store, list: &mut DrawList) {
        if self.changed.swap(false, Ordering::AcqRel) {
            self.changes += 1;
            let changes = self.sub.take();
            let came = store.came();
            let answered = self.reads.answered();
            let (was_answered, was_come) = core::mem::replace(&mut self.heard, (answered, came));
            self.reads.opener.begin();
            self.missed = self.missed.max(self.reads.take_missed());
            self.epoch.with_dependent_mut(|_, readers| readers.changed(store));
            // a failed snapshot leaves the catalogue as it was; the next change tries again
            let moved = self.catalogue.refresh(store, &changes).unwrap_or(false);
            self.tape.changed(moved, &changes);
            let touched = moved || self.epoch.borrow_owner().touched(&changes) || self.pins_changed;
            // told of bytes that came or of runs that opened alone: a lane that lacked none of them stays as it is
            let only_came =
                !store.is_file_system() && !touched && changes.is_empty() && !self.epoch.with_dependent(|_, r| r.is_following());
            self.stale |= !only_came;
            self.arrived.any = true;
            // bytes that lanes asked for, or others, say nothing of what is read beside the lanes
            let besides = !only_came || answered != was_answered || was_come.may_read_on(came, Some(Missed::Opening));
            self.arrived.besides |= besides;
            // what a read beside the lanes made of bytes that were not here is not kept once some of them came
            let again = besides && self.came.may_read_on(came, self.missed);
            let (runs_missed, runs_came) = self.runs_missed;
            let runs_again = besides && runs_came.may_read_on(came, runs_missed);
            if again {
                (self.missed, self.came) = (None, came);
                self.tape.again();
                self.splits.again();
                list.spans.clear();
                list.hovered.whole = None;
                self.epoch.with_dependent_mut(|_, readers| readers.forget_besides());
            }
            if touched {
                self.reads.opener.renew();
            }
            if touched || runs_again {
                self.missed = self.missed.max(self.reads.take_missed());
                self.open_runs(store, touched);
                self.arrived.reopened = true;
                self.runs_missed = (self.reads.take_missed(), came);
                self.reads.opener.let_go();
            } else if again && !only_came {
                self.renew_readers();
            }
        }
        let Self { epoch, catalogue, splits, .. } = self;
        let tracks = epoch.with_dependent_mut(|_, readers| splits.follow(store, readers, catalogue.tracks()));
        if !Arc::ptr_eq(&list.tracks, &tracks) {
            // a lane that draws items one frame and a graph of them the next keeps its id, not what was drawn
            let was = core::mem::replace(&mut list.tracks, Arc::clone(&tracks));
            let kept = |t: LaneTrack| tracks.get(t).is_some() && tracks.field(t).is_some() == was.field(t).is_some();
            list.lanes.retain(|t, _| kept(*t));
            list.icon_rows.retain(|t, _| kept(*t));
            list.words.retain(|t, _| kept(*t));
            list.lane_kinds.retain(|t, _| kept(*t));
            self.bins.retain(|t, _| kept(*t));
            self.stale = true;
        }
    }

    /// Takes the runs of the catalogue's tracks into a new epoch: those open are taken as they are, unless their files
    /// changed. The runs being written are read on from where they were, unless the project was `touched`.
    fn open_runs(&mut self, store: &Store, touched: bool) {
        let _marked = logweaver_marks::span!("timeline.runs.open");
        let followed = self.epoch.with_dependent_mut(|_, readers| readers.take_followed());
        // what the epoch read is let go before the runs are opened again
        self.epoch = nothing_open();
        let runs = Runs::open(store, self.catalogue.tracks(), &self.pinned);
        self.epoch = Epoch::new(runs, |runs| {
            if touched {
                Readers::new(runs)
            } else {
                Readers::with_followed(runs, followed)
            }
        });
        self.pins_changed = false;
        self.quiet.changed();
    }

    /// Has the lanes read again over the runs that are open.
    fn renew_readers(&mut self) {
        let mut was = core::mem::replace(&mut self.epoch, nothing_open());
        let (followed, ranges) = was.with_dependent_mut(|_, readers| (readers.take_followed(), readers.take_part_ranges()));
        self.epoch = Epoch::new(was.into_owner(), |runs| Readers::with_followed(runs, followed).with_part_ranges(ranges));
    }

    /// What the frame reads for beside its lanes.
    pub(crate) fn reads(&self) -> FrameReads {
        self.reads.clone()
    }

    /// Gives each run the track of `facts` shows to `f`, with the run's place on the track's clock where it counts another
    /// ([Readers::each_run]).
    pub(crate) fn each_run(&self, facts: &TrackFacts, f: &mut dyn FnMut(RunId, Option<&LayerPlace>)) {
        self.epoch.with_dependent(|_, readers| readers.each_run(facts, f));
    }

    /// How many changes of the store were taken in: what was read at another count may be old.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Where no track of the catalogue and none of `banks` has data on the view's clock `to` (TL-50), found again only
    /// after a change of the store's timeline, of `banks` or of `to`.
    pub(in crate::widget) fn quiet(&mut self, to: ClockKey, banks: &[BankData]) -> &Arc<Spans> {
        self.quiet.spans((self.epoch.borrow_owner(), self.catalogue.tracks(), banks), &mut self.routes, to)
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
        let is_same = self.laid.as_ref() == Some(r);
        // the lanes laid out again, where the others stay as they are
        let mut due = None;
        if !self.stale && !store.is_file_system() && (self.arrived.any || list.pending || list.easing) && self.only_hover_moved(r) {
            let lanes = self.due_lanes(store, r, list);
            let besides = self.arrived.besides || self.refine.is_answered();
            if besides || list.pending || list.easing || !lanes.is_empty() {
                due = Some(lanes);
            } else {
                self.arrived = Arrived::default();
            }
        }
        let is_settled = !self.stale && !self.arrived.any && !list.pending && !list.easing;
        if is_settled && is_same {
            if self.refine.is_due() {
                self.refine(list);
            }
            return false;
        }
        let _marked = logweaver_marks::span!("timeline.list.layout", lanes: u64 = r.lanes.len());
        let started = Instant::now();
        if is_settled && self.only_hover_moved(r) {
            self.read_hovered(store, r, list);
            self.filter_again(store, r, list);
            if self.refine.is_due() {
                self.refine(list);
            }
            list.took = started.elapsed();
            return true;
        }
        if let Some(around) = self.around {
            (around.before)();
        }
        if due.is_none() && self.arrived.any && !self.arrived.reopened && !store.is_file_system() {
            // what a lane read of bytes that were not here is not kept once some came
            self.renew_readers();
        }
        self.lists += 1;
        let Self {
            ctx,
            epoch,
            axis,
            bins,
            glyphs,
            ranges,
            own,
            routes,
            tape,
            remotes,
            ..
        } = self;
        let waits = runs_wait((&self.catalogue, self.runs_missed.0), epoch);
        let is_away = !store.is_file_system() || waits.is_some();
        if !is_away {
            *remotes = Remotes::default();
        }
        let mut front = BTreeSet::new();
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
            untraced: self.untraced,
            series: self.series_budget,
            now: self.started.elapsed(),
            ease,
            remotes: is_away.then_some(remotes),
            front: &mut front,
            reads: &self.reads.view,
            due: due.as_ref(),
        };
        epoch.with_dependent_mut(|_, readers| lay_out(store, ctx, readers, lanes, r, list));
        self.reads.opener.put_first(front);
        self.missed = self.missed.max(list.missed);
        list.missed = list.missed.max(waits);
        list.took = started.elapsed();
        match &mut self.laid {
            Some(laid) => laid.copy_from(r),
            None => self.laid = Some(r.clone()),
        }
        (self.stale, self.arrived) = (false, Arrived::default());
        if is_away {
            self.refine(list);
        } else {
            self.refine.stop();
        }
        if let Some(around) = self.around {
            (around.after)();
        }
        true
    }

    /// The lanes of `r`, the request laid out last, that lacked something that came since, and those still on their way
    /// to what they show, each with every lane that shares its value range. What was read for the first is read again.
    fn due_lanes(&mut self, store: &Store, r: &Request, list: &DrawList) -> BTreeSet<LaneTrack> {
        let Self { epoch, remotes, refine, arrived, reads, .. } = self;
        let Arrived { besides, reopened, .. } = *arrived;
        let (mut due, mut again) = (BTreeSet::new(), BTreeSet::new());
        let mut reads_others = false;
        for ask in &r.lanes {
            let Some(lane) = remotes.lanes.get(&ask.track) else {
                due.insert(ask.track);
                continue;
            };
            let row = remotes.rows.get(&ask.track);
            let is_away = list.away.contains_key(&ask.track);
            let facts = list.tracks.stored(ask.track);
            let waits = || epoch.with_dependent(|_, readers| not_open(readers, &list.tracks, r, ask));
            let came = lane.is_answered()
                || row.is_some_and(RemoteLane::is_answered)
                // its axis is found beside the lanes
                || (besides && ask.clock.is_some())
                || (besides && facts.is_some() && lane.may_show_opened(&waits(), is_away))
                || list.lanes.get(&ask.track).is_some_and(|body| refine.may_show_more(ask.track, body))
                || facts.is_some_and(|f| {
                    let late = || epoch.with_dependent_mut(|_, readers| readers.late_came(store, f));
                    lane.view().read(|| reads.opener.read(late))
                });
            if came {
                again.extend([ask.track.track].into_iter().chain(facts.map(|f| f.id)));
                reads_others |= ask.icons_px > 0.0 || ask.clock.is_some() || reads_beside(r, ask, list);
            }
            if came || lane.is_moving {
                due.insert(ask.track);
            }
        }
        let keys: BTreeSet<RangeKey> = r.lanes.iter().filter(|a| due.contains(&a.track)).filter_map(|a| a.range).collect();
        due.extend(r.lanes.iter().filter(|a| a.range.is_some_and(|k| keys.contains(&k))).map(|a| a.track));
        if reads_others && !reopened {
            self.renew_readers();
        } else if !again.is_empty() {
            self.epoch.with_dependent_mut(|_, readers| readers.forget(&again));
        }
        due
    }

    /// Whether the times of coarse blocks are on their way or still to be asked for.
    pub(crate) fn refining(&self) -> bool {
        self.refine.is_refining()
    }

    /// Asks for the times the coarse blocks of `list` lack, once its lanes are drawn and the view stands still.
    fn refine(&mut self, list: &DrawList) {
        let Self { ctx, epoch, axis, refine, laid, refine_bytes, .. } = self;
        let Some(axis) = axis.as_ref() else { return };
        refine.follow(ctx.cumulative_frame_nr(), axis);
        // first the lanes, whose bytes they would come beside
        if list.missed.is_some() {
            return;
        }
        let pointer = laid.as_ref().and_then(|r| r.hover.as_ref()).map(|h| h.along).filter(|along| *along > 0.0);
        epoch.with_dependent(|_, readers| {
            let lanes = list.lanes.iter().map(|(t, body)| (*t, body));
            refine.look((ctx.cumulative_frame_nr(), axis, pointer, *refine_bytes), lanes, |lane, f| {
                if let Some(layers) = readers.layers(lane) {
                    f(EventLayers::Many(layers));
                }
            });
        });
        if refine.is_due() {
            self.waker.wake();
        }
    }

    /// Whether `r` asks for what was laid out last but for the items under the pointer, or beside it where none is, and
    /// for the lanes' filters. It leaves the request laid out last asking for those of `r`.
    fn only_hover_moved(&mut self, r: &Request) -> bool {
        let Some(laid) = &mut self.laid else { return false };
        laid.hover.clone_from(&r.hover);
        laid.empty = r.empty;
        laid.filters.clone_from(&r.filters);
        laid == r
    }

    /// Reads the items under or beside the pointer that `r` names into `list`, whose lanes stay as they are (TL-219).
    fn read_hovered(&mut self, store: &Store, r: &Request, list: &mut DrawList) {
        let Self { epoch, axis, own, routes, .. } = self;
        let Some(axis) = axis.as_ref() else { return };
        let tracks = &Arc::clone(&list.tracks);
        let at = HoverAxis::of(r, tracks, (axis, own), (&list.clocks, routes)).map(HoverAt::Pointer);
        epoch.with_dependent_mut(|_, readers| {
            // its items may be others now, or decode anew
            list.hovered.whole = None;
            hover(store, (readers, tracks), (r, r.hover_digits()), (r.hover.as_ref(), at), &mut list.hovered);
            list.empty = jump(store, (readers, tracks), (r, &list.clocks), routes, r.empty);
        });
    }

    /// What `f` makes of the layers `lane` is laid out from, as `r` asks for it; None where they do not read.
    pub(crate) fn with_layers<R>(
        &mut self,
        store: &Store,
        (r, tracks): (&Request, &Tracks),
        lane: LaneTrack,
        f: impl FnOnce(EventLayers<'_, '_>) -> Result<R, StoreError>,
    ) -> Option<R> {
        let facts = tracks.stored(lane).filter(|f| matches!(f.kind, TrackShape::Events { .. }))?;
        let instead = r.instead.iter().find(|(t, _)| *t == lane).map(|(_, run)| *run);
        let (reads, epoch) = (self.reads(), &mut self.epoch);
        reads
            .read(|| epoch.with_dependent_mut(|_, readers| readers.with_layers(store, (facts, lane.run.or(instead)), f)))
            .ok()?
            .ok()
    }

    /// The items at the ordinals `ordinals` of `lane` by the runs that hold them, in no order; none where they do not read.
    pub(crate) fn named(
        &mut self,
        store: &Store,
        (r, tracks): (&Request, &Tracks),
        (lane, ordinals): (LaneTrack, &core::ops::Range<u64>),
    ) -> Vec<ItemRef> {
        let items = self.with_layers(store, (r, tracks), lane, |layers| layers.items(ordinals)).unwrap_or_default();
        items.into_iter().map(|(run, ordinal)| ItemRef { run, track: lane.track, ordinal }).collect()
    }

    /// The item at the ordinal `o` of `lane` by the run that holds it; None where it does not read.
    pub(crate) fn named_at(&mut self, store: &Store, by: (&Request, &Tracks), (lane, o): (LaneTrack, u64)) -> Option<ItemRef> {
        let (run, ordinal) = self.with_layers(store, by, lane, |layers| layers.item(o))??;
        Some(ItemRef { run, track: lane.track, ordinal })
    }

    /// The late item that the mark of one item with `ordinals` of `lane` shows ([EventLayers::unplaced]).
    pub(crate) fn unplaced(
        &mut self,
        store: &Store,
        (r, tracks): (&Request, &Tracks),
        (lane, ordinals): (LaneTrack, &core::ops::Range<u64>),
    ) -> Option<ItemRef> {
        let (run, ordinal) = self.with_layers(store, (r, tracks), lane, |layers| layers.unplaced(ordinals))??;
        Some(ItemRef { run, track: lane.track, ordinal })
    }

    /// The ordinal of `item` on `lane`; None where the lane does not show it.
    pub(crate) fn ordinal_of(&mut self, store: &Store, by: (&Request, &Tracks), lane: LaneTrack, item: &ItemRef) -> Option<u64> {
        if lane.track != item.track {
            return None;
        }
        self.with_layers(store, by, lane, |layers| layers.ordinal_of(item.run, item.ordinal))?
    }

    /// The lane that shows `item` and its ordinal there.
    pub(crate) fn lane_of(&mut self, store: &Store, (r, tracks): (&Request, &Tracks), item: &ItemRef) -> Option<(LaneTrack, u64)> {
        tracks
            .parts(item.track)
            .map(TrackFacts::lane)
            .find_map(|lane| Some((lane, self.ordinal_of(store, (r, tracks), lane, item)?)))
    }

    /// Reads the items `ordinals` of `track` with their decoded lines as `r` decodes them,
    /// [TOOLTIP_ITEMS_MAX](eventfull_view::decode::TOOLTIP_ITEMS_MAX) at most from the first, values with `digits`; none
    /// when they do not read. Their times are on `clock`.
    pub(crate) fn items(
        &mut self,
        store: &Store,
        (r, tracks, clock): (&Request, &Tracks, &Clock),
        (track, ordinals, digits): (LaneTrack, core::ops::Range<u64>, Digits),
    ) -> Hovered {
        let mut out = Hovered::default();
        let ask = HoverAsk::new(track, (ordinals, false), 0.0);
        let at = place_of(tracks, track, clock, &mut self.routes).ok().map(HoverAt::Named);
        let reads = self.reads();
        let epoch = &mut self.epoch;
        reads.read(|| {
            epoch.with_dependent_mut(|_, readers| hover(store, (readers, tracks), (r, digits), (Some(&ask), at), &mut out));
        });
        out
    }
}

/// Whether the lane of `ask` is drawn from other tracks than its own.
fn reads_beside(r: &Request, ask: &LaneAsk, list: &DrawList) -> bool {
    let is_plain =
        |body: &LaneBody| matches!(body, LaneBody::Events(_) | LaneBody::Packets(_) | LaneBody::Series(_) | LaneBody::Heatmap(_));
    r.instead.iter().any(|(t, _)| *t == ask.track)
        || ask.form == LaneForm::Icons
        || r.clips.iter().any(|(track, _)| *track == ask.track)
        || !list.lanes.get(&ask.track).is_none_or(is_plain)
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
    /// The bins are built without marks.
    untraced: bool,
    /// What a series lane may read per point.
    series: SeriesBudget,
    /// Time since the layout began.
    now: Duration,
    /// The wall time gone since the last frame, and how long a value range moves.
    ease: (Duration, Duration),
    /// What is kept of the lanes and of their icon rows over files of another PC, or while runs are being opened; else
    /// None.
    remotes: Option<&'a mut Remotes>,
    /// Takes the runs not open yet whose stretches are in view.
    front: &'a mut BTreeSet<RunId>,
    /// What everything beside the lanes reads for.
    reads: &'a ReadView,
    /// The lanes laid out, where the others stay as they are; None for all.
    due: Option<&'a BTreeSet<LaneTrack>>,
}

/// Takes the `lanes` drawn on `axis` before anything was away: they stay until what replaces them is here.
fn keep_drawn(kept: Option<&mut Remotes>, axis: Option<&TimeAxis>, r: &Request, lanes: &BTreeMap<LaneTrack, LaneBody>) {
    let (Some(kept), Some(axis)) = (kept.filter(|kept| kept.lanes.is_empty()), axis) else {
        return;
    };
    for ask in r.lanes.iter().filter(|a| a.clock.is_none()) {
        if let Some(body) = lanes.get(&ask.track) {
            kept.lanes.entry(ask.track).or_default().begin(axis, body);
        }
    }
}

/// Has the bins of the lanes of `r` that are not `due` stay as warm as if list number `list` laid them out.
fn keep_warm(bins: &mut BTreeMap<LaneTrack, LayerBins>, r: &Request, due: Option<&BTreeSet<LaneTrack>>, list: u64) {
    let Some(due) = due else { return };
    for ask in r.lanes.iter().filter(|a| !due.contains(&a.track)) {
        if let Some(built) = bins.get_mut(&ask.track).and_then(|b| b.built.as_mut()).filter(|b| b.list + 1 >= list) {
            built.list = list;
        }
    }
}

/// Notes that lane `track` is laid out in the next list too, where it `is_moving`.
fn note_moving(remotes: Option<&mut Remotes>, track: LaneTrack, is_moving: bool) {
    if let Some(remote) = remotes.and_then(|kept| kept.lanes.get_mut(&track)) {
        remote.is_moving |= is_moving;
    }
}

/// Drops the words of other decoders than those of `r`.
fn name_by(list: &mut DrawList, r: &Request) {
    if list.words_of != r.decoders {
        list.words.clear();
        list.words_of = r.decoders.clone();
    }
}

/// What of the lane of `ask` is not open yet.
fn not_open(readers: &Readers, tracks: &Tracks, r: &Request, ask: &LaneAsk) -> WaitsFor {
    let instead = r.instead.iter().find(|(t, _)| *t == ask.track).map(|(_, run)| *run);
    let facts = tracks.stored(ask.track);
    facts.map_or_else(WaitsFor::default, |f| readers.waits_for(f, ask.track.run.or(instead)))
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
        untraced,
        series,
        now,
        ease,
        mut remotes,
        front,
        reads,
        due,
    } = lanes;
    let is_due = |t: LaneTrack| due.is_none_or(|due| due.contains(&t));
    let asks: Cow<'_, [LaneAsk]> = match due {
        None => Cow::Borrowed(&r.lanes),
        Some(_) => r.lanes.iter().filter(|a| is_due(a.track)).copied().collect(),
    };
    let tracks = &Arc::clone(&list.tracks);
    (list.pending, list.range_waits) = (false, false);
    list.easing = false;
    list.jump = None;
    readers.pin(&r.edges, r.end, r.clock.key());
    readers.look_at(r.clock.key(), r.window.visible(&r.clock).ok());
    readers.follow(r.lanes.iter().map(|a| (a.track, a.follow)));
    convert::convert(store, (readers, tracks, routes), (r.convert.as_ref(), r.clock.key()), &mut list.converted);
    convert::item_spans(store, (readers, tracks), &r.spans, &mut list.spans);
    for b in bins.values_mut() {
        b.caches.iter_mut().for_each(|c| c.set_now(now));
    }
    keep_warm(bins, r, due, number);
    let Some(vp) = Viewport::new(r.along_px) else { return };
    keep_drawn(remotes.as_deref_mut(), axis.as_ref(), r, &list.lanes);
    let renewed = match axis {
        Some(a) => a.renew(&r.clock, r.window, vp, &r.idle.0.0, r.idle.1).is_ok(),
        None => TimeAxis::new(&r.clock, r.window, vp, &r.idle.0.0, r.idle.1).map(|a| *axis = Some(a)).is_ok(),
    };
    let Some(axis) = axis.as_ref().filter(|_| renewed) else { return };
    own_axes(store, readers, (tracks, r, vp), own, &mut list.clocks);
    if let Some(kept) = remotes.as_deref_mut() {
        turn(reads, kept, (axis, own), r);
        kept.begin_reads(is_due);
    }
    glyphs.use_font(ctx, &r.font.0);
    let glyphs = RefCell::new(glyphs);
    let width = |text: &str| Glyphs::text(&glyphs, ctx, text);
    share_ranges(store, readers, tracks, (&r.lanes, &asks, remotes.as_deref()), ranges);
    let mut budget = budget;
    let common = Common {
        main: axis,
        tracks,
        frame: r.frame(),
        width: &width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
        series,
    };
    list.lane_times.clear();
    let started = Instant::now();
    // what the lanes' own builds spent is not spent again by the list
    budget = budget.saturating_sub(build_bins(
        store,
        readers,
        (&common, &asks),
        (own, routes),
        (bins, budget, number),
        remotes.as_deref(),
        untraced,
    ));
    list.bins_took = started.elapsed();
    share_shown(&asks, ranges, |ask, shown| {
        let Some(facts) = tracks.get(ask.track).filter(|f| matches!(f.kind, TrackShape::Series { .. })) else {
            return;
        };
        let _marked = logweaver_marks::span!(Level::Debug, "timeline.lane.range", track: u64 = ask.track.track.0);
        let on = match ask.clock {
            None => Some(axis),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()),
        };
        let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
        let map = routes.get(tracks.clock_graph(), facts.run, facts.clock, to).map_err(LaneError::Route);
        let lane = (facts, f64::from(ask.across_px), None);
        if let Some(remote) = remotes.as_deref().and_then(|kept| kept.lanes.get(&ask.track)) {
            // what is drawn of a lane on another PC stays until the lane is whole
            let mut alone = LaneBody::default();
            let laid = remote
                .view()
                .read(|| on.map(|on| lay_out_lane(store, readers, (&common, on, map), (lane, ask), (&mut alone, &mut *bins, &mut budget))));
            match (laid, &alone, list.lanes.get(&ask.track)) {
                (Some(Ok(())), LaneBody::Series(lane), _) => shown.merge(lane.shown()),
                // the range stays the last whole lane's while its samples are not here
                (Some(Err(e)), _, Some(LaneBody::Series(lane))) if e.away(readers.away()).is_some() => shown.merge(lane.shown()),
                _ => {}
            }
            return;
        }
        let body = list.lanes.entry(ask.track).or_default();
        // a lane that fails adds nothing here; the loop below shows why
        let laid = on.map(|on| lay_out_lane(store, readers, (&common, on, map), (lane, ask), (&mut *body, &mut *bins, &mut budget)));
        if let (Some(Ok(())), LaneBody::Series(lane)) = (laid, &*body) {
            shown.merge(lane.shown());
        }
    });
    name_by(list, r);
    for (index, ask) in r.lanes.iter().enumerate() {
        let Some(facts) = tracks.get(ask.track) else { continue };
        if let Some(kept) = remotes.as_deref_mut().filter(|_| !is_due(ask.track)) {
            keep_lane(store, readers, (kept, tracks), ask.track, (&mut *front, &mut *list));
            continue;
        }
        let _marked = logweaver_marks::span!(Level::Debug, "timeline.lane.layout", index: u64, track: u64 = ask.track.track.0);
        Remotes::read(remotes.as_deref(), ask.track, || {
            name_lane(store, readers, (tracks, facts), &r.decoders.0, list);
            note_fault(store, readers, (facts, ask.digits), &r.decoders.0, &mut list.show_faults);
        });
        let started = Instant::now();
        let mut is_moving = false;
        let body = list.lanes.entry(ask.track).or_default();
        let opened = readers.away();
        let value = ask.range.and_then(|k| ranges.iter().find(|(r, _)| *r == k)).map(|(_, v)| v);
        let lane = (facts, f64::from(ask.across_px), value);
        let on = match ask.clock {
            None => Ok(axis),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()).ok_or(LaneError::NoClock),
        };
        // a lane of the view's group on another clock is drawn through its route to the view's clock
        let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
        let route = routes.get(tracks.clock_graph(), facts.run, facts.clock, to);
        if ask.icons_px > 0.0 && tracks.field(ask.track).is_none() {
            let row = list.icon_rows.entry(ask.track).or_default();
            // without the lane's clock the data row shows why; the icon row stays empty
            match on {
                Ok(on) => {
                    let remote = remotes.as_deref_mut().and_then(|kept| kept.rows.get_mut(&ask.track));
                    let lane = (facts, f64::from(ask.icons_px), value, ask.readout);
                    let along = (&common, on, counts(ask, r, &list.clocks), route);
                    if keep_icon_row(store, readers, along, lane, (row, remote)) {
                        is_moving |= is_pending(row, None);
                        list.pending |= is_moving;
                        list.range_waits |= is_range_waiting(row);
                    }
                }
                Err(_) => *row = LaneBody::Empty,
            }
        } else {
            list.icon_rows.remove(&ask.track);
        }
        // a lane of one run alone waits for that run, not for the track's others
        let stored = tracks.stored(ask.track).filter(|_| ask.track.run.is_none());
        let waiting = stored.map_or_else(Vec::new, |f| readers.waiting(f.lane()).to_vec());
        let not_open = remotes.as_deref().map(|_| not_open(readers, tracks, r, ask)).unwrap_or_default();
        let mut lay = |on: &TimeAxis, body: &mut LaneBody, fits: Option<&Extents>| {
            let fitted = fits.map(|e| ValueAxisState { fitted: Some(e.clone()), ..common.value.clone() });
            let common = Common { value: fitted.as_ref().unwrap_or(common.value), ..common };
            lay_out_lane(
                store,
                readers,
                (&common, on, route.map_err(LaneError::Route)),
                (lane, ask),
                (body, &mut *bins, &mut budget),
            )
        };
        let laid = match (on, remotes.as_deref_mut().and_then(|kept| kept.lanes.get_mut(&ask.track))) {
            (Ok(on), Some(remote)) => {
                let clock = counts(ask, r, &list.clocks);
                let mut in_view = BTreeSet::new();
                let waits = Waits::of(&waiting, (on, clock, route.ok().flatten()), &mut in_view);
                if opened.is_some() {
                    in_view.insert(facts.run);
                }
                front.extend(&in_view);
                remote.wait_for(not_open, in_view);
                remote.is_moving = is_moving;
                remote.lay_out((on, clock), body, (opened, waits), &mut lay)
            }
            (Ok(on), None) => lay(on, body, None).map(|()| None),
            // a lane group's clock is defined by a run that may not be open yet
            (Err(e), Some(_)) if e.away(opened).is_some() => Ok(None),
            (Err(e), _) => Err(e),
        };
        list.lane_times.push((ask.track, started.elapsed()));
        match laid {
            Ok(None) => {
                list.away.remove(&ask.track);
            }
            Ok(Some(lacks)) => {
                list.away.insert(ask.track, lacks);
                // what comes says when to lay it out again: nothing is read on, and no range moves, until then
                continue;
            }
            Err(e) => {
                list.away.remove(&ask.track);
                away::fail(body, e);
            }
        }
        let (is_easing, is_pending) = (ease_range(body, (ask, value), ease), is_pending(body, bins.get(&ask.track)));
        list.easing |= is_easing;
        list.pending |= is_pending;
        list.range_waits |= is_range_waiting(body);
        note_moving(remotes.as_deref_mut(), ask.track, is_easing || is_pending);
    }
    offer_numbers(store, readers, tracks, r, list);
    let axes = turns::Axes { main: axis, own, clocks: &list.clocks, routes };
    turns::read(store, readers, (&common, axes), r, &mut list.turns);
    statuses(store, (readers, tracks), r, &mut list.statuses);
    fine_clocks(store, (readers, tracks), r, routes, (&mut list.fine, &mut list.fine_of));
    let found = tape.find(store, (readers, tracks), routes, r.clock.key());
    list.tape = tape::laid(found, axis, &r.clock);
    let scratch = &mut list.unrecorded_scratch;
    unrecorded((readers, tracks, &list.statuses), (r, axis, found), routes, (&mut list.unrecorded, scratch));
    let at = HoverAxis::of(r, tracks, (axis, own), (&list.clocks, routes)).map(HoverAt::Pointer);
    hover(store, (readers, tracks), (r, r.hover_digits()), (r.hover.as_ref(), at), &mut list.hovered);
    filters::filter(store, readers, (r, tracks, axis), (own, routes, bins), list);
    list.jump = jump(store, (readers, tracks), (r, &list.clocks), routes, r.jump);
    list.empty = jump(store, (readers, tracks), (r, &list.clocks), routes, r.empty);
    list.snapped = r.snap.map(|ask| (ask, snap(store, (readers, tracks), (r, &list.clocks), routes, ask)));
    list.missed = remotes.and_then(|kept| {
        list.away.retain(|t, _| kept.lanes.contains_key(t));
        kept.missed(reads)
    });
}

/// Leaves lane `track` as it was laid out last, and says of it in `list` what its own layout would, its runs not open yet
/// that are in view in `front`.
fn keep_lane(
    store: &Store,
    readers: &mut Readers,
    (kept, tracks): (&mut Remotes, &Tracks),
    track: LaneTrack,
    (front, list): (&mut BTreeSet<RunId>, &mut DrawList),
) {
    let waits = |body: Option<&LaneBody>| body.is_some_and(is_range_waiting);
    list.range_waits |= waits(list.icon_rows.get(&track)) || (!list.away.contains_key(&track) && waits(list.lanes.get(&track)));
    list.lane_times.push((track, Duration::ZERO));
    if let Some(lane) = kept.lanes.get(&track) {
        front.extend(lane.front());
    }
    // what is read beside the lanes, such as for their lights, finds the layers the lane was laid out from
    if let Some(facts) = tracks.stored(track).filter(|f| matches!(f.kind, TrackShape::Events { .. }))
        && readers.layers(facts.lane()).is_none()
    {
        // one that does not read now said so in its own layout
        let _said = Remotes::read(Some(kept), track, || readers.reads(store, facts).is_ok());
    }
}

/// The worst that the tracks of `catalogue`, the opening of their runs, which `missed`, and the lanes of `epoch` wait for.
fn runs_wait((catalogue, missed): (&Catalogue, Option<Missed>), epoch: &Epoch) -> Option<Missed> {
    let lanes = epoch.with_dependent(|_, readers| readers.waits());
    catalogue.missed().max(missed).max(lanes)
}

/// Lays the icon row of `lane` out into `row` along `on`, which counts `clock`, a track on another clock drawn through
/// its route `map`, and through what is kept of it over files of another PC. The lane under it says what is not here. Whether the row is laid out anew, nothing of it away.
fn keep_icon_row(
    store: &Store,
    readers: &mut Readers,
    (common, on, clock, map): (&Common<'_>, &TimeAxis, &Clock, Result<Option<&Arc<ClockMap>>, RouteRefused>),
    lane: IconAsk<'_>,
    (row, remote): (&mut LaneBody, Option<&mut RemoteLane>),
) -> bool {
    let opened = readers.away();
    let mut lay = |on: &TimeAxis, row: &mut LaneBody, _: Option<&Extents>| {
        lay_out_icon_row(store, readers, (common, on, map.map_err(LaneError::Route)), lane, row)
    };
    let laid = match remote {
        Some(remote) => remote.lay_out((on, clock), row, (opened, Waits::default()), &mut lay).map(|away| away.is_none()),
        None => lay(on, row, None).map(|()| true),
    };
    laid.unwrap_or_else(|e| {
        away::fail(row, e);
        false
    })
}

/// Turns the lanes `r` asks for to the axes they are drawn on, main or a group's own, and lets go of the others with
/// what they asked for; what the frame `reads` beside them follows the view's axis `main`.
fn turn(reads: &ReadView, kept: &mut Remotes, (main, own): (&TimeAxis, &[OwnAxis]), r: &Request) {
    let Remotes { lanes, rows } = kept;
    let shown = |t: &LaneTrack| r.lanes.iter().any(|a| a.track == *t);
    lanes.retain(|t, _| shown(t));
    rows.retain(|t, _| r.lanes.iter().any(|a| a.track == *t && a.icons_px > 0.0));
    if r.lanes
        .iter()
        .filter(|a| a.clock.is_none())
        .any(|a| lanes.get(&a.track).is_some_and(|l| l.left(main)))
    {
        reads.renew();
    }
    for ask in &r.lanes {
        let on = match ask.clock {
            None => Some(main),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()),
        };
        let lane = lanes.entry(ask.track).or_default();
        if let Some(on) = on {
            lane.turn_to(on);
        }
        if ask.icons_px > 0.0 {
            let row = rows.entry(ask.track).or_default();
            if let Some(on) = on {
                row.turn_to(on);
            }
        }
    }
}

/// The clock the axis of lane `ask` counts: the view's, or its group's own among `own`.
fn counts<'a>(ask: &LaneAsk, r: &'a Request, own: &'a [OwnClock]) -> &'a Clock {
    let of_group = ask.clock.and_then(|k| own.iter().find(|c| c.clock.key() == k));
    of_group.map_or(&r.clock, |c| &c.clock)
}

/// Lists in `list` the numbers each open menu of `r` offers for an orientation.
fn offer_numbers(store: &Store, readers: &mut Readers, tracks: &Tracks, r: &Request, list: &mut DrawList) {
    list.offered.clear();
    for lane in &r.menus {
        let turns = list.words.get(lane).and_then(|w| w.orientation.as_ref());
        if let (Some(turns), Some(facts)) = (turns, tracks.stored(*lane)) {
            list.offered.push((*lane, readers.numbers_offered(store, (tracks, facts), &r.decoders.0, turns)));
        }
    }
}

/// Says in `list` what the track of `facts` is, once for each track and set of `decoders`.
fn name_lane(store: &Store, readers: &mut Readers, (tracks, facts): (&Tracks, &TrackFacts), decoders: &Arc<Decoders>, list: &mut DrawList) {
    let lane = facts.lane();
    let number = tracks.field(lane);
    let facts = number.map_or(facts, FieldFacts::stored);
    let known = list.words.get(&lane).and_then(|w| w.orientation.as_ref());
    // a track that does not read says so on its lane
    let turns = number
        .is_none()
        .then(|| readers.orientation(store, (tracks, facts), decoders, known).ok())
        .flatten();
    let draws_turns = turns.as_ref().is_some_and(|t| t.icon.is_some());
    // a convention put or taken away since says again whether an icon fits
    let same = |w: &TrackWords| match (&w.orientation, &turns) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    if !list.words.get(&lane).is_some_and(same)
        && let Ok(d) = readers.described(store, facts.run)
        && let Some(def) = d.track_by_id(facts.id)
    {
        let clock = d.clocks.values().find(|k| k.key() == facts.clock);
        let item = eventfull_view::inspect::words::item_type_name(def);
        let words = TrackWords {
            kind: match number {
                Some(f) if f.path.is_empty() => format!("graph · {item}"),
                Some(f) => format!("graph · {} of {item}", f.path),
                None => format!("{} · {item}", eventfull_view::inspect::words::kind_name(def)),
            },
            facts: eventfull_view::inspect::words::facts_line(def, clock),
            states: number.is_none() && def.repeat.state().is_some(),
            no_icon: number.is_some() || !(draws_turns || icons_fit(decoders, facts, IconTrack::of_def(def))),
            numbers: HeldNumbers::from(&graphs_of(decoders, (def, &d))),
            orientation: turns,
        };
        list.words.insert(lane, words);
        let items = match def.repeat.state() {
            _ if number.is_some() => LaneKind::Graph,
            _ if eventfull_view::clips::is_clip_track(def) => LaneKind::Clips,
            Some(_) => LaneKind::States,
            None => LaneKind::Events,
        };
        list.lane_kinds.insert(lane, LaneKind::of(facts, items));
    }
}

/// Notes in `faults` why the items of `facts`' track are shown by their plain fields only, where they are.
fn note_fault(
    store: &Store,
    readers: &mut Readers,
    (facts, digits): (&TrackFacts, Digits),
    decoders: &Arc<Decoders>,
    faults: &mut BTreeMap<LaneTrack, Arc<str>>,
) {
    let events = matches!(facts.kind, TrackShape::Events { .. });
    // a lane without decoders says itself why it does not read
    let fault = events
        .then(|| readers.decoders(store, facts, (decoders, digits)).ok())
        .flatten()
        .and_then(|d| LayerDecoders::Each(&d).fault());
    match fault {
        Some(why) => {
            faults.insert(facts.lane(), why);
        }
        None => {
            faults.remove(&facts.lane());
        }
    }
}

/// Fills `out` with what `store` says of the track of each lane `r` asks for, of those in its folded groups (TL-243,
/// TL-313) and of those inspected. A warm frame allocates nothing: entries are replaced in place, and lanes without a
/// light take none.
fn statuses(store: &Store, (readers, tracks): (&mut Readers, &Tracks), r: &Request, out: &mut BTreeMap<LaneTrack, StoreFacts>) {
    out.retain(|t, _| r.lanes.iter().any(|a| a.track == *t) || r.folded.contains(t) || r.inspected.contains(t));
    let unsaved = if store.has_unsaved() {
        store.unsaved_tracks()
    } else {
        BTreeMap::new()
    };
    let besides = r.folded.iter().chain(&r.inspected).copied();
    for t in r.lanes.iter().map(|a| a.track).chain(besides) {
        let Some(facts) = tracks.stored(t) else { continue };
        let f = readers.store_facts(store, tracks, facts, unsaved.contains_key(&facts.id));
        if f == StoreFacts::default() {
            out.remove(&t);
        } else {
            out.insert(t, f);
        }
    }
}

/// Clocks, each with its map to the view's.
type KeyedMaps = Vec<(ClockKey, Arc<ClockMap>)>;

/// The clocks of the lanes of `r` other than the view's, each with its map to it, into `fine`; those without one are left
/// out. They stay as they are while `of` says they came from the same maps, so a warm frame allocates nothing.
fn fine_clocks(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    r: &Request,
    routes: &mut Routes,
    (fine, of): (&mut Arc<Vec<FineClock>>, &mut KeyedMaps),
) {
    let to = r.clock.key();
    let mut count = 0;
    let mut same = true;
    for lane in &r.lanes {
        let Some(facts) = tracks.stored(lane.track).filter(|f| f.clock != to) else {
            continue;
        };
        let Ok(Some(map)) = routes.get(tracks.clock_graph(), facts.run, facts.clock, to) else {
            continue;
        };
        let is_it = |(k, m): &(ClockKey, Arc<ClockMap>)| *k == facts.clock && Arc::ptr_eq(m, map);
        if of.iter().take(count).any(is_it) {
            continue;
        }
        if !of.get(count).is_some_and(is_it) {
            same = false;
            of.truncate(count);
            of.push((facts.clock, Arc::clone(map)));
        }
        count += 1;
    }
    if same && count == of.len() {
        return;
    }
    of.truncate(count);
    let clock_of = |key: ClockKey, readers: &mut Readers| {
        let facts = r.lanes.iter().filter_map(|l| tracks.stored(l.track)).find(|f| f.clock == key)?;
        let described = readers.described(store, facts.run).ok()?;
        described.clocks.values().find(|k| k.key() == key).cloned()
    };
    let mut made = Vec::with_capacity(of.len());
    let mut all_read = true;
    for (key, map) in of.iter() {
        match clock_of(*key, readers) {
            Some(clock) => made.extend(FineClock::new(&clock, Arc::clone(map))),
            None => all_read = false,
        }
    }
    *fine = Arc::new(made);
    if !all_read {
        // a run still on another PC: its clock is asked for again at the next layout
        of.clear();
    }
}

/// The exact place of the sample or item start of the track of `ask` nearest its place on the view's clock; none when the track's clock
/// has no map to the view's or none that reaches there, the track has none or does not read (TL-156).
fn snap(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, own): (&Request, &[OwnClock]),
    routes: &mut Routes,
    ask: SnapAsk,
) -> Option<Moment> {
    let facts = tracks.stored_parts(ask.track).next()?;
    let clock = step_of(store, (&mut *readers, tracks), (r, own), routes, (facts, ask.from)).ok()?.step.clock;
    if matches!(clock, StepClock::Own { .. }) {
        return None;
    }
    readers.nearest(store, facts, &clock, ask.from).ok().flatten()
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
    let facts = tracks.stored(ask.track)?;
    let step = step_of(store, (readers, tracks), (r, own), routes, (facts, ask.from));
    let matches = filters::matches(store, (readers, tracks), r, ask.track, &step);
    let ends = step.and_then(|step| readers.neighbours(store, facts, &step).map_err(|e| said(&e)));
    Some(Jump { ask, ends, matches })
}

/// A step from `from` of the view's clock on the lane of `facts`, through its clock's map to the view's, or
/// by its group's window of `own` where it has none (TL-297).
fn step_of<'a>(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, own): (&'a Request, &'a [OwnClock]),
    routes: &mut Routes,
    (facts, from): (&TrackFacts, Moment),
) -> Result<StepMoment<'a>, String> {
    let described = readers.described(store, facts.run).map_err(|e| said(&e))?;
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
        let map = routes.get(tracks.clock_graph(), facts.run, facts.clock, r.clock.key()).map_err(|e| e.to_string())?;
        match map {
            Some(m) => StepClock::Mapped(LayerPlace::new(Arc::clone(m))),
            None => return Err("the track's clock has no map to the view's".to_owned()),
        }
    };
    let s_per_px = r.window.span().get() / r.along_px;
    let step = Step {
        from: from.floor(),
        view_ticks_per_px: s_per_px * ticks_per_second(&r.clock)?,
        lane_ticks_per_px: s_per_px * ticks_per_second(lane)?,
        clock,
    };
    Ok(StepMoment::new(step, from))
}

/// `e` for a person: of bytes on another PC only that they are on their way, or that it is not reached.
fn said(e: &LaneError) -> String {
    e.away(None).map_or_else(|| e.to_string(), |why| eventfull_view::away::words(why).to_owned())
}

/// The rate of `clock` as a float, or why it has none.
#[expect(clippy::cast_precision_loss, reason = "a distance on screen")]
fn ticks_per_second(clock: &Clock) -> Result<f64, String> {
    let rate = clock.ticks_per_second().ok_or("the track counts rows, not time")?;
    let (n, d) = rate.parts();
    Ok(n as f64 / d as f64)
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
    /// What the lane reads for, on whichever thread of the pool: its reads never wait. None over files of this PC.
    view: Option<&'a ReadView>,
    /// Whether the caches' budget ran out; true for bins that failed a read.
    pending: bool,
    /// The job leaves no marks: the pool's threads do not know that the list's own does not.
    untraced: bool,
}

impl BinsJob<'_, '_> {
    /// Builds the lane's bins as its layout would, in the lane's own view, for the list's build marked `cause`.
    fn run(&mut self, cause: Option<MarkId>) {
        let _untraced = self.untraced.then(logweaver_marks::suppress);
        let mut marked = logweaver_marks::span!(Level::Debug, "timeline.lane.bins", track: u64 = self.lane.track.track.0);
        marked.caused_by(cause);
        match self.view {
            Some(view) => view.read(|| self.build()),
            None => self.build(),
        }
    }

    fn build(&mut self) {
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

/// Builds the bins of the glyph and packet lanes `asks` that do not hold them: lanes new to the list,
/// back in it, or at another scale. Each such lane's bins are built on a thread of rayon's pool, the lanes taken by
/// work stealing, each within `budget`, and the frame goes on when all are done. Answers what they spent.
///
/// Nothing a lane draws depends on it or on the threads' order: a job reads the store and writes its own lane's bins,
/// and the lanes are laid out after it in the request's order, from those bins or building what is missing.
fn build_bins(
    store: &Store,
    readers: &mut Readers,
    (c, asks): (&Common<'_>, &[LaneAsk]),
    (own, routes): (&[OwnAxis], &mut Routes),
    (bins, budget, list): (&mut BTreeMap<LaneTrack, LayerBins>, u64, u64),
    remotes: Option<&Remotes>,
    untraced: bool,
) -> u64 {
    let marked = logweaver_marks::span!(Level::Debug, "timeline.bins.build", cold: u64 = _);
    let mut cold: Vec<ColdLane<'_>> = Vec::new();
    for ask in asks {
        cold.extend(Remotes::read(remotes, ask.track, || {
            cold_lane(store, readers, (c, ask), (own, routes), (bins, list))
        }));
    }
    if cold.is_empty() {
        return 0;
    }
    cold.sort_by_key(|l| l.track);
    cold.dedup_by_key(|l| l.track);
    let lanes = cold.len();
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
            orientation: c.frame.orientation,
            view: remotes.and_then(|kept| kept.lanes.get(track)).map(RemoteLane::view),
            pending: true,
            untraced,
        };
        jobs.push((job, built));
    }
    let cause = marked.id();
    jobs.par_iter_mut().for_each(|(job, _)| job.run(cause));
    let mut spent = 0u64;
    for (job, built) in jobs {
        spent = spent.saturating_add(job.caches.iter().map(BinCache::spent).sum());
        if job.pending {
            // built on by the lists after this one
            *built = None;
        }
    }
    logweaver_marks::end_span!(marked, cold = lanes);
    spent
}

/// The lane of `ask` where its bins are to be built for list number `list`; None where it holds them or has none.
fn cold_lane<'a>(
    store: &Store,
    readers: &mut Readers,
    (c, ask): (&Common<'a>, &LaneAsk),
    (own, routes): (&'a [OwnAxis], &mut Routes),
    (bins, list): (&mut BTreeMap<LaneTrack, LayerBins>, u64),
) -> Option<ColdLane<'a>> {
    let facts = c.tracks.get(ask.track)?;
    let axis = match ask.clock {
        None => c.main,
        Some(k) => own.iter().find(|o| o.key == k)?.axis.as_ref()?,
    };
    let kind = bins_of(store, readers, (c, facts), ask).ok()??;
    let lane = bins.entry(facts.lane()).or_default();
    // whether the decoders gave up is told by the lane's own layout; warming keeps what it said
    let failed = lane.failed;
    lane.sync(readers.layer_runs(facts), (&c.frame.decoders.0, ask.digits, failed));
    let now = Built { s_per_px: axis.s_per_px(), list };
    let warm = lane.built.is_some_and(|b| b.s_per_px == now.s_per_px && b.list + 1 >= list);
    lane.built = Some(now);
    if warm || readers.reads(store, facts).is_err() {
        return None;
    }
    let described = readers.described(store, facts.run).ok()?;
    // a lane of the view's group on another clock builds its bins through its route, as its layout reads them
    let to = if ask.clock.is_none() { c.frame.clock.key() } else { facts.clock };
    let map = routes.get(c.tracks.clock_graph(), facts.run, facts.clock, to).ok()?;
    Some(ColdLane {
        track: facts.lane(),
        axis,
        described,
        clock: facts.clock,
        map: map.map(|m| (Arc::clone(m), c.frame.clock)),
        across_px: f64::from(ask.across_px),
        kind,
    })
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
    if c.frame.orientation == Orientation::Vertical && packets(store, readers, (c, facts), ask.look)? {
        return Ok(Some(BinsLane::Rows(ask.rows)));
    }
    Ok(def.is_none_or(|d| d.repeat.state().is_none()).then_some(BinsLane::Glyphs))
}

/// A lane group on a clock without a map to the view's, as the layout keeps it (TL-23).
pub(super) struct OwnAxis {
    pub(super) key: ClockKey,
    /// Its first item, once found: the tick at the run's start on the view's axis.
    origin: Option<Tick>,
    /// Its axis for the request served last, kept for its room.
    pub(super) axis: Option<TimeAxis>,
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
    let is_of_view = |key: ClockKey| r.own_clocks.iter().any(|(c, _)| c.key() == key);
    own.retain(|o| r.lanes.iter().any(|a| a.clock == Some(o.key)) || is_of_view(o.key));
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
            let of_views = r.own_clocks.iter().find(|(c, _)| c.key() == key).map(|(_, t)| *t);
            o.origin = first_tick(store, readers, tracks, (&r.lanes, key)).into_iter().chain(of_views).min();
        }
        let Some(facts) = tracks.get(ask.track) else { continue };
        let Ok(described) = readers.described(store, facts.run) else {
            continue;
        };
        let Some(clock) = described.clocks.values().find(|k| k.key() == key) else {
            continue;
        };
        own_axis(o, clock, (r, main_off, vp), out);
    }
    for (clock, start) in &r.own_clocks {
        // a track's lane of the group laid it out above
        if r.lanes.iter().any(|a| a.clock == Some(clock.key())) {
            continue;
        }
        let at = own.iter().position(|o| o.key == clock.key()).unwrap_or_else(|| {
            own.push(OwnAxis { key: clock.key(), origin: None, axis: None });
            own.len() - 1
        });
        let Some(o) = own.get_mut(at) else { continue };
        o.origin = Some(*start);
        own_axis(o, clock, (r, main_off, vp), out);
    }
}

/// Lays out the axis of the group `o` on its clock for the window of `r`, which starts `main_off` from the run's start,
/// and lists its window in `out`.
fn own_axis(o: &mut OwnAxis, clock: &Clock, (r, main_off, vp): (&Request, FloatSecs, Viewport), out: &mut Vec<OwnClock>) {
    let anchor = AxisAnchor::new(o.key, o.origin.unwrap_or(Tick(0)));
    let Ok(window) = Window::new(anchor, r.window.start() - main_off, r.window.span()) else {
        o.axis = None;
        return;
    };
    let renewed = match &mut o.axis {
        Some(a) => a.renew(clock, window, vp, NO_SPANS, IdleMode::Folded).is_ok(),
        None => TimeAxis::new(clock, window, vp, NO_SPANS, IdleMode::Folded).map(|a| o.axis = Some(a)).is_ok(),
    };
    if !renewed {
        o.axis = None;
    }
    match out.iter_mut().find(|c| c.clock.key() == o.key) {
        Some(c) => {
            if c.clock != *clock {
                c.clock.clone_from(clock);
            }
            c.window = window;
        }
        None => out.push(OwnClock { clock: clock.clone(), window }),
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
