//! A series' flags in its file and back (CORE-242): what a producer flags samples with is read as runs by
//! [ChainReader::visit_flags], after a seal, a close, a kill, a compact and a copy, sealed or open; a chunk without a
//! flag holds nothing more than before, and a column that says what no writer writes makes a damaged chunk.

use std::ops::Range;
use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{
    ChainReader, CloseAs, PieceSources, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreError, StoreOptions,
    StoreWriter,
};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::flag_runs::FLAG_RUNS_MAX;
use ww_tape::{Codec, ColumnKind, ColumnSpec, Element, ElementDesc, SampleShape, TrackDefOwned};

use crate::common::{self, HOST, on_both};

/// The series' track number.
const NUMBER: u32 = 10;

/// Samples of a chunk of one `i32` channel, as [small] makes them.
const CHUNK: u64 = 64;

/// Both places a series' chunks lie in.
const CHAINS: [SeriesChain; 2] = [SeriesChain::Shared, SeriesChain::Own];

/// A series of `channels` channels of `i32`.
fn def(channels: u32) -> TrackDefOwned {
    crate::series::series_track(
        NUMBER,
        1,
        "adc.v",
        SampleShape::new(ElementDesc::of(Element::I32), channels),
        Ratio64::new(1_000, 1).expect("positive"),
        Magnitude::ONE,
    )
}

/// Chunks of 256 bytes.
fn small() -> RunOptions {
    let mut o = crate::live::options(4, 0);
    o.chunk_bytes = 256;
    o
}

/// The flags of samples `0..n`: runs inside a chunk, over a chunk's end, one that touches another, and gaps.
fn words(n: u64) -> Vec<u32> {
    (0..n)
        .map(|i| match i % 200 {
            10..30 | 60..70 => 1,
            30..40 => 3,
            120..140 => 0x8000_0001,
            _ => 0,
        })
        .collect()
}

/// Push a sample for each of `words`, flagged so: sample `i` of the series is `i` in every channel.
fn push(s: &mut SeriesWriter, channels: usize, from: usize, words: &[u32]) {
    let mut at = from;
    for run in words.chunk_by(|a, b| a == b) {
        let values: Vec<i32> = (at..at + run.len())
            .flat_map(|i| std::iter::repeat_n(i32::try_from(i).expect("few samples"), channels))
            .collect();
        s.push_flagged(&values, run[0]).expect("samples");
        at += run.len();
    }
}

/// The runs of samples `range` of a series flagged `words`.
fn runs_of(words: &[u32], range: Range<u64>) -> Vec<(Range<u64>, u32)> {
    let mut out: Vec<(Range<u64>, u32)> = Vec::new();
    for (i, &w) in (0u64..).zip(words).filter(|(i, w)| range.contains(i) && **w != 0) {
        match out.last_mut() {
            Some((run, f)) if run.end == i && *f == w => run.end = i + 1,
            _ => out.push((i..i + 1, w)),
        }
    }
    out
}

/// The runs `r` gives of samples `range`, and how the read ended.
fn read<P: PieceSources>(r: &ChainReader<P>, id: TrackId, range: Range<u64>) -> (Vec<(Range<u64>, u32)>, Result<(), StoreError>) {
    let mut out = Vec::new();
    let ended = r.visit_flags(id, range, &mut |run, flags| out.push((run, flags)));
    (out, ended)
}

/// The first channel's samples `r` reads.
fn samples<P: PieceSources>(r: &ChainReader<P>, id: TrackId, channels: usize) -> Vec<i32> {
    let read = r.samples::<i32>(id, None).expect("samples");
    assert_eq!(read.stopped, None);
    read.runs.iter().flat_map(|run| run.values.iter().step_by(channels).copied()).collect()
}

/// `r` holds the samples [push] wrote for `words` and their flags, whole and in ranges that cut runs and chunks.
fn assert_reads<P: PieceSources>(r: &ChainReader<P>, channels: u32, words: &[u32]) {
    let id = crate::series::id(&def(channels));
    let n = words.len() as u64;
    for range in [
        0..u64::MAX,
        0..n,
        5..15,
        20..35,
        62..66,
        64..128,
        125..131,
        70..120,
        n..n + 10,
        7..7,
    ] {
        let (got, ended) = read(r, id, range.clone());
        ended.unwrap_or_else(|e| panic!("flags of {range:?}: {e:?}"));
        assert_eq!(got, runs_of(words, range.clone()), "{range:?} of {n} samples");
    }
    let want: Vec<i32> = (0..words.len()).map(|i| i as i32).collect();
    assert_eq!(samples(r, id, channels as usize), want);
}

/// A run under `root` of one series in `chain`, flagged `words`, closed.
fn write(root: &Path, chain: SeriesChain, channels: u32, words: &[u32], options: RunOptions) -> RunId {
    let mut w = common::InProject::create(root, &common::run_record(5), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut s = w.add_series_track(&def(channels), Tick(0), None, chain).expect("track");
    push(&mut s, channels as usize, 0, words);
    drop(s);
    w.close(CloseAs::Closed).expect("close").id
}

fn open(root: &Path, run: RunId, mode: ReadMode) -> RunReader {
    RunReader::open(&common::project_path(root), run, mode).expect("open")
}

/// A run of `store` with one series in `chain`, still written.
fn begin(store: &Store, chain: SeriesChain, seed: u64) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), small()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.chain = chain;
    w.add_series_track(&def(1), Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("track");
    w
}

#[test]
fn flags_come_back_after_a_close_and_an_open() {
    let words = words(1_000);
    for chain in CHAINS {
        for channels in [1, 2] {
            let root = tempfile::tempdir().expect("scratch");
            let run = write(root.path(), chain, channels, &words, small());
            let r = open(root.path(), run, ReadMode::Prefix);
            let id = crate::series::id(&def(channels));
            assert!(r.chain_of(id).chunks(id).expect("chunks").len() > 10, "{chain:?}: runs over chunk ends");
            assert_reads(r.chain_of(id), channels, &words);
        }
    }
}

on_both! {
/// A run being written gives the flags of its sealed chunks and its open frames as one, after pushes that seal none,
/// one and several chunks; a reader taken before keeps what it saw.
fn a_live_run_gives_the_flags_of_its_open_frames(b) {
    let all = words(700);
    let id = crate::series::id(&def(1));
    for chain in CHAINS {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let mut w = begin(&store, chain, 5);
        let mut at = 0;
        let mut before = None;
        for step in [5, 20, 38, 1, 1, 130, 300, 3] {
            push(w.series.get_mut(&NUMBER).expect("the series"), 1, at, &all[at..at + step]);
            at += step;
            let r = store.read_run(w.id()).expect("read");
            assert_reads(r.chain_of(id), 1, &all[..at]);
            if let Some((r, seen)) = before.replace((r, at)) {
                assert_eq!(read(r.chain_of(id), id, 0..u64::MAX).0, runs_of(&all[..seen], 0..seen as u64), "{chain:?} at {seen}");
            }
        }
        drop(before);
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        assert_reads(store.read_run(run).expect("read").chain_of(id), 1, &all[..at]);
    }
}
}

/// Every file under `from` copied to `to`, as they are now.
fn copy_files(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for e in std::fs::read_dir(from).expect("the folder") {
        let path = e.expect("an entry").path();
        let there = to.join(path.file_name().expect("a name"));
        if path.is_dir() {
            copy_files(&path, &there);
        } else {
            std::fs::copy(&path, &there).expect("copied");
        }
    }
}

/// The files as a writer killed with an open chunk leaves them: the flags of every sealed sample are there once the
/// project recovers it, those of the open chunk are lost with their samples, and the run written on adds its own.
#[test]
fn a_kill_with_an_open_chunk_keeps_the_sealed_flags() {
    let all = words(500);
    let id = crate::series::id(&def(1));
    for chain in CHAINS {
        let (root, killed) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
        let mut w = common::InProject::create(root.path(), &common::run_record(5), small()).expect("create");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let mut s = w.add_series_track(&def(1), Tick(0), None, chain).expect("track");
        push(&mut s, 1, 0, &all[..225]);
        s.seal().expect("seal");
        push(&mut s, 1, 225, &all[225..240]);
        w.project.flush().expect("flush");
        let run = w.w.id();
        copy_files(root.path(), killed.path());
        drop(s);
        w.close(CloseAs::Closed).expect("close");

        common::project(killed.path()).close().expect("recovered and closed");
        assert_reads(open(killed.path(), run, ReadMode::Prefix).chain_of(id), 1, &all[..225]);

        let w = common::InProject::reopen(killed.path(), run, small()).expect("reopen");
        let mut s = w.series(w.track_number(id).expect("the series")).expect("the series' handle again");
        s.continue_grid().expect("on the same grid");
        push(&mut s, 1, 225, &all[225..]);
        drop(s);
        w.close(CloseAs::Closed).expect("close");
        assert_reads(open(killed.path(), run, ReadMode::Prefix).chain_of(id), 1, &all);
    }
}

/// A compact that removes the run before it moves the run's chunks: their flags go with them, in this store and in the
/// next open.
#[test]
fn a_compact_keeps_the_flags_of_the_runs_left() {
    let words = words(600);
    let id = crate::series::id(&def(1));
    for chain in CHAINS {
        let root = common::At::file();
        let store = root.store(StoreOptions::deterministic());
        let runs = [5, 6].map(|seed| {
            let mut w = begin(&store, chain, seed);
            push(w.series.get_mut(&NUMBER).expect("the series"), 1, 0, &words);
            let run = w.id();
            w.close(CloseAs::Closed).expect("close");
            run
        });
        store.delete_run(runs[0]).expect("hide");
        assert_eq!(store.compact().expect("compact").runs, [runs[0]]);
        assert_reads(store.read_run(runs[1]).expect("read").chain_of(id), 1, &words);
        store.close().expect("close");
        assert_reads(open(root.path(), runs[1], ReadMode::Prefix).chain_of(id), 1, &words);
    }
}

#[test]
fn a_copy_of_a_run_holds_its_flags() {
    let words = words(600);
    let id = crate::series::id(&def(1));
    for chain in CHAINS {
        let root = tempfile::tempdir().expect("scratch");
        let run = write(root.path(), chain, 1, &words, small());
        let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
        let there = root.path().join("away").join("copy.wwt");
        store.copy_runs(store.project().id(), &[run].into(), &there).expect("copied");
        store.close().expect("close");
        let copy = RunReader::open(&there, run, ReadMode::Prefix).expect("the copy opens");
        assert_reads(copy.chain_of(id), 1, &words);
    }
}

/// The columns of each chunk of the series of run `run`, in its stream file.
fn columns(root: &Path, run: RunId) -> Vec<Vec<ColumnKind>> {
    let id = crate::series::id(&def(1));
    let r = open(root, run, ReadMode::Prefix);
    let bytes = std::fs::read(common::stream_path(root, run, id)).expect("the stream file");
    r.chain_of(id)
        .chunks(id)
        .expect("chunks")
        .iter()
        .map(|c| {
            let block = ww_tape::Block::read(&bytes[c.offset as usize..][..c.len as usize]).expect("a good block");
            block.chunk().expect("a chunk").columns().map(|col| col.kind).collect()
        })
        .collect()
}

/// A chunk without a flagged sample is the samples alone, as a build before this wrote it, and reads as no flags: only
/// the chunks that hold a flag have the column.
#[test]
fn a_chunk_without_a_flag_has_no_flags_column() {
    let root = tempfile::tempdir().expect("scratch");
    let mut words = vec![0; 4 * CHUNK as usize];
    let run = write(root.path(), SeriesChain::Own, 1, &words, small());
    assert_eq!(columns(root.path(), run), vec![vec![ColumnKind::Samples]; 4]);
    assert_reads(open(root.path(), run, ReadMode::Prefix).chain_of(crate::series::id(&def(1))), 1, &words);

    let root = tempfile::tempdir().expect("scratch");
    words[2 * CHUNK as usize + 3] = 7;
    let run = write(root.path(), SeriesChain::Own, 1, &words, small());
    let mut want = vec![vec![ColumnKind::Samples]; 4];
    want[2].push(ColumnKind::Flags);
    assert_eq!(columns(root.path(), run), want, "the flags of one chunk are in no other");
}

/// More runs than a chunk's column holds seal the chunk early, and every flag reads back: runs apart by samples of no
/// flag, and runs that touch, which fill the column to its last run.
#[test]
fn more_runs_than_a_chunk_holds_seal_it_early() {
    let n = 2 * FLAG_RUNS_MAX as u64 + 100;
    for words in [
        (0..n).map(|i| (i % 2) as u32).collect::<Vec<_>>(),
        (0..n).map(|i| 1 + (i % 2) as u32).collect(),
    ] {
        let root = tempfile::tempdir().expect("scratch");
        let run = write(root.path(), SeriesChain::Own, 1, &words, RunOptions::deterministic());
        assert_eq!(columns(root.path(), run), vec![vec![ColumnKind::Samples, ColumnKind::Flags]; 3]);
        assert_reads(open(root.path(), run, ReadMode::Prefix).chain_of(crate::series::id(&def(1))), 1, &words);
    }
}

/// Chunk `k` of run `run`'s series written again with the bytes `column` as its flag runs, whatever they say, its CRCs
/// good: a file that someone made. The chunk keeps its length: a longer column takes the room of its last samples,
/// which no read of flags decodes. The chunk's samples.
fn forge(root: &Path, run: RunId, k: usize, column: &[u8]) -> Range<u64> {
    /// A column kind the writer lets through and no reader knows
    const UNKNOWN: u8 = 200;
    let id = crate::series::id(&def(1));
    let c = open(root, run, ReadMode::Prefix).chain_of(id).chunks(id).expect("chunks")[k];
    let path = common::stream_path(root, run, id);
    let mut bytes = std::fs::read(&path).expect("the stream file");
    let place = c.offset as usize..c.offset as usize + c.len as usize;
    let old = bytes[place.clone()].to_vec();
    let block = ww_tape::Block::read(&old).expect("a good block");
    let chunk = block.chunk().expect("a chunk");
    let head = chunk.head();
    let samples = chunk.columns().find(|c| c.kind == ColumnKind::Samples).expect("samples");
    let flags_len = chunk.columns().find(|c| c.kind == ColumnKind::Flags).expect("flags").bytes.len();
    // whole words cut, so the columns stay where the format puts them
    let cut = column.len().saturating_sub(flags_len).next_multiple_of(16);
    let samples_bytes = &samples.bytes[..samples.bytes.len() - cut];
    let specs = [
        ColumnSpec {
            kind: ColumnKind::Samples,
            codec: samples.codec,
            param: samples.param,
            len: samples_bytes.len(),
        },
        ColumnSpec {
            kind: ColumnKind::Other(UNKNOWN),
            codec: Codec::FLAG_RUNS,
            param: 0,
            len: column.len(),
        },
    ];
    let padding = old.len() - ww_tape::chunk::chunk_len(&head, &specs, 0);
    let mut new = vec![0; old.len()];
    let at = ww_tape::BlockId::new(block.session, block.seq);
    ww_tape::chunk::write_chunk(&mut new, at, &head, &[(specs[0], samples_bytes), (specs[1], column)], padding).expect("written");
    // the writer refuses such flags, so they are written under another kind, renamed here with the head's CRC
    let entry = [UNKNOWN, Codec::FLAG_RUNS.0, 0, 0];
    let kind = new.windows(entry.len()).position(|w| w == entry).expect("the column's entry");
    new[kind] = ColumnKind::Flags.to_u8();
    let payload_at = u32::from_le_bytes(new[32..36].try_into().expect("4 bytes")) as usize;
    let crc = common::crc32c(&[&new[..28], &new[32..payload_at]].concat());
    new[28..32].copy_from_slice(&crc.to_le_bytes());
    common::reseal(&mut new);
    bytes[place].copy_from_slice(&new);
    std::fs::write(&path, bytes).expect("write");
    c.first_item..c.first_item + c.count
}

/// The bytes of a flag runs column that says `runs`: first sample, samples, flags.
fn column(runs: &[(u32, u32, u32)]) -> Vec<u8> {
    runs.iter()
        .flat_map(|&(first, count, flags)| [first, count, flags])
        .flat_map(u32::to_le_bytes)
        .collect()
}

/// Chunk `bad` of run `run`'s series doesn't read: a prefix read hands on the flags before it and gives the damage its
/// samples give, a salvaging one hands on those of every other chunk.
fn assert_damaged(root: &Path, run: RunId, words: &[u32], bad: &Range<u64>, what: &str) {
    let id = crate::series::id(&def(1));
    let r = open(root, run, ReadMode::Prefix);
    let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
    assert_eq!(got, runs_of(words, 0..bad.start), "{what}: the flags before it");
    let Err(StoreError::Damaged(damage)) = ended else {
        panic!("{what}: {ended:?}")
    };
    let stopped = r.chain_of(id).samples::<i32>(id, None).expect("samples").stopped;
    assert_eq!(stopped, Some(damage), "{what}: the samples stop at the same chunk");
    let (got, ended) = read(r.chain_of(id), id, bad.end..u64::MAX);
    ended.unwrap_or_else(|e| panic!("{what}: a range past it: {e:?}"));
    assert_eq!(got, runs_of(words, bad.end..u64::MAX), "{what}: a range past it");

    let mut left = words.to_vec();
    left[bad.start as usize..bad.end as usize].fill(0);
    let r = open(root, run, ReadMode::Salvage);
    let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
    ended.unwrap_or_else(|e| panic!("{what}: a salvaging read: {e:?}"));
    assert_eq!(got, runs_of(&left, 0..u64::MAX), "{what}: a salvaging read");
}

/// A flags column that no writer writes, in a block whose CRCs are good, makes its chunk a damaged one: named by the
/// read, never a panic, and the other chunks read. A good column forged the same way reads.
#[test]
fn a_hostile_flags_column_is_a_damaged_chunk() {
    let words = words(4 * CHUNK);
    let good = [(0, 6, 1), (56, 8, 0x8000_0001)];
    let hostile: [(&str, Vec<u8>); 9] = [
        ("runs that overlap", column(&[(0, 6, 1), (5, 8, 2)])),
        ("runs out of order", column(&[(20, 2, 1), (3, 2, 1)])),
        ("one run in two", column(&[(0, 6, 1), (6, 2, 1)])),
        ("a run past the chunk's end", column(&[(0, 6, 1), (60, 5, 1)])),
        ("a run past every number", column(&[(0, 6, 1), (u32::MAX, u32::MAX, 1)])),
        ("a run of no sample", column(&[(0, 6, 1), (9, 0, 1)])),
        ("a run of no flag", column(&[(0, 6, 1), (9, 1, 0)])),
        ("half a run", column(&good)[..18].to_vec()),
        ("no run", Vec::new()),
    ];
    let written = |column: &[u8]| {
        let root = tempfile::tempdir().expect("scratch");
        let run = write(root.path(), SeriesChain::Own, 1, &words, small());
        let at = forge(root.path(), run, 1, column);
        assert_eq!(at, CHUNK..2 * CHUNK);
        (root, run, at)
    };
    let (root, run, _) = written(&column(&good));
    assert_reads(open(root.path(), run, ReadMode::Prefix).chain_of(crate::series::id(&def(1))), 1, &words);
    for (what, column) in hostile {
        let (root, run, at) = written(&column);
        assert_damaged(root.path(), run, &words, &at, what);
    }
}

/// A column of one run more than a chunk may hold is refused by its length, its runs not taken.
#[test]
fn a_flags_column_of_too_many_runs_is_a_damaged_chunk() {
    let words: Vec<u32> = (0..FLAG_RUNS_MAX as u32 + 100).map(|i| 1 + i % 2).collect();
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), SeriesChain::Own, 1, &words, RunOptions::deterministic());
    let runs: Vec<(u32, u32, u32)> = (0..=FLAG_RUNS_MAX as u32).map(|i| (i, 1, 1 + i % 2)).collect();
    let at = forge(root.path(), run, 0, &column(&runs));
    assert_eq!(at, 0..FLAG_RUNS_MAX as u64);
    assert_damaged(root.path(), run, &words, &at, "too many runs");
}

/// A chunk whose bytes rotted gives no flags, which its bad bytes may have changed.
#[test]
fn a_rotten_chunk_gives_no_flags() {
    let words = words(4 * CHUNK);
    let id = crate::series::id(&def(1));
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), SeriesChain::Own, 1, &words, small());
    let c = open(root.path(), run, ReadMode::Prefix).chain_of(id).chunks(id).expect("chunks")[1];
    let path = common::stream_path(root.path(), run, id);
    let mut bytes = std::fs::read(&path).expect("the stream file");
    // in the payload's last bytes, before the block's CRC
    bytes[(c.offset + u64::from(c.len)) as usize - 8] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    assert_damaged(root.path(), run, &words, &(CHUNK..2 * CHUNK), "a rotten chunk");
}

#[test]
fn a_track_the_run_does_not_hold_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), SeriesChain::Shared, 1, &words(100), small());
    let r = open(root.path(), run, ReadMode::Prefix);
    let (got, ended) = read(&r.events, TrackId(1), 0..100);
    assert!(got.is_empty() && matches!(ended, Err(StoreError::Refused(_))), "{ended:?}");
}
