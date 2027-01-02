//! View lanes (TL-202): a lane the host draws from tracks of its choosing, in the pinned area (TRK-20) or among the
//! lanes, with what a track lane has: its place, its size dragged on its edge, the card under the pointer, the click's
//! selection, the wheel.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Ui, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::lane_view::{LaneView, ViewAt, ViewCx, ViewHit, ViewPlace};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Timeline, TimelineOptions};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, Orientation, ViewState};

use crate::widget::{State, card_up, drag, harness, harness_sized, settle, state};

/// The test view's id.
const ID: &str = "test.stretch";
/// The stretch it shows: 0.5 s to 0.7 s of the run.
const STRETCH: (i64, i64) = (500_000_000, 700_000_000);

/// A view over two tracks: one stretch of time, filled, with a card and a span under the pointer over it.
struct Stretch {
    sources: [LaneTrack; 2],
    place: ViewPlace,
    /// It is one of time's strips: the plain wheel over it zooms while it is pinned (IX-26).
    strip: bool,
    /// Frames it painted.
    painted: Arc<AtomicU32>,
}

impl Stretch {
    fn span() -> TickSpan {
        TickSpan::new(Tick(STRETCH.0), Tick(STRETCH.1)).expect("a span")
    }
}

impl LaneView for Stretch {
    fn name(&self) -> &'static str {
        "Stretch"
    }

    fn sources(&self) -> &[LaneTrack] {
        &self.sources
    }

    fn place(&self) -> ViewPlace {
        self.place
    }

    fn across_px(&self, _theme: &Theme, _o: Orientation) -> f32 {
        40.0
    }

    fn strip(&self) -> bool {
        self.strip
    }

    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, view: &mut ViewState) {
        self.painted.fetch_add(1, Ordering::Relaxed);
        let along = |t: i64| cx.axis.offset_of(view.clock(), Tick(t)).and_then(|s| cx.axis.along_at(s)).map(|x| x as f32);
        if let (Some(a), Some(b)) = (along(STRETCH.0), along(STRETCH.1)) {
            let r = match cx.orientation {
                Orientation::Horizontal => Rect::from_x_y_ranges(cx.rect.left() + a..=cx.rect.left() + b, cx.rect.y_range()),
                Orientation::Vertical => Rect::from_x_y_ranges(cx.rect.x_range(), cx.rect.top() + a..=cx.rect.top() + b),
            };
            ui.painter().rect_filled(r.shrink2(vec2(0.0, 4.0)), 2.0, cx.theme.colors.accent);
        }
    }

    fn hit(&self, _cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let t = at.tick?;
        Self::span().contains(t).then(|| ViewHit {
            span: Some(Self::span()),
            span_moment: None,
            items: Vec::new(),
            title: "the stretch".to_owned(),
            lines: vec!["0.5 s to 0.7 s".to_owned()],
        })
    }
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

/// The harness with the test view registered, placed as `place` says, time running `o`; its paint count.
fn with_view(seed: u64, o: Orientation, place: impl FnOnce([TrackId; 2]) -> ViewPlace) -> (Harness<'static, State>, Arc<AtomicU32>) {
    with_view_in(harness(seed), o, place, false)
}

/// `h` with the test view registered as [with_view] says, one of time's strips when `strip`.
fn with_view_in(
    mut h: Harness<'static, State>,
    o: Orientation,
    place: impl FnOnce([TrackId; 2]) -> ViewPlace,
    strip: bool,
) -> (Harness<'static, State>, Arc<AtomicU32>) {
    h.state_mut().layout.arrangement.orientation = o;
    settle(&mut h, 8);
    let t = &h.state().sample.tracks;
    let sources = [t[0], t[1]];
    let painted = Arc::new(AtomicU32::new(0));
    let view = Stretch {
        sources: sources.map(LaneTrack::of),
        place: place(sources),
        strip,
        painted: Arc::clone(&painted),
    };
    h.state_mut().timeline.as_mut().expect("timeline").set_view(ID, Some(Box::new(view)));
    settle(&mut h, 8);
    (h, painted)
}

/// The view lane's body on screen.
fn body(h: &Harness<'_, State>) -> Rect {
    timeline(h).view_lane_rect(ID).expect("the view lane on screen")
}

/// The point on the view lane at `t` nanoseconds of the run, across its middle.
fn at(h: &Harness<'_, State>, t: i64) -> Pos2 {
    let r = body(h);
    let s = h.state().view.window();
    let share = (t as f64 / 1e9 - s.start().get()) / s.span().get();
    match h.state().layout.arrangement.orientation {
        Orientation::Horizontal => pos2(r.left() + r.width() * share as f32, r.center().y),
        Orientation::Vertical => pos2(r.center().x, r.top() + r.height() * share as f32),
    }
}

/// A pinned view stands before every track lane and paints; unpinned in the layout, it goes after the track it names,
/// with time across and with time down.
#[test]
fn a_view_lane_stands_pinned_or_after_its_track() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, painted) = with_view(61, o, |s| ViewPlace { pinned: true, after: Some(s[1]), clock: None });
        assert!(painted.load(Ordering::Relaxed) > 0, "the view painted");
        let lanes = timeline(&h).bodies_rect().expect("track lanes on screen");
        let v = body(&h);
        match o {
            Orientation::Horizontal => assert!(v.bottom() <= lanes.top() + 0.5, "pinned above the lanes: {v:?} {lanes:?}"),
            Orientation::Vertical => assert!(v.right() <= lanes.left() + 0.5, "pinned before the lanes: {v:?} {lanes:?}"),
        }
        h.state_mut().layout.view_mut(ID).pinned = Some(false);
        settle(&mut h, 8);
        let after = h.state().sample.tracks[1];
        let track = timeline(&h).lane_rect(after).expect("the track's lane");
        let v = body(&h);
        match o {
            Orientation::Horizontal => assert!(v.top() >= track.bottom() - 0.5, "after its track: {v:?} {track:?}"),
            Orientation::Vertical => assert!(v.left() >= track.right() - 0.5, "after its track: {v:?} {track:?}"),
        }
        h.state_mut().layout.view_mut(ID).hidden = true;
        settle(&mut h, 8);
        assert_eq!(timeline(&h).view_lane_rect(ID), None, "hidden in the layout");
    }
}

/// The pointer resting over what the view hit shows its card; a click there selects its span over the view's tracks.
#[test]
fn the_card_and_the_click_read_the_views_hit() {
    let (mut h, _) = with_view(62, Orientation::Horizontal, |_| ViewPlace { pinned: true, ..ViewPlace::default() });
    let p = at(&h, 600_000_000);
    h.hover_at(p);
    card_up(&mut h);
    h.get_by_label("the stretch");
    drag(&mut h, p, vec2(0.0, 0.0), PointerButton::Primary);
    let sel = h.state().view.selection().clone();
    assert_eq!(sel.range(), Some(Stretch::span()), "the span selected");
    let t = &h.state().sample.tracks;
    assert_eq!(sel.tracks(), Some(&[t[0], t[1]][..]), "over the view's tracks");
}

/// A drag on the view lane's lower edge sets its size in the layout under its id; a double-click there resets it.
#[test]
fn a_drag_on_its_edge_sizes_the_view_lane() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, _) = with_view(63, o, |_| ViewPlace { pinned: true, ..ViewPlace::default() });
        let head = timeline(&h).view_head_rect(ID).expect("the view's head");
        let size = |r: Rect| if o == Orientation::Horizontal { r.height() } else { r.width() };
        let before = size(body(&h));
        let (edge, by) = match o {
            Orientation::Horizontal => (pos2(head.center().x, head.bottom()), vec2(0.0, 30.0)),
            Orientation::Vertical => (pos2(head.right(), head.center().y), vec2(30.0, 0.0)),
        };
        drag(&mut h, edge, by, PointerButton::Primary);
        let kept = h.state().layout.view(ID).and_then(|d| d.size_px(o));
        assert_eq!(kept, Some((before + 30.0).round() as u16), "the size kept under the view's id");
        settle(&mut h, 8);
        assert_eq!(size(body(&h)), before + 30.0, "drawn at its new size");
    }
}

/// Turns the plain wheel down by `dy` points over `p` and lets egui's smoothing spend it.
fn plain_wheel(h: &mut Harness<'_, State>, p: Pos2, dy: f32) {
    h.event(Event::PointerMoved(p));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, dy),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    for _ in 0..40 {
        h.step();
    }
}

/// The plain wheel over a pinned strip, a picture lane say, zooms time, as over the ruler (IX-26): no lanes to scroll
/// there.
#[test]
fn the_plain_wheel_over_a_pinned_strip_zooms() {
    let pinned = |_| ViewPlace { pinned: true, ..ViewPlace::default() };
    let (mut h, _) = with_view_in(harness(64), Orientation::Horizontal, pinned, true);
    let before = h.state().view.window().span().get();
    let p = at(&h, 600_000_000);
    plain_wheel(&mut h, p, 120.0);
    let after = h.state().view.window().span().get();
    assert!((after - before).abs() > before * 0.05, "the wheel zoomed: {before} s to {after} s");
}

/// The plain wheel over a pinned lane that is no strip, a comment or shorts lane say, scrolls the lanes as over any
/// lane and leaves time's zoom alone (TRK-20): the pinned area is not one of time's strips as a whole.
#[test]
fn the_plain_wheel_over_a_pinned_lane_scrolls_the_lanes() {
    // a short window, so the lanes under the pinned area scroll
    let short = harness_sized(state(66), TimelineOptions::default(), [1200.0, 320.0]);
    let pinned = |_| ViewPlace { pinned: true, ..ViewPlace::default() };
    let (mut h, _) = with_view_in(short, Orientation::Horizontal, pinned, false);
    let last = *h.state().sample.tracks.last().expect("tracks");
    let lane = |h: &Harness<'_, State>| timeline(h).lane_rect(last).map(|r| r.top());
    let (before, top) = (h.state().view.window().span().get(), lane(&h));
    let p = at(&h, 600_000_000);
    plain_wheel(&mut h, p, -120.0);
    let after = h.state().view.window().span().get();
    assert!((after - before).abs() < before * 1e-9, "time kept its zoom: {before} s to {after} s");
    assert_ne!(lane(&h), top, "the lanes scrolled under the pinned lane");
}

/// The view lane pinned, its snapshot `name`: its head with the gear, its body painted by the view, the pinned area's
/// divider.
fn pinned_snapshot(o: Orientation, name: &str) {
    let (mut h, _) = with_view(65, o, |_| ViewPlace { pinned: true, ..ViewPlace::default() });
    h.snapshot_options(name, &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// Pinned above the track lanes, time across.
#[test]
fn a_pinned_view_lane_across_as_a_snapshot() {
    pinned_snapshot(Orientation::Horizontal, "view_lane_pinned_across");
}

/// Pinned down the left of the track lanes, time running down.
#[test]
fn a_pinned_view_lane_down_as_a_snapshot() {
    pinned_snapshot(Orientation::Vertical, "view_lane_pinned_down");
}

/// A view lane a person's group names (TL-210) leads the group's lanes, its pin aside, and folds away with them.
#[test]
fn a_view_lane_folds_with_its_group() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, _) = with_view(62, o, |_| ViewPlace { pinned: true, ..ViewPlace::default() });
        let member = h.state().sample.tracks[1];
        let group = GroupDefOwned {
            name: "stretch".to_owned(),
            members: vec![member],
            views: vec![ID.to_owned()],
        };
        h.state_mut().layout.groups.push(group);
        settle(&mut h, 8);
        let v = body(&h);
        let track = timeline(&h).lane_rect(member).expect("the member's lane");
        match o {
            Orientation::Horizontal => assert!(v.bottom() <= track.top() + 0.5, "before its group's track: {v:?} {track:?}"),
            Orientation::Vertical => assert!(v.right() <= track.left() + 0.5, "before its group's track: {v:?} {track:?}"),
        }
        let key = GroupKeyOwned::User { name: "stretch".to_owned(), clock: None, run: None };
        h.state_mut().layout.set_collapsed(&key, true);
        settle(&mut h, 8);
        assert_eq!(timeline(&h).view_lane_rect(ID), None, "folded with its group, not kept in the pinned area");
        assert_eq!(timeline(&h).lane_rect(member), None, "the group's track folded too");
    }
}

/// A group's name cut short in its head shows whole on its card, under the cut one; a name that fits stands there once
/// (TL-211).
#[test]
fn a_cut_group_name_shows_whole_on_hover() {
    let long = "Picture: frames, cuts, screen text, layout, furniture, faces and every other lane of the picture";
    for name in [long, "short"] {
        let (mut h, _) = with_view(62, Orientation::Horizontal, |_| ViewPlace::default());
        let member = h.state().sample.tracks[1];
        let group = GroupDefOwned { name: name.to_owned(), members: vec![member], views: Vec::new() };
        h.state_mut().layout.groups.push(group);
        settle(&mut h, 8);
        let head = h.get_by_label(&format!("group {name}")).rect();
        h.hover_at(head.center());
        // past the tooltip's delay in the harness's own time
        h.run_steps(40);
        assert_eq!(h.query_all_by_label(name).count(), 1, "{name}: whole on the card, once");
    }
}
