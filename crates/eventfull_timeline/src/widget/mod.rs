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
mod bar;
mod clips;
mod comments;
mod convert;
mod edit;
mod expected;
mod glyphs;
mod heads;
mod heat;
mod hover;
mod info;
mod jump;
mod lane_id;
mod lane_menu;
mod layers;
mod lineage;
mod list;
mod motion;
mod organize;
mod pictures;
mod quiet;
mod ranges;
mod reads;
mod routes;
mod select;
mod settings;
mod shape;
mod sources;
mod status;
mod tape;
mod transport;
mod unhide;
mod unrecorded;
mod unsaved;
mod views;
mod zero_tip;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use egui::{Align2, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, layers::ShapeIdx, vec2};
use eventfull_core::{EntryRef, ItemRef, RunId, TrackId};
use eventfull_store::LaneTrack;
use eventfull_store::{ItemTimes, Store, TrackShape, Tracks};
use eventfull_time::{ClockKey, FloatSecs, Rounding, Tick, TickSpan};
use eventfull_view::LaneMotion;
use eventfull_view::arrange::{self, Arrangement, Hit, Input, LaneSize, NarrowRuler, Slot, SlotKind};
use eventfull_view::lanes::Lanes;
use eventfull_view::tape::TapeEnds;
use eventfull_view::time_text::clock_time;
use eventfull_view::unrecorded::along;
use eventfull_view::{
    CursorBy, Highlight, LaneDef, LayoutOwned, NO_SPANS, Orientation, PlayClock, ROWS_SHOWN_DEFAULT, SelectionError, SystemPlayClock,
    TimeAxis, ViewState, Viewport, WindowError,
};

use applies::LaneKind;
pub use edit::{EditEvent, paint_drawing, paint_on_picture};
use eventfull_view::decode::{Decoders, Tooltip};
use eventfull_view::events::{Checked, CountScale, Focus, GroupGlyph, ItemTime, Mark, row_px};
use eventfull_view::frames::FrameSource;
use eventfull_view::heatmap::{AxisDirection, ColourMap, LevelScale, LevelsShown};
use eventfull_view::icons::{IconLane, LaneForm};
use eventfull_view::packets::{LaneLook, RowRule};
use eventfull_view::series::{AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, RangeRule, SeriesBudget};
pub use expected::ExpectedLane;
use heads::HeadRow;
pub use heads::{
    HeadExtras, LANE_ACROSS_MAX_TIMES_VIEW, LANE_ACROSS_MIN_PX, LaneAction, LaneActionChosen, LaneActions, LaneNote, LaneNotes, LaneResize,
    ViewResize,
};
use heat::{HeadAxis, HeatPointed};
pub use jump::JUMP_REACH_PX;
pub use lane_id::LaneId;
use layers::{Chip, Colours, Drawn, Part};
pub use lineage::LinkDrawn;
pub use list::BIN_BUILD_COST_PER_LIST;
use list::{DrawList, HoverAsk, JumpAsk, LaneAsk, LaneBody, ListLayout, Request};
use reads::Edge;
pub use reads::LaneError;
pub(crate) use settings::popover_open as settings_open;
pub use settings::{
    FOLD_AGAIN_LABEL, FOLDED_LABEL, LINK_WINDOWS_LABEL, PAGE_LABEL, PICK_FROM_LABEL, SCROLL_LABEL, SETTINGS_LABEL, SWEEP_LABEL,
    TRUE_TIME_LABEL,
};
pub use shape::{SelectionActions, menu_labels as selection_menu_labels};
pub use sources::{
    BADGE_LABEL, ColourHook, NAME_KEEP_PX, OPEN_ALONE_LABEL, OpenedProject, PEEK_EXTRA_LABEL, PEEK_INSTEAD_LABEL, PEEK_TOP_LABEL,
};
pub use transport::{Click, CursorMove};
pub use unsaved::{DISCARD_LABEL, SAVE_LABEL, UNSAVED_TIP, UnsavedChosen};

use crate::active::{Standing, TimelineId};
use crate::card::ItemsCard;
use crate::kept::Kept;
use crate::lane_view::{COMMENTS_VIEW, ViewHit};
use crate::surface::{Body, Layer, Surface, SurfaceProvider};
use crate::theme::Theme;
use crate::window::sweep::{Copied, Swept};
use crate::window::{self, LaneContent, LaneDrag, Marker, WindowInput};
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
    /// What a test or a benchmark counts of the layout alone, its allocations for one.
    pub around_layout: Option<AroundLayout>,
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
            around_layout: None,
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
    /// A transport key (Space, J, K, L) changed the transport this frame (IX-15): a host playing on its own player
    /// reads [ViewState::transport] and plays, pauses or changes speed.
    pub transport_changed: bool,
    /// What an edit did this frame, with an editor set ([Timeline::set_editor]).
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
    /// The lanes selected by their heads, and the drag that moves them (TL-18).
    organize: organize::Organize,
    built: Option<(u64, u64, LayoutOwned)>,
    /// The views placed with the lanes last built: the registry's revision and whether the comment lane was on.
    built_views: (u64, bool),
    /// The lanes the host expects before their tracks are in the store (TL-171).
    expected: expected::Expected,
    /// This frame's request, kept for its room.
    request: Request,
    /// Points scrolled across, and the lane at the top of the lanes' area with how far into it the scroll is.
    scroll: f32,
    anchor: Option<(LaneTrack, f32)>,
    /// Points the host asked the lanes to scroll by, taken by the next frame (TL-251).
    scroll_by: f32,
    /// The body of each lane on screen last frame.
    bodies: Vec<(LaneTrack, Rect)>,
    /// What the lanes' painters keep between frames.
    kept: Kept,
    /// The card under the pointer (TL-182).
    popup: hover::HoverPopup,
    /// How long an item alone must be drawn for the pointer to pick it alone, in points, as the layout said this frame
    /// (TL-206).
    pick_min_px: f64,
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
    chips: Vec<(LaneTrack, LaneTrack, Rect)>,
    /// The i buttons on the lanes' heads on screen, by lane (TL-143).
    info_buttons: Vec<(LaneId, Rect)>,
    /// The gears on the lanes' heads on screen, by lane (TL-187).
    gears: Vec<(LaneId, Rect)>,
    /// Where the host's widgets and the lanes' names went on the heads on screen, by track (TL-215).
    head_rows: Vec<HeadRow>,
    /// The heads of the lanes' folded rows on screen, by track: a click opens the fold (TL-199).
    folds: Vec<(LaneTrack, Rect)>,
    /// The info windows open, by lane.
    info: info::InfoWindows,
    /// The lanes' sources and the lines a hovered head draws to them (TL-240).
    links: lineage::Links,
    /// A chip's value, kept for its room.
    readout: String,
    /// The selected item: its packet row grows its card.
    selected: Option<(LaneTrack, u64)>,
    /// What a plain drag on the lanes does (IX-2).
    lane_drag: LaneDrag,
    /// The shape tools, the selection menu's host entries and a play of the selection (TL-207).
    shapes: shape::Shapes,
    /// The readout bar's parts as a host shows them (TL-233).
    bar: bar::HostBar,
    /// The item a Shift-click selects on from: the last one clicked alone or with Ctrl.
    anchor_item: Option<ItemRef>,
    /// The seconds the playhead moves by on the view's own clock.
    play_clock: Arc<dyn PlayClock>,
    /// Whether the widget takes the transport keys.
    transport_keys: bool,
    /// Its name among the timelines shown, and how it stands among them this frame (TL-316).
    id: TimelineId,
    standing: Standing,
    /// The levels a heat-map lane shows where its own settings set none (TL-294).
    levels_default: LevelsShown,
    /// The transport's part of the readout bar (TL-237).
    transport: transport::TransportPart,
    /// The store the layout reads, which edits are made in.
    store: Arc<Store>,
    /// The editor and what it drew, while editing is on.
    editing: Option<edit::Editing>,
    /// The host's notes on the lanes (TL-134).
    notes: Option<LaneNotes>,
    /// The host's entries in the lanes' menus (TL-176).
    actions: Option<LaneActions>,
    /// The track lanes' heads on screen and the drag on an edge (TL-135).
    heads: heads::Heads,
    /// The time under the pointer this widget last gave its view (IX-1).
    skimmed: Option<Tick>,
    /// Snaps of the cursor to a track's samples on their way through the layout (TL-156).
    snapping: settings::Snapping,
    /// The followed pan of the last frames, which leaves fast dots out (TL-197).
    motion: motion::MotionWatch,
    /// The commentary lane, while comments are on (MRK-5).
    comments: Option<comments::Commenting>,
    /// The view lanes the host registered (TL-202).
    views: views::Views,
    /// The pinned slots this frame that are time's strips: picture lanes and strip views (IX-26).
    strips: Vec<usize>,
    /// What the commentary lane's posts go to in place of the editor.
    comment_writer: Option<Box<dyn eventfull_view::comments::CommentWriter>>,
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
        Self {
            list_layout: ListLayout::new(&store, ctx, options),
            shown: DrawList::new(Arc::default()),
            still: false,
            lanes: Lanes::default(),
            lane_motion: LaneMotion::default(),
            organize: organize::Organize::default(),
            built: None,
            built_views: (0, false),
            expected: expected::Expected::default(),
            request: Request {
                clock: view.clock().clone(),
                window: view.window(),
                idle: (list::FoldingRef(Arc::clone(view.folding())), view.idle()),
                origin: None,
                end: None,
                to_now: false,
                edges: Vec::new(),
                along_px: 0.0,
                pixels_per_point: 1.0,
                orientation: Orientation::Horizontal,
                cursor: None,
                labels: true,
                font: (egui::FontId::default(), 0.0),
                lanes: Vec::new(),
                hover: None,
                pointed: None,
                decoders: list::DecodersRef::default(),
                selected: None,
                info: Vec::new(),
                jump: None,
                convert: None,
                spans: Vec::new(),
                snap: None,
                clips: Vec::new(),
                framed: Vec::new(),
                waveforms: BTreeMap::new(),
                moved_px: 0.0,
                instead: Vec::new(),
            },
            scroll: 0.0,
            anchor: None,
            scroll_by: 0.0,
            bodies: Vec::new(),
            kept: Kept::default(),
            popup: hover::HoverPopup::default(),
            pick_min_px: f64::from(eventfull_view::events::PICK_MIN_PX_DEFAULT),
            layers: BTreeMap::new(),
            colours: BTreeMap::new(),
            heat_maps: BTreeMap::new(),
            active: BTreeMap::new(),
            parts: Vec::new(),
            chips: Vec::new(),
            info_buttons: Vec::new(),
            gears: Vec::new(),
            head_rows: Vec::new(),
            folds: Vec::new(),
            hover_line: None,
            info: info::InfoWindows::default(),
            links: lineage::Links::default(),
            readout: String::new(),
            selected: None,
            lane_drag: LaneDrag::default(),
            shapes: shape::Shapes::default(),
            bar: bar::HostBar::default(),
            anchor_item: None,
            play_clock: Arc::new(SystemPlayClock::new()),
            transport_keys: true,
            id: TimelineId::new(),
            standing: Standing {
                keys: false,
                leads: false,
                active: false,
                several: false,
                peers: false,
            },
            levels_default: LevelsShown::default(),
            transport: transport::TransportPart::default(),
            store,
            editing: None,
            notes: None,
            actions: None,
            heads: heads::Heads::default(),
            skimmed: None,
            snapping: settings::Snapping::default(),
            motion: motion::MotionWatch::default(),
            comments: None,
            views: views::Views::default(),
            strips: Vec::new(),
            comment_writer: None,
            pictures: pictures::Pictures::default(),
            waveforms: BTreeMap::new(),
            sources: sources::Sources::default(),
            lights: status::Lights::default(),
            instead: BTreeMap::new(),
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
        e.editor.run(&self.store, action)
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

    /// Runs edit `command` as its key would, at the target `view` and the hovered item give: a host's own key or
    /// button for it. A clip's edit goes to the clip writer ([Self::set_clip_writer]); a copy or a cut puts the items'
    /// names on `ctx`'s clipboard. None while editing is off or when it did nothing.
    pub fn command(&mut self, ctx: &egui::Context, view: &ViewState, command: eventfull_view::edit::EditCommand) -> Option<EditEvent> {
        let e = self.editing.as_mut()?;
        e.editor.set_clock(view.clock().key());
        e.editor.refresh(&self.store);
        let target = edit::target(view, hovered_item(&self.shown, &self.request));
        e.command(ctx, &self.store, command, &target)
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

    /// Whether the widget takes the transport keys while it is the [active](crate::active) timeline: Space plays or
    /// pauses, J / K / L run the speed ladder (IX-15). On by default; a host with its own key map (IX-11) turns it off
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
        self.levels_default = levels;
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

    /// The sheet of `track`'s open info window, as the layout last wrote it, without the host's note; None while
    /// its window is closed or not read yet.
    pub fn sheet(&self, track: impl Into<LaneTrack>) -> Option<&eventfull_view::sheet::Sheet> {
        let track = track.into();
        self.shown.info.iter().find(|(t, _)| *t == track).and_then(|(_, s)| s.as_ref().ok())
    }

    /// The lanes as last built.
    pub fn lanes(&self) -> &Lanes {
        &self.lanes
    }

    /// The tracks of the list drawn.
    pub fn tracks(&self) -> &Arc<Tracks> {
        &self.shown.tracks
    }

    /// Moves the lanes growing in and shrinking out `dt` further, and asks for the next frame while any moves.
    fn step_lanes(&mut self, ctx: &egui::Context, dt: Duration) {
        if self.lane_motion.step(dt) {
            ctx.request_repaint();
        }
    }

    /// Whether the last frame kept its list: it asked what the frame before laid out, the store had not changed, every
    /// lane's bins were built and no lane grows in, shrinks out or changes place. The next frame lays nothing out
    /// unless the store, the view or the layout moves.
    pub fn settled(&self) -> bool {
        self.still && !self.lane_motion.moving() && !self.organize.moving()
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
        self.request.decoders = list::DecodersRef(decoders);
    }

    /// The selected item, its track and ordinal: its packet row is outlined and grows its card (E14).
    pub fn selected(&self) -> Option<(LaneTrack, u64)> {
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

    /// Selects item `ordinal` of `track`, or nothing, from the next frame on; a click on a packet row does the same.
    pub fn set_selected(&mut self, selected: Option<(LaneTrack, u64)>) {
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
        self.chips.iter().find(|(h, t, _)| *h == host && *t == track).map(|(.., r)| *r)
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
        self.list_layout.keep_apart(&layout.apart());
        self.list_layout.set_pinned(&self.pinned_runs());
        self.list_layout.follow(&self.store, &mut self.shown);
        view.set_quiet(self.list_layout.quiet(&self.store, view.clock().key()));
        // every jump of the window this frame glides by the theme's length (TL-60)
        view.set_glide_length(theme.motion.glide);
        let ui = &mut self.stand(ui, rect, view);
        let first = view.cursor();
        let linked = view.sync();
        let converted = self.take_converted(view);
        let blocked = self.transport.blocked(view, frame.run);
        let keyed = transport::keys(ui, view, self.takes_transport_keys(), blocked.as_deref())?;
        if let Some(e) = &mut self.editing {
            // a ripple leaves the clips of a lane whose sync lock is off in place (TL-165)
            e.editor.set_unlocked(layout.lanes.iter().filter(|l| l.sync_off).map(|l| l.track));
        }
        let mut edit = self.keys(ui, view);
        let cleared = self.clear_keys(ui, view, layout);
        // the layout's follow style is the transport's follow (TL-197)
        let follow = layout.follow.follow();
        if view.transport().follow() != follow {
            view.transport_mut().set_follow(follow);
        }
        // a frame time egui cannot tell (not finite, below zero) moves the glide by nothing
        let dt = Duration::try_from_secs_f32(ui.input(|i| i.stable_dt)).unwrap_or(Duration::ZERO);
        if view.glide(dt)? {
            ui.ctx().request_repaint();
        }
        let stop = self.play_stop(view, frame.run);
        let played = view.advance(&*self.play_clock, stop)?;
        self.lane_motion.set_length(theme.motion.lanes);
        self.upkeep(layout, view.clock().key());
        self.step_lanes(ui.ctx(), dt);
        self.apply_peek();
        self.pick_min_px = layout.pick_min_px();
        let o = layout.arrangement.orientation;
        self.measure_views(layout, (theme, o));
        let mut sizes = window::sizes(theme, o);
        sizes.readout = self.bar.thickness(sizes.readout);
        let tracks = Arc::clone(&self.shown.tracks);
        let overlays = core::mem::take(&mut self.layers);
        let shown = &self.shown.lanes;
        let pictures = &self.pictures;
        let laid = |t: LaneTrack| match shown.get(&t) {
            _ if pictures.has(t) => Laid::Pictures,
            // an edit track's clips draw pictures and waveforms: a picture lane's size (TL-163)
            Some(LaneBody::Clips(_)) => Laid::Pictures,
            Some(LaneBody::Packets(_)) => Laid::Packets,
            Some(LaneBody::Events(lane)) if !lane.rows.is_empty() => Laid::Rows(u16::try_from(lane.rows.len()).unwrap_or(u16::MAX)),
            _ => Laid::Other,
        };
        let expected = &self.expected;
        let shape = |t: LaneTrack| expected.shape(&tracks, t);
        let lane_kinds = &self.shown.lane_kinds;
        let pair = |t: LaneTrack| pair_icons_px(theme, layout.lane(t), LaneKind::shown(t, lane_kinds, pictures));
        let motion = &self.lane_motion;
        let lane = |t: LaneTrack, px: Option<u16>| {
            let size = lane_size(theme, (&shape, t, overlays.get(&t)), (px, laid(t), pair(t)), o);
            // a lane growing in or shrinking out takes a share of its size, the lanes after it moving with it
            let share = motion.share(t);
            LaneSize {
                across: size.across * share,
                default_across: size.default_across * share,
                ..size
            }
        };
        // the lanes stand still under a drag, whichever lane leaves the near edge
        self.anchor = self.anchor.filter(|_| !self.organize.dragging());
        let mut a = self.arrange(layout, frame, (rect, &sizes), &lane);
        if let Some((track, into)) = self.anchor
            && let Some(s) = a.slots.iter().find(|s| s.track() == Some(track))
            && (s.across0 + into - a.scroll.offset).abs() > f32::EPSILON
        {
            self.scroll = s.across0 + into;
            a = self.arrange(layout, frame, (rect, &sizes), &lane);
        }
        let by = std::mem::take(&mut self.scroll_by);
        if by != 0.0 {
            self.scroll = a.scroll.offset + by;
            a = self.arrange(layout, frame, (rect, &sizes), &lane);
        }
        self.layers = overlays;
        self.scroll = a.scroll.offset;
        self.anchor = anchor_at(&a, a.scroll.offset);
        self.organize.ease(ui.ctx(), &mut a, (dt, theme.motion.reorder));
        let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
            return Err(WindowError::NotPositive);
        };
        let axis = view.axis(vp)?;
        // an edit tool, a gesture or the comment lane maps the pointer as in a plain window: they take the sweep
        // unrolled (TL-197)
        let gesture = self.editing.as_ref().is_some_and(|e| e.editor.gesture().is_some());
        let views_take = self.views.take_pointer(a.visible_slots().filter_map(|(_, s)| s.view()));
        let unrolled = gesture || views_take || self.edit_takes_drags(ui) || self.shapes_unroll(view);
        a.sweep = view.sweep(vp).filter(|_| !unrolled);
        if let Some(c) = &mut self.comments {
            // as many rows as the lane holds at the size a person gave it
            let across = a.slots.iter().find(|s| s.view() == Some(COMMENTS_VIEW)).map(|s| match a.orientation {
                Orientation::Horizontal => s.body.height(),
                Orientation::Vertical => s.body.width(),
            });
            c.lay_out(&axis, view, (theme, across));
        }
        self.bodies.clear();
        self.bodies
            .extend(a.visible_slots().filter_map(|(_, s)| s.track().map(|t| (t, window::rect(rect.min, s.body)))));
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
        self.ask((&a, &axis), (view, frame.run, layout), theme, pointer.as_ref());
        if !self.still {
            // what a new list holds may move the next frame: a lane's size by its kind, the mark under the pointer
            ui.ctx().request_repaint();
        }
        self.strips.clear();
        let strip = |s: &Slot| match &s.kind {
            SlotKind::Track(t) => self.pictures.has(*t),
            SlotKind::View(id) => self.views.measured(id).is_some_and(|m| m.strip),
            SlotKind::Group { .. } | SlotKind::Clock(_) => false,
        };
        self.strips.extend(a.slots.iter().enumerate().filter(|(_, s)| s.pinned && strip(s)).map(|(i, _)| i));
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
            outlines: &outlines,
            settings: true,
            strips: &self.strips,
            transport: transport_bar.as_ref(),
        };
        let cursor = view.cursor().and_then(|t| axis.offset_of(view.clock(), t)).and_then(|s| axis.along_at(s));
        // placed before all that sits on the heads, which keeps its own clicks (TL-18)
        let mut organize = core::mem::take(&mut self.organize);
        organize.heads(ui, (rect.min, &a), &|l| self.lane_name(l), (&self.lanes, layout));
        self.organize = organize;
        self.chips.clear();
        self.info_buttons.clear();
        self.gears.clear();
        self.head_rows.clear();
        self.folds.clear();
        let lanes_area = window::rect(rect.min, a.lanes_area());
        let can_post = self.editing.is_some() || self.comment_writer.is_some();
        let mut content = Content {
            marks_to: self.marks_to(),
            tape: self.tape_ends(&axis),
            views: views::Pass {
                views: &mut self.views,
                comments: views::comment_lane(self.comments.as_mut(), self.editing.as_ref().map(|e| &e.names), can_post),
                reads: views::Reads::new((&self.store, &self.shown.tracks), (theme, o), &self.bodies, (lanes_area, frame.run)),
            },
            sources: self.sources.pass(&self.store, self.shown.tracks.apart()),
            lights: {
                self.lights.pass();
                &mut self.lights
            },
            theme,
            list: &self.shown,
            kept: &self.kept,
            provider,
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
            head_extras: head_extras.map(|h| -> &mut dyn HeadExtras { h }),
            head_rows: &mut self.head_rows,
            folds: &mut self.folds,
            info_open: self.info.open(),
            readout: &mut self.readout,
            cursor,
            focus: self.request.hover.as_ref().map(|h| (h.track, h.focus())),
            highlight: view.highlight().cloned(),
            expected: &self.expected,
            pictures: &mut self.pictures,
            tiling: pictures::Tiling {
                view: &self.request.clock,
                orientation: o,
                pixels_per_point: ui.ctx().pixels_per_point(),
                cursor: view.cursor(),
            },
        };
        let before = view.cursor();
        let mut w = window::show(ui, rect.min, theme, view, &input, &mut content, &mut self.scroll)?;
        self.hover_line = w.hover_line;
        // egui counts a widget hovered only above the topmost one that takes clicks or drags: the window's lanes
        let area = ui.allocate_rect(rect, Sense::hover());
        content.finish(&ui.painter().with_clip_rect(lanes_area), w.sweep.as_ref());
        let shown = &self.shown.lanes;
        self.kept.retain(|t| matches!(shown.get(&t), Some(LaneBody::Heatmap(_))));
        self.keep_scroll(&a);
        self.bar.take(&mut w, (view, fits))?;
        let played_by = keyed.and(transport::ask(view, w.tools.transport.take())?);
        let shaped = self.shape_frame(view, (&w, &a, &axis));
        self.paint_shape(ui, theme, view, (rect.min, &a, &axis));
        edit = self.edit_frames(ui, (theme, o), view, (rect.min, &a, &axis)).or(edit);
        let menu = self.selection_menu(ui, (&area, &w), view, (rect.min, &a, &axis), can_post)?;
        w.selected |= cleared || shaped.selected || menu.selected;
        self.bar.publish(ui, (view, fits), self.shapes.tool, self.transport.bar(view, frame.run));
        self.chip_clicks(ui);
        self.fold_clicks(ui, layout);
        let name = jump_lane.and_then(|l| self.shown.tracks.get(l.track)).map_or("", |f| f.display.as_str());
        if jump::frame(
            ui,
            (theme, name, FloatSecs::of(axis.s_per_px())),
            view,
            (o, self.standing.keys),
            jump_lane.as_ref(),
            self.shown.jump.as_ref(),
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
            colour: colours.get(&t).map(|h| h.colour),
            thick: thick(t),
            icons: icons(t),
            orientation: o,
            rows: matches!(lanes.get(&t), Some(LaneBody::Events(lane)) if !lane.rows.is_empty()),
            view_px: a.scroll.view,
            shared: asks.iter().any(|l| l.track == t && l.range.is_some()),
            decibels: match lanes.get(&t) {
                Some(LaneBody::Heatmap(lane)) => Some(lane.range.scale != LevelScale::Linear),
                _ => None,
            },
            levels_default: self.levels_default,
        };
        let host = heads::Host {
            notes: self.notes.as_ref(),
            actions: self.actions.as_ref(),
            writes_lock: self.editing.as_ref().is_some_and(|e| e.writer.is_some()),
        };
        let on_selection = |p| shape::over_selection(view, (rect.min, &a, &axis), p);
        let body = heads::body_click(ui, (w.hover.as_ref(), &a), on_selection);
        let (resized, lane_action, lock, view_action) = self.heads.frame(
            ui,
            (rect.min, &a, &mut self.scroll, body),
            (theme, &self.shown.tracks, host, &moves),
            (&self.gears, &self.head_rows),
            (&self.shown.kinds, &self.expected, (&self.views, self.comments.as_ref())),
            layout,
        );
        self.view_act(view_action, view);
        if let Some(lock) = lock {
            edit = self.write_sync_lock(lock).or(edit);
        }
        let (resized, view_resized) = heads::Resized::split(resized);
        let mut organize = core::mem::take(&mut self.organize);
        let mut scroll = self.scroll;
        organize.follow(ui, (rect.min, &a, &mut scroll), (&self.lanes, &|| self.lane_infos()), layout);
        organize.paint(ui, theme, (rect.min, &a), &|l| self.lane_name(l));
        self.scroll = scroll;
        self.organize = organize;
        self.keep_scroll(&a);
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
        let tip = |id: &str, ui: &mut Ui| self.views.head_tip(self.comments.as_ref(), id, ui, theme);
        let shown = info::Shown {
            sheets: &self.shown.info,
            notes: self.notes.as_ref(),
            views: &self.views.measured,
            tip: &tip,
        };
        self.info.frame(ui, (theme, &self.shown.tracks), &self.info_buttons, &shown);
        let picked = self.sources.frame(ui, theme, &self.shown.tracks, &self.store, |host| self.peeking(host));
        let unsaved = self.sources.unsaved.frame(ui);
        self.lights.frame(ui);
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
        let click = w
            .clicked
            .as_ref()
            .and_then(|hit| self.lane_click(ui, (theme, view), (rect.min, &a, &axis), (hit, before)));
        let pointed = (click.is_some() || w.scrubbed) && view.cursor() != before;
        let snap = (&mut self.request.snap, self.shown.snapped);
        let snapped = self.snapping.frame(view, layout.cursor_snap, (before, pointed), snap);
        if snapped == settings::Snapped::Waiting {
            // the next frame's list answers the snap
            ui.ctx().request_repaint();
        }
        if let Some(gear) = &w.settings {
            settings::popover(gear, theme, (layout, view, self.standing.peers), (&self.lanes, &self.shown.tracks));
        }
        // a snap that waits for its answer left the cursor where it was: it moves when the answer comes
        let pointer = snapped == settings::Snapped::Moved || (snapped == settings::Snapped::Not && (click.is_some() || w.scrubbed));
        // Stop is a seek for a host's player
        let by = (pointer || played_by.stopped)
            .then_some(CursorBy::Pointer)
            .or(played.then_some(CursorBy::Playhead))
            .or((linked && view.cursor() != first).then_some(CursorBy::Linked));
        let cursor_moved = by.map(|by| CursorMove { to: view.cursor(), by });
        // a jump this frame glides from the next on
        if view.transport().playing().is_some() || view.gliding() {
            ui.ctx().request_repaint();
        }
        switches(&w, layout);
        let hovered = match &w.hover {
            Some(Hit::Lane { slot, .. } | Hit::Head(slot)) => a.slots.get(*slot).and_then(Slot::track),
            _ => None,
        };
        let over_view = w.hover.as_ref().and_then(|h| self.view_hit((rect.min, &a, &axis), (theme, view), h));
        let heat = w.hover.as_ref().and_then(|h| self.heat_pointed(&a, (view, &axis), h));
        let over_hole = w.hover.as_ref().and_then(|h| self.hole_hit(&a, h));
        let over_zero = w.hover.as_ref().and_then(|h| self.zero_hit(ui.painter(), theme, (&a, &axis), h));
        let over = (over_view.as_ref(), over_zero.as_ref().or(over_hole.as_ref()));
        self.hover_card(&area, theme, view, (FloatSecs::of(axis.s_per_px()), over, heat));
        self.mark_active(ui, rect, theme);
        Ok(TimelineResponse {
            window: w,
            hovered,
            click,
            cursor_moved,
            transport_changed: played_by.changed || menu.transport,
            edit,
            resized,
            view_resized,
            lane_action,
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
        if self.standing.leads {
            view.lead();
        }
        ui.advance_cursor_after_rect(rect);
        ui.new_child(UiBuilder::new().id(self.id.key("ui")).max_rect(ui.max_rect()))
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

    /// The Escape of the lanes selected, then the tool and clear keys, while the timeline takes keys; whether they
    /// cleared the selection.
    fn clear_keys(&mut self, ui: &Ui, view: &mut ViewState, layout: &mut LayoutOwned) -> bool {
        if !self.standing.keys {
            return false;
        }
        self.organize.escape(ui, view, layout);
        self.shape_keys(ui, view)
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
        (hit, before): (&Hit, Option<Tick>),
    ) -> Option<Click> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let track = a.slots.get(slot).and_then(Slot::track).map(|t| self.active_layer(t));
        if let Some(track) = track {
            self.click(track, f64::from(along));
        }
        let tick = view.cursor()?;
        // a view that takes the pointer itself saw the click; a passive one selects what it hit (TL-202)
        if let Some(id) = a.slots.get(slot).and_then(Slot::view) {
            let taken = self.views.measured(id).is_none_or(|m| m.takes_pointer);
            if !taken {
                let id = id.to_owned();
                let h = self.view_hit((origin, a, axis), (theme, view), hit).map(|(_, h)| h);
                self.view_click(ui, view, (&id, h.as_ref()));
            }
        } else {
            self.select_click(ui, view, (a, hit), (tick, before));
        }
        Some(Click { tick, track })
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
    /// a row's mark of zero past its range (TL-308) or the hole under the pointer (TL-230), else the series values pointed at, else the coordinate and level `heat`
    /// read on a heat-map lane (TL-223).
    fn hover_card(
        &mut self,
        area: &egui::Response,
        theme: &Theme,
        view: &ViewState,
        (point, (over_view, over_hole), heat): (FloatSecs, Over<'_>, Option<HeatPointed>),
    ) {
        let Self { id, shown, request, popup, .. } = self;
        let h = &shown.hovered;
        let clock = view.clock();
        let time: String;
        let mut values;
        let mut heat_lines;
        let read = h.read_for(request.hover.as_ref()).filter(|_| !h.items.is_empty());
        let under = if let Some((id, hit)) = over_view.filter(|(_, h)| !h.title.is_empty()) {
            hover::Under::View(id, hit)
        } else if let Some(a) = read {
            let mark = match shown.lanes.get(&a.track) {
                Some(LaneBody::Events(lane)) => lane.marks.iter().find(|m| m.ordinals.start == a.ordinals.start),
                _ => None,
            };
            let card = ItemsCard {
                clock,
                point: Some(point),
                count: a.ordinals.end - a.ordinals.start,
                before: h.items.first().map_or(0, |i| i.ordinal.saturating_sub(a.ordinals.start)),
                items: &h.items,
                shown: &h.shown,
                tooltip: &h.tooltip,
                checked: mark.map_or(Checked::Read, Mark::checked),
                unread: mark.map_or(0, |m| m.unread),
            };
            hover::Under::Items(a.subject(), card)
        } else if let Some((id, hit)) = over_hole {
            hover::Under::View(id, hit)
        } else if let Some((track, tick, v)) = pointed_values(shown, request) {
            time = clock_time(clock, tick, Some(point)).to_string();
            values = v;
            hover::Under::Values(track, &time, &mut values)
        } else if let Some((track, tick, lines)) = &heat {
            time = clock_time(clock, *tick, Some(point)).to_string();
            heat_lines = lines.iter().map(String::as_str);
            hover::Under::Values(*track, &time, &mut heat_lines)
        } else if request.hover.is_some() || request.pointed.is_some() {
            hover::Under::Pending
        } else {
            hover::Under::Nothing
        };
        popup.frame((area, id.key("hover-card")), (theme, clock, Some(point)), under);
    }

    fn edit_keys(&mut self, ui: &Ui, view: &ViewState) -> Option<EditEvent> {
        let e = self.editing.as_mut()?;
        e.editor.set_clock(view.clock().key());
        e.editor.refresh(&self.store);
        if !self.standing.keys {
            return None;
        }
        let target = edit::target(view, hovered_item(&self.shown, &self.request));
        e.keys(ui, &self.store, &target)
    }

    /// The comments' upkeep before the lanes are arranged: the threads read again, the composer opened that the
    /// comment key asked for, once the layout read the spans of the items it anchors.
    fn comment_upkeep(&mut self, ui: &Ui, view: &mut ViewState) {
        let Some(c) = &mut self.comments else { return };
        c.refresh(&self.store, view, &self.shown.tracks);
        let asked = self.editing.as_mut().is_some_and(|e| core::mem::take(&mut e.compose_asked));
        if c.take_compose_asked() || asked {
            let hovered =
                hovered_item(&self.shown, &self.request).map(|(lane, run, i)| ItemRef { run, track: lane.track, ordinal: i.ordinal });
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
        c.cards(ui, view, &cards, comments::Hand { names, writer })
    }

    /// A click at `along` on `track`'s packet lane selects the row there, or lets go of it when it was selected.
    fn click(&mut self, track: LaneTrack, along: f64) {
        let Some(LaneBody::Packets(lane)) = self.shown.lanes.get(&track) else {
            return;
        };
        let Some(items) = lane.at(along).filter(|o| o.end - o.start == 1) else {
            return;
        };
        let item = (track, items.start);
        self.selected = (self.selected != Some(item)).then_some(item);
    }

    /// A click on a chip makes its track the one its lane's pointer reads.
    fn chip_clicks(&mut self, ui: &Ui) {
        let mut clicked = None;
        for &(host, track, r) in &self.chips {
            let id = ui.id().with(("eventfull-layer-chip", host, track));
            let resp = ui.interact(r, id, Sense::click());
            let name = self.shown.tracks.get(track).map_or("", |f| f.display.as_str());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, self.active_layer(host) == track, name));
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
            let resp = ui.interact(r, ui.id().with(("eventfull-row-fold", track)), Sense::click());
            let name = self.shown.tracks.get(track).map_or("", |f| f.display.as_str());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Show all rows of {name}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                layout.lane_mut(track).rows_open = true;
            }
        }
    }

    /// Rebuilds the lanes when the catalogue's version or the layout moved.
    fn upkeep(&mut self, layout: &LayoutOwned, reference: ClockKey) {
        let tracks = &self.shown.tracks;
        let revision = self.expected.revision();
        let views = (self.views.revision, self.comments.is_some());
        if self.built.as_ref().is_some_and(|(v, e, l)| *v == tracks.version() && *e == revision && l == layout) && self.built_views == views
        {
            return;
        }
        let infos = self.lane_infos();
        let mut lanes = eventfull_view::lanes::build(&infos, layout, reference, |from, to| tracks.has_path(from, to));
        lanes.place_views(&self.views.infos(views.1, reference), layout, reference);
        self.lane_motion.rebuilt(&self.lanes, &lanes);
        self.lanes = lanes;
        self.built_views = views;
        self.colours = eventfull_view::colour::lane_colours(&infos, &self.lanes, layout);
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
            self.shown.kinds.remove(old);
            self.shown.lane_kinds.remove(old);
        }
        self.peeked = peeked;
    }

    fn arrange(
        &self,
        layout: &LayoutOwned,
        frame: &Frame<'_>,
        (rect, sizes): (Rect, &arrange::Sizes),
        lane: &dyn Fn(LaneTrack, Option<u16>) -> LaneSize,
    ) -> Arrangement {
        let view = |id: &str, px: Option<u16>| self.views.size(id, px);
        arrange::arrange(&Input {
            settings: layout.arrangement,
            ruler_style: layout.ruler_style,
            narrow_ruler: frame.narrow_ruler,
            size: [rect.width(), rect.height()],
            sizes,
            // the lanes shrinking out stand where they stood until they are gone
            lanes: &self.lane_motion.with_leaving(&self.lanes),
            lane,
            scroll: self.scroll,
            markers: !frame.markers.is_empty(),
            view: &view,
        })
    }

    /// Where the window, or a lane's edge dragged past an end of the lanes, scrolled them from `a`'s scroll: the next
    /// frame keeps the lane now at the near edge there.
    fn keep_scroll(&mut self, a: &Arrangement) {
        if (self.scroll - a.scroll.offset).abs() > f32::EPSILON {
            self.anchor = anchor_at(a, self.scroll);
        }
    }

    /// Lays out the visible lanes of `a` into the list drawn, as of the store now.
    fn ask(
        &mut self,
        (a, axis): (&Arrangement, &TimeAxis),
        (view, run, layout): (&ViewState, Option<TickSpan>, &LayoutOwned),
        theme: &Theme,
        pointer: Option<&Hit>,
    ) {
        let hover = pointer.and_then(|p| self.under(a, p));
        let pointed = pointer.and_then(|p| self.pointed(a, (view, axis), p));
        let r = &mut self.request;
        r.pointed = pointed;
        r.selected = self.selected;
        if r.clock != *view.clock() {
            r.clock.clone_from(view.clock());
        }
        r.hover = hover;
        r.info.clear();
        r.info.extend(self.info.open().iter().filter_map(LaneId::track));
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
        r.lanes.clear();
        for (_, s) in a.visible_slots() {
            let Some(host) = s.track() else { continue };
            let thick = match a.orientation {
                Orientation::Horizontal => s.body.height(),
                Orientation::Vertical => s.body.width(),
            };
            let over = self.layers.get(&host).map_or(&[][..], Vec::as_slice);
            let kind = LaneKind::shown(host, &self.shown.lane_kinds, &self.pictures);
            let icons = icon_row_px(pair_icons_px(theme, layout.lane(host), kind), thick);
            layers::plan((&self.shown.tracks, &self.colours), host, over, (icons, thick), &mut self.parts);
            let shared = self.parts.len() > 1;
            let clock = self.lanes.groups.get(s.lane_group).filter(|g| !g.main).map(|g| g.clock);
            let from = r.lanes.len();
            r.lanes.extend(self.parts.iter().filter(|p| p.drawn).map(|p| {
                let def = layout.lane(p.track);
                LaneAsk {
                    track: p.track,
                    across_px: p.across.1 - p.across.0,
                    at_px: p.across.0,
                    range: p.scale.filter(|_| shared).map(|k| (host, k)),
                    clock,
                    look: def.map_or(LaneLook::Auto, |d| d.look),
                    glyph: def.map_or_else(GroupGlyph::default, |d| d.glyph),
                    scale: def.map_or_else(CountScale::default, |d| d.scale),
                    direction: def.map_or_else(AxisDirection::default, |d| d.fixed_axis),
                    levels: def.and_then(LaneDef::levels).unwrap_or(self.levels_default),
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
                    icons_px: if p.track == host { icons } else { 0.0 },
                    pictures: self.pictures.has(p.track),
                    fold: def.map_or((ROWS_SHOWN_DEFAULT, false), |d| (d.rows_shown_max(), d.rows_open)),
                }
            }));
            ranges::hold_shared(r.lanes.get_mut(from..).unwrap_or_default());
        }
        clip_asks(self.editing.as_mut().map(|e| &mut e.editor), &self.store, view.clock().key(), r);
        r.framed.clear();
        r.framed.extend(self.pictures.framed());
        if r.waveforms != self.waveforms {
            r.waveforms.clone_from(&self.waveforms);
        }
        edges(&self.store, &self.shown.tracks, r);
        self.still = !self.list_layout.lay_out(&self.store, &self.request, &mut self.shown);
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
        let f = lane.pointed((along, f64::from(across - at)), self.pick_min_px)?;
        Some(HoverAsk::new(track, (f.ordinals(), f.alone), along))
    }

    /// The hole under `hit` in an event or series lane as its card (TL-230): a subject naming the lane and the hole's
    /// kind, its title and lines, its ticks on its track's clock.
    fn hole_hit(&self, a: &Arrangement, hit: &Hit) -> Option<(String, ViewHit)> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let track = self.active_layer(a.slots.get(slot)?.track()?);
        let holes = match self.shown.lanes.get(&track) {
            Some(LaneBody::Events(lane)) => &lane.holes,
            Some(LaneBody::Series(lane)) => &lane.holes,
            _ => return None,
        };
        let mark = eventfull_view::holes::hole_at(holes, f64::from(along), crate::holes::HOLE_MIN_PX)?;
        let facts = self.shown.tracks.get(track)?;
        let described = self.store.described(facts.run).ok()?;
        let clock = described.clocks.values().find(|k| k.key() == facts.clock)?;
        let card = eventfull_view::holes::card(mark, clock);
        let subject = format!("hole {track:?} {:?} {:?}", mark.kind(), mark.span);
        Some((
            subject,
            ViewHit {
                span: None,
                items: Vec::new(),
                title: card.title.to_owned(),
                lines: card.lines,
            },
        ))
    }

    /// The lane under `hit` as its jump buttons need it (TL-27), its body placed from `min`.
    fn jump_lane(&self, a: &Arrangement, min: Pos2, hit: &Hit) -> Option<jump::JumpLane> {
        let Hit::Lane { slot, .. } = *hit else { return None };
        let s = a.slots.get(slot)?;
        let track = self.active_layer(s.track()?);
        Some(jump::JumpLane {
            track,
            body: window::rect(min, s.body),
            stops: jump::StopKind::of(self.shown.tracks.get(track).map(|f| &f.kind)),
        })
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
        let at = along.and_then(|x| view.window().tick_at(view.clock(), axis.offset_at(f64::from(x)), Rounding::NearestEven).ok());
        if at != self.skimmed {
            self.skimmed = at;
            view.set_skim(at);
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

/// What a card under the pointer may be about besides items and values: a view lane's hit, then a hole (TL-230).
type Over<'a> = (Option<&'a (String, ViewHit)>, Option<&'a (String, ViewHit)>);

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
        .chain(r.info.iter().copied())
        .chain(r.jump.map(|j| j.track))
        .chain(r.snap.and_then(|(t, ..)| Some(tracks.parts(t).next()?.lane())));
    for lane in asked {
        let Some(f) = tracks.get(lane).filter(|f| f.live) else { continue };
        if edges.iter().any(|e| e.run == f.run && e.clock == f.clock) {
            continue;
        }
        if let Some(at) = store.covered(f.run, f.clock) {
            edges.push(Edge { run: f.run, clock: f.clock, at });
        }
    }
    r.edges = edges;
}

fn anchor_at(a: &Arrangement, offset: f32) -> Option<(LaneTrack, f32)> {
    a.slots
        .iter()
        .filter(|s| s.across1 > offset)
        .find_map(|s| s.track().map(|t| (t, offset - s.across0)))
}

/// How a track's items are stored, where the catalogue or an expected lane says.
type ShapeOf<'a> = &'a dyn Fn(LaneTrack) -> Option<TrackShape>;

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

/// The icon row's size a lane drawn as `def` says wants, in points (TL-186): its setting, else the theme's medium
/// lane; none for a lane that draws no icon row over its data, one of a `kind` without icons among them.
fn pair_icons_px(theme: &Theme, def: Option<&LaneDef>, kind: Option<LaneKind>) -> Option<f32> {
    let def = def.filter(|d| d.form == LaneForm::IconsAndData && kind.is_some_and(LaneKind::iconable))?;
    Some(def.icons_px.map_or(theme.sizes.lane_medium_px, f32::from))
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
        tall_head: series,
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
    chips: &'a mut Vec<(LaneTrack, LaneTrack, Rect)>,
    /// The i buttons painted, by lane.
    info_buttons: &'a mut Vec<(LaneId, Rect)>,
    /// The gears painted, by lane (TL-187).
    gears: &'a mut Vec<(LaneId, Rect)>,
    /// The host's widgets on the heads (TL-215).
    head_extras: Option<&'a mut dyn HeadExtras>,
    /// Where the host's widgets and the names went, by track.
    head_rows: &'a mut Vec<HeadRow>,
    /// The heads of folded rows painted, by track (TL-199).
    folds: &'a mut Vec<(LaneTrack, Rect)>,
    /// The tracks whose info windows are open: their buttons are drawn lit.
    info_open: &'a [LaneId],
    /// A chip's value.
    readout: &'a mut String,
    /// The cursor along the axis, when it lies on it.
    cursor: Option<f64>,
    /// The items under the pointer and its track: what the focus does not light in its lane is drawn dimmed.
    focus: Option<(LaneTrack, Focus)>,
    /// The items another view marked (AX-2): their track's lane outlines their marks.
    highlight: Option<Highlight>,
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
    /// The head of `slot` at `rect`: a clock's comb head, an expected lane's, or a track's, with the host's widgets in
    /// `ui`, when given (TL-215).
    fn any_head(&mut self, ui: Option<&mut Ui>, painter: &Painter, slot: &Slot, (rect, o): (Rect, Orientation)) {
        if let SlotKind::Clock(key) = slot.kind {
            let name = self.list.clocks.iter().find(|c| c.clock.key() == key).map_or("clock", |c| c.clock.label());
            crate::ruler::paint_clock_head(painter, rect, self.theme, name, "no map · own origin");
            return;
        }
        if let SlotKind::View(id) = &slot.kind {
            self.view_head(painter, id, rect);
            return;
        }
        let SlotKind::Track(t) = slot.kind else { return };
        let Some(facts) = self.list.tracks.get(t) else {
            if let Some(e) = self.expected.waiting(&self.list.tracks, t) {
                self.expected_head(ui, painter, (slot, t, e), (rect, o));
            }
            return;
        };
        self.track_head(ui, painter, (slot, t, facts), (rect, o));
    }

    /// The head of view lane `id` at `rect` (TL-202), drawn as a track's: its name, then the gear and the i button at
    /// its end (TL-187, TL-143), which open the one lane menu and the one info window every lane has.
    fn view_head(&mut self, painter: &Painter, id: &str, rect: Rect) {
        let Some(name) = self.views.views.measured(id).map(|m| m.name.clone()) else {
            return;
        };
        self.views.record(id, Some(rect), None);
        let lane = LaneId::View(id.to_owned());
        let at: Pos2 = rect.left_top() + vec2(8.0, 6.0);
        let button = info::button_rect(rect, rect.right() - 4.0);
        let drawn = button.left() > at.x;
        let gear = heads::gear_rect(button).filter(|g| drawn && g.left() > at.x);
        if drawn {
            info::paint_button(painter, self.theme, button, self.info_open.contains(&lane));
            self.info_buttons.push((lane.clone(), button));
        }
        if let Some(g) = gear {
            heads::paint_gear(painter, self.theme, g);
            self.gears.push((lane, g));
        }
        let end = gear.map_or(button.left(), |g| g.left());
        let room = (if drawn { end - 4.0 } else { rect.right() - 4.0 } - at.x).max(0.0);
        let text = elide(painter, &format!("\u{25eb} {name}"), &self.theme.label_font(), room);
        painter.text(at, Align2::LEFT_TOP, text, self.theme.label_font(), self.theme.colors.ink);
    }

    /// The head of an expected lane `e` of track `t`, not in the store yet (TL-171): its muted name, and the host's
    /// widgets in `ui`, when given, at its right on the line of a track head's buttons, the name ending before them
    /// (TL-215).
    fn expected_head(
        &mut self,
        ui: Option<&mut Ui>,
        painter: &Painter,
        (slot, t, e): (&Slot, LaneTrack, &ExpectedLane),
        (rect, o): (Rect, Orientation),
    ) {
        let indent = if o == Orientation::Horizontal {
            f32::from(slot.depth) * 12.0
        } else {
            0.0
        };
        let glyph = if matches!(e.shape, TrackShape::Series { .. }) { "~" } else { "◇" };
        let at: Pos2 = rect.left_top() + vec2(8.0 + indent, 6.0);
        let end = rect.right() - 4.0;
        let extras = match (ui, self.head_extras.as_deref_mut()) {
            (Some(ui), Some(host)) if end > at.x => heads::extras(ui, painter, host, t, (at.x, end, info::button_rect(rect, end))),
            _ => None,
        };
        let room = (extras.map_or(end, |r| r.left() - 4.0) - at.x).max(0.0);
        let text = elide(painter, &format!("{glyph} {}", e.name()), &self.theme.label_font(), room);
        let named = painter.text(at, Align2::LEFT_TOP, text, self.theme.label_font(), self.theme.colors.ink3);
        self.head_rows.push(HeadRow { track: t, name: named, extras, light: None });
    }

    /// The head of track `t` with `facts` in `slot` at `rect`: its name, its buttons, its source badge and the host's
    /// widgets in `ui`, when given (TL-215).
    fn track_head(
        &mut self,
        ui: Option<&mut Ui>,
        painter: &Painter,
        (slot, t, facts): (&Slot, LaneTrack, &eventfull_store::TrackFacts),
        (rect, o): (Rect, Orientation),
    ) {
        let indent = if o == Orientation::Horizontal {
            f32::from(slot.depth) * 12.0
        } else {
            0.0
        };
        let glyph = match facts.kind {
            TrackShape::Series { .. } => "~",
            TrackShape::Grid { .. } => "▒",
            TrackShape::Events { .. } => "◆",
        };
        let name = facts.path.last().map_or(facts.display.as_str(), String::as_str);
        let band_w = self.sources.band(t).map_or(0.0, |(colour, name)| {
            let w = self.theme.sizes.project_band_px;
            self.sources.paint_band(painter, t, rect, w, (colour, name));
            w
        });
        let band_w = band_w + self.sources.paint_unsaved(painter, self.theme, t, rect, band_w);
        // the status light beside the bands, the name after it (TL-243)
        let status = self.lights.status(t, self.list.statuses.get(&t));
        let light = rect.left_top() + vec2(8.0 + indent + band_w, 6.0);
        let band_w = band_w + self.lights.paint(painter, self.theme, (t, status), light);
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        self.plan(t, thick);
        let lane = match self.series_on(0) {
            Some((_, lane)) => Some(HeadAxis::Values(lane)),
            None => match self.list.lanes.get(&t) {
                Some(LaneBody::Series(lane)) => Some(HeadAxis::Values(lane)),
                Some(LaneBody::Heatmap(lane)) => Some(HeadAxis::Fixed(lane)),
                _ => None,
            },
        };
        // a name ends before the value axis' texts (with time across), cut with an ellipsis, never drawn over them
        let axis = lane.map_or(0.0, |l| l.room(painter, self.theme, o));
        let at: Pos2 = rect.left_top() + vec2(8.0 + indent + band_w, 6.0);
        // the i button at the end of the name's room, before the value axis' texts (TL-143)
        let button = info::button_rect(rect, rect.right() - axis - 4.0);
        let drawn = button.left() > at.x;
        if drawn {
            info::paint_button(painter, self.theme, button, self.info_open.contains(&LaneId::Track(t)));
        }
        // the gear before the i button: a click opens the lane's menu, as a secondary click on the head does (TL-187)
        let gear = heads::gear_rect(button).filter(|g| drawn && g.left() > at.x);
        if let Some(g) = gear {
            heads::paint_gear(painter, self.theme, g);
        }
        if let Some(lane) = lane {
            // in a lane drawn as icons and data, the data row's axis (TL-186)
            let data = split_across(rect, self.icons_px(t).min(thick), o).1;
            lane.paint(painter, (rect, data), o, self.theme);
        }
        // the host's widgets before the gear, right to left; the name and the badge take the room left of them (TL-215)
        let end = gear.map_or(button.left(), |g| g.left());
        let extras = match (ui, self.head_extras.as_deref_mut()) {
            (Some(ui), Some(host)) if drawn => heads::extras(ui, painter, host, t, (at.x, end, button)),
            _ => None,
        };
        let label = format!("{glyph} {name}");
        let (right, below) = (extras.map_or(end, |e| e.left()) - 4.0, self.parts.len() <= 1);
        let room = sources::Room {
            at,
            right,
            right2: button.right(),
            head: rect,
            label: &label,
            below,
        };
        let room = (self.sources.paint(painter, self.theme, t, &room) - at.x).max(0.0);
        let text = elide(painter, &label, &self.theme.label_font(), room);
        let named = painter.text(at, Align2::LEFT_TOP, text, self.theme.label_font(), self.theme.colors.ink);
        if self.parts.len() > 1 {
            let buttons = drawn.then(|| [gear, extras].into_iter().flatten().fold(button, |b, r| b.union(r)));
            self.paint_chips(painter, t, named, rect, buttons);
        }
        self.head_rows.push(HeadRow { track: t, name: named, extras, light: self.lights.rect(t) });
        if drawn {
            self.info_buttons.push((LaneId::Track(t), button));
        }
        if let Some(g) = gear {
            self.gears.push((LaneId::Track(t), g));
        }
    }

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
                    kept: self.kept,
                };
                if let Some(p) = self.provider.as_deref_mut() {
                    p.surface(self.theme, &surface);
                }
                crate::surface::paint_texts(painter, self.theme, &surface);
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

    /// The chips of the lane planned, after its name ending at `after` inside the head `rect`; a row beside the head's
    /// `buttons` ends before them.
    fn paint_chips(&mut self, painter: &Painter, host: LaneTrack, after: Rect, rect: Rect, buttons: Option<Rect>) {
        let room = rect.shrink(2.0);
        let room_at = |y: f32| match buttons {
            Some(b) if y < b.bottom() => room.with_max_x(b.left() - 4.0),
            _ => room,
        };
        let mut at = Pos2::new(after.right() + 6.0, after.top() - 1.0);
        let active = self.active.get(&host).copied().unwrap_or(host);
        for k in 0..self.parts.len() {
            let Some(part) = self.parts.get(k).copied() else { break };
            let Some(facts) = self.list.tracks.get(part.track) else { continue };
            let body = part.drawn.then(|| self.list.lanes.get(&part.track)).flatten();
            layers::readout(body, self.cursor, self.readout);
            let name = facts.path.last().map_or(facts.display.as_str(), String::as_str);
            let chip = Chip {
                part: &part,
                name,
                value: self.readout,
                active: part.track == active,
            };
            let r = layers::paint_chip(painter, self.theme, at, room_at(at.y), &chip).or_else(|| {
                // on a row of its own when it does not fit beside the one before
                at = Pos2::new(room.left() + 8.0, at.y + after.height() + 2.0);
                layers::paint_chip(painter, self.theme, at, room_at(at.y), &chip)
            });
            let Some(r) = r else { break };
            self.chips.push((host, part.track, r));
            at = layers::next_chip(r, room_at(r.top()));
        }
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
    if let Some(key) = &w.toggled {
        let folded = layout.is_collapsed(key);
        layout.set_collapsed(key, !folded);
    }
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

/// The item under the pointer as the layout read it, of a group the one at the pointer: its track, its run and its
/// times; none while the read answers for another mark than the pointer is on.
fn hovered_item<'a>(shown: &'a DrawList, request: &Request) -> Option<(LaneTrack, eventfull_core::RunId, &'a ItemTimes)> {
    let h = &shown.hovered;
    let ask = h.read_for(request.hover.as_ref())?;
    let item = h.items.iter().find(|i| i.ordinal == h.near).or(h.items.first())?;
    Some((ask.track, shown.tracks.get(ask.track)?.run, item))
}

/// `text` cut to `room` points wide with a trailing "…", or whole where it fits.
fn elide(painter: &Painter, text: &str, font: &egui::FontId, room: f32) -> String {
    let width = |t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), egui::Color32::WHITE).size().x;
    if width(text) <= room {
        return text.to_owned();
    }
    let mut cut = text.to_owned();
    while cut.pop().is_some() {
        let t = format!("{}…", cut.trim_end());
        if width(&t) <= room {
            return t;
        }
    }
    String::new()
}

impl LaneContent for Content<'_, '_> {
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.any_head(None, painter, slot, (rect, o));
    }

    fn head_ui(&mut self, ui: &mut Ui, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.any_head(Some(ui), painter, slot, (rect, o));
    }

    fn view_body(&mut self, ui: &mut Ui, view: &mut ViewState, (slot, rect, clip): (&Slot, Rect, Rect), axis: &TimeAxis) {
        if let Some(id) = slot.view() {
            self.views.body(ui, view, views::Placed { id, rect, clip }, axis);
            let provider = self.provider.as_deref_mut().map(|p| p as &mut dyn SurfaceProvider);
            self.views.events(ui.painter(), (provider, self.kept), views::Placed { id, rect, clip });
        }
    }

    fn overview(&mut self, painter: &Painter, rect: Rect, o: Orientation) {
        self.views.overview(painter, (rect, o));
    }

    fn background(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        // across the whole lane, its icon row too, under its marks and texts: no run of its track recorded there (TL-277)
        if let SlotKind::Track(host) = slot.kind
            && self.expected.waiting(&self.list.tracks, host).is_none()
            && let Some(marks) = self.list.unrecorded.get(&host)
        {
            let marks = eventfull_view::unrecorded::up_to(marks, self.marks_to);
            let icons = self.icons_px(host);
            let data = if icons > 0.0 { split_across(rect, icons, o).1 } else { rect };
            let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            crate::unrecorded::paint(&clipped, (rect, data, o), self.theme, self.tape.as_ref(), marks);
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
        let SlotKind::Track(host) = slot.kind else { return };
        if self.expected.waiting(&self.list.tracks, host).is_some() {
            expected_body(painter, self.theme, rect, o);
            return;
        }
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        self.plan(host, thick);
        for k in 0..self.parts.len() {
            let Some(part) = self.parts.get(k).copied().filter(|p| p.drawn) else {
                continue;
            };
            self.part(painter, &part, part.rect(rect, o), (o, axis));
        }
        let data = self.icon_row(painter, host, (rect, o));
        // what a derived run being written has still to compute, over its data row (TL-243)
        let status = self.lights.status(host, self.list.statuses.get(&host));
        status::paint_pending(painter, self.theme, (data, o), (axis, self.tiling.view), &status);
        if self.parts.len() > 1
            && let Some((part, lane)) = self.series_on(1)
        {
            let colour = series::layer_colour(self.theme, part.layer, 0, &lane.axes);
            layers::paint_far_axis(&painter.with_clip_rect(data.intersect(painter.clip_rect())), data, o, self.theme, (lane, colour));
        }
    }
}

impl Content<'_, '_> {
    /// The axis of the lane group on clock `key`, as long as `main`: its own time from its own origin (TL-23).
    fn own_axis(&self, key: ClockKey, main: &TimeAxis) -> Option<(&eventfull_time::Clock, TimeAxis)> {
        let own = self.list.clocks.iter().find(|c| c.clock.key() == key)?;
        let vp = Viewport::new(main.len_px())?;
        let axis = TimeAxis::new(&own.clock, own.window, vp, NO_SPANS, eventfull_view::IdleMode::Folded).ok()?;
        Some((&own.clock, axis))
    }

    /// Draws the comb of the lane group on clock `key` in `rect`: its own time from its own origin (TL-23).
    fn comb(&self, painter: &Painter, key: ClockKey, (rect, o): (Rect, Orientation), main: &TimeAxis) {
        let Some((clock, axis)) = self.own_axis(key, main) else { return };
        let width = crate::ruler::tick_width(painter, self.theme);
        let fit = eventfull_view::ruler::LabelFit::new(o, &width);
        let comb = eventfull_view::ruler::own_comb(&axis, clock, &fit);
        crate::ruler::paint_clock_comb(painter, rect, o, self.theme, &comb);
    }

    /// Draws one part of a lane in `rect`, its row: its body through the provider, its texts over it. A picture lane is
    /// tiled here, along `axis` or its group's own (TL-38).
    fn part(&mut self, painter: &Painter, part: &Part, rect: Rect, (o, axis): (Orientation, &TimeAxis)) {
        let track = part.track;
        let list = self.list;
        let body = match list.lanes.get(&track) {
            Some(LaneBody::Events(lane)) => Body::Events(lane),
            Some(LaneBody::Series(lane)) => Body::Series(lane),
            Some(LaneBody::Packets(lane)) => Body::Packets(lane),
            Some(LaneBody::Icons(lane)) => Body::Icons(lane),
            Some(LaneBody::Heatmap(lane)) => Body::Heatmap(lane),
            Some(LaneBody::Pictures(found)) => {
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
            Some(LaneBody::Clips(lane)) => return self.clips(painter, part, lane, rect, (o, axis)),
            Some(LaneBody::Failed(e)) => return failed(painter, self.theme, rect, e),
            Some(LaneBody::Empty) | None => return,
        };
        let clip = rect.intersect(painter.clip_rect());
        let focus = self.focus.filter(|(t, _)| *t == track).map(|(_, f)| f);
        let highlight = self
            .highlight
            .as_ref()
            .filter(|h| h.track == track.track && self.list.tracks.get(track).is_some_and(|f| f.run == h.run));
        let mut surface = Surface {
            track,
            rect,
            clip,
            orientation: o,
            body,
            layer: Layer { heat_map: self.heat_maps.get(&track).copied(), ..part.layer },
            focus,
            highlight,
            kept: self.kept,
        };
        if let Some(p) = self.provider.as_deref_mut() {
            // a series' zero line ends with the tape; an event's mark and its texts may reach past it (TL-311)
            if let (Body::Series(_), Some(ends)) = (&surface.body, &self.tape) {
                surface.clip = crate::tape::inside(clip, (rect, o), ends);
            }
            p.surface(self.theme, &surface);
            surface.clip = clip;
        }
        crate::surface::paint_texts_in(painter, self.theme, &surface, self.tape.as_ref());
        if let Some(LaneBody::Events(lane)) = list.lanes.get(&track)
            && let Some(head) = crate::events::fold_head(painter, (rect, o), self.theme, lane)
            && clip.intersects(head)
        {
            self.folds.push((track, head.intersect(clip)));
        }
    }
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

#[cfg(test)]
mod elide_tests {
    use super::elide;

    #[test]
    fn a_name_is_cut_with_an_ellipsis_to_its_room() {
        let font = egui::FontId::monospace(12.0);
        let mut shown = Vec::new();
        let mut h = egui_kittest::Harness::new_ui(|ui| {
            let painter = ui.painter().clone();
            let name = "head_motion[producer=production]";
            let whole = painter.layout_no_wrap(name.to_owned(), font.clone(), egui::Color32::WHITE).size().x;
            shown.clear();
            shown.push(elide(&painter, name, &font, whole));
            shown.push(elide(&painter, name, &font, whole / 2.0));
            shown.push(elide(&painter, name, &font, 0.5));
        });
        h.run();
        drop(h);
        assert_eq!(shown.first().map(String::as_str), Some("head_motion[producer=production]"));
        let cut = shown.get(1).expect("cut");
        assert!(cut.ends_with('…') && cut.len() < 30 && cut.starts_with("head_"), "{cut}");
        assert_eq!(shown.get(2).map(String::as_str), Some(""), "no room: nothing");
    }
}
