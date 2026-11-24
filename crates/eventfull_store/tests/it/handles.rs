//! Write handles per track: worker threads writing their own tracks at once beside a reader, handles going back to
//! the run, many slow series in the shared chain, describe records written as what changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::EventsDef;
use eventfull_store::{CloseAs, ReadMode, Refused, RunOptions, RunReader, RunWriter, SeriesChain, StoreError, default_codec};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, GridDefOwned, SampleShape, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

use crate::common::{self, HOST};
use crate::live::cache;

fn events_track(number: u32) -> TrackDefOwned {
    common::track(number, 1, "worker", &format!("w{number}"), EventsDef::INSTANTS)
}

#[test]
fn worker_threads_write_their_tracks_at_once_beside_a_reader() {
    const WORKERS: u32 = 8;
    const ITEMS: i64 = 20_000;
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 500;
    o.cut.chunks = exact_units::Count::new(40);
    let mut w = RunWriter::create(root.path(), &common::run_record(51), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let handles: Vec<_> = (1..=WORKERS).map(|n| w.add_events_track(&events_track(n)).expect("track")).collect();
    let live = w.live();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (live, stop) = (Arc::clone(&live), Arc::clone(&stop));
        std::thread::spawn(move || {
            let cache = cache();
            let mut frames = 0u32;
            while !stop.load(Ordering::Acquire) {
                let snap = live.snapshot();
                for t in snap.tracks.values() {
                    let items = t.items(None, &cache).expect("items").items;
                    // each track's items are its own, in order, none lost or doubled
                    assert!(
                        items
                            .iter()
                            .enumerate()
                            .all(|(i, it)| it.ordinal == i as u64 && it.start == (i as u64).cast_signed() * 10)
                    );
                }
                frames += 1;
            }
            frames
        })
    };
    let workers: Vec<_> = handles
        .into_iter()
        .map(|mut h| {
            std::thread::spawn(move || {
                let payload = h.number().to_le_bytes();
                for i in 0..ITEMS {
                    h.push(Tick(i * 10), Tick(i * 10), 0, &payload).expect("push");
                }
            })
        })
        .collect();
    for t in workers {
        t.join().expect("a worker");
    }
    stop.store(true, Ordering::Release);
    assert!(reader.join().expect("the reader") > 0, "the reader read while the workers wrote");
    let done = w.close(CloseAs::Closed).expect("finish once every handle is dropped");
    assert!(done.events.len() > 1, "the shared chain was cut");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    for n in 1..=WORKERS {
        let id = eventfull_store::describe::track_def_id(&events_track(n));
        let items = r.events.items(id, None).expect("items").items;
        assert_eq!(items.len(), ITEMS as usize, "track {n}");
        assert!(
            items
                .iter()
                .enumerate()
                .all(|(i, it)| it.start == (i as u64).cast_signed() * 10 && it.payload == n.to_le_bytes())
        );
    }
}

#[test]
fn a_run_finishes_once_its_handles_are_back() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = RunWriter::create(root.path(), &common::run_record(52), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut h = w.add_events_track(&events_track(1)).expect("track");
    h.push(Tick(5), Tick(5), 0, b"a").expect("push");
    assert!(w.events(1).is_none(), "held");
    drop(h);
    let mut h = w.events(1).expect("back");
    h.push(Tick(6), Tick(6), 0, b"b").expect("the open chunk went with it");
    let held = std::thread::spawn(move || h);
    let h = held.join().expect("a handle moves between threads");
    let second = w.add_events_track(&events_track(2)).expect("track");
    drop(h);
    let e = w.close(CloseAs::Closed).expect_err("track 2's handle is out");
    assert!(matches!(e, StoreError::Refused(Refused::TrackHeld { number: 2 })), "{e}");
    drop(second);
    let done = w.close(CloseAs::Closed).expect("finished once the handle is back");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&events_track(1));
    assert_eq!(r.events.items(id, None).expect("items").items.len(), 2);
    assert!(matches!(w.close(CloseAs::Closed), Err(StoreError::Refused(Refused::Closed))), "ended");
}

#[test]
fn an_abort_ends_the_run_with_handles_out() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 2;
    o.window = 0;
    let mut w = RunWriter::create(root.path(), &common::run_record(56), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut hung = w.add_events_track(&events_track(1)).expect("track");
    for t in [1, 2, 3] {
        hung.push(Tick(t), Tick(t), 0, &[]).expect("push");
    }
    let mut parked = w.add_events_track(&events_track(2)).expect("track");
    parked.push(Tick(7), Tick(7), 0, &[]).expect("push");
    drop(parked);
    let done = w.close(CloseAs::Aborted { why: "a worker hung" }).expect("an abort always ends the run");
    assert_eq!(done.close, ww_tape::CloseReason::Aborted);
    let e = hung.push(Tick(4), Tick(4), 0, &[]).expect_err("the handle out ended with its run");
    assert!(matches!(e, StoreError::Refused(Refused::Closed)), "{e}");
    assert!(matches!(hung.seal(), Err(StoreError::Refused(Refused::Closed))));
    drop(hung);
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let items = |n| {
        r.events
            .items(eventfull_store::describe::track_def_id(&events_track(n)), None)
            .expect("items")
            .items
            .len()
    };
    assert_eq!((items(1), items(2)), (2, 1), "the hung track keeps what it sealed, the parked one is sealed");
}

#[test]
fn a_store_writer_refused_at_the_finish_stays_registered_and_aborts() {
    let roots = tempfile::tempdir().expect("scratch");
    let store = eventfull_store::Store::open(eventfull_store::StoreRoots::one(roots.path()), eventfull_store::StoreOptions::default())
        .expect("store");
    let mut w = store.begin_run(&common::run_record(57), RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let h = w.add_events_track(&events_track(1)).expect("track");
    assert!(matches!(w.close(CloseAs::Closed), Err(StoreError::Refused(Refused::TrackHeld { number: 1 }))));
    assert_eq!(store.snapshot().expect("snapshot").runs.len(), 1, "still being written");
    w.close(CloseAs::Aborted { why: "given up" }).expect("close");
    drop(h);
    assert!(store.snapshot().expect("snapshot").runs.is_empty(), "no longer being written");
}

#[test]
fn a_track_whose_chain_cant_be_made_is_not_added() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = RunWriter::create(root.path(), &common::run_record(58), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = fast(1);
    let folder = w.dir().expect("a folder").series(eventfull_store::describe::track_def_id(&def));
    // a file where the chain's folder goes: as a full disk or no file handles left, the chain can't be made
    std::fs::write(&folder, b"in the way").expect("a file");
    w.add_series_track(&def, Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Own)
        .expect_err("no chain");
    std::fs::remove_file(&folder).expect("cleared");
    let mut h = w
        .add_series_track(&def, Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Own)
        .expect("added on a second try");
    h.push_samples(&[1i16, 2, 3]).expect("samples");
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(done.series.len(), 1);
}

#[test]
fn an_auto_series_goes_to_the_shared_chain_past_the_cap() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.own_chains_max = 1;
    let mut w = RunWriter::create(root.path(), &common::run_record(59), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let auto = |w: &mut RunWriter, def| {
        w.add_series_track(&def, Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Auto)
            .expect("auto")
    };
    assert!(auto(&mut w, fast(1)).has_own_chain());
    assert!(!auto(&mut w, fast(2)).has_own_chain(), "past the cap: shared");
    let e = w
        .add_series_track(&fast(3), Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Own)
        .expect_err("own past the cap");
    assert!(matches!(e, StoreError::Refused(Refused::OwnChainsMax { max: 1 })), "{e}");
}

#[test]
fn overlapping_readers_never_stall_a_writer() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = RunWriter::create(root.path(), &common::run_record(61), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut h = w.add_events_track(&events_track(1)).expect("track");
    let live = w.live();
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (live, stop) = (Arc::clone(&live), Arc::clone(&stop));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    std::hint::black_box(live.snapshot());
                }
            })
        })
        .collect();
    for i in 0..50_000 {
        h.push(Tick(i), Tick(i), 0, &[]).expect("push");
    }
    stop.store(true, Ordering::Release);
    for r in readers {
        r.join().expect("a reader");
    }
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn events_asked_for_while_the_run_seals_wait_for_their_track() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = RunWriter::create(root.path(), &common::run_record(62), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    for n in 1..=64 {
        let mut h = w.add_events_track(&events_track(n)).expect("track");
        h.push(Tick(1), Tick(1), 0, &[0; 64]).expect("push");
    }
    let w = Arc::new(w);
    let sealer = {
        let w = Arc::clone(&w);
        std::thread::spawn(move || {
            for _ in 0..50 {
                w.seal_all().expect("seal");
            }
        })
    };
    for round in 0..2000 {
        let n = round % 64 + 1;
        let h = w.events(n).expect("a parked track is never missing");
        drop(h);
    }
    sealer.join().expect("the sealer");
}

#[test]
fn a_dropped_handle_is_sealed_at_the_finish_with_its_backfill() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4;
    o.window = 0;
    let mut w = RunWriter::create(root.path(), &common::run_record(53), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut h = w.add_events_track(&events_track(1)).expect("track");
    for t in [10, 20, 30, 40, 50, 5, 60] {
        h.push(Tick(t), Tick(t), 0, &[]).expect("push");
    }
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("the late item's run");
    let id = eventfull_store::describe::track_def_id(&events_track(1));
    let starts = |dir| {
        let r = RunReader::open(dir, ReadMode::Prefix).expect("open");
        r.events.items(id, None).expect("items").items.iter().map(|i| i.start).collect::<Vec<_>>()
    };
    assert_eq!(starts(done.dir.as_ref().expect("a folder")), [10, 20, 30, 40, 50, 60]);
    assert_eq!(starts(backfill.dir.as_ref().expect("a folder")), [5]);
}

/// A slow series: one sample a second of `i16`.
fn slow(number: u32) -> TrackDefOwned {
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16));
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: shrink_wrap::UNib32(shape.channels),
            period: Ratio64::new(1_000_000_000, 1).expect("positive"),
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: 4,
                stats: SeriesStats::all(shape.element),
                clip: None,
            }),
            media: None,
            axes: Vec::new(),
        }),
        items: ww_tape::ItemsOwned::Numbers { element: shape.element, unit: None },
        ..common::track(number, 1, "temp", &format!("s{number}"), EventsDef::INSTANTS)
    }
}

/// A fast series: 2 MHz of `i16`, 4 MB/s.
fn fast(number: u32) -> TrackDefOwned {
    TrackDefOwned {
        kind: match slow(number).kind {
            TrackKindOwned::Series(s) => TrackKindOwned::Series(GridDefOwned { period: Ratio64::new(500, 1).expect("positive"), ..s }),
            k => k,
        },
        label: "adc".into(),
        ..slow(number)
    }
}

/// Files this process holds open now under `dir`: the test's own, whatever other tests of the binary hold open at
/// the same time.
#[cfg(target_os = "linux")]
fn open_files(dir: &std::path::Path) -> usize {
    let dir = dir.canonicalize().expect("the scratch folder");
    std::fs::read_dir("/proc/self/fd")
        .expect("fd list")
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|target| target.starts_with(&dir))
        .count()
}

#[test]
fn ten_thousand_slow_series_and_four_fast_ones_write_with_a_handful_of_files() {
    const SLOW: u32 = 10_000;
    const FAST: u32 = 4;
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.cut.bytes = exact_units::Bytes::new(4 << 20);
    let mut w = RunWriter::create(root.path(), &common::run_record(54), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut slow_handles = Vec::new();
    for n in 1..=SLOW {
        slow_handles.push(
            w.add_series_track(&slow(n), Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Auto)
                .expect("slow"),
        );
    }
    let mut fast_handles = Vec::new();
    for n in SLOW + 1..=SLOW + FAST {
        fast_handles.push(
            w.add_series_track(&fast(n), Tick(0), Some(default_codec(ww_tape::ElementDesc::of(Element::I16))), SeriesChain::Auto)
                .expect("fast"),
        );
    }
    assert!(slow_handles.iter().all(|h| !h.has_own_chain()) && fast_handles.iter().all(|h| h.has_own_chain()));
    // files another test of the binary holds open meanwhile, which are not the writer's
    let elsewhere = tempfile::tempdir().expect("scratch");
    let _held: Vec<std::fs::File> = (0..8)
        .map(|i| std::fs::File::create(elsewhere.path().join(i.to_string())).expect("a file elsewhere"))
        .collect();
    for round in 0..3i16 {
        for (i, h) in slow_handles.iter_mut().enumerate() {
            h.push_samples(&[i16::try_from(i).expect("SLOW handles fit i16"), round]).expect("slow samples");
        }
        for h in &mut fast_handles {
            h.push_samples(&vec![round; 300_000]).expect("fast samples");
        }
    }
    #[cfg(target_os = "linux")]
    {
        // each piece being written holds its lock file open beside it (ww_tape's one writer per file)
        let open = open_files(root.path());
        assert!(open <= 1 + 2 * (FAST as usize + 2), "{open} files open");
    }
    drop((slow_handles, fast_handles));
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(done.series.len(), FAST as usize);
    assert_eq!(
        std::fs::read_dir(done.dir.as_ref().expect("a folder").path()).expect("list").count(),
        // and the run's writer lock, which stays
        2 + FAST as usize,
        "the shared chain and 4 own"
    );

    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    assert!(r.missing.is_empty() && r.failed.is_empty());
    for n in [1, 2, 5000, SLOW] {
        let id = eventfull_store::describe::track_def_id(&slow(n));
        let i = (n - 1) as i16;
        let runs = r.chain_of(id).samples::<i16>(id, None).expect("samples").runs;
        assert_eq!(runs.len(), 1, "track {n}");
        assert_eq!(runs[0].values, [i, 0, i, 1, i, 2], "track {n}");
    }
    let id = eventfull_store::describe::track_def_id(&fast(SLOW + 1));
    let values: usize = r.chain_of(id).samples::<i16>(id, None).expect("samples").runs.iter().map(|r| r.values.len()).sum();
    assert_eq!(values, 900_000);
}

#[test]
fn a_track_added_between_chunks_writes_its_definition_not_the_set() {
    const TRACKS: u32 = 400;
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 1;
    o.window = 0;
    let mut w = RunWriter::create(root.path(), &common::run_record(55), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut first = w.add_events_track(&events_track(1)).expect("track");
    for n in 2..=TRACKS {
        w.add_events_track(&events_track(n)).expect("track");
        first.push(Tick(i64::from(n)), Tick(i64::from(n)), 0, &[]).expect("a chunk between two tracks");
    }
    drop(first);
    let done = w.close(CloseAs::Closed).expect("close");
    let piece = std::fs::read(done.events[0].path.as_ref().expect("a file")).expect("read");
    let t = ww_tape::TapeReader::open(piece.as_slice()).expect("a piece");
    // a block of puts has an index entry per record
    let put_blocks: std::collections::BTreeMap<u64, u32> =
        t.entries(0).expect("entries").iter().filter(|e| e.repeat).map(|e| (e.offset, e.len)).collect();
    let put_bytes: u64 = put_blocks.values().map(|l| u64::from(*l)).sum();
    // a track definition and a manifest entry are some 200 bytes; the whole set each time would be some 16 MB
    assert!(put_bytes < u64::from(TRACKS) * 1024 + (64 << 10), "{put_bytes} bytes of put blocks");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    // a track is defined in the files before its data, or declared at the close when it has none; the manifest
    // names every track
    assert_eq!(r.events.described().tracks.len(), TRACKS as usize);
    assert_eq!(r.manifest[&eventfull_core::ChainRef::Shared].len(), TRACKS as usize);
}

/// A producer joining a run it did not start finds the run's clock and a free track number with the regular calls.
#[test]
fn a_producer_finds_a_clock_and_a_free_track_number() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = RunWriter::create(root.path(), &common::run_record(52), RunOptions::deterministic()).expect("create");
    assert_eq!(w.next_track_number().expect("a number"), 1, "a run without tracks");
    let host = common::clock(HOST, "host");
    assert_eq!(w.clock_number(&host), None, "not added yet");
    let c = w.add_clock(&host).expect("clock");
    assert_eq!(w.clock_number(&host), Some(c));
    let other = eventfull_time::Clock::with_tick_resolution(
        HOST,
        eventfull_time::ClockOrigin::Free,
        eventfull_time::Rate::new(Magnitude::pow10(6)),
        "other".to_owned(),
    )
    .expect("a clock");
    assert_eq!(w.clock_number(&other), None, "the same key, another clock");
    w.add_events_track(&events_track(7)).expect("track 7");
    w.add_events_track(&events_track(3)).expect("track 3");
    let n = w.next_track_number().expect("a number");
    assert_eq!(n, 8, "one above the highest");
    w.add_events_track(&events_track(n)).expect("the number is free");
    assert!(matches!(
        w.add_events_track(&events_track(7)),
        Err(StoreError::Refused(Refused::TrackNumberTaken { .. }))
    ));
}

/// The facts' record track is the store's: a run's track can't take its number.
#[test]
fn the_facts_track_number_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = crate::common::start(root.path(), 90, eventfull_store::RunOptions::deterministic());
    let def = crate::common::track(
        eventfull_store::facts::FACT_TRACK,
        1,
        "facts",
        "a",
        eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true },
    );
    let refused = w.add_events_track(&def).expect_err("the store's");
    assert!(
        matches!(refused, eventfull_store::StoreError::Refused(eventfull_store::Refused::TrackNumberTaken { .. })),
        "{refused:?}"
    );
}
