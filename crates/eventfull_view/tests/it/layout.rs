//! The saved layout round-trips through shrink_wrap (API-2).

use core::fmt::Debug;

use eventfull_core::{RunId, TrackId};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
use eventfull_view::events::{CountScale, GroupGlyph, ItemTime};
use eventfull_view::packets::{LaneLook, RowRule};
use eventfull_view::series::{Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, Padding, RangeRule, ValueScale};
use eventfull_view::snap::CursorSnap;
use eventfull_view::{
    ClockMatch, ClockRefOwned, GroupDefOwned, GroupKeyOwned, LaneDef, LayerRef, LayoutOwned, LayoutsOwned, OverlayDefOwned, SavedWindow,
    ViewState, Window, WindowError,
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
    l.lane_mut(TrackId(4)).set_digits(Digits::new(5));
    l.groups.push(GroupDefOwned {
        name: "power".into(),
        members: vec![TrackId(7), TrackId(8)],
        views: Vec::new(),
    });
    l.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None }, true);
    let run = Some(RunId { record: [5; 16], nonce: 9 });
    l.overlays.push(OverlayDefOwned {
        host: TrackId(3),
        layers: vec![LayerRef::current(TrackId(5)), LayerRef { track: TrackId(3), run }],
    });
    l.overlays.push(OverlayDefOwned { host: TrackId(9), layers: vec![LayerRef::current(TrackId(2))] });
    l.overlays.push(OverlayDefOwned { host: TrackId(6), layers: Vec::new() });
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
    assert!(!l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None }, true), "already folded");
    assert!(l.set_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None }, false));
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
    });
    assert!(matches!(free.apply_layout(&by_label), Err(WindowError::ClockMismatch { .. })));
}

#[test]
fn lanes_of_gone_tracks_are_dropped() {
    let mut l = layout("x");
    l.set_collapsed(&GroupKeyOwned::Under { track: TrackId(7) }, true);
    l.set_collapsed(&GroupKeyOwned::Under { track: TrackId(3) }, true);
    l.overlays.push(OverlayDefOwned { host: TrackId(8), layers: vec![LayerRef::current(TrackId(3))] });
    assert_eq!(l.drop_gone(|t| t == TrackId(2) || t == TrackId(7) || t == TrackId(8)), 1, "one lane had settings");
    assert!(l.lane(TrackId(2)).is_none() && l.lane(TrackId(3)).is_some());
    assert!(l.groups.is_empty(), "a group left with no member goes");
    assert!(!l.is_collapsed(&GroupKeyOwned::User { name: "power".into(), clock: None }), "and its fold");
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
