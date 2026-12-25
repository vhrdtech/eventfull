//! Views sharing a context (API-1).

use eventfull_time::{ClockKey, FloatSecs, Tick};
use eventfull_view::{LinkError, Selection, ViewContext, Viewport};

use crate::{close, item, view};

#[test]
fn two_views_follow_one_context_both_ways() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(5.0, 2.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    assert!(close(b.window().start().get(), 0.0), "b joins a's window");

    let vp = Viewport::new(800.0).expect("positive");
    a.pan_px(400.0, vp).expect("pans");
    a.set_cursor(Some(Tick(700_000_000)));
    assert!(b.sync(), "b sees a change");
    assert!(close(b.window().start().get(), 0.5));
    assert_eq!(b.cursor(), Some(Tick(700_000_000)));
    assert!(!b.sync(), "nothing new");

    b.zoom(2.0).expect("zooms");
    b.select(Selection::item(item(3, 1)));
    b.set_hover(Some(item(3, 2)));
    assert!(a.sync(), "and back");
    assert!(close(a.window().span().get(), 0.5));
    assert_eq!(a.selection().items(), &[item(3, 1)]);
    assert_eq!(a.hover(), Some(item(3, 2)));
}

#[test]
fn pinned_view_keeps_its_range_and_shares_the_cursor() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut overview = view(0.0, 100.0);
    let mut detail = view(0.0, 1.0);
    overview.set_pinned(true);
    detail.link(&ctx).expect("same clock");
    overview.link(&ctx).expect("same clock");
    assert!(close(overview.window().span().get(), 100.0), "pinned at link time");

    detail.zoom(10.0).expect("zooms");
    detail.set_cursor(Some(Tick(42)));
    assert!(overview.sync());
    assert!(close(overview.window().span().get(), 100.0), "the pinned view keeps its range");
    assert_eq!(overview.cursor(), Some(Tick(42)), "but shows the shared cursor");

    overview.zoom(2.0).expect("zooms");
    assert!(!detail.sync(), "a pinned view's window stays its own");
    assert!(close(detail.window().span().get(), 0.1));

    overview.set_pinned(false);
    assert!(close(overview.window().span().get(), 0.1), "unpinned, it follows again");
}

#[test]
fn version_moves_only_on_change() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    let v = ctx.version();
    a.set_cursor(None);
    assert_eq!(ctx.version(), v, "same value, no new version");
    let host = ctx.update(|s| s.cursor = Some(Tick(9))).expect("same clock");
    assert_eq!(host, v + 1);
    assert!(a.sync());
    assert_eq!(a.cursor(), Some(Tick(9)), "the host drives the view");
    assert!(ctx.same(a.context().expect("linked")));
}

#[test]
fn concurrent_writes_are_not_lost() {
    // b changes the cursor; before b syncs, a writes the hover: b still takes a's change in
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.set_hover(Some(item(1, 1)));
    b.set_cursor(Some(Tick(5)));
    assert!(b.sync());
    assert_eq!(b.hover(), Some(item(1, 1)));
    assert!(a.sync());
    assert_eq!(a.cursor(), Some(Tick(5)));
}

#[test]
fn another_clock_does_not_link() {
    let ctx = ViewContext::new(ClockKey(2));
    let mut a = view(0.0, 1.0);
    assert_eq!(a.link(&ctx), Err(LinkError::ClockMismatch { view: ClockKey(1), context: ClockKey(2) }));
    let w = eventfull_view::Window::new(eventfull_time::AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0))
        .expect("valid");
    assert!(ctx.update(|s| s.window = Some(w)).is_err(), "a window on another clock is refused");
}

/// A window from the context goes through the view's own limits, and the view does not push its fit back.
#[test]
fn adopted_windows_keep_the_view_limits() {
    use eventfull_view::ViewSettings;
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1e8);
    a.link(&ctx).expect("same clock");
    let mut b = view(0.0, 1.0);
    b.set_settings(ViewSettings::new(FloatSecs::of(1e-12), Some(FloatSecs::of(10.0)), 2.0, 0.05).expect("valid"))
        .expect("applies");
    b.link(&ctx).expect("same clock");
    assert!(b.window().span().get() <= 10.0, "link: {}", b.window().span().get());
    let before = ctx.version();
    a.zoom(0.5).expect("zooms out");
    assert!(b.sync());
    assert!(b.window().span().get() <= 10.0, "sync: {}", b.window().span().get());
    assert_eq!(ctx.version(), before + 1, "b pushed nothing back");
    assert!(ctx.get().1.window.is_some_and(|w| close(w.span().get(), 2e8)));

    b.set_pinned(true);
    b.set_pinned(false);
    assert!(b.window().span().get() <= 10.0, "unpin: {}", b.window().span().get());
}

/// Only the view that set the hover clears it: a view the pointer is not over leaves another's hover alone.
#[test]
fn hover_belongs_to_the_view_that_set_it() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.set_hover(Some(item(1, 1)));
    let v = ctx.version();
    b.set_hover(None);
    assert_eq!(ctx.version(), v, "b's None changes nothing");
    assert!(b.sync());
    assert_eq!(b.hover(), Some(item(1, 1)));
    a.set_hover(None);
    assert!(b.sync());
    assert_eq!(b.hover(), None);
}

/// A sync with nothing new copies nothing, however large the selection.
#[test]
fn a_sync_without_change_allocates_nothing() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.select(Selection::new((0..100_000).map(|i| item(1, i)), None));
    assert!(b.sync());
    assert_eq!(b.selection().items().len(), 100_000);
    let before = crate::alloc::count();
    for _ in 0..100 {
        assert!(!b.sync());
    }
    assert_eq!(crate::alloc::count(), before, "no allocation in a sync without change");
    let before = crate::alloc::count();
    a.set_cursor(Some(Tick(5)));
    assert!(b.sync());
    assert_eq!(crate::alloc::count(), before, "a change copies the selection by reference");
}

/// A view that unlinks, goes away or is copied: its hover leaves with it, and a copy owns none of the original's.
#[test]
fn hover_leaves_with_its_view() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.set_hover(Some(item(1, 1)));
    b.set_hover(None);
    assert_eq!(b.hover(), Some(item(1, 1)), "b shows a's hover at once");

    a.unlink();
    assert_eq!(ctx.get().1.hover, None, "unlink");
    a.link(&ctx).expect("same clock");
    a.set_hover(Some(item(1, 2)));
    drop(a);
    assert_eq!(ctx.get().1.hover, None, "drop");

    b.set_hover(Some(item(2, 2)));
    let mut c = b.clone();
    c.set_hover(None);
    assert_eq!(ctx.get().1.hover.map(|h| h.item), Some(item(2, 2)), "a copy leaves the original's hover");
    drop(c);
    assert_eq!(ctx.get().1.hover.map(|h| h.item), Some(item(2, 2)), "nor does dropping the copy");
}

/// A host closure that panics changes nothing, and every view goes on working.
#[test]
fn a_panicking_update_changes_nothing() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    a.set_cursor(Some(Tick(5)));
    let (version, before) = ctx.get();
    let c = ctx.clone();
    let r = std::panic::catch_unwind(move || {
        c.update(|s| {
            s.cursor = Some(Tick(9));
            panic!("host bug");
        })
        .expect("never returns: the closure panics");
    });
    assert!(r.is_err());
    assert_eq!(ctx.get(), (version, before));
    a.set_cursor(Some(Tick(6)));
    assert_eq!(ctx.get().1.cursor, Some(Tick(6)));
}

#[test]
fn retain_drops_gone_items_from_selection_and_hover() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    let range = eventfull_time::TickSpan::new(Tick(1), Tick(9)).expect("ordered");
    a.select(Selection::new([item(3, 1), item(3, 2), item(3, 3)], Some(range)));
    a.set_hover(Some(item(3, 2)));
    assert!(b.sync());

    assert!(!ctx.retain_items(|_| true), "nothing dropped, nothing changed");
    let v = ctx.version();
    assert!(ctx.retain_items(|i| i.ordinal != 2), "the host drops one item");
    assert_eq!(ctx.version(), v + 1);
    assert!(b.sync());
    assert_eq!(b.selection().items(), &[item(3, 1), item(3, 3)]);
    assert_eq!(b.selection().range(), Some(range), "the range stays");
    assert_eq!(b.hover(), None, "the hovered item went");

    assert!(b.retain_items(|i| i.ordinal == 3), "a view does the same");
    assert_eq!(b.selection().items(), &[item(3, 3)]);
    assert!(a.sync());
    assert_eq!(a.selection().items(), &[item(3, 3)], "and the context follows");
    assert!(!b.retain_items(|_| true));
}

#[test]
fn retain_on_an_unlinked_view() {
    let mut a = view(0.0, 1.0);
    a.select(Selection::new([item(3, 1), item(3, 2)], None));
    a.set_hover(Some(item(3, 1)));
    assert!(a.retain_items(|i| i.ordinal == 2));
    assert_eq!(a.selection().items(), &[item(3, 2)]);
    assert_eq!(a.hover(), None);
}

/// The time under one view's pointer reaches the others (IX-1); only the view that set it clears it, and a view sees
/// its own apart from another's.
#[test]
fn the_skim_belongs_to_the_view_that_set_it() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut a = view(0.0, 1.0);
    let mut b = view(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link(&ctx).expect("same clock");
    a.set_skim(Some(Tick(5)));
    assert!(b.sync());
    assert_eq!(b.skim(), Some(Tick(5)));
    assert_eq!(b.skim_elsewhere(), Some(Tick(5)), "a's pointer, shown by b");
    assert_eq!(a.skim_elsewhere(), None, "a's own pointer is where it points");

    let v = ctx.version();
    b.set_skim(None);
    assert_eq!(ctx.version(), v, "b leaving clears nothing it did not set");
    a.set_skim(None);
    assert!(b.sync());
    assert_eq!(b.skim(), None);

    a.set_skim(Some(Tick(9)));
    drop(a);
    assert!(b.sync());
    assert_eq!(b.skim(), None, "a view going away takes its skim with it");

    ctx.update(|s| s.skim = Some(eventfull_view::Skim { at: Tick(3), by: None })).expect("updates");
    assert!(b.sync());
    assert_eq!(b.skim_elsewhere(), Some(Tick(3)), "the host's skim shows in every view");
}

/// A view without a time window links through a `ViewLink` of its own: it takes in what views change and pushes its
/// cursor and skim back.
#[test]
fn a_view_link_takes_and_pushes() {
    use eventfull_view::ViewLink;
    let ctx = ViewContext::new(ClockKey(1));
    let mut timeline = view(0.0, 1.0);
    timeline.link(&ctx).expect("same clock");
    let mut xy = ViewLink::new(&ctx);
    assert!(xy.take().is_none(), "linked with the state as it is");

    timeline.set_cursor(Some(Tick(70)));
    let shared = xy.take().expect("a change");
    assert_eq!(shared.cursor, Some(Tick(70)));

    xy.push(|s| s.cursor = Some(Tick(80)));
    assert!(xy.take().is_none(), "its own change is taken in");
    assert_eq!(xy.set_skim(Some(Tick(81))).map(|s| s.at), Some(Tick(81)));
    assert!(timeline.sync());
    assert_eq!(timeline.cursor(), Some(Tick(80)));
    assert_eq!(timeline.skim_elsewhere(), Some(Tick(81)));

    let copy = xy.clone();
    assert_ne!(copy.id(), xy.id(), "a copy is another view");
    drop(copy);
    assert!(!timeline.sync(), "a copy leaving changes nothing");
    assert_eq!(timeline.skim(), Some(Tick(81)), "the original's skim stays");
    drop(xy);
    assert!(timeline.sync());
    assert_eq!(timeline.skim(), None, "the link going away takes its skim");
}
