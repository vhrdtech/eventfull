//! The Contents section of a track's inspector (TL-348): its figures over the samples' tracks, and pictures of them.

use std::time::{Duration, Instant};

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::{LaneTrack, SeriesChain};
use eventfull_timeline::widget::TimelineOptions;
use eventfull_view::inspect::section::Section;

use crate::inspector::{click, has, inspect};
use crate::widget::{State, harness_of, harness_themed, settle, state_of};

/// The longest a count may take on a busy PC.
const COUNT_MAX: Duration = Duration::from_secs(60);

/// Steps until `done` holds: the count runs on a thread of its own, so no number of frames is enough for it.
fn step_until(h: &mut Harness<'static, State>, what: &str, done: impl Fn(&Harness<'static, State>) -> bool) {
    let start = Instant::now();
    loop {
        h.step();
        if done(h) {
            return;
        }
        assert!(start.elapsed() < COUNT_MAX, "{what}: not after {COUNT_MAX:?}");
    }
}

/// The Contents section of `track` in `h`, once the whole of it is counted.
fn count_whole(h: &mut Harness<'static, State>, track: TrackId) {
    settle(h, 8);
    inspect(h, track, Section::Contents);
    step_until(h, "the whole track counted", |h| h.state().timeline.as_ref().is_some_and(|t| t.settled()));
    h.run_steps(3);
}

/// The Contents section of the last track `sample` adds.
fn contents(sample: SampleStore) -> (Harness<'static, State>, TrackId) {
    let track = *sample.more.last().expect("a track added");
    let mut h = harness_of(state_of(sample));
    count_whole(&mut h, track);
    (h, track)
}

/// The fields of an item name themselves, with their unit: none of it is known to the code.
#[test]
fn an_events_track_shows_its_items_and_each_field() {
    let (h, _) = contents(SampleStore::with_bursts(5).expect("sample store"));
    for text in [
        "Items along time",
        "Below: items a second",
        "quiet between: least",
        "centroid: least",
        "Hz",
    ] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
    assert!(!has(&h, "Counted "), "a whole count has no progress");
}

/// Each value of a sample has figures of its own, picked over them.
#[test]
fn a_series_shows_the_value_picked() {
    let (mut h, _) = contents(SampleStore::with_stereo(5).expect("sample store"));
    for text in ["Samples along time", "In all", "rms"] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
    // the second channel is the first at half its size, and says so in its range
    let range = |h: &Harness<'_, State>| {
        let figure = h.query_all_by_label_contains("Samples along time").next().expect("the envelope");
        figure.accesskit_node().label().expect("it says what it shows")
    };
    let first = range(&h);
    click(&mut h, "[1]");
    assert_ne!(range(&h), first);
}

#[test]
fn a_grid_shows_its_picture_and_its_axis() {
    let (h, _) = contents(SampleStore::with_spectrogram(5).expect("sample store"));
    for text in ["Heat map over frequency", "Mean and most along frequency", "Cells by value"] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// The figures of a live track take in what is written while they stand.
#[test]
fn a_live_track_counts_on() {
    let sample = SampleStore::new(5).expect("sample store");
    let mut live = sample.live_series("grows", SeriesChain::Own).expect("a live run");
    live.push(1_000).expect("pushed");
    let track = live.track;
    let mut h = harness_of(state_of(sample));
    count_whole(&mut h, track);
    assert!(has(&h, "still being written"));
    step_until(&mut h, "the first samples", |h| has(h, "1\u{2009}000 samples"));
    live.push(2_000).expect("pushed");
    step_until(&mut h, "the samples written since", |h| has(h, "3\u{2009}000 samples"));
    live.close().expect("closed");
    step_until(&mut h, "the end of the run", |h| !has(h, "still being written"));
}

/// Another section open, the figures of a whole count stay for the way back.
#[test]
fn a_whole_count_is_kept_while_another_section_is_open() {
    let (mut h, track) = contents(SampleStore::with_bursts(5).expect("sample store"));
    let to = |h: &mut Harness<'static, State>, section| {
        h.state_mut().timeline.as_mut().expect("timeline").inspect(LaneTrack::of(track), section);
        h.step();
    };
    to(&mut h, Section::Storage);
    assert!(!has(&h, "Items along time"));
    to(&mut h, Section::Contents);
    assert!(has(&h, "Items along time"), "nothing is counted again");
}

/// The Type section says beside each field what it holds in this track, from the one count Contents draws too.
#[test]
fn the_type_section_shows_each_fields_values() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("a track added");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Type);
    step_until(&mut h, "the whole track counted", |h| h.state().timeline.as_ref().is_some_and(|t| t.settled()));
    h.run_steps(3);
    for text in ["in this track", "centroid: least", "cut: "] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
    h.state_mut().timeline.as_mut().expect("timeline").inspect(LaneTrack::of(track), Section::Contents);
    h.step();
    assert!(has(&h, "Items along time"), "nothing is counted again");
}

/// The page of the last track of each of `of`, in `theme`.
fn pictures(theme: egui::Theme, name: &str) {
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
    let of = [
        ("events", SampleStore::with_bursts(5)),
        ("series", SampleStore::with_stereo(5)),
        ("grid", SampleStore::with_spectrogram(5)),
    ];
    let mut all = SnapshotResults::new();
    for (kind, sample) in of {
        let sample = sample.expect("sample store");
        let track = *sample.more.last().expect("a track added");
        let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 800.0]), Some(theme));
        count_whole(&mut h, track);
        h.snapshot_options(format!("inspector_contents_{kind}_{name}"), &options);
        all.extend_harness(&mut h);
    }
}

#[test]
fn the_figures_in_the_light_theme() {
    pictures(egui::Theme::Light, "light");
}

#[test]
fn the_figures_in_the_dark_theme() {
    pictures(egui::Theme::Dark, "dark");
}
