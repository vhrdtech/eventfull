//! A run written and read back: items, clocks, maps, tracks, run record, finish.

use eventfull_store::{CloseAs, ReadMode, RunReader};

use crate::common::{self, DEV, HOST};

#[test]
fn events_spans_and_flags_read_back() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 5000, 7, eventfull_store::RunOptions::deterministic());
    assert_eq!(done.close, ww_tape::CloseReason::Closed);
    assert_eq!(done.events.len(), 1, "one piece at the default cut size");
    assert!(done.dir.as_ref().expect("a folder").events().join("00000000.wwt").is_file());
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    assert!(r.report().is_whole(), "{:?}", r.report());
    assert_eq!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    common::assert_items(&r, &written);
}

/// The run's description reads back as written: producer, run record, clocks and their map, tracks, API bundle.
#[test]
fn the_description_reads_back() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 5000, 7, eventfull_store::RunOptions::deterministic());
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    let d = r.described();
    assert_eq!(d.producer.as_deref(), Some("test"));
    assert_eq!(d.run, Some(common::run_record(7)));
    assert_eq!(r.last_close(), eventfull_store::facts::LastClose::default());
    assert_eq!(
        r.facts().iter().map(|f| f.call.clone()).collect::<Vec<_>>(),
        [eventfull_core::CallOwned::Closed(eventfull_core::RunOnly { run: done.id })]
    );
    assert_eq!(d.clocks.get(&1).map(|c| c.key()), Some(HOST));
    assert_eq!(d.clocks.get(&2).map(|c| c.key()), Some(DEV));
    let map = d.maps.get(&(2, 1)).expect("the map from dev to host");
    assert_eq!((map.from(), map.to()), (DEV, HOST));
    assert_eq!(d.tracks.len(), 3);
    for w in &written {
        assert_eq!(d.tracks.get(&w.def.number.get()), Some(&w.def));
    }
    assert!(d.bundles.contains(&eventfull_core::API_HASH.to_vec()));
}

#[test]
fn ranges_select_overlapping_items() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 3000, 3, eventfull_store::RunOptions::deterministic());
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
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
        assert_eq!(r.items(id, Some(span)).expect("items").items, want, "track {}", w.def.label);
    }
}

#[test]
fn summaries_and_chunk_directory() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = eventfull_store::RunOptions::deterministic();
    options.chunk_items = 512;
    let (done, written) = common::write(root.path(), 5000, 11, options);
    let r = eventfull_store::ChainReader::open_dir(&done.dir.as_ref().expect("a folder").events(), ReadMode::Prefix).expect("open");
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let chunks = r.chunks(id);
        assert_eq!(chunks.len(), 5000usize.div_ceil(512));
        assert!(chunks.iter().zip(chunks.iter().skip(1)).all(|(a, b)| a.first_item + a.count == b.first_item));
    }
    // the item tree's blocks are in the piece's index beside the chunks
    let info = r.piece_info(0).expect("a piece");
    let ranges = &info.close.as_ref().expect("closed").1;
    // the three tracks, and the facts' record track with the close's one fact
    assert_eq!(ranges.len(), 4);
    assert_eq!(ranges.iter().filter(|t| t.items == 5000).count(), 3);
}

#[test]
fn an_aborted_run_keeps_its_items_and_reason() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(1), eventfull_store::RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let tracks = common::workloads(100, 1);
    let (def, items) = &tracks[0];
    w.add_events_track(def).expect("track");
    for it in items {
        w.push(1, eventfull_time::Tick(it.start), eventfull_time::Tick(it.end), it.flags, &it.payload)
            .expect("push");
    }
    let done = w.close(CloseAs::Aborted { why: "out of memory" }).expect("close");
    assert_eq!(done.close, ww_tape::CloseReason::Aborted);
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    assert_eq!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Aborted });
    assert_eq!(r.last_close().abort.as_deref(), Some("out of memory"));
    assert_eq!(&r.items(eventfull_store::describe::track_def_id(def), None).expect("items").items, items);
}

#[test]
fn a_run_aborted_before_any_item_keeps_its_reason() {
    // a piece without data blocks: only the run's items are put in it
    let root = tempfile::tempdir().expect("scratch");
    let w = common::start(root.path(), 6, eventfull_store::RunOptions::deterministic());
    let done = w.close(CloseAs::Aborted { why: "no input" }).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    assert_eq!(r.last_close().abort.as_deref(), Some("no input"));
    // a clock is put only before data on it
    assert_eq!(r.described().clocks.len(), 0);
}

#[test]
fn the_writer_refuses_items_out_of_rule() {
    use eventfull_store::{Refused, StoreError};
    use eventfull_time::Tick;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(2), eventfull_store::RunOptions::deterministic()).expect("create");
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
    assert!(refused(w.push(1, Tick(11), Tick(12), 0, b"b")), "a span on a track of instants");
    assert!(refused(w.push(5, Tick(11), Tick(11), 0, b"b")), "no such track");
    assert!(matches!(
        w.add_clock(&common::clock(HOST, "again")),
        Err(StoreError::Refused(Refused::ClockTaken { .. }))
    ));
    let again = common::W::create(root.path(), &common::run_record(2), eventfull_store::RunOptions::deterministic());
    assert!(matches!(again, Err(StoreError::Refused(Refused::Exists))));
}

/// `n` bytes lz4 can't shrink, from a seed.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[test]
fn an_item_too_large_for_a_block_is_refused_and_the_run_still_finishes() {
    use eventfull_store::{ItemRule, Refused, StoreError};
    use eventfull_time::Tick;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 21, eventfull_store::RunOptions::deterministic());
    let def = common::track(1, 1, "blobs", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&def).expect("track");
    w.push(1, Tick(1), Tick(1), 0, b"before").expect("push");
    let huge = noise(ww_tape::MAX_BLOCK_LEN + (6 << 20), 1);
    assert!(matches!(
        w.push(1, Tick(2), Tick(2), 0, &huge),
        Err(StoreError::Refused(Refused::BadItem { why: ItemRule::TooLarge { .. }, .. }))
    ));
    drop(huge);
    // large but within a block: held in the open chunk like any other item, sealed with its neighbours
    let large = noise(40 << 20, 2);
    w.push(1, Tick(3), Tick(3), 0, &large).expect("a large item");
    w.push(1, Tick(4), Tick(4), 0, b"after").expect("push");
    let done = w.close(CloseAs::Closed).expect("the run finishes");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&def);
    let items = r.events.items(id, None).expect("items").items;
    let payloads: Vec<&[u8]> = items.iter().map(|i| i.payload.as_slice()).collect();
    assert_eq!(payloads, [b"before".as_slice(), &large, b"after"]);
    assert!(
        r.events.chunks(id).iter().all(|c| c.len as usize <= ww_tape::MAX_BLOCK_LEN),
        "every chunk fits a block"
    );
}

#[test]
fn an_open_chunk_over_a_block_is_written_as_several() {
    use eventfull_time::Tick;
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_bytes = usize::MAX;
    let mut w = common::start(root.path(), 22, o);
    let def = common::track(1, 1, "blobs", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&def).expect("track");
    // 4096 items of 20 KiB: 80 MiB in one open chunk, over a block
    let items: Vec<Vec<u8>> = (0..4096u64).map(|i| noise(20 << 10, i + 3)).collect();
    for (i, p) in items.iter().enumerate() {
        w.push(1, Tick((i as u64).cast_signed()), Tick((i as u64).cast_signed()), 0, p).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&def);
    assert!(r.events.chunks(id).len() >= 2, "split into chunks that fit");
    let back = r.events.items(id, None).expect("items").items;
    assert_eq!(back.len(), items.len());
    assert!(back.iter().zip(&items).all(|(b, w)| &b.payload == w));
}

/// A run's id is its record's hash plus the nonce: the same record gives the same id, another record or its copy
/// with aliases another hash, and a store note another hash again.
#[test]
fn run_id_is_the_record_hash_plus_nonce() {
    let record = common::run_record(1);
    let a = eventfull_store::run_id(&record, 0).expect("encodes");
    assert_eq!(
        a,
        eventfull_store::run_id(&record.clone(), 0).expect("encodes"),
        "deterministic mode: same record, same id"
    );
    let b = eventfull_store::run_id(&record, 77).expect("encodes");
    assert_eq!(a.record, b.record);
    assert_ne!(a, b);
    let other = eventfull_store::run_id(&common::run_record(2), 0).expect("encodes");
    assert_ne!(other.record, a.record);
    let copied = eventfull_core::RunRecordOwned { aliases: vec![b], ..record.clone() };
    assert_ne!(eventfull_store::run_id(&copied, 0), Some(a), "a copy's id differs from the original's");
    let note = eventfull_core::StoreNote::Straightened { of: a };
    assert_ne!(
        eventfull_store::run_id_noted(&record, 0, &note).expect("encodes").record,
        a.record,
        "a noted id is another hash"
    );
}
