//! A series' open frames, read in the writer's process before a seal writes them: in snapshots and through the
//! timeline, each sample once across seals (CORE-130).

use eventfull_core::TrackId;
use eventfull_store::{Aborted, CloseAs, MEMORY_BYTES_MIN, MemoryBound, SeriesChain, Store, StoreOptions, StoreWriter};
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

crate::common::on_both_and_folder! {
/// Pushes of any size across chunk seals: after each, the timeline reads every sample so far once, the sealed ones
/// from the chain and the rest from the open frames; in the shared chain and in a chain of its own.
fn every_sample_reads_once_across_seals(b) {
    for chain in [SeriesChain::Shared, crate::common::own_series()] {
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

crate::common::on_both_and_folder! {
/// A reader held beside the writer and refreshed after each push takes each chunk into the series' timeline once:
/// the open frames lie over it and the next ones replace them, so a refresh costs the chunks it added, whatever the
/// track holds before them.
fn a_held_series_timeline_takes_only_the_chunks_a_refresh_added(b) {
    for chain in [SeriesChain::Shared, crate::common::own_series()] {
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

/// The nodes a read of each level of the summaries of `id` over `range` gives through `chain`, of that level and the
/// finer ones where it has none, and the ranges they leave uncovered.
fn nodes_of<P: eventfull_store::sources::PieceSources>(
    chain: &eventfull_store::read::ChainReader<P>,
    id: TrackId,
    range: std::ops::Range<u64>,
) -> Vec<(Vec<eventfull_store::read::SummaryNode>, Vec<std::ops::Range<u64>>)> {
    (0..3)
        .map(|level| {
            let r = chain.series_summaries(id, level, range.clone()).expect("summaries");
            (r.nodes, r.uncovered)
        })
        .collect()
}

crate::common::on_both_and_folder! {
/// A series being written, its tail folded by a reader a part at a time as it grows, reads at each level the nodes the
/// writer stores once the run is closed: the same samples, the same statistics; only the newest samples short of a
/// whole node are left uncovered (TL-290).
fn a_folded_tail_reads_the_nodes_the_writer_stores(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    // chunks of 16 Ki samples: the stored blocks catch up with the tail as it grows. Summary blocks of 2 048 samples: the
    // close fills one more, as in memory a last block that is not full is never written (CORE-202)
    let o = eventfull_store::RunOptions { chunk_bytes: 1 << 16, summary_block_bytes: 1 << 11, ..eventfull_store::RunOptions::deterministic() };
    let mut w = common::W::new(store.begin_run(&common::run_record(5), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.chain = crate::common::own_series();
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let def = crate::series::series_track(10, 1, "adc.v", shape, Ratio64::new(PERIOD as u64, 1).expect("positive"), Magnitude::ONE);
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(shape.element)).expect("track");
    let id = eventfull_store::describe::track_def_id(&def);
    let mut held = store.read_run(w.id()).expect("held");
    let value = |i: u64| i32::try_from((i.wrapping_mul(2_654_435_761) >> 7) & 0xff_ffff).expect("24 bits") - (1 << 23);
    let mut pushed = 0u64;
    // parts of no common size with a node's 64 samples or a level's 16 nodes; a fold of less than was pushed
    for step in [1000u64, 777, 30_000, 5, 64, 70_001, 4096, 60_000, 33_333] {
        let values: Vec<i32> = (pushed..pushed + step).map(value).collect();
        w.push_samples(10, &values).expect("samples");
        pushed += step;
        assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
        // stored blocks past the tail's start: each sample once still
        for (level, (nodes, uncovered)) in nodes_of(held.chain_of(id), id, 0..pushed).into_iter().enumerate() {
            let mut parts: Vec<_> = nodes.iter().map(|n| n.first_item..n.first_item + n.items).chain(uncovered).collect();
            parts.sort_by_key(|r| r.start);
            let mut next = 0;
            for p in parts {
                assert_eq!(p.start, next, "level {level} after {pushed}: each sample once");
                next = p.end;
            }
            assert_eq!(next, pushed, "level {level}: every sample");
        }
        held.chain_of(id).fold_series_tail(id, 50_000).expect("a fold");
    }
    // where the stored level-0 nodes end, as a reader that folded nothing finds them
    let fresh = store.read_run(w.id()).expect("a fresh reader");
    let level0 = fresh.chain_of(id).series_summaries(id, 0, 0..pushed).expect("summaries");
    let stored_to = level0.nodes.last().map_or(0, |n| n.first_item + n.items);
    drop(fresh);
    let chain = held.chain_of(id);
    while chain.fold_series_tail(id, 50_000).expect("a fold") > 0 {}
    let live = nodes_of(chain, id, 0..pushed);
    let whole = pushed / 64 * 64;
    for (level, (_, uncovered)) in live.iter().enumerate() {
        assert_eq!(uncovered.as_slice(), std::slice::from_ref(&(whole..pushed)), "level {level}: only the samples short of a whole node uncovered");
    }
    drop(held);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    let closed = store.read_run(run).expect("closed");
    let stored = nodes_of(closed.chain_of(id), id, 0..pushed);
    assert!(stored_to < whole, "the tail's nodes past the stored ones: {stored_to} of {pushed}");
    let mut compared = 0;
    for (level, ((live, _), (stored, _))) in live.iter().zip(&stored).enumerate() {
        // a closed run in memory leaves its last samples without summaries (CORE-202): compared where it has them
        let stored_end = stored.iter().rfind(|s| s.level == level as u8).map_or(0, |s| s.first_item + s.items);
        for n in live.iter().filter(|n| n.level == level as u8 && n.first_item + n.items <= stored_end) {
            let same = stored.iter().find(|s| s.first_item == n.first_item && s.items == n.items);
            // by their text: an unused power statistic is NaN, never equal to itself
            let text = |n: &eventfull_store::read::SummaryNode| format!("{:?}", n.node);
            assert_eq!(same.map(text), Some(text(n)), "level {level}: node at {} of {}", n.first_item, n.items);
            compared += usize::from(n.first_item >= stored_to);
        }
    }
    assert!(compared > 0, "the tail's nodes compared");
}
}

/// Runs of one series identity in one closed piece in memory, as short takes of one sound card are: each reads its own
/// samples and no more, however long the runs before it (CORE-204).
#[test]
fn runs_of_one_identity_in_a_closed_piece_read_their_own_samples() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let period = Ratio64::new(PERIOD as u64, 1).expect("positive");
    let def = crate::series::series_track(10, 1, "adc.v", shape, period, Magnitude::ONE);
    let id = eventfull_store::describe::track_def_id(&def);
    let write = |nonce: u64, samples: i32| {
        let options = eventfull_store::RunOptions { nonce, ..eventfull_store::RunOptions::deterministic() };
        let mut w = common::W::new(store.begin_run(&common::run_record(5), options).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.chain = SeriesChain::Shared;
        w.add_series_track(&def, Tick(0), ww_tape::Codec::RAW).expect("track");
        w.push_samples(10, &(0..samples).collect::<Vec<i32>>()).expect("samples");
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        (run, samples)
    };
    let runs = [write(1, 5_000), write(2, 100), write(3, 1_700)];
    // past a piece's bytes, then one run more: the piece the runs lie in is closed
    write(4, 40_000);
    write(5, 40_000);
    for (run, samples) in runs {
        let read = store.read_run(run).expect("held");
        let (timeline, damage) = read.chain_of(id).series_timeline(id).expect("timeline");
        assert_eq!(damage, []);
        let held: u64 = timeline.stretches().iter().map(|s| s.end_item.get() - s.first_item.get()).sum();
        assert_eq!(held, u64::try_from(samples).expect("positive"), "the run's own samples alone");
    }
}

/// A run of `store` with one `i32` series in its own stream file, 199 276 samples pushed and closed: the run and track.
fn closed_series(store: &Store) -> (eventfull_core::RunId, TrackId) {
    let mut w = common::W::new(
        store
            .begin_run(&common::run_record(5), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.chain = crate::common::own_series();
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let def = crate::series::series_track(10, 1, "adc.v", shape, Ratio64::new(PERIOD as u64, 1).expect("positive"), Magnitude::ONE);
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(shape.element)).expect("track");
    let values: Vec<i32> = (0..199_276).collect();
    for part in values.chunks(10_000) {
        w.push_samples(10, part).expect("samples");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    (run, eventfull_store::describe::track_def_id(&def))
}

crate::common::on_both_layouts! {
/// A closed run's summaries cover its every sample: in a project file.
fn a_closed_run_s_summaries_cover_its_last_samples() {
    let root = common::At::new(common::Backing::File);
    let store = root.store(StoreOptions::deterministic());
    let (run, id) = closed_series(&store);
    let closed = store.read_run(run).expect("closed");
    let r = closed.chain_of(id).series_summaries(id, 0, 0..199_276).expect("summaries");
    assert_eq!(r.uncovered, []);
}
}

/// The same in a project in memory, whose closed run leaves its last 620 samples without summaries.
#[test]
#[ignore = "CORE-202: a closed run in memory leaves its last samples without summaries"]
fn a_closed_run_in_memory_s_summaries_cover_its_last_samples() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    let (run, id) = closed_series(&store);
    let closed = store.read_run(run).expect("closed");
    let r = closed.chain_of(id).series_summaries(id, 0, 0..199_276).expect("summaries");
    assert_eq!(r.uncovered, []);
}
