//! Which channels a take keeps and which tracks they go onto (AUD-13).

use std::time::Duration;

use eventfull_audio_in::{CaptureStream, Captured};
use eventfull_audio_record::{RecordError, Recorder, RecorderOptions, Recording, Route, Spread, begun_by, is_samples};
use eventfull_core::{RunId, ShownHint};
use eventfull_store::{Aborted, Catalogue, RunOptions, Store};
use exact_units::{Count, Index};

use super::{FORMAT, device, memory, open};

/// The options of take `number`, routed by `route`.
fn options(route: Route, number: u32) -> RecorderOptions {
    let mut options = RecorderOptions::new(RunOptions::deterministic(), u64::from(number));
    options.route = route;
    // the fake delivers each take alike: the nonce tells their runs apart
    options.run.nonce = u64::from(number);
    options.number = Count::new(number);
    options
}

/// Records twenty blocks with `options`; the take's run and what the device delivered.
fn take(store: &Store, options: RecorderOptions) -> (RunId, Vec<u8>) {
    let (mut stream, source) = open(device(20, &[]), FORMAT);
    let mut recorder = Recorder::begin(store, &source, options).expect("begins");
    let mut delivered = Vec::new();
    stream.start().expect("starts");
    while !recorder.stopped() {
        let captured = stream.next(Duration::ZERO).expect("delivers").expect("the fake never waits");
        if let Captured::Block(block) = &captured {
            delivered.extend_from_slice(block.samples.as_slice());
        }
        recorder.take(&captured).expect("records");
    }
    (recorder.finish().expect("closes").run, delivered)
}

/// The labels of the tracks of `run`, in ascending order.
fn labels(store: &Store, run: RunId) -> Vec<String> {
    let described = store.described(run).expect("described");
    let mut labels: Vec<_> = described.tracks.values().map(|def| def.label.clone()).collect();
    labels.sort();
    labels
}

/// The channels of each samples' track of `run`, counted from 0.
fn channels(store: &Store, run: RunId) -> Vec<Vec<u16>> {
    let tracks = Recording::open(store, run).expect("opens").tracks().clone();
    tracks
        .samples
        .iter()
        .map(|track| track.channels.iter().map(|channel| channel.get()).collect())
        .collect()
}

#[test]
fn the_channels_share_a_track_unless_told_apart() {
    let store = memory();

    let (run, delivered) = take(&store, options(Route::default(), 1));

    assert_eq!(channels(&store, run), [vec![0, 1]]);
    assert_eq!(labels(&store, run), ["Sound", "Sound.blocks", "Sound.events"]);
    assert!(super::samples(&Recording::open(&store, run).expect("opens")) == delivered);
}

#[test]
fn channels_apart_get_a_track_each_and_read_back_as_delivered() {
    let store = memory();
    let route = Route { spread: Spread::Apart, off: Vec::new() };

    let (run, delivered) = take(&store, options(route, 1));

    assert_eq!(channels(&store, run), [vec![0], vec![1]]);
    assert_eq!(labels(&store, run), ["Sound.blocks", "Sound.ch 1", "Sound.ch 2", "Sound.events"]);
    let recording = Recording::open(&store, run).expect("opens");
    assert!(super::samples(&recording) == delivered, "woven back into the stream the device delivered");
    let described = store.described(run).expect("described");
    assert_eq!(described.tracks.values().filter(|def| is_samples(def)).count(), 2);
}

#[test]
fn a_channel_off_is_left_out_of_the_store() {
    let store = memory();
    for (number, spread) in [(1, Spread::Together), (2, Spread::Apart)] {
        // a channel the stream lacks is ignored
        let route = Route { spread, off: vec![Index::new(0), Index::new(9)] };

        let (run, delivered) = take(&store, options(route, number));

        assert_eq!(channels(&store, run), [vec![1]], "{spread:?}");
        assert_eq!(labels(&store, run), ["Sound.blocks", "Sound.ch 2", "Sound.events"], "{spread:?}");
        let second: Vec<u8> = delivered.chunks(FORMAT.frame_bytes()).flat_map(|frame| frame.iter().skip(4).copied()).collect();
        let mut kept = Vec::new();
        let recording = Recording::open(&store, run).expect("opens");
        recording.samples(None, |_, bytes| kept.extend_from_slice(bytes)).expect("reads");
        assert!(kept == second, "the second channel alone, {spread:?}");
    }
}

#[test]
fn a_take_with_every_channel_off_is_refused() {
    let store = memory();
    let (_stream, source) = open(device(1, &[]), FORMAT);
    let route = Route {
        spread: Spread::Together,
        off: vec![Index::new(0), Index::new(1)],
    };

    let refused = Recorder::begin(&store, &source, options(route, 1));

    assert!(matches!(refused, Err(RecordError::NoChannel { .. })));
    assert_eq!(Recording::list(&store).expect("lists"), [], "nothing begun");
}

#[test]
fn takes_share_tracks_until_one_begins_its_own() {
    let store = memory();
    let own = |number| {
        let mut options = options(Route::default(), number);
        options.begun_by = Some(Count::new(2));
        options
    };
    let tracks = |run| Recording::open(&store, run).expect("opens").tracks().all();

    let (first, _) = take(&store, options(Route::default(), 1));
    let (second, _) = take(&store, own(2));
    let (third, _) = take(&store, own(3));
    let (fourth, _) = take(&store, options(Route::default(), 4));

    assert_eq!(tracks(first), tracks(fourth), "without a take named they share the first's");
    assert_eq!(tracks(second), tracks(third), "the third goes on the second's");
    assert!(tracks(first).iter().all(|track| !tracks(second).contains(track)), "tracks of its own");
    assert_eq!(labels(&store, second), ["Sound take 2", "Sound take 2.blocks", "Sound take 2.events"]);
    let begun = [first, second, third].map(|run| begun_by(&store, run).expect("reads"));
    assert_eq!(begun, [None, Some(Count::new(2)), Some(Count::new(2))]);
}

#[test]
fn only_the_blocks_lane_starts_hidden() {
    let store = memory();

    let (run, _) = take(&store, options(Route::default(), 1));

    let tracks = Recording::open(&store, run).expect("opens").tracks().clone();
    store.put(run, &tracks.all(), None, Aborted::Refuse).expect("shown");
    let mut catalogue = Catalogue::new();
    catalogue.refresh(&store, &store.subscribe().take()).expect("refreshes");
    let hidden: Vec<_> = catalogue
        .tracks()
        .facts()
        .filter(|facts| facts.hints.shown == ShownHint::Hidden)
        .map(|facts| facts.id)
        .collect();
    assert_eq!(hidden, [tracks.blocks]);
}
