//! Results cut into several pieces: whole chains, chains whose head was deleted, concatenated and open chains.

use eventfull_store::{ChainReader, ReadMode};
use ww_tape::FinishState;
use ww_tape::piece::{ChainEnd, ChainLink};

use crate::common;

fn options() -> eventfull_store::ResultOptions {
    let mut o = eventfull_store::ResultOptions::deterministic();
    o.chunk_items = 200;
    o.cut.chunks = 5;
    o
}

#[test]
fn a_chain_of_pieces_reads_as_one() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 3000, 21, options());
    assert!(done.events.len() >= 9, "{} pieces", done.events.len());
    let r = common::read_dir(&done.dir.events());
    assert!(r.report().is_whole(), "{:?}", r.report());
    assert_eq!(r.pieces().len(), done.events.len());
    assert!(r.report().links.iter().all(|l| *l == ChainLink::Linked));
    common::assert_items(&r, &written);
    // every piece reads alone: its describe set, its own chunks
    let first = ChainReader::from_bytes(vec![std::fs::read(&done.events[1].path).expect("read")], ReadMode::Prefix).expect("open");
    assert_eq!(first.described().tracks.len(), 3);
    assert_eq!(first.described().run, Some(common::run_record(21)));
    assert!(first.report().head_cut);
}

#[test]
fn a_chain_whose_first_pieces_are_gone_is_head_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 3000, 22, options());
    for f in &done.events[..2] {
        std::fs::remove_file(&f.path).expect("delete");
    }
    let r = common::read_dir(&done.dir.events());
    assert!(r.report().head_cut);
    assert_eq!(r.report().end, ChainEnd::Complete);
    assert!(r.report().links.iter().all(|l| *l == ChainLink::Linked));
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let from = r.chunks(id).first().expect("chunks left").first_item;
        assert!(from > 0, "the first chunks went with the first pieces");
        let want: Vec<_> = w.items.iter().filter(|it| it.ordinal >= from).cloned().collect();
        assert_eq!(r.items(id, None).expect("items").items, want, "track {}", w.def.label);
    }
}

#[test]
fn concatenated_pieces_read_as_the_chain() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 2000, 23, options());
    let mut all = Vec::new();
    for f in &done.events {
        all.extend(std::fs::read(&f.path).expect("read"));
    }
    let r = ChainReader::from_bytes(vec![all], ReadMode::Prefix).expect("open");
    assert!(r.report().is_whole(), "{:?}", r.report());
    common::assert_items(&r, &written);
}

#[test]
fn an_open_chain_reads_up_to_its_last_sealed_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = options();
    options.index = ww_tape::IndexPolicy { bytes: 4096, interval: None };
    let mut w = eventfull_store::ResultWriter::create(root.path(), &common::run_record(24), options).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let tracks = common::workloads(1500, 24);
    let (def, items) = &tracks[0];
    w.add_events_track(def).expect("track");
    for it in items {
        w.push(1, eventfull_time::Tick(it.start), eventfull_time::Tick(it.end), it.flags, &it.payload)
            .expect("push");
    }
    let dir = w.dir().events();
    // a crash: the writer goes away without a finish, its last piece stays `.partial`
    drop(w);
    let r = common::read_dir(&dir);
    assert_eq!(r.report().end, ChainEnd::Open);
    assert_eq!(r.finish_state(), None);
    let sealed = 1400; // 7 chunks of 200; the open chunk's 100 items were never written
    assert_eq!(r.items(eventfull_store::describe::track_def_id(def), None).expect("items").items, items[..sealed]);
    let last = r.piece_info(r.pieces().len() - 1).expect("a piece");
    assert!(matches!(
        last.found,
        ww_tape::reader::Found::Checkpoint { .. } | ww_tape::reader::Found::Scan { .. }
    ));
    assert!(r.finish_state() != Some(FinishState::Complete));
}

#[test]
fn a_sticky_record_is_the_newest_sealed_item_of_an_earlier_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::ResultOptions::deterministic();
    o.chunk_items = 4;
    o.window = 0;
    o.cut.chunks = 1;
    o.embed_bundles = false;
    let mut w = common::start(root.path(), 12, o);
    let def = ww_tape::TrackDefOwned {
        sticky: true,
        ..common::track(1, 1, "state", "a", eventfull_core::EventsDef { ends: ww_tape::Ends::Spans, flags: true })
    };
    w.add_events_track(&def).expect("track");
    for i in 0..20u8 {
        let start = i64::from(i) * 10;
        w.push(1, eventfull_time::Tick(start), eventfull_time::Tick(start + 3), u32::from(i) << 4, &[i])
            .expect("push");
    }
    let done = w.finish().expect("finish");
    assert!(done.events.len() > 3, "{} pieces", done.events.len());
    let id = eventfull_store::describe::track_def_id(&def);
    let mut last_before: Option<eventfull_store::EventItem> = None;
    for f in &done.events {
        let r = ChainReader::from_bytes(vec![std::fs::read(&f.path).expect("read")], ReadMode::Prefix).expect("a piece");
        let sticky = r.sticky_event(id).expect("decodes");
        // the newest item sealed before the piece's describe set, never one of the piece's own, with its end and flags
        assert_eq!(sticky, last_before, "{}", f.path.display());
        if let Some(it) = r.items(id, None).expect("items").items.last() {
            last_before = Some(eventfull_store::EventItem { ordinal: 0, ..it.clone() });
        }
    }
}

#[test]
fn a_chain_of_3000_pieces_reads_with_8_files_open() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::ResultOptions::deterministic();
    o.chunk_items = 1;
    o.window = 0;
    o.cut.chunks = 1;
    o.embed_bundles = false;
    let (done, written) = common::write(root.path(), 1000, 24, o);
    assert!(done.events.len() >= 3000, "{} pieces", done.events.len());
    let open = eventfull_store::OpenFiles::new(std::num::NonZeroUsize::new(8).expect("8"));
    let r = eventfull_store::ResultReader::open_with(&done.dir, ReadMode::Prefix, std::sync::Arc::clone(&open)).expect("open");
    assert!(r.events.report().is_whole(), "{:?}", r.events.report());
    assert_eq!(r.events.pieces().len(), done.events.len());
    common::assert_items(&r.events, &written);
    assert!(open.open_most() <= 8, "{} files open at once", open.open_most());
    assert!(open.open_now() <= 8);
}
