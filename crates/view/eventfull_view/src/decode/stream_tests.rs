//! Items of a WireWeaver stream or property whose track names no item type, decoded by its path in a bundle.

use std::sync::Arc;

use eventfull_datagen::{bundled, revised};
use eventfull_samples::store::SampleStore;
use eventfull_samples::streams::{
    COUNT, LEVEL, LEVELS, MICROVOLTS, MSGS, SAMPLES, VOLTAGE, bundle, items, metered, metered_items, write_run, write_sampled,
    write_voltages,
};
use shrink_wrap::prelude::*;
use ww_self::ApiBundleOwned;
use ww_self::signature::api_hash;
use ww_tape::{ItemsOwned, WireVersion};

use super::{DecoderKind, Decoders, ItemType, RunAt, TrackDecoder};
use crate::Texts;

static SNAPSHOTS: ww_snapshots::Set = ww_api::snapshot_set!();

/// The definitions of `exact_units`.
fn units() -> &'static ApiBundleOwned {
    let version = SNAPSHOTS.versions().find(|v| v.crate_id == "exact_units").expect("built with exact_units");
    SNAPSHOTS.get(&version).expect("its bundle")
}

const WIRE: Option<WireVersion> = Some(bundled::WIRE);

fn given(bytes: &[u8]) -> Decoders {
    let mut decoders = Decoders::default();
    decoders.add_bundle(bytes).expect("a bundle");
    decoders
}

fn label(d: &TrackDecoder, payload: &[u8]) -> String {
    let mut texts = Texts::default();
    d.labels(payload, 0, &mut texts);
    texts.list(texts.list_since(0)).next().expect("a label").to_owned()
}

fn level() -> Vec<u8> {
    LEVELS[0].to_ww_bytes_owned().expect("encodes")
}

fn msg() -> Vec<u8> {
    let msg = bundled::Msg { id: bundled::Id::Standard(5), level: 0.25 };
    msg.to_ww_bytes_owned().expect("encodes")
}

#[test]
fn a_primitive_stream_decodes_by_its_path() {
    let bytes = bundle(WIRE);
    let d = given(&bytes).for_track(&items(&api_hash(&bytes), &LEVEL, WIRE));
    assert_eq!(d.kind(), DecoderKind::Fields);
    assert_eq!(label(&d, &level()), "level 300");
    assert_eq!(d.number(&level(), 0, ""), Some(300.0));
}

/// The index of the array on the path is stepped over, and the stream's struct decodes by its fields.
#[test]
fn a_stream_in_an_array_decodes_by_its_path() {
    let bytes = bundle(WIRE);
    let d = given(&bytes).for_track(&items(&api_hash(&bytes), &MSGS, WIRE));
    assert_eq!(label(&d, &msg()), "Msg id=Standard(5) level=0.25");
}

#[test]
fn a_path_to_no_stream_stays_hex() {
    let bytes = bundle(WIRE);
    let decoders = given(&bytes);
    for path in [&[][..], &[9], &[4], &[4, 7], &[4, 7, 2], &[3, 0]] {
        let d = decoders.for_track(&items(&api_hash(&bytes), path, WIRE));
        assert_eq!(d.kind(), DecoderKind::Bytes, "{path:?}");
    }
}

/// A bundle given that the track does not name reads its stream only where its wire version reads the track's.
#[test]
fn another_bundle_reads_a_stream_by_wire_version() {
    let decoders = given(&bundle(WIRE));
    let kind = |wire| decoders.for_track(&items(b"", &LEVEL, wire)).kind();
    assert_eq!(kind(WIRE), DecoderKind::Fields);
    assert_eq!(kind(None), DecoderKind::Bytes, "no wire stated");
    assert_eq!(kind(Some(revised::WIRE)), DecoderKind::Bytes, "a newer revision");
    assert_eq!(kind(Some(WireVersion::new(2, 0))), DecoderKind::Bytes, "another line");
    let ItemsOwned::WireWeaver { mut api, path, keys, .. } = items(b"", &LEVEL, WIRE) else {
        unreachable!("a stream")
    };
    "other".clone_into(&mut api.crate_id);
    let other = ItemsOwned::WireWeaver { api, bundle: vec![], path, keys, item: None, wire: WIRE };
    assert_eq!(decoders.for_track(&other).kind(), DecoderKind::Bytes, "another crate's API");
}

#[test]
fn a_streams_named_type_takes_its_registered_decoder() {
    let bytes = bundle(WIRE);
    let mut decoders = given(&bytes);
    let packets = Arc::new(super::media::PacketDecoder);
    decoders.register(ItemType::new("msgs", "Msg"), packets);
    let kind = |path: &[u32]| decoders.for_track(&items(&api_hash(&bytes), path, WIRE)).kind();
    assert_eq!(kind(&MSGS), DecoderKind::Registered);
    assert_eq!(kind(&LEVEL), DecoderKind::Fields);
}

/// TL-93: the run carries the bundle, no host gives one.
#[test]
fn a_recorded_stream_decodes_by_its_runs_bundle() {
    let s = SampleStore::new(1).expect("a store");
    let (run, track) = write_run(&s.store).expect("the run");
    let held = s.store.read_run(run).expect("opens");
    let described = s.store.described(run).expect("described");
    let items = &described.track_by_id(track).expect("the track").items;
    let decoders = Decoders::default();
    assert_eq!(decoders.for_track(items).kind(), DecoderKind::Bytes, "without the run");
    assert_eq!(label(&decoders.for_described_track(items, &described), &level()), "level 300");
    let d = decoders.for_run_track(items, RunAt::new(run, &held));
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("events");
    let labels: Vec<String> = reads.own().iter_items(0..3).map(|i| label(&d, &i.expect("an item").payload)).collect();
    assert_eq!(labels, ["level 300", "level 301", "level 65\u{2009}535"]);
}

/// Two runs may give other bytes under one hash: each decodes by its own.
#[test]
fn two_runs_bundles_of_one_hash_stay_apart() {
    let hash = b"samehash";
    let described = |bytes: Vec<u8>| {
        let mut d = eventfull_store::describe::Described::default();
        d.bundles.insert(hash.to_vec(), Arc::from(bytes));
        d
    };
    let decoders = Decoders::default();
    let kind = |bytes| decoders.for_described_track(&items(hash, &LEVEL, WIRE), &described(bytes)).kind();
    assert_eq!(kind(bundle(WIRE)), DecoderKind::Fields);
    assert_eq!(kind(bundled::bundle()), DecoderKind::Bytes, "no streams in this one");
    assert_eq!(kind(b"no bundle".to_vec()), DecoderKind::Bytes);
}

/// A property's items are its values, told by its path as a stream's are: a quantity with its unit, a plain number.
#[test]
fn a_property_decodes_by_its_path() {
    let bytes = metered(units());
    let decoders = given(&bytes);
    let of = |path: &[u32]| decoders.for_track(&metered_items(&api_hash(&bytes), path));
    let volts = MICROVOLTS[0].to_ww_bytes_owned().expect("encodes");
    assert_eq!(of(&VOLTAGE).kind(), DecoderKind::Fields);
    assert_eq!(label(&of(&VOLTAGE), &volts), "3.30 V");
    let mut card = super::Tooltip::default();
    of(&VOLTAGE).tooltip(&volts, 0, &mut card);
    assert!(card.items().any(|item| item.lines().any(|(_, value)| value == "3.300 V")), "the card says volts");
    assert_eq!(of(&VOLTAGE).number(&volts, 0, ""), Some(3.3));
    assert_eq!(label(&of(&COUNT), &level()), "count 300");
    assert_eq!(of(&[0, 2]).kind(), DecoderKind::Bytes, "a channel is no property");
}

/// A project of before holds the bundle and the path, so its voltages read as they are.
#[test]
fn the_values_of_a_recorded_property_decode_by_its_runs_bundle() {
    let s = SampleStore::new(1).expect("a store");
    let (run, track) = write_voltages(&s.store, units()).expect("the run");
    let held = s.store.read_run(run).expect("opens");
    let described = s.store.described(run).expect("described");
    let d = Decoders::default().for_run_track(&described.track_by_id(track).expect("the track").items, RunAt::new(run, &held));
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("events");
    let volts: Vec<_> = reads.own().iter_items(0..3).map(|i| d.number(&i.expect("an item").payload, 0, "")).collect();
    assert_eq!(volts, [Some(3.3), Some(3.25), Some(-1.5)]);
}

/// A sequence number is told from a measured number by its type: no graph by default, and it reads where one is asked for.
#[test]
fn a_number_that_counts_items_is_told_apart_and_reads() {
    let s = SampleStore::new(1).expect("a store");
    let (run, track) = write_sampled(&s.store, units()).expect("the run");
    let held = s.store.read_run(run).expect("opens");
    let described = s.store.described(run).expect("described");
    let d = Decoders::default().for_run_track(&described.track_by_id(track).expect("the track").items, RunAt::new(run, &held));
    let graphs = d.graphs();
    assert_eq!(
        (graphs.drawn(false), graphs.drawn(true)),
        (vec!["level".to_owned()], vec!["level".to_owned(), "number".to_owned()])
    );
    assert!(!graphs.rest && graphs.rest_beside(false) && !graphs.rest_beside(true), "{graphs:?}");
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("events");
    let numbers: Vec<_> = reads.own().iter_items(0..3).map(|i| d.number(&i.expect("an item").payload, 0, "number")).collect();
    assert_eq!(numbers, SAMPLES.map(|s| Some(f64::from(s.number))));
}
