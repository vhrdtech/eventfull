//! The view model of eventfull, without egui: what a timeline view shows and where, apart from how it is drawn.
//!
//! - [ViewState]: one view's reference clock, visible [Window], cursor, hover, selection and pinned flag, with pure
//!   pan, zoom, fit and focus, and pixel to tick conversion over a [Viewport].
//! - [ViewContext]: shared by several views and the host (API-1). Linked views follow it both ways; a pinned view
//!   keeps its own window but shares the cursor, hover and selection. A version counter tells a view it changed.
//! - [Layout]: the saved layout (API-2) as wire_weaver types: lanes by [TrackId](eventfull_core::TrackId), lane sizes, hidden and pinned
//!   lanes, groups, the depth limit, the reference clock and the zoom; [Layouts] holds named ones.
//! - [lanes]: the ordered lane list from track identities and a layout, in identity order, grouped by path prefix,
//!   with a lane group per clock that has no map path to the reference clock (TL-23).
//! - [arrange]: where a window's parts sit with time across or down (E7, E13): overview strip, ruler, marker column, lane
//!   heads and bodies, readout bar, the lanes scrolled across, hit testing and the wheel.
//! - [Command]: view commands by stable id with typed arguments (IX-12), listed in [COMMANDS] for a palette.
//! - [TimeAxis]: the window as pieces of true time and folded idle stretches, in points along the axis, with no
//!   direction: painters map along and across by [Orientation].
//! - [ruler]: the time ruler's layout (frame 12) in its three styles, and a second clock's comb.
//! - [events]: an event lane's layout (frame 2) from a store track's segments: the merge rule, errors in their own
//!   pass, instant diamonds, group glyphs and labels by fitting, its reads bounded by the lane's length.
//! - [series]: a series lane's layout (frame 4) from a store track's summaries and samples: min-max envelopes with a
//!   mean, lines with dots, restarts cut, a pill and a range per scale, lanes per channel, reads bounded by its length.
//! - [overlay]: the debug overlay over a lane (TL-68): chunk and piece boundaries, the levels that answered, the
//!   lane's reads and timings, unread, lost and damaged stretches, from the store's explain; off by default.
//! - [decode]: decoders keyed by item type (TL-90): an item's labels, colour category and tooltip lines, with a
//!   fallback by field name from the type's API bundle, else text, else hex.
//! - [colour]: a lane's colour (TL-161): a hue of the palette by its key, axes in red, green, blue, or a person's pick.
//! - [card]: a tooltip's and an info window's rows (TL-144): a title, groups under headings, units, colour swatches
//!   and size bars.
//! - [card_place]: where a tooltip's card lies (TL-55): under its lane beside the pointer's column.
//! - [lane_card]: what the card over a lane of values says (TL-350): the value under the pointer, a row per channel, the
//!   least, mean and most under a point zoomed out.
//! - [value_place]: where a lane's value stands while the pointer is on the ruler (TL-323): where the lane draws nothing.
//! - [packets]: a packet lane's layout (E14, frame v02): with time down, items as rows of decoded fields, rows nearer
//!   than a line merged into groups, errors on top, and the inspector card of a selected row.
//! - [Transport]: replay (IX-15, IX-22): play, pause, the J / K / L speed steps and follow, the playhead moved by a [PlayClock] or
//!   put by the host's player (IX-21).
//! - [frames]: video frames from the host (TL-38): the [FrameSource](frames::FrameSource) seam, YUV pictures, the
//!   picture lane of frames at zoom and the frame view at the cursor, with its zoom and pan (TL-168).
//! - [InputMap]: the host's one input mapping for all its views (IX-11, IX-23): which keys zoom, scroll or hurry the
//!   wheel, by [WheelPreset] or by hand, and the chords of the keys the widgets take themselves ([WIDGET_KEYS]).
//! - [jump]: the stops of each lane kind and where a step from the cursor goes (TL-27, TL-297), for its jump buttons.
//! - [filter]: a lane's filter (TL-387): which items or stretches of time match, as a worker judged them so far, and what
//!   a lane dims, counts and jumps to by it.
//! - [comments]: comment threads (MRK-5) read from the store, filtered, placed in rows on the commentary lane, one
//!   focused with its anchors lit on their lanes, jumps between threads and anchors, and the composer's draft posted
//!   through the [Editor](edit::Editor).
//! - [sources]: where a lane's layers come from (TL-204): the project of each, hidden or missing, and the lane head's
//!   badge in forms from longest to shortest.
//! - [snap]: where the pointer puts the cursor (TL-156): on any tick, a track's samples or a period's multiples.
//! - [known_types]: the types a program knows by itself, for those a file only names (TL-358).
//! - [inspect]: what the inspector of a track shows (TL-328): its item type as a tree and as the file keeps it.
//! - [EditIntent]: an edit a person makes in a view, turned into an `eventfull_core` [Entry](eventfull_core::Entry).
//! - [icons]: icon lanes (TL-162): a track's value as small icons at regular times, drawn by a renderer an app
//!   registers by track label or type, or a default (an angle, a point or pose, bits, a state, a gauge).
//! - [xy]: the XY view's model (TL-150): a path from x and y series with its heading, drawn at any zoom from a hierarchy
//!   of boxes, the sample under the pointer, and world to screen.
//! - [table]: the instance table's model (AX-1): one row per event of an events track, its duration, the gap to the
//!   one before and each field its decoder gives as a column, sorted by any column.
//!
//! The saved layout is on wire_weaver's wire version [VERSION], the line its `Cargo.toml` declares: it changes only as
//! wire_weaver's evolution rules allow, which `just lint` checks against the snapshots saved in `api_snapshots/`.
//! [SOURCE_BUNDLE] is the layout types' API bundle, made from the source when the crate compiles, and [SOURCE_API_HASH]
//! its hash: a layout file can carry both, so a reader knows which layout it holds.

#![warn(missing_docs)]

pub mod absence;
pub mod alone;
pub mod amount;
pub mod arrange;
pub mod away;
mod axis;
mod axis_move;
pub mod card;
pub mod card_place;
pub mod clips;
pub mod colour;
mod command;
pub mod comments;
mod context;
pub mod decode;
mod digits;
mod dropped;
pub mod edit;
pub mod events;
mod exact;
pub mod filter;
pub mod frames;
mod glide;
pub mod heatmap;
pub mod histogram;
pub mod holes;
pub mod icons;
mod input;
pub mod inspect;
mod intent;
pub mod jump;
/// What a keep rule does to a lane: its window's edge, its kept stretches, its sign and how to keep by hand (CORE-277).
pub mod keep;
pub mod known_types;
pub mod lane_card;
mod lane_map;
mod lane_motion;
pub mod lanes;
mod late;
mod layout;
pub mod lineage;
pub mod no_data;
pub mod numbers;
pub mod overlay;
pub mod packets;
pub mod reorder;
pub mod ruler;
mod running;
mod selection;
pub mod series;
pub mod shape;
pub mod snap;
pub mod sources;
mod spans;
mod state;
pub mod status;
mod stretches;
mod sweep;
pub mod table;
pub mod tape;
mod texts;
mod through;
pub mod time_text;
mod transport;
pub mod unrecorded;
pub mod value_place;
mod width;
mod window;
pub mod xy;

/// Wire version of the saved layout's types, read from `[package.metadata.wire_weaver]` in its `Cargo.toml` when it compiles.
pub const VERSION: eventfull_core::WireVersion = ww_api::wire_version!();

// SOURCE_BUNDLE, the saved layout's API bundle made from the source as `ww api save` reads it, with every other
// crate's definition in-line, and SOURCE_API_HASH, its ApiHash. Taken from the source, not from the saved snapshot,
// so a build between two releases names the layout it writes; tests/it/evolution.rs checks both against the source.
ww_api::source_bundle!();

pub use axis::{
    FOLD_ALONG_PX, FOLD_MIN_PX, FOLD_RAMP_PX, FOLD_SHARE_MAX, FOLD_STRETCH_MAX, Fold, FoldOptions, IdleMode, Orientation, Piece, TimeAxis,
};
pub use axis_move::AxisMove;
pub use command::{
    ArgKind, CARD_ACTS_MAX, COMMANDS, CardAct, Command, CommandArg, CommandEnv, CommandError, CommandHistory, CommandSpec, Direction,
    HISTORY_MAX, KeepAct, apply,
};
pub use context::{Highlight, Hover, Shared, Skim, ViewContext, ViewId, ViewLink};
pub use digits::group_digits;
pub use dropped::DroppedMark;
pub use exact::civil_from_days;
pub use glide::smoothstep;
pub use input::{
    CHORDS_PER_KEY_MAX, COMMENT_KEYS, GestureKey, GestureKeys, GestureKeysError, InputMap, KeyBindError, KeyBindings, KeyContext,
    LANE_KEYS, StripKeys, StripKeysError, TRANSPORT_KEYS, VALUE_AXIS_KEYS, WIDGET_KEYS, WheelGesture, WheelKey, WheelKeys, WheelKeysError,
    WheelPreset, WidgetKey, widget_key,
};
pub use intent::{EditIntent, EntryStamp, IntentError, ItemChange, ItemVersion, typed};
pub use lane_map::LaneMap;
pub use lane_motion::LaneMotion;
pub use late::LateLeft;
pub use layout::{
    ClockMatch, ClockRef, ClockRefOwned, DEPTH_DEFAULT, FOLDED_PX_DEFAULT, FOLDED_PX_LIMITS, GroupDef, GroupDefOwned, GroupKey,
    GroupKeyOwned, LaneDef, LanePlace, LanePlaceOwned, LayerRef, Layout, LayoutOwned, Layouts, LayoutsOwned, NEST_DEFAULT, OverlayDef,
    OverlayDefOwned, PathGroup, PathGroupOwned, ROWS_SHOWN_DEFAULT, SavedWindow, ViewDef, ViewDefOwned,
};
pub use running::{Playhead, RunningPlay};
pub use selection::{SELECTION_ITEMS_MAX, Selection, SelectionError, items_in, span_of};
pub use spans::{NO_SPANS, Spans};
pub use state::{LinkError, ViewState, ZOOM_HOLD_PX};
pub use stretches::{EdgesOf, LaneEdges};
pub use sweep::{SWEEP_GAP, Sweep, SweepPart};
pub use texts::{Text, TextList, Texts};
pub use through::OffMap;
pub use time_text::HeldExtent;
pub use transport::{
    CursorBy, FOLLOW_PAGE_LEAD, FOLLOW_PLACE_DEFAULT, Follow, FollowStyle, ManualPlayClock, PlayClock, PlaySource, SPEED_LIMIT,
    SPEED_TOP_DEFAULT, Speed, SystemPlayClock, TopSpeedError, Transport,
};
pub use width::{VIEW_WIDTHS, ViewWidth};
pub use window::{
    FIT_MARGIN_DEFAULT, FIT_MARGIN_MAX, IDLE_MIN_DEFAULT, SPAN_MIN_DEFAULT, SettingsError, ViewSettings, Viewport, Window, WindowError,
    ZOOM_STEP_DEFAULT,
};
