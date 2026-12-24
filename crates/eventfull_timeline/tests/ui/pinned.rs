//! Pinned cards (TL-352): P keeps the card under the pointer with every field, a line leads to its item, an arrow says
//! where the item went, and Go to brings it back.

use egui::accesskit::Role;
use egui::{Key, Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::{ItemRef, TrackId};
use eventfull_samples::media::VIDEO_FRAME;
use eventfull_samples::store::{LIVE_FRAME, LiveSample, SampleStore};
use eventfull_time::{FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{
    COPY_LABEL, GO_TO_LABEL, PINNED_CARDS_MAX, PINNED_WIDTH_PX_MAX, PastEdge, PinnedAt, Timeline, UNPIN_LABEL,
};
use eventfull_view::time_text::clock_time;
use eventfull_view::{CardAct, Selection};

use crate::hover::{at_along, live_frames, marks};
use crate::inspector::click_at;
use crate::widget::{State, harness_of, last_spotlight, settle, state_of, until};

/// The harness over the sample video, and its packet track.
pub(crate) fn video() -> (Harness<'static, State>, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_video(3).expect("sample store")));
    settle(&mut h, 8);
    let video = *h.state().sample.more.first().expect("the video");
    (h, video)
}

/// The middle of packet `ordinal` of `track` on screen.
fn at_packet(h: &Harness<'_, State>, track: TrackId, ordinal: u64) -> Pos2 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("{track:?} laid out: {:?}", t.lane_error(track))
    };
    let mark = lane.marks.iter().find(|m| m.ordinals.start == ordinal && m.count == 1).expect("the packet alone");
    let rect = t.lane_rect(track).expect("the lane on screen");
    pos2(rect.min.x + f64::midpoint(mark.along0, mark.along1) as f32, rect.center().y)
}

pub(crate) fn pinned(s: &State) -> Vec<PinnedAt> {
    s.timeline.as_ref().map(|t| t.pinned_cards().collect()).unwrap_or_default()
}

/// Rests the pointer on packet `ordinal` until its card is up, then presses P and waits for `cards` pinned and drawn.
pub(crate) fn pin_packet(h: &mut Harness<'_, State>, track: TrackId, ordinal: u64, cards: usize) {
    let at = at_packet(h, track, ordinal);
    h.hover_at(at);
    until(h, "the packet hovered", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered().is_some_and(|(_, o, _)| o.start == ordinal))
    });
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.key_press(Key::P);
    until(h, "the card pinned", |s| {
        let p = pinned(s);
        p.len() == cards && p.last().is_some_and(|p| p.first == ordinal && p.rect.is_some())
    });
}

/// Takes the pointer out of the window until the card under it is down.
fn leave(h: &mut Harness<'_, State>) {
    h.event(egui::Event::PointerGone);
    until(h, "the hover card down", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_none());
}

/// The card says P at its foot; P keeps it once the pointer leaves, with the fields the hover card only names.
#[test]
fn p_pins_the_card_under_the_pointer_with_every_field() {
    let (mut h, track) = video();
    let at = at_packet(&h, track, 30);
    h.hover_at(at);
    until(&mut h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    assert!(h.query_by_label("P").is_some(), "the foot names the key");
    assert!(h.query_by_label("decode time").is_none(), "named in the foot alone");

    pin_packet(&mut h, track, 30, 1);
    leave(&mut h);
    let [card] = &pinned(h.state())[..] else { panic!("one card") };
    let rect = card.rect.expect("drawn");
    assert!(rect.width() <= PINNED_WIDTH_PX_MAX + 0.5, "{rect:?}");
    assert!(h.query_by_label("decode time").is_some(), "a row of its own");
    assert!(h.query_by_label("lasts").is_some(), "its duration");
    let line = card.line.expect("a line");
    assert_eq!(line.past, None, "the item is in view");
    assert!((line.to.x - at.x).abs() < 1.0 && (line.to.y - at.y).abs() < 12.0, "{line:?} on the item at {at:?}");
}

/// A card pinned stays where it is while the window moves; its line ends at the lane's edge once its item is out of
/// view, and Go to brings the item back.
#[test]
fn an_arrow_says_where_the_item_went_and_go_to_brings_it_back() {
    let (mut h, track) = video();
    pin_packet(&mut h, track, 30, 1);
    leave(&mut h);
    let before = pinned(h.state())[0].rect;
    h.state_mut().view.pan(FloatSecs::of(5.0)).expect("pans");
    until(&mut h, "the arrow at the left edge", |s| {
        pinned(s).first().and_then(|p| p.line).is_some_and(|l| l.past == Some(PastEdge::Left))
    });
    assert_eq!(pinned(h.state())[0].rect, before, "the card stays put");
    let lanes = h.state().timeline.as_ref().and_then(Timeline::bodies_rect).expect("lanes");
    let line = pinned(h.state())[0].line.expect("a line");
    assert!((line.to.x - lanes.min.x).abs() < 1.0, "{line:?} at the lanes' edge {lanes:?}");

    h.get_by_label(GO_TO_LABEL).click();
    until(&mut h, "the item back in view", |s| {
        pinned(s).first().and_then(|p| p.line).is_some_and(|l| l.past.is_none())
    });
    assert_eq!(h.state().view.cursor(), Some(Tick(31 * VIDEO_FRAME.0)), "the cursor at its start");
}

/// Several cards are pinned at once, one item only once; Esc closes the last one and leaves the selection, which the
/// next Esc clears; the cross closes its card.
#[test]
fn esc_closes_the_last_card_before_it_clears_the_selection() {
    let (mut h, track) = video();
    pin_packet(&mut h, track, 30, 1);
    leave(&mut h);
    pin_packet(&mut h, track, 40, 2);
    h.key_press(Key::P);
    h.run_steps(3);
    assert_eq!(pinned(h.state()).len(), 2, "the same item is not pinned twice");
    leave(&mut h);

    let item = ItemRef { run: h.state().sample.run, track, ordinal: 30 };
    h.state_mut().view.select(Selection::item(item));
    h.key_press(Key::Escape);
    until(&mut h, "the last card closed", |s| pinned(s).len() == 1);
    assert_eq!(pinned(h.state())[0].first, 30, "the first one stays");
    assert_eq!(h.state().view.selection().items(), [item], "the selection stays");

    h.get_by_label(UNPIN_LABEL).click();
    until(&mut h, "the card closed by its cross", |s| pinned(s).is_empty());
    h.key_press(Key::Escape);
    until(&mut h, "the selection cleared", |s| s.view.selection().is_empty());
}

/// The commands do it without a pointer: the selected item's card is pinned, brought back and closed.
#[test]
fn the_commands_pin_the_selected_item_without_a_pointer() {
    let (mut h, track) = video();
    h.state_mut().view.ask_card(CardAct::Pin);
    h.run_steps(3);
    assert!(pinned(h.state()).is_empty(), "nothing under the pointer or selected");

    let run = h.state().sample.run;
    let s = h.state_mut();
    s.view.select(Selection::item(ItemRef { run, track, ordinal: 30 }));
    s.view.ask_card(CardAct::Pin);
    until(&mut h, "the selected item pinned", |s| {
        pinned(s).first().is_some_and(|p| p.first == 30 && p.line.is_some())
    });
    assert!(h.state().timeline.as_ref().and_then(Timeline::hover_popup).is_none(), "no hover card came up");

    h.state_mut().view.pan(FloatSecs::of(5.0)).expect("pans");
    until(&mut h, "its item out of view", |s| {
        pinned(s).first().and_then(|p| p.line).is_some_and(|l| l.past.is_some())
    });
    h.state_mut().view.ask_card(CardAct::GoToLast);
    until(&mut h, "its item back", |s| {
        pinned(s).first().and_then(|p| p.line).is_some_and(|l| l.past.is_none())
    });
    h.state_mut().view.ask_card(CardAct::CloseLast);
    until(&mut h, "the card closed", |s| pinned(s).is_empty());
}

/// One card more than the limit closes the oldest.
#[test]
fn one_card_past_the_limit_closes_the_oldest() {
    let (mut h, track) = video();
    let run = h.state().sample.run;
    for i in 0..=PINNED_CARDS_MAX as u64 {
        let s = h.state_mut();
        s.view.select(Selection::item(ItemRef { run, track, ordinal: i }));
        s.view.ask_card(CardAct::Pin);
        until(&mut h, "the item pinned", |s| pinned(s).last().is_some_and(|p| p.first == i));
    }
    let firsts: Vec<u64> = pinned(h.state()).iter().map(|p| p.first).collect();
    assert_eq!(firsts, (1..=PINNED_CARDS_MAX as u64).collect::<Vec<_>>());
}

/// Copy puts the whole card on the clipboard, a line per field.
#[test]
fn copy_takes_every_line_of_the_card() {
    let (mut h, track) = video();
    pin_packet(&mut h, track, 30, 1);
    leave(&mut h);
    h.get_by_label(COPY_LABEL).click();
    let mut copied = String::new();
    for _ in 0..5 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                copied.clone_from(t);
            }
        }
    }
    let first = copied.lines().next().unwrap_or_default();
    assert!(first.starts_with("IDR"), "the title first: {copied}");
    assert!(
        copied.lines().any(|l| l.starts_with("at\t")) && copied.lines().any(|l| l.starts_with("decode time\t")),
        "{copied}"
    );
}

/// The distance from a cursor that moves leaves the card's width: it grows for a longer one and never shrinks.
#[test]
fn a_moving_cursor_does_not_shrink_the_card() {
    let (mut h, track) = video();
    h.state_mut().view.set_cursor(None);
    pin_packet(&mut h, track, 30, 1);
    leave(&mut h);
    let width = |h: &mut Harness<'_, State>, cursor: i64| {
        h.state_mut().view.set_cursor(Some(Tick(cursor)));
        h.run_steps(3);
        pinned(h.state())[0].rect.expect("drawn").width()
    };
    let item = 31 * VIDEO_FRAME.0;
    let far = width(&mut h, item + 3_600_000_000_000 * 25 + 123_456_789);
    let near = width(&mut h, item + 1);
    assert!((near - far).abs() < 0.5, "{far} then {near}");
}

/// The harness over the frames of a live run, its largest group pinned with the pointer half way along it, and the
/// items pinned: those at the pointer (TL-55).
fn pinned_group() -> (Harness<'static, State>, LiveSample, core::ops::Range<u64>) {
    let (mut h, live) = live_frames();
    let ((a, b), group) = marks(&h, live.track).into_iter().max_by_key(|(_, o)| o.end - o.start).expect("a mark");
    assert!(group.end - group.start > 1_000, "a large group: {group:?}");
    let at = at_along(&h, live.track, f64::midpoint(a, b));
    h.hover_at(at);
    until(&mut h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.key_press(Key::P);
    until(&mut h, "the group pinned", |s| pinned(s).first().is_some_and(|p| p.rect.is_some()));
    leave(&mut h);
    // the lane's dimming eases out after the pointer left
    let track = live.track;
    until(&mut h, "the lane no longer dimmed", |s| last_spotlight(s, track).is_none());
    let pin = &pinned(h.state())[0];
    let items = pin.first..pin.first + pin.count;
    assert!(items.start > group.start && items.end < group.end, "{items:?} of {group:?}");
    assert!(
        items.contains(&u64::midpoint(group.start, group.end)),
        "those at the pointer: {items:?} of {group:?}"
    );
    (h, live, items)
}

/// The items the pinned group's card shows, by their ordinals, top to bottom, each with where its row is.
fn rows(h: &Harness<'_, State>, live: &LiveSample) -> Vec<(u64, Rect)> {
    let clock = h.state().view.clock();
    let marks = marks(h, live.track);
    let all = marks.iter().map(|(_, o)| o.start).min().unwrap_or(0)..marks.iter().map(|(_, o)| o.end).max().unwrap_or(0);
    let times: std::collections::HashMap<String, u64> = all
        .map(|o| (clock_time(clock, Tick(o.cast_signed() * LIVE_FRAME.0), None).to_string(), o))
        .collect();
    let mut rows: Vec<(u64, Rect)> = h
        .query_all_by_role(Role::Button)
        .filter_map(|n| Some((*times.get(n.accesskit_node().label()?.split(' ').next()?)?, n.rect())))
        .collect();
    rows.sort_by(|a, b| a.1.min.y.total_cmp(&b.1.min.y));
    rows
}

/// Turns the wheel over the card by `points` until the row of item `ordinal` shows.
fn scroll_to(h: &mut Harness<'_, State>, live: &LiveSample, (points, ordinal): (f32, u64)) {
    let card = pinned(h.state())[0].rect.expect("drawn");
    h.hover_at(card.center());
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, points),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    for _ in 0..100 {
        h.step();
        if rows(h, live).iter().any(|(o, _)| *o == ordinal) {
            return;
        }
    }
    panic!("item {ordinal} not in view: {:?}", rows(h, live));
}

/// A pinned group lists every item: it opens at the one under the pointer and scrolls to its first and its last, in a
/// card no higher than its share of the window that draws only the rows in view.
#[test]
fn a_pinned_group_scrolls_over_every_item() {
    let (mut h, live, group) = pinned_group();
    let middle = u64::midpoint(group.start, group.end);
    let bounded = |h: &Harness<'_, State>| {
        let (rows, card) = (rows(h, &live), pinned(h.state())[0].rect.expect("drawn"));
        assert!(card.height() <= h.ctx.content_rect().height() * 0.6 + 60.0, "{card:?}");
        assert!(rows.len() > 5 && rows.len() < 60, "the rows in view: {rows:?}");
        assert!(rows.windows(2).all(|w| w[1].0 == w[0].0 + 1), "none left out: {rows:?}");
        rows
    };
    let first = bounded(&h);
    let near = first[first.len() / 2].0;
    assert!(near.abs_diff(middle) <= (group.end - group.start) / 50, "opens at the pointer: {near} of {group:?}");
    scroll_to(&mut h, &live, (-1e7, group.end - 1));
    bounded(&h);
    leave(&mut h);
    h.snapshot("pinned_group");
    scroll_to(&mut h, &live, (1e7, group.start));
    bounded(&h);
}

/// A click on an item of a pinned group puts the cursor at that item.
#[test]
fn a_click_in_a_pinned_group_goes_to_the_item() {
    let (mut h, live, group) = pinned_group();
    scroll_to(&mut h, &live, (-1e7, group.end - 1));
    let rows = rows(&h, &live);
    let (item, rect) = rows[rows.len() / 2];
    click_at(&mut h, rect.center());
    until(&mut h, "the cursor at the item", |s| {
        s.view.cursor() == Some(Tick(item.cast_signed() * LIVE_FRAME.0))
    });
    assert_eq!(pinned(h.state())[0].first, group.start, "the card is still about the group");
}

/// Copy takes every item of a group, also those not in view.
#[test]
fn copy_takes_every_item_of_a_group() {
    let (mut h, _, group) = pinned_group();
    h.get_by_label(COPY_LABEL).click();
    let mut copied = String::new();
    for _ in 0..5 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                copied.clone_from(t);
            }
        }
    }
    let count = usize::try_from(group.end - group.start).expect("a count");
    assert_eq!(copied.lines().skip(1).filter(|l| l.contains('\t')).count(), count, "a line per item");
}
