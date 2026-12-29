//! A lane's info window (TL-143): the track's overview (TL-328) with its picture, its lines that open the inspector, and
//! the pointer it takes from the lanes under it.

use std::time::Duration;

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_core::{Burst, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_store::{Aborted, LaneTrack, SeriesChain};
use eventfull_time::{ClockSpan, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::TimelineOptions;
use eventfull_view::Window;
use eventfull_view::inspect::overview::{Overview, TrackState, UNKNOWN};
use eventfull_view::inspect::section::Section;

use crate::widget::{State, harness_of, harness_themed, settle, state_of, tooltip};

/// The most steps a read is waited for, 5 ms each.
const READ_STEPS: usize = 2000;

/// Turns the wheel by `delta` at `at` with `modifiers` held, then steps until egui's smoothing has spent it; the view's
/// window after.
fn wheel(h: &mut Harness<'_, State>, at: Pos2, delta: Vec2, modifiers: Modifiers) -> Window {
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        modifiers,
    });
    for _ in 0..40 {
        h.step();
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    h.state().view.window()
}

/// Steps until the overview of `track`'s open window is read, on a thread of its own, and drawn.
pub(crate) fn read(h: &mut Harness<'_, State>, track: TrackId) {
    read_until(h, track, "an overview", |_| true);
}

/// Steps until the overview of `track`'s open window is `what`, as `is` says, and drawn.
fn read_until(h: &mut Harness<'_, State>, track: TrackId, what: &str, is: impl Fn(&Overview) -> bool) {
    for _ in 0..READ_STEPS {
        h.step();
        if h.state().timeline.as_ref().and_then(|t| t.overview(track)).is_some_and(&is) {
            h.run_steps(2);
            return;
        }
        // the read takes real time, which a step does not
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{what} of {track:?} never came");
}

/// The harness over the video sample with the video lane's info window open and read; the video track.
fn opened() -> (Harness<'static, State>, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let video = h.state().sample.more[0];
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(video);
    read(&mut h, video);
    (h, video)
}

/// The pointer and the wheel over a lane's info window leave the lanes under it: no time under the pointer, no pan, no
/// zoom, no scroll; beside the window the same wheel still pans and zooms.
#[test]
fn the_wheel_over_an_info_window_leaves_the_timeline() {
    let (mut h, video) = opened();
    let t = h.state().timeline.as_ref().expect("timeline");
    let window = t.info_rect(video).expect("the window shown");
    let lane = t.lane_rect(video).expect("the video's lane");
    let over = window.center();
    assert!(t.bodies_rect().expect("the lanes").contains(over), "the window lies over the lanes");
    let beside = egui::pos2(lane.right() - 40.0, lane.center().y);
    assert!(!window.contains(beside), "{beside:?} lies beside the window {window:?}");

    h.hover_at(beside);
    h.run_steps(2);
    assert!(h.state().view.skim().is_some(), "the pointer beside the window gives the time under it");
    h.hover_at(over);
    h.run_steps(2);
    assert_eq!(h.state().view.skim(), None, "the pointer over the window gives no time of the lanes under it");

    let before = h.state().view.window();
    for (what, delta, mods) in [
        ("a sideways wheel", vec2(-60.0, 0.0), Modifiers::NONE),
        ("Shift and the wheel", vec2(0.0, -60.0), Modifiers::SHIFT),
        ("Ctrl and the wheel", vec2(0.0, 60.0), Modifiers::COMMAND),
        ("the wheel", vec2(0.0, -60.0), Modifiers::NONE),
    ] {
        assert_eq!(wheel(&mut h, over, delta, mods), before, "{what} over the window moves the view");
        let t = h.state().timeline.as_ref().expect("timeline");
        assert_eq!(t.lane_rect(video), Some(lane), "{what} over the window scrolls the lanes");
    }

    let panned = wheel(&mut h, beside, vec2(-60.0, 0.0), Modifiers::NONE);
    assert_ne!(panned, before, "a sideways wheel beside the window pans");
    let zoomed = wheel(&mut h, beside, vec2(0.0, 60.0), Modifiers::COMMAND);
    assert!(
        zoomed.span().get() < panned.span().get(),
        "Ctrl and the wheel beside the window zoom in: {zoomed:?} after {panned:?}"
    );
}

/// A lane's info window has vhrd_egui's compact header: the track's name and a Close button in a band 26 points high
/// at the window's top, no egui title bar; Close closes it.
#[test]
fn an_info_window_has_the_compact_header() {
    let (mut h, video) = opened();
    let window = h.state().timeline.as_ref().expect("timeline").info_rect(video).expect("the window shown");
    let close = h.get_by_label("Close").rect();
    assert!(window.contains_rect(close), "the Close button {close:?} lies in the window {window:?}");
    assert!(
        close.bottom() <= window.top() + ve_theme::window::WINDOW_HEADER_H,
        "the Close button {close:?} lies in the header band at the top of {window:?}"
    );
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(h.state().timeline.as_ref().expect("timeline").info_open().is_empty(), "Close closes it");
}

/// What the button that shows the track over all of its time is called.
const PICTURE: &str = "The track over all of its time";

/// The harness over `sample` in `theme` with `track`'s info window open and read.
fn opened_in(sample: SampleStore, track: TrackId, theme: egui::Theme) -> Harness<'static, State> {
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1000.0, 700.0]), Some(theme));
    settle(&mut h, 8);
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(track);
    read(&mut h, track);
    h
}

fn overview(h: &Harness<'_, State>, track: TrackId) -> Overview {
    let t = h.state().timeline.as_ref().expect("timeline");
    t.overview(track).expect("read").clone()
}

/// The section the inspector of `track` stands at; None while it has no window.
fn inspected(h: &Harness<'_, State>, track: TrackId) -> Option<Section> {
    let t = h.state().timeline.as_ref().expect("timeline");
    t.inspected().find(|(l, _)| *l == LaneTrack::of(track)).map(|(_, s)| s)
}

/// Every line of the overview opens the inspector at its own section, the picture at the contents, and Inspect at the
/// overview.
#[test]
fn a_line_opens_the_inspector_at_its_section() {
    let (h, video) = opened();
    let lines = overview(&h, video).lines;
    let lines = lines.into_iter().map(|l| (format!("{}: ", l.name), l.section));
    let rest = [(PICTURE.to_owned(), Section::Contents), ("Inspect".to_owned(), Section::Overview)];
    for (label, section) in lines.chain(rest) {
        let (mut h, video) = opened();
        assert_eq!(inspected(&h, video), None);
        let button = h
            .get_all_by_role(egui::accesskit::Role::Button)
            .find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with(&label)))
            .unwrap_or_else(|| panic!("no button {label:?}"));
        button.click();
        h.run_steps(3);
        assert_eq!(inspected(&h, video), Some(section), "{label:?}");
        let t = h.state().timeline.as_ref().expect("timeline");
        assert!(t.info_rect(video).is_some(), "{label:?} leaves the info window open");
    }
}

/// A drag of its header moves the window, and it stays there.
#[test]
fn a_drag_of_the_header_moves_the_window() {
    let (mut h, video) = opened();
    let at = |h: &Harness<'_, State>| h.state().timeline.as_ref().expect("timeline").info_rect(video).expect("shown");
    let before = at(&h);
    let grip = before.center_top() + vec2(0.0, ve_theme::window::WINDOW_HEADER_H / 2.0);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    // up: it opens near the screen's bottom, which it does not leave
    let by = vec2(120.0, -60.0);
    h.hover_at(grip);
    h.step();
    h.event(press(grip, true));
    h.step();
    h.hover_at(grip + by);
    // the first frame past the click's distance begins the drag, the next one moves the window
    h.run_steps(2);
    h.event(press(grip + by, false));
    h.run_steps(3);
    let moved = at(&h).min - before.min;
    assert!((moved - by).length() < 1.0, "moved by {moved:?}, not {by:?}");
}

/// How many of the picture's pixels differ from its background, `picture` the button's rectangle.
fn marked(h: &mut Harness<'_, State>, theme: egui::Theme) -> usize {
    let r = h.get_by_label(PICTURE).rect();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ppp = h.ctx.pixels_per_point();
    let bg = Theme::for_egui(theme).colors.bg.to_array();
    // the lane alone, without the times under it
    let (x0, x1) = ((r.min.x * ppp) as u32 + 2, (r.max.x * ppp) as u32 - 2);
    let (y0, y1) = ((r.min.y * ppp) as u32 + 2, ((r.min.y + 70.0) * ppp) as u32);
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|(x, y)| img.get_pixel(*x, *y).0 != bg)
        .count()
}

/// On a screen lower than the window of `track`, the window stays on it and scrolls to its last button.
fn scrolls_to_its_end(h: &mut Harness<'_, State>, track: TrackId) {
    let screen = vec2(1000.0, 300.0);
    h.set_size(screen);
    h.run_steps(4);
    let window = h.state().timeline.as_ref().expect("timeline").info_rect(track).expect("shown");
    assert!(window.top() >= 0.0 && window.bottom() <= screen.y, "{window:?} on {screen:?}");
    let end = |h: &Harness<'_, State>| h.get_by_label("Inspect").rect();
    assert!(end(h).bottom() > window.bottom(), "the end is in sight unscrolled: {:?} in {window:?}", end(h));
    wheel(h, window.center(), vec2(0.0, -2000.0), Modifiers::NONE);
    assert!(window.contains_rect(end(h)), "{:?} in {window:?}", end(h));
}

/// The window of a track of each kind in `theme`: its picture draws the track, and a low screen scrolls it.
fn pictures(theme: egui::Theme, name: &str) {
    let series = SampleStore::new(5).expect("sample store");
    let phase = series.tracks[2];
    let last = |s: &SampleStore| *s.more.last().expect("a track added");
    let bursts = SampleStore::with_bursts(5).expect("sample store");
    let grid = SampleStore::with_spectrogram(3).expect("sample store");
    let video = SampleStore::with_video(5).expect("sample store");
    let packets = video.more[0];
    let kinds = [
        ("events", last(&bursts), bursts),
        ("series", phase, series),
        ("grid", last(&grid), grid),
        ("packets", packets, video),
    ];
    let mut all = SnapshotResults::new();
    for (kind, track, sample) in kinds {
        let mut h = opened_in(sample, track, theme);
        let marked = marked(&mut h, theme);
        assert!(marked > 200, "the picture of {kind} is as good as empty: {marked} pixels");
        let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
        h.snapshot_options(format!("info_{kind}_{name}"), &options);
        all.extend(h.take_snapshot_results());
        scrolls_to_its_end(&mut h, track);
    }
}

#[test]
fn each_kind_in_the_light_theme() {
    pictures(egui::Theme::Light, "light");
}

#[test]
fn each_kind_in_the_dark_theme() {
    pictures(egui::Theme::Dark, "dark");
}

/// A track with a chunk that does not read says so in its header and on its storage line, and still shows the rest.
#[test]
fn a_damaged_track_says_what_does_not_read() {
    let sample = SampleStore::new(9).expect("sample store");
    let ticks: Vec<i64> = (0..64).map(|i| i * 10_000_000).collect();
    let track = sample.damaged("can0.broken", &ticks, (8, 3)).expect("a damaged run");
    let h = opened_in(sample, track, egui::Theme::Light);
    let o = overview(&h, track);
    assert_eq!(o.state, TrackState::Damaged);
    let trouble = &o.named("Storage").expect("a line").trouble;
    assert!(trouble.contains("do not read"), "{trouble}");
    h.get_by_label(TrackState::Damaged.word());
    h.get_by_label(trouble);
    h.get_by_label(PICTURE);
}

/// A track without an item has no picture and dashes for what is not known.
#[test]
fn an_empty_track_has_no_picture() {
    let sample = SampleStore::with_noted_grid(3).expect("sample store");
    let track = *sample.more.last().expect("the grid");
    let h = opened_in(sample, track, egui::Theme::Light);
    let o = overview(&h, track);
    assert_eq!(o.state, TrackState::Empty);
    assert_eq!(o.numbers[2].value, UNKNOWN, "{:?}", o.numbers);
    h.get_by_label(TrackState::Empty.word());
    assert!(h.query_by_label(PICTURE).is_none(), "nothing to draw");
}

/// The window of a track being written says so and follows it: more items are counted without opening it again.
#[test]
fn a_track_being_written_is_read_again() {
    let sample = SampleStore::new(7).expect("sample store");
    let mut live = sample.live("live.events").expect("a live run");
    live.push(40).expect("push");
    live.cover_to(Tick(i64::MAX));
    let track = live.track;
    let mut h = opened_in(sample, track, egui::Theme::Light);
    let o = overview(&h, track);
    assert_eq!((o.state, o.numbers[0].value.as_str()), (TrackState::Live, "40"));
    h.get_by_label(TrackState::Live.word());
    live.push(60).expect("push");
    read_until(&mut h, track, "a count of the new items", |o| o.numbers[0].value == "100");
    live.close().expect("close");
}

/// The window of a track that stopped before its run no longer says it is being recorded (TL-370).
#[test]
fn a_track_that_stopped_before_its_run_is_not_live() {
    let sample = SampleStore::new(7).expect("sample store");
    let mut live = sample.live_series("stops", SeriesChain::Own).expect("a live run");
    live.push(40).expect("push");
    let track = live.track;
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let span = TickSpan::new(Tick(0), Tick(2_000_000)).expect("a span");
    let over = Some(ClockSpan { clock, span });
    sample.store.put(live.run(), &[track], over, Aborted::Refuse).expect("put");
    let h = opened_in(sample, track, egui::Theme::Light);
    assert_eq!(overview(&h, track).state, TrackState::Closed);
    live.close().expect("close");
}

/// A track computed from another names it, and the other names the track as its reader.
#[test]
fn a_derived_track_and_its_source_name_each_other() {
    let sample = SampleStore::new(240).expect("sample store");
    let frames = sample.tracks[0];
    let rate = sample.derived("can0.rate", (&["can0.frames"], None), &[0, 1_000_000]).expect("the derived run");
    let mut h = opened_in(sample, rate, egui::Theme::Light);
    let o = overview(&h, rate);
    let made = o.named("Made from").expect("a line");
    assert!(made.value.contains("can0.frames"), "{made:?}");
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(frames);
    read(&mut h, frames);
    let o = overview(&h, frames);
    let by = o.named("Read by").expect("a line");
    assert!(by.value.contains("can0.rate"), "{by:?}");
}

/// A burst from `start` to `end`, in milliseconds.
fn burst(start: i64, end: i64) -> (i64, i64, Burst) {
    let burst = Burst {
        peak: Default::default(),
        rise: Default::default(),
        energy: Default::default(),
        centroid: Default::default(),
        ratio: Default::default(),
        cut: false,
    };
    (start * 1_000_000, end * 1_000_000, burst)
}

/// A track lasts until the latest end of its items, whichever has it: not until the last one starts.
#[test]
fn a_track_of_spans_lasts_until_the_latest_end() {
    for (items, time) in [
        (vec![burst(0, 2_000)], "0 to 2.00 s"),
        (vec![burst(0, 4_000), burst(1_000, 1_100), burst(2_000, 2_100)], "0 to 4.00 s"),
    ] {
        let sample = SampleStore::new(9).expect("sample store");
        let track = sample.bursts("mic0.long", &items).expect("the spans");
        let h = opened_in(sample, track, egui::Theme::Light);
        let o = overview(&h, track);
        let value = &o.named("Time").expect("a line").value;
        let number = |s: &str| s.split_whitespace().nth(2).and_then(|n| n.parse::<f64>().ok());
        assert_eq!(number(value), number(time), "{value}");
        h.get_by_label(PICTURE);
    }
}

/// A damaged chunk at either end of a track leaves its time, its chunks and its picture: the directory knows them.
#[test]
fn a_track_damaged_at_an_end_keeps_its_time() {
    let ticks: Vec<i64> = (0..64).map(|i| i * 10_000_000).collect();
    for k in [0, 7] {
        let sample = SampleStore::new(9).expect("sample store");
        let track = sample.damaged("can0.broken", &ticks, (8, k)).expect("a damaged run");
        let h = opened_in(sample, track, egui::Theme::Light);
        let o = overview(&h, track);
        assert_eq!(o.state, TrackState::Damaged, "chunk {k}");
        let time = &o.named("Time").expect("a line").value;
        assert!(time.starts_with("0 to ") && time.contains("630"), "chunk {k}: {time}");
        assert_eq!(o.named("Storage").expect("a line").note, "8 chunks", "chunk {k}");
        h.get_by_label(PICTURE);
    }
}

/// A damaged chunk that only the mean length reads is named too: the picture is drawn from the summaries.
#[test]
fn a_chunk_only_the_mean_length_reads_is_named() {
    let sample = SampleStore::new(9).expect("sample store");
    let ticks: Vec<i64> = (0..20_000).map(|i| i * 1_000_000).collect();
    let track = sample.damaged("can0.broken", &ticks, (256, 30)).expect("a damaged run");
    let h = opened_in(sample, track, egui::Theme::Light);
    let o = overview(&h, track);
    assert_eq!(o.state, TrackState::Damaged);
    assert!(!o.named("Storage").expect("a line").trouble.is_empty(), "its bytes are named");
}

/// A grid whose summaries or whose cells do not read is damaged, not closed: its mean or its picture lacks them.
#[test]
fn a_damaged_grid_is_not_called_closed() {
    for summaries in [true, false] {
        let sample = SampleStore::with_spectrogram(3).expect("sample store");
        let track = *sample.more.last().expect("the grid");
        sample.damage_grid(track, summaries).expect("damaged");
        let h = opened_in(sample, track, egui::Theme::Light);
        let o = overview(&h, track);
        assert_eq!(o.state, TrackState::Damaged, "summaries {summaries}");
        assert!(!o.named("Storage").expect("a line").trouble.is_empty(), "summaries {summaries}");
        assert!(o.named("Time").expect("a line").note.contains("damaged"), "summaries {summaries}");
    }
}

/// The state, the picture and the bar of the storage line say what they are under the pointer.
#[test]
fn the_state_the_picture_and_the_share_explain_themselves() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("the bursts");
    let mut h = opened_in(sample, track, egui::Theme::Light);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let state = overview(&h, track).state;
    for (at, says) in [
        (h.get_by_label(state.word()).rect(), state.meaning()),
        (h.get_by_label(PICTURE).rect(), "All of its time; a click opens"),
        (h.get_by_label_contains("Storage: ").rect(), "of what its runs take on disk"),
    ] {
        h.hover_at(at.center());
        tooltip(&mut h, says);
    }
}
