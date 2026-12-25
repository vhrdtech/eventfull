//! The check of a project's state against its entries (CORE-207): whole projects are whole, a call an index hid from
//! an open is found while it can still be read and after the state was written without it, and nothing is written.

use std::convert::Infallible;
use std::path::{Path, PathBuf};

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, DeleteItem, EntryOwned, EntryRef, FactRef, OnOwned, Place, RunId, RunOnly, SlotKey,
    TypedItemOwned, UserItemOwned,
};
use eventfull_store::check::{Check, ObjectKind, Undecided, Verdict, check};
use eventfull_store::{Aborted, CloseAs, ProjectFile, ProjectLayout, ProjectOptions, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::index::{IndexBlock, IndexHead, IndexKind, index_len, write_index};
use ww_tape::{Block, BlockId, BlockKind, FileBlocks, RecordTrack};

use crate::common;

const ME: Actor = Actor { id: ActorId(7), session: 1 };

/// Options of a user's program: sessions with tags and opens of their own.
pub(crate) fn options() -> StoreOptions {
    StoreOptions::new(ProjectOptions::new(ME, "bench"))
}

fn open(path: &Path) -> Store {
    Store::open(path, options()).expect("open")
}

/// A closed run of one events track, put on the timeline; the put.
pub(crate) fn run(store: &Store, seed: u64) -> FactRef {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::state_track();
    w.add_events_track(&def).expect("track");
    w.push(2, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.put(id, &[common::state_id()], None, Aborted::Refuse).expect("put")
}

/// A marker with text `text`, put on the project.
pub(crate) fn marker(store: &Store, text: &str) -> EntryRef {
    let at = AnchorOwned {
        clock: common::HOST,
        place: Place::At(Tick(1)),
        on: OnOwned::Time,
        run: None,
    };
    let payload = TypedItemOwned {
        ty: eventfull_core::type_ref_owned("Marker"),
        value: text.as_bytes().to_vec(),
    };
    let put = |id| {
        CallOwned::PutItem(UserItemOwned {
            id,
            anchors: vec![at],
            parent: None,
            payload,
            based_on: None,
            attachments: Vec::new(),
        })
    };
    store.call_made_as(ME, |_, id| Ok::<_, Infallible>(put(id))).expect("marker")
}

/// Every block of the project file at `path`: where it starts, its kind and the call of each entry in it.
fn blocks(path: &Path) -> Vec<(usize, BlockKind, Vec<CallOwned>)> {
    let bytes = std::fs::read(path).expect("read");
    let mut found = Vec::new();
    let mut buf = Vec::new();
    let mut blocks = FileBlocks::new(&bytes[..]);
    while let Some(block) = blocks.next_block() {
        let block = block.expect("a good block");
        let kind = block.kind;
        let mut calls = Vec::new();
        if kind.holds_records() {
            for r in block.decode(&mut buf).expect("decodes").records() {
                let r = r.expect("a record");
                if let (RecordTrack::Data(_), Ok(e)) = (r.track, EntryOwned::from_ww_bytes_owned(r.item)) {
                    calls.push(e.call);
                }
            }
        }
        found.push((usize::try_from(blocks.offset()).expect("in memory"), kind, calls));
    }
    found
}

/// End the closed one-piece project file at `path` in a checkpoint that lists every block but the one of the entry
/// whose call `is` says, and with `slots` those of the slots after it: as a writer killed after a checkpoint that
/// listed too few blocks left it.
fn unlist(path: &Path, is: impl Fn(&CallOwned) -> bool, slots: bool) {
    let blocks = blocks(path);
    let hidden = blocks.iter().find(|b| b.2.iter().any(&is)).expect("the entry's block").0 as u64;
    let slots: Vec<u64> = blocks
        .iter()
        .filter(|b| slots && b.1 == BlockKind::KeyedPuts && b.0 as u64 > hidden)
        .map(|b| b.0 as u64)
        .collect();
    let at = blocks.iter().rfind(|b| b.1 == BlockKind::Index).expect("the final index").0;
    let mut bytes = std::fs::read(path).expect("read");
    let (id, mut rows) = {
        let block = Block::read(&bytes[at..]).expect("a block");
        let ix = IndexBlock::read(&block).expect("an index");
        assert_eq!(ix.kind(), IndexKind::Final);
        (BlockId::new(block.session, block.seq), ix.entries().collect::<Vec<_>>())
    };
    let listed = rows.len();
    rows.retain(|e| e.offset != hidden && !slots.contains(&e.offset));
    assert!(rows.len() < listed, "the index listed the entry");
    rows.sort_by_key(|e| e.offset);
    let head = IndexHead {
        kind: IndexKind::Checkpoint,
        self_offset: at as u64,
        prev: None,
        page_entries: 0,
    };
    let mut index = vec![0; index_len(&head, &rows, &[])];
    write_index(&mut index, id, &head, &rows, &[], &[]).expect("an index");
    bytes.truncate(at);
    bytes.extend(index);
    std::fs::write(path, bytes).expect("write");
}

fn checked(path: &Path) -> Check {
    let before = std::fs::read(path).expect("read");
    let c = check(path, &options()).expect("checked");
    assert_eq!(std::fs::read(path).expect("read"), before, "the check writes nothing");
    c
}

/// A project of three runs, each put on the timeline.
pub(crate) fn three_runs(root: &Path) -> (PathBuf, Vec<FactRef>) {
    let path = common::project_path(root);
    let store = open(&path);
    let puts = (0..3).map(|n| run(&store, n)).collect();
    store.close().expect("close");
    (path, puts)
}

pub(crate) fn is_put_of(run: RunId) -> impl Fn(&CallOwned) -> bool {
    move |c| matches!(c, CallOwned::Put(p) if p.run == run)
}

/// Run `session` on the project at `path` while the blocks of its entries from the one whose call `is` says on, and
/// its newest slots, do not read, then have them read again: the file holds the calls, and the state was written without them.
pub(crate) fn unseen<T>(path: &Path, is: impl Fn(&CallOwned) -> bool, session: impl FnOnce(&Store) -> T) -> T {
    unseen_in(path, is, || {
        let store = open(path);
        let made = session(&store);
        store.close().expect("close");
        made
    })
}

/// [unseen] of the entries in the file at `path`, one piece of a folder project or a project file, while `session` runs.
pub(crate) fn unseen_in<T>(path: &Path, is: impl Fn(&CallOwned) -> bool, session: impl FnOnce() -> T) -> T {
    let all = blocks(path);
    let from = all.iter().position(|b| b.2.iter().any(&is)).expect("the entry's block");
    let mut hidden: Vec<usize> = all[from..].iter().filter(|b| !b.2.is_empty()).map(|b| b.0).collect();
    // without the newest slots an open can't take from them what the calls did
    hidden.extend(all.iter().rfind(|b| b.1 == BlockKind::KeyedPuts).map(|b| b.0));
    let flip = || {
        let mut bytes = std::fs::read(path).expect("read");
        for at in &hidden {
            bytes[at + 20] ^= 0xff;
        }
        std::fs::write(path, bytes).expect("write");
    };
    flip();
    let made = session();
    flip();
    made
}

/// The calls `c` finds lacking, by name, when it can tell which they are.
fn lacking(c: &Check) -> Vec<(Option<RunId>, &str)> {
    assert!(c.lacks.iter().all(|l| l.known()), "{:#?}", c.lacks);
    c.lacks.iter().flat_map(|l| &l.among).map(|a| (a.run, a.call.as_str())).collect()
}

/// Damage the first chunk of recorded data in the project file at `path`.
fn damage_data(path: &Path) {
    let mut bytes = std::fs::read(path).expect("read");
    let mut blocks = FileBlocks::new(&bytes[..]);
    let at = loop {
        let block = blocks.next_block().expect("a chunk in the file").expect("a good block");
        if matches!(block.kind, BlockKind::Events | BlockKind::Series) {
            break usize::try_from(blocks.offset()).expect("in memory");
        }
    };
    bytes[at + 20] ^= 0xff;
    std::fs::write(path, bytes).expect("write");
}

/// An open of a closed project passes no recorded data and says nothing of a damaged chunk (CORE-225); the check of the
/// whole file counts it, with no one reading the track.
#[test]
fn damaged_data_no_one_read_is_counted() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    crate::open_reads::add_run(&project, 1);
    project.close().expect("closed");
    assert_eq!(checked(&path).damaged_data, 0);
    damage_data(&path);
    let store = Store::open_read(&path, options(), eventfull_store::Follow::OnRefresh).expect("open to read");
    assert!(store.follow_damage().is_empty(), "the open passes no data");
    let c = checked(&path);
    assert_eq!((c.damaged_data, c.verdict()), (1, Verdict::Whole), "no call is missing");
}

#[test]
fn a_call_no_index_lists_shows_before_the_state_is_written() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, puts) = three_runs(root.path());
    assert_eq!(checked(&path).verdict(), Verdict::Whole);
    let whole = std::fs::read(&path).expect("read");
    unlist(&path, is_put_of(puts[1].run), false);
    let c = checked(&path);
    assert_eq!((c.unlisted, c.verdict()), (1, Verdict::Whole), "an open takes from the slots what the call did");
    std::fs::write(&path, whole).expect("write");
    unlist(&path, is_put_of(puts[1].run), true);
    let c = checked(&path);
    assert_eq!(c.unlisted, 1);
    // the third put goes over the second: an open that lacks the one refuses the other
    assert_eq!(c.verdict(), Verdict::Damaged { calls: 2, repairable: true });
    assert_eq!(lacking(&c), [(Some(puts[1].run), "Put"), (Some(puts[2].run), "Put")]);
    assert!(c.lacks.iter().all(|l| l.in_file == 0 && l.when_opened == 1));
}

#[test]
fn a_call_the_state_was_written_without_shows() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, puts) = three_runs(root.path());
    unseen(&path, is_put_of(puts[2].run), |s| {
        marker(s, "after");
        s.cut().expect("cut");
    });
    let c = checked(&path);
    assert_eq!(c.verdict(), Verdict::Damaged { calls: 1, repairable: true });
    assert_eq!(lacking(&c), [(Some(puts[2].run), "Put")]);
    assert_eq!((c.runs, c.runs_when_opened, c.since_piece), (3, 3, Some(1)));
    assert!(c.differs.iter().any(|d| d.object == SlotKey::Put(puts[2]) && d.in_file && d.when_opened));
    assert!(c.conflicts.is_empty(), "{:?}", c.conflicts);
    // an open says nothing
    let s = open(&path);
    assert_eq!(s.project().lost().refused, []);
}

#[test]
fn a_run_the_state_lacks_shows_in_the_count() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(&path);
    run(&store, 0);
    let mut begun = store.begin_run(&common::run_record(1), RunOptions::deterministic()).expect("begin");
    let lost = begun.id();
    begun.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    unseen(&path, |c| matches!(c, CallOwned::Began(b) if b.run == lost), |s| s.cut().expect("cut"));
    let c = checked(&path);
    assert_eq!((c.runs, c.runs_when_opened), (2, 1));
    let runs = c.objects.iter().find(|o| o.kind == ObjectKind::Run).expect("runs are counted");
    assert_eq!((runs.made, runs.in_file, runs.when_opened), (2, Some(1), Some(1)));
    // its close went with it
    assert_eq!(lacking(&c), [(Some(lost), "Began"), (Some(lost), "Closed")]);
}

#[test]
fn a_later_call_is_held_against_the_entry_it_meant() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = three_runs(root.path());
    let store = open(&path);
    marker(&store, "lost");
    store.close().expect("close");
    let is_lost = |c: &CallOwned| matches!(c, CallOwned::PutItem(i) if i.payload.value == b"lost");
    // the marker made then takes the ordinal the lost one had, and is the one deleted
    unseen(&path, is_lost, |s| {
        let made = marker(s, "made after");
        let kept = marker(s, "kept");
        s.project().call(CallOwned::DeleteItem(DeleteItem { id: made })).expect("delete");
        kept
    });
    let c = checked(&path);
    assert_eq!(lacking(&c), [(None, "PutItem")]);
    assert!(c.conflicts.is_empty(), "{:?}", c.conflicts);
    assert_eq!(c.verdict(), Verdict::Damaged { calls: 1, repairable: true });
}

#[test]
fn a_project_whose_first_pieces_are_gone_is_not_said_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let folder = root.path().join("pieces");
    let pieces = StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..options().project });
    let store = Store::open(&folder, pieces.clone()).expect("open");
    for n in 0..3 {
        run(&store, n);
        store.project().cut().expect("cut");
    }
    assert_eq!(check(&folder, &pieces).expect("checked").verdict(), Verdict::Whole);
    assert_eq!(store.project().trim(2).expect("trim").removed, 2);
    store.close().expect("close");
    let c = check(&folder, &pieces).expect("checked");
    assert_eq!(c.verdict(), Verdict::Undecidable);
    assert_eq!(c.undecided, [Undecided::FirstPiecesGone]);
}

/// Projects of about 1024 runs, made over several sessions, one of them dropped: the entries and the state count the
/// same runs.
#[test]
fn a_thousand_runs_are_all_in_the_state() {
    for runs in [1023, 1024, 1025, 1500] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        for session in 0..3 {
            let store = open(&path);
            for n in (0..runs).filter(|n| n * 3 / runs == session) {
                let mut w = store.begin_run(&common::run_record(n), RunOptions::deterministic()).expect("begin");
                w.close(CloseAs::Closed).expect("close");
            }
            if session == 1 {
                drop(store);
            } else {
                store.close().expect("close");
            }
        }
        let c = checked(&path);
        assert_eq!((c.runs, c.runs_when_opened), (runs, runs));
        assert_eq!(c.verdict(), Verdict::Whole, "{runs} runs");
    }
}

/// An open reads the calls again that a state written after the file's last cut lacks, and writes them with its own:
/// the project is whole then. Where an item took a lacking one's id, only the later of the two is left.
#[test]
fn a_state_made_whole_by_a_later_open_is_whole() {
    let left = |lost: &[&str]| {
        let root = tempfile::tempdir().expect("scratch");
        let (path, _) = three_runs(root.path());
        let store = open(&path);
        for text in lost {
            marker(&store, text);
        }
        store.close().expect("close");
        let is_lost = |c: &CallOwned| matches!(c, CallOwned::PutItem(i) if i.payload.value == lost[0].as_bytes());
        unseen(&path, is_lost, |s| {
            let gone = marker(s, "made after");
            marker(s, "kept");
            s.project().call(CallOwned::DeleteItem(DeleteItem { id: gone })).expect("delete");
        });
        let c = checked(&path);
        assert_eq!(c.verdict(), Verdict::Damaged { calls: lost.len() as u64, repairable: true }, "{c:#?}");
        let s = open(&path);
        marker(&s, "later");
        s.close().expect("close");
        checked(&path)
    };
    let c = left(&["lost"]);
    assert_eq!(c.verdict(), Verdict::Whole, "{c:#?}");
    let c = left(&["lost", "id taken again"]);
    assert_eq!(c.verdict(), Verdict::Damaged { calls: 0, repairable: true }, "{c:#?}");
}

/// A run deleted while its put was lacking: the full state refuses the delete, and the check leaves it to a person.
#[test]
fn a_call_the_full_state_refuses_is_a_conflict() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, puts) = three_runs(root.path());
    let run = puts[2].run;
    unseen(&path, is_put_of(run), |s| {
        s.project().call(CallOwned::DeleteRun(RunOnly { run })).expect("delete");
        s.cut().expect("cut");
    });
    let c = checked(&path);
    assert_eq!(lacking(&c), [(Some(run), "Put")]);
    let conflicts: Vec<_> = c.conflicts.iter().map(|c| (c.call.call.as_str(), c.why.as_str())).collect();
    assert_eq!(conflicts, [("DeleteRun", "the project refuses it: Shown")]);
    assert_eq!(c.undecided, [], "no call is said to be gone");
}
