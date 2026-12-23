//! The card under the pointer (TL-182): one card that stays up while the pointer moves from one lane to the next, its
//! content changed in place, gone after the theme's grace time over nothing or at once off the timeline.

use core::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::{Pos2, Rect, Vec2, pos2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::{LIVE_FRAME, LiveSample, SampleStore};
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Motion;
use eventfull_timeline::widget::{AroundLayout, Timeline, TimelineOptions};
use eventfull_view::card_place::{CARD_COLUMN_GAP_PX, CARD_GAP_PX};
use eventfull_view::{Orientation, ViewState, Viewport, Window};

use crate::widget::{State, harness_of, harness_sized, settle, state_of, until};

/// The harness's step, in seconds: its frames run on this clock, not the wall's.
const STEP_S: f64 = 1.0 / 60.0;

/// The harness over the sample store with its extra series: the phase's lane and the series lane right under it.
fn neighbours() -> (Harness<'static, State>, TrackId, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_more_series(5).expect("sample store")));
    settle(&mut h, 8);
    let s = &h.state().sample;
    let phase = s.tracks[2];
    let t = h.state().timeline.as_ref().expect("timeline");
    let below = t.lane_rect(phase).expect("phase on screen").max.y;
    let next = s
        .more
        .iter()
        .copied()
        .filter_map(|k| Some((k, t.lane_rect(k)?)))
        .filter(|(_, r)| r.min.y >= below - 0.5)
        .min_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y))
        .map(|(k, _)| k)
        .expect("a series lane under the phase's");
    (h, phase, next)
}

/// The middle of `track`'s body, at `share` of the bodies' width.
fn in_lane(h: &Harness<'_, State>, track: TrackId, share: f32) -> Pos2 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let lane = t.lane_rect(track).expect("on screen");
    let body = t.bodies_rect().expect("bodies on screen");
    pos2(body.min.x + body.width() * share, lane.center().y)
}

fn popup(h: &Harness<'_, State>) -> Option<Rect> {
    h.state().timeline.as_ref().and_then(Timeline::hover_popup)
}

/// The values the pointer reads on `track`, once the layout read them there.
fn values_on(h: &mut Harness<'_, State>, track: TrackId) -> Vec<String> {
    until(h, "the values at the pointer", |s| {
        s.timeline
            .as_ref()
            .and_then(Timeline::pointed_values)
            .is_some_and(|(t, ..)| t == LaneTrack::of(track))
    });
    let t = h.state().timeline.as_ref().expect("timeline");
    t.pointed_values().expect("pointed").2.map(str::to_owned).collect()
}

/// Rests the pointer at `at` until the card is up.
fn open_at(h: &mut Harness<'_, State>, at: Pos2) {
    h.hover_at(at);
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
}

/// The middle of the widest stretch of the sparse errors lane with no item, at least a few points from either.
fn empty_spot(h: &Harness<'_, State>) -> Pos2 {
    let errors = h.state().sample.tracks[1];
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(errors) else {
        panic!("errors laid out")
    };
    let body = t.bodies_rect().expect("bodies on screen");
    let mut ends: Vec<(f64, f64)> = lane.marks.iter().map(|m| m.reach).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut gap = (0.0, 0.0);
    let mut from = 0.0_f64;
    for (a, b) in ends.iter().copied().chain([(f64::from(body.width()), f64::from(body.width()))]) {
        if a - from > gap.1 - gap.0 {
            gap = (from, a);
        }
        from = from.max(b);
    }
    assert!(gap.1 - gap.0 > 40.0, "an empty stretch: {gap:?}");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let along = f64::midpoint(gap.0, gap.1) as f32;
    pos2(body.min.x + along, t.lane_rect(errors).expect("on screen").center().y)
}

/// Whether the card `r` lies right under `lane`, or right over it.
fn beside_lane(r: Rect, lane: Rect) -> bool {
    (r.min.y - lane.max.y - CARD_GAP_PX).abs() <= 1.0 || (lane.min.y - r.max.y - CARD_GAP_PX).abs() <= 1.0
}

/// The card lies outside its lane, right of the pointer's column, and left of it where the window ends (TL-55).
#[test]
fn the_card_lies_beside_the_column_and_off_its_lane() {
    let (mut h, phase, _) = neighbours();
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("on screen");
    for (share, right) in [(0.3, true), (0.95, false)] {
        let at = in_lane(&h, phase, share);
        size_at(&mut h, at);
        let r = popup(&h).expect("the card up");
        assert!(beside_lane(r, lane), "at {share}: {r:?} off its lane {lane:?}");
        let gap = if right { r.min.x - at.x } else { at.x - r.max.x };
        assert!((gap - CARD_COLUMN_GAP_PX).abs() <= 1.0, "at {share}: {r:?} beside the column at {}", at.x);
    }
}

/// With time running down the card lies beside its lane, below the pointer's row (TL-55).
#[test]
fn with_time_down_the_card_lies_beside_its_lane() {
    let mut st = state_of(SampleStore::new(5).expect("sample store"));
    st.layout.arrangement.orientation = Orientation::Vertical;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    let (lane, body) = (t.lane_rect(frames).expect("on screen"), t.bodies_rect().expect("bodies on screen"));
    let Some(Body::Events(events)) = t.body(frames) else {
        panic!("events laid out")
    };
    let mark = events.marks.iter().find(|m| m.reach.0 > 20.0).expect("a mark");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let along = f64::midpoint(mark.along0, mark.along1) as f32;
    let at = pos2(lane.center().x, body.min.y + along);
    size_at(&mut h, at);
    let r = popup(&h).expect("the card up");
    let beside = (r.min.x - lane.max.x - CARD_GAP_PX).abs() <= 1.0 || (lane.min.x - r.max.x - CARD_GAP_PX).abs() <= 1.0;
    assert!(beside, "{r:?} beside its lane {lane:?}");
    assert!((r.min.y - at.y - CARD_COLUMN_GAP_PX).abs() <= 1.0, "{r:?} below the row at {}", at.y);
}

/// A swipe from one lane to the one under it keeps the one card up every frame, by either lane and off the pointer, and
/// its content becomes the new lane's in place.
#[test]
fn the_card_stays_up_from_one_lane_to_the_next() {
    let (mut h, phase, next) = neighbours();
    let from = in_lane(&h, phase, 0.4);
    open_at(&mut h, from);
    let first = values_on(&mut h, phase);
    assert!(first.iter().all(|v| h.query_by_label(v).is_some()), "the card shows the phase's values: {first:?}");
    let to = in_lane(&h, next, 0.45);
    let t = h.state().timeline.as_ref().expect("timeline");
    let lanes = [phase, next].map(|k| t.lane_rect(k).expect("on screen"));
    let steps = 24_u8;
    for k in 1..=steps {
        let p = from + (to - from) * (f32::from(k) / f32::from(steps));
        h.hover_at(p);
        h.step();
        let r = popup(&h).unwrap_or_else(|| panic!("step {k} at {p:?}: the card went down"));
        assert!(lanes.iter().any(|&l| beside_lane(r, l)), "step {k}: {r:?} by one of {lanes:?}");
        assert!(!r.contains(p), "step {k}: the card off the pointer: {r:?} {p:?}");
    }
    let last = values_on(&mut h, next);
    assert_ne!(first, last, "another lane's values");
    assert!(popup(&h).is_some(), "still up over the next lane");
    assert!(
        last.iter().all(|v| h.query_by_label(v).is_some()),
        "the card shows the next lane's values: {last:?}"
    );
}

/// Over nothing the card stays up for the theme's grace time, the last values in it, then goes.
#[test]
fn the_card_goes_after_the_grace_time_over_nothing() {
    let (mut h, phase, _) = neighbours();
    let at = in_lane(&h, phase, 0.4);
    open_at(&mut h, at);
    let empty = empty_spot(&h);
    h.hover_at(empty);
    h.step();
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.pointed_values().is_none() && t.hovered().is_none(), "nothing under the pointer");
    let grace_s = Motion::DEFAULT.hover_grace.as_secs_f64();
    // the move's own frame counts as the first over nothing
    let mut shown_s = 0.0;
    while popup(&h).is_some() {
        assert!(shown_s < grace_s + 2.0 * STEP_S, "still up {shown_s} s over nothing");
        h.step();
        shown_s += STEP_S;
    }
    assert!(shown_s >= grace_s - 2.0 * STEP_S, "up for the grace time over nothing, gone after {shown_s} s");
    for _ in 0..30 {
        h.step();
        assert!(popup(&h).is_none(), "stays down");
    }
}

/// Off the timeline the card goes at once.
#[test]
fn the_card_goes_at_once_off_the_timeline() {
    let (mut h, phase, _) = neighbours();
    let at = in_lane(&h, phase, 0.4);
    open_at(&mut h, at);
    h.event(egui::Event::PointerGone);
    h.step();
    assert!(popup(&h).is_none(), "down in the frame the pointer left");
}

/// A point on the longest mark of `track`'s event lane.
fn on_item(h: &Harness<'_, State>, track: TrackId) -> Pos2 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("events laid out")
    };
    let (a, b) = lane
        .marks
        .iter()
        .map(|m| m.reach)
        .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
        .expect("a mark");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let along = f64::midpoint(a, b) as f32;
    let body = t.bodies_rect().expect("bodies on screen");
    pos2(body.min.x + along, t.lane_rect(track).expect("on screen").center().y)
}

/// The card's size once the pointer rests at `at` and what is there has been read and drawn.
fn size_at(h: &mut Harness<'_, State>, at: Pos2) -> Vec2 {
    h.hover_at(at);
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    for _ in 0..10 {
        h.step();
    }
    popup(h).expect("the card up").size()
}

/// The card moved straight from `big` to `small` is the size it opens at over `small`.
fn assert_shrinks(h: &mut Harness<'_, State>, big: Pos2, small: Pos2) {
    let fresh = size_at(h, small);
    h.event(egui::Event::PointerGone);
    h.step();
    let large = size_at(h, big);
    assert!(large.y > fresh.y + 4.0, "a larger card to start from: {large:?} against {fresh:?}");
    let moved = size_at(h, small);
    assert!(
        (moved - fresh).length() < 0.5,
        "the card at its new content's size: {moved:?}, opened there {fresh:?}, was {large:?}"
    );
}

/// From a series card of several channels straight to one of a single channel, the card shrinks.
#[test]
fn the_card_shrinks_on_another_series_lane() {
    let mut h = harness_of(state_of(SampleStore::with_channel_series(5).expect("sample store")));
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let currents = h.state().sample.more[0];
    let (big, small) = (in_lane(&h, currents, 0.4), in_lane(&h, phase, 0.4));
    assert_shrinks(&mut h, big, small);
}

/// From the card of a group of items straight to a series lane's values, the card shrinks.
#[test]
fn the_card_shrinks_from_items_to_values() {
    let (mut h, phase, _) = neighbours();
    let frames = h.state().sample.tracks[0];
    let (big, small) = (on_item(&h, frames), in_lane(&h, phase, 0.4));
    assert_shrinks(&mut h, big, small);
}

/// From the card of one group of items to a lone item's on another lane, the card shrinks.
#[test]
fn the_card_shrinks_on_other_items() {
    let (mut h, ..) = neighbours();
    let [frames, errors, _] = h.state().sample.tracks;
    let (big, small) = (on_item(&h, frames), on_item(&h, errors));
    assert_shrinks(&mut h, big, small);
}

/// While one series lane stays under the pointer, its values change and the card never shrinks.
#[test]
fn the_card_only_grows_while_one_lane_is_under_the_pointer() {
    let (mut h, phase, _) = neighbours();
    let first = in_lane(&h, phase, 0.05);
    let mut size = size_at(&mut h, first);
    let mut widths = Vec::new();
    for k in 2..=19_u8 {
        // steps that are no whole number of the wave's periods: a value's sign is what changes its length
        let at = in_lane(&h, phase, f32::from(k) * 0.05 + f32::from(k % 4) * 0.003);
        h.hover_at(at);
        for _ in 0..3 {
            h.step();
            let now = popup(&h).expect("the card up").size();
            assert!(now.x >= size.x - 0.5 && now.y >= size.y - 0.5, "share {k}: shrank from {size:?} to {now:?}");
            size = now;
        }
        widths.push(values_on(&mut h, phase).iter().map(String::len).sum::<usize>());
    }
    assert!(widths.windows(2).any(|w| w[1] < w[0]), "a shorter value came after a longer one: {widths:?}");
}

/// Layouts of whole lists, not of the card alone.
static LISTS: AtomicUsize = AtomicUsize::new(0);

/// Frames of the live lane before the first draw, and added per frame by the growing test.
const FRAMES: (usize, usize) = (20_000, 60);

/// The harness over a live lane of [FRAMES] video frames, all of them in the window with room for as many again, the
/// lists laid out counted.
fn live_frames() -> (Harness<'static, State>, LiveSample) {
    let mut st = state_of(SampleStore::new(5).expect("sample store"));
    let mut live = st.sample.live("live.frames").expect("live run");
    live.push_frames(FRAMES.0).expect("push");
    let clock = st.view.clock().clone();
    let ticks = i64::try_from(2 * FRAMES.0).expect("a count") * LIVE_FRAME.0;
    let span = FloatSecs::of(ticks as f64 * 1e-9);
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), span).expect("window");
    st.view = ViewState::new(clock, window).expect("view");
    live.cover_to(Tick(i64::MAX));
    let counted = Some(AroundLayout {
        before: || _ = LISTS.fetch_add(1, Ordering::Relaxed),
        after: || (),
    });
    let options = TimelineOptions { around_layout: counted, ..TimelineOptions::default() };
    let mut h = harness_sized(st, options, crate::widget::SIZE);
    settle(&mut h, 100);
    (h, live)
}

/// The marks of `track`'s event lane: where along each is drawn, and its items.
fn marks(h: &Harness<'_, State>, track: TrackId) -> Vec<((f64, f64), Range<u64>)> {
    match h.state().timeline.as_ref().and_then(|t| t.body(track)) {
        Some(Body::Events(l)) => l.marks.iter().map(|m| ((m.along0, m.along1), m.ordinals.clone())).collect(),
        _ => panic!("events laid out"),
    }
}

/// The point of `track`'s lane `along` it.
fn at_along(h: &Harness<'_, State>, track: TrackId, along: f64) -> Pos2 {
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("on screen");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let x = lane.min.x + along as f32;
    pos2(x, lane.center().y)
}

/// A large group's card lists the items at the pointer, wherever on the group it is, and the lanes are not laid out
/// again to read them (TL-219).
#[test]
fn a_group_s_card_lists_the_items_at_the_pointer() {
    let (mut h, live) = live_frames();
    let ((a, b), group) = marks(&h, live.track).into_iter().max_by_key(|(_, o)| o.end - o.start).expect("a mark");
    assert!(group.end - group.start > 1_000, "a large group: {group:?}");
    let mut lists = Vec::new();
    for share in [0.1, 0.5, 0.75, 0.95] {
        let at = at_along(&h, live.track, a + (b - a) * share);
        h.hover_at(at);
        for _ in 0..3 {
            h.step();
        }
        let s = h.state();
        let t = s.timeline.as_ref().expect("timeline");
        let (_, got, items) = t.hovered().expect("hovered");
        assert_eq!(got, group);
        assert!((1..=16).contains(&items.len()), "{} items", items.len());
        let lane = t.lane_rect(live.track).expect("on screen");
        let secs = s.view.window().span().get() * f64::from((at.x - lane.min.x) / lane.width());
        // the pointer lies on whole pixels' share of the window: half a point of slack
        let slack = s.view.window().span().get() * 0.5 / f64::from(lane.width());
        let (first, last) = (items.first().expect("an item"), items.last().expect("an item"));
        assert!(
            first.start as f64 * 1e-9 <= secs + slack && last.end as f64 * 1e-9 >= secs - slack,
            "at {share}: the pointer at {secs} s, listed {} to {} s",
            first.start as f64 * 1e-9,
            last.end as f64 * 1e-9
        );
        lists.push(LISTS.load(Ordering::Relaxed));
    }
    // the pointer coming onto the lane asks for its jumps; from then on it moves over the one group
    assert!(lists.windows(2).all(|w| w[0] == w[1]), "the lanes stay as they were laid out: {lists:?}");
}

/// While the group under the pointer grows, its card says the count drawn each frame and never shrinks (TL-219).
#[test]
fn the_card_follows_a_group_that_grows() {
    let (mut h, mut live) = live_frames();
    let ((a, _), _) = marks(&h, live.track).pop().expect("a mark");
    let at = at_along(&h, live.track, a + 4.0);
    let mut size = size_at(&mut h, at);
    let mut counts = Vec::new();
    for frame in 0..30 {
        live.push_frames(FRAMES.1).expect("push");
        h.step();
        let (_, group, _) = h.state().timeline.as_ref().and_then(Timeline::hovered).expect("hovered");
        let n = group.end - group.start;
        assert!(
            h.query_by_label(&format!("{n} items")).is_some(),
            "frame {frame}: the card shows the {n} items read"
        );
        let now = popup(&h).expect("the card up").size();
        assert!(now.x >= size.x - 0.5 && now.y >= size.y - 0.5, "frame {frame}: shrank from {size:?} to {now:?}");
        size = now;
        counts.push(n);
    }
    assert!(counts.last() > counts.first(), "the group grew: {counts:?}");
}

/// The width and height of one card's cell in the board of cards.
const CELL: (u32, u32) = (440, 300);
/// How much each column of the board zooms in on the one before.
const ZOOM_STEP: f64 = 30.0;

/// The card over `track`'s longest mark at the whole run and zoomed in twice about it, each into its cell of `row`.
fn cards_over(h: &mut Harness<'_, State>, track: TrackId, board: &mut image::RgbaImage, row: u32) {
    h.state_mut()
        .view
        .set_window(
            Window::new(
                AxisAnchor::new(eventfull_samples::ns_clock().expect("clock").key(), Tick(0)),
                FloatSecs::of(0.0),
                FloatSecs::of(2.0),
            )
            .expect("window"),
        )
        .expect("the whole run");
    for column in 0..3 {
        h.event(egui::Event::PointerGone);
        settle(h, 100);
        if column > 0 {
            let at = on_item(h, track);
            let body = h.state().timeline.as_ref().and_then(Timeline::bodies_rect).expect("bodies on screen");
            let along = f64::from(at.x - body.min.x);
            let vp = Viewport::new(f64::from(body.width())).expect("viewport");
            let span = h.state().view.window().span().get();
            h.state_mut().view.zoom_about_px(along, ZOOM_STEP, vp).expect("zoom");
            assert!(h.state().view.window().span().get() < span, "zoomed in");
            settle(h, 100);
        }
        let at = on_item(h, track);
        size_at(h, at);
        let card = popup(h).expect("the card up");
        let frame = h.render().expect("render");
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
        let (x, y, w, tall) = (
            card.min.x as u32,
            card.min.y as u32,
            card.width().ceil() as u32 + 1,
            card.height().ceil() as u32 + 1,
        );
        let cut = image::imageops::crop_imm(&frame, x, y, w.min(CELL.0), tall.min(CELL.1)).to_image();
        image::imageops::replace(board, &cut, i64::from(column * CELL.0), i64::from(row * CELL.1));
    }
}

/// Cards over a span and over a point, at three zooms: their times read as clock times (TL-201).
#[test]
fn cards_over_spans_and_points_show_clock_times() {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let spans = h.state().sample.more[0];
    let points = h.state().sample.tracks[1];
    let mut board = image::RgbaImage::new(3 * CELL.0, 2 * CELL.1);
    cards_over(&mut h, spans, &mut board, 0);
    cards_over(&mut h, points, &mut board, 1);
    egui_kittest::image_snapshot_options(&board, "hover_cards_zooms", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// A pruned series' lane marks its hole over the run, drawn as pruned; resting the pointer on it shows the hole's card,
/// why and since when (TL-230).
#[test]
fn a_pruned_track_s_hole_has_its_card() {
    let sample = SampleStore::new(9).expect("sample store");
    let phase = sample.tracks[2];
    sample.store.prune_track(sample.run, phase).expect("pruned");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(phase) else {
        panic!("the pruned track laid out: {:?}", t.lane_error(phase))
    };
    let [m] = lane.holes[..] else {
        panic!("one hole: {:?}", lane.holes)
    };
    assert_eq!(m.kind(), eventfull_view::holes::HoleKind::Pruned);
    assert!(m.along.1 - m.along.0 > 10.0, "over the run: {:?}", m.along);
    let at = at_along(&h, phase, f64::midpoint(m.along.0, m.along.1));
    open_at(&mut h, at);
    assert!(h.query_by_label("Items pruned").is_some(), "the hole's title");
    assert!(h.query_by_label("Its items were removed; their summaries remain.").is_some(), "why");
    assert_eq!(h.query_all_by_label_contains("Since ").count(), 1, "since when");
}

/// A stretch an events track's writer said holds nothing is a gap in its lane, marked as such, its card saying why and
/// over which ticks (TL-230).
#[test]
fn an_events_gap_has_its_card() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let ticks: Vec<i64> = (0..20).map(|i| i * 10 * ms).chain((0..20).map(|i| 1500 * ms + i * 10 * ms)).collect();
    let gapped = sample.gapped("gapped", &ticks, (500 * ms, 1500 * ms)).expect("a gapped run");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(gapped) else {
        panic!("the gapped track laid out: {:?}", t.lane_error(gapped))
    };
    let [m] = lane.holes[..] else {
        panic!("one hole: {:?}", lane.holes)
    };
    assert_eq!(m.kind(), eventfull_view::holes::HoleKind::Gap);
    assert_eq!((m.span.start(), m.span.end()), (Tick(500 * ms), Tick(1500 * ms)));
    let at = at_along(&h, gapped, f64::midpoint(m.along.0, m.along.1));
    open_at(&mut h, at);
    assert!(h.query_by_label("Nothing recorded").is_some(), "the hole's title");
    assert!(h.query_by_label("The run recorded nothing here.").is_some(), "why");
    assert_eq!(h.query_all_by_label_contains("Since ").count(), 1, "over which ticks");
}

/// A state track's gap has a card saying the state is unknown, and since when (TL-230).
#[test]
fn a_state_gap_says_since_when_it_is_unknown() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let items: [(i64, &[u8]); 2] = [(100 * ms, b"idle"), (700 * ms, b"run")];
    let track = sample.state_losses("robot.mode", &items, &[300 * ms]).expect("a state track");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("the state track laid out: {:?}", t.lane_error(track))
    };
    let [m] = lane.holes[..] else {
        panic!("one hole: {:?}", lane.holes)
    };
    let at = at_along(&h, track, f64::midpoint(m.along.0, m.along.1));
    open_at(&mut h, at);
    assert!(h.query_by_label("Value unknown").is_some(), "the hole's title");
    assert!(h.query_by_label("Its last value may no longer hold.").is_some(), "why");
    assert_eq!(h.query_all_by_label_contains("Since ").count(), 1, "since when");
}

/// A chunk of an events track that does not read is a damaged hole in its lane, over the ticks its items start in,
/// its card saying why; the lane goes on past it, its items after the hole drawn (TL-232).
#[test]
fn a_damaged_chunk_is_a_hole_and_the_lane_goes_on() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let ticks: Vec<i64> = (0..64).map(|i| i * 10 * ms).collect();
    let damaged = sample.damaged("damaged", &ticks, (8, 3)).expect("a damaged run");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(damaged) else {
        panic!("the damaged track laid out: {:?}", t.lane_error(damaged))
    };
    let [m] = lane.holes[..] else {
        panic!("one hole: {:?}", lane.holes)
    };
    assert_eq!(m.kind(), eventfull_view::holes::HoleKind::Damaged);
    assert_eq!((m.span.start(), m.span.end()), (Tick(240 * ms), Tick(310 * ms + 1)), "chunk 3's starts");
    let items = |r: core::ops::Range<u64>| lane.marks.iter().filter(|g| r.contains(&g.ordinals.start)).map(|g| g.count).sum::<u64>();
    assert_eq!(items(0..24), 24, "the items before the hole: {:?}", lane.marks);
    assert_eq!(items(24..56), 32, "the items after it, numbered on: {:?}", lane.marks);
    let at = at_along(&h, damaged, f64::midpoint(m.along.0, m.along.1));
    open_at(&mut h, at);
    assert!(h.query_by_label("Damaged data").is_some(), "the hole's title");
    assert_eq!(h.query_all_by_label_contains("of its data do not read.").count(), 1, "why");
}
