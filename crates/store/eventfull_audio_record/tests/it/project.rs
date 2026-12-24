use std::time::Duration;

use eventfull_audio_in::{CaptureStream, EventOwned, FakeStep, StopCauseOwned, TakeMarkOwned, TakeOwned};
use eventfull_audio_record::{Recorder, RecorderOptions, Recording};
use eventfull_store::{RunOptions, Store, StoreOptions};
use exact_units::Count;

use super::{FORMAT, assert_holds, device, memory, open, record};

#[test]
fn a_recording_reads_from_a_reopened_project() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("take.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("creates");
    // 20 s: many chunks
    let (run, delivered) = record(&store, device(2_000, &[(700, FakeStep::Skip(7)), (1_500, FakeStep::Overrun(960))]), FORMAT);
    store.close().expect("closes");
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .expect("lists")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["take.wwt"], "the samples go into the project file like any series: no stream file");

    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
    assert_eq!(Recording::list(&store).expect("lists"), [run]);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(recording.segments().len(), 3);

    // a range of recorded frames, across the first gap
    let frame = FORMAT.frame_bytes();
    let (from, to) = (700 * 960 - 5, 700 * 960 + 5);
    let mut part = Vec::new();
    recording.samples(Some(from..to), |_, bytes| part.extend_from_slice(bytes)).expect("reads");
    assert_eq!(Some(part.as_slice()), delivered.samples.get(from as usize * frame..to as usize * frame));
}

#[test]
fn an_epoch_tells_a_stream_from_the_endpoints_others() {
    let key = |epoch| {
        let store = memory();
        let (_stream, source) = open(device(1, &[]), FORMAT);
        let recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), epoch)).expect("begins");
        let key = recorder.clock().key();
        let run = recorder.finish().expect("closes").run;
        let described = store.described(run).expect("described");
        let labels: Vec<_> = described.tracks.values().map(|d| d.label.as_str()).collect();
        assert_eq!(labels, ["Sound", "Sound.blocks", "Sound.events"]);
        key
    };
    let first = key(1);
    assert_eq!(key(1), first);
    assert_ne!(key(2), first);
}

/// Records `blocks` of the fake's blocks and events on with `recorder`.
fn go_on(stream: &mut impl CaptureStream, recorder: &mut Recorder, turns: usize) {
    for _ in 0..turns {
        if let Some(captured) = stream.next(Duration::ZERO).expect("delivers") {
            recorder.take(&captured).expect("records");
        }
    }
}

#[test]
fn a_take_tells_its_number_its_growing_size_and_where_what_happened() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("take.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("creates");
    let (mut stream, source) = open(device(2_000, &[(700, FakeStep::Skip(7))]), FORMAT);
    let mut options = RecorderOptions::new(RunOptions::deterministic(), 1);
    options.number = Count::new(3);
    let mut recorder = Recorder::begin(&store, &source, options).expect("begins");
    stream.start().expect("starts");
    recorder.measure(&store).expect("reads");
    assert_eq!((recorder.so_far().number.get(), recorder.so_far().stored.get()), (3, 0));

    go_on(&mut stream, &mut recorder, 500);
    recorder.measure(&store).expect("reads");
    let early = recorder.so_far().clone();
    while !recorder.stopped() {
        go_on(&mut stream, &mut recorder, 1);
    }
    recorder.measure(&store).expect("reads");
    let take = recorder.so_far().clone();

    assert!(early.marks.is_empty(), "nothing happened yet: {early:?}");
    assert!(
        0 < early.stored.get() && early.stored < take.stored,
        "{} then {}",
        early.stored.get(),
        take.stored.get()
    );
    assert_eq!(take.length.get(), 2_000 * 960 + 7, "the frames lost counted");
    let [gap, gone] = take.marks.as_slice() else {
        panic!("a gap and the stop: {:?}", take.marks)
    };
    assert!(
        matches!(gap, TakeMarkOwned { at, event: EventOwned::Discontinuity { .. } } if at.get() == 700 * 960),
        "{gap:?}"
    );
    let stop = EventOwned::Stopped { cause: StopCauseOwned::DeviceGone };
    assert_eq!(*gone, TakeMarkOwned { at: take.length, event: stop });
    let mut finished = recorder.finish().expect("closes");
    finished.measure(&store).expect("reads");
    let whole = finished.take.stored;
    assert_eq!(finished.take, TakeOwned { stored: whole, ..take.clone() }, "the take as it ended");
    assert!(whole >= take.stored, "the close sealed the rest: {} then {}", take.stored.get(), whole.get());
    store.close().expect("closes");
    let file = std::fs::metadata(&path).expect("the file").len();
    assert!(whole.get() < file, "the tracks' blocks are part of the file: {} of {file}", whole.get());
}
