//! An events track in a stream file of its own (CORE-131): written aligned with its item tree, read back, recovered
//! at every block boundary with every sealed item, its sealed end given, reopened and written on.

use std::path::Path;

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::{
    ChunkCache, CloseAs, EventCount, EventItem, EventsOptions, Follow, MemoryBound, ProjectFile, ProjectOptions, ReadMode, Refused,
    RunOptions, RunReader, SealedEnd, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;
use ww_tape::TrackDefOwned;

use crate::common::{self, InProject};

const KIND: EventsDef = EventsDef { ends: Ends::Spans, flags: true };

fn packets() -> TrackDefOwned {
    common::track(1, 1, "packets", "a", KIND)
}

fn notes() -> TrackDefOwned {
    common::track(2, 1, "notes", "a", EventsDef::INSTANTS)
}

fn id(def: &TrackDefOwned) -> TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// Chunks of `items` items, a piece cut every `cut` chunks, items final at once.
fn options(items: u32, cut: u64) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = items;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(cut);
    o
}

fn in_own_chain() -> EventsOptions {
    EventsOptions { window: None, chain: common::own_events() }
}

/// Item `i` of the packets track: a span with flags and a payload of a size that varies.
fn packet(i: u64) -> EventItem {
    let start = 1_000 * i.cast_signed();
    let len = usize::try_from(i * 397 % 6000).expect("small") + 1;
    EventItem {
        ordinal: i,
        start,
        end: start + 700,
        flags: u32::from(i.is_multiple_of(3)),
        payload: vec![(i % 251) as u8; len],
        suspect: false,
    }
}

/// A run in the project under `root` with one clock.
fn begin(root: &Path, o: RunOptions) -> InProject {
    let mut w = InProject::create(root, &common::run_record(131), o).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w
}

/// Push items `from..to` of the packets track through `h`, sealing every `seal` items (0: never); the items.
fn push(h: &mut eventfull_store::EventsWriter, from: u64, to: u64, seal: u64) -> Vec<EventItem> {
    let items: Vec<EventItem> = (from..to).map(packet).collect();
    for it in &items {
        h.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        if seal > 0 && (it.ordinal + 1).is_multiple_of(seal) {
            h.seal().expect("seal");
        }
    }
    items
}

/// The items of `track` in the chain of `r` that holds it; none where the chain holds nothing of it.
fn items(r: &RunReader, track: TrackId) -> Vec<EventItem> {
    match r.chain_of(track).items(track, None) {
        Ok(read) => read.items,
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => Vec::new(),
        Err(e) => panic!("items: {e:?}"),
    }
}

/// Each chunk block of the stream file's `pieces` has its first column on an [ww_tape::ALIGNMENT] boundary and its
/// payloads raw, so they are read in place, and the pieces hold the track's item tree.
fn assert_aligned_with_tree(pieces: &[eventfull_store::ClosedPiece]) {
    let mut chunks = 0;
    for f in pieces {
        let path = f.path.as_ref().expect("a file");
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(path).expect("open")).expect("a piece");
        let entries = t.entries(0).expect("entries");
        assert!(
            entries.iter().any(|e| e.kind == ww_tape::BlockKind::Summary),
            "item tree blocks in {}",
            path.display()
        );
        for e in entries.iter().filter(|e| e.kind == ww_tape::BlockKind::Events) {
            let mut buf = Vec::new();
            let b = t.read_block(0, e, &mut buf).expect("block");
            let c = b.chunk().expect("a chunk");
            let col = c.columns().next().expect("a column");
            let at = e.offset + c.payload_offset() as u64 + col.offset as u64;
            assert_eq!((t.pieces()[0].start + at) % u64::from(ww_tape::ALIGNMENT), 0, "payload aligned");
            let payloads = c.find(ww_tape::ColumnKind::Payloads, 0).expect("a payloads column");
            assert_eq!(payloads.codec, ww_tape::Codec::RAW, "payloads raw, though they compress");
            chunks += 1;
        }
    }
    assert!(chunks > 0, "chunks in the stream file");
}

crate::common::on_both_layouts! {
fn an_events_track_of_its_own_writes_an_aligned_stream_file_with_its_item_tree() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let mut n = w.add_events_track(&notes()).expect("track");
    assert!(h.has_own_chain() && !n.has_own_chain());
    let written = push(&mut h, 0, 300, 0);
    for i in 0..20 {
        n.push(Tick(i), Tick(i), 0, b"n").expect("push");
    }
    drop((h, n));
    let run = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let pieces = &done.streams[&id(&packets())];
    assert!(pieces.len() > 1, "pieces cut in the stream file: {}", pieces.len());
    assert!(
        pieces
            .iter()
            .enumerate()
            .all(|(i, p)| p.path.as_ref() == Some(&common::stream_path_of(root.path(), run, id(&packets()), i)))
    );
    assert!(!done.streams.contains_key(&id(&notes())), "a shared track has no stream file");
    assert_aligned_with_tree(pieces);
    let r = common::run_reader(root.path(), run);
    assert!(r.events.chunks(id(&packets())).unwrap().is_empty(), "no chunk of it in the project file");
    assert_eq!(items(&r, id(&packets())), written);
    assert_eq!(items(&r, id(&notes())).len(), 20);
    let reads = r.chain_of(id(&packets())).event_reads(id(&packets())).expect("event reads");
    assert_eq!(reads.len(), 300);
    let ends = r.sealed_ends().expect("sealed ends");
    let last = written.last().expect("items");
    assert_eq!(
        ends[&id(&packets())],
        SealedEnd {
            items: 300,
            last_tick: Some(last.start),
            latest_end: Some(last.end)
        }
    );
    assert_eq!(ends[&id(&notes())].items, 20);
}
}

crate::common::on_both_layouts! {
fn items_up_to_16_mib_round_trip() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(4096, 0));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let sizes = [3usize, 1 << 20, 16 << 20, 5, 16 << 20, 7 << 20];
    let written: Vec<EventItem> = sizes
        .iter()
        .enumerate()
        .map(|(i, len)| EventItem {
            ordinal: i as u64,
            start: (i as u64).cast_signed() * 10,
            end: (i as u64).cast_signed() * 10 + 5,
            flags: 0,
            payload: (0..*len).map(|b| (b.wrapping_mul(31) ^ i) as u8).collect(),
            suspect: false,
        })
        .collect();
    for it in &written {
        h.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
    }
    drop(h);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), written);
}
}

crate::common::on_both_layouts! {
fn readers_in_the_process_read_an_own_track_while_it_is_written() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(8, 2));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let written = push(&mut h, 0, 50, 0);
    let snap = w.live().snapshot();
    let t = &snap.tracks[&id(&packets())];
    assert_eq!(t.items(None, &eventfull_store::ChunkCache::process()).expect("items").items, written);
    assert!(t.sealed_items() >= 48, "sealed chunks read from the stream file: {}", t.sealed_items());
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}
}

crate::common::on_both_layouts! {
fn a_state_track_is_refused_a_chain_of_its_own_and_the_count_is_kept() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(8, 0);
    o.own_chains_max = 1;
    let mut w = begin(root.path(), o);
    let refused = w.add_events_track_with(&common::state_track(), in_own_chain()).expect_err("a state track has puts");
    assert!(matches!(refused, StoreError::Refused(Refused::WrongKind { .. })), "{refused:?}");
    let h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let more = w.add_events_track_with(&notes(), in_own_chain()).expect_err("past the most");
    assert!(matches!(more, StoreError::Refused(Refused::OwnChainsMax { max: 1 })), "{more:?}");
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}
}

#[test]
fn a_memory_project_keeps_an_own_track_in_its_pieces() {
    let mut w = common::in_memory(&common::run_record(132), options(8, 0), MemoryBound::dropping(64 << 20)).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    assert!(!h.has_own_chain(), "no stream file in memory");
    let written = push(&mut h, 0, 20, 0);
    drop(h);
    let snap = w.live().snapshot();
    assert_eq!(
        snap.tracks[&id(&packets())]
            .items(None, &eventfull_store::ChunkCache::process())
            .expect("items")
            .items,
        written
    );
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.streams.is_empty());
}

/// Each block of the stream file at `path`: where it ends, and for a chunk the item after its last.
fn blocks(path: &Path) -> Vec<(usize, Option<u64>)> {
    let bytes = std::fs::read(path).expect("the stream file");
    let mut at = 0;
    let mut out = Vec::new();
    while let Some(rest) = bytes.get(at..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        let Some(block) = rest.get(..len) else { break };
        let end_item = ww_tape::Block::read(block)
            .ok()
            .and_then(|b| b.chunk().map(|c| c.head().first_item.get() + u64::from(c.head().count)));
        at += len;
        out.push((at, end_item));
    }
    assert_eq!(at, bytes.len(), "the walk reads the whole file");
    out
}

/// Copy the project under `from` to `to`: its file and its folder of stream files.
fn copy_project(from: &Path, to: &Path) {
    let project = common::project_path(from);
    std::fs::copy(&project, common::project_path(to)).expect("copy the project file");
    let files = eventfull_store::layout::files_dir(&project);
    let dest = eventfull_store::layout::files_dir(&common::project_path(to));
    common::copy_tree(&files, &dest);
}

crate::common::on_both_layouts! {
fn a_run_killed_at_every_block_boundary_of_its_stream_file_keeps_every_sealed_item() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(6, 3));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    // sealed every 4 items too: chunks of 4 and of 6
    let written = push(&mut h, 0, 64, 4);
    let run = w.id();
    let stream = common::stream_path(root.path(), run, id(&packets()));
    // the writer stops without a close
    drop(h);
    drop(w);
    let blocks = blocks(&stream);
    assert!(blocks.len() > if common::in_folders() { 5 } else { 20 }, "blocks to cut at: {}", blocks.len());
    // what the files before the newest hold stays
    let chain = common::open_stream(root.path(), run, id(&packets()), ReadMode::Prefix).expect("the chain");
    let chunks = chain.chunks(id(&packets())).expect("chunks");
    let before = chunks.iter().filter(|c| common::in_folders() && c.piece + 1 < chain.pieces().len());
    let mut sealed = before.map(|c| c.first_item + c.count).max().unwrap_or(0);
    for (end, end_item) in blocks {
        if let Some(e) = end_item {
            sealed = sealed.max(e);
        }
        let at = tempfile::tempdir().expect("scratch");
        copy_project(root.path(), at.path());
        let file = common::stream_path(at.path(), run, id(&packets()));
        std::fs::OpenOptions::new().write(true).open(&file).expect("open").set_len(end as u64).expect("cut");
        let project = ProjectFile::open(&common::project_path(at.path()), ProjectOptions::deterministic()).expect("open and recover");
        assert!(project.state().runs[&run].recovered, "recovered at {end}");
        project.close().expect("close");
        let r = RunReader::open(&common::project_path(at.path()), run, ReadMode::Prefix).expect("read");
        let want = written.get(..usize::try_from(sealed).expect("small")).expect("written");
        assert_eq!(items(&r, id(&packets())), want, "cut at {end}");
        if sealed > 0 {
            let reads = r.chain_of(id(&packets())).event_reads(id(&packets())).expect("event reads");
            assert_eq!(reads.len(), sealed, "cut at {end}");
        }
        let ends = r.sealed_ends().expect("sealed ends");
        let last = want.last();
        let end_of = SealedEnd {
            items: sealed,
            last_tick: last.map(|i| i.start),
            latest_end: last.map(|i| i.end),
        };
        assert_eq!(ends[&id(&packets())], end_of, "cut at {end}");
    }
    assert_eq!(sealed, 64, "every item sealed by the last block");
}
}

/// A reopened run's own track goes on at its next ordinal in its stream file.
fn write_on(root: &Path, run: RunId, from: u64, to: u64) -> Vec<EventItem> {
    let w = InProject::reopen(root, run, options(16, 4)).expect("reopen");
    let number = w.track_number(id(&packets())).expect("the track");
    let mut h = w.events(number).expect("its handle");
    assert!(h.has_own_chain(), "taken again in its stream file");
    let more = push(&mut h, from, to, 0);
    drop(h);
    w.close(CloseAs::Closed).expect("close");
    more
}

crate::common::on_both_layouts! {
fn a_reopened_run_writes_its_own_track_on_in_its_stream_file() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let mut written = push(&mut h, 0, 100, 0);
    drop(h);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    written.extend(write_on(root.path(), run, 100, 230));
    let r = common::run_reader(root.path(), run);
    assert!(r.events.chunks(id(&packets())).unwrap().is_empty());
    assert_eq!(items(&r, id(&packets())), written);
    assert_eq!(r.chain_of(id(&packets())).event_reads(id(&packets())).expect("reads").len(), 230);
}
}

crate::common::on_both_layouts! {
fn a_stopped_run_resumes_from_its_sealed_end() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let written = push(&mut h, 0, 90, 0);
    let run = w.id();
    drop(h);
    drop(w);
    ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic())
        .expect("open and recover")
        .close()
        .expect("close");
    let end = common::run_reader(root.path(), run).sealed_ends().expect("sealed ends")[&id(&packets())];
    // 5 chunks of 16 sealed, the open 10 lost
    assert_eq!(end.items, 80);
    let mut all = written.get(..80).expect("written").to_vec();
    all.extend(write_on(root.path(), run, end.items, 120));
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), all);
}
}

crate::common::on_both_layouts! {
fn a_reopened_own_track_stays_on_its_clock_where_the_stream_file_numbers_it_apart() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    assert_eq!(w.add_clock(&common::clock(common::DEV, "dev")).expect("clock"), 2);
    // the project file holds both clocks, host 1 and dev 2; the stream file only dev, as its 1
    let mut n = w.add_events_track(&notes()).expect("notes");
    n.push(Tick(0), Tick(0), 0, &[1]).expect("push");
    drop(n);
    let own = common::track(1, 2, "packets", "a", KIND);
    let mut h = w.add_events_track_with(&own, in_own_chain()).expect("track");
    push(&mut h, 0, 40, 0);
    drop(h);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    write_on(root.path(), run, 40, 60);
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let range = eventfull_core::ClockSpan {
        clock: common::DEV,
        span: eventfull_time::TickSpan::new(Tick(0), Tick(60_000)).expect("ordered"),
    };
    store
        .put(run, &[id(&own)], Some(range), eventfull_store::Aborted::Refuse)
        .expect("the track counts dev alone");
}
}

crate::common::on_both_layouts! {
fn late_items_of_an_own_track_go_to_a_stream_file_of_the_backfill_run() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(4, 0));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let written = push(&mut h, 0, 20, 0);
    // final at once: each of these starts before the newest item
    let late: Vec<EventItem> = [5_500i64, 2_500, 9_500]
        .iter()
        .enumerate()
        .map(|(i, s)| EventItem {
            ordinal: i as u64,
            start: *s,
            end: *s,
            flags: 0,
            payload: vec![7; 100],
            suspect: false,
        })
        .collect();
    for it in &late {
        h.push(Tick(it.start), Tick(it.end + 700), it.flags, &it.payload).expect("a late push");
    }
    drop(h);
    let run = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let b = done.backfill.as_ref().expect("a backfill run");
    assert_eq!(b.streams.len(), 1, "the backfill run's copy of the track has a stream file");
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), written);
    let r = common::run_reader(root.path(), b.id);
    let (track, chain) = r.streams.iter().next().expect("its stream file");
    let starts: Vec<i64> = chain.items(*track, None).expect("items").items.iter().map(|i| i.start).collect();
    let mut want: Vec<i64> = late.iter().map(|i| i.start).collect();
    want.sort_unstable();
    let mut got = starts.clone();
    got.sort_unstable();
    assert_eq!(got, want, "every late item, in any order of chunks");
}
}

/// The items of run `run`'s track `track` a store open to read shows after a refresh: of its snapshot while the run
/// is written, else of the file.
fn followed(r: &Store, run: RunId, track: TrackId) -> Vec<EventItem> {
    r.refresh().expect("refresh");
    let snap = r.snapshot().expect("snapshot");
    if let Some(f) = snap.runs.get(&run) {
        let Some(t) = f.tracks.get(&track) else { return Vec::new() };
        let read = t.items(None, &ChunkCache::process()).expect("items");
        assert_eq!(read.stopped, None);
        return read.items;
    }
    assert!(snap.closed.contains(&run), "a run the store knows");
    items(&r.read_run(run).expect("read the run"), track)
}

crate::common::on_both_layouts! {
fn a_store_open_to_read_follows_an_own_track_while_it_is_written_and_reopened() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let mut n = w.add_events_track(&notes()).expect("track");
    let run = w.id();
    w.project.flush().expect("flush");
    let r = Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    assert!(followed(&r, run, id(&packets())).is_empty(), "nothing sealed yet");
    let mut written = Vec::new();
    for batch in 0..10 {
        written.extend(push(&mut h, batch * 40, (batch + 1) * 40, 0));
        n.push(Tick(batch.cast_signed()), Tick(batch.cast_signed()), 0, b"n").expect("push");
        w.project.flush().expect("flush");
        let sealed = usize::try_from(w.live().snapshot().tracks[&id(&packets())].sealed_items()).expect("small");
        assert!(sealed > 0, "sealed chunks after batch {batch}");
        let got = followed(&r, run, id(&packets()));
        assert_eq!(got.len(), sealed, "after batch {batch}");
        assert_eq!(got, written[..sealed], "after batch {batch}");
    }
    drop((h, n));
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(followed(&r, run, id(&packets())), written, "read from the files once closed");

    // reopened: followed again from the stream file's first block, its chunks held passed over
    let w = InProject::reopen(root.path(), run, options(16, 4)).expect("reopen");
    let mut h = w.events(w.track_number(id(&packets())).expect("the track")).expect("its handle");
    written.extend(push(&mut h, 400, 480, 0));
    w.project.flush().expect("flush");
    let sealed = usize::try_from(w.live().snapshot().tracks[&id(&packets())].sealed_items()).expect("small");
    assert!(sealed > 400, "sealed chunks after the reopen: {sealed}");
    assert_eq!(followed(&r, run, id(&packets())), written[..sealed]);
    drop(h);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(followed(&r, run, id(&packets())), written);
    assert!(r.follow_damage().is_empty(), "{:?}", r.follow_damage());
    assert_eq!(r.follow_passed(), 0);
}
}

/// A store open to read on a project whose run is still written, its stream file damaged in one chunk.
struct Damaged {
    store: Store,
    /// The packets' count over every item
    packets: EventCount,
    /// The notes' count over every item
    notes: EventCount,
    /// The packets before the damaged chunk
    before: u64,
    /// The scratch folder the project is in
    _root: tempfile::TempDir,
}

/// The project of [Damaged], its stream file of packets of 200 items damaged in the chunk `pick` chooses from the
/// file's blocks and the byte its follow starts at.
/// A walk starts after a checkpoint, one each `index_bytes` for Some.
fn damaged_follow(index_bytes: Option<u64>, pick: impl Fn(&[(usize, Option<u64>)], usize) -> usize) -> Damaged {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 4);
    o.index.bytes = index_bytes.map_or(o.index.bytes, exact_units::Bytes::new);
    let mut w = begin(root.path(), o);
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let mut n = w.add_events_track(&notes()).expect("track");
    let run = w.id();
    push(&mut h, 0, 200, 0);
    for i in 0..40 {
        n.push(Tick(i), Tick(i), 0, b"n").expect("push");
    }
    n.seal().expect("seal");
    w.project.flush().expect("flush");
    // the writer stops with the run open: a store open to read follows it
    drop((h, n));
    drop(w);
    let project = common::project_path(root.path());
    let whole = Store::open_read(&project, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    // the blocks of each file, as if they followed each other
    let (mut ends, mut base) = (Vec::new(), 0);
    let mut files = Vec::new();
    for path in common::stream_paths(root.path(), run, id(&packets())) {
        base = ends.last().map_or(0, |(end, _)| *end);
        ends.extend(blocks(&path).into_iter().map(|(end, item)| (base + end, item)));
        files.push((base, path));
    }
    let start = whole.stream_follow_start(run, id(&packets()));
    assert!(start.is_some() || common::in_folders(), "a follow after the pieces cut");
    let at = pick(&ends, base + usize::try_from(start.unwrap_or(0)).expect("small"));
    let hurt = ends[at - 1].0;
    let (base, path) = files.iter().rfind(|(base, _)| *base <= hurt).expect("its file");
    let mut bytes = std::fs::read(path).expect("read");
    bytes[hurt - base + 12] ^= 0x5a;
    std::fs::write(path, &bytes).expect("write");

    let r = Store::open_read(&project, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    assert!(r.follow_damage().is_empty(), "the project file is whole: {:?}", r.follow_damage());
    let snap = r.snapshot().expect("snapshot");
    let all = eventfull_time::TickSpan::new(Tick(0), Tick(1_000_000)).expect("a span");
    let count = |t: TrackId| snap.runs[&run].tracks[&t].reads(ChunkCache::process()).expect("reads").count(all).expect("count");
    let (packets, notes) = (count(id(&packets())), count(id(&notes())));
    drop(snap);
    let before = ends[..at].iter().rev().find_map(|(_, e)| *e).unwrap_or(0);
    Damaged { store: r, packets, notes, before, _root: root }
}

crate::common::on_both_layouts! {
/// Damage after the newest checkpoint or close of a followed stream file ends its track there, and that track alone.
fn damage_in_a_followed_stream_file_ends_its_track_alone() {
    let Damaged { packets, notes, before, .. } = damaged_follow(None, |ends, start| {
        ends.iter()
            .position(|(end, item)| item.is_some() && *end > start)
            .expect("a chunk after the follow start")
    });
    assert!(before > 100, "the damage lies in a later piece: {before}");
    assert_eq!(packets.items, before, "the chunks before the damage: {packets:?}");
    assert!(packets.tail_damage_places >= 1, "the damage after the track's end is said: {packets:?}");
    assert_eq!((notes.items, notes.tail_damage_places), (40, 0), "{notes:?}");
}
}

crate::common::on_both_layouts! {
/// Damage before the newest checkpoint or close of a followed stream file, which its index lists, is a chunk that
/// doesn't read, as in a closed run: the open doesn't read the chunks there, and the track goes on after it.
fn damage_before_a_followed_stream_files_follow_start_is_a_chunk_that_does_not_read() {
    let Damaged { store: r, packets: counted, notes: noted, before, _root } = damaged_follow(common::in_folders().then_some(256), |ends, start| {
        let at = ends.iter().position(|(_, e)| *e == Some(96)).expect("a chunk ending at item 96");
        assert!(ends[at].0 < start, "the chunk lies before the follow start");
        at
    });
    assert_eq!(before, 80, "the chunk of items 80 to 96");
    assert_eq!((counted.items, counted.tail_damage_places), (192, 0), "every chunk, by its index: {counted:?}");
    let snap = r.snapshot().expect("snapshot");
    let run = *snap.runs.keys().next().expect("the run");
    let verified = snap.runs[&run].tracks[&id(&packets())]
        .reads(ChunkCache::process())
        .expect("reads")
        .verify(0..200)
        .expect("verify");
    assert_eq!(verified.damaged.len(), 1, "the damaged chunk: {verified:?}");
    assert_eq!((noted.items, noted.tail_damage_places), (40, 0), "{noted:?}");
}
}

crate::common::on_both_layouts! {
fn a_run_stopped_before_its_own_tracks_first_chunk_resumes_the_track() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    // fewer than a chunk: none sealed
    push(&mut h, 0, 10, 0);
    let run = w.id();
    drop(h);
    drop(w);
    ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic())
        .expect("open and recover")
        .close()
        .expect("close");
    let w = InProject::reopen(root.path(), run, options(16, 4)).expect("reopen");
    let number = w.track_number(id(&packets())).expect("the track kept by the run");
    let mut h = w.events(number).expect("its handle");
    // the open items were never logged: the track starts again at its first ordinal
    let written = push(&mut h, 0, 20, 0);
    drop(h);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), written);
}
}

crate::common::on_both_layouts! {
fn a_track_added_again_is_refused_and_keeps_its_stream_file() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 4);
    o.own_chains_max = 2;
    let mut w = begin(root.path(), o);
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    let written = push(&mut h, 0, 40, 0);
    let again = w.add_events_track_with(&packets(), in_own_chain()).expect_err("added before");
    assert!(matches!(again, StoreError::Refused(Refused::TrackNumberTaken { .. })), "{again:?}");
    let n = w.add_events_track_with(&notes(), in_own_chain()).expect("the count given back by the refusal");
    drop((h, n));
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), written);
}
}

crate::common::on_both_layouts! {
fn a_stream_file_cut_before_its_tracks_definition_is_written_anew_by_a_reopen() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = begin(root.path(), options(16, 4));
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("track");
    // a track in the project file keeps the run's clock through the reopen
    let mut n = w.add_events_track(&notes()).expect("track");
    n.push(Tick(0), Tick(0), 0, b"n").expect("push");
    push(&mut h, 0, 40, 0);
    let run = w.id();
    drop((h, n));
    drop(w);
    let stream = common::stream_path(root.path(), run, id(&packets()));
    // its piece head alone
    let (head_end, _) = blocks(&stream)[0];
    std::fs::OpenOptions::new()
        .write(true)
        .open(&stream)
        .expect("open")
        .set_len(head_end as u64)
        .expect("cut");
    ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic())
        .expect("open and recover")
        .close()
        .expect("close");
    let mut o = options(16, 4);
    o.own_chains_max = 1;
    let mut w = InProject::reopen(root.path(), run, o).expect("reopen");
    assert_eq!(w.track_number(id(&packets())), None, "the track's definition lost with the cut");
    let mut h = w.add_events_track_with(&packets(), in_own_chain()).expect("the track again, in a stream file made anew");
    let written = push(&mut h, 0, 30, 0);
    drop(h);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(items(&common::run_reader(root.path(), run), id(&packets())), written);
}
}
