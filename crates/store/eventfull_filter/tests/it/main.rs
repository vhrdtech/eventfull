//! The filter producer over a store: frames of a standard, an extended or a remote ID on a 1 ns clock, those of
//! standard IDs in a range kept, read back whole, live, over a span, and the inputs and settings refused.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod judge;

use eventfull_core::{EventsDef, TrackId};
use eventfull_datagen::bundled::{HASH, Id, Msg, type_ref};
use eventfull_filter::{
    Cause, Error, EventsProducer, FieldError, FilterError, FilterOwned, InputError, Producer, SettingsError, SettingsOwned,
};
use eventfull_samples::frames::{FRAMES, Frame, closed, frames_def, push, read_back};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{DimensionOwned, Ends, ItemsOwned, TrackDefOwned, TrackKindOwned};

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

#[test]
fn the_frames_of_standard_ids_in_range_are_copied_whole_with_their_type() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    assert_eq!(p.catch_up(chain).expect("caught up").lag(), 0);
    assert_eq!(p.unread(), (FRAMES / 50) as u64, "each payload that does not decode is counted");
    let (run, track, def) = (p.run().id(), p.track(), p.def().clone());
    let written = p.written();
    p.finish().expect("closed");
    assert_eq!(
        Producer::track_of(&store, run, (input.id, input.track), &settings()),
        Some(track),
        "the store names the track"
    );
    let described = store.described(run).expect("described");
    assert!(described.bundles.contains_key(HASH.as_slice()), "the result carries its items' bundle");
    store.close().expect("store closed");

    let want = expected(&input.frames, None);
    assert!(want.len() > 20, "enough frames pass: {}", want.len());
    assert!(want.len() < FRAMES / 3, "most do not: {}", want.len());
    assert_eq!(written, want.len() as u64);
    assert_eq!(read_back(&path, run, track).expect("read back"), want, "times, flags and payloads as the input's");
    assert_eq!(def.items, ItemsOwned::ShrinkWrap(type_ref()));
    assert_eq!(def.kind, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }));
    assert_eq!(def.label, "can0 frames filtered");
}

#[test]
fn a_live_input_is_followed_to_the_same_frames() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = eventfull_samples::frames::begin(&store).expect("the input");
    let part = FRAMES / 3;
    push(&mut e, &input.frames[..part]).expect("pushed");
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    let early = p.catch_up(chain).expect("early");
    assert_eq!(early.read, part as u64, "{early:?}");
    assert_eq!(p.written(), expected(&input.frames[..part], None).len() as u64);
    push(&mut e, &input.frames[part..]).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(reader.chain_of(input.track)).expect("late").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, track).expect("read back"), expected(&input.frames, None));
}

#[test]
fn a_span_keeps_only_its_frames_and_is_recorded() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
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
    assert_eq!(read_back(&path, run, track).expect("read back"), want);
}

#[test]
fn paths_without_a_number_tracks_and_settings_out_of_range_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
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
    let causes = [
        (on("nope"), input.track),
        (settings(), TrackId(0xdead)),
        (SettingsOwned { span: TickSpan::new(Tick(5), Tick(5)), ..settings() }, input.track),
    ];
    let causes = causes.map(|(s, track)| Producer::cause(&begin(s, track).err().expect("refused")));
    assert_eq!(causes, [Cause::Field, Cause::Input, Cause::Settings]);
    store.close().expect("store closed");
}

#[test]
fn the_filters_of_two_inputs_or_two_instances_are_two_tracks() {
    let of = |value: &str, instance| {
        let input = TrackDefOwned {
            dimensions: vec![DimensionOwned { name: "bus".into(), value: value.into() }],
            ..frames_def(1)
        };
        eventfull_store::describe::track_def_id(&eventfull_filter::events_def(&input, (1, 1), (instance, None)))
    };
    assert_ne!(of("can0", 0), of("can1", 0), "one result track per input");
    assert_eq!(of("can0", 0), of("can0", 0), "a rerun over the same input is the same track");
    assert_ne!(of("can0", 0), of("can0", 1), "a second result over one input is a track of its own");
}

#[test]
fn a_label_names_the_track_and_an_empty_or_long_one_is_refused() {
    let named = |label: Option<&str>| eventfull_filter::events_def(&frames_def(1), (1, 1), (0, label)).label;
    assert_eq!(named(Some("IDs 0x100-0x10F")), "IDs 0x100-0x10F");
    assert_eq!(named(None), "can0 frames filtered");
    let long = "x".repeat(eventfull_follow::LABEL_LEN_MAX + 1);
    for label in ["", long.as_str()] {
        let labelled = SettingsOwned { label: Some(label.into()), ..settings() };
        assert_eq!(labelled.check(), Err(SettingsError::Label), "{label:?}");
    }
    let full = SettingsOwned { label: Some(long[1..].into()), ..settings() };
    assert_eq!(full.check(), Ok(()));
}

/// `frames` in the order they come: every fifth one last, past the reorder window.
fn some_late(frames: &[Frame]) -> (Vec<Frame>, Vec<Frame>) {
    let part = |late: bool| frames.iter().enumerate().filter(|(k, _)| (k % 5 == 2) == late).map(|(_, f)| f.clone()).collect();
    (part(false), part(true))
}

/// The late frames of a closed input are copied among the others, in order of time.
#[test]
fn the_late_frames_of_a_closed_input_are_copied_in_their_place() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = eventfull_samples::frames::begin(&store).expect("the input");
    let (own, late) = some_late(&input.frames);
    push(&mut e, &own).expect("pushed");
    push(&mut e, &late).expect("pushed");
    drop(e);
    assert!(w.close(CloseAs::Closed).expect("closed").backfill.is_some());
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    while p.catch_up_by(chain, 70).expect("caught up").lag() > 0 {}
    let (run, track) = (p.run().id(), p.track());
    assert_eq!(p.late_left(), 0);
    assert!(p.finish().expect("closed").backfill.is_none(), "written in order");
    store.close().expect("store closed");
    assert_eq!(read_back(&path, run, track).expect("read back"), expected(&input.frames, None));
}

/// The late frames of an input being written are copied as they come, each once, late ones of the result too.
#[test]
fn the_late_frames_of_a_live_input_are_late_ones_of_the_result() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = eventfull_samples::frames::begin(&store).expect("the input");
    let (own, late) = some_late(&input.frames);
    push(&mut e, &own).expect("pushed");
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let read = || RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let reader = read();
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    p.catch_up(chain).expect("caught up");
    // until its chunk is sealed a late item is sorted into it
    p.seal().expect("sealed");
    let mut before = p.written();
    let half = late.len() / 2;
    for part in [&late[..half], &late[half..]] {
        push(&mut e, part).expect("pushed");
        // a few at a call
        while p.catch_up_by(read().chain_of(input.track), 7).expect("caught up").lag() > 0 {}
    }
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    while p.catch_up_by(read().chain_of(input.track), 7).expect("caught up").lag() > 0 {}
    assert!(p.written() > before, "late ones among them");
    before = p.written();
    p.catch_up(read().chain_of(input.track)).expect("caught up");
    assert_eq!((p.written(), p.late_left()), (before, 0), "each once");
    let (run, track) = (p.run().id(), p.track());
    assert!(p.finish().expect("closed").backfill.is_some(), "late ones of the result");
    let joined = store.read_joined(run).expect("the result");
    let reads = joined.events(track).expect("reads");
    let got: Vec<Frame> = reads
        .iter_items(0..reads.end())
        .expect("items")
        .map(|i| i.map(|i| (i.start, i.end, i.flags, i.payload)).expect("an item"))
        .collect();
    assert_eq!(got, expected(&input.frames, None));
}
