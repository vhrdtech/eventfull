//! What a track and a run take in memory and on disk (TL-169): counters, kept as chunks are sealed, kept and let go.

use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_store::{ChunkCache, CloseAs, OpenFiles, SeriesChain, StoreOptions, StoreWriter, TrackBytes};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{Element, ElementDesc, SampleShape};

use crate::common::{self, Backing, HOST, on_both};
use crate::live::{options, track_id};

/// Items of 32 payload bytes, a chunk each 50 of them.
const CHUNK_ITEMS: u32 = 50;

/// A run of the store with the events track `rx` and the series track `adc.v`, its own chain, summary blocks of 512
/// bytes; the series' id.
fn begin(store: &eventfull_store::Store) -> (common::W<StoreWriter>, TrackId) {
    let mut o = options(CHUNK_ITEMS, 0);
    // summary blocks of a few nodes: a series of thousands of samples writes several
    o.summary_block_bytes = 512;
    // pieces cut every few chunks: a piece ends its summaries, so a run being written has them too
    o.cut.chunks = exact_units::Count::new(4);
    let mut w = common::W::new(store.begin_run(&common::run_record(7), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("events");
    w.chain = SeriesChain::Own;
    let def = crate::series::series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ElementDesc::of(Element::I32)),
        exact_units::Ratio64::new(1000, 1).expect("positive"),
        exact_units::Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    (w, eventfull_store::describe::track_def_id(&def))
}

/// Pushes items `from..to` to `rx`.
fn push(w: &mut common::W<StoreWriter>, items: std::ops::Range<i64>) {
    for i in items {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
    }
}

/// The block bytes of the chunks of `rx` `reads` stand on, as their explain counts them.
fn blocks(reads: &eventfull_store::EventReads<'_>) -> u64 {
    let span = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    reads.explain(span, 1).bytes
}

on_both! {
/// A closed run: a file run's chunk blocks are on disk, a memory run's in memory, with no file; the run's total is its
/// files whole, and a chunk read and kept by the cache counts in memory for its track.
fn a_closed_run_counts_its_tracks_in_memory_and_on_disk(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, series) = begin(&store);
    push(&mut w, 0..400);
    w.push_samples(10, &(0..5000).collect::<Vec<i32>>()).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");

    let r = store.read_run(run).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let rx = reads.bytes();
    let on_disk = blocks(&reads);
    assert!(on_disk > 400 * 32 / 4, "the chunks hold the items: {on_disk}");
    let memory = b == Backing::Memory;
    assert_eq!(rx.disk, (!memory).then_some(on_disk), "{rx:?}");
    assert_eq!(rx.data_ram >= on_disk, memory, "a memory run's chunks are in memory, a file run's not read yet: {rx:?}");
    assert_eq!(r.chain_of(track_id()).track_bytes(track_id()).expect("the chain reads").disk, rx.disk, "the chain counts the same blocks");

    let adc = r.chain_of(series).track_bytes(series).expect("the chain reads");
    assert!(adc.disk.is_none_or(|d| d > 0), "{adc:?}");
    assert_eq!(adc.disk.is_none(), memory, "{adc:?}");

    // the run's reader counts every block a track owns: its summary blocks too; a stream file of its own whole
    let summaries = r.chain_of(track_id()).summary_block_bytes(track_id()).expect("the chain reads");
    let rx_all = r.track_bytes(track_id()).expect("the chain reads");
    assert_eq!(rx_all.disk, (!memory).then_some(on_disk + summaries), "{rx_all:?}");
    let adc_summaries = r.chain_of(series).summary_block_bytes(series).expect("the chain reads");
    assert!(adc_summaries > 512, "the series' summary blocks: {adc_summaries}");
    assert_eq!(adc.disk.map(|d| d >= adc_summaries), (!memory).then_some(true), "its chain counts them: {adc:?}");
    let adc_all = r.track_bytes(series).expect("the chain reads");
    assert!(adc_all.disk >= adc.disk && adc_all.ram() >= adc.ram(), "the file's index and definitions: {adc_all:?}");
    if !memory {
        let file = eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&common::project_path(root.path())), run, series);
        let len = std::fs::metadata(&file).expect("the stream file").len();
        assert_eq!(adc_all.disk, Some(len), "the stream file, whole");
    }

    let total = r.bytes().expect("the chain reads");
    assert_eq!(total.disk.is_none(), memory, "{total:?}");
    let tracks = rx_all.plus(adc_all);
    assert!(total.ram() > tracks.ram() || !memory, "a run in memory holds its index and definitions: {total:?}");
    assert!(total.disk > tracks.disk || memory, "its files whole: {total:?}");
    if !memory {
        let project = std::fs::metadata(common::project_path(root.path())).expect("the project file").len();
        assert_eq!(total.disk, adc_all.disk.map(|stream| stream + project), "the project file and the stream file");
    }

    let before = reads.bytes().data_ram;
    reads.get(5).expect("an item");
    let after = reads.bytes();
    assert!(after.data_ram > before, "the chunk read is kept: {before} then {after:?}");
    assert_eq!(after.disk, rx.disk, "a read writes nothing");
}
}

/// A run being written: its chunk blocks on disk grow at each seal, its open items count in memory until sealed, and
/// a run in memory never has a file.
#[test]
fn a_live_run_s_bytes_grow_as_it_is_written() {
    for b in [Backing::File, Backing::Memory] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let (mut w, adc) = begin(&store);
        let cache = Arc::new(ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX)));
        let bytes = |w: &common::W<StoreWriter>| -> TrackBytes {
            let snap = w.live().snapshot();
            snap.tracks[&track_id()].reads(Arc::clone(&cache)).expect("reads").bytes()
        };
        let disk = |t: TrackBytes| match b {
            Backing::File => t.disk.expect("a file run's chunks are on disk"),
            Backing::Memory => {
                assert_eq!(t.disk, None, "a run in memory has no file: {t:?}");
                t.data_ram
            }
        };
        push(&mut w, 0..100);
        let first = bytes(&w);
        assert!(disk(first) > 0, "two chunks sealed: {first:?}");
        push(&mut w, 100..110);
        let open = bytes(&w);
        assert!(open.data_ram >= first.data_ram + 10 * 32, "ten open items: {first:?} then {open:?}");
        push(&mut w, 110..300);
        let more = bytes(&w);
        assert!(disk(more) > disk(open), "more chunks sealed: {open:?} then {more:?}");
        let snap = w.live().snapshot();
        let reads = snap.tracks[&track_id()].reads(Arc::clone(&cache)).expect("reads");
        if b == Backing::File {
            assert_eq!(more.disk, Some(blocks(&reads)), "the chunks sealed");
        }

        // a reader following the run counts what each refresh finds
        let mut run = store.read_run(w.id()).expect("follow");
        let held = |r: &eventfull_store::RunReader| disk(r.track_bytes(track_id()).unwrap());
        let (before, run_before) = (held(&run), disk(run.bytes().unwrap()));
        let summaries = |r: &eventfull_store::RunReader| r.chain_of(adc).summary_block_bytes(adc).unwrap();
        let summaries_before = summaries(&run);
        push(&mut w, 300..600);
        // a chunk each seal: past a cut, the old piece holds the series' summaries
        for _ in 0..6 {
            w.push_samples(10, &(0..1000).collect::<Vec<i32>>()).expect("samples");
            w.seal_all().expect("seal");
        }
        run.events.refresh().expect("refresh");
        for chain in run.streams.values_mut() {
            chain.refresh().expect("refresh its stream");
        }
        let again = store.read_run(w.id()).expect("again");
        assert!(summaries(&run) > summaries_before, "summed again after a refresh: {summaries_before}");
        assert_eq!(summaries(&run), summaries(&again), "followed or opened again, the same summary blocks");
        assert!(held(&run) > before, "the chunks sealed since: {before} then {}", held(&run));
        assert!(disk(run.bytes().unwrap()) > run_before, "the run grew");
        let fresh = store.read_run(w.id()).expect("open again");
        assert_eq!(held(&run), held(&fresh), "followed or opened again, the same blocks");
        w.close(CloseAs::Closed).expect("close");
    }
}
