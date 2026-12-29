use super::*;

use eventfull_core::SetMirrorOwned;

fn options() -> ProjectOptions {
    ProjectOptions::deterministic()
}

/// A project call that needs no run: a mirror of the whole file.
fn marker(label: &str) -> CallOwned {
    CallOwned::SetMirror(SetMirrorOwned { path: label.to_owned(), tracks: None })
}

#[test]
fn a_new_project_reopens_with_its_entries() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    let id = p.id();
    p.call(marker("a")).expect("a marker");
    let state = p.state();
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened");
    assert_eq!(p.id(), id, "the project's id is its file's owner");
    assert_eq!(p.state(), state, "the entries read back give the same state");
    p.call(marker("b")).expect("another marker");
    let state = p.state();
    p.close().expect("closed again");

    let p = ProjectFile::open(&path, options()).expect("opened again");
    assert_eq!(p.state(), state, "both sessions' entries are read back");
    p.close().expect("closed");
}

#[test]
fn an_open_that_makes_no_call_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    ProjectFile::create(&path, options()).expect("created").close().expect("closed");
    let before = std::fs::read(&path).expect("the file");
    ProjectFile::open(&path, options()).expect("opened").close().expect("closed");
    assert_eq!(std::fs::read(&path).expect("the file"), before, "nothing written");
}

#[test]
fn a_second_writer_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    assert!(ProjectFile::open(&path, options()).is_err(), "the file is held by its first writer");
    p.close().expect("closed");
    ProjectFile::open(&path, options()).expect("free again").close().expect("closed");
}

#[test]
fn a_refused_call_writes_nothing() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    let undo = CallOwned::Undo(eventfull_core::Undo {
        of: EntryRef::Project(eventfull_core::ProjectRef { project: p.id(), ordinal: 99 }),
    });
    let state = p.state();
    assert!(p.call(undo).is_err(), "nothing to undo");
    assert_eq!(p.state(), state);
    p.close().expect("closed");
}

#[test]
fn run_calls_go_on_each_runs_facts_track_and_replay_in_file_order() {
    use eventfull_core::{RunId, RunOnly, TracksOwned};
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let a = RunId { record: [0xa; 16], nonce: 1 };
    let b = RunId { record: [0xb; 16], nonce: 2 };
    let began = |run| CallOwned::Began(TracksOwned { run, tracks: Vec::new() });
    let p = ProjectFile::create(&path, options()).expect("created");
    p.call(began(a)).expect("a began");
    p.call(began(b)).expect("b began");
    p.call(CallOwned::Closed(RunOnly { run: a })).expect("a closed");
    p.call(CallOwned::Closed(RunOnly { run: b })).expect("b closed");
    p.call(CallOwned::DeleteRun(RunOnly { run: a })).expect("a hidden");
    p.call(marker("m")).expect("a project call between");
    p.call(CallOwned::RestoreRun(RunOnly { run: a })).expect("a back");
    p.call(CallOwned::DeleteRun(RunOnly { run: b })).expect("b hidden");
    let state = p.state();
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened");
    assert_eq!(p.state(), state, "entries of three tracks replay in the order written");
    p.call(CallOwned::RestoreRun(RunOnly { run: b })).expect("b's facts track numbered as before");
    let state = p.state();
    p.close().expect("closed");
    assert_eq!(ProjectFile::open(&path, options()).expect("opened").state(), state);
}

/// Flip one byte of the file at `path`, `back` bytes before `end`.
fn flip(path: &Path, end: u64, back: u64) {
    let mut bytes = std::fs::read(path).expect("the file");
    let at = usize::try_from(end - back).expect("small");
    *bytes.get_mut(at).expect("in the file") ^= 0x01;
    std::fs::write(path, &bytes).expect("written back");
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path).expect("the file").len()
}

/// A project at `path` of markers "a", "b" and "c", a run begun before "c" and closed after it: a block of the file is
/// damaged where the run began. Every other session goes on in the same piece. `slots` damages every slot from there
/// on too.
fn damaged_where_a_run_began(path: &Path, slots: bool) {
    use eventfull_core::{RunId, RunOnly, TracksOwned};
    let a = RunId { record: [0xa; 16], nonce: 1 };
    let p = ProjectFile::create(path, options()).expect("created");
    p.call(marker("a")).expect("a");
    p.close().expect("closed");
    let p = ProjectFile::open(path, options()).expect("opened");
    p.call(marker("b")).expect("b");
    let before = len(path);
    p.call(CallOwned::Began(TracksOwned { run: a, tracks: Vec::new() })).expect("began");
    p.call(marker("c")).expect("c");
    p.call(CallOwned::Closed(RunOnly { run: a })).expect("closed");
    p.close().expect("closed");
    // the entry's block is the first chunk the call wrote: after its track's definition, before the slots it changed
    let bytes = std::fs::read(path).expect("the file");
    let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("a piece");
    let entries = t.entries(0).expect("entries");
    let chunks = entries.iter().filter(|e| e.offset >= before && !e.repeat);
    let began = chunks.min_by_key(|e| e.offset).expect("the entry's block").offset;
    // after it, the blocks an index repeats are the slots of each call
    let hit = |e: &&ww_tape::index::IndexEntry| e.offset == began || (slots && e.offset > began && e.repeat);
    let ends: std::collections::BTreeSet<u64> = entries.iter().filter(hit).map(|e| e.offset + u64::from(e.len)).collect();
    for end in ends {
        flip(path, end, 4);
    }
}

fn mirrors(p: &ProjectFile) -> Vec<String> {
    p.state().mirrors.keys().cloned().collect()
}

/// Open the project at `path` to read: what it says is lost and the state it shows are those an open to write starts
/// from, and nothing is written.
fn read_as_written(path: &Path) -> (crate::Store, std::sync::Arc<EntriesLost>) {
    let bytes = std::fs::read(path).expect("the file");
    let r = crate::Store::open_read(path, crate::StoreOptions::deterministic(), crate::Follow::OnRefresh).expect("opened to read");
    let lost = reads_as_written(&r, path);
    assert_eq!(std::fs::read(path).expect("the file"), bytes, "an open to read writes nothing");
    (r, lost)
}

/// `r`, open to read, says what an open to write a copy of the file at `path` says, and shows the state it starts from:
/// before it recovers the runs left open.
fn reads_as_written(r: &crate::Store, path: &Path) -> std::sync::Arc<EntriesLost> {
    let copy = path.with_extension("copy.wwt");
    std::fs::copy(path, &copy).expect("copied");
    let w = ProjectFile::open(&copy, options()).expect("opened to write");
    assert_eq!(r.project().lost(), w.lost());
    assert_eq!(r.project().state(), ProjectFile::read_state(path).expect("read"));
    w.lost()
}

/// An entry that doesn't read is said, and what it did stays in the state: the slots its writer put beside it have it.
/// Writing on, a cut and a close keep it there.
#[test]
fn a_damaged_entry_is_said_and_the_slots_keep_what_it_did() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    damaged_where_a_run_began(&path, false);
    assert!(read_as_written(&path).1.from_slots);

    let p = ProjectFile::open(&path, options()).expect("damage never fails the open");
    let lost = p.lost();
    assert_eq!(lost.damage.len(), 1, "{lost:?}");
    let [missing] = &lost.missing[..] else {
        panic!("one place is missing: {lost:?}")
    };
    assert_eq!(missing.end - missing.start, 1, "{lost:?}");
    assert!(lost.from_slots, "{lost:?}");
    assert_eq!(mirrors(&p), ["a", "b", "c"]);
    let runs = p.state().runs;
    assert!(runs.values().all(|r| r.is_closed()) && runs.len() == 1, "the run is held, closed: {runs:?}");
    p.call(marker("d")).expect("d");
    p.cut().expect("cut");
    p.call(marker("e")).expect("e");
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened again");
    assert_eq!(mirrors(&p), ["a", "b", "c", "d", "e"], "a new entry reads back");
    assert_eq!(p.state().runs, runs, "the run stays");
    p.close().expect("closed");
}

#[test]
fn a_damaged_entry_with_no_slots_costs_only_itself_and_the_calls_that_need_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    damaged_where_a_run_began(&path, true);
    assert!(!read_as_written(&path).1.from_slots);

    let p = ProjectFile::open(&path, options()).expect("damage never fails the open");
    assert_eq!(mirrors(&p), ["a", "b", "c"], "entries after the damage are read");
    let state = p.state();
    assert!(state.runs.is_empty(), "the run's start was lost: {state:?}");
    let lost = p.lost();
    assert_eq!(lost.missing.len(), 1, "{lost:?}");
    assert!(!lost.from_slots, "{lost:?}");
    assert!(
        matches!(lost.refused[..], [(_, LostEntry::Refused(_))]),
        "the close of a run whose start was lost: {lost:?}"
    );
    p.call(marker("d")).expect("d");
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened again");
    assert_eq!(mirrors(&p), ["a", "b", "c", "d"], "a new entry reads back");
    p.close().expect("closed");
}

/// A project whose entries are whole opens to read with nothing lost, also while its writer writes a block or after
/// one crashed in it.
#[test]
fn a_whole_project_opens_to_read_with_nothing_lost() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    p.call(marker("a")).expect("a");
    p.cut().expect("cut");
    p.call(marker("b")).expect("b");
    let whole = len(&path);
    p.call(marker("c")).expect("c");
    drop(p);
    assert!(read_as_written(&path).1.is_empty());
    let bytes = std::fs::read(&path).expect("the file");
    let torn = bytes.get(..usize::try_from(whole).expect("small") + 40).expect("in the file");
    std::fs::write(&path, torn).expect("written");
    assert!(read_as_written(&path).1.is_empty(), "a torn block is no loss");
}

/// A follower that meets the lack of an entry at a later refresh says so then, raises a change of the project, and
/// shows the state the slots keep; with the entry the newest in the file too, where only the slots after it tell. With
/// the slots gone as well it goes on without what the entry did.
#[test]
fn a_follower_says_an_entry_lost_after_its_open() {
    use eventfull_core::{RunId, RunOnly, TracksOwned};
    let a = RunId { record: [0xa; 16], nonce: 1 };
    for (more, slots) in [(false, true), (true, true), (true, false)] {
        let dir = tempfile::tempdir().expect("a folder");
        let made = dir.path().join("made.wwt");
        let p = ProjectFile::create(&made, options()).expect("created");
        p.call(marker("a")).expect("a");
        let opened = std::fs::read(&made).expect("the file");
        p.call(CallOwned::Began(TracksOwned { run: a, tracks: Vec::new() })).expect("began");
        if more {
            p.call(marker("b")).expect("b");
            p.call(CallOwned::Closed(RunOnly { run: a })).expect("closed");
        }
        drop(p);
        let bytes = std::fs::read(&made).expect("the file");
        // the began's block: the first after what the reader opened with that holds no definitions
        let mut at = opened.len();
        let block = loop {
            let b = ww_tape::Block::read(bytes.get(at..).expect("in the file")).expect("a whole block");
            let mut buf = Vec::new();
            if b.kind == ww_tape::BlockKind::Records
                && let Ok(records) = b.decode(&mut buf)
                && records.records().flatten().any(|r| r.track != ww_tape::RecordTrack::Definitions)
            {
                break at..at + b.len();
            }
            at += b.len();
        };
        let mut lacking = bytes.get(..block.start).expect("before").to_vec();
        let mut at = block.end;
        while at < bytes.len() {
            let b = ww_tape::Block::read(bytes.get(at..).expect("in the file")).expect("a whole block");
            if slots || b.kind != ww_tape::BlockKind::KeyedPuts {
                lacking.extend_from_slice(b.bytes());
            }
            at += b.len();
        }

        let path = dir.path().join("p.wwt");
        std::fs::write(&path, &opened).expect("written");
        let (r, lost) = read_as_written(&path);
        assert!(lost.is_empty(), "{lost:?}");
        let shown = r.project().version();
        std::fs::write(&path, &lacking).expect("written on");
        assert!(r.refresh().expect("refreshed"), "the loss is a change");
        assert!(r.project().version() > shown, "a change of the project is raised");
        let lost = reads_as_written(&r, &path);
        assert_eq!(lost.missing.len(), 1, "{more} {slots}: {lost:?}");
        assert_eq!(lost.from_slots, slots, "{more}: {lost:?}");
        assert_eq!(r.project().state().runs.contains_key(&a), slots, "{more}: {lost:?}");
        assert!(!r.refresh().expect("refreshed"), "said once");
    }
}

#[test]
fn a_file_torn_before_its_first_entry_opens_as_a_new_project() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    let id = p.id();
    p.close().expect("closed");
    let bytes = std::fs::read(&path).expect("the file");
    let head = ww_tape::block_len(&bytes).expect("a head block");
    std::fs::write(&path, bytes.get(..head + 7).expect("past the head")).expect("torn");

    let p = ProjectFile::open(&path, options()).expect("the head names the project");
    assert_eq!(p.id(), id);
    p.call(marker("a")).expect("a call");
    let state = p.state();
    p.close().expect("closed");
    assert_eq!(ProjectFile::open(&path, options()).expect("opened again").state(), state);

    std::fs::write(&path, bytes.get(..head - 1).expect("inside the head")).expect("torn in its head");
    assert!(
        matches!(ProjectFile::open(&path, options()), Err(StoreError::Refused(Refused::NotAProject))),
        "a file torn inside its head names no project"
    );
}

/// A typed item with value `value`, as a run's describe items are.
fn item(value: &[u8]) -> ww_tape::TypedItem<'_> {
    ww_tape::TypedItem {
        ty: eventfull_core::type_ref("RunRecord"),
        value: shrink_wrap::prelude::RefVec::new_bytes(value),
    }
}

/// The mux full of ended runs' items lets the one ended first go for a new one, never an item a run being written
/// shares with an ended run; full of items of runs being written, it refuses one more.
#[test]
fn ended_runs_items_make_room_for_new_ones_and_live_ones_stay() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = ProjectFile::create(&dir.path().join("p.wwt"), options()).expect("created");
    let mux = p.inner.mux().expect("open to write");
    let mut held = p.inner.held_items();
    let owner = |n: usize| ww_tape::OwnerId([u8::try_from(n % 251).expect("below 251") + 1; 32]);

    let shared = held.put(&mux, &item(b"shared"), owner(0)).expect("a live run's");
    held.put(&mux, &item(b"shared"), owner(1)).expect("an equal one of a run that ends");
    held.run_ended([shared].into_iter());
    let ended: Vec<_> = (0..2 * ww_tape_mux::HELD_ITEMS_MAX)
        .map(|n| {
            let hash = held.put(&mux, &item(&n.to_le_bytes()), owner(n)).expect("room for a new run's");
            held.run_ended([hash].into_iter());
            hash
        })
        .collect();
    let (Some(&first), Some(&last)) = (ended.first(), ended.last()) else {
        panic!("runs ended")
    };
    assert!(!mux.release_item(first).expect("asked"), "the run ended first is let go");
    assert!(mux.release_item(last).expect("asked"), "the run ended last is still held");
    assert!(mux.release_item(shared).expect("asked"), "a live run's item is held through it all");

    let refused = (0..2 * ww_tape_mux::HELD_ITEMS_MAX)
        .find_map(|n| held.put(&mux, &item(&[&b"live"[..], &n.to_le_bytes()].concat()), owner(n)).err());
    assert!(
        matches!(
            refused,
            Some(StoreError::Mux(ww_tape_mux::MuxError::Call(ww_tape_mux::CallError::HeldItems { .. })))
        ),
        "{refused:?}"
    );
}

/// The puts of the project's slots in the file at `path`, those a cut carries too.
fn slot_puts(path: &Path) -> usize {
    let bytes = std::fs::read(path).expect("the file");
    let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("pieces");
    let of_piece = |i| t.entries(i).expect("entries").iter().filter(|e| e.kind == ww_tape::BlockKind::KeyedPuts).count();
    (0..t.pieces().len()).map(of_piece).sum()
}

/// A project at `path`, compacted, of a removed run, a mirror set and one set and ended `times` times each, in two
/// pieces.
fn compacted(path: &Path, times: usize) -> ProjectFile {
    use eventfull_core::{EndMirrorOwned, RunId, RunOnly, TracksOwned};
    let a = RunId { record: [0xa; 16], nonce: 1 };
    let p = ProjectFile::create(path, options()).expect("created");
    p.call(CallOwned::Began(TracksOwned { run: a, tracks: Vec::new() })).expect("began");
    p.call(CallOwned::Closed(RunOnly { run: a })).expect("closed");
    for piece in 0..2 {
        for _ in 0..times {
            p.call(marker("kept")).expect("set");
            p.call(marker("ended")).expect("set");
            p.call(CallOwned::EndMirror(EndMirrorOwned { path: "ended".to_owned() })).expect("ended");
        }
        if piece == 0 {
            p.cut().expect("cut");
        }
    }
    p.call(CallOwned::DeleteRun(RunOnly { run: a })).expect("hidden");
    p.inner
        .compact(
            &super::runs_to_remove::Which::Hidden,
            (crate::check::UnsureState::Refuse, crate::check::LostItemsRule::Refuse),
            |_| Ok(Vec::new()),
        )
        .expect("compacted");
    p
}

/// The slots of the project at `path` alone are `state`, after every entry.
fn assert_slots_are(path: &Path, state: &eventfull_core::ProjectState) {
    let r = super::entries_through(&crate::files::FileSystem::shared(), path).expect("reads");
    let end = state::end(&r, file_project(path).expect("id")).expect("slots read").expect("whole slots");
    assert_eq!(end.model.state, *state, "the slots alone are the state");
    assert_eq!(end.applied, r.entry_order().len() as u64, "after every entry");
}

/// A compacted file holds each slot of the project's state once a piece, whatever the number of changes behind it
/// (CORE-212), and the slots are the state still: an open starts from them, and a call goes on.
#[test]
fn a_compact_keeps_the_newest_put_of_each_slot() {
    let dir = tempfile::tempdir().expect("a folder");
    let few = dir.path().join("few.wwt");
    // an unchanged value is written again only once a copy is due, so both files are long enough to hold one
    compacted(&few, 40).close().expect("closed");
    let path = dir.path().join("many.wwt");
    let p = compacted(&path, 160);
    let state = p.state();
    p.close().expect("closed");
    assert_eq!(slot_puts(&path), slot_puts(&few), "as many puts after 960 changes as after 240");

    let short = dir.path().join("short.wwt");
    let p = compacted(&short, 2);
    let state_of_short = p.state();
    p.close().expect("closed");
    assert_slots_are(&short, &state_of_short);
    assert_slots_are(&path, &state);
    // every piece read: an opening passes over the first
    let r = super::entries_through(&crate::files::FileSystem::shared(), &path).expect("reads");
    let start = state::start(&r, file_project(&path).expect("id"))
        .expect("slots read")
        .expect("whole slots at the cut");
    assert!(start.order > 0, "the second piece starts from the slots before it");
    drop(r);

    let before = std::fs::read(&path).expect("the file");
    let p = ProjectFile::open(&path, options()).expect("opened");
    assert_eq!(p.state(), state);
    assert!(p.lost().is_empty(), "{:?}", p.lost());
    p.close().expect("closed");
    assert_eq!(std::fs::read(&path).expect("the file"), before, "no slot was behind");
    let p = ProjectFile::open(&path, options()).expect("opened");
    p.call(marker("after")).expect("a call goes on");
    p.close().expect("closed");
    assert_eq!(mirrors(&ProjectFile::open(&path, options()).expect("opened")), ["after", "kept"]);
}

/// Write entries that keep `clocks`, one entry for each part of `each`, as a hostile writer would: nothing checks them.
fn write_unchecked(p: &ProjectFile, clocks: &[eventfull_core::KeptClock], each: usize) {
    let inner = &p.inner;
    let mux = inner.mux().expect("a mux");
    let mut w = inner.lock();
    for clocks in clocks.chunks(each) {
        let place = w.model.next_place();
        let call = marker("m");
        let actor = inner.options.actor;
        let (at, inverse) = w.model.apply_keeping(Tick(1), actor, &call, clocks).expect("applied");
        let entry = EntryOwned {
            wall: Tick(1),
            actor,
            open: inner.open,
            call,
            inverse,
            place: Some(place),
            clocks: clocks.to_vec(),
        };
        inner.write_entry(&mux, &mut w, at, &entry).expect("written");
    }
}

/// Write `call` as builds before CORE-239 and CORE-243 did.
fn write_as_older(p: &ProjectFile, call: CallOwned) -> EntryRef {
    let inner = &p.inner;
    let mux = inner.mux().expect("a mux");
    let mut w = inner.lock();
    let place = w.model.next_place();
    let mut entry = EntryOwned {
        wall: Tick(1),
        actor: inner.options.actor,
        open: inner.open,
        call,
        inverse: Vec::new(),
        place: Some(place),
        clocks: Vec::new(),
    };
    let (at, inverse) = w.model.apply_as_older_builds(Tick(1), &entry).expect("applied");
    entry.inverse = inverse;
    inner.write_entry(&mux, &mut w, at, &entry).expect("written");
    let w = &mut *w;
    if let Some(slots) = w.slots.as_mut() {
        slots.after_entry(&w.model, at, place);
    }
    at
}

/// A project an older build wrote, where a cut undone, redone and undone again stayed cut: it opens with the cut gone, a
/// check names the cuts as made by an older build and not as damage, and a rewrite is taken.
#[test]
fn a_cut_an_older_build_left_is_no_damage() {
    use eventfull_core::{CutOwned, Reach, Redo, SlotKey, Stretch, TrackId, TracksOwned, Undo};
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let run = RunId { record: [0xa; 16], nonce: 1 };
    let stretch = Stretch {
        track: TrackId(5),
        reach: Reach { start: Tick(0), end: None },
        frontier: None,
    };
    let p = ProjectFile::create(&path, options()).expect("created");
    p.call(CallOwned::Began(TracksOwned { run, tracks: vec![TrackId(5)] })).expect("began");
    let cut = CallOwned::Cut(CutOwned { run, stretches: vec![stretch], why: None });
    let of = p.call(cut).expect("cut");
    let undo = write_as_older(&p, CallOwned::Undo(Undo { of }));
    let redo = write_as_older(&p, CallOwned::Redo(Redo { of: undo }));
    write_as_older(&p, CallOwned::Undo(Undo { of }));
    let is_cut = |p: &ProjectFile| p.state().removed(run, TrackId(5), Tick(1), 0).is_some();
    assert!(is_cut(&p), "the older build left the cut its redo made");
    p.close().expect("closed");

    let checked = crate::check::check(&path, &crate::StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), crate::check::Verdict::Whole, "{checked:?}");
    assert!(checked.differs.is_empty(), "{checked:?}");
    let EntryRef::Fact(redone) = redo else {
        panic!("a redo of a cut goes on its run's facts track")
    };
    let named = checked.made_by_older.iter().find(|d| d.object == SlotKey::Cut(redone));
    assert!(named.is_some_and(|d| d.in_file && !d.when_opened), "{checked:?}");

    let p = ProjectFile::open(&path, options()).expect("opened");
    assert!(p.lost().is_empty(), "{:?}", p.lost());
    assert!(!is_cut(&p), "undone, as the entries say");
    p.inner
        .compact(
            &super::runs_to_remove::Which::Hidden,
            (crate::check::UnsureState::Refuse, crate::check::LostItemsRule::Refuse),
            |_| Ok(Vec::new()),
        )
        .expect("compacted");
    p.close().expect("closed");
    let checked = crate::check::check(&path, &crate::StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), crate::check::Verdict::Whole, "{checked:?}");
}

fn kept_clock(run: u64, key: u64, exponent: i8) -> eventfull_core::KeptClock {
    eventfull_core::KeptClock {
        run: eventfull_core::RunId { record: [0xa; 16], nonce: run },
        key: eventfull_time::ClockKey(key),
        rate: eventfull_time::Rate::new(ww_tape::Magnitude::pow10(exponent)),
        origin: eventfull_time::ClockOrigin::Boot,
        by_module: false,
        places: false,
    }
}

/// A file from elsewhere keeps more clocks of a run than fit: it opens with the first ones and says how many it left, to
/// write and to read, and takes calls on.
#[test]
fn a_file_with_too_many_kept_clocks_opens_and_says_so() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let max = eventfull_core::KEPT_CLOCKS_MAX as u64;
    let clocks: Vec<_> = (0..max + 9).map(|key| kept_clock(1, key, 9)).collect();
    let p = ProjectFile::create(&path, options()).expect("created");
    p.call(marker("a")).expect("a");
    write_unchecked(&p, &clocks, 1000);
    p.call(marker("b")).expect("b");
    p.close().expect("closed");

    let (r, lost) = read_as_written(&path);
    assert_eq!((lost.kept_clocks, lost.refused.len(), lost.missing.len()), (9, 0, 0), "{lost:?}");
    assert!(!lost.is_empty(), "it is told");
    let of = |key: u64| {
        r.clock_names().resolve(eventfull_core::ClockRef {
            key: eventfull_time::ClockKey(key),
            run: Some(kept_clock(1, key, 9).run),
        })
    };
    assert!(of(0).is_some() && of(max - 1).is_some(), "the first are known");
    assert_eq!(of(max), None, "one past the limit is on no clock known");
    drop(r);

    let p = ProjectFile::open(&path, options()).expect("opened to write");
    assert_eq!(mirrors(&p), ["a", "b", "m"]);
    p.call(marker("c")).expect("c");
    p.close().expect("closed");
    assert_eq!(mirrors(&ProjectFile::open(&path, options()).expect("opened again")), ["a", "b", "c", "m"]);
}

/// While the file a compact left is read again, a store open to read shows the paths of its last whole refresh.
#[test]
fn a_store_open_to_read_shows_its_paths_while_the_file_is_read_again() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let value = eventfull_core::PathValueOwned {
        content: eventfull_core::PathContentOwned::Typed(eventfull_core::TypedItemOwned {
            ty: eventfull_core::type_ref_owned("Marker"),
            value: vec![1],
        }),
        runs: Vec::new(),
        blobs: Vec::new(),
    };
    let put = eventfull_core::PutPathOwned { path: "data/a".into(), value: value.clone(), moved_from: None };
    let w = crate::Store::open(&path, crate::StoreOptions::deterministic()).expect("opened");
    w.edit_paths(vec![eventfull_core::PathEditOwned::Put(put)]).expect("put");
    w.close().expect("closed");
    let r = crate::Store::open_read(&path, crate::StoreOptions::deterministic(), crate::Follow::OnRefresh).expect("opened to read");
    // what the follower does before it takes the entries of the new file
    let inner = r.project().inner();
    inner.seed_followed(ProjectModel::new(inner.project_id()));
    assert_eq!(r.path_value("data/a"), Some(value));
    assert_eq!(r.paths_below("data", None, exact_units::Count::new(9)).paths, ["data/a"]);
}
