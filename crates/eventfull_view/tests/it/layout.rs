//! The saved layout round-trips through shrink_wrap (API-2).

use core::fmt::Debug;

use eventfull_core::TrackId;
use eventfull_time::ClockKey;
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayoutOwned, LayoutsOwned, RowDef};
use shrink_wrap::prelude::*;

use crate::span;

fn rt<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + Debug>(value: &T) {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    let back = T::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(&back, value);
    assert_eq!(back.to_ww_bytes_owned().expect("encodes again"), bytes, "one encoding per value");
}

fn layout(name: &str) -> LayoutOwned {
    let mut l = LayoutOwned::new(name);
    l.reference = Some(ClockKey(1));
    l.window = Some(span(-5, 1_000_000));
    l.row_mut(TrackId(3)).across_px = Some(48);
    l.row_mut(TrackId(1)).hidden = true;
    l.row_mut(TrackId(2)).pinned = true;
    l.groups.push(GroupDefOwned { name: "power".into(), members: vec![TrackId(7), TrackId(8)] });
    l.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, true);
    l.depth_max = 2;
    l
}

#[test]
fn layout_round_trips() {
    rt(&layout("debug"));
    rt(&LayoutOwned::new("empty"));
    rt(&RowDef::new(TrackId(u64::MAX)));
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
fn row_settings_keep_their_order() {
    let l = layout("x");
    let order: Vec<TrackId> = l.rows.iter().map(|r| r.track).collect();
    assert_eq!(order, [TrackId(3), TrackId(1), TrackId(2)]);
    let mut l = l;
    assert!(!l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, true), "already folded");
    assert!(l.set_collapsed(&GroupKeyOwned::User { name: "power".into() }, false));
}
