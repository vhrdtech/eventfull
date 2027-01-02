//! View commands by id (IX-12).

use std::collections::BTreeSet;

use eventfull_core::{ItemRef, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::colour::LaneColour;
use eventfull_view::filter::{NoMatch, Unjudged};
use eventfull_view::icons::LaneForm;
use eventfull_view::lanes::TrackInfo;
use eventfull_view::series::{AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, Padding};
use eventfull_view::snap::CursorSnap;
use eventfull_view::{
    ArgKind, CARD_ACTS_MAX, COMMANDS, CardAct, Command, CommandArg, CommandEnv, CommandError, CommandHistory, Direction, GroupKeyOwned,
    KeepAct, LaneDef, LayoutOwned, Selection, ViewState, apply,
};

use crate::{close, item, span, view};

/// Items of track 1 at every second, 100 ms long; tracks `a.b` and `a.c`.
struct Env {
    tracks: Vec<TrackInfo>,
}

impl Env {
    fn new() -> Self {
        let t = |id, path: &str| TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(1));
        Self { tracks: vec![t(1, "a.b"), t(2, "a.c"), t(3, "d")] }
    }
}

const SECOND: i64 = 1_000_000_000;
/// Items with an error.
const ERRORS: [u64; 2] = [2, 5];

fn item_span(i: u64) -> TickSpan {
    let start = i64::try_from(i).expect("small") * SECOND;
    span(start, start + SECOND / 10)
}

impl CommandEnv for Env {
    fn extent(&self) -> Option<TickSpan> {
        Some(span(0, 10 * SECOND))
    }

    fn span_of(&self, item: &ItemRef) -> Option<TickSpan> {
        Some(item_span(item.ordinal))
    }

    fn step(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)> {
        let at = u64::try_from(from.0 / SECOND).ok()?;
        let next = match (dir, current) {
            (Direction::Forward, Some(_)) => at + 1,
            (Direction::Forward, None) => at,
            (Direction::Backward, _) => at.checked_sub(1)?,
        };
        (next < 10).then(|| (item(1, next), item_span(next)))
    }

    fn step_error(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)> {
        let (mut at, past) = (from.0 / SECOND, current.map(|i| i.ordinal));
        loop {
            at += if dir == Direction::Forward { 1 } else { -1 };
            if !(0..10).contains(&at) {
                return None;
            }
            let n = u64::try_from(at).ok()?;
            if ERRORS.contains(&n) && past != Some(n) {
                return Some((item(1, n), item_span(n)));
            }
        }
    }

    fn tracks(&self) -> &[TrackInfo] {
        &self.tracks
    }
}

#[test]
fn ids_are_unique_and_parse_back() {
    let ids: BTreeSet<&str> = COMMANDS.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), COMMANDS.len());
    let samples = [
        Command::FitAll,
        Command::ZoomToSelection,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::GoTo(Tick(-3)),
        Command::PinView(true),
        Command::ViewerFullscreen,
        Command::PinCard,
        Command::CloseCard,
        Command::GoToCard,
        Command::KeepSelection,
        Command::KeepJustHappened,
        Command::NextItem,
        Command::PreviousItem,
        Command::NextError,
        Command::PreviousError,
        Command::NextMatch,
        Command::PreviousMatch,
        Command::UndoLayout,
        Command::RedoLayout,
        Command::ClearSelection,
        Command::PinLanesMatching("a.".into()),
        Command::UnpinAllLanes,
        Command::HideLane(TrackId(4)),
        Command::ShowLane(TrackId(4)),
        Command::HideView("eventfull.comments".into()),
        Command::ShowView("eventfull.comments".into()),
        Command::Fold(GroupKeyOwned::User { name: "g".into(), clock: None, run: None }),
        Command::Unfold(GroupKeyOwned::Path { segments: vec!["a".into()] }),
        Command::DebugOverlay(true),
        Command::DebugOverlayStyle(eventfull_view::overlay::OverlayStyle::Layout),
        Command::PlayPause,
        Command::Pause,
        Command::Stop,
        Command::PlayStretch,
        Command::PreviousEdge,
        Command::NextEdge,
        Command::PreviousLaneEdge,
        Command::NextLaneEdge,
        Command::PlayForward,
        Command::PlayReverse,
        Command::PlaySlower,
        Command::LoopSelection,
        Command::FollowPlayhead(false),
        Command::SetLaneDigits(TrackId(4), Digits::new(5).expect("in range")),
        Command::DefaultLaneDigits(TrackId(4)),
        Command::SetLaneDigitsFrom(TrackId(4), DigitsFrom::Bound),
        Command::SetLaneReadout(TrackId(4), CursorReadout::Neighbours),
        Command::SetCursorSnap(CursorSnap::Period { period_ns: 1_000_000 }),
        Command::SetLaneWidth(TrackId(4), NumberWidth::Fixed { padding: Padding::Zeros }),
        Command::SetLaneColour(TrackId(4), LaneColour::rgb(0x3a, 0x7b, 0xd5)),
        Command::DefaultLaneColour(TrackId(4)),
        Command::SetLaneForm(TrackId(4), eventfull_view::icons::LaneForm::Icons),
        Command::SetLaneSyncLock(TrackId(4), false),
        Command::SetLaneChannels(TrackId(4), Channels::Lanes),
        Command::SetLaneAutoRange(TrackId(4), AutoRange::Round),
        Command::SetLaneSymmetric(TrackId(4), true),
        Command::SetLaneWithZero(TrackId(4), true),
        Command::SetLaneNumbers(TrackId(4), eventfull_view::numbers::LaneNumbers::GraphsOnly),
        Command::SetLaneCounters(TrackId(4), true),
    ];
    assert_eq!(samples.iter().map(Command::id).collect::<BTreeSet<_>>(), ids, "every listed command has a variant");
    for c in samples {
        assert_eq!(Command::from_id(c.id(), c.args()), Ok(c.clone()));
        let spec = COMMANDS.iter().find(|s| s.id == c.id()).expect("listed");
        assert_eq!(spec.args.len(), c.args().len());
    }
    assert_eq!(Command::from_id("view.nope", vec![]), Err(CommandError::UnknownId("view.nope".into())));
    assert_eq!(Command::from_id("view.go_to", vec![]), Err(CommandError::Arguments { id: "view.go_to" }));
    assert_eq!(
        Command::from_id("view.fit_all", vec![CommandArg::Bool(true)]),
        Err(CommandError::Arguments { id: "view.fit_all" })
    );
}

#[test]
fn navigation_commands() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    apply(&Command::FitAll, &mut v, &mut layout, &mut h, &env).expect("fits");
    assert!(close(v.window().span().get(), 11.0));

    apply(&Command::GoTo(Tick(3 * SECOND)), &mut v, &mut layout, &mut h, &env).expect("goes");
    assert_eq!(v.cursor(), Some(Tick(3 * SECOND)));
    apply(&Command::NextItem, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 3)]);
    apply(&Command::NextItem, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 4)]);
    apply(&Command::PreviousItem, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 3)]);
    assert_eq!(v.cursor(), Some(Tick(3 * SECOND)));

    apply(&Command::ZoomToSelection, &mut v, &mut layout, &mut h, &env).expect("zooms");
    assert!(close(v.window().span().get(), 0.11));
    apply(&Command::ZoomOut, &mut v, &mut layout, &mut h, &env).expect("zooms");
    assert!(close(v.window().span().get(), 0.22));
    apply(&Command::ClearSelection, &mut v, &mut layout, &mut h, &env).expect("clears");
    assert_eq!(v.selection(), &Selection::default());
    assert_eq!(apply(&Command::ZoomToSelection, &mut v, &mut layout, &mut h, &env), Err(CommandError::NoSelection));
    apply(&Command::PinView(true), &mut v, &mut layout, &mut h, &env).expect("pins");
    assert!(v.is_pinned());
}

#[test]
fn lane_commands_change_the_layout() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    apply(&Command::PinLanesMatching("a.".into()), &mut v, &mut layout, &mut h, &env).expect("pins");
    let pinned: Vec<TrackId> = layout.lanes.iter().filter(|r| r.pinned).map(|r| r.track).collect();
    assert_eq!(pinned, [TrackId(1), TrackId(2)]);
    apply(&Command::UnpinAllLanes, &mut v, &mut layout, &mut h, &env).expect("unpins");
    assert_eq!(
        apply(&Command::PinLanesMatching(String::new()), &mut v, &mut layout, &mut h, &env),
        Err(CommandError::EmptyPattern)
    );
    assert!(layout.lanes.iter().all(|r| !r.pinned), "an empty pattern pins nothing");
    assert!(layout.lanes.iter().all(|r| !r.pinned));
    apply(&Command::HideLane(TrackId(3)), &mut v, &mut layout, &mut h, &env).expect("hides");
    assert!(layout.lane(TrackId(3)).is_some_and(|r| r.hidden));
    apply(&Command::SetLaneChannels(TrackId(3), Channels::Overlay), &mut v, &mut layout, &mut h, &env).expect("overlays");
    assert_eq!(layout.lane(TrackId(3)).map(|r| r.channels), Some(Channels::Overlay), "TL-292");
    for c in [
        Command::SetLaneAutoRange(TrackId(3), AutoRange::MinMax),
        Command::SetLaneSymmetric(TrackId(3), true),
        Command::SetLaneWithZero(TrackId(3), true),
        Command::SetLaneNumbers(TrackId(3), eventfull_view::numbers::LaneNumbers::Items),
        Command::SetLaneCounters(TrackId(3), true),
    ] {
        apply(&c, &mut v, &mut layout, &mut h, &env).expect("sets");
    }
    let range = layout.lane(TrackId(3)).map(|r| (r.auto_range, r.symmetric));
    assert_eq!(range, Some((AutoRange::MinMax, true)), "TL-308");
    let graphs = layout.lane(TrackId(3)).map(|r| (r.with_zero, r.numbers, r.counters));
    assert_eq!(graphs, Some((true, eventfull_view::numbers::LaneNumbers::Items, true)), "TRK-9");
    let g = GroupKeyOwned::Path { segments: vec!["a".into()] };
    apply(&Command::Fold(g.clone()), &mut v, &mut layout, &mut h, &env).expect("folds");
    assert!(layout.is_collapsed(&g));
    apply(&Command::Unfold(g.clone()), &mut v, &mut layout, &mut h, &env).expect("unfolds");
    assert!(!layout.is_collapsed(&g));
}

/// The debug overlay is the layout's setting: off in a new layout, the command turns it on and off and keeps the
/// parts as they were set.
#[test]
fn the_debug_overlay_is_a_layout_setting() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    assert!(!layout.overlay.on, "off by default");
    layout.overlay.timings = false;
    apply(&Command::DebugOverlay(true), &mut v, &mut layout, &mut h, &env).expect("turns on");
    assert!(layout.overlay.on && !layout.overlay.timings && layout.overlay.damage);
    apply(&Command::DebugOverlay(false), &mut v, &mut layout, &mut h, &env).expect("turns off");
    assert!(!layout.overlay.on && !layout.overlay.timings);
}

/// The debug overlay's style is the layout's setting too (TL-76): facts by default, the command sets it by its typed
/// argument, keeps the parts as set, and it survives a save.
#[test]
fn the_debug_overlay_style_is_a_layout_setting() {
    use eventfull_view::overlay::OverlayStyle;
    use shrink_wrap::prelude::*;
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    assert_eq!(layout.overlay.style, OverlayStyle::Facts);
    layout.overlay.pyramid = false;
    let cmd = Command::from_id("view.debug_overlay_style", vec![CommandArg::OverlayStyle(OverlayStyle::Memory)]).expect("a command");
    assert_eq!(cmd.args(), [CommandArg::OverlayStyle(OverlayStyle::Memory)]);
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("sets the style");
    assert_eq!(layout.overlay.style, OverlayStyle::Memory);
    assert!(!layout.overlay.pyramid && layout.overlay.memory, "the parts stay as set");
    assert_eq!(
        Command::from_id("view.debug_overlay_style", vec![CommandArg::Bool(true)]),
        Err(CommandError::Arguments { id: "view.debug_overlay_style" })
    );
    let bytes = layout.to_ww_bytes_owned().expect("saves");
    let back = LayoutOwned::from_ww_bytes_owned(&bytes).expect("loads");
    assert_eq!(back.overlay, layout.overlay);
}

/// Lane commands with two arguments, a track and a value (TL-45): they set the lane's digits and where it counts
/// them, take them back with the layout's undo, and refuse arguments out of order or missing.
#[test]
fn lane_digits_are_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let six = Digits::new(6).expect("in range");
    let set = Command::from_id("lanes.set_digits", vec![CommandArg::Track(TrackId(2)), CommandArg::Digits(six)]).expect("a command");
    assert_eq!(set, Command::SetLaneDigits(TrackId(2), six));
    assert_eq!(set.args(), [CommandArg::Track(TrackId(2)), CommandArg::Digits(six)]);
    let spec = COMMANDS.iter().find(|c| c.id == "lanes.set_digits").expect("listed");
    assert_eq!(spec.args, [("track", ArgKind::Track), ("digits", ArgKind::Digits)]);
    apply(&set, &mut v, &mut layout, &mut h, &env).expect("sets the digits");
    assert_eq!(layout.lane(TrackId(2)).map(LaneDef::digits), Some(six));
    let bound = Command::SetLaneDigitsFrom(TrackId(2), DigitsFrom::Bound);
    apply(&bound, &mut v, &mut layout, &mut h, &env).expect("sets the counting");
    assert_eq!(layout.lane(TrackId(2)).map(|d| d.digits_from), Some(DigitsFrom::Bound));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.lane(TrackId(2)).map(|d| (d.digits(), d.digits_from)), Some((six, DigitsFrom::Span)));
    apply(&Command::DefaultLaneDigits(TrackId(2)), &mut v, &mut layout, &mut h, &env).expect("resets");
    assert_eq!(layout.lane(TrackId(2)).and_then(|d| d.digits), None, "back to the default");
    let refused = |args| Command::from_id("lanes.set_digits", args);
    for args in [
        vec![CommandArg::Digits(six), CommandArg::Track(TrackId(2))],
        vec![CommandArg::Track(TrackId(2))],
        vec![CommandArg::Track(TrackId(2)), CommandArg::Digits(six), CommandArg::Bool(true)],
    ] {
        assert_eq!(refused(args), Err(CommandError::Arguments { id: "lanes.set_digits" }));
    }
}

/// A lane's cursor readout (TRK-2) is set by a two-argument command, held by default, and taken back by undo.
#[test]
fn a_lanes_cursor_readout_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let args = vec![
        CommandArg::Track(TrackId(3)),
        CommandArg::CursorReadout(CursorReadout::Interpolated),
    ];
    let cmd = Command::from_id("lanes.cursor_readout", args.clone()).expect("a command");
    assert_eq!((cmd.args(), cmd.clone()), (args, Command::SetLaneReadout(TrackId(3), CursorReadout::Interpolated)));
    assert_eq!(LaneDef::new(TrackId(3)).cursor_readout, CursorReadout::Held, "held by default");
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("sets the readout");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.cursor_readout), Some(CursorReadout::Interpolated));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.cursor_readout), None, "no lane set before");
    assert_eq!(
        Command::from_id(
            "lanes.cursor_readout",
            vec![CommandArg::Track(TrackId(3)), CommandArg::DigitsFrom(DigitsFrom::Bound)]
        ),
        Err(CommandError::Arguments { id: "lanes.cursor_readout" })
    );
}

/// A lane's number width (TL-157) is natural by default, set by a two-argument command and taken back by undo.
#[test]
fn a_lanes_number_width_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let fixed = NumberWidth::Fixed { padding: Padding::FigureSpace };
    let args = vec![CommandArg::Track(TrackId(3)), CommandArg::NumberWidth(fixed)];
    let cmd = Command::from_id("lanes.number_width", args.clone()).expect("a command");
    assert_eq!((cmd.args(), cmd.clone()), (args, Command::SetLaneWidth(TrackId(3), fixed)));
    assert_eq!(LaneDef::new(TrackId(3)).width, NumberWidth::Natural, "natural by default");
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("sets the width");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.width), Some(fixed));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.width), None, "no lane set before");
}

/// A lane's colour (TL-161) is set by a two-argument command, a palette entry or a colour of its own; "default" takes it back
/// to the producer's hint, and undo to what it was.
#[test]
fn a_lanes_colour_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let shade = LaneColour::palette(2);
    let args = vec![CommandArg::Track(TrackId(3)), CommandArg::LaneColour(shade)];
    let cmd = Command::from_id("lanes.set_colour", args.clone()).expect("a command");
    assert_eq!((cmd.args(), cmd.clone()), (args, Command::SetLaneColour(TrackId(3), shade)));
    assert_eq!(LaneDef::new(TrackId(3)).colour, None, "the hint's by default");
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("sets the colour");
    assert_eq!(layout.lane(TrackId(3)).and_then(|d| d.colour), Some(shade));
    let own = LaneColour::rgb(0x12, 0x34, 0x56);
    apply(&Command::SetLaneColour(TrackId(3), own), &mut v, &mut layout, &mut h, &env).expect("a colour of its own");
    assert_eq!(layout.lane(TrackId(3)).and_then(|d| d.colour), Some(own));
    let reset = Command::from_id("lanes.default_colour", vec![CommandArg::Track(TrackId(3))]).expect("a command");
    apply(&reset, &mut v, &mut layout, &mut h, &env).expect("back to the hint");
    assert_eq!(layout.lane(TrackId(3)).and_then(|d| d.colour), None);
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.lane(TrackId(3)).and_then(|d| d.colour), Some(own), "the colour before the reset");
}

/// `lanes.form` turns a lane into icons and back (TL-162); undo takes it back.
#[test]
fn a_lanes_form_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let args = vec![CommandArg::Track(TrackId(3)), CommandArg::LaneForm(LaneForm::Icons)];
    let cmd = Command::from_id("lanes.form", args.clone()).expect("a command");
    assert_eq!((cmd.args(), cmd.clone()), (args, Command::SetLaneForm(TrackId(3), LaneForm::Icons)));
    assert_eq!(LaneDef::new(TrackId(3)).form, LaneForm::Auto, "drawn by its kind by default");
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("icons");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.form), Some(LaneForm::Icons));
    apply(&Command::SetLaneForm(TrackId(3), LaneForm::Auto), &mut v, &mut layout, &mut h, &env).expect("back");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.form), Some(LaneForm::Auto));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.lane(TrackId(3)).map(|d| d.form), Some(LaneForm::Icons));
}

/// Where the pointer puts the cursor (TL-156) is free by default, set by a command and taken back by undo.
#[test]
fn the_cursor_snap_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    assert_eq!(layout.cursor_snap, CursorSnap::Free, "free by default");
    let snap = CursorSnap::Samples { track: TrackId(3) };
    let cmd = Command::from_id("view.cursor_snap", vec![CommandArg::CursorSnap(snap)]).expect("a command");
    assert_eq!(cmd, Command::SetCursorSnap(snap));
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("sets the snap");
    assert_eq!(layout.cursor_snap, snap);
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert_eq!(layout.cursor_snap, CursorSnap::Free);
    assert_eq!(
        Command::from_id("view.cursor_snap", vec![CommandArg::Track(TrackId(3))]),
        Err(CommandError::Arguments { id: "view.cursor_snap" })
    );
}

#[test]
fn every_command_has_a_description_and_default_keys_are_unique() {
    let mut keys = BTreeSet::new();
    for c in COMMANDS {
        assert!(!c.description.is_empty(), "{} has no description", c.id);
        assert!(c.description.ends_with('.'), "{}: a sentence", c.id);
        if let Some(k) = c.key {
            assert!(keys.insert(k), "{k} is bound twice");
        }
    }
    let key = |id| COMMANDS.iter().find(|c| c.id == id).and_then(|c| c.key);
    assert_eq!(key("nav.next_error"), Some("E"));
    assert_eq!(key("layout.undo"), Some("Ctrl+Z"));
    assert_eq!(key("view.go_to"), None, "a command with an argument has no key");
}

#[test]
fn next_error_steps_over_items_without_one() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    apply(&Command::GoTo(Tick(0)), &mut v, &mut layout, &mut h, &env).expect("goes");
    apply(&Command::NextError, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 2)]);
    apply(&Command::NextError, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 5)]);
    assert_eq!(apply(&Command::NextError, &mut v, &mut layout, &mut h, &env), Err(CommandError::NoError));
    apply(&Command::PreviousError, &mut v, &mut layout, &mut h, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 2)]);
    assert!(!h.can_undo(), "moving about is not a layout change");
}

/// A view lane hides and shows by its id, the comment lane's among them, and the layout's undo takes it back.
#[test]
fn view_lanes_hide_and_show_by_id() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let id = "eventfull.comments";
    apply(&Command::HideView(id.into()), &mut v, &mut layout, &mut h, &env).expect("hides");
    assert!(layout.view(id).is_some_and(|d| d.hidden));
    apply(&Command::ShowView(id.into()), &mut v, &mut layout, &mut h, &env).expect("shows");
    assert!(layout.view(id).is_some_and(|d| !d.hidden));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes the show");
    assert!(layout.view(id).is_some_and(|d| d.hidden));
}

#[test]
fn layout_commands_undo_and_redo() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    assert_eq!(apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env), Err(CommandError::NothingToUndo));

    apply(&Command::HideLane(TrackId(3)), &mut v, &mut layout, &mut h, &env).expect("hides");
    apply(&Command::PinLanesMatching("a.".into()), &mut v, &mut layout, &mut h, &env).expect("pins");
    apply(
        &Command::Fold(GroupKeyOwned::User { name: "g".into(), clock: None, run: None }),
        &mut v,
        &mut layout,
        &mut h,
        &env,
    )
    .expect("folds");
    apply(
        &Command::Fold(GroupKeyOwned::User { name: "g".into(), clock: None, run: None }),
        &mut v,
        &mut layout,
        &mut h,
        &env,
    )
    .expect("folds again, no change");
    apply(&Command::FitAll, &mut v, &mut layout, &mut h, &env).expect("fits");
    v.to_layout(&mut layout);
    let window = layout.window;
    let after_all = layout.clone();

    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes the fold");
    assert_eq!(layout.collapsed.len(), 0);
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes the pins");
    assert!(layout.lanes.iter().all(|l| !l.pinned));
    assert_eq!(layout.window, window, "the window is the view's, not undone");
    assert!(layout.lane(TrackId(3)).is_some_and(|l| l.hidden));
    apply(&Command::RedoLayout, &mut v, &mut layout, &mut h, &env).expect("does the pins again");
    assert!(layout.lanes.iter().any(|l| l.pinned));

    apply(&Command::ShowLane(TrackId(3)), &mut v, &mut layout, &mut h, &env).expect("shows");
    assert!(!h.can_redo(), "a new change drops what was undone");
    assert_eq!(apply(&Command::RedoLayout, &mut v, &mut layout, &mut h, &env), Err(CommandError::NothingToRedo));
    for _ in 0..3 {
        apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    }
    assert_eq!(layout.lanes, LayoutOwned::new("x").lanes);
    assert_ne!(layout, after_all);
    assert_eq!(apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env), Err(CommandError::NothingToUndo));
}

#[test]
fn the_fullscreen_command_shows_the_viewer_and_puts_it_back() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut history = CommandHistory::new();
    let toggle = Command::from_id("view.viewer_fullscreen", Vec::new()).expect("listed");
    for on in [true, false] {
        apply(&toggle, &mut v, &mut layout, &mut history, &env).expect("runs");
        assert_eq!(v.viewer_fullscreen(), on);
    }
    assert!(!history.can_undo(), "no layout change");
}

/// TL-352: a card command waits on the view for its timeline, in order and no more than the limit, and is no layout
/// change.
#[test]
fn the_card_commands_wait_for_the_timeline_in_order() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut history = CommandHistory::new();
    for id in ["card.pin", "card.go_to", "card.close"] {
        let cmd = Command::from_id(id, Vec::new()).expect("listed");
        apply(&cmd, &mut v, &mut layout, &mut history, &env).expect("runs");
    }
    assert_eq!(v.take_card_acts(), [CardAct::Pin, CardAct::GoToLast, CardAct::CloseLast]);
    assert!(v.take_card_acts().is_empty(), "taken once");
    assert!(!history.can_undo(), "no layout change");
    v.ask_card(CardAct::Pin);
    for _ in 0..CARD_ACTS_MAX {
        v.ask_card(CardAct::CloseLast);
    }
    assert_eq!(v.take_card_acts(), [CardAct::CloseLast; CARD_ACTS_MAX], "the oldest went");
}

/// TL-395: what is to be kept waits on the view for its timeline, each once, and is no layout change.
#[test]
fn the_keep_commands_wait_for_the_timeline_each_once() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut history = CommandHistory::new();
    for id in ["keep.just_happened", "keep.selection", "keep.just_happened"] {
        let cmd = Command::from_id(id, Vec::new()).expect("listed");
        apply(&cmd, &mut v, &mut layout, &mut history, &env).expect("runs");
    }
    assert_eq!(v.take_keep_acts(), [KeepAct::JustHappened, KeepAct::Selection]);
    assert!(v.take_keep_acts().is_empty(), "taken once");
    assert!(!history.can_undo(), "no layout change");
}

/// `lanes.sync_lock` turns a lane's sync lock off and on (TL-165); undo takes it back.
#[test]
fn a_lanes_sync_lock_is_set_by_command() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    let mut h = CommandHistory::new();
    let args = vec![CommandArg::Track(TrackId(3)), CommandArg::Bool(false)];
    let cmd = Command::from_id("lanes.sync_lock", args.clone()).expect("a command");
    assert_eq!((cmd.args(), cmd.clone()), (args, Command::SetLaneSyncLock(TrackId(3), false)));
    apply(&cmd, &mut v, &mut layout, &mut h, &env).expect("off");
    assert_eq!(layout.lane(TrackId(3)).map(LaneDef::sync_locked), Some(false));
    apply(&Command::UndoLayout, &mut v, &mut layout, &mut h, &env).expect("undoes");
    assert!(layout.lane(TrackId(3)).is_none_or(LaneDef::sync_locked), "locked again");
}

/// A lane whose filter one item matches, not all of it judged.
struct Filtered(Env);

impl CommandEnv for Filtered {
    fn extent(&self) -> Option<TickSpan> {
        self.0.extent()
    }

    fn span_of(&self, item: &ItemRef) -> Option<TickSpan> {
        self.0.span_of(item)
    }

    fn step(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)> {
        self.0.step(from, dir, current)
    }

    fn step_error(&self, from: Tick, dir: Direction, current: Option<&ItemRef>) -> Option<(ItemRef, TickSpan)> {
        self.0.step_error(from, dir, current)
    }

    fn step_match(&self, from: Tick, dir: Direction) -> Result<(Option<ItemRef>, Tick), NoMatch> {
        let at = item_span(4).start();
        let is_there = if dir == Direction::Forward { from < at } else { at < from };
        is_there.then(|| (Some(item(1, 4)), at)).ok_or(NoMatch::NoneFound(dir, Unjudged::Items(3)))
    }

    fn tracks(&self) -> &[TrackInfo] {
        self.0.tracks()
    }
}

/// The match commands put the cursor on the match, bring it into view and say why they go nowhere (TL-387).
#[test]
fn match_commands_go_to_the_match_or_say_why_not() {
    let (mut v, mut l, mut h) = (view(0.0, 1.0), LayoutOwned::new("x"), CommandHistory::new());
    let mut go = |v: &mut ViewState, env: &dyn CommandEnv, c| apply(&c, v, &mut l, &mut h, env);
    let env = Filtered(Env::new());
    v.set_cursor(Some(Tick(0)));
    go(&mut v, &env, Command::NextMatch).expect("a match");
    assert_eq!(v.cursor(), Some(item_span(4).start()));
    let none = |dir| Err(CommandError::NoMatch(NoMatch::NoneFound(dir, Unjudged::Items(3))));
    assert_eq!(go(&mut v, &env, Command::NextMatch), none(Direction::Forward));
    assert_eq!(v.cursor(), Some(item_span(4).start()), "nothing moved");
    v.set_cursor(Some(Tick(item_span(4).start().0 + SECOND / 4)));
    go(&mut v, &env, Command::PreviousMatch).expect("a match");
    assert_eq!(v.cursor(), Some(item_span(4).start()));
    let bare = go(&mut v, &Env::new(), Command::NextMatch);
    assert_eq!(bare, Err(CommandError::NoMatch(NoMatch::NoFilter)), "a host without filters");
}
