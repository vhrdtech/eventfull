//! Project files with entries and slots of another writer of paths and blobs (CORE-236, CORE-237): each file is made whole by a real
//! writer, then a second one adds what no writer of this crate would. An open of such a file ends, in bounded memory, with
//! everything else in it readable, and a later edit stands.

use std::path::{Path, PathBuf};

use eventfull_core::{
    Actor, ActorId, BlobRef, CallOwned, ContentHash, EditPathsOwned, EntryMark, EntryOwned, EntryRef, HeadSlot, OpenId, PathKey,
    PathValueOwned, PathVersionKey, PathVersionSlotOwned, ProjectId, ProjectRef, Redo, SLOT_PATH, SlotKey, SlotOwned, StoredBlob, Undo,
};
use eventfull_store::project::{ENTRY_CLOCK, ENTRY_PATH, PROJECT_TRACK};
use eventfull_store::{ProjectFile, Store};
use eventfull_time::Tick;
use exact_units::Count;
use shrink_wrap::prelude::*;
use ww_tape::body::{BodyCodec, code_body, coded_len_max};
use ww_tape::{
    BlockId, BlockKind, BlockWriter, ChainOptions, ClockNum, ClockOrigin, ClockSpec, ClockTime, EventsDef, Items, Magnitude, PieceTapes,
    Segment, SessionTag, TrackKind, TrackNum, TrackRepeat, TrackSpec, TypeRef,
};
use ww_tape_fs::FilePieces;
use ww_tape_mux::{MuxOptions, StateHandle, TapeMux};

use crate::alloc;
use crate::common::project_path;
use crate::common_paths::{open, put, read, stored, value};

const SCRIPT: &str = "scripts/start";
const OTHER: &str = "files/other";
/// The value a foreign slot holds.
const FOREIGN: u8 = 66;
/// Memory an open may take for each byte of the file: an entry is held as read, with what undoes it, and as state.
const HELD_PER_BYTE_MAX: u64 = 16;
/// Bytes of the longest typed value.
const VALUE_BYTES: usize = eventfull_core::PATH_VALUE_BYTES_MAX;

/// A second writer of the project file at a path, which checks nothing.
pub(crate) struct OtherWriter {
    mux: TapeMux<FilePieces>,
    id: ProjectId,
    clock: ClockNum,
    entries: TrackNum,
    slots: StateHandle<FilePieces>,
}

fn track(name: &'static str, clock: ClockNum, items: TypeRef<'static>, repeat: TrackRepeat) -> TrackSpec<'static> {
    TrackSpec {
        key: ww_tape::track_key(ww_tape::api_root_id("eventfull_store"), &[Segment::Name(name)]),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::ShrinkWrap(items),
        label: name,
        repeat,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

impl OtherWriter {
    pub(crate) fn of(path: &Path) -> Self {
        let id = ProjectFile::read_id(path).expect("its id");
        let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
        let (mux, _) = TapeMux::resume(FilePieces::file(path), id.to_tape(), 0, options, MuxOptions::default()).expect("resumes");
        let root = ww_tape::api_root_id("eventfull_store");
        let clock = |label: &'static str, exponent: i8, origin| ClockSpec {
            key: ww_tape::clock_key(root, &[Segment::Name(label)], 1),
            rate: Magnitude::pow10(exponent).into(),
            resolution: Magnitude::pow10(-exponent).into(),
            origin,
            label,
            owner: [0; 32],
        };
        let wall = mux.define_clock(clock(ENTRY_CLOCK, 9, ClockOrigin::UnixEpoch)).expect("the wall clock");
        let entry = TypeRef {
            wire: Some(eventfull_core::VERSION),
            ..eventfull_core::type_ref(ENTRY_PATH)
        };
        let entries = mux.define_track(track(PROJECT_TRACK, wall, entry, TrackRepeat::Stream)).expect("the entries");
        let place = mux.define_clock(clock("place", 0, ClockOrigin::Free)).expect("the place clock");
        let slot = eventfull_core::type_ref(SLOT_PATH);
        let state = mux.define_track(track("state", place, slot, TrackRepeat::KEYED)).expect("the slots");
        let slots = mux.state(state).expect("a handle");
        Self { mux, id, clock: wall, entries, slots }
    }

    /// An entry of `call` that states `place`, with nothing said to undo it.
    fn entry(call: CallOwned, place: Option<u64>) -> EntryOwned {
        EntryOwned {
            wall: Tick(1),
            actor: Actor { id: ActorId(1), session: 1 },
            open: OpenId(1),
            call,
            inverse: Vec::new(),
            place,
            clocks: Vec::new(),
        }
    }

    /// The block of the project's next record, `item`.
    fn block(&self, item: &[u8]) -> Vec<u8> {
        let mut buf = vec![0; item.len() + 256];
        let mut b =
            BlockWriter::new(&mut buf, BlockKind::Records, BlockId::new(SessionTag::from_u32(0), 0), &[self.clock]).expect("a block");
        b.push(self.entries, ClockTime::new(self.clock, 1), &[item]).expect("the record");
        let len = b.finish();
        buf.truncate(len);
        buf
    }

    fn write(&self, call: CallOwned, place: Option<u64>) {
        let item = Self::entry(call, place).to_ww_bytes_owned().expect("encoded");
        self.mux.records().send(self.block(&item)).expect("sent");
    }

    /// The same, its block coded.
    fn write_coded(&self, call: CallOwned) {
        let block = self.block(&Self::entry(call, None).to_ww_bytes_owned().expect("encoded"));
        let mut out = vec![0; coded_len_max(block.len())];
        let len = code_body(&block, BodyCodec::LZ4, &mut out).expect("coded");
        out.truncate(len);
        self.mux.records().send(out).expect("sent");
    }

    pub(crate) fn slot(&self, place: u64, key: SlotKey, value: &SlotOwned) {
        let (key, value) = (key.to_ww_bytes_owned().expect("a key"), value.to_ww_bytes_owned().expect("a value"));
        self.slots.put_key(i64::try_from(place).expect("a place"), &key, &value).expect("put");
    }

    /// The entry of the project at `ordinal`.
    fn at(&self, ordinal: u64) -> EntryRef {
        EntryRef::Project(ProjectRef { project: self.id, ordinal })
    }

    /// The slot of the version of `path` that the entry at `ordinal` made, as if applied at `place`.
    fn version(&self, last: u64, path: &str, (ordinal, place): (u64, u64), moved_from: Option<&str>) {
        let at = self.at(ordinal);
        let by = EntryMark { at, actor: ActorId(1), wall: Tick(1), place, in_force: true };
        let slot = PathVersionSlotOwned {
            path: path.into(),
            by,
            value: Some(value(FOREIGN)),
            moved_from: moved_from.map(Into::into),
        };
        self.slot(
            last,
            SlotKey::PathVersion(PathVersionKey { path: PathKey::of(path), by: at }),
            &SlotOwned::PathVersion(slot),
        );
    }

    /// Start the next piece, which carries the slots, with an entry in it: the next open starts from the slots.
    pub(crate) fn cut(self, last: u64) {
        self.cut_after(last);
        self.close();
    }

    /// [Self::cut_after] and the head slot after it.
    fn cut_with_head(self, last: u64) {
        self.cut_after(last);
        self.close_with_head(last);
    }

    /// A cut as the next entry after place `last`.
    fn cut_after(&self, last: u64) {
        self.slots.flush().expect("flushed");
        self.mux.cut().expect("cut");
        let cut = CallOwned::PieceCut(eventfull_core::PieceCutOwned { label: None });
        self.write(cut, Some(last + 1));
    }

    /// The head slot after that cut.
    fn close_with_head(self, last: u64) {
        let head = HeadSlot { applied: last + 2, next: last + 2, base: None };
        self.slot(last + 1, SlotKey::Head, &SlotOwned::Head(head));
        self.close();
    }

    pub(crate) fn close(self) {
        drop(self.slots);
        self.mux.close().expect("closes");
    }
}

/// The ordinal of a project entry, its place too in a project without runs.
fn ordinal(at: EntryRef) -> u64 {
    let EntryRef::Project(p) = at else {
        panic!("an entry of the project: {at:?}")
    };
    p.ordinal
}

/// A closed project with [SCRIPT] and [OTHER], and the ordinal of the entry that put them, its last.
fn project(root: &Path) -> (PathBuf, u64) {
    let path = project_path(root);
    let store = open(&path);
    let last = store.edit_paths(vec![put(SCRIPT, value(1)), put(OTHER, value(2))]).expect("put");
    store.close().expect("closes");
    (path, ordinal(last))
}

/// [SCRIPT] set to `n` in the project at `path` is so after the next piece starts and in the next open.
fn assert_edit_stands(path: &Path, n: u8) {
    let store = open(path);
    store.edit_paths(vec![put(SCRIPT, value(n))]).expect("an edit");
    assert_eq!(store.path_value(SCRIPT), Some(value(n)), "as edited");
    store.cut().expect("cut");
    assert_eq!(store.path_value(SCRIPT), Some(value(n)), "in the next piece");
    store.edit_paths(vec![put(OTHER, value(n))]).expect("another edit");
    store.close().expect("closes");
    let store = open(path);
    assert_eq!(store.path_value(SCRIPT), Some(value(n)), "in the next open");
    assert_eq!(store.path_value(OTHER), Some(value(n)));
}

/// Without a foreign slot the same steps hold.
#[test]
fn an_edit_stands_after_a_second_writer_started_a_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    OtherWriter::of(&path).cut(last);
    assert_eq!(open(&path).path_value(SCRIPT), Some(value(1)));
    assert_edit_stands(&path, 3);
}

/// A slot of an entry not written yet, placed before all others so that no open shows its value.
#[test]
fn a_slot_of_an_entry_to_come_does_not_replace_a_later_edit() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    // the cut's entry and this open's come first
    other.version(last, SCRIPT, (last + 3, 0), None);
    other.cut(last);
    assert_eq!(open(&path).path_value(SCRIPT), Some(value(1)), "nothing tells of it");
    assert_edit_stands(&path, 3);
}

/// The same where the head slot after it is right, for each place the later edits come to. An `entry` of the project may be
/// the one it names.
#[test]
fn a_slot_of_an_entry_to_come_goes_though_the_head_is_right() {
    for (entry, place) in [(2, 2), (3, 3), (4, 4), (5, 5), (0, 2), (0, 4), (0, 5)] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, last) = project(root.path());
        let other = OtherWriter::of(&path);
        other.version(last, SCRIPT, (last + entry, last + place), None);
        other.cut_with_head(last);

        let store = open(&path);
        store.edit_paths(vec![put(SCRIPT, value(3))]).expect("an edit");
        for n in 0..6 {
            store.edit_paths(vec![put(OTHER, value(n))]).expect("another edit");
        }
        store.cut().expect("cut");
        store.close().expect("closes");
        let store = open(&path);
        assert_eq!(store.path_value(SCRIPT), Some(value(3)), "entry {entry}, place {place} after the last");
        let versions = store.path_versions(SCRIPT);
        assert!(versions.iter().all(|v| v.value != Some(value(FOREIGN))), "{entry}, {place}: {versions:?}");
    }
}

/// A slot of an entry there is, at its place, with another value than the entry gave.
#[test]
fn the_value_of_an_entry_stands_over_that_of_a_slot() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    other.cut_after(last);
    other.version(last + 1, SCRIPT, (last, last), None);
    other.close_with_head(last);
    for n in 0..3 {
        let store = open(&path);
        assert_eq!(store.path_value(SCRIPT), Some(value(1)), "open {n}");
        store.edit_paths(vec![put(OTHER, value(n))]).expect("an edit of another path");
        store.cut().expect("cut");
        store.close().expect("closes");
    }
}

/// An open whose slots are those of its entries has none to put anew.
#[test]
fn an_edit_after_an_open_puts_its_own_slots_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    store
        .edit_paths((0..4000).map(|n| put(&format!("scripts/{n}"), value(1))).collect())
        .expect("many paths");
    store.close().expect("closes");
    let before = std::fs::metadata(&path).expect("there").len();
    let store = open(&path);
    store.edit_paths(vec![put(OTHER, value(9))]).expect("an edit");
    store.close().expect("closes");
    let grown = std::fs::metadata(&path).expect("there").len() - before;
    assert!(grown < 8 * 1024, "{grown} bytes for one edit");
}

/// An edit that no later open would take is refused, not lost.
#[test]
fn no_edit_past_the_last_place_is_said_to_be_kept() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    let head = HeadSlot {
        applied: eventfull_core::PLACE_MAX - 3,
        next: last + 1,
        base: None,
    };
    other.slot(last, SlotKey::Head, &SlotOwned::Head(head));
    other.cut(last);
    let Ok(store) = Store::open(&path, eventfull_store::StoreOptions::deterministic()) else {
        return;
    };
    let kept = (0..8).filter(|n| store.edit_paths(vec![put(OTHER, value(*n))]).is_ok()).last();
    let now = store.path_value(OTHER);
    _ = store.close();
    assert_eq!(open(&path).path_value(OTHER), now, "the last edit taken was {kept:?}");
}

/// A slot of a true entry, said to be applied after all that will ever be.
#[test]
fn a_slot_of_the_last_place_does_not_outlast_a_later_edit() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    other.version(last, SCRIPT, (last, u64::MAX), None);
    other.cut(last);
    assert_edit_stands(&path, 3);
}

/// The name a value was moved from is held to the rules of a path, from a slot as from an entry.
#[test]
fn a_slot_names_no_broken_path_it_was_moved_from() {
    let broken = ["files/\u{1b}[2J", "files/../../x", &"x".repeat(100_000)];
    for from in broken {
        let root = tempfile::tempdir().expect("scratch");
        let (path, last) = project(root.path());
        let other = OtherWriter::of(&path);
        other.version(last, SCRIPT, (last, last), Some(from));
        other.cut(last);
        let store = open(&path);
        let named: Vec<_> = store.path_versions(SCRIPT).into_iter().filter_map(|v| v.moved_from).collect();
        let faults: Vec<_> = named.iter().filter_map(|n| eventfull_core::PathRoot::of(n).err()).collect();
        assert_eq!(faults, [], "{} bytes", from.len());
    }
}

/// An open of the project at `path`, and an edit of it, each end with an answer. Whether the file is refused is not asked.
fn assert_answers(path: &Path) {
    let Ok(store) = Store::open(path, eventfull_store::StoreOptions::deterministic()) else {
        return;
    };
    let _answer = store.edit_paths(vec![put(OTHER, value(5))]);
    let _answer = store.cut();
    drop(store);
    let _answer = Store::open(path, eventfull_store::StoreOptions::deterministic());
}

/// One entry stating a place past every clock's ticks.
fn assert_answers_to_an_entry_at(place: u64) {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = project(root.path());
    let other = OtherWriter::of(&path);
    other.write(edit(OTHER, value(3)), Some(place));
    other.close();
    assert_answers(&path);
}

fn edit(path: &str, value: PathValueOwned) -> CallOwned {
    CallOwned::EditPaths(EditPathsOwned { edits: vec![put(path, value)] })
}

#[test]
fn an_entry_at_the_last_place_stops_no_open() {
    assert_answers_to_an_entry_at(u64::MAX);
}

#[test]
fn an_entry_past_the_last_tick_stops_no_open() {
    assert_answers_to_an_entry_at(1 << 63);
}

/// The first entry of the newest piece says where an open starts.
#[test]
fn a_piece_that_starts_past_the_last_tick_stops_no_open() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = project(root.path());
    let other = OtherWriter::of(&path);
    other.mux.cut().expect("cut");
    other.write(edit(OTHER, value(3)), Some((1 << 63) + 1));
    other.close();
    assert_answers(&path);
}

#[test]
fn a_head_slot_of_the_last_place_stops_no_open() {
    for (applied, next) in [(0, Some(u64::MAX)), (1 << 63, None), (u64::MAX, None)] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, last) = project(root.path());
        let other = OtherWriter::of(&path);
        let head = HeadSlot {
            applied: applied.max(last + 1),
            next: next.unwrap_or(last + 1),
            base: None,
        };
        other.slot(last, SlotKey::Head, &SlotOwned::Head(head));
        other.cut(last);
        assert_answers(&path);
    }
}

/// Bytes an open of the project at `path` holds, and the most it may.
fn held_by_open(path: &Path) -> (u64, u64) {
    let len = std::fs::metadata(path).expect("the file").len();
    let before = alloc::live_bytes();
    let store = open(path);
    let held = u64::try_from(alloc::live_bytes() - before).unwrap_or(0);
    assert_eq!(store.path_value(OTHER), Some(value(2)), "the rest is there");
    (held, len.saturating_mul(HELD_PER_BYTE_MAX))
}

/// `n` values of the longest typed length, all zeros, at paths of their own.
fn zeros(n: usize) -> CallOwned {
    let long = |k: usize| {
        let mut v = value(0);
        if let eventfull_core::PathContentOwned::Typed(t) = &mut v.content {
            t.value = vec![0; VALUE_BYTES];
        }
        put(&format!("files/{k}"), v)
    };
    CallOwned::EditPaths(EditPathsOwned { edits: (0..n).map(long).collect() })
}

/// Entries of a few bytes, each of which the model answers with a copy of 1 MiB that undoes it.
#[test]
fn undos_and_redos_of_a_large_edit_are_held_in_bounded_memory() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    other.write(zeros(4), None);
    let made = last + 1;
    for k in 0..80 {
        other.write(CallOwned::Undo(Undo { of: other.at(made + 2 * k) }), None);
        other.write(CallOwned::Redo(Redo { of: other.at(made + 2 * k + 1) }), None);
    }
    other.close();
    let (held, held_max) = held_by_open(&path);
    assert!(held <= held_max, "{held} bytes held, at most {held_max} expected");
}

/// An entry in a block with a coded body, which the tape format allows, is applied or told as lost.
#[test]
fn a_coded_entry_is_applied_or_told() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = project(root.path());
    let other = OtherWriter::of(&path);
    other.write_coded(zeros(1));
    other.close();
    let store = open(&path);
    let is_told = !store.project().lost().is_empty();
    assert!(is_told || store.path_value("files/0").is_some(), "the file holds an entry nothing tells of");
}

/// An entry of bytes that don't decode costs itself alone.
#[test]
fn an_entry_that_does_not_decode_stops_no_other() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    for junk in [&[][..], &[0xff; 3], &[0xff; 4096]] {
        other.mux.records().send(other.block(junk)).expect("sent");
    }
    other.write(edit("files/after", value(4)), Some(last + 4));
    other.close();
    let store = open(&path);
    assert_eq!(store.path_value(SCRIPT), Some(value(1)));
    assert_eq!(store.path_value("files/after"), Some(value(4)));
    assert_eq!(store.project().lost().refused.len(), 3, "each is told");
    drop(store);
    assert_edit_stands(&path, 3);
}

/// A closed project with two blobs, and the place of its last entry.
fn with_blobs(root: &Path) -> (PathBuf, [StoredBlob; 2], u64) {
    let path = project_path(root);
    let store = open(&path);
    let blobs = [stored(&store, b"what was signed"), stored(&store, b"something other")];
    let last = store.edit_paths(vec![put(SCRIPT, value(1)), put(OTHER, value(2))]).expect("put");
    let state = store.project().state();
    let places = blobs.map(|b| state.blobs[&b.hash]);
    store.close().expect("closes");
    (path, places, ordinal(last))
}

/// The parts of `blob` read until its end or an error; None for an error.
fn read_through(store: &Store, blob: &BlobRef) -> Option<Vec<u8>> {
    let mut reader = store.blob_reader(blob).ok()?;
    let mut bytes = Vec::new();
    loop {
        match reader.next_part() {
            Ok(Some(part)) => bytes.extend_from_slice(part),
            Ok(None) => return Some(bytes),
            Err(_) => {
                assert!((bytes.len() as u64) < blob.len, "the last part is given before the check of all");
                return None;
            }
        }
    }
}

/// A blob slot that names other bytes, or numbers past every limit, reads as an error, never as the bytes, and costs neither
/// the other blob nor the next put.
#[test]
fn a_blob_slot_beside_its_bytes_shows_no_other_bytes() {
    let wrong: [fn(StoredBlob, StoredBlob) -> StoredBlob; 6] = [
        |a, b| StoredBlob { blob: a.blob, ..b },
        |a, _| StoredBlob { value: u64::MAX, ..a },
        |a, _| StoredBlob { value: u64::MAX, parts: u64::MAX, ..a },
        |a, _| StoredBlob { parts: 0, ..a },
        |a, _| StoredBlob { lane: u16::MAX, ..a },
        |a, b| StoredBlob {
            value: a.value,
            parts: u64::MAX,
            blob: BlobRef { hash: a.blob.hash, len: b.blob.len * 2 },
            ..b
        },
    ];
    for (k, change) in wrong.into_iter().enumerate() {
        let root = tempfile::tempdir().expect("scratch");
        let (path, [a, b], last) = with_blobs(root.path());
        let told = change(a, b);
        let other = OtherWriter::of(&path);
        other.slot(last, SlotKey::Blob(a.blob.hash), &SlotOwned::Blob(told));
        other.cut(last);
        let store = open(&path);
        assert_eq!(read_through(&store, &told.blob), None, "lie {k}");
        assert_eq!(read(&store, &b.blob), b"something other", "lie {k}");
        let next = stored(&store, b"put after it");
        assert_eq!(read(&store, &next), b"put after it", "lie {k}");
        drop(store);
        assert_edit_stands(&path, 3);
    }
}

/// A length no file holds: nothing is allocated by it, and the next blob is still taken.
#[test]
fn a_blob_slot_of_the_longest_length_takes_no_room() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, [a, _], last) = with_blobs(root.path());
    let other = OtherWriter::of(&path);
    let told = StoredBlob {
        blob: BlobRef { hash: ContentHash([7; 32]), len: u64::MAX },
        parts: u64::MAX,
        ..a
    };
    other.slot(last, SlotKey::Blob(told.blob.hash), &SlotOwned::Blob(told));
    other.cut(last);
    let before = alloc::live_bytes();
    let store = open(&path);
    assert_eq!(read_through(&store, &told.blob), None, "its end is never reached");
    assert!(alloc::live_bytes() - before < 64 << 20, "no room for the length stated");
    let mut writer = store.blob_writer();
    writer.write(b"put after it").expect("a part");
    let next = writer.finish().expect("a blob of a few bytes is taken");
    assert_eq!(read(&store, &next), b"put after it");
}

/// Versions of a foreign slot moved from its own path end a trail.
#[test]
fn a_trail_moved_in_a_circle_ends() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, last) = project(root.path());
    let other = OtherWriter::of(&path);
    for (path, from) in [(SCRIPT, OTHER), (OTHER, SCRIPT)] {
        other.version(last, path, (last, last), Some(from));
    }
    other.cut(last);
    let trail = open(&path).path_trail(SCRIPT, Count::new(100));
    assert!(!trail.more && trail.steps.len() <= 4, "{} steps", trail.steps.len());
}
