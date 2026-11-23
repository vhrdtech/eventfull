//! View commands by id (IX-12).

use std::collections::BTreeSet;

use eventfull_core::{ItemRef, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::lanes::TrackInfo;
use eventfull_view::{COMMANDS, Command, CommandArg, CommandEnv, CommandError, Direction, GroupKeyOwned, LayoutOwned, Selection, apply};

use crate::{close, item, span, view};

/// Items of track 1 at every second, 100 ms long; tracks `a.b` and `a.c`.
struct Env {
    tracks: Vec<TrackInfo>,
}

impl Env {
    fn new() -> Self {
        let t = |id, path: &str| TrackInfo {
            id: TrackId(id),
            path: path.split('.').map(str::to_owned).collect(),
            clock: ClockKey(1),
        };
        Self { tracks: vec![t(1, "a.b"), t(2, "a.c"), t(3, "d")] }
    }
}

const SECOND: i64 = 1_000_000_000;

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
        Command::NextItem,
        Command::PreviousItem,
        Command::ClearSelection,
        Command::PinLanesMatching("a.".into()),
        Command::UnpinAllLanes,
        Command::HideLane(TrackId(4)),
        Command::ShowLane(TrackId(4)),
        Command::Fold(GroupKeyOwned::User { name: "g".into() }),
        Command::Unfold(GroupKeyOwned::Path { segments: vec!["a".into()] }),
        Command::DebugOverlay(true),
        Command::DebugOverlayStyle(eventfull_view::overlay::OverlayStyle::Layout),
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
    apply(&Command::FitAll, &mut v, &mut layout, &env).expect("fits");
    assert!(close(v.window().span_s(), 11.0));

    apply(&Command::GoTo(Tick(3 * SECOND)), &mut v, &mut layout, &env).expect("goes");
    assert_eq!(v.cursor(), Some(Tick(3 * SECOND)));
    apply(&Command::NextItem, &mut v, &mut layout, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 3)]);
    apply(&Command::NextItem, &mut v, &mut layout, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 4)]);
    apply(&Command::PreviousItem, &mut v, &mut layout, &env).expect("steps");
    assert_eq!(v.selection().items(), &[item(1, 3)]);
    assert_eq!(v.cursor(), Some(Tick(3 * SECOND)));

    apply(&Command::ZoomToSelection, &mut v, &mut layout, &env).expect("zooms");
    assert!(close(v.window().span_s(), 0.11));
    apply(&Command::ZoomOut, &mut v, &mut layout, &env).expect("zooms");
    assert!(close(v.window().span_s(), 0.22));
    apply(&Command::ClearSelection, &mut v, &mut layout, &env).expect("clears");
    assert_eq!(v.selection(), &Selection::default());
    assert_eq!(apply(&Command::ZoomToSelection, &mut v, &mut layout, &env), Err(CommandError::NoSelection));
    apply(&Command::PinView(true), &mut v, &mut layout, &env).expect("pins");
    assert!(v.is_pinned());
}

#[test]
fn lane_commands_change_the_layout() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    apply(&Command::PinLanesMatching("a.".into()), &mut v, &mut layout, &env).expect("pins");
    let pinned: Vec<TrackId> = layout.lanes.iter().filter(|r| r.pinned).map(|r| r.track).collect();
    assert_eq!(pinned, [TrackId(1), TrackId(2)]);
    apply(&Command::UnpinAllLanes, &mut v, &mut layout, &env).expect("unpins");
    assert_eq!(
        apply(&Command::PinLanesMatching(String::new()), &mut v, &mut layout, &env),
        Err(CommandError::EmptyPattern)
    );
    assert!(layout.lanes.iter().all(|r| !r.pinned), "an empty pattern pins nothing");
    assert!(layout.lanes.iter().all(|r| !r.pinned));
    apply(&Command::HideLane(TrackId(3)), &mut v, &mut layout, &env).expect("hides");
    assert!(layout.lane(TrackId(3)).is_some_and(|r| r.hidden));
    let g = GroupKeyOwned::Path { segments: vec!["a".into()] };
    apply(&Command::Fold(g.clone()), &mut v, &mut layout, &env).expect("folds");
    assert!(layout.is_collapsed(&g));
    apply(&Command::Unfold(g.clone()), &mut v, &mut layout, &env).expect("unfolds");
    assert!(!layout.is_collapsed(&g));
}

/// The debug overlay is the layout's setting: off in a new layout, the command turns it on and off and keeps the
/// parts as they were set.
#[test]
fn the_debug_overlay_is_a_layout_setting() {
    let env = Env::new();
    let mut v = view(0.0, 1.0);
    let mut layout = LayoutOwned::new("x");
    assert!(!layout.overlay.on, "off by default");
    layout.overlay.timings = false;
    apply(&Command::DebugOverlay(true), &mut v, &mut layout, &env).expect("turns on");
    assert!(layout.overlay.on && !layout.overlay.timings && layout.overlay.damage);
    apply(&Command::DebugOverlay(false), &mut v, &mut layout, &env).expect("turns off");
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
    assert_eq!(layout.overlay.style, OverlayStyle::Facts);
    layout.overlay.pyramid = false;
    let cmd = Command::from_id("view.debug_overlay_style", vec![CommandArg::OverlayStyle(OverlayStyle::Memory)]).expect("a command");
    assert_eq!(cmd.args(), [CommandArg::OverlayStyle(OverlayStyle::Memory)]);
    apply(&cmd, &mut v, &mut layout, &env).expect("sets the style");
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
