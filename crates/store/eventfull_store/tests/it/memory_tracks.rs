//! Memory-only series tracks ([SeriesChain::Memory]): a track of the run held beside the project file, never written
//! to it, read as any track while the run is written and after, bounded by the project's memory-tracks bound
//! (CORE-157).

use eventfull_core::{EventsDef, TrackId};
use eventfull_store::{
    Aborted, CloseAs, MEMORY_BYTES_MIN, MEMORY_CHUNK_BYTES_MAX, MEMORY_PIECE_BYTES_MAX, MemoryBound, Refused, SeriesChain, Store,
    StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, ElementDesc, SampleShape};

use crate::common::{self, Backing, HOST};

/// Ticks per sample of the series.
const PERIOD: u64 = 1000;

/// A run of `store` with one `i32` series in `chain`, chunks of `chunk_bytes` at most, put on the timeline.
pub(crate) fn begin(store: &Store, chain: SeriesChain, chunk_bytes: usize) -> (common::W<StoreWriter>, TrackId) {
    let mut o = crate::live::options(4, 0);
    o.chunk_bytes = chunk_bytes;
    let mut w = common::W::new(store.begin_run(&common::run_record(5), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let events = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&events).expect("events");
    w.chain = chain;
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let period = Ratio64::new(PERIOD, 1).expect("positive");
    let def = crate::series::series_track(10, 1, "adc.v", shape, period, Magnitude::ONE);
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(shape.element)).expect("track");
    let id = eventfull_store::describe::track_def_id(&def);
    // the run is put over the tracks its entries name: a memory-only track is shown where its run is
    let mut named = vec![crate::live::track_id()];
    if store.project().memory_track_held(w.id(), id).is_none() {
        named.push(id);
    }
    store.put(w.id(), &named, None, Aborted::Allow).expect("put");
    (w, id)
}

/// The first index and every sample the timeline gives series `id`, checked to come in index order with none twice.
fn read_all(store: &Store, id: TrackId) -> (u64, Vec<i32>) {
    let timeline = store.timeline().expect("timeline");
    let track = timeline.track(id).expect("track");
    let series = track.series().expect("a series");
    let (mut first, mut out) = (None, Vec::new());
    let all = TickSpan::new(Tick(0), Tick(1 << 40)).expect("a span");
    for part in series.samples::<i32>(all).expect("samples") {
        for run in part.read.runs {
            let next = *first.get_or_insert(run.first_index) + out.len() as u64;
            assert_eq!(run.first_index, next, "samples in order, none twice");
            out.extend(run.values);
        }
    }
    (first.unwrap_or(0), out)
}

crate::common::on_both_and_folder! {
/// A memory-only track reads as any series of the run, live and once closed: every sample once, in order. A file
/// project keeps it beside the file: no stream file, no entry of the project names it; a memory project keeps it in
/// its pieces, as every track.
fn a_memory_track_reads_as_any_track(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, id) = begin(&store, SeriesChain::Memory, 256);
    let run = w.id();
    let values: Vec<i32> = (0..1000).collect();
    for part in values.chunks(77) {
        w.push_samples(10, part).expect("samples");
        let (first, got) = read_all(&store, id);
        assert_eq!(first, 0);
        assert_eq!(got.last(), part.last(), "the newest sample reads live");
    }
    assert_eq!(read_all(&store, id), (0, values.clone()), "every sample once while written");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(read_all(&store, id), (0, values), "and once closed");
    let project = store.project();
    let held = project.memory_track_held(run, id);
    match b {
        Backing::File => {
            let held = held.expect("a memory-only track").expect("held");
            assert!(held.bytes > 0 && held.pieces > 0, "{held:?}");
            let files = eventfull_store::layout::files_dir(&common::project_path(root.path()));
            assert!(!eventfull_store::layout::stream_file(&files, run, id).exists(), "no stream file");
            assert!(!project.state().runs[&run].tracks.contains(&id), "no entry names it");
            assert!(store.read_run(run).expect("run").memory.contains(&id), "the run reads it from memory");
        }
        Backing::Memory => assert!(held.is_none(), "a memory project keeps it in its pieces"),
    }
}
}

crate::common::on_both_layouts! {
/// Past the bound the oldest pieces of the memory-only tracks are dropped: what the tracks hold stays within the
/// bound and the pieces being written, the track reads from its first piece held to its newest sample, a later bound
/// trims at once, and one below the least is refused.
fn the_bound_drops_the_oldest_pieces() {
    let root = common::At::new(Backing::File);
    let store = root.store(StoreOptions::deterministic());
    let project = store.project();
    let bound = MemoryBound::dropping(2 * MEMORY_BYTES_MIN);
    project.set_memory_tracks_bound(bound).expect("bound");
    let (mut w, id) = begin(&store, SeriesChain::Memory, 256);
    let run = w.id();
    // 4 bytes a sample: four times the bound
    let n = (8 * MEMORY_BYTES_MIN / 4) as i32;
    let values: Vec<i32> = (0..n).collect();
    for part in values.chunks(4096) {
        w.push_samples(10, part).expect("samples");
        let held = project.memory_tracks_held().expect("held");
        assert!(
            held.bytes <= bound.bytes_max + MEMORY_PIECE_BYTES_MAX,
            "within the bound and the open piece: {held:?}"
        );
    }
    let held = project.memory_tracks_held().expect("held");
    assert!(held.dropped_pieces > 0 && held.dropped_bytes > 0, "{held:?}");
    let (first, got) = read_all(&store, id);
    assert!(first > 0, "the oldest samples dropped");
    let described = store.described(run).expect("described");
    assert!(described.track_by_id(id).is_some(), "its definition outlives its first piece");
    assert_eq!(got.as_slice(), &values[first as usize..], "the rest reads whole to the newest");
    assert_evicted_before(&store, (run, id), first, bound);
    let small = project.set_memory_tracks_bound(MemoryBound::dropping(MEMORY_BYTES_MIN / 2));
    assert!(
        matches!(small, Err(StoreError::Refused(Refused::MemoryBoundTooSmall { .. }))),
        "below the least: {small:?}"
    );
    w.close(CloseAs::Closed).expect("close");
    let tight = MemoryBound::dropping(MEMORY_BYTES_MIN);
    project.set_memory_tracks_bound(tight).expect("a tighter bound");
    let held = project.memory_track_held(run, id).expect("a memory-only track").expect("held");
    assert!(held.bytes <= tight.bytes_max, "trimmed at once: {held:?}");
    let (later, got) = read_all(&store, id);
    assert!(later > first, "more dropped: {later} after {first}");
    assert!(store.described(run).expect("described").track_by_id(id).is_some(), "and once closed");
    assert_eq!(got.as_slice(), &values[later as usize..], "the closed run reads what is held");
}
}

/// What the bound dropped of track `id` of run `run` reads as evicted by `bound`, from its first sample up to sample
/// `first`, the first held: as the project records it and as a hole of the track's merge.
fn assert_evicted_before(store: &Store, (run, id): (eventfull_core::RunId, TrackId), first: u64, bound: MemoryBound) {
    let evicted = store.evicted(run, id);
    let [e] = evicted[..] else { panic!("one stretch: {evicted:?}") };
    let first_tick = i64::try_from(first * PERIOD).expect("small");
    let got = (e.span.start(), e.span.end(), e.bytes_max.get());
    assert_eq!(got, (Tick(0), Tick(first_tick), bound.bytes_max), "{e:?}");
    assert_eq!(store.project().memory_track_evicted(run, id), evicted, "the project's record of it");
    let merge = store.timeline().expect("timeline").track(id).expect("track").series_merge().expect("a series");
    let holes: Vec<_> = merge.holes.iter().map(|h| (h.run, h.span, h.why)).collect();
    assert_eq!(holes, [(run, e.span, eventfull_store::HoleWhy::Evicted(e))]);
}

crate::common::on_both_layouts! {
/// A memory-only track seals a chunk every [MEMORY_CHUNK_BYTES_MAX] of values whatever the run's chunk bytes: what it
/// holds grows as it is written, long before a chunk of the run's would be sealed.
fn a_memory_track_seals_small_chunks() {
    let root = common::At::new(Backing::File);
    let store = root.store(StoreOptions::deterministic());
    let chunk_bytes = eventfull_store::RunOptions::deterministic().chunk_bytes;
    let (mut w, id) = begin(&store, SeriesChain::Memory, chunk_bytes);
    let run = w.id();
    // 4 bytes a sample: a run's chunk of samples, sixteen of a memory track's
    let values: Vec<i32> = (0..i32::try_from(chunk_bytes / 4).expect("a chunk of i32")).collect();
    // the writer's buffer holds a few chunks before they reach the piece
    let (mut bytes, mut grew_at) = (0, 0);
    for part in values.chunks(4096) {
        w.push_samples(10, part).expect("samples");
        let held = store.project().memory_track_held(run, id).expect("a memory-only track").expect("held");
        let written = 4 * (part.last().copied().unwrap_or(0) as u64 + 1);
        if held.bytes > bytes {
            (bytes, grew_at) = (held.bytes, written);
        }
        assert!(written - grew_at <= 8 * MEMORY_CHUNK_BYTES_MAX, "{written} written: {held:?}");
    }
    assert_eq!(read_all(&store, id), (0, values), "every sample once");
}
}
