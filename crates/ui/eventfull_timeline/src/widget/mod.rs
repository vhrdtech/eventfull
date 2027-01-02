//! The timeline over a store: lanes from the track catalogue, laid out and drawn in the frame, in the [window].
//!
//! [Timeline] follows the store: each frame takes in what the store changed, keeps the
//! [track catalogue](eventfull_store::Catalogue), lays out the lanes in view and draws them (TL-181). A frame draws
//! what the store held as it began, on its own window. Lanes are rebuilt only when the catalogue's version or the
//! layout moves, never on new items, and the scroll keeps the first lane in view where it was. Lane bodies go to the app's [SurfaceProvider]; the texts over them are drawn here.
//!
//! An overlay lane (TRK-18) hands the provider a body per track it draws, its host's first. Its head lists them as
//! chips, each with its value at the cursor; a click on a chip makes that track the one the pointer reads.
//!
//! A lane's head shows the host's note on its track while the pointer rests on the name (TL-134); a drag on its lower
//! edge sets its size in the layout, and a double-click there resets it (TL-135).

mod applies;
mod bank_reach;
mod banks;
mod bar;
mod calm;
pub(crate) mod clips;
mod comments;
mod convert;
mod edit;
mod expected;
mod filtered;
mod fold;
pub(crate) mod head;
mod head_extras;
mod head_facts;
mod heads;
mod hidden;
mod highlight;
mod hover;
mod hovered;
mod info;
pub(crate) mod info_card;
pub(crate) mod info_read;
mod inspect;
mod jump;
pub(crate) mod keep;
mod lane_card;
mod lane_id;
mod lane_menu;
mod layers;
mod lineage;
pub(crate) mod list;
mod motion;
mod moved;
mod no_data;
mod organize;
mod overview;
mod pair;
pub(crate) mod pictures;
mod pinned;
mod quiet;
pub(crate) mod ranges;
mod request;
mod rows_note;
mod select;
mod settings;
mod shape;
mod sources;
pub(crate) mod splits;
mod status;
mod strip;
mod tape;
mod thing;
mod time_pin;
mod transport;
pub(crate) mod turns;
mod under;
mod unhide;
mod unrecorded;
mod unsaved;
mod views;
mod window_path;
mod zero_tip;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use egui::{Align2, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, layers::ShapeIdx, vec2};
use eventfull_core::{EntryRef, ItemRef, RunId, TrackId};
use eventfull_store::LaneTrack;
use eventfull_store::{ItemTimes, Store, TrackShape, Tracks};
use eventfull_time::{ClockKey, FloatSecs, Moment, Rounding, Tick, TickSpan};
use eventfull_view::arrange::{self, Arrangement, HeadStep, Hit, Input, LaneSize, NarrowRuler, Slot, SlotKind};
use eventfull_view::lanes::Lanes;
use eventfull_view::tape::TapeEnds;
use eventfull_view::unrecorded::{UnrecordedMark, along};
use eventfull_view::{
    CursorBy, Highlight, LaneDef, LayoutOwned, NO_SPANS, Orientation, PlayClock, SelectionError, SystemPlayClock, TimeAxis, ViewState,
    Viewport, WindowError,
};
use eventfull_view::{GroupKeyOwned, LaneMotion};

use crate::inspector::Inspector;
use crate::lane::layout::{DecodersRef, LaneAsk, LaneBody};
use crate::lane::reads::Edge;
pub use crate::lane::reads::LaneError;
use crate::lane::refine::REFINE_BYTES_PER_VIEW;
use crate::lane::shade::Filtered;
use applies::LaneKind;
pub use comments::ThreadPart;
pub use edit::{EditEvent, paint_drawing, paint_on_picture};
use eventfull_view::decode::{Decoders, Tooltip};
use eventfull_view::events::{Checked, Mark, row_px};
use eventfull_view::frames::FrameSource;
use eventfull_view::heatmap::{ColourMap, HeatmapFloor, LevelScale, LevelSpan, LevelsShown};
use eventfull_view::icons::{IconLane, LaneForm};
use eventfull_view::series::{Channels, SeriesBudget};
pub use expected::ExpectedLane;
pub use head_facts::{HeadFact, HeadFacts};
use heads::HeadRow;
pub use heads::{
    HeadExtras, LANE_ACROSS_MAX_TIMES_VIEW, LANE_ACROSS_MIN_PX, LaneAction, LaneActionChosen, LaneActions, LaneNote, LaneNotes, LaneResize,
    ViewResize,
};
use hovered::HoverAsk;
pub use hovered::PointedItems;
pub use jump::JUMP_REACH_PX;
pub use keep::keep_labels;
use lane_card::LanePointed;
pub use lane_id::LaneId;
pub use lane_menu::{FOLD_LANE_LABEL, LaneActionControl, LaneActionGroup, LaneInput, LanePicture, PicturePart, PicturePoint};
use layers::{Colours, Drawn, Part};
pub use lineage::LinkDrawn;
pub use list::BIN_BUILD_COST_PER_LIST;
use list::{DrawList, JumpAsk, ListLayout, Request};
pub use pair::PairOver;
pub use pinned::{COPY_LABEL, GO_TO_LABEL, PINNED_CARDS_MAX, PINNED_WIDTH_PX_MAX, PastEdge, PinLine, PinnedAt, UNPIN_LABEL};
pub(crate) use settings::popover_open as settings_open;
pub use settings::{
    FOLD_AGAIN_LABEL, FOLD_LANES_LABEL, FOLDED_LABEL, FOLDED_SIZE_LABEL, HEADS_CHOICE_LABEL, LINK_WINDOWS_LABEL, PAGE_LABEL,
    PICK_FROM_LABEL, SCROLL_LABEL, SETTINGS_LABEL, SWEEP_LABEL, TRUE_TIME_LABEL,
};
pub use shape::{SelectionActions, menu_labels as selection_menu_labels};
pub use sources::{BADGE_LABEL, ColourHook, OPEN_ALONE_LABEL, OpenedProject, PEEK_EXTRA_LABEL, PEEK_INSTEAD_LABEL, PEEK_TOP_LABEL};
pub use transport::{Click, CursorMove};
use turns::TurnPointed;
pub use under::{UNDER_ITEMS_MAX, Under, UnderItem, UnderTrack, UnderValues};
pub use unrecorded::ComputedOver;
pub use unsaved::{DISCARD_LABEL, SAVE_LABEL, UNSAVED_TIP, UnsavedChosen};
pub use window_path::PathOver;

use crate::active::{Standing, TimelineId};
use crate::card::ItemsCard;
use crate::head::{HeadIcon, HeadState};
use crate::kept::Kept;
use crate::lane_view::{COMMENTS_VIEW, ViewHit};
use crate::models::ModelProvider;
use crate::signals::{FineClocks, SignalRuns};
use crate::surface::{Beside, Body, Layer, Surface, SurfaceProvider};
use crate::theme::Theme;
use crate::widget::bank_reach::BanksData;
use crate::window::sweep::{Copied, Swept};
use crate::window::{self, HeadsAsk, LaneContent, LaneDrag, Marker, WindowInput};
use crate::{events, series};

/// A lane's width with time running down, unless the layout sets one.
const LANE_COLUMN_PX: f32 = 110.0;
/// The line along the top of the active timeline while several are shown (TL-316).
const ACTIVE_LINE_PX: f32 = 2.0;
/// A packet lane's width with time running down, unless the layout sets one: frame v01's can0.frames.
pub const PACKET_COLUMN_PX: f32 = 384.0;

/// The least a lane drawn as icons and data leaves its data row, in points, however large its icon row is set
/// (TL-186).
pub const PAIR_DATA_MIN_PX: f32 = 12.0;

/// How a timeline runs.
#[derive(Debug, Clone, Copy)]
pub struct TimelineOptions {
    /// What one draw list may spend building event lanes' bins from the store, in items walked (TL-94); lanes not
    /// built by then draw the store's segments, and the next list builds on.
    pub bin_build_cost: u64,
    /// What a series lane may read per point of its length in one frame: summary nodes and bytes of raw samples
    /// (TL-172).
    pub series_budget: SeriesBudget,
    /// Bytes one view may fetch from another PC to make its coarse blocks exact once it stands still (TL-378), 4 MiB
    /// unless said otherwise; 0 for none. What it does not reach stays coarse ([Timeline::lane_coarse]).
    pub refine_bytes: u64,
    /// What a test or a benchmark counts of the layout alone, its allocations for one.
    pub around_layout: Option<AroundLayout>,
    /// The timeline's own work leaves no marks (TL-382): for one that shows the trace those marks go into, which would
    /// else show itself. Off by default. The store's own marks are turned off by `ProjectOptions::marks`.
    pub untraced: bool,
}

/// Called on the UI thread around each list laid out.
#[derive(Debug, Clone, Copy)]
pub struct AroundLayout {
    /// Right before the layout.
    pub before: fn(),
    /// Right after it.
    pub after: fn(),
}

impl Default for TimelineOptions {
    fn default() -> Self {
        Self {
            bin_build_cost: BIN_BUILD_COST_PER_LIST,
            series_budget: SeriesBudget::default(),
            refine_bytes: REFINE_BYTES_PER_VIEW,
            around_layout: None,
            untraced: false,
        }
    }
}

/// What a frame of the timeline shows besides the store's lanes.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    /// The project's name or source, such as a URL: the overview's head cell shows it, "eventfull" where it is empty.
    pub title: &'a str,
    /// The reference clock's name in the ruler's head.
    pub clock_name: &'a str,
    /// Point markers.
    pub markers: &'a [Marker<'a>],
    /// The run's extent: what the overview strip spans, where play ends and from where lanes mark what was not recorded.
    /// Fit all and a double-click fit where the store's data lies instead (TL-139), this only where that is not known.
    pub run: Option<TickSpan>,
    /// How a narrow window draws the ruler (S3).
    pub narrow_ruler: NarrowRuler,
}

/// What one frame of the timeline did.
#[derive(Debug, Clone)]
pub struct TimelineResponse {
    /// What the window's chrome did.
    pub window: window::WindowResponse,
    /// The track under the pointer, when it is over a lane.
    pub hovered: Option<LaneTrack>,
    /// A click on a lane, which put the cursor there (API-3).
    pub click: Option<Click>,
    /// The cursor moved this frame, and who moved it (API-3): a host playing on its own player seeks on
    /// [CursorBy::Pointer].
    pub cursor_moved: Option<CursorMove>,
    /// A transport key (Space, Shift+Space, J, K, L) changed the transport this frame (IX-15): a host playing on its own player
    /// reads [ViewState::transport] and plays, pauses or changes speed.
    pub transport_changed: bool,
    /// What an edit did this frame, with an editor set ([Timeline::set_editor]).
    /// Without one too, what was kept by hand or let go (TL-395).
    pub edit: Option<EditEvent>,
    /// A drag or a double-click on a lane's lower edge changed its size in the layout this frame (TL-135): a host
    /// keeps it once [LaneResize::done].
    pub resized: Option<LaneResize>,
    /// A drag or a double-click on a view lane's lower edge changed its size in the layout this frame (TL-202).
    pub view_resized: Option<ViewResize>,
    /// A host's entry chosen in a lane's menu this frame (TL-176), with [Timeline::set_lane_actions].
    pub lane_action: Option<LaneActionChosen>,
    /// The layout finished turning the selection into a range or into items ([Timeline::selection_to_range],
    /// [Timeline::selection_to_items]) this frame: done, or why not (IX-2).
    pub converted: Option<Result<(), SelectionError>>,
    /// A referenced project chosen to open alone from a lane's layers this frame (TL-204): the host shows it.
    pub opened: Option<OpenedProject>,
    /// A host's entry chosen in the selection's menu this frame (TL-207), with [Timeline::set_selection_actions]: the
    /// host runs it on the view's selection.
    pub selection_action: Option<String>,
    /// The time a click on the ruler or a lane picked this frame, on the view's clock (TL-365), after
    /// [Timeline::pick_time].
    pub time_picked: Option<Tick>,
    /// The exact place of [Self::time_picked] (TL-396).
    pub time_picked_moment: Option<Moment>,
    /// Save or Discard chosen on a lane's unsaved mark this frame (CORE-188): the host saves or discards the run.
    pub unsaved: Option<UnsavedChosen>,
}

/// How a hidden layer peeked from the sources opener shows in its track's lane (TRK-23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeekMode {
    /// In place of the lane's top layer.
    Instead,
    /// As a lane of its own under it.
    Extra,
}

/// The lanes' filters, by track (TL-387).
type Filters = BTreeMap<LaneTrack, eventfull_view::filter::LaneFilter>;

/// The timeline widget over a store: keep it between frames.
pub struct Timeline {
    /// The layout of the list drawn, kept across frames.
    list_layout: ListLayout,
    /// The list drawn, laid out in its frame.
    shown: DrawList,
    /// The last frame kept its list: nothing it asked or read had changed.
    still: bool,
    /// The lanes, and what they were built from: the catalogue's version, the expected lanes' revision and the layout.
    lanes: Lanes,
    /// The lanes growing in and shrinking out since the lanes were last built (TL-269).
    lane_motion: LaneMotion,
    /// The lanes left out and their line under the last head (TL-339).
    hidden: hidden::HiddenLanes,
    /// The line that names the tracks of rows the layout names (DATA-2).
    rows_note: rows_note::RowsNote,
    /// The lanes selected by their heads, and the drag that moves them (TL-18).
    organize: organize::Organize,
    built: Option<(u64, u64, LayoutOwned)>,
    /// The views placed with the lanes last built: the registry's revision and whether the comment lane was on.
    built_views: (u64, bool, Option<LaneTrack>),
    /// The one lane shown, if one is shown alone (TL-61).
    alone: Option<LaneTrack>,
    /// The lanes the host expects before their tracks are in the store (TL-171).
    expected: expected::Expected,
    /// The card the host gives for what is under the pointer.
    pair: Option<PairOver>,
    /// This frame's request, kept for its room.
    request: Request,
    /// Points scrolled across, and the lane at the top of the lanes' area with how far into it the scroll is.
    scroll: f32,
    anchor: Option<(LaneTrack, f32)>,
    /// Points the host asked the lanes to scroll by, taken by the next frame (TL-251).
    scroll_by: f32,
    /// The body of each lane on screen last frame.
    bodies: Vec<(LaneTrack, Rect)>,
    /// The sweep the last frame drew the lanes in, if any (TL-197).
    sweep: Option<eventfull_view::Sweep>,
    /// What the lanes' painters keep between frames.
    kept: Kept,
    /// The card under the pointer (TL-182).
    popup: hover::HoverPopup,
    /// The card beside the playhead while a hand drags it over orientations (TL-390), and whether one does.
    playhead_popup: hover::HoverPopup,
    dragging_playhead: bool,
    things: thing::ThingPopup,
    /// What the lanes' keep rules do (TL-395).
    keeps: keep::Keeps,
    /// The items another view marked, as the lanes number them.
    highlights: highlight::Highlights,
    /// The cards pinned (TL-352).
    pinned: pinned::Pinned,
    /// How long an item alone must be drawn for the pointer to pick it alone, in points, as the layout said this frame
    /// (TL-206).
    pick_min_px: f64,
    /// How wide the torch on a wide group is, as the theme says (TL-55).
    torch_px: f64,
    /// Where the hover line was drawn last frame, in points along time from the lanes' start (TL-188).
    hover_line: Option<f32>,
    /// The layers each overlay lane draws, by its host, as last built.
    layers: BTreeMap<LaneTrack, Vec<Drawn>>,
    /// Each track's lane colour (TL-161), as last built: the layout's choice, else its producer's hint.
    colours: Colours,
    /// Each heat-map lane's colour map where its layout chooses one (TL-258), as last built; the others take the
    /// theme's.
    heat_maps: BTreeMap<LaneTrack, ColourMap>,
    /// The track of each overlay lane the pointer reads, by its host, when it is not the host.
    active: BTreeMap<LaneTrack, LaneTrack>,
    /// One lane's parts, kept for their room.
    parts: Vec<Part>,
    /// The chips on screen: the lane's host, the chip's track and where it is.
    chips: Vec<head::ChipAt>,
    /// The i buttons on the lanes' heads on screen, by lane (TL-143).
    info_buttons: Vec<(LaneId, Rect)>,
    /// The gears on the lanes' heads on screen, by lane (TL-187).
    gears: Vec<(LaneId, Rect)>,
    /// Where the host's widgets and the lanes' names went on the heads on screen, by track (TL-215).
    head_rows: Vec<HeadRow>,
    /// The heads of the lanes' folded rows on screen, by track: a click opens the fold (TL-199).
    folds: Vec<(LaneTrack, Rect)>,
    /// The arrows that fold the lanes to one line (TL-313).
    lane_folds: fold::Folds,
    /// What the rows of the folded groups show.
    overviews: overview::Overviews,
    /// What is open beside the strip of heads (TL-314).
    strip: strip::Strip,
    /// The info windows open, by lane.
    info: info::InfoWindows,
    /// The inspector windows open, by track (TL-328).
    inspector: Inspector,
    /// The lanes' sources and the lines a hovered head draws to them (TL-240).
    links: lineage::Links,
    /// A chip's value, kept for its room.
    readout: String,
    /// The selected item: its packet row grows its card.
    selected: Option<(LaneTrack, ItemRef)>,
    /// The request's hover is what the pointer is on, not a pin's.
    pointer_on_items: bool,
    /// What a plain drag on the lanes does (IX-2).
    lane_drag: LaneDrag,
    /// The shape tools, the selection menu's host entries and a play of the selection (TL-207).
    shapes: shape::Shapes,
    /// The readout bar's parts as a host shows them (TL-233).
    bar: bar::HostBar,
    /// The ghost pin, and whether the next click picks a time (TL-365).
    pin: window::TimePin,
    /// Where the last frame drew the lanes; None before the first (TL-365).
    drawn_lanes: Option<window_path::DrawnLanes>,
    /// The item a Shift-click selects on from: the last one clicked alone or with Ctrl.
    anchor_item: Option<ItemRef>,
    /// The seconds the playhead moves by on the view's own clock.
    play_clock: Arc<dyn PlayClock>,
    /// Whether the widget takes the transport keys.
    transport_keys: bool,
    /// Its work leaves no marks ([TimelineOptions::untraced]).
    untraced: bool,
    /// Its name among the timelines shown, and how it stands among them this frame (TL-316).
    id: TimelineId,
    standing: Standing,
    /// The levels a heat-map lane shows where its own settings set none (TL-294).
    floor_default: HeatmapFloor,
    /// Whether a lane dims around the items under the pointer (TL-206).
    spotlight: bool,
    /// The transport's part of the readout bar (TL-237).
    transport: transport::TransportPart,
    /// The store the layout reads, which edits are made in.
    store: Arc<Store>,
    /// The editor and what it drew, while editing is on.
    editing: Option<edit::Editing>,
    /// The host's notes on the lanes (TL-134).
    notes: Option<LaneNotes>,
    /// The host's facts on the lanes' heads (TL-319).
    head_facts: BTreeMap<LaneTrack, HeadFacts>,
    /// How wide the host's widgets on each head are (TL-215).
    extras_widths: head_extras::Widths,
    /// The host's entries in the lanes' menus (TL-176).
    actions: Option<LaneActions>,
    /// The track lanes' heads on screen and the drag on an edge (TL-135).
    heads: heads::Heads,
    /// The time under the pointer this widget last gave its view (IX-1).
    skimmed: Option<Moment>,
    /// Snaps of the cursor to a track's samples on their way through the layout (TL-156).
    snapping: settings::Snapping,
    /// The followed pan of the last frames, which leaves fast dots out (TL-197).
    motion: motion::MotionWatch,
    /// The dimming around the marks under the pointer (TL-206).
    calm: calm::Calm<LaneTrack>,
    /// The commentary lane, while comments are on (MRK-5).
    comments: Option<comments::Commenting>,
    /// The view lanes the host registered (TL-202).
    views: views::Views,
    /// The lanes banks of digital signals get by themselves, and the runs signal lanes read (TL-394).
    banks: banks::Banks,
    signals: SignalRuns,
    /// The clocks of the lanes shown that are not the view's (TL-396)
    fine: FineClocks,
    /// Where the banks have data, for the folds and Fit all.
    banks_data: BanksData,
    /// The pinned slots this frame that are time's strips: picture lanes and strip views (IX-26).
    strips: Vec<usize>,
    /// What the commentary lane's posts go to in place of the editor.
    comment_writer: Option<Box<dyn eventfull_view::comments::CommentWriter>>,
    /// Where a lane menu's changes of named values go; none puts them through the store (TL-389)
    path_writer: Option<Box<dyn eventfull_view::edit::PathWriter>>,
    /// What the host adds to a thread's card.
    thread_part: Option<ThreadPart>,
    /// The frame sources the host handed and the picture lanes tiled from them (TL-38).
    pictures: pictures::Pictures,
    /// The series drawn for a sound source's clips, by source (TL-163).
    waveforms: BTreeMap<TrackId, TrackId>,
    /// The lanes' sources and their badges (TL-204).
    sources: sources::Sources,
    /// The lanes' status lights (TL-243).
    lights: status::Lights,
    /// A lane's top layer shown as its hidden layer of this run instead, by host (TRK-23).
    instead: BTreeMap<LaneTrack, RunId>,
    /// The lanes' filters (TL-387).
    filters: Filters,
    /// The spans the host says lanes are computed over alone (TL-363).
    computed: BTreeMap<LaneTrack, ComputedOver>,
    /// A lane's hidden layer of this run shown as a lane of its own under it, by host (TRK-23).
    peek: BTreeMap<LaneTrack, RunId>,
    /// The pinned lanes [Self::apply_peek] last wrote into [Self::layers], so a dropped pin's row is taken out again.
    peeked: BTreeSet<LaneTrack>,
    /// The host's time now on the view's clock, up to which lanes mark not recording (TL-277).
    now: Option<Tick>,
    /// [Self::now] and where it lies along the axis, as the last frame asked (TL-277).
    now_at: Option<(Tick, f64)>,
}

impl Timeline {
    /// A timeline over `store`; a change in the store asks `ctx` for a repaint.
    pub fn new(store: Arc<Store>, ctx: &egui::Context, view: &ViewState) -> Self {
        Self::with_options(store, ctx, view, TimelineOptions::default())
    }

    /// [Self::new] with `options`.
    pub fn with_options(store: Arc<Store>, ctx: &egui::Context, view: &ViewState, options: TimelineOptions) -> Self {
        let signals = SignalRuns::new(&store);
        Self {
            list_layout: ListLayout::new(&store, ctx, options),
            shown: DrawList::new(Arc::default()),
            still: false,
            lanes: Lanes::default(),
            lane_motion: LaneMotion::default(),
            hidden: hidden::HiddenLanes::default(),
            rows_note: rows_note::RowsNote::default(),
            organize: organize::Organize::default(),
            built: None,
            built_views: (0, false, None),
            alone: None,
            expected: expected::Expected::default(),
            pair: None,
            request: Request::new(view.clock().clone(), view.window(), (Arc::clone(view.folding()), view.idle())),
            scroll: 0.0,
            anchor: None,
            scroll_by: 0.0,
            bodies: Vec::new(),
            sweep: None,
            kept: Kept::default(),
            popup: hover::HoverPopup::default(),
            playhead_popup: hover::HoverPopup::default(),
            dragging_playhead: false,
            things: thing::ThingPopup::default(),
            keeps: keep::Keeps::default(),
            highlights: highlight::Highlights::default(),
            pinned: pinned::Pinned::default(),
            pick_min_px: f64::from(eventfull_view::events::PICK_MIN_PX_DEFAULT),
            torch_px: f64::from(crate::theme::Sizes::DEFAULT.torch_px),
            layers: BTreeMap::new(),
            colours: BTreeMap::new(),
            heat_maps: BTreeMap::new(),
            active: BTreeMap::new(),
            parts: Vec::new(),
            chips: Vec::new(),
            info_buttons: Vec::new(),
            gears: Vec::new(),
            head_rows: Vec::new(),
            head_facts: BTreeMap::new(),
            extras_widths: BTreeMap::new(),
            folds: Vec::new(),
            lane_folds: fold::Folds::default(),
            overviews: overview::Overviews::default(),
            strip: strip::Strip::default(),
            hover_line: None,
            info: info::InfoWindows::default(),
            inspector: Inspector::default(),
            links: lineage::Links::default(),
            readout: String::new(),
            selected: None,
            pointer_on_items: false,
            lane_drag: LaneDrag::default(),
            shapes: shape::Shapes::default(),
            bar: bar::HostBar::default(),
            pin: window::TimePin::default(),
            drawn_lanes: None,
            anchor_item: None,
            play_clock: Arc::new(SystemPlayClock::new()),
            transport_keys: true,
            untraced: options.untraced,
            id: TimelineId::new(),
            standing: Standing {
                keys: false,
                leads: false,
                takes_lead: false,
                active: false,
                several: false,
                peers: false,
            },
            floor_default: HeatmapFloor::default(),
            spotlight: true,
            transport: transport::TransportPart::default(),
            store,
            editing: None,
            notes: None,
            actions: None,
            heads: heads::Heads::default(),
            skimmed: None,
            snapping: settings::Snapping::default(),
            motion: motion::MotionWatch::default(),
            calm: calm::Calm::default(),
            comments: None,
            views: views::Views::default(),
            banks: banks::Banks::default(),
            signals,
            fine: FineClocks::default(),
            banks_data: BanksData::default(),
            strips: Vec::new(),
            comment_writer: None,
            path_writer: None,
            thread_part: None,
            pictures: pictures::Pictures::default(),
            waveforms: BTreeMap::new(),
            sources: sources::Sources::default(),
            lights: status::Lights::default(),
            instead: BTreeMap::new(),
            filters: Filters::new(),
            computed: BTreeMap::new(),
            peek: BTreeMap::new(),
            peeked: BTreeSet::new(),
            now: None,
            now_at: None,
        }
    }

    /// Edits the store's user items with `editor` from the next frame on (API-5, MRK-1, TL-25): the items drawn over the
    /// lanes, drags to move and resize them snapping to item edges, the edit keys, drawings and conflict cards. None
    /// turns editing off; the timeline then draws no user items.
    pub fn set_editor(&mut self, editor: Option<eventfull_view::edit::Editor>) {
        self.editing = editor.map(edit::Editing::new);
    }

    /// The editor, while editing is on.
    pub fn editor(&self) -> Option<&eventfull_view::edit::Editor> {
        self.editing.as_ref().map(|e| &e.editor)
    }

    /// The editor, to select an item or start a drag or a tool from the host.
    pub fn editor_mut(&mut self) -> Option<&mut eventfull_view::edit::Editor> {
        self.editing.as_mut().map(|e| &mut e.editor)
    }

    /// Binds the edit keys to `keys` (IX-11): a host binds its own commands, which come back as [EditEvent::Host].
    /// Nothing happens while editing is off.
    pub fn set_edit_keys(&mut self, keys: eventfull_view::edit::EditKeys) {
        if let Some(e) = &mut self.editing {
            e.keys = keys;
        }
    }

    /// Shows `actor` as `name` in the conflict cards ("deleted by `name`").
    pub fn set_actor_name(&mut self, actor: eventfull_core::ActorId, name: impl Into<String>) {
        if let Some(e) = &mut self.editing {
            e.names.insert(actor, name.into());
        }
    }

    /// Runs `action` through the editor: a host's own edit, such as a review's decision on a key it bound.
    ///
    /// # Errors
    ///
    /// As [Editor::run](eventfull_view::edit::Editor::run). While editing is off, refused as
    /// [Refused::ReadOnly](eventfull_store::Refused::ReadOnly).
    pub fn edit(&mut self, action: eventfull_view::edit::EditAction) -> Result<eventfull_core::EntryRef, eventfull_view::edit::EditError> {
        let Some(e) = &mut self.editing else {
            return Err(eventfull_view::edit::EditError::Store(eventfull_store::StoreError::Refused(
                eventfull_store::Refused::ReadOnly,
            )));
        };
        self.list_layout.reads().read(|| e.editor.run(&self.store, action))
    }

    /// Sends the clips' edits to `writer` from the next frame on, in place of the editor (TL-192): the blade's cuts,
    /// a clip's move, its copy by an Alt-drag, the trim of its edges, and the keys' split, delete, ripple delete, cut,
    /// paste and duplicate of clips. A host that follows a project another process writes sends them there. None
    /// makes them through the editor again. Nothing happens while editing is off.
    pub fn set_clip_writer(&mut self, writer: Option<Box<dyn eventfull_view::edit::ClipWriter>>) {
        if let Some(e) = &mut self.editing {
            e.writer = writer;
        }
    }

    /// Gives what a lane's menu changes of the project's named values to `writer` from now on: what a track's numbers mean as
    /// an orientation (TL-389). None puts them through the store again, under the actor it was opened for. It holds while
    /// editing is off too.
    pub fn set_path_writer(&mut self, writer: Option<Box<dyn eventfull_view::edit::PathWriter>>) {
        self.path_writer = writer;
    }

    /// Runs edit `command` as its key would, at the target `view` and the hovered item give: a host's own key or
    /// button for it. A clip's edit goes to the clip writer ([Self::set_clip_writer]); a copy or a cut puts the items'
    /// names on `ctx`'s clipboard. None while editing is off or when it did nothing.
    pub fn command(&mut self, ctx: &egui::Context, view: &ViewState, command: eventfull_view::edit::EditCommand) -> Option<EditEvent> {
        let e = self.editing.as_mut()?;
        self.list_layout.reads().read(|| {
            e.editor.set_clock(view.clock().key());
            e.editor.refresh(&self.store);
            let target = edit_target(view, &self.shown, &self.request);
            e.command(ctx, &self.store, command, &target)
        })
    }

    /// Shows `lane` alone from the next frame on, with the tracks drawn over it: for a picture of one lane (TL-61). No group,
    /// no other lane and no view lane shows, and none of them counts as hidden; a hidden lane shows too. The layout stays as it is. None
    /// shows the lanes of the layout again.
    pub fn set_alone(&mut self, lane: Option<LaneTrack>) {
        self.alone = lane;
    }

    /// Shows the commentary lane over `comments` from the next frame on (MRK-5): a row of threads under the ruler (beside
    /// it when time runs down), the focused thread's anchors lit on their lanes, its card, and the composer the edit
    /// key C opens on the selection. Posting needs an editor ([Self::set_editor]); without one the threads are read
    /// only. None removes the lane.
    pub fn set_comments(&mut self, comments: Option<eventfull_view::comments::CommentView>) {
        self.comments = comments.map(comments::Commenting::new);
    }

    /// Sends the commentary lane's posts, replies, resolves and reopens to `writer` from the next frame on, in place of
    /// the editor: a host that follows a project another process writes. With a writer, the lane posts and the comment
    /// key opens the composer while editing is off. None posts through the editor again.
    pub fn set_comment_writer(&mut self, writer: Option<Box<dyn eventfull_view::comments::CommentWriter>>) {
        self.comment_writer = writer;
    }

    /// Has `part` draw what the host knows of the focused thread in its card, under the posts (MRK-5). None adds nothing.
    pub fn set_thread_part(&mut self, part: Option<ThreadPart>) {
        self.thread_part = part;
    }

    /// The comment view, while the commentary lane is on.
    pub fn comments(&self) -> Option<&eventfull_view::comments::CommentView> {
        self.comments.as_ref().map(|c| &c.view)
    }

    /// The comment view, to focus a thread or open a composer from the host.
    pub fn comments_mut(&mut self) -> Option<&mut eventfull_view::comments::CommentView> {
        self.comments.as_mut().map(|c| &mut c.view)
    }

    /// Where the commentary lane was on screen last frame.
    pub fn comment_lane_rect(&self) -> Option<Rect> {
        self.comments.as_ref()?.lane_rect()
    }

    /// Where the mark holding the thread of `root` was drawn last frame: its own, or the count mark it joined.
    pub fn comment_mark_rect(&self, root: eventfull_core::EntryRef) -> Option<Rect> {
        self.comments.as_ref()?.mark_rect(root)
    }

    /// Where user item `id` was drawn last frame, and the area that takes a press on it.
    pub fn item_rect(&self, id: eventfull_core::EntryRef) -> Option<Rect> {
        self.editing.as_ref()?.rects.iter().find(|(i, _)| *i == id).map(|(_, r)| *r)
    }

    /// Moves the playhead on the view's own clock by `clock` from the next frame on (IX-15): the system's monotonic
    /// clock by default, a [ManualPlayClock](eventfull_view::ManualPlayClock) for deterministic replay and tests.
    pub fn set_play_clock(&mut self, clock: Arc<dyn PlayClock>) {
        self.play_clock = clock;
    }

    /// Its name among the timelines shown (TL-316): what [active](crate::active) tells and is told.
    pub fn id(&self) -> TimelineId {
        self.id
    }

    /// Names the timeline `id`, as the one it takes the place of was: it is then active where that one was.
    pub fn set_id(&mut self, id: TimelineId) {
        self.id = id;
    }

    /// Whether the widget takes the transport keys while it is the [active](crate::active) timeline: Space plays to
    /// a recording's end or pauses, Shift+Space plays on (TL-359), J / K / L run the speed ladder (IX-15). On by default; a host with its own key map (IX-11) turns it off
    /// and runs the transport commands itself.
    pub fn set_transport_keys(&mut self, on: bool) {
        self.transport_keys = on;
    }

    /// Shows `notes`' text on a track's lane while the pointer rests on its name, from the next frame on (TL-134): what
    /// the track carries, as its host knows it. None shows no note.
    pub fn set_lane_notes(&mut self, notes: Option<LaneNotes>) {
        self.notes = notes;
    }

    /// Which levels a heat-map lane shows from the next frame on where its own settings leave it to the view (TL-294):
    /// all of them by default. A lane's menu names it and sets its own.
    pub fn set_levels_default(&mut self, levels: LevelsShown) {
        self.floor_default.levels = levels;
    }

    /// Decibels a heat-map lane's colours span at least, from the next frame on, where its own settings leave its levels
    /// to the view (TL-368): 60 by default, so noise alone stays dark. None spans the levels held, however few.
    pub fn set_least_level_span(&mut self, least: Option<LevelSpan>) {
        self.floor_default.least = least;
    }

    /// Whether a lane dims around the items under the pointer, and a wide group around the torch (TL-206, TL-55), from
    /// the next frame on. On by default; off, the lanes draw every item alike and the card tells the same.
    pub fn set_spotlight(&mut self, on: bool) {
        self.spotlight = on;
    }

    /// Where the host's widgets on `track`'s head went last frame (TL-215); None where it added none or the head was
    /// not drawn.
    pub fn head_extras_rect(&self, track: impl Into<LaneTrack>) -> Option<Rect> {
        let track = track.into();
        self.head_rows.iter().find(|r| r.track == track).and_then(|r| r.extras)
    }

    /// Where `track`'s lane name was drawn last frame, cut to fit; None when its head was not drawn.
    pub fn name_rect(&self, track: impl Into<LaneTrack>) -> Option<Rect> {
        let track = track.into();
        self.head_rows.iter().find(|r| r.track == track).map(|r| r.name)
    }

    /// What `track`'s head showed in its icon's place last frame: its kind, or the arrow that folds or opens the lane
    /// (TL-313). None when its head was not drawn whole.
    pub fn head_icon(&self, track: impl Into<LaneTrack>) -> Option<HeadIcon> {
        let track = track.into();
        self.head_rows.iter().find(|r| r.track == track).map(|r| r.icon)
    }

    /// Puts `actions`' entries for a track at the top of its lane's menu, from the next frame on (TL-176): commands of the
    /// host on the track. [`TimelineResponse::lane_action`] reports the one chosen. None puts none.
    pub fn set_lane_actions(&mut self, actions: Option<LaneActions>) {
        self.actions = actions;
    }

    /// Shows a lane for each of `lanes` whose track is not in the store yet, from the next frame on (TL-171): an empty
    /// lane with a muted name, placed as its track's lane will be. Once its track is in the store, the catalogue's facts
    /// draw it. An empty list shows none.
    pub fn set_expected_lanes(&mut self, lanes: Vec<ExpectedLane>) {
        self.expected.set(lanes);
    }

    /// The lanes the host expects, as last set.
    pub fn expected_lanes(&self) -> &[ExpectedLane] {
        self.expected.lanes()
    }

    /// Shows `pair`'s card in place of the own card of the item or the values it is over (TL-55); None shows the
    /// lanes' own. It shows only while the pointer is over them, so a host sets it from [Self::hovered] and
    /// [Self::pointed_values] each frame, or once for an item.
    pub fn set_pair_card(&mut self, pair: Option<PairOver>) {
        self.pair = pair;
    }

    /// Whether `track`'s lane is an expected one whose track the list drawn does not hold yet: it has no data.
    pub fn awaits_data(&self, track: impl Into<LaneTrack>) -> bool {
        let track = track.into();
        self.expected.waiting(&self.shown.tracks, track).is_some()
    }

    /// Opens the info window of `lane`, a track's or a view's, or closes it when open (TL-143): what the i button on
    /// its head does.
    pub fn toggle_info(&mut self, lane: impl Into<LaneId>) {
        self.info.toggle(&lane.into());
    }

    /// The lanes whose info windows are open, in the order opened.
    pub fn info_open(&self) -> &[LaneId] {
        self.info.open()
    }

    /// Where the i button on `lane`'s head was drawn last frame; None when its head was not drawn or had no room for
    /// it.
    pub fn info_button(&self, lane: impl Into<LaneId>) -> Option<Rect> {
        let lane = lane.into();
        self.info_buttons.iter().find(|(l, _)| *l == lane).map(|(_, r)| *r)
    }

    /// Where the gear on `lane`'s head was drawn last frame; None when its head was not drawn or had no room for it
    /// (TL-187). A click on it opens the lane's menu.
    pub fn gear(&self, lane: impl Into<LaneId>) -> Option<Rect> {
        let lane = lane.into();
        self.gears.iter().find(|(l, _)| *l == lane).map(|(_, r)| *r)
    }

    /// Where the hover line was drawn last frame, in points along time from the lanes' start; None while the pointer
    /// was not over the lanes, the marker column or the ruler (TL-188).
    pub fn hover_line(&self) -> Option<f32> {
        self.hover_line
    }

    /// Where `lane`'s info window was shown last frame; None when it is closed or waits for its button.
    pub fn info_rect(&self, lane: impl Into<LaneId>) -> Option<Rect> {
        self.info.rect(&lane.into())
    }

    /// The overview in `track`'s open info window, as last read, without the host's note; None while its window is
    /// closed or not read yet.
    pub fn overview(&self, track: impl Into<LaneTrack>) -> Option<&eventfull_view::inspect::overview::Overview> {
        self.info.overview(track.into())
    }

    /// The lanes as last built.
    pub fn lanes(&self) -> &Lanes {
        &self.lanes
    }

    /// The tracks of the list drawn.
    pub fn tracks(&self) -> &Arc<Tracks> {
        &self.shown.tracks
    }

    /// Moves the lanes sliding in and out `dt` further, and asks for the next frame while any moves.
    fn step_lanes(&mut self, ctx: &egui::Context, dt: Duration) {
        let line = self.hidden.step(dt, self.lane_motion.length());
        if self.lane_motion.step(dt) || line {
            ctx.request_repaint();
        }
    }

    /// Whether the last frame kept its list: it asked what the frame before laid out, the store had not changed, every
    /// lane's bins were built and value range read, no lane slides in, slides out or changes place, no info or inspector window
    /// waits for a read, no run is still being opened, and no host is asked how items are shown ([Decoders::show_track]). The
    /// next frame lays nothing out unless the store, the view or the layout moves.
    pub fn settled(&self) -> bool {
        // as the last frame knew it: a run that has opened since is drawn by the next one
        let runs_open = [self.shown.missed, self.list_layout.runs_wait()].contains(&Some(eventfull_store::Missed::Opening));
        self.still
            && !runs_open
            && !self.shown.range_waits
            && !self.lane_motion.moving()
            && !self.hidden.moving(self.lane_motion.length())
            && !self.organize.moving()
            && !self.inspector.is_reading()
            && !self.info.is_reading()
            && !self.request.decoders.0.is_asking()
    }

    /// What `track`'s lane lacked as last laid out, its bytes on another PC (TL-378); None for a lane drawn whole, as
    /// every lane over files of this PC is.
    ///
    /// The lane is laid out again, and a repaint asked for, when bytes come.
    pub fn lane_lacks(&self, track: impl Into<LaneTrack>) -> Option<&eventfull_view::away::Lacking> {
        self.shown.away.get(&track.into()).map(|a| &a.lacking)
    }

    /// The blocks of `track`'s lane drawn coarse, in order: their items' times are on another PC and not here (TL-378).
    /// Their items lie evenly there, which is no place to jump to or to read a time from. Such a lane is whole and
    /// [settled](Self::settled): it is drawn from its summaries.
    pub fn lane_coarse(&self, track: impl Into<LaneTrack>) -> &[eventfull_view::events::CoarseMark] {
        self.shown.lanes.get(&track.into()).map_or(&[], crate::lane::refine::coarse_of)
    }

    /// Whether times that make coarse blocks exact are on their way, or are asked for once the view stands still.
    pub fn refining(&self) -> bool {
        self.list_layout.refining()
    }

    /// The worst answer a read of the last list got from another PC (TL-378); None while all it asked for was here.
    pub fn missed(&self) -> Option<eventfull_store::Missed> {
        self.shown.missed
    }

    /// How long the list drawn took to lay out, in its frame: its lanes, their reads and the hover's.
    pub fn list_time(&self) -> std::time::Duration {
        self.shown.took
    }

    /// Of [Self::list_time], how long the bins of the lanes that did not hold them took to build, on several threads.
    pub fn bins_time(&self) -> std::time::Duration {
        self.shown.bins_took
    }

    /// How long each lane of the list drawn took to lay out, its reads included, in the order the lanes were asked.
    pub fn lane_times(&self) -> &[(LaneTrack, std::time::Duration)] {
        &self.shown.lane_times
    }

    /// Whether a lane of the list drawn shows the store's segments while its bins are being built (TL-94).
    pub fn bins_pending(&self) -> bool {
        self.shown.pending
    }

    /// Where the body of `track`'s lane was on screen last frame, if it was.
    pub fn lane_rect(&self, track: impl Into<LaneTrack>) -> Option<Rect> {
        let track = track.into();
        self.bodies.iter().find(|(t, _)| *t == track).map(|(_, r)| *r)
    }

    /// Where the head of `track`'s lane, with its name, was on screen last frame, if it was.
    pub fn head_rect(&self, track: impl Into<LaneTrack>) -> Option<Rect> {
        let track = track.into();
        self.heads.rects.iter().find(|(t, _)| *t == track).map(|(_, r)| *r)
    }

    /// Where the bodies of the lanes on screen last frame were, all together: a host draws a strip of its own along the
    /// same time between their ends (a picture lane, TL-38).
    pub fn bodies_rect(&self) -> Option<Rect> {
        self.bodies.iter().map(|(_, r)| *r).reduce(Rect::union)
    }

    /// Points across the lanes' area shows, as last laid out: a lane bigger than it scrolls, and a drag or the menu
    /// gives a lane at most three times it (TL-135).
    pub fn lanes_view_px(&self) -> f32 {
        self.heads.view_px
    }

    /// The items under the pointer as last read: the lane's track, the mark's items, and those of them read, the ones
    /// nearest the pointer.
    pub fn hovered(&self) -> Option<(LaneTrack, core::ops::Range<u64>, &[ItemTimes])> {
        let h = &self.shown.hovered;
        h.ask.as_ref().map(|a| (a.track, a.ordinals.clone(), h.items.as_slice()))
    }

    /// The items under the pointer in an event or packet lane, named for good; None where it is on none.
    ///
    /// Of a group, those that were read: the ones nearest the pointer, as its card lists them. While
    /// [PointedItems::is_reading], a later frame may name more or others, and asks for its own repaint.
    pub fn items_under_pointer(&self) -> Option<PointedItems> {
        let ask = self.request.hover.as_ref().filter(|_| self.pointer_on_items)?;
        let h = &self.shown.hovered;
        let track = ask.track.track;
        let read = h.read_for(Some(ask)).map_or(&[][..], |_| h.names.as_slice());
        Some(PointedItems {
            lane: ask.track,
            items: read.iter().flatten().map(|&(run, ordinal)| ItemRef { run, track, ordinal }).collect(),
            is_reading: h.is_reading(ask),
        })
    }

    /// The decoded lines of the items under the pointer as last read (TL-90).
    pub fn hovered_lines(&self) -> &Tooltip {
        &self.shown.hovered.tooltip
    }

    /// The series lane under the pointer, as last read: its track, the tick its values are at and each channel's
    /// value there with its unit, after the channel's name where it has one (TL-131).
    pub fn pointed_values(&self) -> Option<(LaneTrack, Tick, impl ExactSizeIterator<Item = &str> + '_)> {
        pointed_values(&self.shown, &self.request)
    }

    /// Where the card under the pointer is on screen as last drawn (TL-182); None while it is down.
    pub fn hover_popup(&self) -> Option<Rect> {
        self.popup.rect()
    }

    /// What its lanes' painters keep between frames: this timeline's own.
    pub fn kept(&self) -> &Kept {
        &self.kept
    }

    /// Shows `track`'s lane as the frames of `frames` from the next frame on (TL-38), or as its kind draws it when None.
    ///
    /// The frames count the track's clock. A lane of the view's group on another clock places them through the
    /// store's route to the view's clock: a clip of a source lands where the map puts it. The source answers from
    /// memory, and the host repaints when a picture it was asked for is decoded.
    pub fn set_frames(&mut self, track: impl Into<LaneTrack>, frames: Option<Arc<dyn FrameSource>>) {
        let track = track.into();
        self.pictures.set(track, frames);
    }

    /// Decodes the items of event lanes by `decoders` from the next frame on: their labels, colour categories and
    /// tooltip lines. Until then, and without it, items show as text or hex.
    pub fn set_decoders(&mut self, decoders: Arc<Decoders>) {
        self.request.decoders = DecodersRef(decoders);
    }

    /// The selected item and its lane: its packet row is outlined and grows its card (E14).
    pub fn selected(&self) -> Option<(LaneTrack, ItemRef)> {
        self.selected
    }

    /// Scrolls the lanes back to their start from the next frame on, the first lane at the top (or the left, with time
    /// down). The scroll otherwise keeps the lane at the top where it was when the layout changes; an app that shows
    /// another set of lanes calls this, where the lane at the top before means nothing (TL-210).
    pub fn scroll_to_start(&mut self) {
        self.scroll = 0.0;
        self.anchor = None;
    }

    /// How far the lanes are scrolled across from their start, in points: what [Self::set_lane_scroll] takes back.
    pub fn lane_scroll(&self) -> f32 {
        self.scroll
    }

    /// Scrolls the lanes to `points` from their start from the next frame on, as far as they go: for a host that puts a
    /// timeline back where a person left it.
    pub fn set_lane_scroll(&mut self, points: f32) {
        self.scroll = points.max(0.0);
        self.anchor = None;
    }

    /// Scrolls the lanes across by `points` in the next frame, as far as they go: a positive scroll shows later lanes
    /// (further down, or further right with time down). For a host's input that is not the wheel, such as a 3D mouse
    /// (TL-251); calls before a frame add up.
    pub fn scroll_lanes(&mut self, points: f32) {
        self.scroll_by += points;
    }

    /// Selects an item on its lane, or nothing, from the next frame on; a click on a packet row does the same.
    pub fn set_selected(&mut self, selected: Option<(LaneTrack, ItemRef)>) {
        self.selected = selected;
    }

    /// What a plain primary drag on the lanes does: select a range, the default, or scrub; Ctrl-drag does the other.
    pub fn lane_drag(&self) -> LaneDrag {
        self.lane_drag
    }

    /// Makes a plain primary drag on the lanes select a range or scrub the cursor from the next frame on.
    pub fn set_lane_drag(&mut self, lane_drag: LaneDrag) {
        self.lane_drag = lane_drag;
    }

    /// The tracks of `host`'s lane the pointer reads: its active layer, else the host (TRK-18).
    pub fn active_layer(&self, host: impl Into<LaneTrack>) -> LaneTrack {
        let host = host.into();
        self.active.get(&host).copied().unwrap_or(host)
    }

    /// Makes `layer` of `host`'s lane the one the pointer reads, as a click on its chip does; `host` itself goes back
    /// to the host. False, nothing changed, when the lane draws no such layer.
    pub fn set_active_layer(&mut self, host: impl Into<LaneTrack>, layer: impl Into<LaneTrack>) -> bool {
        let host = host.into();
        let layer = layer.into();
        if layer == host {
            self.active.remove(&host);
            return true;
        }
        if !self.layers.get(&host).is_some_and(|l| l.iter().any(|(t, drawn)| *t == layer && *drawn)) {
            return false;
        }
        self.active.insert(host, layer);
        true
    }

    /// Which run `host`'s lane peeks, from the sources opener, and how (TRK-23).
    pub(crate) fn peeking(&self, host: impl Into<LaneTrack>) -> Option<(RunId, PeekMode)> {
        let host = host.into();
        if let Some(&run) = self.instead.get(&host) {
            return Some((run, PeekMode::Instead));
        }
        self.peek.get(&host).map(|&run| (run, PeekMode::Extra))
    }

    /// Shows `host`'s hidden layer of `run` in place of its top layer, or as a lane of its own under it, from the
    /// sources opener (TRK-23). Replaces an earlier peek of `host`, in either mode.
    pub(crate) fn peek(&mut self, host: impl Into<LaneTrack>, run: RunId, mode: PeekMode) {
        let host = host.into();
        self.instead.remove(&host);
        self.peek.remove(&host);
        // a track that shows graphs alone has no lane of items to put another under: its graphs show the run
        let mode = if self.shown.tracks.split(host) == Some(false) {
            PeekMode::Instead
        } else {
            mode
        };
        match mode {
            PeekMode::Instead => self.instead.insert(host, run),
            PeekMode::Extra => self.peek.insert(host, run),
        };
    }

    /// Shows `host`'s own top layer again, dropping a layer peeked instead of or beside it (TRK-23).
    pub(crate) fn peek_top(&mut self, host: impl Into<LaneTrack>) {
        let host = host.into();
        self.instead.remove(&host);
        self.peek.remove(&host);
    }

    /// The runs pinned by [Self::instead] and [Self::peek] this frame, opened alongside the catalogue's own (TRK-23).
    fn pinned_runs(&self) -> BTreeSet<RunId> {
        self.instead.values().chain(self.peek.values()).copied().collect()
    }

    /// Where the chip of `track` in `host`'s lane head was on screen last frame, if it was.
    pub fn chip_rect(&self, host: impl Into<LaneTrack>, track: impl Into<LaneTrack>) -> Option<Rect> {
        let host = host.into();
        let track = track.into();
        self.chips.iter().find(|c| c.host == host && c.track == track).map(|c| c.rect)
    }

    /// The body of `track`'s lane as last laid out.
    pub fn body(&self, track: impl Into<LaneTrack>) -> Option<Body<'_>> {
        let track = track.into();
        match self.shown.lanes.get(&track)? {
            LaneBody::Events(lane) => Some(Body::Events(lane)),
            LaneBody::Series(lane) => Some(Body::Series(lane)),
            LaneBody::Packets(lane) => Some(Body::Packets(lane)),
            LaneBody::Icons(lane) => Some(Body::Icons(lane)),
            LaneBody::Heatmap(lane) => Some(Body::Heatmap(lane)),
            LaneBody::Pictures(_) => self.pictures.lane(track)?.ok().map(Body::Pictures),
            LaneBody::Clips(_) | LaneBody::Empty | LaneBody::Failed(_) => None,
        }
    }

    /// The icon row of `track`'s lane as last laid out, where the lane draws as icons and data (TL-186); its data is
    /// [Self::body].
    pub fn icon_row(&self, track: impl Into<LaneTrack>) -> Option<&IconLane> {
        let track = track.into();
        match self.shown.icon_rows.get(&track)? {
            LaneBody::Icons(lane) => Some(lane),
            _ => None,
        }
    }

    /// What each clip of the edit track `track` showed under its frame as last drawn, in time order (TL-163): its
    /// pictures or its waveform, or why not; None for a clip that shows nothing.
    pub fn clip_bodies(&self, track: impl Into<LaneTrack>) -> Vec<(EntryRef, Option<Result<Body<'_>, &LaneError>>)> {
        let track = track.into();
        let Some(LaneBody::Clips(lane)) = self.shown.lanes.get(&track) else {
            return Vec::new();
        };
        lane.clips
            .iter()
            .map(|(on, shows)| {
                let body = match shows {
                    clips::Shows::Nothing => None,
                    clips::Shows::Pictures { .. } => self.pictures.clips.lane(on).map(|r| r.map(Body::Pictures)),
                    clips::Shows::Wave(lane) => Some(Ok(Body::Series(lane))),
                    clips::Shows::Failed(e) => Some(Err(&**e)),
                };
                (on.item, body)
            })
            .collect()
    }

    /// Draws the clips of a sound source `source` as the envelope of the series track `waveform` from the next frame on
    /// (TL-163), or as `source` itself draws when None: a source that is no series, a packet track, needs one.
    pub fn set_waveform(&mut self, source: TrackId, waveform: Option<TrackId>) {
        match waveform {
            Some(w) => self.waveforms.insert(source, w),
            None => self.waveforms.remove(&source),
        };
    }

    /// Why the lane of `track` was not laid out, if it was not.
    pub fn lane_error(&self, track: impl Into<LaneTrack>) -> Option<&LaneError> {
        let track = track.into();
        match self.shown.lanes.get(&track) {
            Some(LaneBody::Failed(e)) => Some(e),
            Some(LaneBody::Pictures(_)) => self.pictures.lane(track)?.err(),
            _ => None,
        }
    }

    /// Shows the timeline in `rect` and takes this frame's input; `layout` gains the window's switches and folds.
    ///
    /// The cursor is the view's (API-1): first the view takes in what linked views and the host changed in its context,
    /// then the transport keys run, then the playhead moves on the view's own clock while playing (stopping at the ends of `frame.run`), and follow
    /// keeps it in view. A host whose player owns time calls [ViewState::drive] before. Every jump of the window glides
    /// over the theme's `Motion::glide` ([ViewState::glide_length], TL-60), and a glide moves on by the frame's time
    /// before the playhead. While playing or gliding, the widget asks for the next frame; a host that jumps the window
    /// after this call asks for it itself.
    ///
    /// # Errors
    ///
    /// A window the view refuses to pan or zoom to.
    #[expect(clippy::too_many_arguments, reason = "a frame's inputs, each its own")]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        theme: &Theme,
        view: &mut ViewState,
        layout: &mut LayoutOwned,
        frame: &Frame<'_>,
        provider: Option<&mut dyn SurfaceProvider>,
    ) -> Result<TimelineResponse, WindowError> {
        self.show_with(ui, rect, theme, view, layout, frame, provider, None)
    }

    /// Shows the timeline as [Self::show] does, and `head_extras`' widgets on the heads of track lanes this frame
    /// (TL-215): in a row before the gear, the lane's name in the room left of them. A closure `|track, ui| ...` will
    /// do, borrowing the host's state for the frame.
    ///
    /// # Errors
    ///
    /// A window the view refuses to pan or zoom to.
    #[expect(clippy::too_many_arguments, reason = "a frame's inputs, each its own")]
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        theme: &Theme,
        view: &mut ViewState,
        layout: &mut LayoutOwned,
        frame: &Frame<'_>,
        provider: Option<&mut dyn SurfaceProvider>,
        head_extras: Option<&mut dyn HeadExtras>,
    ) -> Result<TimelineResponse, WindowError> {
        // nothing the frame reads waits for another PC: lanes, cards, texts, the overview, marks (TL-378)
        let _untraced = self.untraced.then(logweaver_marks::suppress);
        if !self.untraced {
            crate::marks::input(ui.ctx());
        }
        let _marked = logweaver_marks::span!("timeline.frame", timeline: u64 = self.id.number());
        let reads = self.list_layout.reads();
        reads.read(|| self.show_in((ui, rect), theme, (view, layout, frame), (provider, head_extras)))
    }

    /// Whether the lanes `a` of `view` are drawn in a plain window while it sweeps (TL-197): an edit tool, a gesture, the
    /// comment lane and a shape map the pointer as in one.
    fn unrolled(&self, ui: &Ui, view: &ViewState, a: &Arrangement) -> bool {
        let gesture = self.editing.as_ref().is_some_and(|e| e.editor.gesture().is_some());
        let views_take = self.views.take_pointer(a.visible_slots().filter_map(|(_, s)| s.view()));
        gesture || views_take || self.edit_takes_drags(ui) || self.shapes_unroll(view)
    }

    /// [Self::show_with] with every read on this thread made for the frame.
    fn show_in(
        &mut self,
        (ui, rect): (&mut Ui, Rect),
        theme: &Theme,
        (view, layout, frame): (&mut ViewState, &mut LayoutOwned, &Frame<'_>),
        (mut provider, head_extras): (Option<&mut dyn SurfaceProvider>, Option<&mut dyn HeadExtras>),
    ) -> Result<TimelineResponse, WindowError> {
        self.list_layout.keep_apart(&layout.apart());
        self.list_layout.set_pinned(&self.pinned_runs());
        self.list_layout.split(layout, &self.request.decoders, self.alone);
        self.list_layout.follow(&self.store, &mut self.shown);
        view.follow_names(self.shown.tracks.clock_graph().names());
        self.follow_banks(ui.ctx());
        view.set_quiet(self.list_layout.quiet(view.clock().key(), self.banks_data.all()));
        // where a graph has data its track has
        let picked: Vec<LaneTrack> = self.picked_tracks().into_iter().map(|t| self.shown.tracks.track_of(t)).collect();
        let (stretches, edges) = self.list_layout.stretches(layout, &picked, frame.run);
        view.set_stretches(stretches);
        view.set_lane_edges(edges);
        self.fine.follow(&self.shown.fine, &self.signals);
        view.set_fine_clocks(self.fine.clocks());
        // every jump of the window this frame glides by the theme's length (TL-60)
        view.set_glide_length(theme.motion.glide);
        let ui = &mut self.stand(ui, rect, view);
        let first = view.cursor_moment();
        let linked = view.sync();
        let converted = self.take_converted(view);
        let kept = self.keep_keys(ui, view);
        let blocked = self.transport.blocked(view, frame.run);
        let keyed = transport::keys(ui, view, self.takes_transport_keys(), (blocked.as_deref(), frame.run))?;
        self.unlock_lanes(layout);
        self.pinned_keys(ui, view);
        let mut edit = self.keys(ui, view).or(kept);
        let cleared = self.clear_keys(ui, view, layout);
        follow_layout(view, layout);
        let dt = glide(ui.ctx(), view)?;
        let stop = self.play_stop(view, frame.run);
        let played = view.advance(&self.play_clock, stop)?;
        self.lane_motion.set_length(theme.motion.lanes);
        self.upkeep(layout, view.clock().key());
        self.step_lanes(ui.ctx(), dt);
        self.apply_peek();
        self.pick_min_px = layout.pick_min_px();
        self.torch_px = f64::from(theme.sizes.torch_px);
        let o = layout.arrangement.orientation;
        self.measure_views(layout, (theme, o));
        let mut sizes = window::sizes(theme, o);
        sizes.readout = self.bar.thickness(sizes.readout);
        let hidden = self.rows_note.with(self.hidden.room(theme, layout), theme, o);
        let tracks = Arc::clone(&self.shown.tracks);
        let overlays = core::mem::take(&mut self.layers);
        let shown = &self.shown.lanes;
        let pictures = &self.pictures;
        let laid = |t: LaneTrack| Laid::of(shown.get(&t), pictures.has(t));
        let expected = &self.expected;
        let shape = |t: LaneTrack| expected.shape(&tracks, t);
        let lane_kinds = &self.shown.lane_kinds;
        let words = &self.shown.words;
        let pair = |t: LaneTrack| {
            let kind = LaneKind::shown(t, lane_kinds, pictures);
            pair_icons_px(theme, layout.lane(t), (kind, words.get(&t)))
        };
        let lane = |t: LaneTrack, px: Option<u16>| {
            if layout.lane_folded(t) {
                fold::size(layout.folded_px(), o)
            } else {
                lane_size(theme, (&shape, t, overlays.get(&t)), (px, laid(t), pair(t)), o)
            }
        };
        // the lanes stand still under a drag, whichever lane leaves the near edge
        self.anchor = self.anchor.filter(|_| !self.organize.dragging());
        let mut a = self.arrange(layout, frame, (rect, &sizes, hidden), &lane);
        if let Some((track, into)) = self.anchor
            && let Some(s) = a.slots.iter().find(|s| s.track() == Some(track))
            && (s.across0 + into - a.scroll.offset).abs() > f32::EPSILON
        {
            self.scroll = s.across0 + into;
            a = self.arrange(layout, frame, (rect, &sizes, hidden), &lane);
        }
        let by = std::mem::take(&mut self.scroll_by);
        if by != 0.0 {
            self.scroll = a.scroll.offset + by;
            a = self.arrange(layout, frame, (rect, &sizes, hidden), &lane);
        }
        self.layers = overlays;
        self.scroll = a.scroll.offset;
        // while runs open, lanes come in above the first one in view: the list stays at its start, and what it shows does
        // not hang on which run opened first (TL-383). The list of the frame before may not know of them. Lanes that came
        // so slide in, the first without a size at first: until they stand, the start is held and no lane
        let runs_open = self.missed().max(self.list_layout.runs_wait()).is_some();
        let slides_in = self.anchor.is_none() && self.lane_motion.moving();
        let holds_start = a.scroll.offset <= 0.0 && (runs_open || slides_in);
        self.anchor = anchor_at(&a, a.scroll.offset).filter(|_| !holds_start);
        self.organize.ease(ui.ctx(), &mut a, (dt, theme.motion.reorder));
        let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
            return Err(WindowError::NotPositive);
        };
        let axis = view.axis(vp)?;
        a.sweep = view.sweep(vp).filter(|_| !self.unrolled(ui, view, &a));
        let swept = self.sweep.is_some() && a.sweep.is_some();
        self.sweep = a.sweep;
        self.lay_out_comments(&a, &axis, (view, theme));
        self.bodies.clear();
        self.bodies
            .extend(a.visible_slots().filter_map(|(_, s)| s.track().map(|t| (t, window::rect(rect.min, a.body_now(s))))));
        let held = (self.organize.dragging(), self.standing.active);
        self.strip.frame(ui, (rect.min, &mut a), theme, held);
        let pointer = window::hover_pos(ui).and_then(|p| a.hit(p.x - rect.min.x, p.y - rect.min.y));
        self.skim(ui, view, (&a, &axis), pointer.as_ref());
        let jump_lane = pointer.as_ref().and_then(|p| self.jump_lane(&a, rect.min, p));
        self.request.jump = jump_lane.as_ref().map(|l| JumpAsk::of(l.track, view)).transpose()?;
        self.request.moved_px = self.motion.frame(view, layout.follow, &axis);
        if self.request.moved_px > 0.0 {
            // the dots come back some frames after the view stops, also when nothing else asks for a frame
            ui.ctx().request_repaint();
        }
        self.request.pixels_per_point = ui.ctx().pixels_per_point();
        self.number_highlight(view.highlight());
        self.ask((&a, &axis), (view, frame.run, layout), (theme, dt), pointer.as_ref());
        if !self.still {
            // what a new list holds may move the next frame: a lane's size by its kind, the mark under the pointer
            ui.ctx().request_repaint();
        }
        let pace = self.pace(ui.ctx(), view, swept);
        self.calm_focus(ui.ctx(), pace, theme);
        self.find_strips(&a);
        self.lay_out_scopes(ui.ctx(), (&a, &axis));
        self.lay_out_keeps(ui.ctx(), (&a, &axis));
        let folding = Arc::clone(view.folding());
        let transport_bar = self.transport.bar(view, frame.run);
        let fits = self.list_layout.data(frame.run);
        let outlines = self.outlines(view, (rect.min, &a, &axis));
        let input = WindowInput {
            arrangement: &a,
            axis: &axis,
            title: frame.title,
            clock_name: frame.clock_name,
            markers: frame.markers,
            data: NO_SPANS,
            idle: &folding,
            run: frame.run,
            fits,
            readout: &[],
            lane_drag: (!self.edit_takes_drags(ui)).then_some(self.lane_drag),
            tool: self.shapes.tool,
            tool_buttons: self.own_tools(),
            pin: self.pin,
            outlines: &outlines,
            settings: true,
            strips: &self.strips,
            transport: transport_bar.as_ref(),
            tracks: Some(&tracks),
        };
        let cursor = view
            .cursor_moment()
            .and_then(|m| axis.offset_of_moment(view.clock(), m))
            .and_then(|s| axis.along_at(s));
        // placed before all that sits on the heads, which keeps its own clicks (TL-18)
        let mut organize = core::mem::take(&mut self.organize);
        // up to the one open beside a strip, whose own controls the keyboard reaches next; the others after them
        let reached = a.raised_slot().map_or(a.slots.len(), |(i, _)| i + 1);
        organize.heads(ui, (rect.min, &a), &|l| self.lane_name(l), (&self.lanes, layout), 0..reached);
        self.organize = organize;
        self.chips.clear();
        self.info_buttons.clear();
        self.gears.clear();
        self.head_rows.clear();
        self.folds.clear();
        let lanes_area = window::rect(rect.min, a.lanes_area());
        let can_post = self.editing.is_some() || self.comment_writer.is_some();
        let mut content = Content {
            step: a.head_step,
            raising: false,
            resizing: self.heads.resizing(),
            marks_to: self.marks_to(),
            tape: self.tape_ends(&axis),
            views: views::Pass {
                views: &mut self.views,
                comments: views::comment_lane(self.comments.as_mut(), self.editing.as_ref().map(|e| &e.names), can_post),
                reads: views::Reads::new(
                    (&self.store, &self.shown.tracks),
                    (theme, o),
                    &self.bodies,
                    (lanes_area, frame.run),
                    (
                        &self.signals,
                        &self.request.clock,
                        view.cursor_moment().filter(|_| view.transport().playing().is_none()),
                    ),
                ),
            },
            sources: self.sources.pass(&self.store, self.shown.tracks.apart()),
            lights: {
                self.lights.pass();
                &mut self.lights
            },
            theme,
            list: &self.shown,
            kept: &self.kept,
            provider: provider.as_deref_mut().map(|p| p as &mut dyn SurfaceProvider),
            reserved: None,
            layers: &self.layers,
            colours: &self.colours,
            heat_maps: &self.heat_maps,
            active: &self.active,
            asks: &self.request.lanes,
            parts: &mut self.parts,
            chips: &mut self.chips,
            info_buttons: &mut self.info_buttons,
            gears: &mut self.gears,
            // the host's object, its lifetime shortened to the frame's
            head_extras: head_extras.map(|host| head_extras::Row { host, widths: &mut self.extras_widths }),
            head_rows: &mut self.head_rows,
            head_facts: &self.head_facts,
            folds: &mut self.folds,
            lane_folds: self.lane_folds.pass(layout),
            overviews: &self.overviews,
            banks: &self.banks,
            keeps: &self.keeps,
            groups: &self.lanes.groups,
            info_open: self.info.open(),
            held: self.heads.held(),
            readout: &mut self.readout,
            cursor: cursor.filter(|_| view.transport().playing().is_none()),
            calm: &self.calm,
            pace,
            highlights: &self.highlights.lanes,
            expected: &self.expected,
            pictures: &mut self.pictures,
            tiling: pictures::Tiling {
                view: &self.request.clock,
                orientation: o,
                pixels_per_point: ui.ctx().pixels_per_point(),
                cursor: view.cursor(),
            },
        };
        let (before, seen) = (view.cursor_moment(), view.window());
        let marked = logweaver_marks::span!(Level::Debug, "timeline.paint.window");
        let mut w = window::show(ui, rect.min, theme, view, &input, &mut content, &mut self.scroll)?;
        drop(marked);
        self.hover_line = w.hover_line;
        self.pin.picking &= w.time_picked.is_none();
        // egui counts a widget hovered only above the topmost one that takes clicks or drags: the window's lanes
        let area = ui.allocate_rect(rect, Sense::hover());
        content.finish(&ui.painter().with_clip_rect(lanes_area), w.sweep.as_ref());
        self.note_playhead_drag(ui.ctx(), w.scrubbed);
        let shown = &self.shown.lanes;
        self.kept.retain(|t| matches!(shown.get(&t), Some(LaneBody::Heatmap(_))));
        self.keep_scroll(&a);
        self.bar.take(&mut w, (view, fits))?;
        let played_by = keyed.and(transport::ask(view, w.tools.transport.take(), frame.run)?);
        let shaped = self.shape_frame(view, (&w, &a, &axis));
        self.paint_shape(ui, theme, view, (rect.min, &a, &axis));
        edit = self.edit_frames(ui, (theme, o), view, (rect.min, &a, &axis)).or(edit);
        let keep = w.hover.as_ref().and_then(|h| self.keep_under(&a, &axis, h));
        let on_bar = matches!(keep, Some(keep::KeepUnder::Kept(..)));
        let menu = self.selection_menu(ui, (&area, &w, on_bar), view, (rect.min, &a, &axis), can_post)?;
        edit = menu.edit.clone().or(edit);
        w.selected |= cleared || shaped.selected || menu.selected;
        self.bar.publish(ui, (view, fits), self.shapes.tool, self.transport.bar(view, frame.run));
        self.chip_clicks(ui);
        self.fold_clicks(ui, layout);
        let arrow = self.lane_folds.frame(ui, layout);
        // what opened beside the strip lies over the groups' rows and takes the pointer there
        let covered = w.raised.as_ref().is_some_and(|r| ui.rect_contains_pointer(r.response.rect));
        if !covered {
            self.overview_clicks(ui, (rect.min, &a), layout);
        }
        let of_view = pointer.as_ref().and_then(|p| self.view_jump(&a, &axis, (rect.min, view), p));
        let of_track = jump_lane.and_then(|l| self.shown.tracks.get(l.track)).map(|f| f.display.as_str());
        let name = of_view.as_ref().map(|(.., name)| name.as_str()).or(of_track).unwrap_or_default();
        if jump::frame(
            ui,
            (theme, name, FloatSecs::of(axis.s_per_px())),
            view,
            (o, self.standing.keys),
            of_view.as_ref().map(|(lane, ..)| lane).or(jump_lane.as_ref()),
            of_view.as_ref().map(|(_, jump, _)| jump).or(self.shown.jump.as_ref()),
        )? {
            // this frame drew the window it left
            ui.ctx().request_repaint();
        }
        let (lanes, colours) = (&self.shown.lanes, &self.colours);
        let asks = &self.request.lanes;
        let thick = |t: LaneTrack| {
            let s = a.slots.iter().find(|s| s.track() == Some(t))?;
            Some(match o {
                Orientation::Horizontal => s.body.height(),
                Orientation::Vertical => s.body.width(),
            })
        };
        let icons = |t: LaneTrack| asks.iter().find(|l| l.track == t).map(|l| l.icons_px).filter(|i| *i > 0.0);
        let moves = |t: LaneTrack| lane_menu::Laid {
            moves: match lanes.get(&t) {
                Some(LaneBody::Events(lane)) => Some(lane.moves),
                _ => None,
            },
            kind: LaneKind::shown(t, &self.shown.lane_kinds, &self.pictures),
            packets: matches!(lanes.get(&t), Some(LaneBody::Packets(_))),
            no_icon: self.shown.words.get(&t).is_some_and(|w| w.no_icon),
            read_only: self.store.is_read_only(),
            numbers: self.shown.words.get(&t).map(|w| (w.numbers, self.shown.tracks.track_of(t))),
            split: self.shown.tracks.split(t) == Some(true),
            colour: colours.get(&t).map(|h| h.colour),
            thick: thick(t),
            icons: icons(t),
            orientation: o,
            rows: matches!(lanes.get(&t), Some(LaneBody::Events(lane)) if !lane.rows.is_empty()),
            shared: asks.iter().any(|l| l.track == t && l.range.is_some()),
            decibels: match lanes.get(&t) {
                Some(LaneBody::Heatmap(lane)) => Some(lane.range.scale != LevelScale::Linear),
                _ => None,
            },
            levels_default: self.floor_default.levels,
            value: match lanes.get(&t) {
                Some(LaneBody::Series(lane)) => lane.points.last().map(|p| p.value).or_else(|| lane.columns.last().map(|c| c.max)),
                _ => None,
            },
        };
        let host = heads::Host {
            notes: self.notes.as_ref(),
            actions: self.actions.as_ref(),
            lights: &self.lights,
            statuses: &self.shown.statuses,
            writes_lock: self.editing.as_ref().is_some_and(|e| e.writer.is_some()),
            hidden: self.hidden.list(),
        };
        let on_selection = |p| on_bar || shape::over_selection((view, &tracks), (rect.min, &a, &axis), p);
        let body = heads::body_click(ui, (w.hover.as_ref(), &a), on_selection);
        let picked = self.heads.frame(
            ui,
            (rect.min, &a, body),
            (theme, &self.shown.tracks, host, &moves),
            (&self.gears, &self.head_rows),
            ((&self.shown.words, &self.shown.offered), &self.expected, &self.views),
            layout,
        );
        let lane_action = picked.action;
        self.view_act(picked.view, view);
        edit = self.edit_picked(picked.lock, picked.convention).or(edit);
        edit = self.keep_menus(ui, &area, view, (&a, keep)).or(edit);
        let mut organize = core::mem::take(&mut self.organize);
        if let Some(r) = &w.raised {
            organize.raised(ui, (rect.min, &a), &r.response, (&self.lanes, layout));
        }
        let mut scroll = self.scroll;
        organize.follow(ui, (rect.min, &a, &mut scroll), (&self.lanes, &|| self.lane_infos()), layout);
        self.scroll = scroll;
        let lines = ui.painter().with_clip_rect(rect);
        let on = pointer.as_ref().zip(window::hover_pos(ui));
        self.links.frame(
            &lines,
            theme,
            (&self.store, &self.shown.tracks),
            (rect.min, &a, view, &axis),
            on,
            &self.info_buttons,
        );
        // what opened beside the strip lies over all the lanes show
        if let Some(r) = &w.raised {
            window::lift(ui.painter(), r);
        }
        organize.paint(ui, theme, (rect.min, &a), &|l| self.lane_name(l));
        let tip = |id: &str, ui: &mut Ui| self.views.head_tip(self.comments.as_ref(), id, ui, theme);
        let shown = info::Shown {
            from: info_read::From {
                store: &self.store,
                tracks: &self.shown.tracks,
                decoders: &self.request.decoders,
                lineage: self.links.lineage(),
                font: &self.request.font.0,
                changes: self.list_layout.changes(),
            },
            colour: &|t| self.colours.get(&t).copied(),
            notes: self.notes.as_ref(),
            waits: &|t| self.lights.waits(t),
            views: &self.views.measured,
            tip: &tip,
        };
        let asked = self.info.frame(ui, (theme, &self.shown.tracks), &self.info_buttons, &shown);
        if let Some((track, section)) = asked.inspect {
            self.inspect(track, section);
        }
        self.heads.hold(ui, asked.focused.or(arrow));
        let clocks = |key| {
            let own = self.shown.clocks.iter().map(|c| &c.clock).find(|c| c.key() == key);
            own.or_else(|| Some(view.clock()).filter(|c| c.key() == key))
        };
        let picked = self.sources.frame(ui, theme, (&self.shown.tracks, &clocks), &self.store, |host| self.peeking(host));
        let unsaved = self.sources.unsaved.frame(ui);
        let again = self.lights.frame(ui, &self.shown.tracks, self.actions.as_ref());
        organize.heads(ui, (rect.min, &a), &|l| self.lane_name(l), (&self.lanes, layout), reached..a.slots.len());
        self.organize = organize;
        let resized = self.heads.edges(ui, (rect.min, &a, &mut self.scroll), layout);
        let (resized, view_resized) = heads::Resized::split(resized);
        self.keep_scroll(&a);
        let sought = self.inspector_frame(ui.ctx(), theme, (&a, &mut *view));
        let left = self.rows_note.frame(ui, theme, (rect.min, &a));
        self.scroll_by += self.hidden.frame(ui, (theme, &self.colours), (rect.min, &a, left), layout);
        let opened = match picked {
            Some(sources::SourcesPick::Project(p)) => Some(p),
            Some(sources::SourcesPick::Peek(host, run, mode)) => {
                self.peek(host, run, mode);
                None
            }
            Some(sources::SourcesPick::PeekTop(host)) => {
                self.peek_top(host);
                None
            }
            None => None,
        };
        let went = w.clicked.as_ref().is_some_and(|hit| self.kept_click(view, (&a, &axis), hit));
        w.selected |= went;
        let click = w
            .clicked
            .as_ref()
            .filter(|_| !went)
            .and_then(|hit| self.lane_click(ui, (theme, view), (rect.min, &a, &axis), (hit, before)));
        let pointed = (click.is_some() || w.scrubbed) && view.cursor_moment() != before;
        // beside lanes on the view's clock alone a snap looks around the cursor's tick
        let at = w.pointed.filter(|_| !self.shown.fine.is_empty() && (click.is_some() || w.clicked.is_none()));
        let snap = (&mut self.request.snap, self.shown.snapped);
        let snapped = self.snapping.frame(view, layout.cursor_snap, (before, pointed, at), snap);
        if snapped == settings::Snapped::Waiting {
            // the next frame's list answers the snap
            ui.ctx().request_repaint();
        }
        if let Some(gear) = &w.settings {
            let popover = settings::popover_id(ui);
            settings::popover(gear, popover, theme, (layout, view, self.standing.peers), (&self.lanes, &self.shown.tracks));
        }
        // a snap that waits for its answer left the cursor where it was: it moves when the answer comes
        let pointer = snapped == settings::Snapped::Moved || (snapped == settings::Snapped::Not && (click.is_some() || w.scrubbed));
        // Stop is a seek for a host's player
        let by = (pointer || sought || went || played_by.stopped)
            .then_some(CursorBy::Pointer)
            .or(played.then_some(CursorBy::Playhead))
            .or((linked && view.cursor_moment() != first).then_some(CursorBy::Linked));
        let cursor_moved = by.map(|by| CursorMove { to: view.cursor(), moment: view.cursor_moment(), by });
        // a jump this frame glides from the next on
        if view.transport().playing().is_some() || view.watches_play() || view.gliding() {
            ui.ctx().request_repaint();
        }
        // a scope folded because too many rows are open opens in place of others, whatever the layout says of it
        w.toggled = w.toggled.take().filter(|key| !self.scope_clicked(key, layout));
        switches(&w, layout);
        let hovered = w.hover.as_ref().and_then(|h| track_under(&a, h));
        // over a bar or the window's edge the card is about the keep rule (TL-395)
        let over_lane = w.hover.as_ref().filter(|_| keep.is_none());
        let over_view = over_lane.and_then(|h| self.view_hit((rect.min, &a, &axis), (theme, view), h));
        let values = over_lane.and_then(|h| self.lane_pointed(&a, (view, &axis), h));
        let over_blank = over_lane.and_then(|h| self.no_data_hit(&a, (view, &axis), h));
        let over_zero = over_lane.and_then(|h| self.zero_hit(ui.painter(), theme, (&a, &axis), h));
        let over = (over_view.as_ref(), over_zero.as_ref(), over_blank.as_ref());
        let lane = over_lane.and_then(|h| lane_under(rect.min, &a, h));
        let marked = logweaver_marks::span!(Level::Debug, "timeline.paint.cards");
        let turn = over_lane.and_then(|h| self.turn_pointed(&a, view, h));
        let models = provider.as_deref_mut().and_then(|p| p.models());
        let on = (&area, lane, a.scroll.offset);
        let on_card = self.hover_card(on, theme, view, (FloatSecs::of(axis.s_per_px()), over, (values, turn)), models);
        let models = provider.as_deref_mut().and_then(|p| p.models());
        self.playhead_card((ui, theme), (rect.min, &a, &axis), view, models);
        // the icons' and the cards' models, all in one go
        if let Some(models) = provider.and_then(|p| p.models()) {
            models.draw();
        }
        let drawn = thing::Drawn {
            origin: rect.min,
            a: &a,
            axis: &axis,
            window: &w,
            markers: frame.markers,
            view,
            layout,
        };
        self.thing_card(ui, theme, drawn);
        self.pinned_frame(ui, (theme, rect.min), (&a, &axis), view);
        drop(marked);
        self.mark_active(ui, rect, theme);
        self.drawn_lanes = Some(window_path::DrawnLanes { origin: rect.min, a, axis, window: seen });
        Ok(TimelineResponse {
            time_picked: w.time_picked,
            time_picked_moment: w.time_picked_moment,
            window: w,
            hovered,
            click,
            cursor_moved,
            transport_changed: played_by.changed || menu.transport,
            edit,
            resized,
            view_resized,
            // the host knows the track, not a lane of one of its numbers (TRK-9)
            lane_action: lane_action
                .or(again)
                .or(on_card)
                .map(|c| LaneActionChosen { track: self.shown.tracks.track_of(c.track), ..c }),
            converted,
            opened,
            selection_action: menu.action,
            unsaved,
        })
    }

    /// Takes its standing among the timelines shown for this frame (TL-316); the ui it draws in. The ids of all it draws
    /// are its own, whatever `ui` the host draws it in: two timelines in one never share a menu, a drag or a popup.
    fn stand(&mut self, ui: &mut Ui, rect: Rect, view: &mut ViewState) -> Ui {
        self.standing = crate::active::draw(ui, self.id, rect, view.context());
        self.list_layout.drawn_in(ui.ctx());
        if self.standing.takes_lead {
            view.lead();
        }
        ui.advance_cursor_after_rect(rect);
        ui.new_child(UiBuilder::new().scope_id(self.id.key("ui")).max_rect(ui.max_rect()))
    }

    /// Draws the line along the top of the active timeline while several are shown.
    fn mark_active(&self, ui: &Ui, rect: Rect, theme: &Theme) {
        if self.standing.active && self.standing.several {
            ui.painter().with_clip_rect(rect).hline(
                rect.x_range(),
                rect.top() + ACTIVE_LINE_PX / 2.0,
                egui::Stroke::new(ACTIVE_LINE_PX, theme.colors.accent),
            );
        }
    }

    /// Whether the transport keys are its own this frame: turned on, and it is the timeline that takes keys.
    fn takes_transport_keys(&self) -> bool {
        self.transport_keys && self.standing.keys
    }

    /// The Escape of a time being picked, else of the lanes selected, then the tool and clear keys, while the timeline
    /// takes keys; whether they cleared the selection.
    fn clear_keys(&mut self, ui: &Ui, view: &mut ViewState, layout: &mut LayoutOwned) -> bool {
        if !self.standing.keys {
            return false;
        }
        if self.pick_escape(ui) {
            return false;
        }
        self.organize.escape(ui, view, layout);
        self.shape_keys(ui, view)
    }

    /// Writes what a lane's menu asked of its track: the sync lock, or what its numbers mean as an orientation (TL-389).
    fn edit_picked(
        &mut self,
        lock: Option<heads::SyncLockAsked>,
        convention: Option<(LaneTrack, lane_menu::ConventionAsked)>,
    ) -> Option<EditEvent> {
        let locked = lock.and_then(|lock| self.write_sync_lock(lock));
        let kept =
            convention.map(|(track, asked)| EditEvent::of_convention(&self.store, self.path_writer.as_deref_mut(), (track.track, asked)));
        kept.or(locked)
    }

    /// Sends the sync lock `lock` asked for in a lane's menu to the clip writer (TL-165, TL-192): the host lays the lane
    /// out from what its project then holds.
    fn write_sync_lock(&mut self, lock: heads::SyncLockAsked) -> Option<EditEvent> {
        let e = self.editing.as_mut()?;
        e.write(&self.store, eventfull_view::edit::ClipWrite::SyncLock { track: lock.track.track, on: lock.on })
    }

    /// A click on a lane: its packet row and its items selected, and where the cursor went; `before` is where the
    /// cursor was.
    fn lane_click(
        &mut self,
        ui: &Ui,
        (theme, view): (&Theme, &mut ViewState),
        (origin, a, axis): (Pos2, &Arrangement, &TimeAxis),
        (hit, before): (&Hit, Option<Moment>),
    ) -> Option<Click> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let track = a.slots.get(slot).and_then(Slot::track).map(|t| self.active_layer(t));
        if let Some(track) = track {
            self.click(track, f64::from(along));
        }
        let moment = view.cursor_moment()?;
        // a view that takes the pointer itself saw the click; a passive one selects what it hit (TL-202)
        if let Some(id) = a.slots.get(slot).and_then(Slot::view) {
            let taken = self.views.measured(id).is_none_or(|m| m.takes_pointer);
            if !taken {
                let id = id.to_owned();
                let h = self.view_hit((origin, a, axis), (theme, view), hit).map(|(_, h)| h);
                self.view_click(ui, view, (&id, h.as_ref()));
            }
        } else {
            self.select_click(ui, view, (a, hit), (moment, before));
        }
        Some(Click { tick: moment.floor(), moment, track })
    }

    /// Whether editing takes a plain drag on the lanes this frame: a drawing tool is picked, or Alt draws a span.
    fn edit_takes_drags(&self, ui: &Ui) -> bool {
        self.editing.as_ref().is_some_and(|e| e.editor.tool().is_some() || ui.input(|i| i.modifiers.alt))
    }

    /// The edit keys pressed this frame, run at the target the view and the hovered item give.
    /// The comment keys, then the edit keys, then the comments' upkeep: what this frame's keys edited.
    fn keys(&mut self, ui: &Ui, view: &mut ViewState) -> Option<EditEvent> {
        if let Some(c) = self.comments.as_mut().filter(|_| self.standing.keys) {
            c.keys(ui, view, self.editing.as_ref(), self.comment_writer.is_some());
        }
        let edit = self.edit_keys(ui, view);
        self.comment_upkeep(ui, view);
        edit
    }

    /// The edit tools' frame over the lanes, then the comment lane's: what they edited.
    fn edit_frames(
        &mut self,
        ui: &mut Ui,
        (theme, o): (&Theme, Orientation),
        view: &mut ViewState,
        (origin, a, axis): (Pos2, &Arrangement, &TimeAxis),
    ) -> Option<EditEvent> {
        let mut edit = None;
        if let Some(e) = &mut self.editing {
            let scene = edit::Scene {
                store: &self.store,
                theme,
                view,
                axis,
                o,
                bodies: &self.bodies,
                area: window::rect(origin, a.body),
                lanes: &self.shown.lanes,
                colours: &self.colours,
                focused: self.comments.as_ref().and_then(|c| c.view.focused()),
            };
            edit = e.frame(ui, &scene);
            // an item dragged past the lanes' ends pans the view, as the window's drags along time do (TL-159)
            if e.editor.gesture().is_some() {
                crate::window::edge_pan(ui, origin, view, a);
            }
        }
        self.comment_frame(ui, (theme, o), view).or(edit)
    }

    /// The card under the pointer (TL-182): a view lane's hit, else the hovered items once the layout read them, else
    /// a row's mark of zero past its range (TL-308) or a stretch without data (TL-325), else what a lane of `values` holds
    /// there (TL-350). An orientation's lane shows its thing turned, before all but the first over its icons (TL-390). The host's
    /// entry chosen on it (TL-363).
    fn hover_card(
        &mut self,
        (area, lane, scroll): (&egui::Response, Option<(Rect, Orientation)>, f32),
        theme: &Theme,
        view: &ViewState,
        (point, (over_view, over_zero, over_blank), (values, turn)): (FloatSecs, Over<'_>, (Option<LanePointed>, Option<TurnPointed>)),
        models: Option<&mut dyn ModelProvider>,
    ) -> Option<LaneActionChosen> {
        let reached = self.pair.as_ref().and_then(|p| self.lane_rect(p.reaches?));
        let Self { id, shown, request, popup, pair, pinned, .. } = self;
        let pair_of = |lane, item| pair.as_ref().filter(|p| p.is_over(lane, item));
        let h = &shown.hovered;
        let clock = view.clock();
        // a turn is read in the frame that asks for it: one that is not there is not waited for
        let turns_none = turn.is_none() && turns::asks_pointer(request);
        let read = h.read_for(request.hover.as_ref()).filter(|_| !h.items.is_empty() && !pinned.waits());
        let under = if let Some((id, hit)) = over_view.filter(|(_, h)| !h.title.is_empty()) {
            hover::Under::View(id, hit)
        } else if let Some(p) = read.and_then(|a| pair_of(a.track, Some(a.lone()?))) {
            hover::Under::Pair(p)
        } else if let Some(t) = turn.as_ref().filter(|t| t.on_icons && pair_of(t.track, None).is_none()) {
            hover::Under::Lane(t.track, &t.card, Some(&t.turn))
        } else if let Some(a) = read {
            let mark = match shown.lanes.get(&a.track) {
                Some(LaneBody::Events(lane)) => lane.marks.iter().find(|m| m.ordinals.start == a.ordinals.start),
                _ => None,
            };
            let own = shown.own_clock(request, a.track);
            let card = ItemsCard {
                clock: own.map_or(clock, |o| &o.clock),
                // the view's cursor has no tick on a clock without a map
                cursor: view.cursor_moment().filter(|_| own.is_none()),
                point: Some(point),
                count: a.ordinals.end - a.ordinals.start,
                group: h.group.as_ref(),
                near: h.near,
                items: &h.items,
                shown: &h.shown,
                tooltip: &h.tooltip,
                checked: mark.map_or(Checked::Read, Mark::checked),
                unread: mark.map_or(0, |m| m.unread),
            };
            hover::Under::Items((a.subject(), h.lit.clone()), card)
        } else if let Some((id, hit)) = over_zero {
            hover::Under::View(id, hit)
        } else if let Some(hit) = over_blank {
            hover::Under::NoData(hit)
        } else if let Some(p) = request.pointed.and_then(|(track, _)| pair_of(track, None)) {
            hover::Under::Pair(p)
        } else if let Some((track, card)) = &values {
            let turned = turn.as_ref().filter(|t| t.track == *track).map(|t| &t.turn);
            hover::Under::Lane(*track, card, turned)
        } else if let Some(t) = &turn {
            // a lane of data on a clock of its own shows no values
            hover::Under::Lane(t.track, &t.card, Some(&t.turn))
        } else if request.hover.is_some() || (request.pointed.is_some() && !turns_none) {
            hover::Under::Pending
        } else {
            hover::Under::Nothing
        };
        let scene = hover::Scene {
            theme,
            clock,
            own: &shown.clocks,
            point: Some(point),
            stand: hover::Stand { visible: view.window().visible(clock).ok(), scroll },
            gliding: view.gliding(),
            moving: self.calm.moving(),
        };
        // a card of two linked items lies outside the lanes of both
        let lane = match (&under, reached) {
            (hover::Under::Pair(_), Some(to)) => lane.map(|(rect, o)| (rect.union(to), o)),
            _ => lane,
        };
        popup.frame((area, id.key("hover-card"), models), scene, (lane, under))
    }

    fn edit_keys(&mut self, ui: &Ui, view: &ViewState) -> Option<EditEvent> {
        let e = self.editing.as_mut()?;
        e.editor.set_clock(view.clock().key());
        e.editor.refresh(&self.store);
        if !self.standing.keys {
            return None;
        }
        let target = edit_target(view, &self.shown, &self.request);
        e.keys(ui, &self.store, &target)
    }

    /// The comments' upkeep before the lanes are arranged: the threads read again, the composer opened that the
    /// comment key asked for, once the layout read the spans of the items it anchors.
    fn comment_upkeep(&mut self, ui: &Ui, view: &mut ViewState) {
        let Some(c) = &mut self.comments else { return };
        c.refresh(&self.store, view, &self.shown.tracks);
        let asked = self.editing.as_mut().is_some_and(|e| core::mem::take(&mut e.compose_asked));
        if c.take_compose_asked() || asked {
            let hovered = hovered_item(&self.shown, &self.request).map(|(item, _)| item);
            c.compose(view, hovered);
        }
        c.take_spans(view, &self.shown.tracks, &self.shown.spans);
        self.request.spans.clear();
        self.request.spans.extend_from_slice(c.spans_asked());
        if c.is_waiting() {
            // the next frame's list holds the items' spans
            ui.ctx().request_repaint();
        }
    }

    /// The focused thread's card and the composer: what their clicks and keys edited. The comment lane itself is a view
    /// lane, painted with the lanes (TL-202).
    fn comment_frame(&mut self, ui: &mut Ui, (theme, o): (&Theme, Orientation), view: &mut ViewState) -> Option<EditEvent> {
        let c = self.comments.as_mut()?;
        let cards = comments::CardScene {
            theme,
            o,
            store: &self.store,
            tracks: &self.shown.tracks,
            keys: self.standing.keys,
        };
        let (names, editor) = match &mut self.editing {
            Some(e) => (Some(&e.names), Some(&mut e.editor)),
            None => (None, None),
        };
        let writer: Option<&mut dyn eventfull_view::comments::CommentWriter> = match &mut self.comment_writer {
            Some(w) => Some(w.as_mut()),
            None => editor.map(|e| e as &mut dyn eventfull_view::comments::CommentWriter),
        };
        c.cards(ui, view, &cards, comments::Hand { names, writer, part: self.thread_part.as_mut() })
    }

    /// A click at `along` on `track`'s packet lane selects the row there, or lets go of it when it was selected.
    fn click(&mut self, track: LaneTrack, along: f64) {
        let Some(LaneBody::Packets(lane)) = self.shown.lanes.get(&track) else {
            return;
        };
        let Some(items) = lane.at(along).filter(|o| o.end - o.start == 1) else {
            return;
        };
        let by = (&self.request, &*self.shown.tracks);
        let Some(item) = self.list_layout.named(&self.store, by, (track, &items)).pop() else {
            return;
        };
        let item = (track, item);
        self.selected = (self.selected != Some(item)).then_some(item);
    }

    /// A click on a chip makes its track the one its lane's pointer reads.
    fn chip_clicks(&mut self, ui: &Ui) {
        let mut clicked = None;
        for head::ChipAt { host, track, rect, .. } in &self.chips {
            let (host, track) = (*host, *track);
            let id = ui.scope_id().with(("eventfull-layer-chip", host, track));
            let resp = ui.interact(*rect, id, Sense::click());
            let name = self.shown.tracks.get(track).map_or("", |f| f.display.as_str());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.active_layer(host) == track, name));
            if resp.clicked() {
                clicked = Some((host, track));
            }
        }
        if let Some((host, track)) = clicked {
            self.set_active_layer(host, track);
        }
    }

    /// A click on a folded row's head opens the fold of its lane, written into `layout` (TL-199).
    fn fold_clicks(&self, ui: &Ui, layout: &mut LayoutOwned) {
        for &(track, r) in &self.folds {
            let resp = ui.interact(r, ui.scope_id().with(("eventfull-row-fold", track)), Sense::click());
            let name = self.shown.tracks.get(track).map_or("", |f| f.display.as_str());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Show all rows of {name}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                layout.lane_mut(track).rows_open = true;
            }
        }
    }

    /// Tells the editor the lanes whose sync lock is off: a ripple leaves their clips in place (TL-165).
    fn unlock_lanes(&mut self, layout: &LayoutOwned) {
        if let Some(e) = &mut self.editing {
            e.editor.set_unlocked(layout.lanes.iter().filter(|l| l.sync_off).map(|l| l.track));
        }
    }

    /// Follows the runs the signal lanes read, and where their banks have data.
    fn follow_banks(&mut self, ctx: &egui::Context) {
        self.signals.follow(&self.store);
        if self.banks_data.follow(&self.store, &self.shown.tracks, &self.signals) {
            ctx.request_repaint();
        }
    }

    /// The clicks on the strips of folded groups: a lane is picked, a group opens.
    fn overview_clicks(&mut self, ui: &mut Ui, (min, a): (Pos2, &Arrangement), layout: &mut LayoutOwned) {
        let (lane, opened) = self.overviews.frame(ui, (min, a), &|l| self.lane_name(l), layout);
        if let Some(key) = opened {
            if !self.scope_clicked(&key, layout) {
                layout.set_collapsed(&key, false);
            }
            ui.ctx().request_repaint();
        }
        if let Some(lane) = lane {
            self.organize.pick(lane);
        }
    }

    /// Lays out the rows of the folded scopes of signals on screen (TL-394).
    fn lay_out_scopes(&mut self, ctx: &egui::Context, (a, axis): (&Arrangement, &TimeAxis)) {
        let row = |s: &'_ Slot| match a.orientation {
            Orientation::Horizontal => s.body.height(),
            Orientation::Vertical => s.body.width(),
        };
        let folded = a.visible_slots().filter_map(|(_, s)| match &s.kind {
            SlotKind::Group { key: GroupKeyOwned::Path { segments }, collapsed: true, .. } => Some((segments.as_slice(), row(s))),
            _ => None,
        });
        let folded: Vec<_> = folded.collect();
        let clocks = &self.shown.clocks;
        let own = |key: ClockKey| {
            let own = clocks.iter().find(|c| c.clock.key() == key)?;
            Some((own.clock.clone(), own.axis(axis)?))
        };
        let from = banks::From {
            store: &self.store,
            tracks: &self.shown.tracks,
            signals: &self.signals,
            clock: &self.request.clock,
        };
        self.banks.lay_out((ctx, &self.views), from, (axis, &own), &folded);
    }

    /// A click on the group `key`: true where it opened a scope of signals that was folded for room, which the layout
    /// does not say.
    fn scope_clicked(&mut self, key: &GroupKeyOwned, layout: &LayoutOwned) -> bool {
        let is_all = self.banks.clicked(key, layout);
        if is_all {
            // the same layout, other scopes open
            self.built = None;
        }
        is_all
    }

    /// Finds the pinned lanes that are strips: pictures, and the views that say so.
    fn find_strips(&mut self, a: &Arrangement) {
        self.strips.clear();
        let strip = |s: &Slot| match &s.kind {
            SlotKind::Track(t) => self.pictures.has(*t),
            SlotKind::View(id) => self.views.measured(id).is_some_and(|m| m.strip),
            SlotKind::Group { .. } | SlotKind::Clock(_) => false,
        };
        self.strips.extend(a.slots.iter().enumerate().filter(|(_, s)| s.pinned && strip(s)).map(|(i, _)| i));
    }

    /// Lays the comment lane out: as many rows as it holds at the size a person gave it.
    fn lay_out_comments(&mut self, a: &Arrangement, axis: &TimeAxis, (view, theme): (&ViewState, &Theme)) {
        let Some(c) = &mut self.comments else { return };
        let across = a.slots.iter().find(|s| s.view() == Some(COMMENTS_VIEW)).map(|s| match a.orientation {
            Orientation::Horizontal => s.body.height(),
            Orientation::Vertical => s.body.width(),
        });
        c.lay_out(axis, view, (theme, across));
    }

    /// Rebuilds the lanes when the catalogue's version or the layout moved.
    fn upkeep(&mut self, layout: &LayoutOwned, reference: ClockKey) {
        let tracks = &self.shown.tracks;
        let revision = self.expected.revision();
        let views = (self.views.revision, self.comments.is_some(), self.alone);
        if self.built.as_ref().is_some_and(|(v, e, l)| *v == tracks.version() && *e == revision && l == layout) && self.built_views == views
        {
            return;
        }
        let infos = self.lane_infos();
        let mut lanes = eventfull_view::lanes::build(&infos, layout, reference, |from, to| tracks.has_path(from, to));
        let of_banks = if self.alone.is_none() { tracks } else { &Tracks::default() };
        self.banks.follow(&self.store, (of_banks, reference), &mut self.views, layout);
        self.signals.keep_shown(tracks);
        self.views.renumber(views.1);
        let mut infos_of_views = self.views.infos(views.1, reference);
        infos_of_views.extend_from_slice(self.banks.infos());
        let folded = self.banks.folded_in(layout);
        lanes.place_views(&infos_of_views, folded.as_ref().unwrap_or(layout), reference);
        self.colours = eventfull_view::colour::lane_colours(&infos, &lanes, layout);
        let of_banks = self.banks.hidden(layout);
        let names = self.views.names(views.1).chain(of_banks.iter().map(|(id, name)| (id.as_str(), name.as_str())));
        let mut hidden = hidden::list(tracks, &self.shown.lane_kinds, names, layout);
        // alone, a lane keeps the colour it has among the others, and the others are not hidden lanes
        if let Some(lane) = self.alone {
            let (infos, layout) = eventfull_view::alone::alone(lane, &infos, layout);
            lanes = eventfull_view::lanes::build(&infos, &layout, reference, |from, to| tracks.has_path(from, to));
            hidden.clear();
            // a track of rows asked for alone may stand nowhere in the layout
            if !lanes.rows.contains(&lane) && infos.iter().any(|t| t.lane() == lane && !t.counts_time) {
                lanes.rows.push(lane);
            }
        }
        let named = lanes.rows.iter().filter_map(|t| tracks.get(*t));
        self.rows_note.follow(named.map(|f| f.display.clone()).collect());
        self.lane_motion.rebuilt(&self.lanes, &lanes);
        self.lanes = lanes;
        self.built_views = views;
        self.hidden.follow(hidden, layout);
        self.heat_maps = layout.lanes.iter().filter_map(|d| Some((d.lane(), d.heat_map?))).collect();
        self.layers.clear();
        let entries = self.lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
        for e in entries {
            let eventfull_view::lanes::Entry::Track { track, over, .. } = e else {
                continue;
            };
            if over.is_empty() {
                continue;
            }
            // a layer pinned to a run other than its track's current one is listed, not drawn
            let drawn = |l: &eventfull_view::LayerRef| l.run.is_none_or(|r| tracks.get(l.track).is_some_and(|f| f.run == r));
            let layers = over.iter().filter(|l| l.lane() != *track).map(|l| (l.lane(), drawn(l))).collect();
            self.layers.insert(*track, layers);
        }
        self.active
            .retain(|host, layer| self.layers.get(host).is_some_and(|l| l.iter().any(|(t, d)| t == layer && *d)));
        self.built = Some((tracks.version(), revision, layout.clone()));
    }

    /// Writes [Self::peek] into [Self::layers]: a hidden layer shown as a lane of its own under its track (TRK-23).
    /// Run again whether or not [Self::upkeep] rebuilt the layers, since it may have kept an older pin's row.
    fn apply_peek(&mut self) {
        let mut peeked = BTreeSet::new();
        for (&host, &run) in &self.peek {
            let pinned = host.pinned(run);
            self.layers.entry(host).or_default().push((pinned, true));
            peeked.insert(pinned);
        }
        for old in self.peeked.difference(&peeked) {
            let host = LaneTrack { run: None, ..*old };
            if let Some(layers) = self.layers.get_mut(&host) {
                layers.retain(|(t, _)| t != old);
            }
            // a pinned lane is not a catalogue track the usual cache outlives: drop it once no longer peeked, or its
            // stale body would linger forever (nothing else ever prunes it).
            self.shown.lanes.remove(old);
            self.shown.icon_rows.remove(old);
            self.shown.words.remove(old);
            self.shown.lane_kinds.remove(old);
        }
        self.peeked = peeked;
    }

    fn arrange(
        &self,
        layout: &LayoutOwned,
        frame: &Frame<'_>,
        (rect, sizes, hidden): (Rect, &arrange::Sizes, arrange::HiddenRoom),
        lane: &dyn Fn(LaneTrack, Option<u16>) -> LaneSize,
    ) -> Arrangement {
        let view = |id: &str, px: Option<u16>| {
            if layout.view_folded(id) {
                fold::size(layout.folded_px(), layout.arrangement.orientation)
            } else {
                self.views.size(id, px)
            }
        };
        arrange::arrange(&Input {
            settings: layout.arrangement,
            ruler_style: layout.ruler_style,
            narrow_ruler: frame.narrow_ruler,
            size: [rect.width(), rect.height()],
            sizes,
            lanes: &self.lanes,
            motion: Some(&self.lane_motion),
            lane,
            scroll: self.scroll,
            markers: !frame.markers.is_empty(),
            view: &view,
            hidden,
        })
    }

    /// Where the window, or a lane's edge dragged past an end of the lanes, scrolled them from `a`'s scroll: the next
    /// frame keeps the lane now at the near edge there.
    fn keep_scroll(&mut self, a: &Arrangement) {
        if (self.scroll - a.scroll.offset).abs() > f32::EPSILON {
            self.anchor = anchor_at(a, self.scroll);
        }
    }

    /// Lays out the visible lanes of `a` into the list drawn, as of the store now, `dt` of wall time after the last frame.
    fn ask(
        &mut self,
        (a, axis): (&Arrangement, &TimeAxis),
        (view, run, layout): (&ViewState, Option<TickSpan>, &LayoutOwned),
        (theme, dt): (&Theme, Duration),
        pointer: Option<&Hit>,
    ) {
        let under = pointer.and_then(|p| self.under(a, p));
        let empty = pointer.filter(|_| under.is_none()).and_then(|p| self.empty_ask(a, (view, axis), p));
        self.pointer_on_items = under.is_some();
        let hover = under.or_else(|| self.pin_ask(view));
        let pointed = pointer.and_then(|p| self.pointed(a, (view, axis), p));
        let turned = self.turns_asked(a, view, pointer);
        let r = &mut self.request;
        r.turned = turned;
        r.pointed = pointed;
        r.pointed_beside.clear();
        if let (Some((track, _)), Some(host)) = (pointed, pointer.and_then(|p| host_under(a, p))) {
            let drawn = self.layers.get(&host).into_iter().flatten().filter(|(_, drawn)| *drawn).map(|(t, _)| *t);
            r.pointed_beside.extend(std::iter::once(host).chain(drawn).filter(|t| *t != track));
        }
        r.selected = self.selected;
        r.answered = r.decoders.0.answered();
        if r.clock != *view.clock() {
            r.clock.clone_from(view.clock());
        }
        r.hover = hover;
        r.empty = empty;
        r.window = view.window();
        if !Arc::ptr_eq(&r.idle.0.0, view.folding()) {
            r.idle.0 = list::FoldingRef(Arc::clone(view.folding()));
        }
        r.idle.1 = view.idle();
        r.origin = run.map(|s| s.start());
        r.end = run.map(|s| s.end());
        r.to_now = self.now.is_some();
        self.now_at = self.now.and_then(|now| Some((now, along(axis, &axis.anchor().same_clock(view.clock())?, now))));
        r.along_px = f64::from(a.along_len());
        r.orientation = a.orientation;
        r.cursor = view.cursor();
        r.font = (theme.label_font(), events::line_px(theme));
        r.instead.clear();
        r.instead.extend(self.instead.iter().map(|(&t, &run)| (t, run)));
        r.computed.clear();
        r.computed.extend(self.computed.iter().map(|(&t, over)| (t, over.span)));
        r.lanes.clear();
        r.filters.clear();
        r.folded.clear();
        r.folded.extend(
            a.visible_slots()
                .filter(|(_, s)| matches!(s.kind, SlotKind::Group { collapsed: true, .. }))
                .flat_map(|(_, s)| s.tracks()),
        );
        r.inspected.clear();
        r.inspected.extend(self.inspector.opened().map(|(t, _)| t));
        r.menus.clear();
        r.menus.extend(self.heads.held().iter().filter_map(LaneId::track));
        for (_, s) in a.visible_slots() {
            let Some(host) = s.track() else { continue };
            let thick = match a.orientation {
                Orientation::Horizontal => s.body.height(),
                Orientation::Vertical => s.body.width(),
            };
            let over = self.layers.get(&host).map_or(&[][..], Vec::as_slice);
            let kind = LaneKind::shown(host, &self.shown.lane_kinds, &self.pictures);
            let icons = icon_row_px(pair_icons_px(theme, layout.lane(host), (kind, self.shown.words.get(&host))), thick);
            layers::plan((&self.shown.tracks, &self.colours), host, over, (icons, thick), &mut self.parts);
            filtered::ask_parts(&self.filters, &self.parts, r);
            let shared = self.parts.len() > 1;
            let clock = self.lanes.groups.get(s.lane_group).filter(|g| !g.main).map(|g| g.clock);
            let from = r.lanes.len();
            // one line has no room for a lane per channel
            let folded = layout.lane_folded(host);
            r.lanes.extend(self.parts.iter().filter(|p| p.drawn).map(|p| {
                let def = layout.lane(p.track);
                LaneAsk {
                    across_px: p.across.1 - p.across.0,
                    at_px: p.across.0,
                    range: p.scale.filter(|_| shared).map(|k| (host, k)),
                    clock,
                    channels: if folded {
                        Channels::Overlay
                    } else {
                        def.map_or(Channels::Auto, |d| d.channels)
                    },
                    icons_px: if p.track == host { icons } else { 0.0 },
                    pictures: self.pictures.has(p.track),
                    ..LaneAsk::of(p.track, def, self.floor_default)
                }
            }));
            ranges::hold_shared(r.lanes.get_mut(from..).unwrap_or_default());
        }
        let from = banks::From {
            store: &self.store,
            tracks: &self.shown.tracks,
            signals: &self.signals,
            clock: view.clock(),
        };
        self.banks.own_clocks(from, &mut r.own_clocks);
        let (tracks, floor) = (&self.shown.tracks, self.floor_default);
        let ask = |t: LaneTrack| tracks.get(t).map(|_| LaneAsk::of(t, layout.lane(t), floor));
        self.overviews.ask(a, &ask, &mut r.lanes);
        clip_asks(self.editing.as_mut().map(|e| &mut e.editor), &self.store, view.clock().key(), r);
        r.framed.clear();
        r.framed.extend(self.pictures.framed());
        if r.waveforms != self.waveforms {
            r.waveforms.clone_from(&self.waveforms);
        }
        edges(&self.store, &self.shown.tracks, r);
        let ease = (dt, theme.motion.range);
        self.still = !self.list_layout.lay_out(&self.store, &self.request, ease, &mut self.shown);
    }

    /// What the pointer at `hit` points at in an event lane ([EventLane::pointed]): an item wide enough picked alone,
    /// else the beam over the mark nearest within reach, in a lane of rows among the marks of the row under it (TL-199,
    /// TL-206). In a packet lane, the packet row under it.
    fn under(&self, a: &Arrangement, hit: &Hit) -> Option<HoverAsk> {
        let Hit::Lane { slot, along, across } = *hit else { return None };
        let track = self.active_layer(a.slots.get(slot)?.track()?);
        let along = f64::from(along);
        let lane = match self.shown.lanes.get(&track) {
            Some(LaneBody::Events(lane)) => lane,
            Some(LaneBody::Packets(lane)) => return lane.at(along).map(|ordinals| HoverAsk::new(track, (ordinals, false), along)),
            _ => return None,
        };
        let at = self.request.lanes.iter().find(|l| l.track == track).map_or(0.0, |l| l.at_px);
        let at = (along, f64::from(across - at));
        let f = lane.pointed(at, self.pick_min_px)?;
        Some(HoverAsk {
            torch: lane.torch(at, self.torch_px),
            ..HoverAsk::new(track, (f.ordinals(), f.alone), along)
        })
    }

    /// The lane under `hit` as its jump buttons need it (TL-27), its body placed from `min`.
    fn jump_lane(&self, a: &Arrangement, min: Pos2, hit: &Hit) -> Option<jump::JumpLane> {
        let Hit::Lane { slot, .. } = *hit else { return None };
        let s = a.slots.get(slot)?;
        let track = self.active_layer(s.track()?);
        Some(jump::JumpLane {
            id: egui::Id::unique(track),
            track,
            body: window::rect(min, s.body),
            stops: jump::StopKind::of(self.shown.tracks.stored(track).map(|f| &f.kind)),
            has_filter: self.request.filters.iter().any(|f| f.track == track) || self.filters.contains_key(&track),
        })
    }

    /// The view lane under `hit` with jumps of its own (TL-394), where they go from the cursor, and its name.
    fn view_jump(
        &self,
        a: &Arrangement,
        axis: &TimeAxis,
        (min, view): (Pos2, &ViewState),
        hit: &Hit,
    ) -> Option<(jump::JumpLane, list::Jump, String)> {
        let Hit::Lane { slot, across, .. } = *hit else { return None };
        let s = a.slots.get(slot)?;
        let id = s.view()?;
        let lane = self.views.get(id)?;
        // no track: the answer is this one, asked for here
        let track = LaneTrack::of(TrackId(0));
        let ask = JumpAsk::of(track, view).ok()?;
        let ends = lane.jump_moments(view.clock(), (ask.from, FloatSecs::of(axis.s_per_px())), across)?;
        let lane_of = jump::JumpLane {
            id: egui::Id::unique(id),
            track,
            body: window::rect(min, s.body),
            stops: jump::StopKind::Change,
            has_filter: false,
        };
        Some((lane_of, list::Jump { ask, ends, matches: None }, lane.name().to_owned()))
    }

    /// This frame's time and how it moved the lanes' content on screen; `swept` while a sweep draws it standing.
    fn pace(&self, ctx: &egui::Context, view: &ViewState, swept: bool) -> calm::Pace {
        let moved = match (self.motion.stepped(swept), view.transport().moves()) {
            (true, true) => calm::Moved::Live,
            _ if hover::in_hand(ctx) => calm::Moved::InHand,
            (false, _) => calm::Moved::Not,
            (true, false) => calm::Moved::Window,
        };
        // a time egui cannot tell (not finite, below zero) stands
        let now = Duration::try_from_secs_f64(ctx.input(|i| i.time)).unwrap_or(Duration::ZERO);
        calm::Pace { now, moved, dims: self.spotlight }
    }

    /// Calms the dimming around the marks under the pointer (TL-206), and asks for the frame of its next change.
    fn calm_focus(&mut self, ctx: &egui::Context, pace: calm::Pace, theme: &Theme) {
        let pick = self.request.hover.as_ref().and_then(|h| {
            let (_, body) = self.bodies.iter().find(|(t, _)| *t == h.track)?;
            Some(calm::Pick { lane: h.track, focus: h.focus(), torch: h.torch, body: *body })
        });
        if let Some(wait) = self.calm.frame(pace, pick, &theme.motion) {
            ctx.request_repaint_after(wait);
        }
    }

    /// Gives the view the time under the pointer over the main lanes, the ruler or the marker column, None elsewhere
    /// (IX-1). A change asks for another frame, so a linked view drawn before this one in the frame shows it.
    fn skim(&mut self, ui: &Ui, view: &mut ViewState, (a, axis): (&Arrangement, &TimeAxis), hit: Option<&Hit>) {
        let along = match hit {
            Some(&Hit::Lane { slot, along, .. }) => a
                .slots
                .get(slot)
                .filter(|s| self.lanes.groups.get(s.lane_group).is_none_or(|g| g.main))
                .map(|_| along),
            Some(&(Hit::Ruler(along) | Hit::Markers(along))) => Some(along),
            _ => None,
        };
        let at = along.and_then(|x| view.free_moment(axis.offset_at(f64::from(x)), FloatSecs::of(axis.s_per_px())).ok());
        if at != self.skimmed {
            self.skimmed = at;
            view.set_skim_moment(at);
            ui.ctx().request_repaint();
        }
    }

    /// The series lane under `hit`, the layer its pointer reads, and the tick of the view's clock there.
    fn pointed(&self, a: &Arrangement, (view, axis): (&ViewState, &TimeAxis), hit: &Hit) -> Option<(LaneTrack, Tick)> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let track = self.active_layer(a.slots.get(slot)?.track()?);
        if !matches!(self.shown.tracks.get(track).map(|f| &f.kind), Some(TrackShape::Series { .. })) {
            return None;
        }
        let s = axis.offset_at(f64::from(along));
        let tick = view.window().tick_at(view.clock(), s, Rounding::NearestEven).ok()?;
        Some((track, tick))
    }
}

/// What a card under the pointer may be about besides items and values: a view lane's hit, a row's mark
/// of zero past its range (TL-308), then a stretch without data (TL-325).
type Over<'a> = (Option<&'a (String, ViewHit)>, Option<&'a (String, ViewHit)>, Option<&'a hover::NoDataHit>);

/// The first track's lane at or past `offset` across, and how far into it `offset` lies: what keeps the lanes in place
/// while the list changes.
/// Fills `r`'s edges: the live edge of each run being written whose tracks it reads, as `store` says now, when the
/// frame is built (TRK-2).
fn edges(store: &Store, tracks: &Tracks, r: &mut Request) {
    let mut edges = core::mem::take(&mut r.edges);
    edges.clear();
    let asked = r
        .lanes
        .iter()
        .map(|a| a.track)
        .chain(r.jump.map(|j| j.track))
        .chain(r.snap.and_then(|s| Some(tracks.parts(s.track).next()?.lane())));
    for lane in asked {
        let Some(f) = tracks.get(lane).filter(|f| f.live) else { continue };
        if edges.iter().any(|e| e.run == f.run && e.clock == f.clock) {
            continue;
        }
        if let Some(at) = store.covered(f.run, f.clock) {
            edges.push(Edge { run: f.run, track: None, clock: f.clock, at });
        }
    }
    r.edges = edges;
}

/// The part in view of the lane under `hit`, the window's corner at `min`, and which way its time runs.
fn lane_under(min: Pos2, a: &Arrangement, hit: &Hit) -> Option<(Rect, Orientation)> {
    let Hit::Lane { slot, .. } = *hit else { return None };
    let slot = a.slots.get(slot)?;
    Some((window::rect(min, a.body_now(slot).intersect(&a.clip_of(slot))), a.orientation))
}

fn anchor_at(a: &Arrangement, offset: f32) -> Option<(LaneTrack, f32)> {
    a.slots
        .iter()
        .filter(|s| s.across1 > offset)
        .find_map(|s| s.track().map(|t| (t, offset - s.across0)))
}

/// How a track's items are stored, where the catalogue or an expected lane says.
type ShapeOf<'a> = &'a dyn Fn(LaneTrack) -> Option<TrackShape>;

/// The track of `a` whose lane or head `hit` is on.
fn track_under(a: &Arrangement, hit: &Hit) -> Option<LaneTrack> {
    match hit {
        Hit::Lane { slot, .. } | Hit::Head(slot) => a.slots.get(*slot).and_then(Slot::track),
        _ => None,
    }
}

/// A lane's size: the layout's, else by its kind: a lane drawing a series is large, a packet column wide.
/// What a lane shows, as far as its size goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Laid {
    /// Packet rows (E14).
    Packets,
    /// Pictures (TL-38): as large as a series.
    Pictures,
    /// Overlapping items in this many rows (TL-199): at least [row_px] each.
    Rows(u16),
    /// Anything else.
    Other,
}

impl Laid {
    /// That of a lane with `body`, or one of pictures.
    fn of(body: Option<&LaneBody>, pictures: bool) -> Self {
        match body {
            _ if pictures => Self::Pictures,
            // an edit track's clips draw pictures and waveforms: a picture lane's size (TL-163)
            Some(LaneBody::Clips(_)) => Self::Pictures,
            Some(LaneBody::Packets(_)) => Self::Packets,
            Some(LaneBody::Events(lane)) if !lane.rows.is_empty() => Self::Rows(u16::try_from(lane.rows.len()).unwrap_or(u16::MAX)),
            _ => Self::Other,
        }
    }
}

/// The icon row's size a lane drawn as `def` says wants, in points (TL-186): its setting, else the theme's medium
/// lane; none for a lane that draws no icon row over its data, one of a `kind` or of `words` without icons among them.
fn pair_icons_px(theme: &Theme, def: Option<&LaneDef>, (kind, words): (Option<LaneKind>, Option<&list::TrackWords>)) -> Option<f32> {
    let icons = kind.is_some_and(LaneKind::iconable) && !words.is_some_and(|w| w.no_icon);
    let def = def.filter(|d| icons && d.form == LaneForm::IconsAndData)?;
    Some(def.icons_px.map_or(theme.sizes.lane_medium_px, f32::from))
}

/// Moves `view`'s glide on by this frame's time, and asks for the next frame while it goes. The frame's time.
fn glide(ctx: &egui::Context, view: &mut ViewState) -> Result<Duration, WindowError> {
    // a frame time egui cannot tell (not finite, below zero) moves the glide by nothing
    let dt = Duration::try_from_secs_f32(ctx.input(|i| i.stable_dt)).unwrap_or(Duration::ZERO);
    if view.glide(dt)? {
        ctx.request_repaint();
    }
    Ok(dt)
}

/// Gives `view`'s transport the follow style of `layout` (TL-197).
fn follow_layout(view: &mut ViewState, layout: &LayoutOwned) {
    let follow = layout.follow.follow();
    if view.transport().follow() != follow {
        view.transport_mut().set_follow(follow);
    }
}

/// The icon row of a lane `thick` points across that wants `wanted` (TL-186), leaving its data row at least
/// [PAIR_DATA_MIN_PX]; 0 for a lane without one.
fn icon_row_px(wanted: Option<f32>, thick: f32) -> f32 {
    wanted.map_or(0.0, |w| w.min(thick - PAIR_DATA_MIN_PX).max(0.0))
}

/// The size of `track`'s lane: `px` as a person set it, else its kind's default, an icon row `pair` points across
/// added for a lane drawn as icons and data (TL-186).
fn lane_size(
    theme: &Theme,
    (shape, track, layers): (ShapeOf<'_>, LaneTrack, Option<&Vec<Drawn>>),
    (px, laid, pair): (Option<u16>, Laid, Option<f32>),
    o: Orientation,
) -> LaneSize {
    let s = &theme.sizes;
    // a grid's heat map is as tall as a series' lines
    let is_series = |t: LaneTrack| matches!(shape(t), Some(TrackShape::Series { .. } | TrackShape::Grid { .. }));
    let series = is_series(track) || layers.is_some_and(|l| l.iter().any(|(t, drawn)| *drawn && is_series(*t)));
    let kind = match (o, series || laid == Laid::Pictures) {
        (Orientation::Horizontal, true) => s.lane_large_px,
        (Orientation::Horizontal, false) => s.lane_medium_px,
        (Orientation::Vertical, _) if laid == Laid::Packets => PACKET_COLUMN_PX,
        (Orientation::Vertical, _) => LANE_COLUMN_PX,
    };
    let kind = match laid {
        Laid::Rows(n) => kind.max((f64::from(n) * row_px(o)) as f32),
        Laid::Packets | Laid::Pictures | Laid::Other => kind,
    } + pair.unwrap_or(0.0);
    LaneSize {
        across: px.map_or(kind, f32::from),
        tall_head: series || matches!(laid, Laid::Rows(_)),
        grows: px.is_none(),
        default_across: kind,
    }
}

/// The body of an expected lane whose track is not in the store yet (TL-171): a muted line saying so.
fn expected_body(painter: &Painter, theme: &Theme, rect: Rect, o: Orientation) {
    let (at, align) = match o {
        Orientation::Horizontal => (rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER),
        Orientation::Vertical => (rect.center_top() + vec2(0.0, 8.0), Align2::CENTER_TOP),
    };
    painter.text(at, align, expected::NO_DATA, theme.caption_font(), theme.colors.ink4);
}

/// The lanes of a frame, drawn from the layout's list.
struct Content<'a, 'p> {
    theme: &'a Theme,
    /// How much the heads show, and whether the head being painted is a full one open beside a strip (TL-314).
    step: HeadStep,
    raising: bool,
    /// The lane whose edge is held: its head shows as pointed at, no other's, wherever the pointer is.
    resizing: Option<&'a LaneId>,
    /// The tick no lane marks not recording past and where it lies along the axis (TL-277).
    marks_to: Option<(Tick, f64)>,
    /// Where the project starts and ends along the axis (TL-311).
    tape: Option<TapeEnds>,
    list: &'a DrawList,
    /// What the lanes' painters keep between frames.
    kept: &'a Kept,
    provider: Option<&'p mut dyn SurfaceProvider>,
    /// Where the provider's shape goes in paint order.
    reserved: Option<ShapeIdx>,
    /// The layers each overlay lane draws, by its host.
    layers: &'a BTreeMap<LaneTrack, Vec<Drawn>>,
    /// Each track's lane colour.
    colours: &'a Colours,
    /// Each heat-map lane's colour map, where its layout chooses one (TL-258).
    heat_maps: &'a BTreeMap<LaneTrack, ColourMap>,
    /// The track each overlay lane's pointer reads, by its host.
    active: &'a BTreeMap<LaneTrack, LaneTrack>,
    /// The lanes the list was asked for: each one's icon row (TL-186).
    asks: &'a [LaneAsk],
    /// One lane's parts.
    parts: &'a mut Vec<Part>,
    /// The chips painted: the lane's host, the chip's track and where it is.
    chips: &'a mut Vec<head::ChipAt>,
    /// The i buttons' places, painted or not, by lane.
    info_buttons: &'a mut Vec<(LaneId, Rect)>,
    /// The gears' places, painted or not, by lane (TL-187).
    gears: &'a mut Vec<(LaneId, Rect)>,
    /// The host's widgets on the heads (TL-215).
    head_extras: Option<head_extras::Row<'a>>,
    /// Where the host's widgets and the names went, by track.
    head_rows: &'a mut Vec<HeadRow>,
    /// The host's facts on the heads (TL-319).
    head_facts: &'a BTreeMap<LaneTrack, HeadFacts>,
    /// The heads of folded rows painted, by track (TL-199).
    folds: &'a mut Vec<(LaneTrack, Rect)>,
    /// The lanes' folds to one line (TL-313).
    lane_folds: fold::Pass<'a>,
    overviews: &'a overview::Overviews,
    /// The folded scopes of signals, and the lane groups with their clocks (TL-394).
    banks: &'a banks::Banks,
    /// What the lanes' keep rules do (TL-395).
    keeps: &'a keep::Keeps,
    groups: &'a [eventfull_view::lanes::LaneGroup],
    /// The tracks whose info windows are open: their buttons are drawn lit.
    info_open: &'a [LaneId],
    /// The lanes with a button of their head focused or their menu open: their buttons show.
    held: &'a [LaneId],
    /// A chip's value.
    readout: &'a mut String,
    /// The cursor along the axis, when it lies on it and stands: under a playhead that moves, the items there change with
    /// every frame, and a head would flicker (TL-330).
    cursor: Option<f64>,
    /// What each lane lights: the rest of the lane is drawn dimmed.
    calm: &'a calm::Calm<LaneTrack>,
    /// What a host's lane takes to calm its own.
    pace: calm::Pace,
    /// The items another view marked (AX-2) by lane, as the lane numbers them: it outlines their marks.
    highlights: &'a BTreeMap<LaneTrack, Highlight>,
    /// The lanes the host expects before their tracks are in the store (TL-171).
    expected: &'a expected::Expected,
    /// The picture lanes, tiled as they are drawn (TL-38).
    pictures: &'a mut pictures::Pictures,
    /// What they are tiled with.
    tiling: pictures::Tiling<'a>,
    /// The view lanes and the comment lane (TL-202).
    views: views::Pass<'a>,
    /// The lanes' sources, their badges painted on the heads (TL-204).
    sources: sources::Pass<'a>,
    /// The lanes' status lights (TL-243).
    lights: &'a mut status::Lights,
}

impl Content<'_, '_> {
    /// Fills [Self::parts] with the parts of `host`'s lane, `thick` across, after its icon row.
    fn plan(&mut self, host: LaneTrack, thick: f32) {
        let over = self.layers.get(&host).map_or(&[][..], Vec::as_slice);
        let icons = self.icons_px(host).min(thick);
        layers::plan((&self.list.tracks, self.colours), host, over, (icons, thick), self.parts);
    }

    /// The thickness of `host`'s icon row, as the list was asked for it (TL-186); 0 for a lane without one.
    fn icons_px(&self, host: LaneTrack) -> f32 {
        self.asks.iter().find(|a| a.track == host).map_or(0.0, |a| a.icons_px)
    }

    /// Draws `host`'s icon row in the first `icons` points across `rect`, its lane's body, and a separator after it
    /// (TL-186). Answers the rest of `rect`: its data row.
    fn icon_row(&mut self, painter: &Painter, host: LaneTrack, (rect, o): (Rect, Orientation)) -> Rect {
        let icons = self.icons_px(host);
        if icons <= 0.0 {
            return rect;
        }
        let (row, rest) = split_across(rect, icons, o);
        let clip = row.intersect(painter.clip_rect());
        match self.list.icon_rows.get(&host) {
            Some(LaneBody::Icons(lane)) => {
                let surface = Surface {
                    track: host,
                    rect: row,
                    clip,
                    orientation: o,
                    body: Body::Icons(lane),
                    layer: Layer { colour: self.colours.get(&host).copied(), ..Layer::default() },
                    focus: None,
                    highlight: None,
                    filter: self.list.filters.get(&host).and_then(Filtered::of_icons),
                    kept: self.kept,
                };
                if let Some(p) = self.provider.as_deref_mut() {
                    p.surface(self.theme, &surface);
                }
                let models = self.provider.as_deref_mut().and_then(|p| p.models());
                crate::surface::paint_texts_in(painter, self.theme, &surface, (None, &mut Beside::default()), models);
            }
            Some(LaneBody::Failed(e)) => failed(&painter.with_clip_rect(clip), self.theme, row, e),
            _ => {}
        }
        let stroke = Stroke::new(self.theme.sizes.hairline_px, self.theme.colors.grid);
        let (a, b) = match o {
            Orientation::Horizontal => (rest.left_top(), rest.right_top()),
            Orientation::Vertical => (rest.left_top(), rest.left_bottom()),
        };
        painter.with_clip_rect(rect.intersect(painter.clip_rect())).line_segment([a, b], stroke);
        rest
    }

    /// The series lane drawn on value range `scale` of the lane planned: its first part on it.
    fn series_on(&self, scale: u8) -> Option<(&Part, &eventfull_view::series::SeriesLane)> {
        self.parts
            .iter()
            .filter(|p| p.drawn && p.scale == Some(scale))
            .find_map(|p| match self.list.lanes.get(&p.track) {
                Some(LaneBody::Series(lane)) => Some((p, lane.as_ref())),
                _ => None,
            })
    }

    /// Puts the provider's shape where the bodies start.
    /// Puts the provider's shape where [Self::bodies] reserved it, `painter` clipped to the lanes; a sweep's two
    /// parts each where its shapes went (TL-197).
    fn finish(&mut self, painter: &Painter, sweep: Option<&(Swept, Copied)>) {
        let (Some(p), Some(idx)) = (self.provider.as_deref_mut(), self.reserved) else {
            return;
        };
        let shape = p.finish();
        let Some((swept, copied)) = sweep else {
            if let Some(shape) = shape {
                painter.set(idx, shape);
            }
            return;
        };
        for (k, part) in swept.parts.iter().enumerate() {
            let clip = painter.clip_rect().intersect(part.stretch);
            if clip.is_positive()
                && let Some(shape) = p.moved(part.offset)
            {
                painter.with_clip_rect(clip).set(copied.index(idx, k), shape);
            }
        }
    }
}

/// The window's switches clicked this frame into `layout`: the orientation, the ruler style, a group folded or opened.
fn switches(w: &window::WindowResponse, layout: &mut LayoutOwned) {
    if let Some(o) = w.orientation {
        layout.arrangement.orientation = o;
    }
    if let Some(s) = w.ruler_style {
        layout.ruler_style = s;
    }
    match w.heads {
        Some(HeadsAsk::Step(to)) => layout.arrangement.heads = to,
        Some(HeadsAsk::Edge(px)) => layout.arrangement.drag_heads(px),
        Some(HeadsAsk::Reset) => {
            layout.arrangement.heads = HeadStep::Full;
            layout.arrangement.head_px = None;
        }
        None => {}
    }
    if let Some(key) = &w.toggled {
        let folded = layout.is_collapsed(key);
        layout.set_collapsed(key, !folded);
    }
}

/// The track whose lane is under `hit`.
fn host_under(a: &Arrangement, hit: &Hit) -> Option<LaneTrack> {
    let Hit::Lane { slot, .. } = hit else { return None };
    a.slots.get(*slot)?.track()
}

/// The series lane under the pointer in `shown`, as `request` pointed at it: its track, the tick its values are at and
/// each channel's value there ([Timeline::pointed_values]).
fn pointed_values<'a>(shown: &'a DrawList, request: &Request) -> Option<(LaneTrack, Tick, impl ExactSizeIterator<Item = &'a str> + 'a)> {
    let (track, _) = request.pointed?;
    let Some(LaneBody::Series(lane)) = shown.lanes.get(&track) else {
        return None;
    };
    let v = lane.hover.as_ref()?;
    Some((track, v.tick, lane.list(v.texts)))
}

/// The item under the pointer as the layout read it, of a group the one at the pointer, and its times; none while the read
/// answers for another mark than the pointer is on.
fn hovered_item<'a>(shown: &'a DrawList, request: &Request) -> Option<(ItemRef, &'a ItemTimes)> {
    let h = &shown.hovered;
    let ask = h.read_for(request.hover.as_ref())?;
    let times = h.items.iter().find(|i| i.ordinal == h.near).or(h.items.first())?;
    let (run, ordinal) = h.item()?;
    Some((ItemRef { run, track: ask.track.track, ordinal }, times))
}

/// Where a key's edit lands this frame, an item in a lane group on a clock of its own where it is drawn on the view's.
fn edit_target(view: &ViewState, shown: &DrawList, request: &Request) -> eventfull_view::edit::Target {
    let item = hovered_item(shown, request).and_then(|(item, i)| {
        let lane = shown.hovered.read_for(request.hover.as_ref())?.track;
        let span = TickSpan::new(Tick(i.start), Tick(i.end.max(i.start)))?;
        let span = match shown.own_clock(request, lane) {
            Some(own) => own.on_view(request, span)?,
            None => span,
        };
        Some((item, span))
    });
    edit::target(view, item)
}

impl LaneContent for Content<'_, '_> {
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.any_head(None, painter, slot, (rect, o));
    }

    fn head_ui(&mut self, ui: &mut Ui, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.any_head(Some(ui), painter, slot, (rect, o));
    }

    fn raised_head(&mut self, ui: &mut Ui, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.raising = true;
        self.any_head(Some(ui), painter, slot, (rect, o));
        self.raising = false;
    }

    fn view_body(&mut self, ui: &mut Ui, view: &mut ViewState, (slot, rect, clip): (&Slot, Rect, Rect), axis: &TimeAxis) {
        if let Some(id) = slot.view() {
            let clock = self.groups.get(slot.lane_group).filter(|g| !g.main).map(|g| g.clock);
            let own = clock.and_then(|key| {
                let own = self.list.clocks.iter().find(|c| c.clock.key() == key)?;
                Some((&own.clock, own.axis(axis)?))
            });
            let own = own.as_ref().map(|(clock, axis)| (*clock, axis));
            self.views.body(ui, view, views::Placed { id, rect, clip }, (axis, own));
            let provider = self.provider.as_deref_mut().map(|p| p as &mut dyn SurfaceProvider);
            self.views.events(ui.painter(), (provider, self.kept), views::Placed { id, rect, clip }, self.pace);
            let provider = self.provider.as_deref_mut().map(|p| p as &mut dyn SurfaceProvider);
            self.views.logic(ui.painter(), (provider, self.kept), views::Placed { id, rect, clip });
        }
    }

    fn folded_state(&mut self, slot: &Slot, light: Rect) -> Option<HeadState> {
        Self::folded_state(self, slot, light)
    }

    fn clock_axis(&self, key: ClockKey, main: &TimeAxis) -> Option<(&eventfull_time::Clock, TimeAxis)> {
        self.own_axis(key, main)
    }

    fn overview(&mut self, painter: &Painter, rect: Rect, o: Orientation) {
        self.views.overview(painter, (rect, o));
    }

    fn background(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        // across the whole lane, its icon row too, under its marks and texts: no run of its track recorded there (TL-277)
        if let SlotKind::Track(host) = slot.kind {
            let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            crate::unrecorded::paint(&clipped, (rect, o), self.theme, self.tape.as_ref(), &self.bands(host));
        }
        if let Some(ends) = self.tape.as_ref().filter(|_| slot.lane_group == 0) {
            crate::tape::paint(painter, (rect, o), self.theme, ends);
        }
    }

    fn bodies(&mut self, painter: &Painter) {
        if let Some(p) = self.provider.as_deref_mut() {
            p.begin();
            self.reserved = Some(painter.add(Shape::Noop));
        }
    }

    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, axis: &TimeAxis) {
        if let SlotKind::Clock(key) = slot.kind {
            self.comb(painter, key, (rect, o), axis);
            return;
        }
        if let SlotKind::Group { key, label, collapsed, .. } = &slot.kind {
            if *collapsed {
                self.strips(painter, key, (rect, o), axis);
                self.banks
                    .paint(painter, key, (banks::scope_row(rect, o, !slot.tracks().is_empty()), o), self.theme);
            } else {
                overview::paint_name(painter, self.theme, label, rect);
            }
            return;
        }
        let SlotKind::Track(host) = slot.kind else { return };
        let _marked = logweaver_marks::span!(Level::Debug, "timeline.lane.paint", track: u64 = host.track.0);
        if self.expected.waiting(&self.list.tracks, host).is_some() {
            expected_body(painter, self.theme, rect, o);
            return;
        }
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        self.plan(host, thick);
        let bands = self.bands(host);
        let mut beside = Beside { bands: &bands, taken: Vec::new() };
        for k in 0..self.parts.len() {
            let Some(part) = self.parts.get(k).copied().filter(|p| p.drawn) else {
                continue;
            };
            self.part(painter, &part, part.rect(rect, o), (o, axis, &mut beside));
        }
        let data = self.icon_row(painter, host, (rect, o));
        let clipped = painter.with_clip_rect(data.intersect(painter.clip_rect()));
        crate::unrecorded::names(&clipped, (data, o), self.theme, &bands, &beside.taken);
        // what a derived run being written has still to compute, over its data row (TL-243)
        let status = self.lights.status(self.list.tracks.track_of(host), self.list.statuses.get(&host));
        let away = self.parts.iter().filter(|p| p.drawn).find_map(|p| self.list.away.get(&p.track));
        if let Some(away) = away {
            crate::away::paint(&clipped, (data, o), self.theme, &away.lacking);
        }
        for part in self.parts.iter().filter(|p| p.drawn) {
            let coarse = self.list.lanes.get(&part.track).map_or(&[][..], crate::lane::refine::coarse_of);
            crate::away::paint_coarse(&clipped, (data, o), self.theme, coarse);
        }
        status::paint_pending(painter, self.theme, (data, o), (axis, self.tiling.view), &status);
        self.keeps.paint(painter, self.theme, host, (rect, o));
        if self.parts.len() > 1
            && let Some((part, lane)) = self.series_on(1)
        {
            let colour = series::layer_colour(self.theme, part.layer, 0, &lane.axes);
            layers::paint_far_axis(&painter.with_clip_rect(data.intersect(painter.clip_rect())), data, o, self.theme, (lane, colour));
        }
    }
}

impl Content<'_, '_> {
    /// The stretches of `host`'s lane no run recorded, held to the host's now (TL-277); none of an expected lane.
    fn bands(&self, host: LaneTrack) -> Vec<UnrecordedMark> {
        if self.expected.waiting(&self.list.tracks, host).is_some() {
            return Vec::new();
        }
        let marks = self.list.unrecorded.get(&host).map_or(&[][..], Vec::as_slice);
        eventfull_view::unrecorded::up_to(marks, self.marks_to).collect()
    }

    /// The axis of the lane group on clock `key`, as long as `main`: its own time from its own origin (TL-23).
    fn own_axis(&self, key: ClockKey, main: &TimeAxis) -> Option<(&eventfull_time::Clock, TimeAxis)> {
        let own = self.list.clocks.iter().find(|c| c.clock.key() == key)?;
        Some((&own.clock, own.axis(main)?))
    }

    /// Draws the comb of the lane group on clock `key` in `rect`: its own time from its own origin (TL-23).
    fn comb(&self, painter: &Painter, key: ClockKey, (rect, o): (Rect, Orientation), main: &TimeAxis) {
        let Some((clock, axis)) = self.own_axis(key, main) else { return };
        let width = crate::ruler::tick_width(painter, self.theme);
        let fit = eventfull_view::ruler::LabelFit::new(o, &width);
        let comb = eventfull_view::ruler::own_comb(&axis, clock, &fit);
        crate::ruler::paint_clock_comb(painter, rect, o, self.theme, &comb);
    }

    /// Draws one part of a lane in `rect`, its row: its body, or of a lane that is not whole the stretches it has
    /// (TL-378).
    fn part(&mut self, painter: &Painter, part: &Part, rect: Rect, (o, axis, beside): (Orientation, &TimeAxis, &mut Beside<'_>)) {
        let list = self.list;
        let Some(body) = list.lanes.get(&part.track) else { return };
        let Some(away) = list.away.get(&part.track) else {
            return self.lane_body(painter, part, body, (rect, Of::Whole), (o, axis, beside));
        };
        let frame = crate::frame::Frame { rect, o, k: 1.0, pixels: crate::frame::PixelGrid::POINTS };
        let row = |from: f64, to: f64| frame.rect(from, to, 0.0, frame.thick());
        for (from, to) in &away.covered {
            let cut = painter.with_clip_rect(row(*from, *to).intersect(painter.clip_rect()));
            self.lane_body(&cut, part, body, (rect, Of::Covered), (o, axis, beside));
        }
        for (i, (from, to, body)) in away.parts.iter().enumerate() {
            let rect = row(*from, *to);
            let cut = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            self.lane_body(&cut, part, body, (rect, Of::Piece(i)), (o, axis, beside));
        }
    }

    /// Draws `body` of `part` over `rect` through the provider, its texts over it; `place` says what of the lane
    /// the rect holds. A picture lane is tiled here, along `axis` or its group's own (TL-38).
    fn lane_body(
        &mut self,
        painter: &Painter,
        part: &Part,
        body: &LaneBody,
        (rect, place): (Rect, Of),
        (o, axis, beside): (Orientation, &TimeAxis, &mut Beside<'_>),
    ) {
        let track = part.track;
        let filter = self.list.filters.get(&track);
        let filter = match place {
            Of::Whole | Of::Covered => filter.and_then(Filtered::of_body),
            Of::Piece(i) => filter.and_then(|f| f.of_piece(i)),
        };
        // the project's ends lie along the whole lane
        let tape = self.tape.filter(|_| place == Of::Whole);
        let body = match body {
            LaneBody::Events(lane) => Body::Events(lane),
            LaneBody::Series(lane) => Body::Series(lane),
            LaneBody::Packets(lane) => Body::Packets(lane),
            LaneBody::Icons(lane) => Body::Icons(lane),
            LaneBody::Heatmap(lane) => Body::Heatmap(lane),
            LaneBody::Pictures(found) => {
                let thick = match o {
                    Orientation::Horizontal => rect.height(),
                    Orientation::Vertical => rect.width(),
                };
                match found.own.map(|k| self.own_axis(k, axis).map(|(_, a)| a)) {
                    None => self.pictures.tile(track, found, (axis, thick), &self.tiling),
                    Some(Some(own)) => self.pictures.tile(track, found, (&own, thick), &self.tiling),
                    Some(None) => return,
                }
                match self.pictures.lane(track) {
                    Some(Ok(lane)) => Body::Pictures(lane),
                    Some(Err(e)) => return failed(painter, self.theme, rect, e),
                    None => return,
                }
            }
            LaneBody::Clips(lane) => return self.clips(painter, part, lane, rect, (o, axis)),
            LaneBody::Failed(e) => return failed(painter, self.theme, rect, e),
            LaneBody::Empty => return,
        };
        let clip = rect.intersect(painter.clip_rect());
        let highlight = self.highlights.get(&track);
        let mut surface = Surface {
            track,
            rect,
            clip,
            orientation: o,
            body,
            layer: Layer { heat_map: self.heat_maps.get(&track).copied(), ..part.layer },
            focus: self.calm.spotlight(track),
            highlight,
            filter,
            kept: self.kept,
        };
        if let Some(p) = self.provider.as_deref_mut() {
            // a series' zero line ends with the tape; an event's mark and its texts may reach past it (TL-311)
            if let (Body::Series(_), Some(ends)) = (&surface.body, &tape) {
                surface.clip = crate::tape::inside(clip, (rect, o), ends);
            }
            p.surface(self.theme, &surface);
            surface.clip = clip;
        }
        let models = self.provider.as_deref_mut().and_then(|p| p.models());
        crate::surface::paint_texts_in(painter, self.theme, &surface, (tape.as_ref(), beside), models);
    }
}

/// What of a lane a body is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    /// The whole lane.
    Whole,
    /// The stretches its body covers of a lane that is not whole (TL-378).
    Covered,
    /// This one of the stretches laid out alone.
    Piece(usize),
}

impl Content<'_, '_> {
    /// Draws an edit track's lane in `rect` (TL-163): under each clip, its pictures or its waveform, cut to the clip's
    /// span; the edit layer draws the clips' frames and names over them.
    fn clips(&mut self, painter: &Painter, part: &Part, lane: &clips::ClipLane, rect: Rect, (o, axis): (Orientation, &TimeAxis)) {
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        let frame = crate::frame::Frame { rect, o, k: 1.0, pixels: crate::frame::PixelGrid::POINTS };
        // every clip lane of the list keeps its pictures, not only this one's
        let list = self.list;
        let drawn = |item, anchor| {
            let on_lane = |l: &clips::ClipLane| l.clips.iter().any(|(on, _)| on.item == item && on.anchor == anchor);
            list.lanes.values().any(|b| matches!(b, LaneBody::Clips(l) if on_lane(l)))
        };
        self.pictures.clips.retain(drawn);
        for (on, shows) in &lane.clips {
            let Some((a, b)) = edit::span_along(axis, self.tiling.view, on.span.start(), on.span.end()) else {
                continue;
            };
            let cut = frame.rect(a, b, 0.0, thick).intersect(painter.clip_rect());
            let body = match shows {
                clips::Shows::Nothing => continue,
                clips::Shows::Failed(e) => {
                    if let Some(why) = e.away(list.missed) {
                        let lacking = eventfull_view::away::Lacking { why, stretches: vec![(a, b)] };
                        crate::away::paint(&painter.with_clip_rect(cut), (rect, o), self.theme, &lacking);
                        continue;
                    }
                    failed(&painter.with_clip_rect(cut), self.theme, cut, e);
                    continue;
                }
                clips::Shows::Wave(wave) => Body::Series(wave),
                clips::Shows::Pictures { source, clock, map } => {
                    let Some(frames) = self.pictures.source(LaneTrack::of(*source)).cloned() else {
                        continue;
                    };
                    if let Err(e) = self.pictures.clips.tile(on, (frames.as_ref(), clock, map), (axis, thick), &self.tiling) {
                        failed(&painter.with_clip_rect(cut), self.theme, cut, e);
                        continue;
                    }
                    match self.pictures.clips.lane(on) {
                        Some(Ok(l)) => Body::Pictures(l),
                        _ => continue,
                    }
                }
            };
            let surface = Surface {
                track: part.track,
                rect,
                clip: cut,
                orientation: o,
                body,
                layer: part.layer,
                focus: None,
                highlight: None,
                filter: None,
                kept: self.kept,
            };
            if let Some(p) = self.provider.as_deref_mut() {
                p.surface(self.theme, &surface);
            }
            crate::surface::paint_texts(&painter.with_clip_rect(cut), self.theme, &surface);
        }
    }
}

/// Fills `r`'s clips with each visible lane's clips on `clock`, the view's, as `editor` reads them now (TL-163); none
/// without an editor.
fn clip_asks(editor: Option<&mut eventfull_view::edit::Editor>, store: &Store, clock: ClockKey, r: &mut Request) {
    r.clips.clear();
    let Some(editor) = editor else { return };
    editor.refresh(store);
    for ask in &r.lanes {
        let on = eventfull_view::clips::clips_on(editor.items(), ask.track.track, clock);
        if !on.is_empty() {
            r.clips.push((ask.track, on));
        }
    }
}

/// Writes why a lane could not be laid out over its `rect`.
/// `rect` cut `at` points across the time axis running as `o` says: what lies before, and the rest.
fn split_across(rect: Rect, at: f32, o: Orientation) -> (Rect, Rect) {
    match o {
        Orientation::Horizontal => {
            let y = rect.top() + at;
            (
                Rect::from_min_max(rect.min, Pos2::new(rect.right(), y)),
                Rect::from_min_max(Pos2::new(rect.left(), y), rect.max),
            )
        }
        Orientation::Vertical => {
            let x = rect.left() + at;
            (
                Rect::from_min_max(rect.min, Pos2::new(x, rect.bottom())),
                Rect::from_min_max(Pos2::new(x, rect.top()), rect.max),
            )
        }
    }
}

fn failed(painter: &Painter, theme: &Theme, rect: Rect, e: &LaneError) {
    let at = rect.left_center() + vec2(8.0, 0.0);
    painter.text(at, Align2::LEFT_CENTER, e.to_string(), theme.tick_font(), theme.colors.error);
}
