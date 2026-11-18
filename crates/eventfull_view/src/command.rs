//! View commands by stable id with typed arguments (IX-12): what a palette lists, a key binds, a script runs.

use core::fmt;

use eventfull_core::{ItemRef, TrackId};
use eventfull_time::{Tick, TickSpan};

use crate::layout::{GroupKeyOwned, LayoutOwned};
use crate::rows::TrackInfo;
use crate::state::{Selection, ViewState};
use crate::window::WindowError;

/// The kind of one argument of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    Tick,
    Track,
    Text,
    Bool,
    Group,
}

/// One argument value, as a palette or a script passes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandArg {
    Tick(Tick),
    Track(TrackId),
    Text(String),
    Bool(bool),
    Group(GroupKeyOwned),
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

/// Every view command, in palette order.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec { id: "view.fit_all", title: "Fit all", args: &[] },
    CommandSpec {
        id: "view.zoom_to_selection",
        title: "Zoom to selection",
        args: &[],
    },
    CommandSpec { id: "view.zoom_in", title: "Zoom in", args: &[] },
    CommandSpec { id: "view.zoom_out", title: "Zoom out", args: &[] },
    CommandSpec {
        id: "view.go_to",
        title: "Go to tick",
        args: &[("tick", ArgKind::Tick)],
    },
    CommandSpec {
        id: "view.pin",
        title: "Pin view to its own range",
        args: &[("pinned", ArgKind::Bool)],
    },
    CommandSpec { id: "nav.next_item", title: "Next item", args: &[] },
    CommandSpec { id: "nav.previous_item", title: "Previous item", args: &[] },
    CommandSpec { id: "select.clear", title: "Clear selection", args: &[] },
    CommandSpec {
        id: "rows.pin_matching",
        title: "Pin rows matching",
        args: &[("pattern", ArgKind::Text)],
    },
    CommandSpec { id: "rows.unpin_all", title: "Unpin all rows", args: &[] },
    CommandSpec {
        id: "rows.hide",
        title: "Hide row",
        args: &[("track", ArgKind::Track)],
    },
    CommandSpec {
        id: "rows.show",
        title: "Show row",
        args: &[("track", ArgKind::Track)],
    },
    CommandSpec {
        id: "rows.fold",
        title: "Fold group",
        args: &[("group", ArgKind::Group)],
    },
    CommandSpec {
        id: "rows.unfold",
        title: "Unfold group",
        args: &[("group", ArgKind::Group)],
    },
];

/// One view command with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    FitAll,
    ZoomToSelection,
    ZoomIn,
    ZoomOut,
    GoTo(Tick),
    PinView(bool),
    NextItem,
    PreviousItem,
    ClearSelection,
    /// Pins every row whose readable path, joined by `.`, contains the pattern.
    PinRowsMatching(String),
    UnpinAllRows,
    HideRow(TrackId),
    ShowRow(TrackId),
    Fold(GroupKeyOwned),
    Unfold(GroupKeyOwned),
}

/// Which way to step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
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
        id: &'static str,
    },
    /// Nothing to fit: no data.
    NoExtent,
    /// Nothing selected to zoom to.
    NoSelection,
    /// No item that way.
    NoItem,
    Window(WindowError),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::UnknownId(id) => write!(f, "no command {id}"),
            CommandError::Arguments { id } => write!(f, "wrong arguments for {id}"),
            CommandError::NoExtent => write!(f, "no data to fit"),
            CommandError::NoSelection => write!(f, "nothing selected"),
            CommandError::NoItem => write!(f, "no item that way"),
            CommandError::Window(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            CommandError::Window(e) => Some(e),
            _ => None,
        }
    }
}

impl From<WindowError> for CommandError {
    fn from(e: WindowError) -> CommandError {
        CommandError::Window(e)
    }
}

impl Command {
    /// The stable id.
    pub fn id(&self) -> &'static str {
        match self {
            Command::FitAll => "view.fit_all",
            Command::ZoomToSelection => "view.zoom_to_selection",
            Command::ZoomIn => "view.zoom_in",
            Command::ZoomOut => "view.zoom_out",
            Command::GoTo(_) => "view.go_to",
            Command::PinView(_) => "view.pin",
            Command::NextItem => "nav.next_item",
            Command::PreviousItem => "nav.previous_item",
            Command::ClearSelection => "select.clear",
            Command::PinRowsMatching(_) => "rows.pin_matching",
            Command::UnpinAllRows => "rows.unpin_all",
            Command::HideRow(_) => "rows.hide",
            Command::ShowRow(_) => "rows.show",
            Command::Fold(_) => "rows.fold",
            Command::Unfold(_) => "rows.unfold",
        }
    }

    /// The arguments, in the order of the command's [CommandSpec].
    pub fn args(&self) -> Vec<CommandArg> {
        match self {
            Command::GoTo(t) => vec![CommandArg::Tick(*t)],
            Command::PinView(b) => vec![CommandArg::Bool(*b)],
            Command::PinRowsMatching(p) => vec![CommandArg::Text(p.clone())],
            Command::HideRow(t) | Command::ShowRow(t) => vec![CommandArg::Track(*t)],
            Command::Fold(g) | Command::Unfold(g) => vec![CommandArg::Group(g.clone())],
            _ => Vec::new(),
        }
    }

    /// The command `id` with `args`.
    pub fn from_id(id: &str, args: Vec<CommandArg>) -> Result<Command, CommandError> {
        let spec = COMMANDS.iter().find(|s| s.id == id).ok_or_else(|| CommandError::UnknownId(id.to_owned()))?;
        let bad = || CommandError::Arguments { id: spec.id };
        let mut args = args.into_iter();
        let cmd = match (spec.id, args.next()) {
            ("view.fit_all", None) => Command::FitAll,
            ("view.zoom_to_selection", None) => Command::ZoomToSelection,
            ("view.zoom_in", None) => Command::ZoomIn,
            ("view.zoom_out", None) => Command::ZoomOut,
            ("view.go_to", Some(CommandArg::Tick(t))) => Command::GoTo(t),
            ("view.pin", Some(CommandArg::Bool(b))) => Command::PinView(b),
            ("nav.next_item", None) => Command::NextItem,
            ("nav.previous_item", None) => Command::PreviousItem,
            ("select.clear", None) => Command::ClearSelection,
            ("rows.pin_matching", Some(CommandArg::Text(p))) => Command::PinRowsMatching(p),
            ("rows.unpin_all", None) => Command::UnpinAllRows,
            ("rows.hide", Some(CommandArg::Track(t))) => Command::HideRow(t),
            ("rows.show", Some(CommandArg::Track(t))) => Command::ShowRow(t),
            ("rows.fold", Some(CommandArg::Group(g))) => Command::Fold(g),
            ("rows.unfold", Some(CommandArg::Group(g))) => Command::Unfold(g),
            _ => return Err(bad()),
        };
        match args.next() {
            None => Ok(cmd),
            Some(_) => Err(bad()),
        }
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
        Command::PinRowsMatching(pattern) => {
            for t in env.tracks().iter().filter(|t| t.path.join(".").contains(pattern.as_str())) {
                layout.row_mut(t.id).pinned = true;
            }
        }
        Command::UnpinAllRows => layout.rows.iter_mut().for_each(|r| r.pinned = false),
        Command::HideRow(t) => layout.row_mut(*t).hidden = true,
        Command::ShowRow(t) => layout.row_mut(*t).hidden = false,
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
