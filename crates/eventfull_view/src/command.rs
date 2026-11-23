//! View commands by stable id with typed arguments (IX-12): what a palette lists, a key binds, a script runs.

use core::fmt;

use eventfull_core::{ItemRef, TrackId};
use eventfull_time::{Tick, TickSpan};

use crate::lanes::TrackInfo;
use crate::layout::{GroupKeyOwned, LayoutOwned};
use crate::overlay::OverlayStyle;
use crate::state::{Selection, ViewState};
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
}

/// A command as a palette lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    /// Stable id: kept across versions, so key bindings and scripts keep working.
    pub id: &'static str,
    /// What a palette shows.
    pub title: &'static str,
    /// Argument names and kinds, in order.
    pub args: &'static [(&'static str, ArgKind)],
}

/// The one table of view commands: each line gives the variant, its argument, its stable id and its title, and
/// [Command], [COMMANDS], [Command::id], [Command::args] and [Command::from_id] are all made from it.
macro_rules! commands {
    ($(
        $(#[doc = $doc:literal])*
        $variant:ident $( ( $kind:ident : $ty:ty, $arg:literal ) )? => $id:literal, $title:literal;
    )*) => {
        /// One view command with its arguments.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Command {
            $( $(#[doc = $doc])* $variant $( ($ty) )?, )*
        }

        /// Every view command, in palette order.
        pub const COMMANDS: &[CommandSpec] = &[
            $( CommandSpec { id: $id, title: $title, args: &[ $( ($arg, ArgKind::$kind) )? ] }, )*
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
                    $( $( Command::$variant(v) => vec![CommandArg::$kind(v.clone())], )? )*
                    _ => Vec::new(),
                }
            }

            /// The command `id` with `args`.
            pub fn from_id(id: &str, args: Vec<CommandArg>) -> Result<Command, CommandError> {
                let mut args = args.into_iter();
                let cmd = match id {
                    $( $id => commands!(@build $variant, args $(, $kind)?).ok_or(CommandError::Arguments { id: $id })?, )*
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
}

commands! {
    /// Fits everything the view's tracks cover.
    FitAll => "view.fit_all", "Fit all";
    /// Fits the selected range and items.
    ZoomToSelection => "view.zoom_to_selection", "Zoom to selection";
    /// Zooms in by one step about the middle.
    ZoomIn => "view.zoom_in", "Zoom in";
    /// Zooms out by one step about the middle.
    ZoomOut => "view.zoom_out", "Zoom out";
    /// Puts the cursor on a tick and centres the window there.
    GoTo(Tick: Tick, "tick") => "view.go_to", "Go to tick";
    /// Pins the view to its own range, or unpins it.
    PinView(Bool: bool, "pinned") => "view.pin", "Pin view to its own range";
    /// Selects the next item from the cursor.
    NextItem => "nav.next_item", "Next item";
    /// Selects the previous item from the cursor.
    PreviousItem => "nav.previous_item", "Previous item";
    /// Clears the selection.
    ClearSelection => "select.clear", "Clear selection";
    /// Pins every lane whose readable path, joined by `.`, contains the pattern; an empty pattern is refused.
    PinLanesMatching(Text: String, "pattern") => "lanes.pin_matching", "Pin lanes matching";
    /// Unpins every lane.
    UnpinAllLanes => "lanes.unpin_all", "Unpin all lanes";
    /// Hides a track's lane.
    HideLane(Track: TrackId, "track") => "lanes.hide", "Hide lane";
    /// Shows a hidden track's lane again.
    ShowLane(Track: TrackId, "track") => "lanes.show", "Show lane";
    /// Folds a group.
    Fold(Group: GroupKeyOwned, "group") => "lanes.fold", "Fold group";
    /// Unfolds a group.
    Unfold(Group: GroupKeyOwned, "group") => "lanes.unfold", "Unfold group";
    /// Draws the debug overlay over the lanes, or stops (TL-68): its parts as the layout keeps them.
    DebugOverlay(Bool: bool, "on") => "view.debug_overlay", "Debug overlay";
    /// Sets the debug overlay's style (TL-76): facts, layout or memory; its parts as the layout keeps them.
    DebugOverlayStyle(OverlayStyle: OverlayStyle, "style") => "view.debug_overlay_style", "Debug overlay style";
}

/// Which way to step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Toward later time.
    Forward,
    /// Toward earlier time.
    Backward,
}

/// What a command needs to know of the data behind the view, all on the view's reference clock.
pub trait CommandEnv {
    /// The span every shown track covers.
    fn extent(&self) -> Option<TickSpan>;
    /// The span of `item`.
    fn span_of(&self, item: &ItemRef) -> Option<TickSpan>;
    /// The nearest item from `from` in `dir`, skipping `current`, with its span.
    fn step(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)>;
    /// The tracks the view shows.
    fn tracks(&self) -> &[TrackInfo];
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
            Self::EmptyPattern => write!(f, "an empty pattern matches every lane"),
            Self::Window(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Window(e) => Some(e),
            _ => None,
        }
    }
}

impl From<WindowError> for CommandError {
    fn from(e: WindowError) -> Self {
        Self::Window(e)
    }
}

/// Runs `cmd` on a view and its layout.
pub fn apply(cmd: &Command, view: &mut ViewState, layout: &mut LayoutOwned, env: &dyn CommandEnv) -> Result<(), CommandError> {
    match cmd {
        Command::FitAll => view.fit(env.extent().ok_or(CommandError::NoExtent)?)?,
        Command::ZoomToSelection => view.fit(selection_span(view.selection(), env).ok_or(CommandError::NoSelection)?)?,
        Command::ZoomIn => view.zoom(view.settings().zoom_step())?,
        Command::ZoomOut => view.zoom(1.0 / view.settings().zoom_step())?,
        Command::GoTo(t) => view.go_to(*t)?,
        Command::PinView(p) => view.set_pinned(*p),
        Command::NextItem | Command::PreviousItem => {
            let dir = if *cmd == Command::NextItem {
                Direction::Forward
            } else {
                Direction::Backward
            };
            let current = match view.selection().items() {
                [one] => Some(*one),
                _ => None,
            };
            let from = match view.cursor() {
                Some(t) => t,
                None => view.visible()?.start(),
            };
            let (item, span) = env.step(from, dir, current.as_ref()).ok_or(CommandError::NoItem)?;
            view.focus(item, span)?;
        }
        Command::ClearSelection => view.select(Selection::default()),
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
        Command::DebugOverlay(on) => layout.overlay.on = *on,
        Command::DebugOverlayStyle(s) => layout.overlay.style = *s,
        Command::Fold(g) => {
            layout.set_collapsed(g, true);
        }
        Command::Unfold(g) => {
            layout.set_collapsed(g, false);
        }
    }
    Ok(())
}

/// The hull of the selected range and the spans of the selected items.
fn selection_span(sel: &Selection, env: &dyn CommandEnv) -> Option<TickSpan> {
    sel.items().iter().filter_map(|i| env.span_of(i)).chain(sel.range()).reduce(TickSpan::hull)
}
