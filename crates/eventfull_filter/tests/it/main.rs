//! The filter producer over a store: frames of a standard, an extended or a remote ID on a 1 ns clock, those of
//! standard IDs in a range kept, read back whole, live, over a span, and the inputs and settings refused.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_core::{EventsDef, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_filter::{Error, FieldError, FilterError, FilterOwned, InputError, Producer, SettingsError, SettingsOwned};
use eventfull_samples::bundled::{HASH, Id, Msg, bundle, type_ref};
use eventfull_store::{CloseAs, EventsWriter, ReadMode, RunOptions, RunReader, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{ClockNum, DimensionOwned, Ends, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};
use ww_version::{FullVersionOwned, VersionOwned};

/// Frames in the input.
const ITEMS: usize = 300;

/// A frame as the test writes and reads it: start, end, flags, payload.
type Frame = (i64, i64, u32, Vec<u8>);

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "decoder".into(),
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

fn frames_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0xca),
        clock: ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "bus".into(), value: "can0".into() }],
        items: ItemsOwned::ShrinkWrap(type_ref()),
        label: "can0 frames".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The input's frames: standard IDs walking 0x0f0 to 0x12f, every seventh an extended ID, every eleventh a remote
/// frame, every 50th a payload that does not decode.
fn frames() -> Vec<Frame> {
    (0..ITEMS)
        .map(|i| {
            let n = u32::try_from(i).expect("few items");
            let id = match i {
                _ if i % 11 == 10 => Id::Remote { len: (n % 8) as u8 },
                _ if i % 7 == 6 => Id::Extended(0x100 + n % 0x20),
                _ => Id::Standard(0x0f0 + (n * 13 % 0x40) as u16),
            };
            let payload = if i % 50 == 49 {
                vec![0xff]
            } else {
                Msg { id, level: n as f32 }.to_ww_bytes_owned().expect("a frame encodes")
            };
            let start = 1_000_000 + i64::from(n) * 250_000 + i64::from(n * 7 % 13) * 1_000;
            (start, start + 120_000, n % 4, payload)
        })
        .collect()
}

/// Standard IDs 0x100 to 0x10f.
fn settings() -> SettingsOwned {
    SettingsOwned::of(FilterOwned {
        field: "id.Standard".into(),
        above: Some(f64::from(0x0ff)),
        below: Some(f64::from(0x110)),
    })
}

/// The frames of `frames` with a standard ID 0x100 to 0x10f starting in `span`.
fn expected(frames: &[Frame], span: Option<TickSpan>) -> Vec<Frame> {
    let kept = |f: &&Frame| {
        let in_span = span.is_none_or(|s| s.start().0 <= f.0 && f.0 < s.end().0);
        let id = Msg::from_ww_bytes_owned(&f.3).ok().map(|m| m.id);
        in_span && matches!(id, Some(Id::Standard(0x100..=0x10f)))
    };
    frames.iter().filter(kept).cloned().collect()
}

struct Input {
    id: RunId,
    track: TrackId,
    frames: Vec<Frame>,
}

fn write_input(store: &Store) -> (StoreWriter, EventsWriter, Input) {
    let mut options = RunOptions::deterministic();
    options.bundles.push((HASH.to_vec(), bundle()));
    let mut w = store.begin_run(&record(), options).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = frames_def(c);
    let e = w.add_events_track(&def).expect("events");
    let input = Input {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        frames: frames(),
    };
    (w, e, input)
}

fn push(e: &mut EventsWriter, frames: &[Frame]) {
    for (start, end, flags, payload) in frames {
        e.push(Tick(*start), Tick(*end), *flags, payload).expect("pushed");
    }
}

/// The items of track `track` of run `run`, read back.
fn read_back(path: &Path, run: RunId, track: TrackId) -> Vec<Frame> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let chain = reader.chain_of(track);
    let end = chain.sealed_end(track).expect("sealed end").items;
    let reads = chain.event_reads(track).expect("reads");
    let items = reads.iter_items(0..end).map(|i| i.expect("an item"));
    items.map(|i| (i.start, i.end, i.flags, i.payload)).collect()
}

/// A store at `path` holding the closed input.
fn closed_input(path: &Path) -> (Store, Input) {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    push(&mut e, &input.frames);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    (store, input)
}

#[test]
fn the_frames_of_standard_ids_in_range_are_copied_whole_with_their_type() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed_input(&path);
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    assert_eq!(p.catch_up(chain).expect("caught up").lag(), 0);
    assert_eq!(p.unread(), (ITEMS / 50) as u64, "each payload that does not decode is counted");
    let (run, track, def) = (p.run().id(), p.track(), p.def().clone());
    let written = p.written();
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    assert!(described.bundles.contains_key(HASH.as_slice()), "the result carries its items' bundle");
    store.close().expect("store closed");

    let want = expected(&input.frames, None);
    assert!(want.len() > 20, "enough frames pass: {}", want.len());
    assert!(want.len() < ITEMS / 3, "most do not: {}", want.len());
    assert_eq!(written, want.len() as u64);
    assert_eq!(read_back(&path, run, track), want, "times, flags and payloads as the input's");
    assert_eq!(def.items, ItemsOwned::ShrinkWrap(type_ref()));
    assert_eq!(def.kind, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }));
    assert_eq!(def.label, "can0 frames filtered");
}

#[test]
fn a_live_input_is_followed_to_the_same_frames() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = write_input(&store);
    let part = ITEMS / 3;
    push(&mut e, &input.frames[..part]);
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    let early = p.catch_up(chain).expect("early");
    assert_eq!(early.read, part as u64, "{early:?}");
    assert_eq!(p.written(), expected(&input.frames[..part], None).len() as u64);
    push(&mut e, &input.frames[part..]);
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(reader.chain_of(input.track)).expect("late").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, track), expected(&input.frames, None));
}

#[test]
fn a_span_keeps_only_its_frames_and_is_recorded() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed_input(&path);
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let span = TickSpan::new(Tick(20_000_000), Tick(50_000_000)).expect("a span");
    let over = SettingsOwned { span: Some(span), ..settings() };
    let mut p = Producer::begin(&store, (input.id, chain, input.track), &over, RunOptions::deterministic(), &no_resolve).expect("producer");
    p.catch_up(chain).expect("caught up");
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(read.range.map(|r| r.span), Some(span), "the record names the span read");
    let again = Producer::begin(&store, (input.id, chain, input.track), &over, RunOptions::deterministic(), &no_resolve);
    assert!(matches!(again, Err(Error::Store(_))), "the same settings are the same run, refused twice");
    store.close().expect("store closed");
    let want = expected(&input.frames, Some(span));
    assert!(!want.is_empty() && want.len() < expected(&input.frames, None).len(), "{}", want.len());
    assert_eq!(read_back(&path, run, track), want);
}

#[test]
fn paths_without_a_number_tracks_and_settings_out_of_range_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed_input(&path);
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let begin =
        |s: SettingsOwned, track: TrackId| Producer::begin(&store, (input.id, chain, track), &s, RunOptions::deterministic(), &no_resolve);
    let on = |field: &str| SettingsOwned::of(FilterOwned { field: field.into(), above: Some(0.0), below: None });
    for field in ["id", "id.Remote", "id.Other", "nope"] {
        assert!(matches!(begin(on(field), input.track), Err(Error::Field(FieldError::NoField))), "{field}");
    }
    assert!(matches!(begin(settings(), TrackId(0xdead)), Err(Error::Input(InputError::NoTrack))));
    let unbounded = SettingsOwned::of(FilterOwned { field: "level".into(), above: None, below: None });
    assert!(matches!(
        begin(unbounded, input.track),
        Err(Error::Settings(SettingsError::Filter(FilterError::Bounds)))
    ));
    let empty = SettingsOwned { span: TickSpan::new(Tick(5), Tick(5)), ..settings() };
    assert!(matches!(begin(empty, input.track), Err(Error::Settings(SettingsError::Span))));
    store.close().expect("store closed");
}

#[test]
fn the_filters_of_two_inputs_or_two_instances_are_two_tracks() {
    let of = |value: &str, instance| {
        let input = TrackDefOwned {
            dimensions: vec![DimensionOwned { name: "bus".into(), value: value.into() }],
            ..frames_def(1)
        };
        eventfull_store::describe::track_def_id(&eventfull_filter::events_def(&input, 1, 1, instance))
    };
    assert_ne!(of("can0", 0), of("can1", 0), "one result track per input");
    assert_eq!(of("can0", 0), of("can0", 0), "a rerun over the same input is the same track");
    assert_ne!(of("can0", 0), of("can0", 1), "a second result over one input is a track of its own");
}
