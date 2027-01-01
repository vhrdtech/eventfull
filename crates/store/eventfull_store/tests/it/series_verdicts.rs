//! Series chunks by their verdicts (CORE-79): samples, summary nodes, strict checks and verify answer from what reads
//! found of each chunk's bytes, shared by every reader of the run root, as event reads do. Each test is one rule.

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eventfull_store::{
    ChainReader, ChunkChecks, ChunksExplain, CloseAs, Damage, ReadMode, RunClosed, RunOptions, RunReader, Rung, SummaryRead,
};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, SampleShape};

use crate::common;
use crate::series::{id, series_track, wave_i32};

/// Samples written.
const SAMPLES: usize = 6000;

fn volts() -> ww_tape::TrackDefOwned {
    series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32)),
        Ratio64::new(1000, 1).expect("positive"),
        Magnitude::ONE,
    )
}

/// A run of one i32 series of [SAMPLES] samples in its own chain, chunks of about 500 samples, summary nodes of 64
/// samples at level 0, 1024 at level 1.
fn write(root: &std::path::Path, seed: u64) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    // several summary blocks a level, as small chunks make several chunks
    o.summary_block_bytes = 2048;
    let mut w = common::start(root, seed, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    for part in wave_i32(SAMPLES, 1).chunks(700) {
        w.push_samples(10, part).expect("samples");
    }
    w.close(CloseAs::Closed).expect("close")
}

/// The stream file of [write]'s run while its writer is open, every chunk sealed: one piece being written, whose
/// chunks an open finds by a scan, its final index and stretches not written yet; then the file once closed.
fn write_unfinished(root: &Path, seed: u64) -> (Vec<u8>, Vec<u8>) {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    let mut w = common::start(root, seed, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    for part in wave_i32(SAMPLES, 1).chunks(700) {
        w.push_samples(10, part).expect("samples");
    }
    w.seal_all().expect("seal");
    let path = common::stream_path(root, w.id(), id(&volts()));
    let unfinished = std::fs::read(&path).expect("stream file");
    w.close(CloseAs::Closed).expect("close");
    (unfinished, std::fs::read(&path).expect("stream file"))
}

fn open(root: &Path, done: &RunClosed, mode: ReadMode) -> RunReader {
    RunReader::open(&common::project_path(root), done.id, mode).expect("open")
}

fn chain(r: &RunReader) -> &ChainReader<eventfull_store::ProjectPieces> {
    &r.streams[&id(&volts())]
}

/// Flip a byte `from_end` bytes before the end of chunk `k`'s block (a large one: in its head), keeping the file's
/// change time as bit rot does; the chunk's first sample and its damage.
fn rot(root: &Path, done: &RunClosed, k: usize, from_end: bool) -> (u64, Damage) {
    let r = open(root, done, ReadMode::Prefix);
    let c = chain(&r).chunks(id(&volts())).expect("the chain reads")[k];
    let at = chain(&r).pieces()[c.piece];
    let path = &common::stream_path(root, done.id, id(&volts()));
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    let byte = if from_end { c.offset + u64::from(c.len) - 8 } else { c.offset + 12 };
    bytes[byte as usize] ^= 0x20;
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
    (
        c.first_item,
        Damage::new(at.source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.first_item + c.count),
    )
}

fn summaries(r: &RunReader, checks: ChunkChecks) -> SummaryRead {
    chain(r)
        .series_reads(id(&volts()))
        .expect("a series")
        .with_checks(checks)
        .summaries(0, 0..SAMPLES as u64)
        .expect("summaries")
}

fn chunks(r: &RunReader) -> u32 {
    chain(r).chunks(id(&volts())).expect("the chain reads").len() as u32
}

crate::common::on_both_layouts! {
/// A summary before any read takes every chunk under it unread; a samples read that finds a chunk bad stops there,
/// and from then on the summary gives the damage at every level, for this reader and a new one on the root, without
/// reading a chunk. Fails with summaries not asking the verdicts, or unread not counted.
fn a_summary_gives_the_damage_samples_found() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 1);
    let (first, bad) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let before = summaries(&r, ChunkChecks::Overview);
    assert_eq!((before.stopped, before.unread), (None, chunks(&r)), "nothing read yet");
    let read = chain(&r).samples::<i32>(id(&volts()), None).expect("samples");
    assert_eq!(read.stopped, Some(bad));
    let after = summaries(&r, ChunkChecks::Overview);
    assert_eq!(after.stopped, Some(bad));
    assert!(after.nodes.iter().all(|n| n.first_item + n.items <= first), "no node over the chunk found bad");
    assert_eq!(after.unread, 0, "the chunks before it were read");
    let level1 = chain(&r).series_summaries(id(&volts()), 1, 0..SAMPLES as u64).expect("level 1");
    assert_eq!(level1.stopped, Some(bad), "at every level");
    let again = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(summaries(&again, ChunkChecks::Overview).stopped, Some(bad), "a new reader of the root");
}
}

crate::common::on_both_layouts! {
/// A strict summary checks the chunks under it first: the damage at once, nothing unread. Fails with Strict not
/// checking.
fn a_strict_summary_checks_its_chunks_first() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 2);
    let (_, bad) = rot(root.path(), &done, 5, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let strict = summaries(&r, ChunkChecks::Strict);
    assert_eq!((strict.stopped, strict.unread), (Some(bad), 0));
}
}

crate::common::on_both_layouts! {
/// A verify is a check now: chunks read well before are read again from their file, so bytes gone bad since are
/// found, and samples and summaries give the damage after. Fails with verify reading only unverified chunks.
fn a_verify_finds_a_series_chunk_gone_bad_after_a_good_read() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 3);
    let r = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, None);
    assert_eq!(summaries(&r, ChunkChecks::Overview).unread, 0, "every chunk read");
    let (_, bad) = rot(root.path(), &done, 2, true);
    let reads = chain(&r).series_reads(id(&volts())).expect("a series");
    let v = reads.verify(0..SAMPLES as u64).expect("verify");
    assert_eq!((v.checked, v.damaged), (chunks(&r) as usize, vec![bad]));
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    assert_eq!(summaries(&r, ChunkChecks::Overview).stopped, Some(bad));
}
}

/// Chunk `bad` (samples `held`), bad in a way only a read finds: unread to an overview of a fresh reader, which reads
/// no chunk; damage to every shape of that reader once `find` read it, and to a second reader without a read.
fn unread_until_found(root: &Path, done: &RunClosed, held: &Range<u64>, bad: Damage, find: impl Fn(&RunReader)) {
    let all = 0..SAMPLES as u64;
    let r = open(root, done, ReadMode::Prefix);
    for level in 0..2 {
        let s = summ(&r, level, all.clone(), ChunkChecks::Overview);
        assert_eq!(s.stopped, None, "level {level}: no read found it yet");
        assert_eq!(s.unread, chunks(&r), "level {level}: every chunk unread");
    }
    find(&r);
    let r2 = open(root, done, ReadMode::Prefix);
    for (who, r) in [("the finder", &r), ("a second reader", &r2)] {
        for level in 0..2 {
            for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
                let s = summ(r, level, all.clone(), checks);
                assert_eq!(s.stopped, Some(bad), "{who} level {level} {checks:?}");
                assert!(!over(&s, held), "{who} level {level}");
            }
        }
        let reads = chain(r).series_reads(id(&volts())).expect("a series");
        assert_eq!(reads.verify(held.clone()).expect("verify").damaged, vec![bad], "{who}");
        assert_eq!(chain(r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad), "{who}");
    }
}

crate::common::on_both_layouts! {
/// A chunk whose head doesn't read is unread to an overview until a read finds it. A closed piece's timeline takes
/// every chunk by the piece's stretches, its first too, and the samples read finds it (TL-98). Every shape and reader
/// gives it after. Fails with the finding not recorded.
fn a_head_gone_bad_shows_in_summaries_once_found() {
    for k in [0, 4] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write(root.path(), 4);
        let (_, bad) = rot(root.path(), &done, k, false);
        let c = chain(&open(root.path(), &done, ReadMode::Prefix)).chunks(id(&volts())).unwrap()[k];
        let held = c.first_item..c.first_item + c.count;
        unread_until_found(root.path(), &done, &held, bad, |r| {
            let (_, damage) = chain(r).series_timeline(id(&volts())).expect("timeline");
            assert_eq!(damage, [], "chunk {k}: taken by the stretches");
            assert_eq!(chain(r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad), "chunk {k}");
        });
    }
}
}

crate::common::on_both_layouts! {
/// A salvaging read finds chunks by their blocks: one whose head went bad is none it can read, and the nodes over its
/// samples are left out with them, uncovered; the nodes around it stay. Fails with a salvaging summary keeping nodes
/// over samples no chunk holds.
fn a_salvaging_summary_reads_around_a_lost_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 5);
    let (first, _) = rot(root.path(), &done, 4, false);
    let r = open(root.path(), &done, ReadMode::Salvage);
    let read = chain(&r).samples::<i32>(id(&volts()), None).expect("samples");
    assert!(
        read.runs
            .iter()
            .all(|run| run.first_index + run.values.len() as u64 <= first || run.first_index > first)
    );
    let s = summaries(&r, ChunkChecks::Overview);
    assert!(s.uncovered.iter().any(|u| u.contains(&first)), "{:?}", s.uncovered);
    assert!(s.nodes.iter().all(|n| !(n.first_item..n.first_item + n.items).contains(&first)));
    assert!(s.nodes.iter().any(|n| n.first_item > first), "the nodes past it stay");
}
}

crate::common::on_both_layouts! {
/// A salvaging reader that listed a chunk whose head then went bad finds nothing to salvage: the chunk is damaged, its
/// nodes left out, its samples uncovered and its damage skipped. Fails with salvaging summaries not leaving out the
/// nodes over damaged chunks.
fn a_salvaging_summary_leaves_out_a_chunk_found_damaged() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 7);
    let r = open(root.path(), &done, ReadMode::Salvage);
    assert_eq!(summaries(&r, ChunkChecks::Overview).skipped, [] as [eventfull_store::Damage; 0]);
    let (first, bad) = rot(root.path(), &done, 4, false);
    let s = summaries(&r, ChunkChecks::Strict);
    assert_eq!(s.skipped, vec![bad]);
    assert!(s.uncovered.iter().any(|u| u.contains(&first)), "{:?}", s.uncovered);
    assert!(s.nodes.iter().all(|n| !(n.first_item..n.first_item + n.items).contains(&first)));
    assert!(s.nodes.iter().any(|n| n.first_item > first), "the nodes past it stay");
    assert_eq!(s.unread, 0);
}
}

crate::common::on_both_layouts! {
/// The rule holds per piece-file generation: a run whose series files are replaced by a good copy is read anew,
/// samples and summaries alike. Fails with series verdicts kept past their files.
fn a_series_restored_from_a_good_copy_is_read_anew() {
    let (root, other) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let done = write(root.path(), 6);
    let (_, bad) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    let good = write(other.path(), 6);
    let from = &good.streams[&id(&volts())];
    let to = &done.streams[&id(&volts())];
    for (f, t) in from.iter().zip(to) {
        let aside = t.path.as_ref().expect("a file").with_extension("tmp");
        std::fs::copy(f.path.as_ref().expect("a file"), &aside).expect("copy");
        std::fs::rename(&aside, t.path.as_ref().expect("a file")).expect("rename");
    }
    let again = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(summaries(&again, ChunkChecks::Overview).stopped, None);
    assert_eq!(chain(&again).samples::<i32>(id(&volts()), None).expect("samples").stopped, None);
    assert_eq!(summaries(&r, ChunkChecks::Overview).stopped, Some(bad), "the reader of the old files keeps theirs");
}
}

/// The summaries of `range` at `level`.
fn summ(r: &RunReader, level: u8, range: Range<u64>, checks: ChunkChecks) -> SummaryRead {
    chain(r)
        .series_reads(id(&volts()))
        .expect("a series")
        .with_checks(checks)
        .summaries(level, range)
        .expect("summaries")
}

/// Whether the nodes of `s`, cut to `range`, and its uncovered parts tile `range` end to end, none twice.
fn tiles(s: &SummaryRead, range: &Range<u64>) -> bool {
    let mut parts: Vec<Range<u64>> = s
        .nodes
        .iter()
        .map(|n| n.first_item.max(range.start)..(n.first_item + n.items).min(range.end))
        .chain(s.uncovered.iter().cloned())
        .collect();
    parts.sort_by_key(|p| p.start);
    let mut at = range.start;
    for p in parts {
        if p.start != at {
            return false;
        }
        at = p.end;
    }
    at == range.end
}

/// Whether a node of `s` lies over samples `bad`.
fn over(s: &SummaryRead, bad: &Range<u64>) -> bool {
    s.nodes.iter().any(|n| n.first_item < bad.end && bad.start < n.first_item + n.items)
}

/// Write chunk `k` again as `change` makes its head and the kind of its samples column, its length and CRCs good
/// and the file's change time kept: bytes that pass their check and say something else. The chunk's samples and
/// damage.
fn rewrite(
    root: &Path,
    done: &RunClosed,
    k: usize,
    change: impl FnOnce(&mut ww_tape::ChunkHead, &mut ww_tape::ColumnKind),
) -> (Range<u64>, Damage) {
    let r = open(root, done, ReadMode::Prefix);
    let c = chain(&r).chunks(id(&volts())).expect("the chain reads")[k];
    let at = chain(&r).pieces()[c.piece];
    let path = &common::stream_path(root, done.id, id(&volts()));
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    let place = (c.offset) as usize..(c.offset + u64::from(c.len)) as usize;
    let old = bytes[place.clone()].to_vec();
    let block = ww_tape::Block::read(&old).expect("a good block");
    let chunk = block.chunk().expect("a chunk");
    let mut head = chunk.head();
    let mut kind = ww_tape::ColumnKind::Samples;
    change(&mut head, &mut kind);
    let columns: Vec<(ww_tape::ColumnSpec, &[u8])> = chunk
        .columns()
        .map(|col| {
            let k = if col.kind == ww_tape::ColumnKind::Samples { kind } else { col.kind };
            (
                ww_tape::ColumnSpec {
                    kind: k,
                    codec: col.codec,
                    param: col.param,
                    len: col.bytes.len(),
                },
                col.bytes,
            )
        })
        .collect();
    let specs: Vec<ww_tape::ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
    let padding = old.len() - ww_tape::chunk::chunk_len(&head, &specs, 0);
    let mut new = vec![0; old.len()];
    let id_ = ww_tape::BlockId::new(block.session, block.seq);
    assert_eq!(ww_tape::chunk::write_chunk(&mut new, id_, &head, &columns, padding).expect("written"), old.len());
    bytes[place].copy_from_slice(&new);
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
    (
        c.first_item..c.first_item + c.count,
        Damage::new(at.source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.first_item + c.count),
    )
}

crate::common::on_both_layouts! {
/// Round 6, S1: a query judges only the chunks of its range, at every level. Chunk 3's samples found bad, the
/// ranges ending where it starts and starting where it ends read whole: no stop, as samples there give none, the
/// edge node over chunk 3 left out and its part of the range uncovered. Fails with summaries judging the chunks
/// under the whole span of their nodes.
fn an_edge_node_over_damage_past_the_range_gives_its_part_uncovered() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 21);
    let (first, bad) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let end = first + chain(&r).chunks(id(&volts())).unwrap()[3].count;
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), Some(first..end)).expect("samples").stopped, Some(bad));
    for range in [first.saturating_sub(600)..first, end..end + 600] {
        assert_eq!(chain(&r).samples::<i32>(id(&volts()), Some(range.clone())).expect("samples").stopped, None);
        for level in 0..2 {
            let s = summ(&r, level, range.clone(), ChunkChecks::Overview);
            assert_eq!(s.stopped, None, "{range:?} level {level}");
            assert!(tiles(&s, &range), "{range:?} level {level}: {s:?}");
            assert!(!over(&s, &(first..end)), "{range:?} level {level}");
        }
    }
    let s = summ(&r, 1, first.saturating_sub(600)..first, ChunkChecks::Overview);
    assert!(!s.uncovered.is_empty(), "the level 1 node over chunk 3 reaches into the range");
}
}

crate::common::on_both_layouts! {
/// Round 6, S2: a salvaging read leaves out the nodes over a chunk it salvaged, as event reads do: they show the
/// writer's summary of samples the bytes no longer hold whole. Fails with salvaging summaries keeping nodes over
/// salvaged chunks.
fn a_salvaging_summary_leaves_out_nodes_over_a_salvaged_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 22);
    let (first, _) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Salvage);
    let end = first + chain(&r).chunks(id(&volts())).unwrap()[3].count;
    let read = chain(&r).samples::<i32>(id(&volts()), Some(first..end)).expect("samples");
    assert!(read.runs.iter().any(|run| run.suspect), "salvaged");
    for range in [first.saturating_sub(600)..first, 0..SAMPLES as u64] {
        for level in 0..2 {
            let s = summ(&r, level, range.clone(), ChunkChecks::Overview);
            assert!(!over(&s, &(first..end)), "{range:?} level {level}");
            assert!(tiles(&s, &range), "{range:?} level {level}: {s:?}");
            assert!(s.skipped.is_empty(), "a salvaged chunk is no damage");
        }
    }
}
}

crate::common::on_both_layouts! {
/// Round 6, S5: a salvaging read with a damaged chunk just past its range gives no damage and the range tiled,
/// the edge node's part uncovered. Fails with the uncovered part of an edge node taken from the damaged chunk.
fn a_damaged_chunk_past_a_salvaging_range_leaves_it_tiled() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 23);
    let r = open(root.path(), &done, ReadMode::Salvage);
    let (first, bad) = rot(root.path(), &done, 3, false);
    let end = first + chain(&r).chunks(id(&volts())).unwrap()[3].count;
    let v = chain(&r).series_reads(id(&volts())).expect("a series").verify(first..end).expect("verify");
    assert_eq!(v.damaged, vec![bad]);
    let range = first.saturating_sub(600)..first;
    let s = summ(&r, 1, range.clone(), ChunkChecks::Overview);
    assert!(s.skipped.is_empty(), "the damage is past the range");
    assert!(tiles(&s, &range), "{s:?}");
    assert!(!s.uncovered.is_empty() && !over(&s, &(first..end)));
}
}

/// The piece files of the volts chain, read into memory, chunk `k`'s head hurt in the next `hurt` reads that
/// cover it: bytes bad in flight, good on the disk.
struct Flaky {
    pieces: Vec<Arc<[u8]>>,
    at: (usize, u64),
    hurt: Arc<AtomicUsize>,
}

struct FlakySource {
    bytes: Arc<[u8]>,
    at: Option<u64>,
    hurt: Arc<AtomicUsize>,
}

impl ww_tape::reader::ByteSource for FlakySource {
    type Error = std::io::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.bytes.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        let from = offset as usize;
        buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
        // one reader at a time in the test: a load and a sub are one step
        if let Some(at) = self.at.filter(|at| (offset..offset + buf.len() as u64).contains(at))
            && self.hurt.load(Ordering::Relaxed) > 0
        {
            self.hurt.fetch_sub(1, Ordering::Relaxed);
            buf[(at - offset) as usize] ^= 0x20;
        }
        Ok(())
    }
}

impl eventfull_store::PieceSources for Flaky {
    type Error = std::io::Error;
    type Source = FlakySource;

    fn count(&self) -> usize {
        self.pieces.len()
    }

    fn open(&self, i: usize) -> Result<Arc<FlakySource>, eventfull_store::StoreError> {
        Ok(Arc::new(FlakySource {
            bytes: Arc::clone(&self.pieces[i]),
            at: (self.at.0 == i).then_some(self.at.1),
            hurt: Arc::clone(&self.hurt),
        }))
    }
}

crate::common::on_both_layouts! {
/// Round 6, S3: a chunk head that doesn't read while the timeline is built goes through the one check, which reads
/// the chunk again before it records anything: a head hurt in flight leaves no verdict and the timeline takes the
/// head; one bad on the disk is Failed. The chunk is the first of a piece being written, whose head the timeline reads
/// (TL-98). Fails with the timeline recording Failed from its own read.
fn a_head_hurt_in_flight_is_no_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let (unfinished, _) = write_unfinished(root.path(), 24);
    let r = common::from_bytes(vec![unfinished.clone()], ReadMode::Prefix).expect("open");
    let c = r.chunks(id(&volts())).unwrap()[0];
    let at = r.pieces()[c.piece];
    let hurt = Arc::new(AtomicUsize::new(0));
    let flaky = Flaky {
        pieces: vec![Arc::from(unfinished)],
        at: (at.source, c.offset + 12),
        hurt: Arc::clone(&hurt),
    };
    let reader = ChainReader::open(flaky, ReadMode::Prefix).expect("open");
    hurt.store(2, Ordering::Relaxed);
    let (_, damage) = reader.series_timeline(id(&volts())).expect("timeline");
    assert!(hurt.load(Ordering::Relaxed) < 2, "the head read was hurt");
    assert_eq!(damage, vec![], "read again, the head is good");
    let s = reader
        .series_reads(id(&volts()))
        .expect("a series")
        .summaries(0, 0..SAMPLES as u64)
        .expect("summaries");
    assert_eq!(s.stopped, None);
    assert_eq!(reader.samples::<i32>(id(&volts()), None).expect("samples").stopped, None);
}
}

crate::common::on_both_layouts! {
/// Round 6, S4 and round 7: a chunk the series timeline refuses (here a grid that is not its neighbours') is a
/// verdict like any other: unread to an overview, which reads no chunk, until a timeline is built for a samples read;
/// the refusal, the chunk's bytes checked first, then fails it for every shape and reader. Fails with the refusal not
/// recorded, or with summaries building the timeline.
fn a_chunk_the_timeline_refuses_is_damage_to_every_read() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 25);
    let (held, bad) = rewrite(root.path(), &done, 3, |head, _| {
        let g = head.grid.as_mut().expect("a series chunk has a grid");
        g.grid_tick += 1;
    });
    unread_until_found(root.path(), &done, &held, bad, |r| {
        assert_eq!(chain(r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    });
}
}

crate::common::on_both_layouts! {
/// Round 7: an overview of a fresh reader over the whole track, at either level, reads no byte of any chunk: summary
/// blocks and verdicts only, however long the track; a strict summary and a verify of one chunk's samples read that
/// chunk and the heads before it (the timeline to the range's end), no other body and nothing after. Fails with an
/// overview reading chunk heads or bodies, or strict or verify reading bodies past their range.
fn an_overview_reads_no_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 29);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let refs = chain(&r).chunks(id(&volts())).unwrap().to_vec();
    let pieces = chain(&r).pieces().to_vec();
    let files = &done.streams[&id(&volts())];
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = Counted {
        pieces: files
            .iter()
            .map(|f| Arc::from(std::fs::read(f.path.as_ref().expect("a file")).expect("piece")))
            .collect(),
        chunks: Arc::new(Mutex::new(
            refs.iter().map(|c| (pieces[c.piece].source, c.offset..c.offset + u64::from(c.len))).collect(),
        )),
        reads: Arc::clone(&reads),
    };
    let counted_chunks = Arc::clone(&counted.chunks);
    let reader = ChainReader::open(counted, ReadMode::Prefix).expect("open");
    reads.store(0, Ordering::Relaxed);
    for level in 0..2 {
        let s = reader
            .series_reads(id(&volts()))
            .expect("a series")
            .summaries(level, 0..SAMPLES as u64)
            .expect("summaries");
        assert_ne!(s.nodes, [] as [eventfull_store::SummaryNode; 0]);
        assert_eq!(s.unread as usize, refs.len());
    }
    assert_eq!(reads.load(Ordering::Relaxed), 0, "chunk reads made by an overview");
    // counted now: the bodies of the chunks before 5 (their heads judge 5's grid) and all of each chunk after it
    let bytes: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("piece")).collect();
    let outside: Vec<(usize, Range<u64>)> = refs
        .iter()
        .enumerate()
        .filter(|(k, _)| *k != 5)
        .map(|(k, c)| {
            let source = pieces[c.piece].source;
            let at = c.offset as usize;
            let head = ww_tape::ChunkHead::head_len(&bytes[source][at..at + ww_tape::CHUNK_HEAD_PREFIX]).expect("a head") as u64;
            let from = if k < 5 { c.offset + head } else { c.offset };
            (source, from..c.offset + u64::from(c.len))
        })
        .collect();
    *counted_chunks.lock().expect("no panic holds it") = outside;
    let five = refs[5].first_item..refs[5].first_item + refs[5].count;
    let strict = reader
        .series_reads(id(&volts()))
        .expect("a series")
        .with_checks(ChunkChecks::Strict)
        .summaries(0, five.clone());
    assert_eq!(strict.expect("summaries").unread, 0);
    let v = reader.series_reads(id(&volts())).expect("a series").verify(five).expect("verify");
    assert_eq!(v.checked, 1);
    assert_eq!(
        reads.load(Ordering::Relaxed),
        0,
        "bytes past the range read by strict or verify, heads before it aside"
    );
    *counted_chunks.lock().expect("no panic holds it") =
        refs.iter().map(|c| (pieces[c.piece].source, c.offset..c.offset + u64::from(c.len))).collect();
    reader.samples::<i32>(id(&volts()), Some(0..10)).expect("samples");
    assert!(reads.load(Ordering::Relaxed) > 0, "the count sees chunk reads");
}
}

/// The chunks whose reads are counted: (source, bytes).
pub(crate) type Watched = Arc<Mutex<Vec<(usize, Range<u64>)>>>;

/// Piece files read into memory, counting the reads that touch a chunk's bytes.
pub(crate) struct Counted {
    pub(crate) pieces: Vec<Arc<[u8]>>,
    pub(crate) chunks: Watched,
    pub(crate) reads: Arc<AtomicUsize>,
}

pub(crate) struct CountedSource {
    bytes: Arc<[u8]>,
    source: usize,
    chunks: Watched,
    reads: Arc<AtomicUsize>,
}

impl ww_tape::reader::ByteSource for CountedSource {
    type Error = std::io::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.bytes.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        let from = offset as usize;
        buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
        let end = offset + buf.len() as u64;
        let chunks = self.chunks.lock().expect("no panic holds it");
        if chunks.iter().any(|(s, c)| *s == self.source && c.start < end && offset < c.end) {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

impl eventfull_store::PieceSources for Counted {
    type Error = std::io::Error;
    type Source = CountedSource;

    fn count(&self) -> usize {
        self.pieces.len()
    }

    fn open(&self, i: usize) -> Result<Arc<CountedSource>, eventfull_store::StoreError> {
        Ok(Arc::new(CountedSource {
            bytes: Arc::clone(&self.pieces[i]),
            source: i,
            chunks: Arc::clone(&self.chunks),
            reads: Arc::clone(&self.reads),
        }))
    }
}

crate::common::on_both_layouts! {
/// A series' timeline reads no chunk head in a closed piece, whose stretches give the grids, and a head per grid in a
/// piece being written: a chunk that goes on from its grid by its index entry ([ww_tape::GridFollow]) is taken unread,
/// and the heads read are those of the grid starts and of each piece's first chunk. Fails with a head read per chunk,
/// or with a closed piece's heads read (TL-98).
fn a_timeline_reads_a_head_per_grid_not_per_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    let mut w = common::start(root.path(), 50, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let grids = 3;
    for g in 0..grids {
        if g > 0 {
            w.series_gap(10, Tick(g * 100_000_000)).expect("gap");
        }
        for part in wave_i32(SAMPLES, 1).chunks(700) {
            w.push_samples(10, part).expect("samples");
        }
    }
    w.seal_all().expect("seal");
    let path = common::stream_path(root.path(), w.id(), id(&volts()));
    let unfinished = std::fs::read(&path).expect("stream file");
    let done = w.close(CloseAs::Closed).expect("close");
    let closed = std::fs::read(&path).expect("stream file");
    for (bytes, closed) in [(unfinished, false), (closed, true)] {
        let bytes: Arc<[u8]> = Arc::from(bytes);
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Counted {
            chunks: Arc::new(Mutex::new(vec![(0, 0..bytes.len() as u64)])),
            pieces: vec![bytes],
            reads: Arc::clone(&reads),
        };
        let chain = ChainReader::open_as(counted, ReadMode::Prefix, eventfull_store::TrackOwner::Of(done.id.to_tape())).expect("open");
        let chunks = chain.chunks(id(&volts())).unwrap();
        let heads = chunks
            .iter()
            .enumerate()
            .filter(|(k, c)| c.grid_start || k.checked_sub(1).is_none_or(|b| chunks[b].piece != c.piece))
            .count();
        assert!(chunks.len() > 10 * heads, "{} chunks, {heads} heads due", chunks.len());
        reads.store(0, Ordering::Relaxed);
        let (timeline, damage) = chain.series_timeline(id(&volts())).expect("timeline");
        assert!(damage.is_empty(), "{damage:?}");
        assert_eq!(timeline.stretches().len(), grids as usize);
        // a head is two reads: its prefix, then the head
        let due = if closed { 0 } else { 2 * heads };
        assert_eq!(reads.load(Ordering::Relaxed), due, "{} chunks, closed {closed}", chunks.len());
    }
}
}

crate::common::on_both_layouts! {
/// Round 8: a strict summary or a verify pays for what its range needs, the timeline up to its end included: over a
/// chunk the timeline refuses (good CRCs, grid off), before any samples read, it gives the damage, and every later
/// read agrees. Fails with strict or verify not building the timeline.
fn strict_and_verify_find_a_refusal_before_any_samples_read() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 30);
    let (held, bad) = rewrite(root.path(), &done, 3, |head, _| {
        let g = head.grid.as_mut().expect("a series chunk has a grid");
        g.grid_tick += 1;
    });
    let r = open(root.path(), &done, ReadMode::Prefix);
    let s = summ(&r, 0, held.clone(), ChunkChecks::Strict);
    assert_eq!(s.stopped, Some(bad), "strict finds the refusal");
    assert_eq!(summ(&r, 1, 0..SAMPLES as u64, ChunkChecks::Overview).stopped, Some(bad), "and it is kept");
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), Some(held.clone())).expect("samples").stopped, Some(bad));
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 31);
    let (held, bad) = rewrite(root.path(), &done, 3, |head, _| {
        let g = head.grid.as_mut().expect("a series chunk has a grid");
        g.grid_tick += 1;
    });
    let r = open(root.path(), &done, ReadMode::Prefix);
    let v = chain(&r).series_reads(id(&volts())).expect("a series").verify(held.clone()).expect("verify");
    assert_eq!(v.damaged, vec![bad], "verify finds the refusal");
    assert_eq!(
        summ(&open(root.path(), &done, ReadMode::Prefix), 0, held, ChunkChecks::Overview).stopped,
        Some(bad),
        "a second reader"
    );
}
}

crate::common::on_both_layouts! {
/// A series chunk whose bytes pass their check but hold no samples column is not the index's chunk: samples stop
/// there, and summaries give it once a read found it. Fails with the check taking any series chunk.
fn a_series_chunk_without_a_samples_column_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 26);
    let (held, bad) = rewrite(root.path(), &done, 3, |_, kind| *kind = ww_tape::ColumnKind::Other(200));
    let r = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    let s = summ(&r, 1, 0..SAMPLES as u64, ChunkChecks::Overview);
    assert_eq!(s.stopped, Some(bad));
    assert!(!over(&s, &held));
}
}

crate::common::on_both_layouts! {
/// A run found damaged, then its folder deleted and the run written again: the new files are read as they are.
/// Fails with series verdicts kept past a run folder made again.
fn a_series_run_written_again_starts_without_verdicts() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 27);
    let (_, bad) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    drop(r);
    std::fs::remove_file(common::project_path(root.path())).expect("rm");
    std::fs::remove_dir_all(eventfull_store::layout::files_dir(&common::project_path(root.path()))).expect("rm");
    let again = write(root.path(), 27);
    assert_eq!(again.id, done.id, "the same run");
    let r = open(root.path(), &again, ReadMode::Prefix);
    assert_eq!(summaries(&r, ChunkChecks::Overview).stopped, None);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, None);
}
}

crate::common::on_both_layouts! {
/// Three channels per sample: a chunk whose samples went bad stops samples and summaries alike, at the chunk
/// verify finds. Fails with lanes miscounted in the chunks' samples.
fn a_multi_channel_chunk_gone_bad_is_found_by_every_read() {
    let root = tempfile::tempdir().expect("scratch");
    let def = series_track(
        10,
        1,
        "adc.xyz",
        SampleShape::new(ww_tape::ElementDesc::of(Element::I32), 3),
        Ratio64::new(1000, 1).expect("positive"),
        Magnitude::ONE,
    );
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    let mut w = common::start(root.path(), 28, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let values = wave_i32(3 * 2000, 3);
    for part in values.chunks(3 * 300) {
        w.push_samples(10, part).expect("samples");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    fn chain<'r>(r: &'r RunReader, def: &ww_tape::TrackDefOwned) -> &'r ChainReader<eventfull_store::ProjectPieces> {
        &r.streams[&id(def)]
    }
    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = chain(&r, &def).chunks(id(&def)).unwrap()[2];
    let at = chain(&r, &def).pieces()[c.piece];
    let bad = Damage::new(at.source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.first_item + c.count);
    let path = &done.streams[&id(&def)][at.source].path.as_ref().expect("a file");
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
    let r = open(root.path(), &done, ReadMode::Prefix);
    let read = chain(&r, &def).samples::<i32>(id(&def), None).expect("samples");
    assert_eq!(read.stopped, Some(bad));
    let got: Vec<i32> = read.runs.iter().flat_map(|run| run.values.clone()).collect();
    assert_eq!(&got[..], &values[..3 * c.first_item as usize], "every channel of the samples before it");
    let reads = chain(&r, &def).series_reads(id(&def)).expect("a series");
    assert_eq!(reads.summaries(0, 0..2000).expect("summaries").stopped, Some(bad));
    assert_eq!(reads.verify(0..2000).expect("verify").damaged, vec![bad]);
}
}

crate::common::on_both_layouts! {
/// CORE-80: a series' residency, one column per chunk: unread until a read, on disk and checked after one
/// (no cache keeps series chunks), damaged once found, for every reader; all in RAM when the pieces are in memory.
/// Each change of verdicts moves the version.
fn series_residency_shows_what_reads_found() {
    use eventfull_store::Residency::{self, *};
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 32);
    let (_, bad) = rot(root.path(), &done, 3, true);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let refs = chain(&r).chunks(id(&volts())).unwrap().to_vec();
    // a column over each chunk's own samples
    let states = |reads: &eventfull_store::SeriesReads<'_, _>| -> Vec<Residency> {
        refs.iter()
            .map(|c| reads.residency(c.first_item..c.first_item + c.count, 1).columns[0].state())
            .collect()
    };
    let reads = chain(&r).series_reads(id(&volts())).expect("a series");
    let before = reads.residency(0..SAMPLES as u64, 7);
    assert!(before.columns.iter().all(|c| c.state() == Unread), "{:?}", before.columns);
    let end = refs[1].first_item + refs[1].count;
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), Some(0..end)).expect("samples").stopped, None);
    assert_eq!(chain(&r).samples::<i32>(id(&volts()), None).expect("samples").stopped, Some(bad));
    let after = reads.residency(0..SAMPLES as u64, 7);
    assert_ne!(after.version, before.version);
    let got = states(&reads);
    assert_eq!(&got[..4], &[Disk, Disk, Disk, Damaged], "read good, then the bad chunk: {got:?}");
    assert!(got[4..].iter().all(|s| *s == Unread), "{got:?}");
    let other = open(root.path(), &done, ReadMode::Prefix);
    assert_eq!(states(&chain(&other).series_reads(id(&volts())).expect("a series")), got, "a second reader");
    let bytes: Vec<Vec<u8>> = done.streams[&id(&volts())]
        .iter()
        .map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("piece"))
        .collect();
    let mem = common::from_bytes(bytes, ReadMode::Prefix).expect("open");
    let in_mem = mem.series_reads(id(&volts())).expect("a series");
    let all: Vec<Residency> = in_mem.residency(0..SAMPLES as u64, 9).columns.iter().map(|c| c.state()).collect();
    assert_eq!(all, vec![Ram; 9], "pieces in memory");
}
}

mod every_shape {
    //! Every series query shape against a model that knows only which chunks' bytes are bad and which chunks a read
    //! checked, independent of the verdict table.

    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;

    /// A query of the sequence, by a reader of the two.
    #[derive(Debug, Clone)]
    enum Op {
        Samples(Range<u64>),
        Summaries {
            level: u8,
            range: Range<u64>,
            strict: bool,
        },
        Verify(Range<u64>),
        /// Bit rot in chunk `k`: its bytes go bad, the file's change time stays
        Rot(usize),
        /// The reader opened again on the root
        Reopen,
    }

    fn range() -> impl Strategy<Value = Range<u64>> {
        (0..SAMPLES as u64, 1..SAMPLES as u64).prop_map(|(a, n)| a..(a + n).min(SAMPLES as u64))
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => range().prop_map(Op::Samples),
            4 => (0u8..2, range(), any::<bool>()).prop_map(|(level, range, strict)| Op::Summaries { level, range, strict }),
            2 => range().prop_map(Op::Verify),
            2 => (0usize..12).prop_map(Op::Rot),
            1 => Just(Op::Reopen),
        ]
    }

    /// What the model knows: the chunks (first item, end, damage), whose bytes are bad, which a read found bad, which
    /// a read checked and found good, and which samples keep parsed: the readers of a root keep the chunks their
    /// samples read in one cache, and read a chunk kept there from its copy, finding no rot since.
    struct Model {
        chunks: Vec<(u64, u64, Damage)>,
        rotten: BTreeSet<usize>,
        found: BTreeSet<usize>,
        good: BTreeSet<usize>,
        kept: BTreeSet<usize>,
    }

    impl Model {
        fn overlapping(&self, r: &Range<u64>) -> Vec<usize> {
            (0..self.chunks.len()).filter(|&k| self.chunks[k].0 < r.end && r.start < self.chunks[k].1).collect()
        }

        /// Whether a strict summary or a verify found `range` clean, with no bit rot since.
        fn cleared(clean: &[(Range<u64>, usize)], range: &Range<u64>, rots: usize) -> bool {
            clean.iter().any(|(r, at)| *at == rots && r.start <= range.start && range.end <= r.end)
        }

        /// Samples over chunks `under`, in order: a chunk kept parsed is read from its copy, any other from its bytes,
        /// then kept; the first found bad stops it.
        fn samples(&mut self, under: &[usize]) -> Option<usize> {
            for &k in under {
                if !self.kept.contains(&k) {
                    self.read(k);
                }
                if self.found.contains(&k) {
                    return Some(k);
                }
                self.kept.insert(k);
            }
            None
        }

        /// A read of chunk `k`'s bytes, unless found bad already: what it finds.
        fn read(&mut self, k: usize) {
            if self.found.contains(&k) {
                return;
            }
            if self.rotten.contains(&k) {
                self.found.insert(k);
                self.good.remove(&k);
            } else {
                self.good.insert(k);
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

        /// Samples (stopping at the first chunk found bad, its samples before it as written), summaries of two levels
        /// in either check mode (judging only the range's chunks: stopping there too, a strict one where samples do;
        /// no node over a chunk found bad, wherever it lies; nodes and uncovered parts tiling the range to the stop;
        /// unread the range's chunks under the nodes no read checked), verify (every chunk read again) and bit rot between them, over two readers of one root and
        /// readers opened again: each answer is the model's, whichever reader asks and in whatever order. Fails with
        /// summaries not asking verdicts, unread miscounted, strict not checking, verify skipping intact chunks, or
        /// readers of one root not sharing, or summaries judging chunks past the range. A chunk the timeline refuses
        /// (good bytes, grid off) is found by a read of its bytes, its head held to the grid the timeline took from
        /// the piece's stretches, as a rotten one is: samples, strict, verify (TL-98). After a strict
        /// summary or a verify finds a range clean, no read over it gives damage unless bytes rotted since they were
        /// last checked.
        #[test]
        fn every_series_shape_answers_as_the_model(
            ops in prop::collection::vec((0usize..2, op()), 1..24),
            refused in proptest::option::of(0usize..64),
            layout in proptest::sample::select(&crate::common::LAYOUTS[..]),
        ) {
            crate::common::lay_out(layout);
            let root = tempfile::tempdir().expect("scratch");
            let done = write(root.path(), 40);
            // a chunk the timeline refuses, its bytes good
            let refused = refused.map(|k| k % chunks(&open(root.path(), &done, ReadMode::Prefix)) as usize);
            if let Some(k) = refused {
                rewrite(root.path(), &done, k, |head, _| head.grid.as_mut().expect("a grid").grid_tick += 1);
            }
            let mut readers = [open(root.path(), &done, ReadMode::Prefix), open(root.path(), &done, ReadMode::Prefix)];
            let refs = chain(&readers[0]).chunks(id(&volts())).unwrap().to_vec();
            let pieces = chain(&readers[0]).pieces().to_vec();
            let mut m = Model {
                chunks: refs
                    .iter()
                    .map(|c| {
                        let at = pieces[c.piece];
                        (c.first_item, c.first_item + c.count, Damage::new(at.source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.first_item + c.count))
                    })
                    .collect(),
                rotten: refused.into_iter().collect(),
                found: BTreeSet::new(),
                good: BTreeSet::new(),
                kept: BTreeSet::new(),
            };
            // ranges a strict summary or a verify found clean, and the bit rots before
            let mut clean: Vec<(Range<u64>, usize)> = Vec::new();
            let mut rots = 0;
            let wave = wave_i32(SAMPLES, 1);
            for (who, op) in ops {
                let r = &readers[who];
                match op {
                    Op::Samples(range) => {
                        let got = chain(r).samples::<i32>(id(&volts()), Some(range.clone())).expect("samples");
                        let stop = m.samples(&m.overlapping(&range));
                        prop_assert_eq!(got.stopped, stop.map(|k| m.chunks[k].2), "{:?}", range);
                        prop_assert!(got.stopped.is_none() || !Model::cleared(&clean, &range, rots), "{:?} was found clean", range);
                        let end = stop.map_or(range.end, |k| m.chunks[k].0.max(range.start));
                        let values: Vec<i32> = got.runs.iter().flat_map(|r| r.values.clone()).collect();
                        prop_assert_eq!(&values[..], &wave[range.start as usize..end as usize]);
                    }
                    Op::Summaries { level, range, strict } => {
                        let checks = if strict { ChunkChecks::Strict } else { ChunkChecks::Overview };
                        let got = chain(r)
                            .series_reads(id(&volts()))
                            .expect("a series")
                            .with_checks(checks)
                            .summaries(level, range.clone())
                            .expect("summaries");
                        let under = m.overlapping(&range);
                        if strict {
                            for &k in &under {
                                if !m.good.contains(&k) {
                                    m.read(k);
                                }
                            }
                        }
                        // only the chunks of the range are judged
                        let stop = under.iter().copied().find(|k| m.found.contains(k));
                        prop_assert_eq!(got.stopped, stop.map(|k| m.chunks[k].2), "{:?}", range);
                        prop_assert!(got.stopped.is_none() || !Model::cleared(&clean, &range, rots), "{:?} was found clean", range);
                        // strict takes a chunk read good as good: clean only of bytes as they were checked
                        let stale = under.iter().any(|k| m.good.contains(k) && m.rotten.contains(k));
                        if strict && got.stopped.is_none() && !stale {
                            clean.push((range.clone(), rots));
                        }
                        let end = stop.map_or(range.end, |k| m.chunks[k].0.max(range.start));
                        // no node over a chunk found bad, wherever it lies; nodes and uncovered tile the range to the stop
                        for &k in &m.found {
                            let (a, b, _) = m.chunks[k];
                            prop_assert!(!over(&got, &(a..b)), "{:?} level {} over {}", range, level, k);
                        }
                        prop_assert!(tiles(&got, &(range.start..end)), "{:?} level {}: {:?}", range, level, got);
                        let parts: Vec<Range<u64>> =
                            got.nodes.iter().map(|n| n.first_item.max(range.start)..(n.first_item + n.items).min(end)).collect();
                        let unread = under
                            .iter()
                            .filter(|k| !m.good.contains(k) && !m.found.contains(k))
                            .filter(|&&k| parts.iter().any(|s| m.chunks[k].0 < s.end && s.start < m.chunks[k].1))
                            .count();
                        prop_assert_eq!(got.unread as usize, unread, "{:?} strict {}", range, strict);
                        if strict {
                            prop_assert_eq!(got.unread, 0);
                            // samples read the bytes again; strict checks what no read checked: they agree but over
                            // a chunk gone bad after a good read
                            let samples = chain(r).samples::<i32>(id(&volts()), Some(range.clone())).expect("samples");
                            let unseen = under.iter().any(|k| m.good.contains(k) && m.rotten.contains(k));
                            m.samples(&under);
                            if !unseen {
                                prop_assert_eq!(samples.stopped, got.stopped, "a strict summary is damaged as samples are");
                            }
                        }
                    }
                    Op::Verify(range) => {
                        let got = chain(r).series_reads(id(&volts())).expect("a series").verify(range.clone()).expect("verify");
                        let under = m.overlapping(&range);
                        let checked = under.iter().filter(|k| !m.found.contains(k)).count();
                        for &k in &under {
                            m.read(k);
                        }
                        let damaged: Vec<Damage> = under.iter().filter(|k| m.found.contains(k)).map(|&k| m.chunks[k].2).collect();
                        prop_assert!(damaged.is_empty() || !Model::cleared(&clean, &range, rots), "{:?} was found clean", range);
                        if damaged.is_empty() {
                            clean.push((range.clone(), rots));
                        }
                        prop_assert_eq!((got.checked, got.damaged), (checked, damaged));
                    }
                    Op::Rot(k) => {
                        let k = k % m.chunks.len();
                        if m.rotten.insert(k) {
                            rots += 1;
                            rot(root.path(), &done, k, true);
                        }
                    }
                    Op::Reopen => readers[who] = open(root.path(), &done, ReadMode::Prefix),
                }
            }
        }
    }
}

crate::common::on_both_layouts! {
/// A summary block read once is kept decoded by the reader: the same read again, and columns over it, read no byte
/// of the pieces and give the same nodes. Fails when each read reads its blocks again.
fn a_kept_summary_block_reads_no_file() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 31);
    let files = &done.streams[&id(&volts())];
    let reads = Arc::new(AtomicUsize::new(0));
    let watched = Arc::new(Mutex::new(Vec::new()));
    let counted = Counted {
        pieces: files
            .iter()
            .map(|f| Arc::from(std::fs::read(f.path.as_ref().expect("a file")).expect("piece")))
            .collect(),
        chunks: Arc::clone(&watched),
        reads: Arc::clone(&reads),
    };
    let reader = ChainReader::open(counted, ReadMode::Prefix).expect("open");
    let series = reader.series_reads(id(&volts())).expect("a series");
    let first: Vec<_> = (0..2).map(|l| series.summaries(l, 0..SAMPLES as u64).expect("summaries")).collect();
    // every byte of every piece watched from here on
    *watched.lock().expect("no panic holds it") = files.iter().enumerate().map(|(s, _)| (s, 0..u64::MAX)).collect();
    for (l, was) in (0..2).zip(&first) {
        // NaN statistics are no equal values: the reads compare by what they print
        let again = series.summaries(l, 0..SAMPLES as u64).expect("summaries");
        assert_eq!(format!("{again:?}"), format!("{was:?}"), "level {l}");
    }
    series.columns(0..SAMPLES as u64, 6).expect("columns");
    assert_eq!(reads.load(Ordering::Relaxed), 0, "reads of the pieces after the first summaries");
}
}

/// A run of [volts] whose scale goes to micro after `rescale_at` samples, [SAMPLES] in all; no rescale for None.
fn write_scaled(root: &std::path::Path, seed: u64, rescale_at: Option<usize>) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    let mut w = common::start(root, seed, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let wave = wave_i32(SAMPLES, 1);
    let at = rescale_at.unwrap_or(SAMPLES);
    for part in wave[..at].chunks(700) {
        w.push_samples(10, part).expect("samples");
    }
    if at < SAMPLES {
        w.series_rescale(10, Magnitude::pow10(-6)).expect("rescale");
        for part in wave[at..].chunks(700) {
            w.push_samples(10, part).expect("samples");
        }
    }
    w.close(CloseAs::Closed).expect("close")
}

/// Columns of the volts run over `range` in `columns`, as their values print: what a pan must keep.
fn columns_of(r: &RunReader, range: Range<u64>, columns: usize) -> eventfull_store::SeriesColumns {
    chain(r).series_columns(id(&volts()), range, columns).expect("columns")
}

/// A pan of `range` keeps the columns of `got` that both answers hold: the same spans and values.
fn pan_keeps_columns(r: &RunReader, got: &eventfull_store::SeriesColumns, range: &Range<u64>, columns: usize) {
    for shift in [1u64, 63, 64, 1000] {
        let moved = columns_of(r, range.start + shift..range.end + shift, columns);
        assert_eq!(moved.width, got.width, "the level follows the samples per column alone");
        for j in 0..got.columns {
            let at = got.column_range(j).start;
            let Some(k) = (0..moved.columns).find(|k| moved.column_range(*k).start == at) else {
                continue;
            };
            let pair = |c: &eventfull_store::SeriesColumns, j: usize| format!("{:?} {:?}", c.spans[j], c.get(j, 0));
            assert_eq!(pair(&moved, k), pair(got, j), "{range:?} moved {shift}: column at {at}");
        }
    }
}

crate::common::on_both_layouts! {
/// Every column is the exact fold of the samples it says it holds, a rescaled stretch at its own scale, and lies on
/// the level's node grid whatever the range asked: sliding the range changes which columns come back, never a
/// column's values or samples. Fails when a column takes part of a node, or a column's place follows the range.
fn columns_are_exact_folds_on_a_grid_that_does_not_move() {
    for (seed, rescale_at) in [(43u64, None), (47, Some(3333))] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write_scaled(root.path(), seed, rescale_at);
        let r = open(root.path(), &done, ReadMode::Prefix);
        let scale_of = |i: u64| if rescale_at.is_some_and(|at| i >= at as u64) { 1e-6 } else { 1.0 };
        let samples = chain(&r).samples::<i32>(id(&volts()), None).expect("samples");
        let value = |i: u64| -> f64 {
            let run = samples
                .runs
                .iter()
                .find(|run| (run.first_index..run.first_index + run.values.len() as u64).contains(&i));
            let run = run.expect("a run holds the sample");
            f64::from(run.values[(i - run.first_index) as usize]) * scale_of(i)
        };
        for (range, columns) in [(0..SAMPLES as u64, 5), (0..SAMPLES as u64, 60), (777..4321, 9), (130..5000, 70)] {
            let got = columns_of(&r, range.clone(), columns);
            let Some(_) = got.level else { continue };
            assert_eq!(got.width % 64, 0, "a whole number of level-0 nodes");
            assert_eq!(got.range.start % got.width, 0, "the grid counts from sample 0");
            assert!(got.range.start <= range.start && range.end <= got.range.end, "{range:?}: {:?}", got.range);
            for j in 0..got.columns {
                let span = got.spans[j].clone();
                let Some(c) = got.get(j, 0) else { continue };
                assert_eq!(c.samples, span.end - span.start, "{range:?} column {j}");
                if span.is_empty() {
                    continue;
                }
                let (mut min, mut max, mut sum) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
                for i in span.clone() {
                    let v = value(i);
                    (min, max, sum) = (min.min(v), max.max(v), sum + v);
                }
                assert_eq!((c.min[0], c.max[0]), (min, max), "rescale {rescale_at:?}, {range:?} column {j} {span:?}");
                assert!(
                    (c.sum[0] - sum).abs() <= 1e-9 * sum.abs().max(1.0),
                    "{range:?} column {j}: {} against {sum}",
                    c.sum[0]
                );
            }
            pan_keeps_columns(&r, &got, &range, columns);
        }
    }
}
}

/// Flip a byte in the middle of every summary block of the run, keeping the files' change time as bit rot does.
fn rot_summaries(root: &Path, done: &RunClosed) {
    let r = open(root, done, ReadMode::Prefix);
    let blocks = chain(&r).series_blocks_in(id(&volts()), &(0..SAMPLES as u64)).expect("the chain reads");
    assert!(!blocks.is_empty(), "summary blocks");
    for (_, b) in blocks {
        let path = &common::stream_path(root, done.id, id(&volts()));
        let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
        let mut bytes = std::fs::read(path).expect("piece");
        bytes[(b.offset + u64::from(b.len) / 2) as usize] ^= 0x10;
        std::fs::write(path, bytes).expect("write");
        std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
    }
}

crate::common::on_both_layouts! {
/// A summary block that goes bad after a reader kept it is found by a verify of that reader, or by any other
/// reader's read, and from then on every reader of the run root answers it bad: the kept copy is dropped, nodes over
/// it stop the read. Fails when a kept block is served unchecked.
fn a_summary_block_gone_bad_after_a_good_read_is_bad_for_every_reader() {
    let all = 0..SAMPLES as u64;
    let level1 = |r: &RunReader| summ(r, 1, all.clone(), ChunkChecks::Overview);
    for verify_first in [true, false] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write(root.path(), 41);
        let a = open(root.path(), &done, ReadMode::Prefix);
        assert!(!level1(&a).nodes.is_empty() && level1(&a).stopped.is_none(), "a good read first");
        rot_summaries(root.path(), &done);
        let b = open(root.path(), &done, ReadMode::Prefix);
        let found = if verify_first {
            chain(&a).series_reads(id(&volts())).expect("a series").verify(all.clone()).expect("verify").damaged
        } else {
            level1(&b).stopped.into_iter().collect()
        };
        assert!(!found.is_empty(), "verify first {verify_first}: the rot found");
        let (ra, rb) = (level1(&a), level1(&b));
        assert!(ra.stopped.is_some() && ra.nodes.is_empty(), "verify first {verify_first}: {ra:?}");
        assert_eq!(format!("{ra:?}"), format!("{rb:?}"), "verify first {verify_first}: both readers");
        let cols = chain(&a).series_columns(id(&volts()), all.clone(), 4).expect("columns");
        assert!(cols.stats.is_empty() && cols.stopped.is_some(), "verify first {verify_first}: columns {cols:?}");
    }
}
}

/// Pieces in memory whose reads of the ranges in `once` come back with a byte flipped, each the first time only.
struct FlakyOnce {
    pieces: Vec<Arc<[u8]>>,
    once: Watched,
}

struct OnceSource {
    bytes: Arc<[u8]>,
    source: usize,
    once: Watched,
}

impl ww_tape::reader::ByteSource for OnceSource {
    type Error = std::io::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.bytes.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        let from = offset as usize;
        buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
        let end = offset + buf.len() as u64;
        let mut once = self.once.lock().expect("no panic holds it");
        if let Some(k) = once.iter().position(|(s, r)| *s == self.source && r.start >= offset && r.start < end) {
            let (_, r) = once.remove(k);
            buf[(r.start - offset) as usize] ^= 0x10;
        }
        Ok(())
    }
}

impl eventfull_store::PieceSources for FlakyOnce {
    type Error = std::io::Error;
    type Source = OnceSource;

    fn count(&self) -> usize {
        self.pieces.len()
    }

    fn open(&self, i: usize) -> Result<Arc<OnceSource>, eventfull_store::StoreError> {
        Ok(Arc::new(OnceSource {
            bytes: Arc::clone(&self.pieces[i]),
            source: i,
            once: Arc::clone(&self.once),
        }))
    }
}

crate::common::on_both_layouts! {
/// A summary block whose first read comes back wrong and whose second read is good is no damage: it is read once
/// more from its backing before any verdict, as a chunk is. Fails when one bad read records the block failed.
fn a_summary_block_read_wrong_once_is_no_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 53);
    let files = &done.streams[&id(&volts())];
    let once = Arc::new(Mutex::new(Vec::new()));
    let reader = ChainReader::open(
        FlakyOnce {
            pieces: files
                .iter()
                .map(|f| Arc::from(std::fs::read(f.path.as_ref().expect("a file")).expect("piece")))
                .collect(),
            once: Arc::clone(&once),
        },
        ReadMode::Prefix,
    )
    .expect("open");
    let blocks = reader.series_blocks_in(id(&volts()), &(0..SAMPLES as u64)).unwrap();
    let pieces = reader.pieces().to_vec();
    *once.lock().expect("no panic holds it") = blocks
        .iter()
        .map(|(_, b)| (pieces[b.piece].source, b.offset + u64::from(b.len) / 2..u64::MAX))
        .collect();
    let s = reader
        .series_reads(id(&volts()))
        .expect("a series")
        .summaries(1, 0..SAMPLES as u64)
        .expect("summaries");
    assert!(s.stopped.is_none() && !s.nodes.is_empty(), "{s:?}");
    let v = reader.series_reads(id(&volts())).expect("a series").verify(0..SAMPLES as u64).expect("verify");
    assert!(v.damaged.is_empty(), "{v:?}");
}
}

crate::common::on_both_layouts! {
/// The column grids nest: the columns at twice the width are exactly the pairwise folds of the columns under them,
/// for any range, so zooming a step moves no column edge. Fails when a width is not a power of two.
fn coarser_columns_are_folds_of_finer_ones() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 59);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let mut checked = 0;
    for _ in 0..60 {
        let a = next(SAMPLES as u64 - 200);
        let range = a..a + 200 + next(SAMPLES as u64 - 200 - a);
        let fine = columns_of(&r, range.clone(), 2 + next(80) as usize);
        let Some(_) = fine.level else { continue };
        assert!(fine.width.is_power_of_two(), "{range:?}: width {}", fine.width);
        // the column count whose width is twice the fine one, if any
        let Some(coarse) = (1..=fine.columns)
            .rev()
            .map(|n| columns_of(&r, range.clone(), n))
            .find(|c| c.width == 2 * fine.width)
        else {
            continue;
        };
        for k in 0..coarse.columns {
            let at = coarse.column_range(k);
            let under: Vec<usize> = (0..fine.columns).filter(|j| at.contains(&fine.column_range(*j).start)).collect();
            if under.len() < 2 {
                continue;
            }
            let (Some(a), Some(b), Some(c)) = (fine.get(under[0], 0), fine.get(under[1], 0), coarse.get(k, 0)) else {
                continue;
            };
            let fold = |x: f64, y: f64, f: fn(f64, f64) -> f64| {
                if x.is_nan() {
                    y
                } else if y.is_nan() {
                    x
                } else {
                    f(x, y)
                }
            };
            assert_eq!(c.samples, a.samples + b.samples, "{range:?} column at {at:?}");
            assert_eq!(
                (c.min[0], c.max[0]),
                (fold(a.min[0], b.min[0], f64::min), fold(a.max[0], b.max[0], f64::max)),
                "{range:?} {at:?}"
            );
            assert_eq!(c.sum[0], a.sum[0] + b.sum[0], "{range:?} {at:?}");
            checked += 1;
        }
    }
    assert!(checked > 20, "{checked} coarse columns checked");
}
}

/// Samples of [write_long]'s run.
const LONG: usize = 1 << 18;

/// A run of [volts] of [LONG] samples in chunks of the default size, so each chunk's summary blocks lie side by side;
/// its scale goes to micro after `rescale_at` samples, no rescale for None.
fn write_long(root: &std::path::Path, seed: u64, rescale_at: Option<usize>) -> RunClosed {
    write_long_in(root, seed, rescale_at, RunOptions::deterministic())
}

/// [write_long] with options `o`.
fn write_long_in(root: &std::path::Path, seed: u64, rescale_at: Option<usize>, o: RunOptions) -> RunClosed {
    let mut w = common::start(root, seed, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let wave = wave_i32(LONG, 1);
    let at = rescale_at.unwrap_or(LONG);
    for part in wave[..at].chunks(4096) {
        w.push_samples(10, part).expect("samples");
    }
    if at < LONG {
        w.series_rescale(10, Magnitude::pow10(-6)).expect("rescale");
        for part in wave[at..].chunks(4096) {
            w.push_samples(10, part).expect("samples");
        }
    }
    w.close(CloseAs::Closed).expect("close")
}

crate::common::on_both_layouts! {
/// Columns fold one merged group of nodes a column where whole summary blocks lie in the range, and give what a fold
/// of their nodes one by one gives: the same samples, extremes, clip counts and flags, sums to rounding; a rescaled
/// stretch too. Fails when a column folds its nodes one by one, or a group merges nodes of two columns.
fn columns_fold_merged_groups_of_nodes() {
    for rescale_at in [None, Some(100_003)] {
        let root = tempfile::tempdir().expect("scratch");
        // blocks of 32 nodes, as the bounds below count
        let mut o = RunOptions::deterministic();
        o.summary_block_bytes = 2048;
        let done = write_long_in(root.path(), 61, rescale_at, o);
        let r = open(root.path(), &done, ReadMode::Prefix);
        let series = chain(&r).series_reads(id(&volts())).expect("a series");
        let l = LONG as u64;
        for (range, columns) in [
            (0..l, 2000),
            (0..l, 300),
            (640..l - 777, 1000),
            (64..65_536, 100),
            (99_000..101_000, 7),
        ] {
            let got = series.columns(range.clone(), columns).expect("columns");
            let Some(level) = got.level else { continue };
            // the nodes one by one, folded into the same grid
            let nodes = series.summaries(level, got.range.clone()).expect("nodes").nodes;
            let mut want = vec![(0u64, f64::NAN, f64::NAN, 0.0, 0u64, 0u32); got.columns];
            for n in &nodes {
                let Some(j) = n.first_item.checked_sub(got.range.start).map(|o| (o / got.width) as usize) else {
                    continue;
                };
                let (c, k) = (&n.node.channels[0], n.node.scale.to_f64());
                let w = &mut want[j];
                let (lo, hi) = (c.min[0].as_f64() * k, c.max[0].as_f64() * k);
                w.0 += n.items;
                w.1 = if w.1.is_nan() || lo < w.1 { lo } else { w.1 };
                w.2 = if w.2.is_nan() || hi > w.2 { hi } else { w.2 };
                w.3 += c.sum[0] * k;
                w.4 += c.clipped;
                w.5 |= c.flags;
            }
            for (j, w) in want.iter().enumerate() {
                let Some(c) = got.get(j, 0) else { continue };
                assert_eq!(
                    (c.samples, c.min[0], c.max[0], c.clipped, c.flags),
                    (w.0, w.1, w.2, w.4, w.5),
                    "{range:?} column {j}"
                );
                assert!(
                    (c.sum[0] - w.3).abs() <= 1e-12 * w.3.abs().max(1.0),
                    "{range:?} column {j}: {} against {}",
                    c.sum[0],
                    w.3
                );
            }
            let filled = got.spans.iter().filter(|s| !s.is_empty()).count();
            let per_column = (got.width / 64) as usize;
            // whole blocks fold a group a column; a block across the grid's edge folds its nodes one by one: a grid of
            // a few blocks (32 nodes of 64 samples each) may hold none whole
            let whole_blocks = got.range.end - got.range.start >= 4 * 32 * 64;
            assert!(
                per_column == 1 || !whole_blocks || got.nodes < nodes.len(),
                "{range:?}: {} folded of {} nodes",
                got.nodes,
                nodes.len()
            );
            assert!(got.nodes <= filled + 2 * 32, "{range:?}: {} folded, {filled} columns", got.nodes);
        }
    }
}
}

crate::common::on_both_layouts! {
/// A summary block read once is kept decoded with its decode checked against ww_tape's own: each node a read gives is
/// the node ww_tape decodes from the block's bytes. Fails when a statistic lands in another's place.
fn summary_nodes_are_what_ww_tape_decodes() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_scaled(root.path(), 67, Some(2500));
    let r = open(root.path(), &done, ReadMode::Prefix);
    let all = 0..SAMPLES as u64;
    let files = &done.streams[&id(&volts())];
    for (level, b) in chain(&r).series_blocks_in(id(&volts()), &all).unwrap() {
        let bytes = std::fs::read(files[chain(&r).pieces()[b.piece].source].path.as_ref().expect("a file")).expect("piece");
        let block = ww_tape::Block::read(&bytes[b.offset as usize..(b.offset + u64::from(b.len)) as usize]).expect("a block");
        let s = ww_tape_summary::Summary::of_block(&block).expect("a summary");
        let read = summ(&r, level, b.first_item..b.first_item + b.count, ChunkChecks::Overview);
        for i in 0..s.node_count() {
            let (first, items) = s.head().node_items(i as u64).expect("a node");
            let got = read.nodes.iter().find(|n| n.first_item == first && n.level == level).expect("the node read");
            let want = s.series_node(i).expect("a series node");
            assert_eq!(
                (got.items, format!("{:?}", got.node)),
                (items, format!("{want:?}")),
                "level {level} node at {first}"
            );
        }
    }
}
}

crate::common::on_both_layouts! {
/// A cold read of a level's summary blocks reads each run of neighbouring blocks in a piece at once. Fails when each
/// block is read alone. Two blocks of level 1 follow each one of level 0.
fn neighbouring_summary_blocks_are_read_at_once() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_long(root.path(), 71, None);
    let files = &done.streams[&id(&volts())];
    let reads = Arc::new(AtomicUsize::new(0));
    let watched = Arc::new(Mutex::new(Vec::new()));
    let counted = Counted {
        pieces: files
            .iter()
            .map(|f| Arc::from(std::fs::read(f.path.as_ref().expect("a file")).expect("piece")))
            .collect(),
        chunks: Arc::clone(&watched),
        reads: Arc::clone(&reads),
    };
    let reader = ChainReader::open(counted, ReadMode::Prefix).expect("open");
    let all = 0..LONG as u64;
    let mut blocks: Vec<_> = reader
        .series_blocks_in(id(&volts()), &all)
        .unwrap()
        .into_iter()
        .filter(|(l, _)| *l == 1)
        .map(|(_, b)| b)
        .collect();
    blocks.sort_by_key(|b| (b.piece, b.offset));
    let source = |b: &eventfull_store::ChunkRef| reader.pieces()[b.piece].source;
    *watched.lock().expect("no panic holds it") = blocks.iter().map(|b| (source(b), b.offset..b.offset + u64::from(b.len))).collect();
    let runs = 1 + blocks
        .windows(2)
        .filter(|p| p[0].piece != p[1].piece || p[0].offset + u64::from(p[0].len) != p[1].offset)
        .count();
    let read = reader.series_reads(id(&volts())).expect("a series").summaries(1, all).expect("summaries");
    assert_eq!(read.blocks, blocks.len());
    assert!(runs < blocks.len(), "{runs} runs of {} blocks", blocks.len());
    assert_eq!(reads.load(Ordering::Relaxed), runs, "a read per run of {} blocks", blocks.len());
}
}

crate::common::on_both_layouts! {
/// Columns of a float series fold infinities and NaN as the summary nodes hold them, the contract
/// [eventfull_store::ColumnStats] states: an infinity is a column's extreme and makes its sums infinite, a NaN is
/// left out of the extremes and makes the sums NaN, and both count as clipped; the other columns are finite with
/// nothing clipped. Fails when a column skips them or a merged group drops them.
fn float_columns_fold_infinities_and_nan_as_the_nodes_hold_them() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 73, RunOptions::deterministic());
    w.chain = crate::common::own_series();
    let def = series_track(
        12,
        1,
        "adc.f",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::F32)),
        Ratio64::new(1000, 1).expect("positive"),
        Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::F32)))
        .expect("track");
    let mut values: Vec<f32> = (0..8192).map(|i| i as f32 * 0.25).collect();
    let (up, down, nan) = (1000, 3000, 5000);
    values[up] = f32::INFINITY;
    values[down] = f32::NEG_INFINITY;
    values[nan] = f32::NAN;
    w.push_samples(12, &values).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let r = open(root.path(), &done, ReadMode::Prefix);
    // 16 columns of 512 samples: level 0, merged groups of 8 nodes
    let cols = r.streams[&id(&def)].series_columns(id(&def), 0..8192, 16).expect("columns");
    assert_eq!((cols.level, cols.width, cols.columns), (Some(0), 512, 16));
    assert!(cols.nodes < 128, "merged groups: {} folded", cols.nodes);
    let column = |i: usize| cols.get(i / 512, 0).expect("a column");
    let (c, d, n) = (column(up), column(down), column(nan));
    assert_eq!((c.max[0], c.sum[0], c.clipped), (f64::INFINITY, f64::INFINITY, 1), "+inf: {c:?}");
    assert_eq!((d.min[0], d.sum[0], d.clipped), (f64::NEG_INFINITY, f64::NEG_INFINITY, 1), "-inf: {d:?}");
    assert!(n.min[0].is_finite() && n.max[0].is_finite() && n.sum[0].is_nan() && n.clipped == 1, "NaN: {n:?}");
    for j in (0..16).filter(|j| ![up, down, nan].contains(&(j * 512 + 100)) && ![up / 512, down / 512, nan / 512].contains(j)) {
        let s = cols.get(j, 0).expect("a column");
        assert!(
            s.min[0].is_finite() && s.max[0].is_finite() && s.sum[0].is_finite() && s.clipped == 0,
            "column {j}: {s:?}"
        );
    }
}
}

crate::common::on_both_layouts! {
/// Where a chunk was found bad, columns fold the nodes one by one, as the nodes read alone give them: a merged group
/// over a bad chunk and good ones would lose its good nodes with the bad. Fails when groups are used over a bad chunk.
fn columns_over_a_bad_chunk_lose_only_its_nodes() {
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        let root = tempfile::tempdir().expect("scratch");
        // chunks of 15 000 samples: their ends lie off the groups' 512 samples
        let mut o = RunOptions::deterministic();
        o.chunk_bytes = 60_000;
        let done = write_long_in(root.path(), 79, None, o);
        let r = open(root.path(), &done, ReadMode::Prefix);
        let chunks = chain(&r).chunks(id(&volts())).unwrap().to_vec();
        assert!(chunks.len() >= 3, "{} chunks", chunks.len());
        drop(r);
        let k = chunks.len() / 2;
        rot_chunk(root.path(), &done, k);
        let r = open(root.path(), &done, mode);
        let series = chain(&r).series_reads(id(&volts())).expect("a series");
        series.verify(0..LONG as u64).expect("verify");
        let l = LONG as u64;
        let cols = series.columns(0..l, 500).expect("columns");
        let Some(level) = cols.level else { panic!("a level") };
        let nodes = series.summaries(level, cols.range.clone()).expect("nodes");
        let mut want = vec![0u64; cols.columns];
        for n in &nodes.nodes {
            want[((n.first_item - cols.range.start) / cols.width) as usize] += n.items;
        }
        let got: Vec<u64> = (0..cols.columns).map(|j| cols.get(j, 0).map_or(0, |c| c.samples)).collect();
        assert_eq!(got, want, "{mode:?}: the samples of each column, as the nodes alone give them");
        assert_eq!(cols.uncovered, nodes.uncovered, "{mode:?}");
    }
}
}

/// Flip a byte in the payload of chunk `k` of [write_long]'s run, keeping the file's change time.
fn rot_chunk(root: &Path, done: &RunClosed, k: usize) {
    let r = open(root, done, ReadMode::Prefix);
    let c = chain(&r).chunks(id(&volts())).expect("the chain reads")[k];
    let path = &common::stream_path(root, done.id, id(&volts()));
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    bytes[(c.offset + u64::from(c.len) / 2) as usize] ^= 0x20;
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
}

crate::common::on_both_layouts! {
/// A series explain lists the chunks of a sample range and the summary blocks over it per level, reading nothing; a
/// columns read says the level and group that answered it.
fn a_series_explain_lists_chunks_and_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 21);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let reads = chain(&r).series_reads(id(&volts())).expect("a series");
    let e = reads.explain(0..SAMPLES as u64, 2);
    unread_series_explain(&e, chunks(&r) as usize);
    let listed = reads.explain(0..SAMPLES as u64, 4096);
    let l0 = listed.levels.iter().find(|l| l.rung == Rung::Series(0)).expect("level 0 blocks");
    assert!(l0.blocks.iter().all(|b| b.joined == 1 && b.stored.is_some_and(|s| s > 0)), "one by one: {l0:?}");
    let stamp = reads.stamp();
    assert_eq!(reads.explain(0..SAMPLES as u64, 2), e, "an explain reads nothing, so moves nothing");
    assert_eq!(reads.stamp(), stamp, "an explain stamps no block");
    let cols = reads.columns(0..SAMPLES as u64, 10).expect("columns");
    assert_eq!(cols.node, 64);
    assert_eq!(cols.answered(), eventfull_store::Answered::Nodes { level: 0, group: 3 });
    // the columns took every level-0 block: held now, each stamped after the stamp taken before
    let e = reads.explain(0..SAMPLES as u64, 2);
    let l0 = e.levels.iter().find(|l| l.rung == Rung::Series(0)).expect("level 0 blocks");
    assert_eq!(l0.held, l0.total, "{l0:?}");
    assert_eq!(e.held_bytes, e.levels.iter().map(|l| l.held_bytes).sum::<u64>(), "the blocks kept are all it holds");
    assert_eq!(e.track_held_bytes, e.held_bytes, "the whole track in view");
    assert!(l0.held_bytes > 0 && l0.blocks.iter().all(|b| b.stamp > stamp), "{l0:?}");
    assert!(reads.stamp() >= stamp + l0.total as u64);
    let fine = reads.columns(0..640, 640).expect("columns");
    assert_eq!(fine.answered(), eventfull_store::Answered::Samples);
}
}

/// The series explain at 2 columns before any read: every chunk unread and counted in a group, level 0's blocks
/// joined per column, nothing held or stamped.
fn unread_series_explain(e: &ChunksExplain, chunks: usize) {
    assert_eq!(e.total, chunks);
    assert_eq!(e.groups.iter().map(|g| g.chunks).sum::<usize>(), e.total);
    assert_eq!(e.items, SAMPLES as u64);
    assert_eq!(e.unread, e.total, "no read checked them");
    let l0 = e.levels.iter().find(|l| l.rung == Rung::Series(0)).expect("level 0 blocks");
    assert!(l0.total > 2 && l0.blocks.len() <= 2, "joined per column: {l0:?}");
    assert_eq!(l0.blocks.iter().map(|b| b.joined).sum::<usize>(), l0.total, "joined blocks count them all");
    assert!(
        e.levels.iter().all(|l| l.held == 0 && l.blocks.iter().all(|b| b.stamp == 0)),
        "nothing read, nothing held"
    );
}
