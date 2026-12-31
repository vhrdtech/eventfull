//! The producer over a store: bursts on a 1 ns clock, their counts per window read back from the result's series,
//! whole, filtered on their peak, live, and rerun with other settings.

use std::path::Path;
use std::sync::OnceLock;

use eventfull_core::{BURST_PATH, Burst, EventsDef, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_rate::{Cause, Error, EventsProducer, FieldError, FilterOwned, InputError, Producer, SettingsOwned};
use eventfull_store::{CloseAs, EventsWriter, ReadMode, RunOptions, RunReader, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Fixed, Magnitude, Micros, Nanos};
use shrink_wrap::prelude::*;
use ww_snapshots::ww_self::ApiBundleOwned;
use ww_snapshots::ww_self::signature::no_resolve;
use ww_tape::{ClockNum, DimensionOwned, Ends, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::naive;

/// The snapshots a build of this workspace sees, from its `Cargo.lock` only: `exact_units`' for a burst's peak.
fn snapshots() -> &'static ww_snapshots::Resolver {
    static RESOLVER: OnceLock<ww_snapshots::Resolver> = OnceLock::new();
    RESOLVER.get_or_init(|| ww_snapshots::Resolver::offline(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")))
}

/// A burst's peak's definition found in [snapshots].
fn resolve(v: &FullVersionOwned) -> Option<&'static ApiBundleOwned> {
    snapshots().snapshot(v)
}

/// Bursts in the input.
const ITEMS: usize = 400;

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "detector".into(),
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

fn bursts_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0xb0),
        clock: ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "mic".into() }],
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(BURST_PATH)),
        label: "mic bursts".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The input's bursts as (start tick, peak): clusters of close ones, quiet stretches between, peaks from 0.05 to 0.95.
fn bursts() -> Vec<(i64, f32)> {
    let mut t = 2_000_000;
    (0..ITEMS)
        .map(|i| {
            t += if i % 50 == 49 {
                40_000_000
            } else {
                100_000 + (i64::try_from(i).expect("few items") * 7_919) % 900_000
            };
            (t, 0.05 + (i * 37 % 19) as f32 * 0.05)
        })
        .collect()
}

struct Input {
    id: RunId,
    track: TrackId,
    items: Vec<(i64, f32)>,
}

fn write_input(store: &Store) -> (StoreWriter, EventsWriter, Input) {
    let mut w = store.begin_run(&record(), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = bursts_def(c);
    let e = w.add_events_track(&def).expect("events");
    let input = Input {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        items: bursts(),
    };
    (w, e, input)
}

fn push(e: &mut EventsWriter, items: &[(i64, f32)]) {
    for &(t, peak) in items {
        let burst = Burst {
            peak: Fixed::try_new(peak).expect("finite"),
            rise: Fixed::try_new(0.0).expect("finite"),
            energy: Fixed::try_new(0.0).expect("finite"),
            centroid: Fixed::try_new(0.0).expect("finite"),
            ratio: Fixed::try_new(0.0).expect("finite"),
            cut: false,
        };
        let mut buf = [0u8; 64];
        let bytes = burst.to_ww_bytes(&mut buf).expect("encoded");
        e.push(Tick(t), Tick(t + 1_000), 0, bytes).expect("pushed");
    }
}

/// Windows of 10 ms each 2.5 ms.
fn settings() -> SettingsOwned {
    SettingsOwned::every(Nanos::new(10_000_000), Nanos::new(2_500_000))
}

fn peak_over(level: f64) -> SettingsOwned {
    SettingsOwned {
        filter: Some(FilterOwned { field: "peak".into(), above: Some(level), below: None }),
        ..settings()
    }
}

/// The counts of the series track `def` of run `run`, read back, and the track's first tick.
fn read_back(path: &Path, run: RunId, def: &TrackDefOwned) -> Vec<u32> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let track = eventfull_store::describe::track_def_id(def);
    let read = reader.chain_of(track).samples::<u32>(track, None).expect("samples");
    assert!(read.stopped.is_none(), "{:?}", read.stopped);
    assert_eq!(read.runs.len(), 1, "one run of samples, no gap");
    read.runs[0].values.clone()
}

/// The naive counts of the items whose peak passes `keep`.
fn expected(items: &[(i64, f32)], s: &SettingsOwned, keep: impl Fn(f32) -> bool) -> Vec<u32> {
    let starts: Vec<i64> = items.iter().map(|i| i.0).collect();
    let all = naive(s.window.get().cast_signed(), s.step.get().cast_signed(), &starts, None);
    let kept: Vec<i64> = items.iter().filter(|i| keep(i.1)).map(|i| i.0).collect();
    let (window, step) = (s.window.get().cast_signed(), s.step.get().cast_signed());
    let first = all.0.div_euclid(step);
    (0..i64::try_from(all.1.len()).expect("few windows"))
        .map(|k| {
            let at = (first + k) * step;
            kept.iter().filter(|&&t| at <= t && t < at + window).count() as u32
        })
        .collect()
}

#[test]
fn the_counts_per_window_of_a_closed_input_are_written_and_a_rerun_is_another_run() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.items);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve).expect("producer");
    assert_eq!(p.catch_up(chain).expect("caught up").lag(), 0);
    assert!(p.written() > 0, "the windows closed so far are written");
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    let mut q =
        Producer::begin(&store, (input.id, chain, input.track), &peak_over(0.5), RunOptions::deterministic(), &resolve).expect("rerun");
    let (rerun, rerun_def) = (q.run().id(), q.def().clone());
    assert_ne!(rerun, run, "other settings are another run");
    q.catch_up(chain).expect("caught up");
    assert_eq!(q.unread(), 0, "every burst's peak reads");
    q.finish().expect("closed");
    let again = Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve);
    assert!(matches!(again, Err(Error::Store(_))), "the same settings are the same run, refused twice");
    store.close().expect("store closed");

    let want = expected(&input.items, &settings(), |_| true);
    assert!(want.contains(&0), "quiet stretches make empty windows");
    assert!(want.iter().any(|&c| c > 2), "clusters fill windows");
    assert_eq!(read_back(&path, run, &def), want);
    assert_eq!(read_back(&path, rerun, &rerun_def), expected(&input.items, &peak_over(0.5), |p| f64::from(p) > 0.5));
    assert_eq!(def.label, "mic bursts rate");
}

#[test]
fn a_span_is_recorded_as_the_range_read() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.items);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let span = TickSpan::new(Tick(0), Tick(1_000_000)).expect("a span");
    let over = SettingsOwned { span: Some(span), ..settings() };
    let mut p = Producer::begin(&store, (input.id, chain, input.track), &over, RunOptions::deterministic(), &resolve).expect("producer");
    p.catch_up(chain).expect("caught up");
    let run = p.run().id();
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(read.range.map(|r| r.span), Some(span), "the record names the span read");
    store.close().expect("store closed");
}

#[test]
fn a_live_input_is_followed_to_the_same_counts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    let part = ITEMS / 3;
    push(&mut e, &input.items[..part]);
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &peak_over(0.3), RunOptions::deterministic(), &resolve).expect("producer");
    let early = p.catch_up(chain).expect("early");
    assert_eq!(early.read, part as u64, "{early:?}");
    let written = p.written();
    let last = input.items[part - 1].0;
    assert!(written > 0, "windows closed by the sealed items");
    assert!(
        written <= u64::try_from((last - 2_000_000) / 2_500_000).expect("positive") + 1,
        "no window still open at the last sealed item is written"
    );
    push(&mut e, &input.items[part..]);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(reader.chain_of(input.track)).expect("late").lag(), 0);
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, &def), expected(&input.items, &peak_over(0.3), |p| f64::from(p) > 0.3));
}

#[test]
fn an_input_without_the_field_or_not_of_events_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.items[..3]);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let begin =
        |s: SettingsOwned, track: TrackId| Producer::begin(&store, (input.id, chain, track), &s, RunOptions::deterministic(), &resolve);
    let missing = SettingsOwned {
        filter: Some(FilterOwned { field: "peak.x".into(), above: Some(0.0), below: None }),
        ..settings()
    };
    assert!(matches!(begin(missing, input.track), Err(Error::Field(FieldError::NoField))));
    let nested = SettingsOwned {
        filter: Some(FilterOwned { field: "loudness".into(), above: Some(0.0), below: None }),
        ..settings()
    };
    assert!(matches!(begin(nested, input.track), Err(Error::Field(FieldError::NoField))));
    assert!(matches!(begin(settings(), TrackId(0xdead)), Err(Error::Input(InputError::NoTrack))));
    assert_eq!(Producer::cause(&begin(settings(), TrackId(0xdead)).err().expect("refused")), Cause::Input);
    let by_name = Producer::begin(&store, (input.id, chain, input.track), &peak_over(0.5), RunOptions::deterministic(), &no_resolve);
    assert!(by_name.is_ok(), "a peak is exact_units' Fixed, read by its name");
    let cut = SettingsOwned {
        filter: Some(FilterOwned { field: "cut".into(), above: Some(0.5), below: None }),
        ..settings()
    };
    let mut p = begin(cut, input.track).expect("a bool field");
    p.catch_up(chain).expect("caught up");
    assert_eq!(p.unread(), 0, "a bool reads as 0 or 1");
    store.close().expect("store closed");
}

#[test]
fn the_rates_of_two_inputs_of_one_label_are_two_tracks() {
    let step = exact_units::Ratio64::int(1_000).expect("positive");
    let of = |value: &str, instance| {
        let input = TrackDefOwned {
            dimensions: vec![DimensionOwned { name: "input".into(), value: value.into() }],
            ..bursts_def(1)
        };
        eventfull_store::describe::track_def_id(&eventfull_rate::series_def(&input, 1, 1, (step, instance)))
    };
    assert_ne!(of("mic", 0), of("line", 0), "one result track per input");
    assert_eq!(of("mic", 0), of("mic", 0), "a rerun over the same input is the same track");
    assert_ne!(of("mic", 0), of("mic", 1), "a second result over one input is a track of its own");
}

#[test]
fn the_track_is_named_from_the_store() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.items);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve).expect("producer");
    let named = Producer::track_of(&store, p.run().id(), (input.id, input.track), &settings());
    assert_eq!(named, Some(p.track()));
    p.catch_up(chain).expect("caught up");
    let unknown = RunId { record: [9; 16], nonce: 9 };
    assert_eq!(
        Producer::track_of(&store, p.run().id(), (unknown, input.track), &settings()),
        None,
        "no input, no track"
    );
    p.finish().expect("closed");
    store.close().expect("store closed");
}

/// The input of [bursts], its run closed, in a store at `path`.
fn closed(path: &Path) -> (Store, Input) {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.items);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    (store, input)
}

/// Bursts of the rate's clusters: over two items a window on, an empty stretch off.
fn clusters(instance: u32) -> eventfull_bursts::Settings {
    eventfull_bursts::Settings {
        short: Micros::new(2_500),
        // a count is stored in 32 bits: 1 is 193 dB under full scale
        level: Some(eventfull_bursts::Hysteresis::db(-185, -195)),
        ratio: None,
        gap: Micros::new(2_500),
        fft: 16,
        instance,
        ..eventfull_bursts::Settings::default()
    }
}

/// The start and end of each item of events track `track` of run `run` in `store`.
fn spans(store: &Store, run: RunId, track: TrackId) -> Vec<(i64, i64)> {
    let held = store.read_run(run).expect("the bursts read");
    let chain = held.chain_of(track);
    let end = chain.sealed_end(track).expect("the sealed end").items;
    let reads = chain.event_reads(track).expect("reads");
    reads.iter_items(0..end).map(|i| i.expect("an item")).map(|i| (i.start, i.end)).collect()
}

#[test]
fn bursts_begin_over_a_rate_that_has_no_sample_yet() {
    use eventfull_bursts::Producer as Bursts;
    let root = tempfile::tempdir().expect("scratch");
    let (store, input) = closed(&root.path().join("p.wwt"));
    let read = store.read_run(input.id).expect("input read");
    let chain = read.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve).expect("producer");
    let (rate_run, rate) = (p.run().id(), p.track());

    let mut held = store.read_run(rate_run).expect("the rate's run read");
    let begun = Bursts::begin(&store, rate_run, held.chain_of(rate), rate, clusters(0), RunOptions::deterministic());
    let mut early = begun.expect("the rate's track is there from the start");
    let nothing = early.catch_up(held.chain_of(rate)).expect("no sample yet");
    assert_eq!((nothing.sealed, nothing.read), (0, 0));

    p.catch_up(chain).expect("caught up");
    p.finish().expect("closed");
    assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
    let all = early.catch_up(held.chain_of(rate)).expect("the rate's samples");
    assert!(all.read > 0 && all.lag() == 0, "{all:?}");
    let late = Bursts::begin(&store, rate_run, held.chain_of(rate), rate, clusters(1), RunOptions::deterministic());
    let mut late = late.expect("bursts over the finished rate");
    late.catch_up(held.chain_of(rate)).expect("the rate's samples");

    let results = [early, late].map(|b| {
        let (run, track) = (b.run().id(), eventfull_store::describe::track_def_id(b.def()));
        b.finish().expect("closed");
        spans(&store, run, track)
    });
    let [early, late] = results;
    assert!(!early.is_empty(), "the clusters are bursts");
    assert_eq!(early, late, "begun before the first sample or after the last, the bursts lie at the same ticks");
    drop((held, read));
    store.close().expect("store closed");
}

#[test]
fn a_rate_of_an_input_without_items_leaves_its_empty_track() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, e, input) = write_input(&store);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let read = store.read_run(input.id).expect("input read");
    let chain = read.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve).expect("producer");
    p.catch_up(chain).expect("nothing to read");
    p.seal().expect("nothing to seal");
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    drop(read);
    store.close().expect("store closed");

    let reader = RunReader::open(&path, run, ReadMode::Prefix).expect("result read");
    let track = eventfull_store::describe::track_def_id(&def);
    let kept = reader.chain_of(track).described().track_by_id(track).expect("its definition is in the file");
    assert_eq!((&kept.label, &kept.kind), (&def.label, &def.kind));
    assert_eq!(reader.chain_of(track).sealed_end(track).expect("its end").items, 0);
}

/// Items by their start and value.
type Timed = Vec<(i64, f32)>;

/// The items every seventh of which comes last, past the reorder window: those in time, then the late ones.
fn with_late(items: &[(i64, f32)]) -> (Timed, Timed) {
    let late = |k: usize| k % 7 == 3;
    let part = |of: bool| items.iter().enumerate().filter(|(k, _)| late(*k) == of).map(|(_, i)| *i).collect();
    (part(false), part(true))
}

/// The late items of a closed input are counted in their windows, with a filter and without.
#[test]
fn a_closed_input_counts_its_late_items() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    let (own, late) = with_late(&input.items);
    push(&mut e, &own);
    push(&mut e, &late);
    drop(e);
    assert!(w.close(CloseAs::Closed).expect("input closed").backfill.is_some(), "some came late");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let results = [settings(), peak_over(0.5)].map(|s| {
        let mut p = Producer::begin(&store, (input.id, chain, input.track), &s, RunOptions::deterministic(), &resolve).expect("producer");
        while p.catch_up_by(chain, 60).expect("caught up").lag() > 0 {}
        assert_eq!(p.late_left(), 0);
        let (run, def) = (p.run().id(), p.def().clone());
        p.finish().expect("closed");
        assert!(store.described(run).expect("described").track_notes.is_empty(), "nothing is left out");
        (run, def, s)
    });
    store.close().expect("store closed");
    for (run, def, s) in results {
        let level = s.filter.as_ref().and_then(|f| f.above).unwrap_or(-1.0);
        assert_eq!(read_back(&path, run, &def), expected(&input.items, &s, |p| f64::from(p) > level));
    }
}

/// Late items that come while the counts are made are left out, counted, and noted in the result's run.
#[test]
fn a_live_input_says_how_many_late_items_are_not_counted() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    let (own, late) = with_late(&input.items);
    push(&mut e, &own);
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &resolve).expect("producer");
    p.catch_up(chain).expect("caught up");
    assert_eq!(p.late_left(), 0);
    push(&mut e, &late);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    p.catch_up(reader.chain_of(input.track)).expect("caught up");
    assert_eq!(p.late_left(), late.len() as u64);
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    let notes: Vec<_> = described.track_notes.values().collect();
    let [note] = notes.as_slice() else { panic!("one note: {notes:?}") };
    assert!(note.text.starts_with(&format!("{} late items of the input left out", late.len())), "{}", note.text);
    assert_eq!(note.span.start(), Tick(late[0].0), "from the first of them");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, &def), expected(&own, &settings(), |_| true));
}
