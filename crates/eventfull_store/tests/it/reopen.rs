//! A closed run reopened and written on (CORE-105): events at their next ordinals, series told when their next sample
//! is, the run refused while a writer holds it.

use eventfull_store::{
    ChainReader, CloseAs, EventItem, ReadMode, Refused, RunOptions, RunRefused, RunWriter, SeriesChain, StoreError, WallClock,
    default_codec,
};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::piece::ChainEnd;
use ww_tape::{CloseReason, Element, SeriesGrid};

use crate::common::{self, Closes};
use crate::series::{id, iq, voltage, wave_i32};

/// Items `from..to` of a track written by [push_more]: one a microsecond past the end of what was there.
fn more(from: u64, to: u64, after: i64) -> Vec<EventItem> {
    (from..to)
        .map(|i| {
            let start = after + 1_000 * (i - from + 1).cast_signed();
            EventItem {
                ordinal: i,
                start,
                end: start,
                flags: 0,
                payload: vec![i as u8; 3],
                suspect: false,
            }
        })
        .collect()
}

/// A run's events tracks written, closed, reopened and written on: every item reads back in order, the ordinals going
/// on where the first session stopped, and the run ends at a close again.
#[test]
fn a_closed_run_reopened_takes_items_at_its_next_ordinals() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, mut written) = common::write(root.path(), 300, 41, RunOptions::deterministic());
    let id = done.id;
    let mut w = RunWriter::reopen(root.path(), id, RunOptions::deterministic()).expect("reopen");
    for t in &mut written {
        let number = t.def.number.get();
        let mut h = w.events(number).expect("the track's handle again");
        let last = t.items.iter().map(|i| i.start).max().expect("items");
        let added = more(t.items.len() as u64, t.items.len() as u64 + 50, last);
        for i in &added {
            h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload).expect("push after the reopen");
        }
        drop(h);
        t.items.extend(added);
    }
    let again = w.close(CloseAs::Closed).expect("close again");
    assert_eq!(again.id, id, "the same run");
    let r = common::read_dir(&again.dir.as_ref().expect("a folder").events());
    assert_eq!(r.end(), ChainEnd::Closed { reason: CloseReason::Closed });
    common::assert_items(&r, &written);
}

/// A reopened run with nothing written closes again, and reads as before.
#[test]
fn a_reopen_with_nothing_written_reads_as_before() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 100, 42, RunOptions::deterministic());
    let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    assert_eq!(r.end(), ChainEnd::Closed { reason: CloseReason::Closed });
    common::assert_items(&r, &written);
}

/// A run its writer holds is refused, in this process; a second reopen after the close is taken.
#[test]
fn a_run_a_writer_holds_is_not_reopened() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 43, RunOptions::deterministic());
    common::push_events(&mut w, 10, 43);
    let id = w.get().id();
    let refused = RunWriter::reopen(root.path(), id, RunOptions::deterministic()).err().expect("held");
    assert!(matches!(refused, StoreError::Runs(RunRefused::Writing { run }) if run == id), "{refused:?}");
    w.close(CloseAs::Closed).expect("close");
    let mut first = RunWriter::reopen(root.path(), id, RunOptions::deterministic()).expect("reopen");
    let held = RunWriter::reopen(root.path(), id, RunOptions::deterministic()).err().expect("held by the reopen");
    assert!(matches!(held, StoreError::Runs(RunRefused::Writing { .. })), "{held:?}");
    first.close(CloseAs::Closed).expect("close");
    RunWriter::reopen(root.path(), id, RunOptions::deterministic())
        .expect("reopened again")
        .close(CloseAs::Closed)
        .expect("close");
}

/// The chain a series' samples are in: the shared one or its own.
fn series_chain(dir: &eventfull_store::RunDir, chain: SeriesChain) -> ChainReader<eventfull_store::PieceFiles> {
    let path = if matches!(chain, SeriesChain::Own) {
        dir.series(id(&voltage()))
    } else {
        dir.events()
    };
    ChainReader::open_dir(&path, ReadMode::Prefix).expect("open")
}

/// A series written, closed and reopened: samples before it is told when the next one is are refused, so is a
/// rescale; after `continue_grid` they go on the last grid at the next index, after `gap` on a new grid at the tick
/// given. In the shared chain and in a chain of its own.
#[test]
fn a_reopened_series_takes_samples_once_told_when() {
    for chain in [SeriesChain::Shared, SeriesChain::Own] {
        for go_on in ["continue", "gap"] {
            let root = tempfile::tempdir().expect("scratch");
            let mut w = common::start(root.path(), 44, RunOptions::deterministic());
            w.chain = chain;
            let def = voltage();
            w.add_series_track(&def, Tick(1_000), default_codec(ww_tape::ElementDesc::of(Element::I32)))
                .expect("track");
            let first = wave_i32(500, 1);
            w.push_samples(10, &first).expect("samples");
            let done = w.close(CloseAs::Closed).expect("close");
            let dir = done.dir.clone().expect("a folder");

            let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
            let mut s = w.series(10).expect("the series' handle again");
            let refused = s.push_samples(&[1i32]).expect_err("no time yet");
            assert!(matches!(refused, StoreError::Refused(Refused::NeedsTime { track: 10 })), "{chain:?}: {refused:?}");
            let rescale = s.rescale(Magnitude::pow10(-6)).expect_err("a rescale says no time");
            assert!(matches!(rescale, StoreError::Refused(Refused::NeedsTime { track: 10 })), "{chain:?}: {rescale:?}");
            let gap_tick = 1_000_000_000;
            match go_on {
                "continue" => s.continue_grid().expect("continue"),
                _ => s.gap(Tick(gap_tick)).expect("gap"),
            }
            let second = wave_i32(300, 2);
            s.push_samples(&second).expect("samples after the reopen");
            drop(s);
            w.close(CloseAs::Closed).unwrap_or_else(|e| panic!("{chain:?} {go_on}: close: {e:?}"));

            let r = series_chain(&dir, chain);
            let (timeline, errors) = r.series_timeline(id(&def)).expect("timeline");
            assert!(errors.is_empty(), "{chain:?} {go_on}: {errors:?}");
            let stretches: Vec<_> = timeline.stretches().iter().map(|s| (s.first_item.get(), s.end_item.get(), s.grid)).collect();
            let grid = SeriesGrid::start(0, 1_000, Magnitude::pow10(-3));
            let want = match go_on {
                "continue" => vec![(0, 800, grid)],
                _ => vec![(0, 500, grid), (500, 800, SeriesGrid::start(500, gap_tick, Magnitude::pow10(-3)))],
            };
            assert_eq!(stretches, want, "{chain:?} {go_on}");
            let read = r.samples::<i32>(id(&def), None).expect("samples");
            let values: Vec<i32> = read.runs.iter().flat_map(|run| run.values.iter().copied()).collect();
            assert_eq!(values, [first.clone(), second].concat(), "{chain:?} {go_on}");
        }
    }
}

/// Tracks with no data keep their definitions over a close: an events track, a series in the shared chain and one with
/// a chain of its own (on a clock only it names) take their handles again after each reopen, and a reader of the
/// closed run knows them. Written on at last, their definitions are the files' own.
#[test]
fn tracks_with_no_data_are_reopened() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 45, RunOptions::deterministic());
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    w.add_events_track(&common::track(2, 1, "tx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    w.push(2, Tick(5), Tick(5), 0, b"x").expect("push");
    w.chain = SeriesChain::Shared;
    w.add_series_track(&voltage(), Tick(1_000), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.chain = SeriesChain::Own;
    w.add_series_track(&iq(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::ComplexI16)))
        .expect("track");
    let done = w.close(CloseAs::Closed).expect("close");
    let dir = done.dir.clone().expect("a folder");
    let tracks = |dir: &eventfull_store::RunDir| {
        let mut t: Vec<u32> = common::read_dir(&dir.events()).described().tracks.keys().copied().collect();
        let own = ChainReader::open_dir(&dir.series(id(&iq())), ReadMode::Prefix).expect("open");
        t.extend(own.described().tracks.keys());
        assert!(own.described().clocks.contains_key(&2), "the clock only the series names");
        t
    };
    assert_eq!(tracks(&dir), [1, 2, 10, 11], "read after the first close");
    for _ in 0..2 {
        let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
        for n in [1, 2] {
            drop(w.events(n).unwrap_or_else(|| panic!("events track {n} again")));
        }
        for n in [10, 11] {
            drop(w.series(n).unwrap_or_else(|| panic!("series {n} again")));
        }
        w.close(CloseAs::Closed).expect("close again");
        assert_eq!(tracks(&dir), [1, 2, 10, 11]);
    }
    let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    let mut h = w.events(1).expect("events");
    h.push(Tick(7), Tick(7), 0, b"y").expect("push");
    drop(h);
    let mut s = w.series(11).expect("series");
    s.gap(Tick(0)).expect("gap");
    s.push_samples(&[1i16; 8]).expect("samples");
    drop(s);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(tracks(&dir), [1, 2, 10, 11]);
    let r = common::read_dir(&dir.events());
    let items = r
        .items(id(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS)), None)
        .expect("items");
    assert_eq!(common::starts_payloads(&items.items), [(7, b"y".to_vec())]);
}

/// A series with no sample reopened has no grid to go on with: `continue_grid` is refused, and a gap names its first
/// tick. In the shared chain and in a chain of its own.
#[test]
fn a_reopened_series_with_no_sample_is_told_its_first_tick() {
    for chain in [SeriesChain::Shared, SeriesChain::Own] {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = common::start(root.path(), 47, RunOptions::deterministic());
        w.chain = chain;
        w.add_series_track(&voltage(), Tick(1_000), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("track");
        let done = w.close(CloseAs::Closed).expect("close");
        let dir = done.dir.clone().expect("a folder");
        let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
        let mut s = w.series(10).expect("the series' handle");
        let refused = s.continue_grid().expect_err("no grid yet");
        assert!(matches!(refused, StoreError::Refused(Refused::NeedsTime { track: 10 })), "{chain:?}: {refused:?}");
        s.gap(Tick(1_000)).expect("gap");
        s.push_samples(&wave_i32(10, 1)).expect("samples");
        drop(s);
        w.close(CloseAs::Closed).expect("close");
        let (timeline, errors) = series_chain(&dir, chain).series_timeline(id(&voltage())).expect("timeline");
        assert!(errors.is_empty(), "{chain:?}: {errors:?}");
        let grids: Vec<_> = timeline.stretches().iter().map(|s| s.grid).collect();
        assert_eq!(grids, [SeriesGrid::start(0, 1_000, Magnitude::pow10(-3))], "{chain:?}");
    }
}

/// A store's run with a backfill run, reopened in the store: a late item goes to the backfill run it had, taken
/// again, the timeline gives every item of both sessions in order, and a straighten reads them all.
#[test]
fn a_store_reopens_a_run_and_its_backfill_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = crate::straighten::open(root.path(), 1);
    // rising items, and every fifth one far back
    let items: Vec<(i64, i64)> = (0..200i64).map(|i| if i % 5 == 4 { (1000 - i, 1003 - i) } else { (i * 10, i * 10 + 2) }).collect();
    let w = crate::straighten::begin(&store, &common::run_record(1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    store.set_current(main).expect("current");

    let mut w = store.reopen(main, crate::live::options(4, 1)).expect("reopen");
    let held = store.reopen(main, crate::live::options(4, 1)).err().expect("this store writes it");
    assert!(matches!(held, StoreError::Runs(RunRefused::Writing { run }) if run == main), "{held:?}");
    let mut h = w.events(1).expect("the track's handle again");
    let more: Vec<(i64, i64)> = (200..300i64)
        .map(|i| if i % 5 == 4 { (1500 - i, 1503 - i) } else { (i * 10, i * 10 + 2) })
        .collect();
    for (i, (s, e)) in more.iter().enumerate() {
        h.push(Tick(*s), Tick(*e), 0, &((items.len() + i) as u32).to_le_bytes()).expect("push");
    }
    drop(h);
    let again = w.close(CloseAs::Closed).expect("close");
    assert_eq!(again.backfill.as_ref().map(|b| b.id), Some(backfill), "the backfill run it had");

    let mut want: Vec<(i64, i64, Vec<u8>)> = items
        .iter()
        .chain(&more)
        .enumerate()
        .map(|(i, (s, e))| (*s, *e, (i as u32).to_le_bytes().to_vec()))
        .collect();
    want.sort_by_key(|(s, e, p)| (*s, *e, p.clone()));
    let mut got = crate::straighten::timeline_items(&store);
    got.sort_by_key(|(s, e, p)| (*s, *e, p.clone()));
    assert_eq!(got, want, "every item of both sessions");
    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    assert!(s.written);
}

/// The piece files of chain folder `dir`.
fn pieces(dir: &std::path::Path) -> usize {
    let files = std::fs::read_dir(dir).expect("list").map(|e| e.expect("entry").path());
    files.filter(|p| p.extension().is_some_and(|e| e == "wwt")).count()
}

/// Sessions that write nothing close in the piece they reopened: no piece is added, every item reads as before and
/// each session's close is a fact. The first write after a reopen cuts, in the shared chain and a series' own.
#[test]
fn a_reopen_that_writes_nothing_adds_no_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 46, RunOptions::deterministic());
    let mut written = common::push_events(&mut w, 100, 46);
    w.chain = SeriesChain::Own;
    w.add_series_track(&voltage(), Tick(1_000), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.push_samples(10, &wave_i32(500, 1)).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let dir = done.dir.clone().expect("a folder");
    let own = dir.series(id(&voltage()));
    let before = (pieces(&dir.events()), pieces(&own));
    const IDLE: usize = 5;
    for _ in 0..IDLE {
        let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
        w.close(CloseAs::Closed).expect("close");
        assert_eq!((pieces(&dir.events()), pieces(&own)), before, "no piece for a session that writes nothing");
    }
    let r = common::read_dir(&dir.events());
    assert_eq!(r.end(), ChainEnd::Closed { reason: CloseReason::Closed });
    common::assert_items(&r, &written);
    let closes = r.facts().iter().filter(|f| matches!(f.call, eventfull_core::CallOwned::Closed(_))).count();
    assert_eq!(closes, 1 + IDLE, "a close per session");

    let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    let t = &mut written[0];
    let mut h = w.events(t.def.number.get()).expect("events");
    let last = t.items.iter().map(|i| i.start).max().expect("items");
    let added = more(t.items.len() as u64, t.items.len() as u64 + 10, last);
    for i in &added {
        h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload).expect("push");
    }
    drop(h);
    t.items.extend(added);
    let mut s = w.series(10).expect("series");
    s.continue_grid().expect("continue");
    s.push_samples(&wave_i32(100, 2)).expect("samples");
    drop(s);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!((pieces(&dir.events()), pieces(&own)), (before.0 + 1, before.1 + 1), "a piece for what was written");
    let r = common::read_dir(&dir.events());
    common::assert_items(&r, &written);
    let v = ChainReader::open_dir(&own, ReadMode::Prefix).expect("open");
    let read = v.samples::<i32>(id(&voltage()), None).expect("samples");
    assert_eq!(read.runs.iter().map(|run| run.values.len()).sum::<usize>(), 600);
}

/// A session's options with wall time `wall`.
fn at_wall(wall: i64) -> RunOptions {
    RunOptions { wall: WallClock::Fixed(wall), ..RunOptions::deterministic() }
}

/// An aborted run reopened and closed again ends at a clean close; aborted again, it reads that session's reason. The
/// facts are read in chain order: wall times going back, or the same bytes in two sessions, change nothing.
#[test]
fn a_reopened_run_ends_at_its_last_close() {
    for walls in [[3, 2, 1], [0, 0, 0]] {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = common::start(root.path(), 45, at_wall(walls[0]));
        common::push_events(&mut w, 10, 45);
        let done = w.close(CloseAs::Aborted { why: "first" }).expect("abort");
        let events = done.dir.as_ref().expect("a folder").events();
        let read = || common::read_dir(&events);
        let r = read();
        assert_eq!(
            (r.end(), r.last_close().abort.as_deref()),
            (ChainEnd::Closed { reason: CloseReason::Aborted }, Some("first")),
            "{walls:?}"
        );

        RunWriter::reopen(root.path(), done.id, at_wall(walls[1]))
            .expect("reopen")
            .close(CloseAs::Closed)
            .expect("close");
        let r = read();
        assert_eq!(
            (r.end(), r.last_close().abort),
            (ChainEnd::Closed { reason: CloseReason::Closed }, None),
            "{walls:?}"
        );

        let mut w = RunWriter::reopen(root.path(), done.id, at_wall(walls[2])).expect("reopen");
        w.close(CloseAs::Aborted { why: "third" }).expect("abort");
        let r = read();
        assert_eq!(
            (r.end(), r.last_close().abort.as_deref()),
            (ChainEnd::Closed { reason: CloseReason::Aborted }, Some("third")),
            "{walls:?}"
        );
        assert!(!r.last_close().recovered, "no recovery closed it");
        let kinds: Vec<_> = r.facts().into_iter().map(|f| f.call).collect();
        let run = done.id;
        let abort = |why: &str| eventfull_core::CallOwned::Abort(eventfull_core::AbortOwned { run, reason: why.to_owned() });
        let closed = eventfull_core::CallOwned::Closed(eventfull_core::RunOnly { run });
        assert_eq!(
            kinds,
            [abort("first"), closed.clone(), closed.clone(), abort("third"), closed],
            "every fact once, in order"
        );
    }
}

/// A reader of a closed run, refreshed after the run was reopened and written on, reads what a fresh open reads.
#[test]
fn a_refresh_after_a_reopen_reads_the_new_session() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, mut written) = common::write(root.path(), 200, 46, RunOptions::deterministic());
    let events = done.dir.as_ref().expect("a folder").events();
    let mut r = common::read_dir(&events);
    common::assert_items(&r, &written);
    let mut w = RunWriter::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    for t in &mut written {
        let mut h = w.events(t.def.number.get()).expect("the track's handle again");
        let last = t.items.iter().map(|i| i.start).max().expect("items");
        let added = more(t.items.len() as u64, t.items.len() as u64 + 30, last);
        for i in &added {
            h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload).expect("push");
        }
        h.seal().expect("seal");
        t.items.extend(added);
    }
    r.refresh().expect("refresh while written");
    common::assert_items(&r, &written);
    w.close(CloseAs::Closed).expect("close");
    r.refresh().expect("refresh after the close");
    assert_eq!(r.end(), ChainEnd::Closed { reason: CloseReason::Closed });
    common::assert_items(&r, &written);
    assert!(r.damage().is_empty(), "{:?}", r.damage());
}
