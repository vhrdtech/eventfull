//! The producer over a store: an i16 series of two stretches with clicks, its bursts read back from the project file
//! against the detector on the same values, whole and live.

use std::path::Path;

use eventfull_bursts::{Detector, Found, Producer, Settings};
use eventfull_core::{Burst, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{clicks, rate, settings};

/// A sample a microsecond on a 1 ns clock.
const PERIOD: u64 = 1_000;
const START: i64 = 3_000;
const SAMPLES: usize = 100_000;
/// The second stretch starts here, past a gap.
const RESTART: i64 = 1_000_000_000;

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn mono_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x1a),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: "mic".into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
        label: "sound".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::int(PERIOD).expect("positive"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The two stretches: clicks at 60 and 80 ms, then one at 70 ms past the gap.
fn stretches() -> [Vec<i16>; 2] {
    let pcm = |x: Vec<f32>| x.iter().map(|v| (v * 32_768.0).round() as i16).collect();
    [pcm(clicks(SAMPLES, &[60_000, 80_000], 0.1)), pcm(clicks(SAMPLES, &[70_000], 0.2))]
}

struct Input {
    id: RunId,
    track: TrackId,
    values: [Vec<i16>; 2],
}

fn write_input(store: &Store) -> (StoreWriter, SeriesWriter, Input) {
    let mut w = store.begin_run(&record("mic"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = mono_def(c);
    let s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = Input {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        values: stretches(),
    };
    (w, s, input)
}

/// The bursts the detector finds in the stretches' values, as (start tick, end tick, burst).
fn expected(input: &Input, s: &Settings) -> Vec<(i64, i64, Burst)> {
    let mut d = Detector::<f32>::new(s, rate()).expect("settings");
    let mut out = Vec::new();
    for (k, (x, origin)) in input.values.iter().zip([START, RESTART]).enumerate() {
        let first = (k * SAMPLES) as u64;
        d.restart(first);
        d.push(x.iter().map(|v| f32::from(*v) / 32_768.0));
        d.finish();
        let tick = |i: u64| origin + ((i - first) * PERIOD).cast_signed();
        out.extend(d.found().map(|f: Found| (tick(f.start), tick(f.end), f.burst)));
    }
    out
}

/// The bursts of track `def` of run `run`, read back.
fn read_back(path: &Path, run: RunId, def: &TrackDefOwned) -> Vec<(i64, i64, Burst)> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let track = eventfull_store::describe::track_def_id(def);
    let items = reader.chain_of(track).items(track, None).expect("items");
    assert!(items.stopped.is_none());
    items
        .items
        .iter()
        .map(|i| (i.start, i.end, Burst::from_ww_bytes(&i.payload).expect("a burst")))
        .collect()
}

#[test]
fn the_bursts_of_two_stretches_are_written_on_their_ticks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = write_input(&store);
    s.push_samples(&input.values[0]).expect("first stretch");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p = Producer::begin(&store, input.id, chain, input.track, settings(), RunOptions::deterministic()).expect("producer");
    let progress = p.catch_up(chain).expect("caught up");
    assert_eq!(progress.lag(), 0);
    let other = Producer::begin(
        &store,
        input.id,
        chain,
        input.track,
        Settings { fft: 64, ..settings() },
        RunOptions::deterministic(),
    )
    .expect("a rerun with other settings");
    let (run, def) = (p.run().id(), p.def().clone());
    assert_ne!(other.run().id(), run, "other settings are another run");
    other.finish().expect("closed empty");
    p.finish().expect("closed");
    let known = store.snapshot().expect("snapshot");
    assert!(known.runs.contains_key(&run) || known.closed.contains(&run), "the store knows the result's run");
    store.close().expect("store closed");

    let want = expected(&input, &settings());
    assert_eq!(want.len(), 3, "{want:#?}");
    assert_eq!(want[2].0 / 1_000_000, RESTART / 1_000_000 + 70, "the third on the second stretch's ticks");
    assert_eq!(read_back(&path, run, &def), want);
}

#[test]
fn a_span_reads_only_its_samples_and_is_recorded() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = write_input(&store);
    s.push_samples(&input.values[0]).expect("first stretch");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    // the second stretch alone, from its start to past its end
    let span = TickSpan::new(Tick(RESTART), Tick(RESTART + 1_000_000_000)).expect("a span");
    let over = Settings { span: Some(span), ..settings() };
    let mut p = Producer::begin(&store, input.id, chain, input.track, over, RunOptions::deterministic()).expect("producer");
    let progress = p.catch_up(chain).expect("caught up");
    assert_eq!(progress.lag(), 0, "samples outside the span count as read");
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(
        read.range.map(|r| (r.clock, r.span)),
        Some((ClockKey(0x5ec), span)),
        "the record names the span read"
    );
    store.close().expect("store closed");

    let want = expected(&input, &settings());
    assert_eq!(read_back(&path, run, &def), want[2..], "only the burst inside the span");
}

#[test]
fn a_live_input_is_followed_to_the_same_bursts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = write_input(&store);
    // sealed in the middle of the second click: it closes only later
    let part = 80_300;
    s.push_samples(&input.values[0][..part]).expect("part of the first stretch");
    s.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p = Producer::begin(&store, input.id, chain, input.track, settings(), RunOptions::deterministic()).expect("producer");
    let early = p.catch_up(chain).expect("early");
    assert!(early.read <= part as u64, "{early:?}");
    assert_eq!(p.written(), 1, "the first click, not the open second");
    s.push_samples(&input.values[0][part..]).expect("the rest");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    let late = p.catch_up(reader.chain_of(input.track)).expect("late");
    assert_eq!(late.lag(), 0);
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, &def), expected(&input, &settings()));
}

#[test]
fn the_bursts_of_two_inputs_of_one_label_are_two_tracks() {
    let of = |value: &str, instance| {
        let input = TrackDefOwned {
            dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: value.into() }],
            ..mono_def(1)
        };
        eventfull_store::describe::track_def_id(&eventfull_bursts::events_def(&input, 1, 1, instance))
    };
    assert_ne!(of("mic", 0), of("line", 0), "one result track per input");
    assert_eq!(of("mic", 0), of("mic", 0), "a rerun over the same input is the same track");
    assert_ne!(of("mic", 0), of("mic", 1), "a second result over one input is a track of its own");
}
