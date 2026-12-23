//! A stretch without data says why in one word, once, and no text of a lane lies over another or is cut (TL-337).

use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, Ticks};
use eventfull_view::Orientation;

use crate::live_steady::{Said, head, said};
use crate::widget::{State, harness_of, over_seconds, overlay_harness, settle, state_of};

const MS: i64 = 1_000_000;
/// Channels of the lane of bits: an I/O expander's port.
const CHANNELS: usize = 8;
/// Samples a recording holds, one a millisecond: half a second.
const SAMPLES: usize = 500;
/// The second recording starts here, half a second after the first ends.
const SECOND: Tick = Tick(1_000 * MS);
/// A lane whose head has one line, its rows a point or two.
const LOW_PX: u16 = 26;
/// A lane whose rows are as thick as they get.
const NORMAL_PX: u16 = 130;

/// A lane of bits recorded twice, `px` thick, the cursor at `cursor`, over 2 s.
fn bits(px: u16, cursor: Tick) -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::short(9).expect("sample store");
    let values: Vec<bool> = (0..SAMPLES).flat_map(|i| (0..CHANNELS).map(move |c| (i >> c) & 1 == 1)).collect();
    let [track, again] =
        [Tick(0), SECOND].map(|from| sample.bits_recording("port", (from, Ticks(MS)), CHANNELS, &values).expect("a recording"));
    assert_eq!(track, again, "one track");
    let mut state = over_seconds(state_of(sample), 2.0);
    state.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(px));
    state.view.set_cursor(Some(cursor));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, track)
}

/// The texts over `track`'s lane, each whole within it.
fn over_lane(h: &Harness<'_, State>, track: TrackId) -> Vec<Said> {
    let t = h.state().timeline.as_ref().expect("timeline");
    let lane = t.lane_rect(track).expect("the lane on screen");
    let body = t.bodies_rect().expect("bodies on screen");
    let rect = lane.intersect(body);
    let texts = said(h, rect);
    let edge = |v: f32| (v * 10.0).round() as i32;
    for s in &texts {
        assert!(s.at[1] >= edge(rect.top()) - 5, "cut at the lane's top {rect:?}: {s:?}");
        assert!(s.at[1] + s.size[1] <= edge(rect.bottom()) + 5, "cut at the lane's bottom {rect:?}: {s:?}");
    }
    texts
}

fn overlap(a: &Said, b: &Said) -> bool {
    (0..2).all(|k| a.at[k] < b.at[k] + b.size[k] && b.at[k] < a.at[k] + a.size[k])
}

/// A lane of eight bits names each stretch no run recorded once, over its rows. The cursor's values show only where
/// there are values and room for them: inside a recording at a normal height, none in the gap or after the end, and
/// none at the smallest height, whose rows are thinner than a text.
#[test]
fn a_lane_of_bits_says_not_recording_once() {
    for px in [LOW_PX, NORMAL_PX] {
        // the last by the end of the first recording: its values lie beside the band's name
        for (cursor, inside) in [(250, true), (750, false), (1_700, false), (495, true)] {
            let (h, track) = bits(px, Tick(cursor * MS));
            let at = format!("{px} points high, the cursor at {cursor} ms");
            let texts = over_lane(&h, track);
            let count = |f: &dyn Fn(&str) -> bool| texts.iter().filter(|s| f(&s.text)).count();
            assert_eq!(count(&|t| t == "not recording"), 2, "{at}: the gap and after the end: {texts:?}");
            let values = if inside && px == NORMAL_PX { CHANNELS } else { 0 };
            assert_eq!(count(&|t| t.ends_with("true") || t.ends_with("false")), values, "{at}: {texts:?}");
            assert_eq!(texts.len(), 2 + values, "{at}: nothing else: {texts:?}");
            for (i, a) in texts.iter().enumerate() {
                for b in &texts[i + 1..] {
                    assert!(!overlap(a, b), "{at}: {a:?} over {b:?}");
                }
            }
        }
    }
}

/// A series lane writes no dash where nothing was recorded: the band's name says it.
#[test]
fn a_series_lane_writes_no_dash_beside_not_recording() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut rec = sample.live_recording("rec", 0).expect("a recording");
    rec.push(SAMPLES * 10).expect("samples");
    let track = rec.series_track;
    rec.close().expect("stopped");
    let mut state = over_seconds(state_of(sample), 2.0);
    state.view.set_cursor(Some(Tick(750 * MS)));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    let texts: Vec<String> = over_lane(&h, track).into_iter().map(|s| s.text).collect();
    assert!(texts.iter().any(|t| t == "not recording"), "{texts:?}");
    assert!(texts.iter().all(|t| !t.contains('\u{2013}')), "{texts:?}");
}

/// An events track armed and without an event says "no events" in its head, with a cursor and without, and draws no
/// band there. Past the end of its run the band says "not recording" and the head nothing.
#[test]
fn an_armed_track_without_events_says_no_events() {
    let sample = SampleStore::short(9).expect("sample store");
    let live = sample.live_put_over("armed", (0, 1_500 * MS)).expect("a live run");
    let track = live.track;
    live.cover_to(Tick(1_500 * MS));
    let mut state = over_seconds(state_of(sample), 2.0);
    state.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(LOW_PX));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    let words = |h: &Harness<'_, State>| head(h, track).into_iter().map(|s| s.text).collect::<Vec<_>>();
    assert!(words(&h).contains(&"no events".to_owned()), "without a cursor: {:?}", words(&h));
    h.state_mut().view.set_cursor(Some(Tick(500 * MS)));
    settle(&mut h, 8);
    assert!(words(&h).contains(&"no events".to_owned()), "at the cursor: {:?}", words(&h));
    // the run is put up to 1.5 s: the band after that is all the lane says
    let texts = |h: &Harness<'_, State>| over_lane(h, track).into_iter().map(|s| s.text).collect::<Vec<_>>();
    assert_eq!(texts(&h), ["not recording"]);
    live.close().expect("close");
    h.state_mut().view.set_cursor(Some(Tick(1_800 * MS)));
    settle(&mut h, 8);
    assert!(!words(&h).contains(&"no events".to_owned()), "in the band: {:?}", words(&h));
    assert_eq!(texts(&h), ["not recording"]);
}

/// An events track that holds events says nothing in its head at a cursor between them: "no events" is for a track
/// that holds none. At its first event, where the stretch not recorded before it ends, it counts the events.
#[test]
fn a_cursor_beside_the_events_leaves_the_head_without_a_word() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut live = sample.live_put_over("bus", (100 * MS, 1_500 * MS)).expect("a live run");
    live.push(3).expect("events");
    let track = live.track;
    live.cover_to(Tick(1_500 * MS));
    let mut state = over_seconds(state_of(sample), 2.0);
    state.view.set_cursor(Some(Tick(1_400 * MS)));
    state.layout.lane_mut(track).set_size_px(Orientation::Horizontal, Some(LOW_PX));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    let words = |h: &Harness<'_, State>| head(h, track).into_iter().map(|s| s.text).collect::<Vec<_>>();
    let beside = words(&h);
    assert!(!beside.is_empty(), "the head is on screen");
    assert!(!beside.contains(&"no events".to_owned()), "past the events: {beside:?}");
    h.state_mut().view.set_cursor(Some(Tick(100 * MS)));
    settle(&mut h, 8);
    let there = words(&h);
    assert!(there.iter().any(|w| w.ends_with("items")), "at the first event, where the band ends: {there:?}");
}

/// The names of a lane's event layers stay where they are while the cursor goes from an event to a stretch between two.
#[test]
fn the_chips_of_event_layers_hold_still_as_the_cursor_leaves_an_event() {
    const STEPS: i64 = 40;
    let mut h = overlay_harness(11, |s| (s.tracks[0], vec![s.tracks[1]]));
    let track = h.state().sample.tracks[0];
    let window = h.state().view.visible().expect("a window");
    let (from, wide) = (window.start().0, window.end().0 - window.start().0);
    let is_value = |text: &str| text.ends_with("item") || text.ends_with("items");
    let (mut names, mut seen) = (None, [false; 2]);
    for k in 1..STEPS {
        h.state_mut().view.set_cursor(Some(Tick(from + wide / STEPS * k)));
        settle(&mut h, 2);
        let (values, others): (Vec<Said>, Vec<Said>) = head(&h, track).into_iter().partition(|s| is_value(&s.text));
        seen[usize::from(values.is_empty())] = true;
        let places: Vec<_> = others.into_iter().filter(|s| !s.text.is_empty()).map(|s| (s.text, s.at)).collect();
        let first = names.get_or_insert_with(|| places.clone());
        assert_eq!(*first, places, "step {k} of {STEPS}");
    }
    assert_eq!(seen, [true, true], "the cursor stood on an event and beside all of them");
}
