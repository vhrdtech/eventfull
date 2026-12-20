//! A spectrogram over a span of its input: only the samples inside it are read, and the record names the span.

use eventfull_spectrogram::{Producer, Settings};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, StoreOptions};
use eventfull_time::{ClockKey, Tick, TickSpan};

use crate::{FIRST, PERIOD, RESTART, START, full_f32, read_cells, threads, write_input};

/// The first sample of the span and the samples it holds, inside the first stretch.
const FROM: usize = 5_000;
const HELD: usize = 5_000;

#[test]
fn a_span_spectrogram_covers_only_its_span() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let (mut w, mut s, input) = write_input(&project);
    s.push_samples(&input.values[0]).expect("first stretch");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    const { assert!(FROM + HELD < FIRST, "the span lies inside the first stretch") };
    let tick = |i: usize| START + (i as u64 * PERIOD).cast_signed();
    let span = TickSpan::new(Tick(tick(FROM)), Tick(tick(FROM + HELD))).expect("a span");
    let settings = Settings { span: Some(span), ..full_f32(Settings::averaged(64, 200, 16)) };
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&project, input.id, chain, input.track, settings, RunOptions::deterministic(), threads(2)).expect("producer");
    let def = p.def().clone();
    let progress = p.catch_up(chain).expect("caught up");
    let steps = (HELD as u64 - settings.span()) / u64::from(settings.step) + 1;
    assert_eq!((progress.lag(), progress.steps), (0, steps), "the steps of the span alone: {progress:?}");
    let run = p.run().id();
    p.finish().expect("closed");
    project.close().expect("project closed");

    let store = eventfull_store::Store::open(&path, StoreOptions::deterministic()).expect("reopened");
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(read.range.map(|r| (r.clock, r.span)), Some((ClockKey(0x5ec), span)), "the record names the span");
    store.close().expect("store closed");
    let (cells, ticks) = read_cells(&path, &def, 64);
    assert_eq!(cells.len() as u64, steps * 64, "every cell once");
    assert_eq!(ticks.get(&0), Some(&tick(FROM + 80)), "the first step centred 80 samples into the span");
}
