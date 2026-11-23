//! The saved layout round-trips through shrink_wrap (API-2).

use core::fmt::Debug;

use eventfull_core::TrackId;
use eventfull_time::{ClockKey, Tick};
use eventfull_view::events::GroupGlyph;
use eventfull_view::series::{Channels, RangeRule, ValueScale};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LaneDef, LayoutOwned, LayoutsOwned, SavedWindow, WindowError};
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
    l.reference = Some(ClockKey(1));
    l.window = Some(SavedWindow { anchor: Tick(-5), start_s: 0.25, span_s: 1e-3 });
    l.lane_mut(TrackId(3)).across_px = Some(48);
    l.lane_mut(TrackId(1)).hidden = true;
    l.lane_mut(TrackId(2)).pinned = true;
    l.lane_mut(TrackId(3)).channels = Channels::Lanes;
    l.lane_mut(TrackId(4)).glyph = GroupGlyph::Hatched;
    l.lane_mut(TrackId(4)).range = RangeRule::Fixed;
    l.lane_mut(TrackId(4)).values = ValueScale::Log;
    l.groups.push(GroupDefOwned { name: "power".into(), members: vec![TrackId(7), TrackId(8)] });
    l.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, true);
    l.depth_max = 2;
    l.overlay.on = true;
    l.overlay.levels = false;
    l
}

#[test]
fn layout_round_trips() {
    rt(&layout("debug"));
    rt(&LayoutOwned::new("empty"));
    rt(&LaneDef::new(TrackId(u64::MAX)));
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
    assert!(!l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, true), "already folded");
    assert!(l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, false));
}

/// A view's window survives view -> layout -> bytes -> layout -> view exactly, below one tick and far from 0.
#[test]
fn view_layout_view_round_trips() {
    let mut a = view(0.0, 1.0);
    a.go_to(Tick((1i64 << 62) + 3)).expect("goes");
    a.zoom(1e10).expect("zooms below a tick");
    assert!(a.window().span_s() < 1e-9);
    let mut l = LayoutOwned::new("saved");
    a.to_layout(&mut l);
    let back = LayoutOwned::from_ww_bytes_owned(&l.to_ww_bytes_owned().expect("encodes")).expect("decodes");
    let mut b = view(3.0, 7.0);
    b.apply_layout(&back).expect("applies");
    assert_eq!(b.window(), a.window());
    b.apply_layout(&back).expect("applies again");
    assert_eq!(b.window(), a.window(), "no margin creeps in");

    let mut other = back.clone();
    other.reference = Some(ClockKey(9));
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
        l.reference = Some(ClockKey(1));
        l.window = Some(SavedWindow { anchor: Tick(0), start_s, span_s });
        let bytes = l.to_ww_bytes_owned().expect("encodes");
        assert!(LayoutOwned::from_ww_bytes_owned(&bytes).is_err(), "start {start_s} span {span_s}");
    }
}
