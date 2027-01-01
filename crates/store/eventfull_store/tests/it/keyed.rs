//! Keyed state tracks of a run: keys put and deleted through [EventsWriter::put_key], and the keys in force read by
//! [ChainReader::keys_at] and [ChainReader::key_at], also from a piece whose earlier pieces are gone.

use std::collections::BTreeMap;

use eventfull_store::{
    ChainReader, CloseAs, EventsWriter, KeyAt, KeyValue, KeyedRefused, MemoryBound, ProjectFile, ProjectOptions, ReadMode, Refused,
    RunOptions, RunWriter, StoreError,
};
use eventfull_time::Tick;
use ww_tape::{InputError, SyncPolicy, WriteError};
use ww_tape_mux::MuxError;

use crate::common::{self, InProject, W, keyed_id, keyed_track};
use crate::memory::{chain, memory_run};
use crate::refresh::second;

/// The writer of the keyed track of `w`.
fn keyed<R: common::Closes>(w: &mut W<R>) -> &mut EventsWriter {
    w.events.get_mut(&3).expect("the keyed track")
}

/// A key longer than a [ww_tape::KeyId]'s head, so only its hash tells it from another of the same head.
const LONG: &[u8] = b"callsite/src/main.rs:120";

/// The keys every test puts: `a`, `b` and [LONG] at ticks 1, 2 and 3, `b` deleted at 4 and `a` put again at 5.
fn put_keys(e: &mut EventsWriter) {
    e.put_key(Tick(1), b"a", b"a1").expect("put a");
    e.put_key(Tick(2), b"b", b"b1").expect("put b");
    e.put_key(Tick(3), LONG, b"long").expect("put the long key");
    e.delete_key(Tick(4), b"b").expect("delete b");
    e.put_key(Tick(5), b"a", b"a2").expect("put a again");
}

/// The keys of [put_keys] in force from tick 5 on.
fn live() -> BTreeMap<Vec<u8>, KeyValue> {
    BTreeMap::from([
        (b"a".to_vec(), KeyValue { start: 5, value: b"a2".to_vec() }),
        (LONG.to_vec(), KeyValue { start: 3, value: b"long".to_vec() }),
    ])
}

/// The keys of [put_keys] read at `at`.
fn keys<P: eventfull_store::PieceSources>(r: &ChainReader<P>, at: i64) -> BTreeMap<Vec<u8>, KeyValue> {
    let got = r.keys_at(keyed_id(), Tick(at), b"").expect("the keys read").expect("a keyed track");
    assert!(got.whole, "at {at}: every record read");
    got.keys
}

#[test]
fn keys_put_and_deleted_read_at_each_place() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 71, RunOptions::deterministic());
    w.add_events_track(&keyed_track()).expect("keyed track");
    put_keys(keyed(&mut w));
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);

    assert_eq!(keys(&r, 0), BTreeMap::new(), "nothing before the first put");
    let at = |n: &[(&[u8], i64, &[u8])]| -> BTreeMap<Vec<u8>, KeyValue> {
        n.iter().map(|(k, start, v)| (k.to_vec(), KeyValue { start: *start, value: v.to_vec() })).collect()
    };
    assert_eq!(keys(&r, 2), at(&[(b"a", 1, b"a1"), (b"b", 2, b"b1")]), "a and b live at 2");
    assert_eq!(keys(&r, 4), at(&[(b"a", 1, b"a1"), (LONG, 3, b"long")]), "b deleted at 4");
    assert_eq!(keys(&r, i64::MAX), live(), "a put again");

    let one = r.key_at(keyed_id(), b"a", Tick(3)).expect("a reads").expect("a keyed track");
    assert_eq!(
        one,
        KeyAt {
            value: Some(KeyValue { start: 1, value: b"a1".to_vec() }),
            whole: true
        },
        "a at 3"
    );
    let gone = r.key_at(keyed_id(), b"b", Tick(9)).expect("b reads").expect("a keyed track");
    assert_eq!(gone, KeyAt { value: None, whole: true }, "b deleted");
    let never = r.key_at(keyed_id(), b"zz", Tick(9)).expect("zz reads").expect("a keyed track");
    assert_eq!(never, KeyAt { value: None, whole: true }, "zz never put");

    let callsites = r.keys_at(keyed_id(), Tick(9), b"callsite/").expect("read").expect("a keyed track");
    assert_eq!(callsites.keys.keys().collect::<Vec<_>>(), vec![&LONG.to_vec()], "the keys of the prefix only");
    assert_eq!(r.keys_at(common::state_id(), Tick(9), b"").expect("read"), None, "no keyed track of that id");
}

#[test]
fn keyed_puts_are_refused_where_they_break_a_rule() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 72, RunOptions::deterministic());
    w.add_events_track(&keyed_track()).expect("keyed track");
    w.add_events_track(&common::state_track()).expect("state track");

    let pushed = w.push(3, Tick(1), Tick(1), 0, b"no key").expect_err("a keyed track takes keys");
    assert!(matches!(pushed, StoreError::Refused(Refused::WrongKind { number: 3 })), "{pushed:?}");
    let by_key = w
        .events
        .get_mut(&2)
        .expect("state track")
        .put_key(Tick(1), b"a", b"v")
        .expect_err("a plain state track");
    assert!(matches!(by_key, StoreError::Refused(Refused::WrongKind { number: 2 })), "{by_key:?}");
    let long = vec![7u8; ww_tape::STATE_KEY_LEN_MAX + 1];
    let too_long = keyed(&mut w).put_key(Tick(1), &long, b"v").expect_err("a key past the most");
    assert!(
        matches!(too_long, StoreError::Refused(Refused::Keyed(KeyedRefused::KeyTooLong { len, max }))
            if len == long.len() && max == ww_tape::STATE_KEY_LEN_MAX),
        "{too_long:?}"
    );

    put_keys(keyed(&mut w));
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    assert_eq!(keys(&r, i64::MAX), live(), "the refused calls wrote nothing");
}

#[test]
fn a_put_past_the_carry_is_refused_typed_and_a_deletion_makes_room() {
    let mut o = ProjectOptions::deterministic();
    o.index.state_entries_max = exact_units::Count::new(24);
    let project = ProjectFile::memory(o, MemoryBound::dropping(eventfull_store::MEMORY_BYTES_MIN)).expect("project");
    let mut w = W::begin_in(&project, &common::run_record(73), RunOptions::deterministic()).expect("run");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&keyed_track()).expect("keyed track");

    let mut n = 0u32;
    let refused = loop {
        assert!(n < 1000, "{n} keys and no refusal");
        match keyed(&mut w).put_key(Tick(n.into()), &n.to_le_bytes(), b"v") {
            Ok(()) => n += 1,
            Err(e) => break e,
        }
    };
    assert!(n > 0, "some keys fit");
    assert!(
        matches!(
            refused,
            StoreError::Refused(Refused::Keyed(KeyedRefused::CarryFull { max: 24, limit: ww_tape::CarryLimit::StateEntries, .. }))
        ),
        "{refused:?}"
    );
    keyed(&mut w).delete_key(Tick(n.into()), &0u32.to_le_bytes()).expect("delete");
    keyed(&mut w).put_key(Tick(n.into()), &n.to_le_bytes(), b"v").expect("the deletion made room");
    project.flush().expect("flush");

    let r = ChainReader::open_as(w.memory_chain().expect("listed").expect("in memory"), ReadMode::Prefix, w.owner()).expect("open");
    let got = r.keys_at(keyed_id(), Tick(i64::MAX), b"").expect("read").expect("a keyed track");
    let want: Vec<Vec<u8>> = (1..=n).map(|k| k.to_le_bytes().to_vec()).collect();
    assert_eq!(got.keys.into_keys().collect::<Vec<_>>(), want, "the refused put wrote nothing");
    for k in 1..=4u32 {
        keyed(&mut w).delete_key(Tick(n.into()), &k.to_le_bytes()).expect("delete");
    }
    w.close(CloseAs::Closed).expect("the deletions made room for the entry of the close");
}

/// Keys that fill what a cut carries leave no room for the entry of the run's close: the close says so, not taken for done
/// while the entry is in no piece. The run stays whole, and closes at a later open once keys are deleted.
#[test]
fn a_close_refused_for_the_keys_is_made_once_there_is_room() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut o = ProjectOptions::deterministic();
    o.index.state_entries_max = exact_units::Count::new(24);
    let project = ProjectFile::create(&path, o.clone()).expect("project");
    let mut w = W::begin_in(&project, &common::run_record(73), RunOptions::deterministic()).expect("run");
    let run = w.id();
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&keyed_track()).expect("keyed track");
    let full = (0..1000u32).find(|n| keyed(&mut w).put_key(Tick((*n).into()), &n.to_le_bytes(), b"v").is_err());
    let n = full.expect("the keys fill the carry");
    let refused = w.close(CloseAs::Closed).map(|_| ()).expect_err("no room for the entry");
    assert!(
        matches!(
            refused,
            StoreError::Mux(MuxError::Refused(WriteError::Input(InputError::CarriedEntries { max: 24, .. })))
        ),
        "{refused:?}"
    );
    drop(project);

    let all: Vec<Vec<u8>> = (0..n).map(|k| k.to_le_bytes().to_vec()).collect();
    let live = |path: &std::path::Path| {
        let r = common::read_run(path, run);
        keys(&r, i64::MAX).into_keys().collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(live(root.path()), all.iter().cloned().collect(), "every key put is there");

    let project = ProjectFile::open(&path, o).expect("opens to write");
    let w = W::new(RunWriter::reopen_in(&project, run, RunOptions::deterministic()).expect("reopen"));
    let mut e = w.events(w.track_number(keyed_id()).expect("the keyed track")).expect("its handle");
    for k in &all[..8] {
        e.delete_key(Tick(n.into()), k).expect("delete");
    }
    drop(e);
    w.close(CloseAs::Closed).expect("the deletions made room");
    project.close().expect("close");
    assert_eq!(live(root.path()), all[8..].iter().cloned().collect(), "the keys not deleted");
    let state = ProjectFile::read_state(&path).expect("state");
    assert!(state.runs[&run].is_closed(), "the run is closed");
}

/// The keys' first pieces dropped by the memory bound: a reader of the pieces left finds every live key, carried by
/// each cut, and never the deleted one. A reader following the run sees each put once the call returns.
#[test]
fn live_keys_read_from_a_piece_whose_earlier_pieces_are_gone() {
    let mut w = memory_run();
    w.add_events_track(&keyed_track()).expect("keyed track");
    put_keys(keyed(&mut w));
    w.w.project.flush().expect("flush");
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    assert_eq!(keys(&r, i64::MAX), live(), "read before any cut");

    let mut s = 0;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 3 {
        assert!(s < 3000, "{s} seconds and fewer than 3 pieces dropped");
        second(&mut w, s);
        s += 1;
    }
    let first = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let puts = first.state_records(3).expect("the puts");
    assert!(
        puts.iter().all(|(tick, _)| [3, 5].contains(tick)),
        "only the carried puts are left: {:?}",
        puts.iter().map(|(t, _)| t).collect::<Vec<_>>()
    );
    assert_eq!(keys(&first, i64::MAX), live(), "every live key carried, b not");
    let b = first.key_at(keyed_id(), b"b", Tick(i64::MAX)).expect("b reads").expect("a keyed track");
    assert_eq!(b, KeyAt { value: None, whole: true }, "the deleted key is gone");

    let t = i64::try_from(s).expect("small") * 1_000_000_000;
    keyed(&mut w).put_key(Tick(t), b"c", b"c1").expect("put c");
    keyed(&mut w).delete_key(Tick(t), LONG).expect("delete the long key");
    w.w.project.flush().expect("flush");
    r.refresh().expect("refresh");
    let mut want = BTreeMap::from([(b"a".to_vec(), KeyValue { start: 5, value: b"a2".to_vec() })]);
    want.insert(b"c".to_vec(), KeyValue { start: t, value: b"c1".to_vec() });
    assert_eq!(keys(&r, i64::MAX), want, "the following reader sees the puts placed");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_reopened_run_puts_and_deletes_its_keys() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 74, RunOptions::deterministic());
    w.add_events_track(&keyed_track()).expect("keyed track");
    put_keys(keyed(&mut w));
    let done = w.close(CloseAs::Closed).expect("close");

    let mut o = RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    let w = InProject::reopen(root.path(), done.id, o).expect("reopen");
    let w = W::new(w);
    let number = w.track_number(keyed_id()).expect("the keyed track");
    let mut e = w.events(number).expect("its handle");
    e.delete_key(Tick(6), b"a").expect("delete a");
    e.put_key(Tick(7), b"b", b"b2").expect("put b again");
    drop(e);
    let done = w.close(CloseAs::Closed).expect("close");

    let r = common::read_run(root.path(), done.id);
    let want = BTreeMap::from([
        (b"b".to_vec(), KeyValue { start: 7, value: b"b2".to_vec() }),
        (LONG.to_vec(), KeyValue { start: 3, value: b"long".to_vec() }),
    ]);
    assert_eq!(keys(&r, i64::MAX), want, "the reopened run's puts over the first's");
    assert_eq!(keys(&r, 5), live(), "the first's as they were");
}
