use eventfull_audio_in::FakeStep;
use eventfull_audio_record::{Recorder, RecorderOptions, Recording};
use eventfull_store::{RunOptions, Store, StoreOptions};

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
