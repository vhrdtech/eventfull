//! Bytes put and read in parts (CORE-237): of any length in little memory, beside a track that records, stored once, and
//! never listed before they are durable; through a kill, a cancel, damage, a compact and a trim that come between.

use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use eventfull_core::{
    AnchorOwned, BLOB_LANES_MAX, BlobRef, CallOwned, ContentHash, EntryRef, OnOwned, Place, ProjectRef, StoredBlob, TypedItemOwned,
    UserItemOwned, WIRE_OF_OWNED_CLOCKS, reads_wire,
};
use eventfull_store::check::{Check, Verdict, check};
use eventfull_store::{
    AttachmentError, AttachmentLimits, BLOB_PART_BYTES, BlobWriter, CloseAs, EventsWriter, PieceError, ProjectLayout, ProjectOptions,
    Refused, RunOptions, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;
use exact_units::{Bytes, Count, units};
use ww_tape::bytes_track::ValueError;

use crate::common::{self, HOST, project_path};
use crate::common_paths::{FILE, file, open, put, read};

/// Bytes of a part as stored and read.
const PART: usize = BLOB_PART_BYTES.get() as usize;

/// Bytes a put or a read of any length may hold.
const HELD_BYTES_MAX: i64 = 32 << 20;

/// Puts that go on side by side: a lane each, but the project's own.
const PUTS_MAX: u16 = BLOB_LANES_MAX - 1;

/// Items recorded for each part put.
const ITEMS_PER_PART: i64 = 64;

/// Bytes no codec makes small and no two seeds share.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    blake3::Hasher::new().update(&seed.to_le_bytes()).finalize_xof().fill(&mut out);
    out
}

/// Bytes `at..` of the endless row of the numbers 0, 1, ... as `u64`, into `out`; both `at` and its length whole numbers.
fn count_into(out: &mut [u8], at: u64) {
    assert_eq!((at % 8, out.len() % 8), (0, 0), "whole numbers");
    for (n, bytes) in (at / 8..).zip(out.as_chunks_mut::<8>().0) {
        *bytes = n.to_le_bytes();
    }
}

/// `bytes` put in parts of `part` bytes, not ended.
fn begun(store: &Store, bytes: &[u8], part: usize) -> BlobWriter {
    let mut writer = store.blob_writer();
    for part in bytes.chunks(part) {
        writer.write(part).expect("a part");
    }
    writer
}

fn stored(store: &Store, bytes: &[u8]) -> BlobRef {
    begun(store, bytes, PART / 3).finish().expect("stored")
}

fn refused(r: Result<impl core::fmt::Debug, StoreError>) -> Refused {
    match r {
        Err(StoreError::Refused(r)) => r,
        other => panic!("not refused: {other:?}"),
    }
}

fn places(store: &Store) -> Vec<StoredBlob> {
    store.project().state().blobs.values().copied().collect()
}

fn listed(store: &Store) -> Vec<String> {
    store.paths_below("files", None, Count::<units::Item, u32>::new(100)).paths
}

/// The check of the closed project at `path`, which finds it whole.
fn checked(path: &Path) -> Check {
    let check = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!((check.verdict(), check.damaged_data), (Verdict::Whole, 0), "{check:?}");
    check
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).expect("the file").len()
}

/// A comment naming `blob`.
fn comment(store: &Store, blob: BlobRef) -> CallOwned {
    CallOwned::PutItem(UserItemOwned {
        id: EntryRef::Project(ProjectRef { project: store.project().id(), ordinal: 1000 }),
        anchors: vec![AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(4)),
            on: OnOwned::Time,
            run: None,
        }],
        parent: None,
        payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
        based_on: None,
        attachments: vec![blob],
    })
}

/// A closed run hidden from the project: what the next compact removes.
fn hidden_run(store: &Store) {
    let mut w = common::W::new(store.begin_run(&common::run_record(3), RunOptions::deterministic()).expect("begun"));
    common::add_clocks(&mut w);
    common::push_events(&mut w, 50, 3);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    store.delete_run(run).expect("hidden");
}

/// The payload of item `n` of [record].
fn payload(n: i64) -> [u8; 32] {
    *blake3::hash(&n.to_le_bytes()).as_bytes()
}

/// Push [ITEMS_PER_PART] items for each part `parts` tells, and tell `done` after them; how many in all.
fn record(mut track: EventsWriter, parts: &Receiver<()>, done: &SyncSender<()>) -> i64 {
    let mut pushed = 0;
    while parts.recv().is_ok() {
        for n in pushed..pushed + ITEMS_PER_PART {
            track.push(Tick(n), Tick(n), 0, &payload(n)).expect("pushed");
        }
        pushed += ITEMS_PER_PART;
        done.send(()).expect("the put goes on");
    }
    pushed
}

/// Put `len` bytes of the counter by parts of 1 MiB and read them back in another open: the hash is theirs, and neither
/// way holds more than [HELD_BYTES_MAX]. `each` is called with every part put.
fn in_and_out(root: &Path, store: Store, len: u64, mut each: impl FnMut()) {
    let start = crate::alloc::live_bytes();
    let mut peak = 0;
    let mut note = |what: &str| {
        peak = peak.max(crate::alloc::live_bytes() - start);
        assert!(peak < HELD_BYTES_MAX, "{what} holds {peak} bytes");
    };
    let mut part = vec![0; PART];
    let mut hasher = blake3::Hasher::new();
    let mut writer = store.blob_writer();
    while writer.written().get() < len {
        count_into(&mut part, writer.written().get());
        hasher.update(&part);
        writer.write(&part).expect("a part");
        each();
        note("the put");
    }
    assert_eq!(writer.written().get(), len, "whole parts");
    let blob = writer.finish().expect("stored");
    note("its end");
    assert_eq!(blob, BlobRef { hash: ContentHash(*hasher.finalize().as_bytes()), len });
    store.edit_paths(vec![put(FILE, file(blob))]).expect("named");
    store.close().expect("closed");
    drop(store);

    let store = open(&project_path(root));
    note("the open");
    let mut reader = store.blob_reader(&blob).expect("held");
    let mut at = 0;
    while let Some(got) = reader.next_part().expect("a part") {
        assert!(!got.is_empty() && got.len() <= PART, "{} bytes", got.len());
        let want = &mut part[..got.len()];
        count_into(want, at);
        assert!(got == want, "other bytes in the part at {at}");
        at += got.len() as u64;
        note("the read");
    }
    assert_eq!(at, len);
}

/// [in_and_out] while another thread records a track: it gets its items in after every part of the put, and all of them
/// read back in a row.
fn in_and_out_while_recording(len: u64) {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut run = store.begin_run(&common::run_record(1), RunOptions::deterministic()).expect("begun");
    run.add_clock(&common::clock(HOST, "host")).expect("clock");
    let (def, _) = common::workloads(1, 1).into_iter().next().expect("a workload");
    let track = run.add_events_track(&def).expect("track");
    let id = run.id();
    let (part_put, parts) = sync_channel(1);
    let (done, recorded) = sync_channel(1);
    let recorder = std::thread::spawn(move || {
        let pushed = record(track, &parts, &done);
        run.close(CloseAs::Closed).expect("closed");
        pushed
    });
    let mut recorder = Some(recorder);
    let mut part_put = Some(part_put);
    let parts_all = len / PART as u64;
    let mut put_so_far = 0;
    let mut pushed = 0;
    in_and_out(root.path(), store, len, || {
        part_put.as_ref().expect("recording").send(()).expect("the recorder runs");
        recorded.recv().expect("recorded while the put is under way");
        put_so_far += 1;
        if put_so_far == parts_all {
            // the run ends before the store is closed
            part_put = None;
            pushed = recorder.take().expect("one end").join().expect("the recorder ends");
        }
    });
    assert_eq!(pushed, i64::try_from(parts_all).expect("fits") * ITEMS_PER_PART);
    let read = common::read_run(root.path(), id);
    let items = read.items(eventfull_store::describe::track_def_id(&def), None).expect("items").items;
    assert_eq!(items.len(), usize::try_from(pushed).expect("fits"), "no item is missing");
    for (n, item) in (0..).zip(&items) {
        assert_eq!((item.start, item.payload.as_slice()), (n, payload(n).as_slice()));
    }
}

#[test]
fn a_file_of_200_mib_goes_in_and_out_in_little_memory() {
    let root = tempfile::tempdir().expect("scratch");
    in_and_out(root.path(), open(&project_path(root.path())), 200 << 20, || {});
}

#[test]
fn a_track_records_without_a_gap_while_200_mib_are_put() {
    in_and_out_while_recording(200 << 20);
}

#[test]
#[ignore = "CORE-237: writes and reads 2 GiB, above 20 s in a debug build; run it with --run-ignored only"]
fn a_file_of_2_gib_goes_in_and_out_in_little_memory() {
    let root = tempfile::tempdir().expect("scratch");
    in_and_out(root.path(), open(&project_path(root.path())), 2 << 30, || {});
}

#[test]
#[ignore = "CORE-237: writes and reads 2 GiB, above 20 s in a debug build; run it with --run-ignored only"]
fn a_track_records_without_a_gap_while_2_gib_are_put() {
    in_and_out_while_recording(2 << 30);
}

/// The length and the sizes of the parts put make no difference to what is stored, at the edges of a stored part too.
#[test]
fn parts_of_any_size_make_the_same_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    for (seed, len) in [
        (1, 0),
        (2, 1),
        (3, PART - 1),
        (4, PART),
        (5, PART + 1),
        (6, 2 * PART),
        (7, 5 * PART + 17),
    ] {
        let bytes = noise(seed, len);
        let want = BlobRef {
            hash: ContentHash(*blake3::hash(&bytes).as_bytes()),
            len: len as u64,
        };
        for part in [PART / 7, PART, 6 * PART] {
            assert_eq!(begun(&store, &bytes, part).finish().expect("stored"), want, "{len} bytes by {part}");
        }
        assert_eq!(read(&store, &want), bytes, "{len} bytes");
        assert_eq!(store.attachment(&want).expect("whole"), bytes, "{len} bytes at once");
        let mut reader = store.blob_reader(&want).expect("held");
        while reader.next_part().expect("a part").is_some() {}
        assert!(reader.next_part().expect("the end again").is_none());
    }
}

/// A comment and a path name the same bytes, put whole and in parts: one place holds them, and once compacted one copy.
#[test]
fn bytes_a_comment_and_a_path_name_are_stored_once() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let bytes = noise(1, 3 * PART);
    let store = open(&path);
    let blob = store.put_attachment(&bytes).expect("put");
    store.call(comment(&store, blob)).expect("a comment");
    let first = places(&store);
    assert_eq!(stored(&store, &bytes), blob);
    assert_eq!(places(&store), first, "named once, where it was");
    store.edit_paths(vec![put(FILE, file(blob))]).expect("a path");
    hidden_run(&store);
    store.compact().expect("compacted");
    assert_eq!(read(&store, &blob), bytes);
    store.close().expect("closed");
    assert!(file_len(&path) < 4 * PART as u64, "one copy of 3 parts in {} bytes", file_len(&path));
    assert_eq!(checked(&path).unnamed_bytes, 0);

    let store = open(&path);
    let small = noise(2, 20_000);
    let blob = stored(&store, &small);
    store.project().flush().expect("flush");
    let len = file_len(&path);
    assert_eq!(stored(&store, &small), blob);
    store.project().flush().expect("flush");
    assert!(file_len(&path) < len + 10_000, "fewer bytes than a part are not even written again");
}

/// The file cut at every block of a put in parts and of the path after it, as a kill leaves it: the path is there only
/// with its bytes, what was durable before reads, and the parts nothing names are told and are no damage.
#[test]
fn a_file_cut_anywhere_in_a_put_never_shows_a_path_without_its_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (before, bytes) = (noise(1, PART + 5), noise(2, 3 * PART));
    let store = open(&path);
    let held = stored(&store, &before);
    store.edit_paths(vec![put("files/before", file(held))]).expect("named");
    store.project().flush().expect("flush");
    let from = usize::try_from(file_len(&path)).expect("fits");
    let blob = stored(&store, &bytes);
    store.edit_paths(vec![put(FILE, file(blob))]).expect("named");
    drop(store);
    let whole = std::fs::read(&path).expect("the file");
    let ends = crate::recover::boundaries(&whole).into_iter().filter(|e| *e >= from);
    let cuts = ends.flat_map(|e| [e, e + 7]).filter(|c| *c <= whole.len());
    let (mut parts_alone, mut unlisted, mut named) = (0, 0, 0);
    for cut in cuts {
        let scratch = tempfile::tempdir().expect("scratch");
        let path = project_path(scratch.path());
        std::fs::write(&path, &whole[..cut]).expect("cut");
        let store = open(&path);
        assert_eq!(read(&store, &held), before, "at {cut}");
        let has_bytes = store.project().state().blobs.contains_key(&blob.hash);
        if listed(&store).contains(&FILE.to_owned()) {
            named += 1;
            assert!(has_bytes, "at {cut}: the path's bytes are there");
        }
        if has_bytes {
            unlisted += 1;
            assert_eq!(read(&store, &blob), bytes, "at {cut}");
        } else {
            assert_eq!(refused(store.blob_reader(&blob)), Refused::NoAttachment { blob }, "at {cut}");
        }
        store.close().expect("closed");
        drop(store);
        let unnamed = checked(&path).unnamed_bytes;
        assert!(!has_bytes || unnamed == 0, "at {cut}: {unnamed} bytes of a named blob told as unnamed");
        parts_alone += usize::from(!has_bytes && unnamed >= 3 * PART as u64);
        let store = open(&path);
        assert_eq!(stored(&store, &bytes), blob, "at {cut}: put again");
        assert_eq!(read(&store, &blob), bytes, "at {cut}: put again");
    }
    assert!(parts_alone > 0, "a cut between the last part and its entry");
    assert!(unlisted > named && named > 0, "{unlisted} with the bytes, {named} with the path");
}

#[test]
fn a_cancelled_put_lists_nothing_and_the_next_compact_frees_it() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let bytes = noise(1, 5 * PART);
    let store = open(&path);
    drop(begun(&store, &bytes, PART));
    assert_eq!((places(&store), listed(&store)), (Vec::new(), Vec::new()));
    store.close().expect("closed");
    drop(store);
    assert!(checked(&path).unnamed_bytes >= 4 * PART as u64, "told, and no damage");
    let store = open(&path);
    store.compact().expect("compacted");
    store.close().expect("closed");
    drop(store);
    assert!(file_len(&path) < PART as u64, "{} bytes", file_len(&path));
    assert_eq!(checked(&path).unnamed_bytes, 0);
    let store = open(&path);
    let blob = stored(&store, &bytes);
    assert_eq!(places(&store)[0].lane, 0, "the cancelled put holds no lane");
    assert_eq!(read(&store, &blob), bytes);
}

/// A changed byte in the third part of a file: the parts before it are given, then the error says which one it is. The
/// project opens, and its other files read.
#[test]
fn a_changed_byte_is_named() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (bytes, other) = (noise(1, 4 * PART), noise(2, 2 * PART));
    let store = open(&path);
    let (blob, whole) = (stored(&store, &bytes), stored(&store, &other));
    store.close().expect("closed");
    drop(store);
    let mut file = std::fs::read(&path).expect("the file");
    let needle = &bytes[2 * PART + 1000..][..64];
    let at = file.windows(64).position(|w| w == needle).expect("the bytes are in the file as they are");
    file[at] ^= 1;
    std::fs::write(&path, &file).expect("damaged");
    let store = open(&path);
    let mut reader = store.blob_reader(&blob).expect("its first part is there");
    for part in bytes.chunks(PART).take(2) {
        assert!(reader.next_part().expect("whole").expect("a part") == part);
    }
    let e = reader.next_part().expect_err("changed");
    let StoreError::Read(cause) = &e else { panic!("{e:?}") };
    match cause.downcast_ref::<ValueError<PieceError, AttachmentError>>() {
        Some(ValueError::Damaged { at, .. }) => assert_eq!(at.value_offset, Some(2 * PART as u64)),
        other => panic!("{other:?}"),
    }
    assert!(matches!(store.attachment(&blob), Err(StoreError::Read(_))));
    assert_eq!(read(&store, &whole), other);
    assert_eq!(stored(&store, &bytes), blob);
    assert_eq!(read(&store, &blob), bytes, "a put of the same bytes heals it");
}

#[test]
fn a_reference_of_another_length_reads_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let blob = stored(&store, &noise(1, 2 * PART));
    for len in [0, blob.len - 1, blob.len + 1, u64::MAX] {
        let wrong = BlobRef { len, ..blob };
        assert_eq!(refused(store.blob_reader(&wrong)), Refused::NoAttachment { blob: wrong });
    }
}

/// As many puts go on side by side as there are lanes but one; one more is refused, and goes once one of them ended. An older
/// build would look for the bytes on the one track it knows, so it refuses the file.
#[test]
fn puts_side_by_side_take_a_lane_each() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let bytes = |n: u16| noise(u64::from(n), PART + 1 + usize::from(n));
    let store = open(&path);
    let mut writers: Vec<_> = (0..PUTS_MAX).map(|n| begun(&store, &bytes(n), PART + 100)).collect();
    let held = Refused::BlobLanesHeld { max: PUTS_MAX };
    let mut late = store.blob_writer();
    let last = bytes(PUTS_MAX);
    assert_eq!(refused(late.write(&last)), held);
    assert_eq!(late.written().get(), 0, "the part refused is left out");
    assert_eq!(refused(store.put_attachment(b"small")), held);
    let mut blobs = vec![writers.remove(3).finish().expect("stored")];
    late.write(&last).expect("a lane is free");
    writers.push(late);
    blobs.extend(writers.into_iter().map(|w| w.finish().expect("stored")));
    let mut lanes: Vec<_> = places(&store).iter().map(|s| s.lane).collect();
    lanes.sort_unstable();
    let mut want: Vec<_> = (0..PUTS_MAX).chain([3]).collect();
    want.sort_unstable();
    assert_eq!(lanes, want);
    let order: Vec<_> = [3].into_iter().chain((0..=PUTS_MAX).filter(|n| *n != 3)).collect();
    store.close().expect("closed");
    drop(store);
    let file = std::fs::read(&path).expect("the file");
    assert!(!reads_wire(WIRE_OF_OWNED_CLOCKS, crate::format::wire_of(&file)), "a build before lanes refuses it");
    assert_eq!(checked(&path).unnamed_bytes, 0);
    let store = open(&path);
    for (n, blob) in order.into_iter().zip(blobs) {
        assert_eq!(read(&store, &blob), bytes(n), "put {n}");
    }
}

/// A file that only ever held one put at a time, of no great length, still opens in the builds before lanes.
#[test]
fn a_file_of_plain_puts_states_no_newer_wire() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    stored(&store, &noise(1, 3 * PART));
    store.close().expect("closed");
    let file = std::fs::read(&path).expect("the file");
    assert!(reads_wire(WIRE_OF_OWNED_CLOCKS, crate::format::wire_of(&file)));
}

#[test]
fn a_hosts_limits_refuse_a_part_and_the_put_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = StoreOptions::deterministic();
    let (each, total) = (2 * PART as u64, 3 * PART as u64);
    options.project.attachments = AttachmentLimits { each: Bytes::new(each), total: Bytes::new(total) };
    let store = Store::open(&project_path(root.path()), options).expect("open");
    let bytes = noise(1, 2 * PART);
    let mut writer = begun(&store, &bytes, PART);
    let above = Refused::AttachmentAboveMax { bytes: each + 1, max: each };
    assert_eq!(refused(writer.write(&[0])), above);
    let blob = writer.finish().expect("without the part refused");
    assert_eq!(read(&store, &blob), bytes);
    let second = begun(&store, &noise(2, PART + 1), PART);
    let full = Refused::AttachmentsFull { bytes: PART as u64 + 1, held: each, max: total };
    assert_eq!(refused(second.finish()), full);
    assert_eq!(places(&store).len(), 1);
}

/// A compact leaves the parts of a put under way out of its copy: the put is refused, at its next part or its end, and the
/// same bytes put again are stored.
#[test]
fn a_put_a_compact_came_between_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let bytes = noise(1, 5 * PART);
    let store = open(&path);
    hidden_run(&store);
    let mut writer = begun(&store, &bytes, PART);
    let ended = begun(&store, &bytes, PART);
    store.compact().expect("compacted");
    assert_eq!(refused(ended.finish()), Refused::BlobLetGo);
    assert_eq!(refused(writer.write(&bytes)), Refused::BlobLetGo);
    assert!(writer.finish().is_err(), "a put that failed stores nothing");
    assert!(places(&store).is_empty(), "nothing of either is stored");
    let blob = stored(&store, &bytes);
    assert_eq!(read(&store, &blob), bytes);
    store.close().expect("closed");
    drop(store);
    checked(&path);
}

/// A trim that removes the first parts of a put under way refuses it at its end; one of older pieces leaves it, and a
/// blob of many parts in a piece trimmed is stored again.
#[test]
fn a_put_whose_parts_a_trim_removed_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("folder");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let options = || StoreOptions { project: project.clone(), ..StoreOptions::deterministic() };
    let store = Store::open(&path, options()).expect("open");
    let (kept, bytes) = (noise(1, 3 * PART), noise(2, 5 * PART));
    let blob = stored(&store, &kept);
    store.edit_paths(vec![put(FILE, file(blob))]).expect("named");
    let trimmed = begun(&store, &bytes, PART);
    store.cut().expect("cut");
    let after = begun(&store, &bytes, PART);
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    assert_eq!(refused(trimmed.finish()), Refused::BlobLetGo);
    let whole = after.finish().expect("stored");
    store.close().expect("closed");
    drop(store);
    let store = Store::open(&path, options()).expect("open");
    assert_eq!(read(&store, &blob), kept);
    assert_eq!(read(&store, &whole), bytes);
}

/// A trim stores what is still needed again while every put a host may begin is under way.
#[test]
fn a_trim_goes_on_beside_as_many_puts_as_there_may_be() {
    let root = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::open(&root.path().join("folder"), options).expect("open");
    let kept = noise(1, 3 * PART);
    let blob = stored(&store, &kept);
    store.edit_paths(vec![put(FILE, file(blob))]).expect("named");
    store.cut().expect("cut");
    let bytes = noise(2, PART + 1);
    let writers: Vec<_> = (0..PUTS_MAX).map(|_| begun(&store, &bytes, PART)).collect();
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    assert_eq!(read(&store, &blob), kept);
    for writer in writers {
        let blob = writer.finish().expect("its parts are in the piece left");
        assert_eq!(read(&store, &blob), bytes);
    }
}

/// A put begun after a compact gets the part numbers of one the compact let go of, which ends only then: the new one is
/// stored.
#[test]
fn a_put_let_go_of_takes_nothing_from_the_next() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let bytes = noise(1, 3 * PART);
    hidden_run(&store);
    let old = begun(&store, &bytes, PART);
    store.compact().expect("compacted");
    let new = begun(&store, &bytes, PART);
    drop(old);
    let blob = new.finish().expect("stored");
    assert_eq!(read(&store, &blob), bytes);
}

/// A memory project that is full refuses a part: the put is over, and never ends without that part.
#[test]
fn a_put_into_a_full_memory_stores_nothing() {
    let store = crate::spill::kept(eventfull_store::MEMORY_BYTES_MIN);
    let bytes = noise(1, PART);
    let mut writer = store.blob_writer();
    let parts_max = eventfull_store::MEMORY_BYTES_MIN / PART as u64 + 100;
    let full = (0..parts_max).find_map(|_| writer.write(&bytes).err()).expect("full");
    assert!(matches!(full, StoreError::Refused(Refused::MemoryFull { .. })), "{full:?}");
    assert!(writer.write(&[]).is_err() && writer.finish().is_err(), "given up");
    assert_eq!(places(&store), Vec::new());
}

/// Parts that come from calls of their own: the writer goes on without the store at hand, and a closed project takes none.
#[test]
fn a_put_goes_on_between_calls_until_the_project_closes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let bytes = noise(1, 2 * PART);
    let mut held: Vec<BlobWriter> = [&bytes[..PART], &[1, 2, 3]].iter().map(|part| begun(&store, part, PART)).collect();
    held[0].write(&bytes[PART..]).expect("the next call's part");
    let blob = held.remove(0).finish().expect("stored");
    assert_eq!(read(&store, &blob), bytes);
    let mut late = begun(&store, &bytes, PART);
    store.close().expect("closed");
    drop(store);
    assert!(late.write(&bytes).is_err() && late.finish().is_err(), "nothing of a put comes after the close");
    let small = held.remove(0);
    assert!(small.finish().is_err(), "nor of one whose bytes waited in memory");
}

/// Any place of a value is read by the part it lies in, whatever the parts it was put in; of a value nobody holds, nothing.
#[test]
fn a_value_is_read_from_any_place() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let bytes = noise(1, 2 * PART + 5);
    let blob = begun(&store, &bytes, PART / 3).finish().expect("stored");
    let at = |at: usize| store.blob_at(&blob, exact_units::Bytes::new(at as u64)).expect("read");
    for from in [0, 1, PART - 1, PART, PART + 7, 2 * PART, 2 * PART + 4] {
        let to = ((from / PART + 1) * PART).min(bytes.len());
        assert_eq!(at(from), bytes[from..to], "from {from}");
    }
    for past in [bytes.len(), 3 * PART, usize::MAX] {
        assert_eq!(at(past), Vec::<u8>::new(), "past the end at {past}");
    }
    let other = BlobRef { len: 4 * PART as u64, ..blob };
    assert!(store.blob_at(&other, exact_units::Bytes::new(3 * PART as u64)).is_err(), "no such length");
}
