//! A closed run reopened and written on (CORE-105): events at their next ordinals, series told when their next sample
//! is, the run refused while a writer holds it, each session a `Reopened` entry and a `Closed` one.

use eventfull_store::{
    ChainReader, CloseAs, EventItem, ReadMode, Refused, RunOptions, RunRefused, RunWriter, SeriesChain, StoreError, WallClock,
    default_codec,
};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::{Element, SeriesGrid};

use crate::common::{self, Closes, InProject, Written};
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

/// Push `n` more items to each track of `written` through the reopened writer `w`, found by id, and keep them in
/// `written`; each handle sealed when `seal`.
fn push_more(w: &RunWriter, written: &mut [Written], n: u64, seal: bool) {
    for t in written {
        let number = w.track_number(id(&t.def)).expect("the track is in the run");
        let mut h = w.events(number).expect("the track's handle again");
        let last = t.items.iter().map(|i| i.start).max().expect("items");
        let added = more(t.items.len() as u64, t.items.len() as u64 + n, last);
        for i in &added {
            h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload).expect("push after the reopen");
        }
        if seal {
            h.seal().expect("seal");
        }
        t.items.extend(added);
    }
}

/// A run's events tracks written, closed, reopened and written on: every item reads back in order, the ordinals going
/// on where the first session stopped, and the run ends at a close again.
#[test]
fn a_closed_run_reopened_takes_items_at_its_next_ordinals() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, mut written) = common::write(root.path(), 300, 41, RunOptions::deterministic());
    let id = done.id;
    let w = InProject::reopen(root.path(), id, RunOptions::deterministic()).expect("reopen");
    push_more(&w, &mut written, 50, false);
    let again = w.close(CloseAs::Closed).expect("close again");
    assert_eq!(again.id, id, "the same run");
    let state = common::run_state(root.path(), id);
    assert!(state.is_closed() && state.closes == 2, "{state:?}");
    common::assert_items(&common::read_run(root.path(), id), &written);
}

/// A reopened run with nothing written closes again, and reads as before.
#[test]
fn a_reopen_with_nothing_written_reads_as_before() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 100, 42, RunOptions::deterministic());
    InProject::reopen(root.path(), done.id, RunOptions::deterministic())
        .expect("reopen")
        .close(CloseAs::Closed)
        .expect("close");
    assert!(common::run_state(root.path(), done.id).is_closed());
    common::assert_items(&common::read_run(root.path(), done.id), &written);
}

/// A run its writer holds is refused; a second reopen after the close is taken.
#[test]
fn a_run_a_writer_holds_is_not_reopened() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project(root.path());
    let mut w = common::W::begin_in(&project, &common::run_record(43), RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_clock(&common::clock(common::DEV, "dev")).expect("clock");
    common::push_events(&mut w, 10, 43);
    let id = w.get().id();
    let refused = RunWriter::reopen_in(&project, id, RunOptions::deterministic()).err().expect("held");
    assert!(matches!(refused, StoreError::Runs(RunRefused::Writing { run }) if run == id), "{refused:?}");
    w.close(CloseAs::Closed).expect("close");
    let mut first = RunWriter::reopen_in(&project, id, RunOptions::deterministic()).expect("reopen");
    let held = RunWriter::reopen_in(&project, id, RunOptions::deterministic()).err().expect("held by the reopen");
    assert!(matches!(held, StoreError::Runs(RunRefused::Writing { .. })), "{held:?}");
    first.close(CloseAs::Closed).expect("close");
    drop(first);
    let mut again = RunWriter::reopen_in(&project, id, RunOptions::deterministic()).expect("reopened again");
    again.close(CloseAs::Closed).expect("close");
    drop(again);
    project.close().expect("close the project");
    assert_eq!(common::run_state(root.path(), id).closes, 3);
}

/// The chain a series' samples are in: the project file or its stream file.
fn series_chain(root: &std::path::Path, run: eventfull_core::RunId, chain: SeriesChain) -> ChainReader<eventfull_store::PieceFiles> {
    match chain {
        SeriesChain::Own => common::open_stream(root, run, id(&voltage()), ReadMode::Prefix).expect("the stream file"),
        _ => common::read_run(root, run),
    }
}

/// A series written, closed and reopened: samples before it is told when the next one is are refused, so is a
/// rescale; after `continue_grid` they go on the last grid at the next index, after `gap` on a new grid at the tick
/// given. In the project file and in a stream file.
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

            let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
            let number = w.track_number(id(&def)).expect("the series");
            let mut s = w.series(number).expect("the series' handle again");
            let refused = s.push_samples(&[1i32]).expect_err("no time yet");
            assert!(matches!(refused, StoreError::Refused(Refused::NeedsTime { .. })), "{chain:?}: {refused:?}");
            let rescale = s.rescale(Magnitude::pow10(-6)).expect_err("a rescale says no time");
            assert!(matches!(rescale, StoreError::Refused(Refused::NeedsTime { .. })), "{chain:?}: {rescale:?}");
            let gap_tick = 1_000_000_000;
            match go_on {
                "continue" => s.continue_grid().expect("continue"),
                _ => s.gap(Tick(gap_tick)).expect("gap"),
            }
            let second = wave_i32(300, 2);
            s.push_samples(&second).expect("samples after the reopen");
            drop(s);
            w.close(CloseAs::Closed).unwrap_or_else(|e| panic!("{chain:?} {go_on}: close: {e:?}"));

            let r = series_chain(root.path(), done.id, chain);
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

/// Tracks with no data keep their definitions over a close: an events track, a series in the project file and one
/// with a stream file take their handles again after each reopen. Written on at last, their items read.
#[test]
#[ignore = "CORE-121: a track without data is defined in the project file once ww_tape's TapeMux::put_definitions lands"]
fn tracks_with_no_data_are_reopened() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 45, RunOptions::deterministic());
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&rx).expect("track");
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
    let ids = [
        id(&rx),
        id(&common::track(2, 1, "tx", "a", eventfull_core::EventsDef::INSTANTS)),
        id(&voltage()),
        id(&iq()),
    ];
    for _ in 0..2 {
        let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
        for (k, t) in ids.iter().enumerate() {
            let n = w.track_number(*t).unwrap_or_else(|| panic!("track {k} again"));
            if k < 2 {
                drop(w.events(n).unwrap_or_else(|| panic!("events track {k} again")));
            } else {
                drop(w.series(n).unwrap_or_else(|| panic!("series {k} again")));
            }
        }
        w.close(CloseAs::Closed).expect("close again");
    }
    let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    let mut h = w.events(w.track_number(id(&rx)).expect("rx")).expect("events");
    h.push(Tick(7), Tick(7), 0, b"y").expect("push");
    drop(h);
    let mut s = w.series(w.track_number(id(&iq())).expect("iq")).expect("series");
    s.gap(Tick(0)).expect("gap");
    s.push_samples(&[1i16; 8]).expect("samples");
    drop(s);
    w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    assert_eq!(common::starts_payloads(&r.items(id(&rx), None).expect("items").items), [(7, b"y".to_vec())]);
}

/// A series with no sample reopened has no grid to go on with: `continue_grid` is refused, and a gap names its first
/// tick. In the project file and in a stream file.
#[test]
#[ignore = "CORE-121: a track without data is defined in the project file once ww_tape's TapeMux::put_definitions lands"]
fn a_reopened_series_with_no_sample_is_told_its_first_tick() {
    for chain in [SeriesChain::Shared, SeriesChain::Own] {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = common::start(root.path(), 47, RunOptions::deterministic());
        w.chain = chain;
        w.add_series_track(&voltage(), Tick(1_000), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("track");
        let done = w.close(CloseAs::Closed).expect("close");
        let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
        let mut s = w.series(w.track_number(id(&voltage())).expect("the series")).expect("the series' handle");
        let refused = s.continue_grid().expect_err("no grid yet");
        assert!(matches!(refused, StoreError::Refused(Refused::NeedsTime { .. })), "{chain:?}: {refused:?}");
        s.gap(Tick(1_000)).expect("gap");
        s.push_samples(&wave_i32(10, 1)).expect("samples");
        drop(s);
        w.close(CloseAs::Closed).expect("close");
        let (timeline, errors) = series_chain(root.path(), done.id, chain).series_timeline(id(&voltage())).expect("timeline");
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
    let number = w.track_number(crate::live::track_id()).expect("the track");
    let mut h = w.events(number).expect("the track's handle again");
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

/// Sessions that write nothing add no piece: every item reads as before and each session's close is an entry. A
/// session that writes adds its items and samples, in the project file and a stream file.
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
    let stream = common::stream_path(root.path(), done.id, id(&voltage()));
    let pieces = || (common::project_pieces(root.path()).len(), common::pieces_of(&stream).len());
    let before = pieces();
    const IDLE: u64 = 5;
    for _ in 0..IDLE {
        InProject::reopen(root.path(), done.id, RunOptions::deterministic())
            .expect("reopen")
            .close(CloseAs::Closed)
            .expect("close");
        assert_eq!(pieces(), before, "no piece for a session that writes nothing");
    }
    common::assert_items(&common::read_run(root.path(), done.id), &written);
    assert_eq!(common::run_state(root.path(), done.id).closes, 1 + IDLE, "a close per session");

    let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    push_more(&w, &mut written[..1], 10, false);
    let mut s = w.series(w.track_number(id(&voltage())).expect("the series")).expect("series");
    s.continue_grid().expect("continue");
    s.push_samples(&wave_i32(100, 2)).expect("samples");
    drop(s);
    w.close(CloseAs::Closed).expect("close");
    common::assert_items(&common::read_run(root.path(), done.id), &written);
    let v = common::open_stream(root.path(), done.id, id(&voltage()), ReadMode::Prefix).expect("open");
    let read = v.samples::<i32>(id(&voltage()), None).expect("samples");
    assert_eq!(read.runs.iter().map(|run| run.values.len()).sum::<usize>(), 600);
}

/// A session's options with wall time `wall`.
fn at_wall(wall: i64) -> RunOptions {
    RunOptions { wall: WallClock::Fixed(wall), ..RunOptions::deterministic() }
}

/// An aborted run reopened and closed again ends at a clean close; aborted again, it reads that session's reason.
/// The entries are read in file order: wall times going back change nothing.
#[test]
fn a_reopened_run_ends_at_its_last_close() {
    for walls in [[3, 2, 1], [0, 0, 0]] {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = common::start(root.path(), 45, at_wall(walls[0]));
        common::push_events(&mut w, 10, 45);
        let done = w.close(CloseAs::Aborted { why: "first" }).expect("abort");
        let state = || common::run_state(root.path(), done.id);
        assert_eq!(state().abort.as_deref(), Some("first"), "{walls:?}");

        InProject::reopen(root.path(), done.id, at_wall(walls[1]))
            .expect("reopen")
            .close(CloseAs::Closed)
            .expect("close");
        // an abort stays the run's last reason until another
        assert_eq!((state().closes, state().abort.as_deref()), (2, Some("first")), "{walls:?}");

        let w = InProject::reopen(root.path(), done.id, at_wall(walls[2])).expect("reopen");
        w.close(CloseAs::Aborted { why: "third" }).expect("abort");
        let s = state();
        assert_eq!((s.closes, s.abort.as_deref(), s.recovered), (3, Some("third"), false), "{walls:?}");
    }
}

/// A reader of a closed run, refreshed after the run was reopened and written on, reads what a fresh open reads.
#[test]
fn a_refresh_after_a_reopen_reads_the_new_session() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, mut written) = common::write(root.path(), 200, 46, RunOptions::deterministic());
    let mut r = common::read_run(root.path(), done.id);
    common::assert_items(&r, &written);
    let w = InProject::reopen(root.path(), done.id, RunOptions::deterministic()).expect("reopen");
    push_more(&w, &mut written, 30, true);
    r.refresh().expect("refresh while written");
    common::assert_items(&r, &written);
    w.close(CloseAs::Closed).expect("close");
    r.refresh().expect("refresh after the close");
    common::assert_items(&r, &written);
    assert!(r.damage().is_empty(), "{:?}", r.damage());
}
