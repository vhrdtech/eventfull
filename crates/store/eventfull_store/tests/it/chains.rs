//! Runs cut into several pieces: whole chains, chains whose head was deleted, concatenated and open chains.

use eventfull_store::{ChainReader, CloseAs, Damage, ReadMode};
use ww_tape::piece::{ChainEnd, ChainLink};

use crate::common;

fn options() -> eventfull_store::RunOptions {
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 200;
    o.cut.chunks = exact_units::Count::new(5);
    o
}

#[test]
fn a_chain_of_pieces_reads_as_one() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 3000, 21, options());
    assert!(
        common::project_pieces(root.path()).len() >= 9,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let r = common::read_run(root.path(), done.id);
    assert!(r.report().is_whole(), "{:?}", r.report());
    assert_eq!(r.pieces().len(), common::project_pieces(root.path()).len());
    assert!(r.report().links.iter().all(|l| *l == ChainLink::Linked));
    common::assert_items(&r, &written);
    // every piece reads alone: its describe set, its own chunks
    let first = common::from_bytes(vec![common::project_pieces(root.path())[1].clone()], ReadMode::Prefix).expect("open");
    assert_eq!(first.described().tracks.len(), 3);
    assert_eq!(first.described().run, Some(common::run_record(21)));
    assert!(first.report().head_cut);
}

#[test]
fn a_chain_whose_first_pieces_are_gone_is_head_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let (_done, written) = common::write(root.path(), 3000, 22, options());
    // the pieces after the first two, as a file whose head was cut leaves them
    let r = common::from_bytes(common::project_pieces(root.path())[2..].to_vec(), ReadMode::Prefix).expect("open");
    assert!(r.report().head_cut);
    assert_eq!(r.report().end, ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert!(r.report().links.iter().all(|l| *l == ChainLink::Linked));
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let from = r.chunks(id).unwrap().first().expect("chunks left").first_item;
        assert!(from > 0, "the first chunks went with the first pieces");
        let want: Vec<_> = w.items.iter().filter(|it| it.ordinal >= from).cloned().collect();
        assert_eq!(r.items(id, None).expect("items").items, want, "track {}", w.def.label);
    }
}

#[test]
fn concatenated_pieces_read_as_the_chain() {
    let root = tempfile::tempdir().expect("scratch");
    let (_done, written) = common::write(root.path(), 2000, 23, options());
    let mut all = Vec::new();
    for piece in common::project_pieces(root.path()) {
        all.extend(piece);
    }
    let r = common::from_bytes(vec![all], ReadMode::Prefix).expect("open");
    assert!(r.report().is_whole(), "{:?}", r.report());
    common::assert_items(&r, &written);
}

#[test]
fn an_open_chain_reads_up_to_its_last_sealed_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = options();
    options.index = ww_tape::IndexPolicy {
        bytes: exact_units::Bytes::new(4096),
        interval: None,
        ..ww_tape::IndexPolicy::NONE
    };
    let mut w = common::W::create(root.path(), &common::run_record(24), options).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let tracks = common::workloads(1500, 24);
    let (def, items) = &tracks[0];
    w.add_events_track(def).expect("track");
    for it in items {
        w.push(1, eventfull_time::Tick(it.start), eventfull_time::Tick(it.end), it.flags, &it.payload)
            .expect("push");
    }
    let run = w.id();
    // a crash: the writer goes away without a finish, the project's last piece stays without a close
    drop(w);
    let r = common::read_run(root.path(), run);
    assert_eq!(r.report().end, ChainEnd::Unclosed);
    assert_eq!(r.end(), ChainEnd::Unclosed);
    let sealed = 1400; // 7 chunks of 200; the open chunk's 100 items were never written
    assert_eq!(r.items(eventfull_store::describe::track_def_id(def), None).expect("items").items, items[..sealed]);
    let last = r.piece_info(r.pieces().len() - 1).expect("a piece");
    assert!(matches!(
        last.found,
        ww_tape::reader::Found::Checkpoint { .. } | ww_tape::reader::Found::Scan { .. }
    ));
    assert_ne!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
}

#[test]
fn a_chain_of_3000_pieces_reads_with_8_files_open() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 1;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(1);
    o.embed_bundles = false;
    let (done, written) = common::write(root.path(), 1000, 24, o);
    assert!(
        common::project_pieces(root.path()).len() >= 3000,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let open = eventfull_store::OpenFiles::new(std::num::NonZeroUsize::new(8).expect("8"));
    let path = common::project_path(root.path());
    let verdicts = eventfull_store::VerdictTable::of_project(&path);
    let r = eventfull_store::RunReader::open_project(
        &path,
        done.id,
        ReadMode::Prefix,
        (&open, &eventfull_store::ChunkCache::process()),
        &verdicts,
        false,
    )
    .expect("open");
    assert!(r.events.report().is_whole(), "{:?}", r.events.report());
    assert_eq!(r.events.pieces().len(), common::project_pieces(root.path()).len());
    common::assert_items(&r.events, &written);
    assert!(open.open_most() <= 8, "{} files open at once", open.open_most());
    assert!(open.open_now() <= 8);
}

#[test]
fn a_state_track_puts_its_item_in_force_in_each_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 4;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(1);
    o.embed_bundles = false;
    let mut w = common::start(root.path(), 12, o);
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    let mut written = Vec::new();
    for i in 0..40u8 {
        let t = eventfull_time::Tick(i64::from(i) * 10);
        w.push(1, t, t, 0, &[i]).expect("push");
        if i % 7 == 0 {
            w.push(2, t, t, 0, &[i, 0xa5]).expect("put");
            written.push((t.0, vec![i, 0xa5]));
        }
    }
    let _done = w.close(CloseAs::Closed).expect("close");
    assert!(
        common::project_pieces(root.path()).len() > 3,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let id = eventfull_store::describe::track_def_id(&state);
    let of = |r: &ChainReader<eventfull_store::PieceBytes>| -> Vec<(i64, Vec<u8>)> {
        r.items(id, None).expect("items").items.into_iter().map(|i| (i.start, i.payload)).collect()
    };
    let pieces: Vec<Vec<u8>> = common::project_pieces(root.path());
    let whole = common::from_bytes(pieces.clone(), ReadMode::Prefix).expect("the chain");
    assert_eq!(of(&whole), written, "each item once, in write order");
    let mut in_force: Option<(i64, Vec<u8>)> = None;
    for (n, piece) in pieces.into_iter().enumerate() {
        let r = common::from_bytes(vec![piece], ReadMode::Prefix).expect("a piece");
        let items = of(&r);
        // a piece read alone starts with the item in force where it begins
        if let Some(f) = &in_force {
            assert_eq!(items.first(), Some(f), "piece {n}");
        }
        let newest = r
            .state_at(id, eventfull_time::Tick(i64::MAX))
            .expect("the state reads")
            .and_then(common::whole)
            .map(|i| (i.start, i.payload));
        assert_eq!(newest.as_ref(), items.last(), "piece {n}");
        in_force = newest.or(in_force);
    }
    assert_eq!(in_force.as_ref(), written.last());
}

#[test]
fn a_state_push_of_the_payload_in_force_keeps_its_first_tick() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 13, eventfull_store::RunOptions::deterministic());
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    for (t, payload) in [(10, b"a"), (20, b"a"), (30, b"b"), (40, b"a")] {
        w.push(2, eventfull_time::Tick(t), eventfull_time::Tick(t), 0, payload).expect("put");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    let id = eventfull_store::describe::track_def_id(&state);
    let items: Vec<_> = r.items(id, None).expect("items").items.into_iter().map(|i| (i.start, i.payload)).collect();
    assert_eq!(items, [(10, b"a".to_vec()), (30, b"b".to_vec()), (40, b"a".to_vec())]);
    assert_eq!(
        r.state_at(id, eventfull_time::Tick(25))
            .expect("the state reads")
            .and_then(common::whole)
            .map(|i| i.start),
        Some(10)
    );
}

#[test]
fn a_state_push_of_the_payload_in_force_after_a_cut_adds_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 1;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(1);
    let mut w = common::start(root.path(), 14, o);
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    w.push(2, eventfull_time::Tick(10), eventfull_time::Tick(10), 0, b"a").expect("put");
    for t in [11, 12, 13] {
        // chunks of one item, a piece each: cuts between the two pushes
        w.push(1, eventfull_time::Tick(t), eventfull_time::Tick(t), 0, b"x").expect("push");
    }
    w.push(2, eventfull_time::Tick(20), eventfull_time::Tick(20), 0, b"a").expect("put");
    w.push(1, eventfull_time::Tick(21), eventfull_time::Tick(21), 0, b"x").expect("push");
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(
        common::project_pieces(root.path()).len() > 2,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let id = eventfull_store::describe::track_def_id(&state);
    let r = common::read_run(root.path(), done.id);
    let items: Vec<_> = r.items(id, None).expect("items").items.into_iter().map(|i| (i.start, i.payload)).collect();
    assert_eq!(items, [(10, b"a".to_vec())]);
    for (i, piece) in common::project_pieces(root.path()).into_iter().enumerate() {
        let alone = common::from_bytes(vec![piece], ReadMode::Prefix).expect("a piece");
        let starts: Vec<_> = alone.items(id, None).expect("items").items.iter().map(|i| i.start).collect();
        assert!(starts.iter().all(|s| *s == 10), "piece {i}: {starts:?}");
    }
}

#[test]
fn the_state_in_force_has_the_newest_start_not_the_last_write() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 15, eventfull_store::RunOptions::deterministic());
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    for (t, payload) in [(100, b"a"), (50, b"b"), (100, b"c")] {
        w.push(2, eventfull_time::Tick(t), eventfull_time::Tick(t), 0, payload).expect("put");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    let id = eventfull_store::describe::track_def_id(&state);
    let at = |t| {
        r.state_at(id, eventfull_time::Tick(t))
            .expect("the state reads")
            .and_then(common::whole)
            .map(|i| i.payload)
    };
    assert_eq!(at(200), Some(b"c".to_vec()), "the newest start; of two at 100 the last written");
    assert_eq!(at(70), Some(b"b".to_vec()));
    assert_eq!(at(10), None);
}

/// Write a run into pieces of at most `entries_max` state entries: each chunk is where the run says, and each piece reads
/// alone.
#[track_caller]
fn assert_pieces_read_alone(entries_max: u64) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 1;
    o.window = 0;
    o.embed_bundles = false;
    // a small piece: states, definitions and the run's typed items fill it within a few rounds
    o.index.state_entries_max = exact_units::Count::new(entries_max);
    let mut w = common::start(root.path(), 16, o);
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&rx).expect("track");
    w.add_events_track(&state).expect("state track");
    let slow = exact_units::Ratio64::new(1_000_000_000, 1).expect("positive");
    for k in 0..24u32 {
        let t = eventfull_time::Tick(i64::from(k));
        w.push(2, t, t, 0, &k.to_le_bytes()).expect("put");
        // float series in the shared chain, no data between: each adds a note and a manifest entry, typed items put
        // with no chunk to check the room before them
        for j in 0..1 {
            let n = 100 + k + j;
            let shape = ww_tape::SampleShape::scalar(ww_tape::ElementDesc::of(ww_tape::Element::F32));
            let f = crate::series::series_track(n, 1, &format!("f{n}"), shape, slow, exact_units::Magnitude::ONE);
            w.add_series_track(&f, t, eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::F32)))
                .expect("series");
        }
        w.push(1, t, t, 0, &[k as u8]).expect("push");
    }
    let snapshot = w.live().snapshot();
    let _done = w.close(CloseAs::Closed).expect("close");
    assert!(
        common::project_pieces(root.path()).len() > 1,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    // the run names the piece each chunk is in: a chunk block starts at its offset there
    for c in snapshot.tracks[&eventfull_store::describe::track_def_id(&rx)].sealed.iter() {
        let bytes = std::fs::read(c.piece.path().expect("a file")).expect("read");
        let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("the project file");
        let piece = usize::try_from(c.piece.seq).expect("small");
        let start = t.pieces()[piece].start;
        let at = t
            .entries(piece)
            .expect("entries")
            .into_iter()
            .find(|e| start + e.offset == c.offset)
            .map(|e| e.kind);
        assert_eq!(at, Some(ww_tape::BlockKind::Events), "piece {} offset {}", c.piece.seq, c.offset);
    }
    // each piece reads alone: the state in force and the run's items in it
    let id = eventfull_store::describe::track_def_id(&state);
    for (i, piece) in common::project_pieces(root.path()).into_iter().enumerate() {
        let alone = common::from_bytes(vec![piece], ReadMode::Prefix).expect("a piece");
        assert!(alone.damage().is_empty(), "{:?}", alone.damage());
        assert!(alone.described().run.is_some(), "piece {i}: the run record");
        assert!(
            alone
                .state_at(id, eventfull_time::Tick(i64::MAX))
                .expect("the state reads")
                .and_then(common::whole)
                .is_some(),
            "piece {i}: the state"
        );
    }
}

crate::common::on_both_layouts! {
fn a_piece_full_of_puts_is_cut_by_the_run_before_it_writes() {
    assert_pieces_read_alone(56);
}
}

#[test]
#[ignore = "CORE-258: a piece whose cut had no room to carry the state in force says that it has none, and that nothing is lost"]
fn a_piece_without_room_for_the_state_in_force_reads_alone() {
    assert_pieces_read_alone(48);
}

#[test]
fn a_state_read_across_a_lost_block_of_puts_is_not_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 1;
    let mut w = common::start(root.path(), 16, o);
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    w.push(2, eventfull_time::Tick(10), eventfull_time::Tick(10), 0, b"a").expect("put");
    // a sealed chunk puts what the piece holds so far: the next state goes to a block of its own
    for t in [11, 12] {
        w.push(1, eventfull_time::Tick(t), eventfull_time::Tick(t), 0, b"x").expect("push");
    }
    w.push(2, eventfull_time::Tick(30), eventfull_time::Tick(30), 0, b"b").expect("put");
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(common::project_pieces(root.path()).len(), 1, "one piece");
    let path = &common::project_path(root.path());
    let number = common::read_run(root.path(), done.id)
        .described()
        .track_by_id(eventfull_store::describe::track_def_id(&state))
        .expect("the state track")
        .number
        .get();
    let mut bytes = std::fs::read(path).expect("read");
    let (start, puts) = {
        let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("tape");
        let start = t.pieces()[0].start;
        (start, t.state_entries(0).expect("state entries"))
    };
    let of = |ticks| {
        puts.iter()
            .find(|(_, s)| s.slot == ww_tape::Slot::State { track: ww_tape::TrackNum::new(number) } && s.ticks == ticks)
            .map(|(e, _)| *e)
            .expect("the record's entry")
    };
    let (a, b) = (of(10), of(30));
    assert_ne!(a.offset, b.offset, "the two states in blocks of their own");
    bytes[(start + b.offset + u64::from(b.len) / 2) as usize] ^= 0x10;
    std::fs::write(path, bytes).expect("write");

    let r = common::read_run(root.path(), done.id);
    assert!(r.damage().is_empty(), "an open reads no block of puts");
    let id = eventfull_store::describe::track_def_id(&state);
    let at = |t| r.state_at(id, eventfull_time::Tick(t)).expect("the state reads").expect("a state track");
    let after = at(40);
    let lost = Damage::new(0, start + b.offset, u64::from(b.len));
    assert_eq!(r.damage(), vec![lost], "the block of puts read is damage");
    assert_eq!(after.item.map(|i| i.payload), Some(b"a".to_vec()), "the older state is all that reads");
    assert!(!after.whole, "a newer state may have been in the lost block");
    let before = at(20);
    assert_eq!(before.item.map(|i| i.payload), Some(b"a".to_vec()));
    assert!(before.whole, "no lost record starts before 20");
}
