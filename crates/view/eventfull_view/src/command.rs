//! View commands by stable id with typed arguments (IX-12): what a palette lists, a key binds, a script runs.

use core::fmt;

use eventfull_core::{ItemRef, TrackId};
use eventfull_time::{Moment, Tick, TickSpan};

use crate::colour::LaneColour;
use crate::filter::NoMatch;
use crate::icons::LaneForm;
use crate::input::{WIDGET, default_chord};
use crate::lanes::TrackInfo;
use crate::layout::{GroupKeyOwned, LayoutOwned};
use crate::moments::MomentSpan;
use crate::numbers::LaneNumbers;
use crate::overlay::OverlayStyle;
use crate::selection::Selection;
use crate::series::{AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth};
use crate::snap::CursorSnap;
use crate::state::ViewState;
use crate::stretches::EdgesOf;
use crate::window::WindowError;

/// The kind of one argument of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// A tick of the view's reference clock.
    Tick,
    /// A track by identity.
    Track,
    /// Free text.
    Text,
    /// On or off.
    Bool,
    /// A group key.
    Group,
    /// A debug overlay style.
    OverlayStyle,
    /// A lane's significant digits (TL-45).
    Digits,
    /// Where a series lane counts its digits (TL-45).
    DigitsFrom,
    /// What a series lane writes at the cursor between two samples (TRK-2).
    CursorReadout,
    /// Where the pointer puts the cursor (TL-156).
    CursorSnap,
    /// How wide a lane writes its numbers (TL-157).
    NumberWidth,
    /// A lane's colour: a palette entry or a colour of its own (TL-161).
    LaneColour,
    /// How a lane draws its track: as its kind draws it, or as icons (TL-162).
    LaneForm,
    /// How a series lane draws its channels: overlaid or a lane each (TL-292).
    Channels,
    /// Whether a series lane's value range follows the window (TL-308).
    AutoRange,
    /// How the numbers in a track's items are drawn (TRK-9).
    LaneNumbers,
}

/// One argument value, as a palette or a script passes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandArg {
    /// A tick of the view's reference clock.
    Tick(Tick),
    /// A track by identity.
    Track(TrackId),
    /// Free text.
    Text(String),
    /// On or off.
    Bool(bool),
    /// A group key.
    Group(GroupKeyOwned),
    /// A debug overlay style.
    OverlayStyle(OverlayStyle),
    /// A lane's significant digits (TL-45).
    Digits(Digits),
    /// Where a series lane counts its digits (TL-45).
    DigitsFrom(DigitsFrom),
    /// What a series lane writes at the cursor between two samples (TRK-2).
    CursorReadout(CursorReadout),
    /// Where the pointer puts the cursor (TL-156).
    CursorSnap(CursorSnap),
    /// How wide a lane writes its numbers (TL-157).
    NumberWidth(NumberWidth),
    /// A lane's colour: a palette entry or a colour of its own (TL-161).
    LaneColour(LaneColour),
    /// How a lane draws its track: as its kind draws it, or as icons (TL-162).
    LaneForm(LaneForm),
    /// How a series lane draws its channels: overlaid or a lane each (TL-292).
    Channels(Channels),
    /// Whether a series lane's value range follows the window (TL-308).
    AutoRange(AutoRange),
    /// How the numbers in a track's items are drawn (TRK-9).
    LaneNumbers(LaneNumbers),
}

/// A command as a palette lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    /// Stable id: kept across versions, so key bindings and scripts keep working.
    pub id: &'static str,
    /// What a palette shows.
    pub title: &'static str,
    /// One sentence on what it does, for a palette's detail line and a key map's help.
    pub description: &'static str,
    /// The key it is bound to unless the host binds another, as `Ctrl+Shift+Z`: modifiers and a key name, joined by
    /// `+`. None leaves it unbound. The host owns the mapping from keys to commands (IX-11); this is its default.
    /// A command the widgets take themselves has its [WIDGET_KEYS](crate::WIDGET_KEYS) entry's: a tooltip or a menu
    /// names the chords of the host's [KeyBindings](crate::KeyBindings) instead, which follow a rebinding.
    pub key: Option<&'static str>,
    /// Argument names and kinds, in order.
    pub args: &'static [(&'static str, ArgKind)],
}

/// The one table of view commands: each line gives the variant, its arguments (none, one, or two after a `;`), its
/// stable id, title, description and default key, and [Command], [COMMANDS], [Command::id], [Command::args] and
/// [Command::from_id] are all made from it.
macro_rules! commands {
    ($(
        $(#[doc = $doc:literal])*
        $variant:ident $( ( $kind:ident : $ty:ty, $arg:literal $( ; $kind2:ident : $ty2:ty, $arg2:literal )? ) )?
            => $id:literal, $title:literal, $desc:literal, $key:expr;
    )*) => {
        /// One view command with its arguments.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Command {
            $( $(#[doc = $doc])* $variant $( ($ty $(, $ty2)?) )?, )*
        }

        /// Every view command, in palette order.
        pub const COMMANDS: &[CommandSpec] = &[
            $( CommandSpec {
                id: $id,
                title: $title,
                description: $desc,
                key: default_chord($id, $key),
                args: &[ $( ($arg, ArgKind::$kind) $(, ($arg2, ArgKind::$kind2))? )? ],
            }, )*
        ];

        impl Command {
            /// The stable id.
            pub fn id(&self) -> &'static str {
                match self {
                    $( Command::$variant { .. } => $id, )*
                }
            }

            /// The arguments, in the order of the command's [CommandSpec].
            pub fn args(&self) -> Vec<CommandArg> {
                match self {
                    $( commands!(@pattern $variant, [a, b] $(, $kind $(, $kind2)?)?) => commands!(@args [a, b] $(, $kind $(, $kind2)?)?), )*
                }
            }

            /// The command `id` with `args`.
            pub fn from_id(id: &str, args: Vec<CommandArg>) -> Result<Command, CommandError> {
                let mut args = args.into_iter();
                let cmd = match id {
                    $( $id => commands!(@build $variant, args $(, $kind $(, $kind2)?)?).ok_or(CommandError::Arguments { id: $id })?, )*
                    _ => return Err(CommandError::UnknownId(id.to_owned())),
                };
                Ok(cmd)
            }
        }
    };
    (@build $variant:ident, $args:ident) => {
        match $args.next() {
            None => Some(Command::$variant),
            Some(_) => None,
        }
    };
    (@build $variant:ident, $args:ident, $kind:ident) => {
        match ($args.next(), $args.next()) {
            (Some(CommandArg::$kind(v)), None) => Some(Command::$variant(v)),
            _ => None,
        }
    };
    (@build $variant:ident, $args:ident, $kind:ident, $kind2:ident) => {
        match ($args.next(), $args.next(), $args.next()) {
            (Some(CommandArg::$kind(v)), Some(CommandArg::$kind2(w)), None) => Some(Command::$variant(v, w)),
            _ => None,
        }
    };
    // a variant's pattern binding its arguments to the names given, so its arm's expression sees them
    (@pattern $variant:ident, [$a:ident, $b:ident]) => { Command::$variant };
    (@pattern $variant:ident, [$a:ident, $b:ident], $kind:ident) => { Command::$variant($a) };
    (@pattern $variant:ident, [$a:ident, $b:ident], $kind:ident, $kind2:ident) => { Command::$variant($a, $b) };
    (@args [$a:ident, $b:ident]) => { Vec::new() };
    (@args [$a:ident, $b:ident], $kind:ident) => { vec![CommandArg::$kind($a.clone())] };
    (@args [$a:ident, $b:ident], $kind:ident, $kind2:ident) => { vec![CommandArg::$kind($a.clone()), CommandArg::$kind2($b.clone())] };
}

commands! {
    /// Fits everything the view's tracks cover.
    FitAll => "view.fit_all", "Fit all", "Fits everything the view's tracks cover.", Some("Home");
    /// Fits the selected range and items.
    ZoomToSelection => "view.zoom_to_selection", "Zoom to selection", "Fits the selected range and the selected items.", Some("Z");
    /// Zooms in by one step about the middle.
    ZoomIn => "view.zoom_in", "Zoom in", "Zooms in by one step about the middle of the window.", Some("W");
    /// Zooms out by one step about the middle.
    ZoomOut => "view.zoom_out", "Zoom out", "Zooms out by one step about the middle of the window.", Some("S");
    /// Puts the cursor on a tick and centres the window there.
    GoTo(Tick: Tick, "tick") => "view.go_to", "Go to tick", "Puts the cursor on a tick and centres the window there.", None;
    /// Pins the view to its own range, or unpins it.
    PinView(Bool: bool, "pinned") => "view.pin", "Pin view to its own range", "Keeps the view on its own range while linked, or follows the shared one again.", None;
    /// Shows the viewer fullscreen, or back (IX-24).
    ViewerFullscreen => "view.viewer_fullscreen", "Viewer fullscreen", "Shows the viewer fullscreen, or puts it back in its place.", None;
    /// Selects the next item from the cursor.
    NextItem => "nav.next_item", "Next item", "Selects the next item after the cursor and brings it into view.", Some("N");
    /// Selects the previous item from the cursor.
    PreviousItem => "nav.previous_item", "Previous item", "Selects the previous item before the cursor and brings it into view.", Some("Shift+N");
    /// Selects the next item with an error after the cursor.
    NextError => "nav.next_error", "Next error", "Selects the next item with an error after the cursor and brings it into view.", Some("E");
    /// Selects the previous item with an error before the cursor.
    PreviousError => "nav.previous_error", "Previous error", "Selects the previous item with an error before the cursor and brings it into view.", Some("Shift+E");
    /// Goes to the next match of a lane's filter (TL-387).
    NextMatch => "nav.next_match", "Next match", "Puts the cursor on the next match of the lane's filter and brings it into view.", WIDGET;
    /// Goes to the previous match of a lane's filter (TL-387).
    PreviousMatch => "nav.previous_match", "Previous match", "Puts the cursor on the previous match of the lane's filter and brings it into view.", WIDGET;
    /// Clears the selection.
    ClearSelection => "select.clear", "Clear selection", "Clears the selected items and range.", WIDGET;
    /// Pins the card under the pointer, else the selected item's (TL-352).
    PinCard => "card.pin", "Pin card", "Keeps the card under the pointer open, or the selected item's when none is under it.", WIDGET;
    /// Closes the card pinned last (TL-352).
    CloseCard => "card.close", "Close pinned card", "Closes the card pinned last.", None;
    /// Brings the item of the card pinned last into view (TL-352).
    GoToCard => "card.go_to", "Go to pinned card's item", "Brings the item of the card pinned last into view, the cursor at its start.", None;
    /// Keeps the selected stretch of the tracks with a keep rule (TL-395).
    KeepSelection => "keep.selection", "Keep selection", "Keeps the selected stretch of every track recorded under a keep rule past the rule's window.", WIDGET;
    /// Keeps what the window of each keep rule holds now (TL-395).
    KeepJustHappened => "keep.just_happened", "Keep what just happened", "Keeps what the window of every keep rule holds now, on each track being recorded.", WIDGET;
    /// Pins every lane whose readable path, joined by `.`, contains the pattern; an empty pattern is refused.
    PinLanesMatching(Text: String, "pattern") => "lanes.pin_matching", "Pin lanes matching", "Keeps lanes whose path contains the pattern at the start of their lane group.", None;
    /// Unpins every lane.
    UnpinAllLanes => "lanes.unpin_all", "Unpin all lanes", "Releases every pinned lane.", None;
    /// Hides a track's lane.
    HideLane(Track: TrackId, "track") => "lanes.hide", "Hide lane", "Leaves a track's lane out until it is shown again.", None;
    /// Shows a hidden track's lane again.
    ShowLane(Track: TrackId, "track") => "lanes.show", "Show lane", "Brings a hidden track's lane back.", None;
    /// Hides a view lane (TL-202), the comment lane among them, by the id its host registered it under.
    HideView(Text: String, "view") => "lanes.hide_view", "Hide view lane", "Leaves a view lane, such as the comments, out until it is shown again.", None;
    /// Shows a hidden view lane again (TL-202).
    ShowView(Text: String, "view") => "lanes.show_view", "Show view lane", "Brings a hidden view lane, such as the comments, back.", None;
    /// Folds a group.
    Fold(Group: GroupKeyOwned, "group") => "lanes.fold", "Fold group", "Folds a group into one summary lane.", None;
    /// Unfolds a group.
    Unfold(Group: GroupKeyOwned, "group") => "lanes.unfold", "Unfold group", "Opens a folded group.", None;
    /// Undoes the last layout command (pin, hide, show, fold, overlay, digits, width, colour, snap); the view's window and reference stay.
    UndoLayout => "layout.undo", "Undo layout change", "Takes back the last change a layout command made: pinned, hidden and folded lanes, lane digits and the overlay.", Some("Ctrl+Z");
    /// Does again a layout command that was undone.
    RedoLayout => "layout.redo", "Redo layout change", "Does again the layout change that was taken back.", Some("Ctrl+Shift+Z");
    /// Plays from the cursor on over the gaps to the end of the run, or pauses while it does (IX-15): the second play button
    /// and Shift+Space.
    PlayPause => "transport.play_pause", "Play to the end of the run", "Plays from the cursor on through the gaps to the end of the run, past the end of a recording too; pauses while it does.", WIDGET;
    /// Pauses (IX-15).
    Pause => "transport.pause", "Pause", "Stops the playhead where it is.", WIDGET;
    /// Pauses and puts the playhead back where the last play began (TL-237).
    Stop => "transport.stop", "Stop", "Pauses and puts the playhead back where the last play began.", WIDGET;
    /// Plays forward, one rung faster when already playing forward (IX-15).
    PlayForward => "transport.forward", "Play forward", "Plays forward in real time, or one rung faster (2, 4, 8 times) when already playing forward.", WIDGET;
    /// Plays backward, one rung faster when already playing backward (IX-15).
    PlayReverse => "transport.reverse", "Play backward", "Plays backward in real time, or one rung faster (2, 4, 8 times) when already playing backward.", WIDGET;
    /// Plays one step slower the same way, below real time too (TL-397).
    PlaySlower => "transport.slower", "Play slower", "Plays one step slower the same way; below real time at 1/2, 1/5, 1/10 and on, down to 1 ns of data per second.", WIDGET;
    /// Plays the selection's range again and again, or stops a loop play (TL-212).
    LoopSelection => "transport.loop", "Loop the selection", "Plays the selected range from its start to its end again and again, or stops the loop.", WIDGET;
    /// Plays to the end of the recorded stretch under the playhead, or of the next one, or pauses what plays (TL-359): the
    /// first play button and Space.
    PlayStretch => "transport.play_stretch", "Play to the end of a recording", "Plays to the end of the recorded stretch under the playhead, or of the next one, and pauses there; pauses while anything plays.", WIDGET;
    /// Puts the playhead at the nearest start or end of a recorded stretch before it (TL-359).
    PreviousEdge => "transport.previous_edge", "Back to a recording's start or end", "Puts the playhead at the nearest start or end of a recorded stretch before it; before the first one, at the start.", WIDGET;
    /// Puts the playhead at the nearest start or end of a recorded stretch after it (TL-359).
    NextEdge => "transport.next_edge", "Forward to a recording's start or end", "Puts the playhead at the nearest start or end of a recorded stretch after it.", WIDGET;
    /// Puts the playhead at the nearest start or end of any one lane's recording before it (TL-359).
    PreviousLaneEdge => "transport.previous_lane_edge", "Back to a start or end on any lane", "Puts the playhead at the nearest place before it where the recording of any one lane starts or ends; before the first one, at the start.", WIDGET;
    /// Puts the playhead at the nearest start or end of any one lane's recording after it (TL-359).
    NextLaneEdge => "transport.next_lane_edge", "Forward to a start or end on any lane", "Puts the playhead at the nearest place after it where the recording of any one lane starts or ends.", WIDGET;
    /// Turns follow on, taking the view again, or off (IX-15).
    FollowPlayhead(Bool: bool, "on") => "transport.follow", "Follow playhead", "Keeps the playhead in view while playing, or leaves the window where it is.", None;
    /// Draws the debug overlay over the lanes, or stops (TL-68): its parts as the layout keeps them.
    DebugOverlay(Bool: bool, "on") => "view.debug_overlay", "Debug overlay", "Draws the debug overlay over the lanes, or stops.", None;
    /// Sets the debug overlay's style (TL-76): facts, layout or memory; its parts as the layout keeps them.
    DebugOverlayStyle(OverlayStyle: OverlayStyle, "style") => "view.debug_overlay_style", "Debug overlay style", "Picks what the debug overlay shows: facts, layout or memory.", None;
    /// Sets how many significant digits a track's lane writes its values with (TL-45).
    SetLaneDigits(Track: TrackId, "track"; Digits: Digits, "digits") => "lanes.set_digits", "Set lane digits", "Sets how many significant digits a track's lane writes its values with, its cursor one more.", None;
    /// Puts a track's lane back to the default significant digits (TL-45).
    DefaultLaneDigits(Track: TrackId, "track") => "lanes.default_digits", "Default lane digits", "Puts a track's lane back to the default significant digits.", None;
    /// Sets where a track's series lane counts its digits: over its range's span or at its larger bound (TL-45).
    SetLaneDigitsFrom(Track: TrackId, "track"; DigitsFrom: DigitsFrom, "from") => "lanes.digits_from", "Count lane digits over", "Counts a series lane's digits over its range's span, or at its larger bound.", None;
    /// Sets what a track's series lane writes at the cursor between two samples (TRK-2).
    SetLaneReadout(Track: TrackId, "track"; CursorReadout: CursorReadout, "readout") => "lanes.cursor_readout", "Lane cursor readout", "Writes the last sample, the line between the two, or both where the cursor lies between two samples.", None;
    /// Sets what fills the integer digits a track's series lane does not use: figure spaces or zeros (TL-157).
    SetLaneWidth(Track: TrackId, "track"; NumberWidth: NumberWidth, "width") => "lanes.number_width", "Lane number width", "Fills the integer digits a series lane's number does not use with spaces or zeros.", None;
    /// Sets the colour of a track's lane: a palette entry or a colour of its own (TL-161).
    SetLaneColour(Track: TrackId, "track"; LaneColour: LaneColour, "colour") => "lanes.set_colour", "Set lane colour", "Draws a track's lane in a palette entry or in a colour of its own, over the hue the view picked.", None;
    /// Puts a track's lane back to the hue the view picks: its producer's hint, else its name's (TL-161).
    DefaultLaneColour(Track: TrackId, "track") => "lanes.default_colour", "Default lane colour", "Puts a track's lane back to the hue the view picks, by its producer's hint or its name.", None;
    /// Draws a track's lane as its kind draws it, or as icons of its value at regular times (TL-162).
    SetLaneForm(Track: TrackId, "track"; LaneForm: LaneForm, "form") => "lanes.form", "Lane form", "Draws a series or state track's lane as its kind draws it, or as icons of its value at regular times.", None;
    /// Draws a track's series lane with its channels overlaid, a lane each, or as the view picks (TL-292).
    SetLaneChannels(Track: TrackId, "track"; Channels: Channels, "channels") => "lanes.channels", "Lane channels", "Draws a series lane's channels overlaid on one scale, in a lane each, or as the view picks by their count.", None;
    /// Sets whether a track's series lane ranges its values by the samples in the window (TL-308).
    SetLaneAutoRange(Track: TrackId, "track"; AutoRange: AutoRange, "range") => "lanes.auto_range", "Lane value range", "Ranges a series lane's values by the whole track, or by the samples in the window: their min and max, or round values.", None;
    /// Keeps zero in the middle of a track's series lane, or gives each side the room it needs (TL-308).
    SetLaneSymmetric(Track: TrackId, "track"; Bool: bool, "on") => "lanes.symmetric", "Symmetric value range", "Keeps zero in the middle of a series lane so negative and positive values take the same scale, or gives each side the room it needs.", None;
    /// Keeps zero in the value range of a track's series lane, wherever its values lie.
    SetLaneWithZero(Track: TrackId, "track"; Bool: bool, "on") => "lanes.with_zero", "Zero in value range", "Takes zero into a series lane's value range wherever its values lie, or gives the values the whole lane.", None;
    /// Sets whether the numbers in a track's items draw as graphs (TRK-9).
    SetLaneNumbers(Track: TrackId, "track"; LaneNumbers: LaneNumbers, "numbers") => "lanes.numbers", "Lane numbers", "Draws the numbers in a track's items as a graph each, with the items beside them or alone, or the items as they are.", None;
    /// Takes the numbers that only count a track's items into its graphs, or leaves them out (TRK-9).
    SetLaneCounters(Track: TrackId, "track"; Bool: bool, "on") => "lanes.counters", "Counters as graphs", "Draws a graph also for each number that only counts a track's items, an index or a sequence number, or leaves those out.", None;
    /// Turns a track's sync lock on or off: whether a ripple on an edit track moves its clips too (TL-165).
    SetLaneSyncLock(Track: TrackId, "track"; Bool: bool, "on") => "lanes.sync_lock", "Sync lock", "Moves a lane's clips with a ripple on another edit track so they stay in sync, or keeps them in place.", None;
    /// Sets where the pointer puts the cursor: on any tick, a track's samples or a period's multiples (TL-156).
    SetCursorSnap(CursorSnap: CursorSnap, "snap") => "view.cursor_snap", "Cursor snap", "Puts the cursor where the pointer is, on the nearest sample of a track, or on the nearest multiple of a period.", None;
}

/// Which way to step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Toward later time.
    Forward,
    /// Toward earlier time.
    Backward,
}

/// The tick a step in `dir` from `m` counts from in whole ticks: the one it leaves behind.
fn tick_from(m: Moment, dir: Direction) -> Tick {
    match dir {
        Direction::Forward => m.floor(),
        Direction::Backward => m.ceil().unwrap_or(Tick(i64::MAX)),
    }
}

/// What a command needs to know of the data behind the view, all on the view's reference clock.
pub trait CommandEnv {
    /// The span every shown track covers.
    fn extent(&self) -> Option<TickSpan>;
    /// The span of `item`.
    fn span_of(&self, item: &ItemRef) -> Option<TickSpan>;
    /// The nearest item from `from` in `dir`, skipping `current`, with its span.
    fn step(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)>;
    /// The nearest item with an error from `from` in `dir`, skipping `current`, with its span.
    fn step_error(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)>;
    /// The nearest match from `from` in `dir` of the filter of the lane the host means, its item where the lane shows
    /// items: [Timeline::step_match](../eventfull_timeline/struct.Timeline.html#method.step_match) finds it. A host without
    /// filters leaves it out.
    ///
    /// # Errors
    ///
    /// Why the step goes nowhere.
    fn step_match(&self, from: Tick, dir: Direction) -> Result<(Option<ItemRef>, Tick), NoMatch> {
        let _ = (from, dir);
        Err(NoMatch::NoFilter)
    }
    /// As [Self::step], by exact places (TL-396): a host whose items lie between two ticks of the view's clock gives each
    /// as a stop of its own here.
    ///
    /// By default [Self::step], from the tick at or below `from` going forward and from the one at or above it going back.
    fn step_moment(&self, from: Moment, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, MomentSpan)> {
        self.step(tick_from(from, dir), dir, current).map(|(item, span)| (item, span.into()))
    }
    /// As [Self::step_error], by exact places; by default [Self::step_error] as [Self::step_moment] asks [Self::step].
    fn step_error_moment(&self, from: Moment, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, MomentSpan)> {
        self.step_error(tick_from(from, dir), dir, current).map(|(item, span)| (item, span.into()))
    }
    /// As [Self::step_match], by exact places; by default [Self::step_match] as [Self::step_moment] asks [Self::step].
    ///
    /// # Errors
    ///
    /// Why the step goes nowhere.
    fn step_match_moment(&self, from: Moment, dir: Direction) -> Result<(Option<ItemRef>, Moment), NoMatch> {
        self.step_match(tick_from(from, dir), dir).map(|(item, at)| (item, Moment::at(at)))
    }
    /// The tracks the view shows.
    fn tracks(&self) -> &[TrackInfo];
}

/// What a command asks of a view's cards, which its timeline does in its next frame (TL-352).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAct {
    /// Pins the card under the pointer, else the selected item's.
    Pin,
    /// Closes the card pinned last.
    CloseLast,
    /// Brings the item of the card pinned last into view.
    GoToLast,
}

/// Card commands kept for a timeline that shows no frame meanwhile; the oldest go first.
pub const CARD_ACTS_MAX: usize = 16;

/// What a command asks to keep by hand of the tracks with a keep rule, which the view's timeline does in its next frame
/// (TL-395).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAct {
    /// The selected stretch.
    Selection,
    /// What the window of each rule holds now.
    JustHappened,
}

/// Why a command did nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum CommandError {
    /// No command has this id.
    UnknownId(String),
    /// The arguments do not match the command's [CommandSpec].
    Arguments {
        /// The command's id.
        id: &'static str,
    },
    /// Nothing to fit: no data.
    NoExtent,
    /// Nothing selected to zoom to.
    NoSelection,
    /// No item that way.
    NoItem,
    /// No item with an error that way.
    NoError,
    /// No match that way, or no filter.
    NoMatch(NoMatch),
    /// No layout change to undo.
    NothingToUndo,
    /// No undone layout change to do again.
    NothingToRedo,
    /// An empty pattern, which every lane would match.
    EmptyPattern,
    /// The view refused the window the command asked for.
    Window(WindowError),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownId(id) => write!(f, "no command {id}"),
            Self::Arguments { id } => write!(f, "wrong arguments for {id}"),
            Self::NoExtent => write!(f, "no data to fit"),
            Self::NoSelection => write!(f, "nothing selected"),
            Self::NoItem => write!(f, "no item that way"),
            Self::NoError => write!(f, "no error that way"),
            Self::NoMatch(why) => write!(f, "{why}"),
            Self::NothingToUndo => write!(f, "no layout change to undo"),
            Self::NothingToRedo => write!(f, "no layout change to do again"),
            Self::EmptyPattern => write!(f, "an empty pattern matches every lane"),
            Self::Window(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Window(e) => Some(e),
            Self::NoMatch(why) => Some(why),
            _ => None,
        }
    }
}

impl From<WindowError> for CommandError {
    fn from(e: WindowError) -> Self {
        Self::Window(e)
    }
}

/// Layout changes a person can take back: the layout as it was before each layout command that changed it.
///
/// Only the layout commands are in it (pin, hide, show, fold, overlay, digits); moving the window or the selection is not.
/// A new change drops what was undone. [apply] records into it and runs [Command::UndoLayout] and
/// [Command::RedoLayout] from it. Undoing puts back lanes, groups, folds and the overlay; the layout's reference
/// clock and saved window are the view's and stay as they are.
#[derive(Debug, Clone, Default)]
pub struct CommandHistory {
    undo: Vec<LayoutOwned>,
    redo: Vec<LayoutOwned>,
}

/// Layout changes kept; the oldest go first.
pub const HISTORY_MAX: usize = 100;

impl CommandHistory {
    /// An empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a layout change can be taken back.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether an undone layout change can be done again.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn record(&mut self, before: LayoutOwned) {
        if self.undo.len() == HISTORY_MAX {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }
}

/// `to`'s lanes, groups, folds and overlay put on `layout`, whose reference and window stay.
fn restore(layout: &mut LayoutOwned, mut to: LayoutOwned) -> LayoutOwned {
    to.reference = layout.reference.clone();
    to.window = layout.window;
    std::mem::replace(layout, to)
}

/// Runs `cmd` on a view and its layout; a layout command that changes the layout is recorded in `history`.
pub fn apply(
    cmd: &Command,
    view: &mut ViewState,
    layout: &mut LayoutOwned,
    history: &mut CommandHistory,
    env: &dyn CommandEnv,
) -> Result<(), CommandError> {
    match cmd {
        Command::UndoLayout => {
            let to = history.undo.pop().ok_or(CommandError::NothingToUndo)?;
            let was = restore(layout, to);
            history.redo.push(was);
            return Ok(());
        }
        Command::RedoLayout => {
            let to = history.redo.pop().ok_or(CommandError::NothingToRedo)?;
            let was = restore(layout, to);
            history.undo.push(was);
            return Ok(());
        }
        _ => {}
    }
    let before = layout.clone();
    run(cmd, view, layout, env)?;
    if *layout != before {
        history.record(before);
    }
    Ok(())
}

fn run(cmd: &Command, view: &mut ViewState, layout: &mut LayoutOwned, env: &dyn CommandEnv) -> Result<(), CommandError> {
    match cmd {
        Command::FitAll => view.fit(env.extent().ok_or(CommandError::NoExtent)?)?,
        Command::ZoomToSelection => view.fit(selection_span(view.selection(), env).ok_or(CommandError::NoSelection)?)?,
        Command::ZoomIn => view.zoom(view.settings().zoom_step())?,
        Command::ZoomOut => view.zoom(1.0 / view.settings().zoom_step())?,
        Command::GoTo(t) => view.go_to(*t)?,
        Command::PinView(p) => view.set_pinned(*p),
        Command::ViewerFullscreen => view.set_viewer_fullscreen(!view.viewer_fullscreen()),
        Command::NextItem => step(view, Direction::Forward, CommandError::NoItem, |a, b, c| env.step_moment(a, b, c))?,
        Command::PreviousItem => step(view, Direction::Backward, CommandError::NoItem, |a, b, c| env.step_moment(a, b, c))?,
        Command::NextError => step(view, Direction::Forward, CommandError::NoError, |a, b, c| env.step_error_moment(a, b, c))?,
        Command::PreviousError => step(view, Direction::Backward, CommandError::NoError, |a, b, c| env.step_error_moment(a, b, c))?,
        Command::NextMatch => step_match(view, Direction::Forward, env)?,
        Command::PreviousMatch => step_match(view, Direction::Backward, env)?,
        Command::ClearSelection => view.select(Selection::default()),
        Command::PinCard => view.ask_card(CardAct::Pin),
        Command::CloseCard => view.ask_card(CardAct::CloseLast),
        Command::GoToCard => view.ask_card(CardAct::GoToLast),
        Command::KeepSelection => view.ask_keep(KeepAct::Selection),
        Command::KeepJustHappened => view.ask_keep(KeepAct::JustHappened),
        Command::PinLanesMatching(pattern) => {
            if pattern.is_empty() {
                return Err(CommandError::EmptyPattern);
            }
            for t in env.tracks().iter().filter(|t| t.path.join(".").contains(pattern.as_str())) {
                layout.lane_mut(t.id).pinned = true;
            }
        }
        Command::UnpinAllLanes => layout.lanes.iter_mut().for_each(|l| l.pinned = false),
        Command::HideLane(t) => layout.lane_mut(*t).hidden = true,
        Command::ShowLane(t) => layout.lane_mut(*t).hidden = false,
        Command::HideView(id) => layout.view_mut(id).hidden = true,
        Command::ShowView(id) => layout.view_mut(id).hidden = false,
        Command::DebugOverlay(on) => layout.overlay.on = *on,
        Command::DebugOverlayStyle(s) => layout.overlay.style = *s,
        Command::SetLaneDigits(t, d) => layout.lane_mut(*t).set_digits(Some(*d)),
        Command::DefaultLaneDigits(t) => layout.lane_mut(*t).set_digits(None),
        Command::SetLaneDigitsFrom(t, from) => layout.lane_mut(*t).digits_from = *from,
        Command::SetLaneReadout(t, r) => layout.lane_mut(*t).cursor_readout = *r,
        Command::SetCursorSnap(snap) => layout.cursor_snap = *snap,
        Command::SetLaneWidth(t, w) => layout.lane_mut(*t).width = *w,
        Command::SetLaneColour(t, c) => layout.lane_mut(*t).colour = Some(*c),
        Command::DefaultLaneColour(t) => layout.lane_mut(*t).colour = None,
        Command::SetLaneForm(t, f) => layout.lane_mut(*t).form = *f,
        Command::SetLaneChannels(t, c) => layout.lane_mut(*t).channels = *c,
        Command::SetLaneAutoRange(t, r) => layout.lane_mut(*t).auto_range = *r,
        Command::SetLaneSymmetric(t, on) => layout.lane_mut(*t).symmetric = *on,
        Command::SetLaneWithZero(t, on) => layout.lane_mut(*t).with_zero = *on,
        Command::SetLaneNumbers(t, n) => layout.lane_mut(*t).numbers = *n,
        Command::SetLaneCounters(t, on) => layout.lane_mut(*t).counters = *on,
        Command::SetLaneSyncLock(t, on) => layout.lane_mut(*t).sync_off = !*on,
        Command::PlayPause => view.toggle_through(),
        Command::Pause => view.pause(),
        Command::Stop => {
            view.stop()?;
        }
        Command::PlayForward => view.transport_mut().forward(),
        Command::PlayReverse => view.transport_mut().reverse(),
        Command::PlaySlower => {
            view.transport_mut().slower();
        }
        Command::LoopSelection => {
            view.toggle_loop();
        }
        Command::PlayStretch => {
            view.toggle_play()?;
        }
        Command::PreviousEdge => {
            view.jump_stretch(false, EdgesOf::Together, env.extent())?;
        }
        Command::NextEdge => {
            view.jump_stretch(true, EdgesOf::Together, env.extent())?;
        }
        Command::PreviousLaneEdge => {
            view.jump_stretch(false, EdgesOf::AnyLane, env.extent())?;
        }
        Command::NextLaneEdge => {
            view.jump_stretch(true, EdgesOf::AnyLane, env.extent())?;
        }
        Command::FollowPlayhead(on) => view.set_following(*on)?,
        Command::Fold(g) => {
            layout.set_collapsed(g, true);
        }
        Command::Unfold(g) => {
            layout.set_collapsed(g, false);
        }
        Command::UndoLayout | Command::RedoLayout => unreachable!("run by apply from the history"),
    }
    Ok(())
}

/// Selects the item `find` gives from the cursor (else the window start) in `dir`, skipping the selected one.
fn step(
    view: &mut ViewState,
    dir: Direction,
    none: CommandError,
    find: impl FnOnce(Moment, Direction, Option<&ItemRef>) -> Option<(ItemRef, MomentSpan)>,
) -> Result<(), CommandError> {
    let current = match view.selection().items() {
        [one] => Some(*one),
        _ => None,
    };
    let from = match view.cursor_moment() {
        Some(m) => m,
        None => Moment::at(view.visible()?.start()),
    };
    let (item, span) = find(from, dir, current.as_ref()).ok_or(none)?;
    view.focus_moment(item, span)?;
    Ok(())
}

/// Goes to the match `env` finds from the cursor (else the window's middle) in `dir`: its item is selected, and the
/// cursor stands on its start.
fn step_match(view: &mut ViewState, dir: Direction, env: &dyn CommandEnv) -> Result<(), CommandError> {
    let (item, at) = env.step_match_moment(view.step_from_moment()?, dir).map_err(CommandError::NoMatch)?;
    let span = MomentSpan::instant(at);
    match item {
        Some(item) => view.focus_moment(item, span)?,
        None => view.reveal_moment(span)?,
    }
    Ok(())
}

/// The hull of the selected range and the spans of the selected items.
fn selection_span(sel: &Selection, env: &dyn CommandEnv) -> Option<TickSpan> {
    sel.items().iter().filter_map(|i| env.span_of(i)).chain(sel.range()).reduce(TickSpan::hull)
}
