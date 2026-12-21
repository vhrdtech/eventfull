//! A series' open frames, read in the writer's process before a seal writes them: in snapshots and through the
//! timeline, each sample once across seals (CORE-130).

use eventfull_core::TrackId;
use eventfull_store::{Aborted, CloseAs, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, ElementDesc, SampleShape};

use crate::common::{self, HOST, on_both};

/// Ticks per sample of the series: 1000, so sample `i` is at tick `1000 i`.
const PERIOD: i64 = 1000;

/// Every tick a test's samples take.
fn all_ticks() -> TickSpan {
    TickSpan::new(Tick(0), Tick(1 << 40)).expect("a span")
}

/// A run of `store` with one `i32` series in `chain`, 64 samples a chunk, put on the timeline.
fn begin(store: &Store, chain: SeriesChain) -> (common::W<StoreWriter>, TrackId) {
    let mut o = crate::live::options(4, 0);
    o.chunk_bytes = 256;
    let mut w = common::W::new(store.begin_run(&common::run_record(5), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.chain = chain;
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let period = Ratio64::new(PERIOD as u64, 1).expect("positive");
    let def = crate::series::series_track(10, 1, "adc.v", shape, period, Magnitude::ONE);
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(shape.element)).expect("track");
    let id = eventfull_store::describe::track_def_id(&def);
    store.put(w.id(), &[id], None, Aborted::Allow).expect("put");
    (w, id)
}

/// Every sample the timeline gives series `id`, checked to come in index order with none twice.
fn read_all(store: &Store, id: TrackId) -> Vec<i32> {
    let timeline = store.timeline().expect("timeline");
    let track = timeline.track(id).expect("track");
    let series = track.series().expect("a series");
    let mut out = Vec::new();
    let mut next = 0;
    for part in series.samples::<i32>(all_ticks()).expect("samples") {
        assert_eq!(part.read.stopped, None);
        for run in part.read.runs {
            assert_eq!(run.first_index, next, "samples in order, none twice");
            next += run.values.len() as u64;
            out.extend(run.values);
        }
    }
    out
}

on_both! {
/// Samples pushed and not sealed are in the store's snapshot and read through the timeline, its merge reaching them.
fn a_series_reads_its_open_frames_before_a_seal(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, id) = begin(&store, SeriesChain::Shared);
    let values: Vec<i32> = (0..10).collect();
    w.push_samples(10, &values).expect("samples");
    let snap = store.snapshot().expect("snapshot");
    let open = &snap.runs[&w.id()].series[&id];
    assert_eq!(open.samples(), 0..10);
    let mut held = Vec::new();
    assert_eq!(open.read::<i32>(3..7, &mut held).expect("read"), 3);
    assert_eq!(held, [3, 4, 5, 6]);
    assert_eq!(read_all(&store, id), values);
    let merge = store.timeline().expect("timeline").track(id).expect("track").series_merge().expect("merge");
    let stretches: Vec<_> = merge.stretches.iter().map(|s| s.samples()).collect();
    assert_eq!(stretches, vec![0..10]);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(read_all(&store, id), values, "the same once sealed");
}
}

on_both! {
/// Pushes of any size across chunk seals: after each, the timeline reads every sample so far once, the sealed ones
/// from the chain and the rest from the open frames; in the shared chain and in a chain of its own.
fn every_sample_reads_once_across_seals(b) {
    for chain in [SeriesChain::Shared, SeriesChain::Own] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let (mut w, id) = begin(&store, chain);
        let mut values = Vec::new();
        for step in [1i32, 7, 63, 64, 65, 130, 3] {
            let next = i32::try_from(values.len()).expect("few samples");
            let more: Vec<i32> = (next..next + step).map(|v| v * 3).collect();
            w.push_samples(10, &more).expect("samples");
            values.extend(more);
            assert_eq!(read_all(&store, id), values, "{chain:?} after {} samples", values.len());
        }
        w.close(CloseAs::Closed).expect("close");
    }
}
}

on_both! {
/// No summary covers the open frames yet: a column read leaves them uncovered, for the caller to read them.
fn columns_leave_the_open_frames_uncovered(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, id) = begin(&store, SeriesChain::Shared);
    let values: Vec<i32> = (0..100).collect();
    w.push_samples(10, &values).expect("samples");
    let timeline = store.timeline().expect("timeline");
    let track = timeline.track(id).expect("track");
    let series = track.series().expect("a series");
    let mut cols = eventfull_store::MergedColumns::default();
    series.columns_into(all_ticks(), 4, &mut cols).expect("columns");
    let uncovered: Vec<_> = cols.parts().iter().flat_map(|p| p.read.uncovered.iter().cloned()).collect();
    assert!(uncovered.iter().any(|r| r.start <= 64 && r.end == 100), "the open frames 64..100 uncovered: {uncovered:?}");
    w.close(CloseAs::Closed).expect("close");
}
}

on_both! {
/// A reader reading the timeline again and again while the writer pushes across seals sees each time every sample so
/// far once: a prefix of what is pushed, never shorter than what it saw before. A seal between the open frames taken
/// and the chain opened leaves no frame out.
fn a_reader_beside_the_writer_never_misses_a_sample(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, id) = begin(&store, SeriesChain::Shared);
    let all: Vec<i32> = (0..3000).map(|v| v * 7 - 5).collect();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let (mut seen, mut reads) = (0, 0);
            while !done.load(std::sync::atomic::Ordering::Acquire) || reads == 0 {
                let got = read_all(&store, id);
                assert!(got.len() >= seen, "{} samples after {seen}", got.len());
                assert_eq!(got[..], all[..got.len()], "a prefix of the samples pushed");
                (seen, reads) = (got.len(), reads + 1);
            }
            reads
        });
        for part in all.chunks(5) {
            w.push_samples(10, part).expect("samples");
        }
        done.store(true, std::sync::atomic::Ordering::Release);
        assert!(reader.join().expect("the reader") > 0);
    });
    assert_eq!(read_all(&store, id), all);
    w.close(CloseAs::Closed).expect("close");
}
}

on_both! {
/// A reader held beside the writer and refreshed after each push takes each chunk into the series' timeline once:
/// the open frames lie over it and the next ones replace them, so a refresh costs the chunks it added, whatever the
/// track holds before them.
fn a_held_series_timeline_takes_only_the_chunks_a_refresh_added(b) {
    for chain in [SeriesChain::Shared, SeriesChain::Own] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let (mut w, id) = begin(&store, chain);
        let mut held = store.read_run(w.id()).expect("held");
        // 10 samples ahead of the chunks: each push of 64 seals one and leaves 10 open
        let first: Vec<i32> = (0..10).collect();
        w.push_samples(10, &first).expect("samples");
        let mut written = 10i32;
        for step in 0..40 {
            let more: Vec<i32> = (written..written + 64).collect();
            w.push_samples(10, &more).expect("samples");
            written += 64;
            let before = held.chain_of(id).work();
            assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
            let (timeline, damage) = held.chain_of(id).series_timeline(id).expect("timeline");
            assert_eq!(damage, [], "{chain:?} step {step}: no damage");
            let end = timeline.stretches().last().map_or(0, |s| s.end_item.get());
            assert_eq!(end, u64::try_from(written).expect("few"), "{chain:?} step {step}: the open frames read too");
            let took = held.chain_of(id).work().since(&before).series_taken;
            assert!(took <= 3, "{chain:?} step {step}: {took} chunks and frames taken, at most the new chunk and the open frames");
        }
        drop(held);
        w.close(CloseAs::Closed).expect("close");
    }
}
}
