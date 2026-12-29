//! The saved layout round-trips through shrink_wrap (API-2).

use core::fmt::Debug;

use eventfull_core::{ProjectId, RunId, TrackId};
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
use eventfull_view::events::{CountScale, GroupGlyph, ItemTime};
use eventfull_view::packets::{LaneLook, RowRule};
use eventfull_view::series::{
    AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, Padding, RangeRule, ValueBounds, ValueScale,
};
use eventfull_view::snap::CursorSnap;
use eventfull_view::{
    ClockMatch, ClockRefOwned, GroupDefOwned, GroupKeyOwned, LaneDef, LanePlaceOwned, LayerRef, LayoutOwned, LayoutsOwned, OverlayDefOwned,
    PathGroupOwned, SavedWindow, ViewState, Window, WindowError,
};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;

use crate::view;

fn rt<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + Debug>(value: &T) {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    let back = T::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(&back, value);
    assert_eq!(back.to_ww_bytes_owned().expect("encodes again"), bytes, "one encoding per value");
}

fn layout(name: &str) -> LayoutOwned {
    let mut l = LayoutOwned::new(name);
    l.reference = Some(ClockRefOwned {
        key: ClockKey(1),
        origin: ClockOrigin::Free,
        label: "host".into(),
        run: None,
    });
    l.window = Some(SavedWindow { anchor: Tick(-5), start_s: 0.25, span_s: 1e-3 });
    l.lane_mut(TrackId(3)).across_px = Some(48);
    l.lane_mut(TrackId(3)).down_px = Some(140);
    l.lane_mut(TrackId(1)).hidden = true;
    l.lane_mut(TrackId(2)).pinned = true;
    l.lane_mut(TrackId(3)).channels = Channels::Lanes;
    l.lane_mut(TrackId(4)).glyph = GroupGlyph::Hatched;
    l.lane_mut(TrackId(4)).range = RangeRule::Fixed;
    l.lane_mut(TrackId(4)).values = ValueScale::Log;
    l.lane_mut(TrackId(2)).range = RangeRule::bounds(-1.0, 1.0).expect("bounds in order");
    l.lane_mut(TrackId(4)).set_digits(Digits::new(5));
    l.groups.push(GroupDefOwned {
        name: "power".into(),
        members: vec![TrackId(7), TrackId(8)],
        views: Vec::new(),
    });
    l.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None, run: None }, true);
    let run = Some(RunId { record: [5; 16], nonce: 9 });
    l.overlays.push(OverlayDefOwned {
        host: TrackId(3),
        layers: vec![LayerRef::current(TrackId(5)), LayerRef { track: TrackId(3), run, project: None }],
        host_project: None,
    });
    l.overlays.push(OverlayDefOwned {
        host: TrackId(9),
        layers: vec![LayerRef::current(TrackId(2))],
        host_project: None,
    });
    l.overlays.push(OverlayDefOwned { host: TrackId(6), layers: Vec::new(), host_project: None });
    l.depth_max = 2;
    l.overlay.on = true;
    l.overlay.levels = false;
    l.cursor_snap = CursorSnap::Samples { track: TrackId(3) };
    l.lane_mut(TrackId(4)).width = NumberWidth::Fixed { padding: Padding::Zeros };
    l.lane_mut(TrackId(4)).form = eventfull_view::icons::LaneForm::Icons;
    let notes = l.view_mut("eventfull.comments");
    notes.pinned = Some(false);
    notes.set_size_px(eventfull_view::Orientation::Vertical, Some(90));
    l.view_mut("zyablik.shorts").rows_max = Some(3);
    l.view_mut("zyablik.pictures").hidden = true;
    l
}

#[test]
fn layout_round_trips() {
    rt(&layout("debug"));
    let mut every_ms = layout("every ms");
    every_ms.cursor_snap = CursorSnap::Period { period_ns: 1_000_000 };
    rt(&every_ms);
    let group = Some(PathGroupOwned { segments: vec!["power".into()] });
    let mut ordered = layout("ordered");
    ordered.order = vec![
        LanePlaceOwned { track: TrackId(3), project: None, group },
        LanePlaceOwned {
            track: TrackId(1),
            project: Some(ProjectId([4; 16])),
            group: None,
        },
    ];
    rt(&ordered);
    rt(&LayoutOwned::new("empty"));
    rt(&LaneDef::new(TrackId(u64::MAX)));
    let l = layout("views");
    assert_eq!(
        l.view("eventfull.comments").map(|v| (v.pinned, v.size_px(eventfull_view::Orientation::Vertical))),
        Some((Some(false), Some(90)))
    );
    assert_eq!(l.view("zyablik.shorts").map(eventfull_view::ViewDefOwned::rows_shown_max), Some(3));
    assert!(l.view("other").is_none());
}

/// [LaneDef] as wire w2.0 saved it, before [LaneDef::digits]: what layouts saved before it hold.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefBefore {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: Channels,
    glyph: GroupGlyph,
    range: RangeRule,
    scale: CountScale,
    values: ValueScale,
    look: LaneLook,
    rows: RowRule,
    time: ItemTime,
    down_px: Option<u16>,
}

/// A lane saved before its digits (TL-45) reads with the default; one with digits reads where they were not known
/// yet, the same lane otherwise; a saved count outside the range reads as the default.
#[test]
fn lane_digits_read_across_their_version() {
    let before = LaneDefBefore {
        track: TrackId(4),
        across_px: Some(48),
        hidden: false,
        pinned: true,
        detach: false,
        channels: Channels::Lanes,
        glyph: GroupGlyph::Hatched,
        range: RangeRule::Fixed,
        scale: CountScale::To1G,
        values: ValueScale::Log,
        look: LaneLook::Packets,
        rows: RowRule::Glyph,
        time: ItemTime::Start,
        down_px: Some(140),
    };
    let old = before.to_ww_bytes_owned().expect("encodes");
    let read = LaneDef::from_ww_bytes_owned(&old).expect("reads");
    assert_eq!((read.digits, read.digits()), (None, Digits::DEFAULT), "unset: the default");
    assert_eq!((read.track, read.down_px, read.time), (TrackId(4), Some(140), ItemTime::Start));
    let mut set = read;
    set.set_digits(Digits::new(6));
    assert_eq!(set.digits().get(), 6);
    let bytes = set.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDefBefore::from_ww_bytes_owned(&bytes).expect("reads"), before, "digits left out");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), set);
    for out in [0, Digits::MAX + 1, u8::MAX] {
        let odd = LaneDef { digits: Some(out), ..set };
        assert_eq!(
            LaneDef::from_ww_bytes_owned(&odd.to_ww_bytes_owned().expect("encodes")).expect("reads").digits(),
            Digits::DEFAULT
        );
    }
    set.set_digits(None);
    assert_eq!(set.digits, None, "back to the default");
}

/// [RangeRule] as wire w5.21 saved it, before [RangeRule::Bounds].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
enum RangeRuleBefore {
    Widen,
    Fixed,
}

/// [ValueBounds]' two values, unchecked.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
struct AnyBounds {
    lo: f64,
    hi: f64,
}

/// Given bounds read back the same; a reader of before them takes a rule it does not know and reads on, and a rule
/// saved before them reads as it was. Bounds that make no axis do not decode.
#[test]
fn a_range_rule_at_bounds_reads_across_its_version() {
    let rule = RangeRule::bounds(-0.25, 1e6).expect("bounds in order");
    let bytes = (rule, 7_u8).to_ww_bytes_owned().expect("encodes");
    assert_eq!(<(RangeRule, u8)>::from_ww_bytes_owned(&bytes).expect("reads"), (rule, 7));
    let (before, after) = <(RangeRuleBefore, u8)>::from_ww_bytes_owned(&bytes).expect("reads");
    assert!(matches!(before, RangeRuleBefore::Unknown(_)), "{before:?}");
    assert_eq!(after, 7, "what follows the rule");
    for (old, new) in [
        (RangeRuleBefore::Widen, RangeRule::Widen),
        (RangeRuleBefore::Fixed, RangeRule::Fixed),
    ] {
        assert_eq!(RangeRule::from_ww_bytes_owned(&old.to_ww_bytes_owned().expect("encodes")).expect("reads"), new);
    }
    let good = AnyBounds { lo: -0.25, hi: 1e6 }.to_ww_bytes_owned().expect("encodes");
    assert_eq!(
        ValueBounds::from_ww_bytes_owned(&good).expect("reads"),
        ValueBounds::new(-0.25, 1e6).expect("in order")
    );
    for (lo, hi) in [(1.0, 1.0), (f64::NAN, 1.0), (0.0, f64::INFINITY)] {
        let bad = AnyBounds { lo, hi }.to_ww_bytes_owned().expect("encodes");
        assert!(ValueBounds::from_ww_bytes_owned(&bad).is_err(), "{lo} to {hi}");
    }
}

/// [LaneDef] as wire w2.1 first saved it, with its digits and before [LaneDef::digits_from] and
/// [LaneDef::cursor_readout].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefDigits {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: Channels,
    glyph: GroupGlyph,
    range: RangeRule,
    scale: CountScale,
    values: ValueScale,
    look: LaneLook,
    rows: RowRule,
    time: ItemTime,
    down_px: Option<u16>,
    digits: Option<u8>,
}

/// A lane saved before its digits' counting (TL-45), its cursor readout (TRK-2) and its width (TL-157) reads with
/// their defaults, over the span, held and natural; one set otherwise keeps them, and reads where they were not known
/// yet as the same lane.
#[test]
fn lane_digits_from_and_readout_read_across_their_version() {
    let before = LaneDefDigits {
        track: TrackId(5),
        across_px: None,
        hidden: false,
        pinned: false,
        detach: false,
        channels: Channels::Auto,
        glyph: GroupGlyph::Histogram,
        range: RangeRule::Widen,
        scale: CountScale::To1M,
        values: ValueScale::Linear,
        look: LaneLook::Auto,
        rows: RowRule::Line,
        time: ItemTime::Shown,
        down_px: None,
        digits: Some(5),
    };
    let read = LaneDef::from_ww_bytes_owned(&before.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(
        (read.digits_from, read.cursor_readout, read.digits().get()),
        (DigitsFrom::Span, CursorReadout::Held, 5),
        "unset: the span, held"
    );
    let new = LaneDef::new(TrackId(5));
    assert_eq!((new.digits_from, new.cursor_readout), (DigitsFrom::Span, CursorReadout::Held));
    assert_eq!(read.width, NumberWidth::Natural, "unset: natural");
    assert_eq!((read.auto_range, read.symmetric), (AutoRange::Off, false), "unset: the range as it was (TL-308)");
    let bound = LaneDef {
        digits_from: DigitsFrom::Bound,
        cursor_readout: CursorReadout::Interpolated,
        width: NumberWidth::Fixed { padding: Padding::FigureSpace },
        ..read
    };
    let bytes = bound.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), bound);
    assert_eq!(LaneDefDigits::from_ww_bytes_owned(&bytes).expect("reads"), before, "all three left out");
}

#[test]
fn named_layouts_round_trip() {
    let mut set = LayoutsOwned { active: "debug".into(), layouts: Vec::new() };
    set.put(layout("debug"));
    set.put(layout("overview"));
    let mut changed = layout("debug");
    changed.depth_max = 0;
    set.put(changed);
    assert_eq!(set.layouts.len(), 2, "put replaces by name");
    assert_eq!(set.active().map(|l| l.depth_max), Some(0));
    assert!(set.get("overview").is_some());
    rt(&set);
}

#[test]
fn lane_settings_keep_their_order() {
    let l = layout("x");
    let order: Vec<TrackId> = l.lanes.iter().map(|r| r.track).collect();
    assert_eq!(order, [TrackId(3), TrackId(1), TrackId(2), TrackId(4)]);
    let mut l = l;
    assert!(
        !l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None, run: None }, true),
        "already folded"
    );
    assert!(l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None, run: None }, false));
}

/// A view's window survives view -> layout -> bytes -> layout -> view exactly, below one tick and far from 0.
#[test]
fn view_layout_view_round_trips() {
    let mut a = view(0.0, 1.0);
    a.go_to(Tick((1i64 << 62) + 3)).expect("goes");
    a.zoom(1e10).expect("zooms below a tick");
    assert!(a.window().span().get() < 1e-9);
    let mut l = LayoutOwned::new("saved");
    a.to_layout(&mut l);
    let back = LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("decodes");
    let mut b = view(3.0, 7.0);
    b.apply_layout(&back).expect("applies");
    assert_eq!(b.window(), a.window());
    b.apply_layout(&back).expect("applies again");
    assert_eq!(b.window(), a.window(), "no margin creeps in");

    let mut other = back.clone();
    other.reference = Some(ClockRefOwned {
        key: ClockKey(9),
        origin: ClockOrigin::Free,
        label: "host".into(),
        run: None,
    });
    assert!(matches!(b.apply_layout(&other), Err(WindowError::ClockMismatch { .. })));
}

/// A saved window must name its clock, and one with values no window has does not decode.
#[test]
fn saved_windows_are_checked() {
    let mut l = LayoutOwned::new("no clock");
    l.window = Some(SavedWindow { anchor: Tick(0), start_s: 0.0, span_s: 1.0 });
    let mut v = view(0.0, 1.0);
    assert_eq!(v.apply_layout(&l), Err(WindowError::NoReference));

    for (start_s, span_s) in [(f64::NAN, 1.0), (0.0, f64::INFINITY), (0.0, -1.0), (0.0, 0.0), (f64::MAX, f64::MAX)] {
        let mut l = LayoutOwned::new("bad");
        l.reference = Some(ClockRefOwned {
            key: ClockKey(1),
            origin: ClockOrigin::Free,
            label: "host".into(),
            run: None,
        });
        l.window = Some(SavedWindow { anchor: Tick(0), start_s, span_s });
        let bytes = l.to_ww_bytes_owned().expect("encodes");
        assert!(LayoutOwned::from_ww_bytes_owned(&bytes).is_err(), "start {start_s} span {span_s}");
    }
}

/// A boot clock's key holds the boot count: after a restart the layout still finds the clock by origin and label.
#[test]
fn the_reference_clock_survives_a_device_restart() {
    let boot = |key| {
        Clock::with_tick_resolution(ClockKey(key), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "mcu".to_owned()).expect("valid")
    };
    let window = |key| Window::new(AxisAnchor::new(ClockKey(key), Tick(0)), FloatSecs::of(10.0), FloatSecs::of(2.0)).expect("valid window");
    let before = ViewState::new(boot(11), window(11)).expect("same clock");
    let mut l = LayoutOwned::new("mcu");
    before.to_layout(&mut l);
    let l = LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("decodes");

    let mut after = ViewState::new(boot(12), window(12)).expect("same clock");
    let was = after.window();
    after.apply_layout(&l).expect("the restarted clock is the same thing counting");
    assert_eq!(after.window(), was, "the saved window counts the old boot: not shown");
    after.to_layout(&mut l.clone());

    let same = ViewState::new(boot(11), window(11)).expect("same clock");
    assert_eq!(l.reference.as_ref().map(|r| r.matches(same.clock())), Some(ClockMatch::Same));

    let mut other = ViewState::new(boot(13), window(13)).expect("same clock");
    let mut renamed = l.clone();
    renamed.reference.as_mut().expect("saved").label = "other mcu".into();
    assert!(
        matches!(other.apply_layout(&renamed), Err(WindowError::ClockMismatch { .. })),
        "another label is another clock"
    );
    // A clock with no boot in its key is only ever itself.
    let mut free = view(0.0, 1.0);
    let mut by_label = l.clone();
    by_label.reference = Some(ClockRefOwned {
        key: ClockKey(99),
        origin: ClockOrigin::Free,
        label: "host".into(),
        run: None,
    });
    assert!(matches!(free.apply_layout(&by_label), Err(WindowError::ClockMismatch { .. })));
}

#[test]
fn lanes_of_gone_tracks_are_dropped() {
    let mut l = layout("x");
    l.set_collapsed(&GroupKeyOwned::Under { track: TrackId(7) }, true);
    l.set_collapsed(&GroupKeyOwned::Under { track: TrackId(3) }, true);
    l.overlays.push(OverlayDefOwned {
        host: TrackId(8),
        layers: vec![LayerRef::current(TrackId(3))],
        host_project: None,
    });
    assert_eq!(l.drop_gone(|t| t == TrackId(2) || t == TrackId(7) || t == TrackId(8)), 1, "one lane had settings");
    assert!(l.lane(TrackId(2)).is_none() && l.lane(TrackId(3)).is_some());
    assert!(l.groups.is_empty(), "a group left with no member goes");
    assert!(
        !l.is_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None, run: None }),
        "and its fold"
    );
    assert!(l.is_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }), "paths stay");
    assert!(!l.is_collapsed(&GroupKeyOwned::Under { track: TrackId(7) }), "the fold under a gone track goes");
    assert!(l.is_collapsed(&GroupKeyOwned::Under { track: TrackId(3) }), "a kept track's fold stays");
    assert_eq!(l.overlay_of(TrackId(3)).map(|o| o.layers.len()), Some(2), "kept layers stay");
    assert!(l.overlay_of(TrackId(9)).is_none(), "an overlay left with no layer goes");
    assert!(l.overlay_of(TrackId(8)).is_none(), "and one on a gone host");
    assert!(l.overlay_of(TrackId(6)).is_some(), "one made empty stays: it takes out hinted layers");
    assert_eq!(l.drop_gone(|_| false), 0);
}

/// [LaneDef] as wire w5.1 saved it, before [LaneDef::sync_off].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefForm {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: Channels,
    glyph: GroupGlyph,
    range: RangeRule,
    scale: CountScale,
    values: ValueScale,
    look: LaneLook,
    rows: RowRule,
    time: ItemTime,
    down_px: Option<u16>,
    digits: Option<u8>,
    digits_from: DigitsFrom,
    cursor_readout: CursorReadout,
    width: NumberWidth,
    colour: Option<eventfull_view::colour::LaneColour>,
    form: eventfull_view::icons::LaneForm,
}

/// A lane saved before its sync lock reads as locked (TL-165); one turned off reads back off.
#[test]
fn a_lane_saved_before_its_sync_lock_is_locked() {
    let new = LaneDef::new(TrackId(5));
    assert!(new.sync_locked(), "a new lane is sync-locked");
    let old = LaneDefForm {
        track: TrackId(5),
        across_px: None,
        hidden: false,
        pinned: false,
        detach: false,
        channels: Channels::Auto,
        glyph: GroupGlyph::Histogram,
        range: RangeRule::Widen,
        scale: CountScale::To1M,
        values: ValueScale::Linear,
        look: LaneLook::Auto,
        rows: RowRule::Line,
        time: ItemTime::Shown,
        down_px: None,
        digits: None,
        digits_from: DigitsFrom::Span,
        cursor_readout: CursorReadout::Held,
        width: NumberWidth::Natural,
        colour: None,
        form: eventfull_view::icons::LaneForm::Auto,
    };
    let bytes = old.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), new);
    let free = LaneDef { sync_off: true, ..new };
    let bytes = free.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), free);
    assert_eq!(LaneDefForm::from_ww_bytes_owned(&bytes).expect("reads"), old, "an older reader leaves it out");
}

/// [LaneDef] as wire w5.16 saved it, before [LaneDef::project].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefW515 {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: Channels,
    glyph: GroupGlyph,
    range: RangeRule,
    scale: CountScale,
    values: ValueScale,
    look: LaneLook,
    rows: RowRule,
    time: ItemTime,
    down_px: Option<u16>,
    digits: Option<u8>,
    digits_from: DigitsFrom,
    cursor_readout: CursorReadout,
    width: NumberWidth,
    colour: Option<eventfull_view::colour::LaneColour>,
    form: eventfull_view::icons::LaneForm,
    sync_off: bool,
    icons_px: Option<u16>,
    rows_max: Option<u16>,
    rows_open: bool,
}

/// [LayerRef] as wire w5.16 saved it, before [LayerRef::project].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LayerRefW515 {
    track: TrackId,
    run: Option<RunId>,
}

/// [eventfull_view::OverlayDef] as wire w5.16 saved it, before its host's project.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
struct OverlayDefW515<'i> {
    host: TrackId,
    layers: RefVec<'i, LayerRefW515>,
}

/// [eventfull_view::Layout] as wire w5.16 saved it, before [LayoutOwned::apart] and the projects of its lanes.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
struct LayoutW515<'i> {
    name: &'i str,
    reference: Option<eventfull_view::ClockRef<'i>>,
    window: Option<SavedWindow>,
    lanes: RefVec<'i, LaneDefW515>,
    groups: RefVec<'i, eventfull_view::GroupDef<'i>>,
    collapsed: RefVec<'i, eventfull_view::GroupKey<'i>>,
    overlays: RefVec<'i, OverlayDefW515<'i>>,
    depth_max: u8,
    nest_max: u8,
    ruler_style: eventfull_view::ruler::RulerStyle,
    overlay: eventfull_view::overlay::OverlaySettings,
    arrangement: eventfull_view::arrange::WindowSettings,
    cursor_snap: CursorSnap,
    follow: eventfull_view::FollowStyle,
    views: RefVec<'i, eventfull_view::ViewDef<'i>>,
    pick_min_px: Option<u8>,
}

/// `l` as a w5.16 writer holds it: what it knew of each lane.
fn as_w515(l: &LayoutOwned) -> LayoutW515Owned {
    let lane = |d: &LaneDef| LaneDefW515 {
        track: d.track,
        across_px: d.across_px,
        hidden: d.hidden,
        pinned: d.pinned,
        detach: d.detach,
        channels: d.channels,
        glyph: d.glyph,
        range: d.range,
        scale: d.scale,
        values: d.values,
        look: d.look,
        rows: d.rows,
        time: d.time,
        down_px: d.down_px,
        digits: d.digits,
        digits_from: d.digits_from,
        cursor_readout: d.cursor_readout,
        width: d.width,
        colour: d.colour,
        form: d.form,
        sync_off: d.sync_off,
        icons_px: d.icons_px,
        rows_max: d.rows_max,
        rows_open: d.rows_open,
    };
    let overlay = |o: &OverlayDefOwned| OverlayDefW515Owned {
        host: o.host,
        layers: o.layers.iter().map(|r| LayerRefW515 { track: r.track, run: r.run }).collect(),
    };
    LayoutW515Owned {
        name: l.name.clone(),
        reference: l.reference.clone(),
        window: l.window,
        lanes: l.lanes.iter().map(lane).collect(),
        groups: l.groups.clone(),
        collapsed: l.collapsed.clone(),
        overlays: l.overlays.iter().map(overlay).collect(),
        depth_max: l.depth_max,
        nest_max: l.nest_max,
        ruler_style: l.ruler_style,
        overlay: l.overlay,
        arrangement: l.arrangement,
        cursor_snap: l.cursor_snap,
        follow: l.follow,
        views: l.views.clone(),
        pick_min_px: l.pick_min_px,
    }
}

/// A layout saved at w5.16 reads with every lane merged and no project kept apart (TRK-21); one keeping projects apart
/// reads at w5.16 without them, its lanes and overlays otherwise the same.
#[test]
fn a_layout_saved_before_lanes_per_project_reads() {
    let merged = layout("w5.16");
    let old = as_w515(&merged).to_ww_bytes_owned().expect("encodes");
    let read = LayoutOwned::from_ww_bytes_owned(&old).expect("reads");
    assert_eq!(read, merged);
    assert!(read.apart().is_empty(), "nothing kept apart");
    assert!(read.lanes.iter().all(|d| d.project.is_none()), "every lane the merged one");

    let (a, b) = (ProjectId([0xa; 16]), ProjectId([0xb; 16]));
    let mut apart = merged.clone();
    assert!(apart.set_apart(a, true) && apart.set_apart(b, true));
    apart.lane_mut(LaneTrack::apart(TrackId(3), a)).hidden = true;
    apart.overlays.push(OverlayDefOwned {
        host: TrackId(3),
        layers: vec![LayerRef::of(LaneTrack::apart(TrackId(3), b))],
        host_project: Some(a),
    });
    rt(&apart);
    let new = apart.to_ww_bytes_owned().expect("encodes");
    assert_eq!(
        LayoutW515Owned::from_ww_bytes_owned(&new).expect("an older reader reads it"),
        as_w515(&apart),
        "projects left out"
    );
}

/// Each choice of the levels a heat map shows reads back from a saved lane (TL-294); a lane without one follows the
/// view's default.
#[test]
fn a_lanes_shown_levels_read_back() {
    use eventfull_view::heatmap::{LevelSpan, LevelsShown};
    let mut lane = LaneDef::new(TrackId(4));
    assert_eq!(lane.levels(), None, "follows the default");
    let span = LevelsShown::Span(LevelSpan::new(80));
    for levels in [Some(LevelsShown::All), Some(span), Some(LevelsShown::Quietest), None] {
        lane.set_levels(levels);
        let bytes = lane.to_ww_bytes_owned().expect("encodes");
        assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads").levels(), levels);
    }
}

/// What a lane's value range follows and its symmetry are kept with the layout (TL-308).
#[test]
fn a_lane_s_value_range_mode_round_trips() {
    let mut l = layout("ranges");
    for (track, auto, symmetric) in [(3, AutoRange::MinMax, true), (4, AutoRange::Round, false)] {
        let d = l.lane_mut(TrackId(track));
        (d.auto_range, d.symmetric) = (auto, symmetric);
    }
    rt(&l);
}

/// An XY view's look reads back by its name, a view not listed draws lines, and a layout saved before the looks reads
/// (TL-329).
#[test]
fn an_xy_view_s_look_reads_back() {
    use eventfull_view::xy::{PERSISTENCE_CHOICES, XyLook, XyStyle};
    let plain = layout("lines");
    let old = as_w515(&plain).to_ww_bytes_owned().expect("encodes");
    let read = LayoutOwned::from_ww_bytes_owned(&old).expect("reads");
    assert_eq!(read.xy_look("pwm"), XyLook::default());
    for persistence in PERSISTENCE_CHOICES {
        let look = XyLook { style: XyStyle::Phosphor, persistence, ..XyLook::default() };
        let mut l = plain.clone();
        l.set_xy_look("pwm", XyLook::default());
        l.set_xy_look("pwm", look);
        rt(&l);
        let read = LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("reads");
        assert_eq!((read.xy_look("pwm"), read.xy_look("other"), read.xy.len()), (look, XyLook::default(), 1));
    }
}

/// A view's screen, its glass and its selection switch read back with the layout; one saved without them, or with a screen
/// of a later build, reads as the default (TL-361).
#[test]
fn an_xy_view_s_screen_reads_back() {
    use eventfull_view::xy::{XyDefOwned, XyLook, XyScreen};
    let read = |l: &LayoutOwned| LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("reads");
    let mut l = layout("scope");
    for screen in XyScreen::ALL {
        for (glass, selection) in [(0, true), (50, false), (100, true)] {
            let look = XyLook { screen, glass, selection, ..XyLook::default() };
            l.set_xy_look("iq", look);
            assert_eq!(read(&l).xy_look("iq"), look);
        }
    }
    let mut later = XyDefOwned::new("iq", XyLook::default());
    (later.screen, later.glass) = (XyScreen::Unknown(15), 255);
    assert_eq!(later.look(), XyLook { glass: 100, ..XyLook::default() });
    let old = XyLook::default();
    assert_eq!((old.screen, old.glass, old.selection), (XyScreen::AsTube, 0, true), "as before");
}

/// A view's tube and grid read back with the layout, the grid's strength and level too; one saved with nothing of them
/// reads as the path's own colour without a grid (TL-355).
#[test]
fn an_xy_view_s_tube_and_grid_read_back() {
    use eventfull_view::xy::{GRID_STRENGTH, XyDefOwned, XyGrid, XyGridLook, XyLook, XyModulation, XyTube};
    let read = |l: &LayoutOwned| LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("reads");
    let mut l = layout("scope");
    for tube in XyTube::ALL {
        for kind in XyGrid::ALL {
            for modulation in XyModulation::ALL {
                let grid = XyGridLook { kind, strength: 75, modulation, level: Some(0.25) };
                let look = XyLook { grid, ..XyLook::default().with_tube(tube) };
                l.set_xy_look("iq", look);
                assert_eq!(read(&l).xy_look("iq"), look);
            }
        }
    }
    let mut later = XyDefOwned::new("iq", XyLook::default());
    (later.tube, later.grid, later.modulation) = (XyTube::Unknown(15), XyGrid::Unknown(15), XyModulation::Unknown(15));
    (later.grid_strength, later.constellation_level) = (GRID_STRENGTH, Some(-1.0));
    assert_eq!(later.look(), XyLook::default(), "what a later build saved reads as the default");
}

/// A layout names a clock as the project does in memory; a file holds the key and the run, whatever the name was.
#[test]
fn a_saved_layout_names_a_clock_by_key_and_run() {
    use eventfull_store::{RunOptions, Store, StoreOptions};
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let begin = |name: &str, exponent| {
        let rate = Rate::new(Magnitude::pow10(exponent));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into());
        let record = crate::heatmap_levels::record(name);
        let mut w = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
        w.add_clock(&clock.expect("a clock")).expect("added");
        w
    };
    let (first, second) = (begin("first", 9), begin("second", 6));
    let names = store.clock_names();
    let slow = names.name(second.id(), ClockKey(1));
    assert_ne!(slow, names.name(first.id(), ClockKey(1)));

    let mut l = layout("two clocks");
    let shown = |key| ClockRefOwned { key, origin: ClockOrigin::Boot, label: "host".into(), run: None };
    let folded = |clock, run| GroupKeyOwned::User { name: "power".into(), clock: Some(clock), run };
    l.reference = Some(shown(slow));
    l.set_collapsed(&folded(slow, None), true);
    l.set_collapsed(&folded(ClockKey(1), None), true);
    let before = l.clone();
    l.save_clocks(&names);
    let saved = l.reference.as_ref().expect("a clock");
    assert_eq!((saved.key, saved.run), (ClockKey(1), Some(second.id())));
    assert!(l.is_collapsed(&folded(ClockKey(1), Some(second.id()))), "{:?}", l.collapsed);
    assert!(l.is_collapsed(&folded(ClockKey(1), Some(first.id()))), "the first run's clock too");
    rt(&l);
    assert_eq!(l.clocks.len(), 2, "what each clock is, once");
    let saved = l.clone();
    l.load_clocks(&names);
    assert_eq!(l, before, "shown again as it was");
    // a project without the runs, where a recording has the key at another rate: on no clock, and saved as it was
    let elsewhere = Store::open(&root.path().join("other.wwt"), StoreOptions::deterministic()).expect("a store");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(3)), "host".into());
    let record = crate::heatmap_levels::record("third");
    let mut third = elsewhere.begin_run(&record, RunOptions::deterministic()).expect("a run");
    third.add_clock(&clock.expect("a clock")).expect("added");
    let mut there = saved.clone();
    there.load_clocks(&elsewhere.clock_names());
    assert_eq!(there.reference, saved.reference, "never by the key alone");
    there.save_clocks(&elsewhere.clock_names());
    assert_eq!(there, saved);
}

/// The layout `debug`, saved by eventfull 0.132 on egui 0.36.
const SAVED_ON_EGUI_0_36: &[u8] = include_bytes!("../saved/layout_w5.bin");

/// A layout file written before the move to egui 0.38 opens whole.
#[test]
fn a_layout_saved_on_egui_0_36_opens() {
    let read = LayoutOwned::from_ww_bytes_owned(SAVED_ON_EGUI_0_36).expect("opens");
    assert_eq!(read, layout("debug"));
}
