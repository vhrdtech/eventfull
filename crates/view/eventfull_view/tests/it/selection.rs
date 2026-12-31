//! A selection limited to some tracks, extended, and turned from items into a range and back (IX-2).

use eventfull_core::{ItemRef, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::events::EventLayers;
use eventfull_view::{SELECTION_ITEMS_MAX, Selection, SelectionError, ViewContext};

use crate::{item, view};

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

#[test]
fn a_range_on_some_tracks_covers_only_them() {
    let s = Selection::range_on(span(10, 20), [TrackId(3), TrackId(1), TrackId(3)]);
    assert_eq!(s.tracks(), Some(&[TrackId(1), TrackId(3)][..]), "sorted and unique");
    assert!(s.covers(TrackId(1)) && s.covers(TrackId(3)));
    assert!(!s.covers(TrackId(2)));
    let every = [TrackId(1), TrackId(2), TrackId(3)];
    assert_eq!(s.covered(&every).collect::<Vec<_>>(), [TrackId(1), TrackId(3)]);
    let all = Selection::range_only(span(10, 20));
    assert_eq!(all.tracks(), None, "a range over every track");
    assert_eq!(all.covered(&every).count(), 3);
    assert!(Selection::range_on(span(10, 20), []).is_empty(), "no tracks select nothing");
    assert!(!Selection::item(item(1, 1)).covers(TrackId(1)), "no range covers nothing");
}

#[test]
fn shift_extends_the_range_by_its_nearer_end_and_adds_the_track() {
    let s = Selection::range_on(span(100, 200), [TrackId(1)]);
    let later = s.extended_to(Tick(260), Tick(0), [TrackId(2)]);
    assert_eq!(later.range(), Some(span(100, 260)), "the end nearer 260 moves");
    assert_eq!(later.tracks(), Some(&[TrackId(1), TrackId(2)][..]));
    let earlier = later.extended_to(Tick(120), Tick(0), [TrackId(1)]);
    assert_eq!(earlier.range(), Some(span(120, 260)), "the start is nearer 120");
    let fresh = Selection::item(item(5, 1)).extended_to(Tick(40), Tick(90), [TrackId(5)]);
    assert_eq!(fresh.range(), Some(span(40, 90)), "no range: from the anchor");
    assert_eq!(fresh.tracks(), Some(&[TrackId(5)][..]));
    assert_eq!(fresh.items(), &[item(5, 1)], "the items stay");
    let every = Selection::range_only(span(0, 10)).extended_to(Tick(30), Tick(0), [TrackId(4)]);
    assert_eq!(every.tracks(), None, "a range over every track stays over every track");
}

#[test]
fn items_are_added_toggled_and_kept_sorted() {
    let s = Selection::item(item(1, 5)).with_items([item(1, 2), item(1, 5), item(2, 0)]);
    assert_eq!(s.items(), &[item(1, 2), item(1, 5), item(2, 0)]);
    let s = s.toggled(item(1, 5)).toggled(item(1, 3));
    assert_eq!(s.items(), &[item(1, 2), item(1, 3), item(2, 0)]);
}

#[test]
fn items_become_a_range_on_their_tracks_and_back() {
    let spans = |i: &ItemRef| Ok(span(i.ordinal.cast_signed() * 10, i.ordinal.cast_signed() * 10 + 5));
    let s = Selection::new([item(1, 2), item(1, 3), item(1, 4), item(2, 7)], None);
    let r = s.items_as_range(spans).expect("spans known");
    assert_eq!(r.range(), Some(span(20, 75)), "the hull of the items' spans");
    assert_eq!(r.tracks(), Some(&[TrackId(1), TrackId(2)][..]), "on their tracks");
    assert_eq!(r.items(), &[], "the items let go");
    let every = [TrackId(1), TrackId(2), TrackId(3)];
    let back = r
        .range_as_items(every, |t, sp, _| {
            assert_eq!(sp, span(20, 75));
            let n = if t == TrackId(1) { 2..8 } else { 7..8 };
            Ok(n.map(|o| item(t.0, o)).collect())
        })
        .expect("the range's items");
    assert_eq!(back.items().len(), 7, "track 3 is not asked");
    assert_eq!(back.range(), None);
    assert!(matches!(Selection::default().items_as_range(spans), Err(SelectionError::NoItems)));
    let unknown = Selection::item(item(9, 9)).items_as_range(|i| Err(SelectionError::Unknown(*i)));
    assert!(matches!(unknown, Err(SelectionError::Unknown(i)) if i == item(9, 9)));
    let many = Selection::range_only(span(0, 1)).range_as_items(every, |t, _, room| Ok((0..=room as u64).map(|o| item(t.0, o)).collect()));
    assert!(matches!(many, Err(SelectionError::TooManyItems { max: SELECTION_ITEMS_MAX })));
}

#[test]
fn a_track_s_items_in_a_span_and_an_item_s_span_read_from_the_store() {
    let s = SampleStore::new(5).expect("sample store");
    let frames = s.tracks[0];
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, frames).expect("event reads");
    let layers = EventLayers::from(&reads);
    let first = eventfull_view::span_of(layers, 10).expect("reads").expect("item 10");
    let last = eventfull_view::span_of(layers, 20).expect("reads").expect("item 20");
    let within = span(first.start().0, last.start().0);
    let got = eventfull_view::items_in(layers, within, 1000).expect("reads").expect("fits");
    assert_eq!(got.start, 10, "from the first item starting in the span");
    assert!(got.end > 20, "to the last, at the span's end: {got:?}");
    assert_eq!(eventfull_view::span_of(layers, got.end - 1).expect("reads").expect("item").start(), last.start());
    let after = eventfull_view::span_of(layers, got.end).expect("reads").expect("an item after");
    assert!(after.start() > last.start(), "and none after it");
    assert_eq!(eventfull_view::items_in(layers, within, 3).expect("reads"), None, "more than the most");
}

#[test]
fn linked_views_share_a_range_on_some_tracks() {
    let ctx = ViewContext::new(eventfull_time::ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.select(Selection::range_on(span(5, 9), [TrackId(2), TrackId(4)]));
    assert!(b.sync());
    assert_eq!(b.selection().tracks(), Some(&[TrackId(2), TrackId(4)][..]));
}
