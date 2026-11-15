//! A result written and read back: items, clocks, maps, tracks, run record, finish.

use eventfull_store::ReadMode;
use ww_tape::FinishState;

use crate::common::{self, DEV, HOST};

#[test]
fn events_spans_and_flags_read_back() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 5000, 7, eventfull_store::ResultOptions::deterministic());
    assert_eq!(done.state, FinishState::Complete);
    assert_eq!(done.events.len(), 1, "one piece at the default cut size");
    assert!(done.dir.events().join("00000000.wwt").is_file());
    let r = common::read_dir(&done.dir.events());
    assert!(r.report().is_whole(), "{:?}", r.report());
    assert_eq!(r.finish_state(), Some(FinishState::Complete));
    common::assert_items(&r, &written);

    let d = r.described();
    assert_eq!(d.producer.as_deref(), Some("test"));
    assert_eq!(d.run, Some(common::run_record(7)));
    assert_eq!(d.abort, None);
    assert_eq!(d.clocks.get(&1).map(|c| c.key()), Some(HOST));
    assert_eq!(d.clocks.get(&2).map(|c| c.key()), Some(DEV));
    let map = d.maps.get(&(2, 1)).expect("the map from dev to host");
    assert_eq!((map.from(), map.to()), (DEV, HOST));
    assert_eq!(d.tracks.len(), 3);
    for w in &written {
        assert_eq!(d.tracks.get(&w.def.number.0), Some(&w.def));
    }
    assert!(d.bundles.contains(&eventfull_core::API_HASH.to_vec()));
}

#[test]
fn ranges_select_overlapping_items() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 3000, 3, eventfull_store::ResultOptions::deterministic());
    let r = common::read_dir(&done.dir.events());
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let (a, b) = (w.items[1000].start, w.items[2000].start);
        let span = eventfull_time::TickSpan::new(eventfull_time::Tick(a), eventfull_time::Tick(b)).expect("ordered");
        let want: Vec<_> = w
            .items
            .iter()
            .filter(|it| it.start < b && (it.end > a || (it.start >= a && it.end == it.start)))
            .cloned()
            .collect();
        assert_eq!(r.items(id, Some(span)).expect("items"), want, "track {}", w.def.label);
    }
}

#[test]
fn summaries_and_chunk_directory() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = eventfull_store::ResultOptions::deterministic();
    options.chunk_items = 512;
    let (done, written) = common::write(root.path(), 5000, 11, options);
    let r = eventfull_store::ChainReader::open_dir(&done.dir.events(), ReadMode::Prefix).expect("open");
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let chunks = r.chunks(id);
        assert_eq!(chunks.len(), 5000usize.div_ceil(512));
        assert!(chunks.windows(2).all(|c| c[0].first_item + c[0].count == c[1].first_item));
    }
    // the item tree's blocks are in the piece's index beside the chunks
    let info = r.piece_info(0).expect("a piece");
    let ranges = &info.finish.as_ref().expect("finished").1;
    assert_eq!(ranges.len(), 3);
    assert!(ranges.iter().all(|t| t.items == 5000));
}

#[test]
fn an_aborted_run_keeps_its_items_and_reason() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = eventfull_store::ResultWriter::create(root.path(), &common::run_record(1), eventfull_store::ResultOptions::deterministic())
        .expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let tracks = common::workloads(100, 1);
    let (def, items) = &tracks[0];
    w.add_events_track(def).expect("track");
    for it in items {
        w.push(1, eventfull_time::Tick(it.start), eventfull_time::Tick(it.end), it.flags, &it.payload)
            .expect("push");
    }
    let done = w.abort("out of memory").expect("abort");
    assert_eq!(done.state, FinishState::Aborted);
    let r = common::read_dir(&done.dir.events());
    assert_eq!(r.finish_state(), Some(FinishState::Aborted));
    assert_eq!(r.described().abort.as_ref().map(|a| a.reason.as_str()), Some("out of memory"));
    assert_eq!(&r.items(eventfull_store::describe::track_def_id(def), None).expect("items"), items);
}

#[test]
fn the_writer_refuses_items_out_of_rule() {
    use eventfull_store::{Refused, StoreError};
    use eventfull_time::Tick;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = eventfull_store::ResultWriter::create(root.path(), &common::run_record(2), eventfull_store::ResultOptions::deterministic())
        .expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let tracks = common::workloads(1, 1);
    let (def, _) = &tracks[0];
    w.add_events_track(def).expect("track");
    let refused = |r: Result<(), StoreError>| matches!(r, Err(StoreError::Refused(_)));
    assert!(refused(w.add_events_track(def)), "the same number twice");
    assert!(
        refused(w.add_events_track(&common::track(9, 7, "x", "a", eventfull_core::EventsDef::INSTANTS))),
        "a clock not added"
    );
    w.push(1, Tick(10), Tick(10), 0, b"a").expect("push");
    assert!(refused(w.push(1, Tick(9), Tick(9), 0, b"b")), "before the item before");
    assert!(refused(w.push(1, Tick(11), Tick(12), 0, b"b")), "a span on a track of instants");
    assert!(refused(w.push(5, Tick(11), Tick(11), 0, b"b")), "no such track");
    assert!(matches!(
        w.add_clock(&common::clock(HOST, "again")),
        Err(StoreError::Refused(Refused::ClockTaken { .. }))
    ));
    let again = eventfull_store::ResultWriter::create(root.path(), &common::run_record(2), eventfull_store::ResultOptions::deterministic());
    assert!(matches!(again, Err(StoreError::Refused(Refused::Exists))));
}
