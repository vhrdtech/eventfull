//! A series' flags in its file and back (CORE-242): what a producer flags samples with is read as runs by
//! [ChainReader::visit_flags], after a seal, a close, a kill, a compact and a copy, sealed or open, those of a grid by
//! its time steps. A chunk without a flag holds nothing more than before, and a column that says what no writer writes
//! makes a damaged chunk.

use std::ops::Range;
use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{
    ChainReader, CloseAs, GridWriter, PieceSources, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::flag_runs::FLAG_RUNS_MAX;
use ww_tape::{Codec, ColumnKind, ColumnSpec, Element, ElementDesc, SampleShape, TrackDefOwned};

use crate::common::{self, HOST};

/// The series' track number.
const NUMBER: u32 = 10;

/// Samples of a chunk of one `i32` channel, as [small] makes them.
const CHUNK: u64 = 64;

/// Both places a series' chunks lie in.
fn chains() -> [SeriesChain; 2] {
    [SeriesChain::Shared, common::own_series()]
}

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

/// Runs of samples with their flags.
type FlagRuns = Vec<(Range<u64>, u32)>;

/// The runs `r` gives of samples `range`, and how the read ended.
fn read<P: PieceSources>(r: &ChainReader<P>, id: TrackId, range: Range<u64>) -> (FlagRuns, Result<(), StoreError>) {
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
    let want: Vec<i32> = (0..).take(words.len()).collect();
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

crate::common::on_both_layouts! {
fn flags_come_back_after_a_close_and_an_open() {
    let words = words(1_000);
    for chain in chains() {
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
}

crate::common::on_both_and_folder! {
/// A run being written gives the flags of its sealed chunks and its open frames as one, after pushes that seal none,
/// one and several chunks; a reader taken before keeps what it saw.
fn a_live_run_gives_the_flags_of_its_open_frames(b) {
    let all = words(700);
    let id = crate::series::id(&def(1));
    for chain in chains() {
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

crate::common::on_both_layouts! {
/// The files as a writer killed with an open chunk leaves them: the flags of every sealed sample are there once the
/// project recovers it, those of the open chunk are lost with their samples, and the run written on adds its own.
fn a_kill_with_an_open_chunk_keeps_the_sealed_flags() {
    let all = words(500);
    let id = crate::series::id(&def(1));
    for chain in chains() {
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
}

crate::common::on_both_layouts! {
/// A kill inside the write of a flagged chunk, wherever it cuts it: the samples and the flags end together, at the end
/// of the chunk before it.
fn a_chunk_cut_off_by_a_kill_goes_with_its_flags() {
    let all: Vec<u32> = (0..225).map(|i| 1 + i % 2).collect();
    let id = crate::series::id(&def(1));
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(5), small()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut s = w.add_series_track(&def(1), Tick(0), None, crate::common::own_series()).expect("track");
    push(&mut s, 1, 0, &all);
    s.seal().expect("seal");
    w.project.flush().expect("flush");
    let run = w.w.id();
    // recovers the files as they are now, the series' stream file cut to `len` bytes
    let recovered = |len: Option<u64>| {
        let killed = tempfile::tempdir().expect("scratch");
        copy_files(root.path(), killed.path());
        if let Some(len) = len {
            let file = std::fs::OpenOptions::new().write(true).open(common::stream_path(killed.path(), run, id));
            file.expect("the stream file").set_len(len).expect("cut");
        }
        common::project(killed.path()).close().expect("recovered and closed");
        killed
    };
    let whole = recovered(None);
    let r = open(whole.path(), run, ReadMode::Prefix);
    let last = *r.chain_of(id).chunks(id).expect("chunks").last().expect("chunks");
    assert_eq!(last.first_item + last.count, 225, "every sample is sealed");
    let len = u64::from(last.len);
    // in the head, in the columns, before the CRC
    for cut in [1, 40, len / 2, len - 20, len - 1] {
        let killed = recovered(Some(last.offset + cut));
        let r = open(killed.path(), run, ReadMode::Prefix);
        assert_reads(r.chain_of(id), 1, &all[..last.first_item as usize]);
    }
    drop(s);
    w.close(CloseAs::Closed).expect("close");
}
}

crate::common::on_both_layouts! {
/// The summaries a reader folds of samples no stored summary covers yet carry the flags of their samples, as those the
/// writer stored do.
fn a_folded_tail_carries_the_flags_of_its_samples() {
    let id = crate::series::id(&def(1));
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let options = RunOptions {
        chunk_bytes: 1 << 12,
        summary_block_bytes: 1 << 10,
        ..RunOptions::deterministic()
    };
    let mut w = common::W::new(store.begin_run(&common::run_record(5), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.chain = crate::common::own_series();
    w.add_series_track(&def(1), Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("track");
    let all = words(20_000);
    let mut at = 0;
    let mut held = store.read_run(w.id()).expect("held");
    // parts of no common size with a node
    for step in [1_000, 777, 9_001, 5, 9_217] {
        push(w.series.get_mut(&NUMBER).expect("the series"), 1, at, &all[at..at + step]);
        at += step;
        assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
        while held.chain_of(id).fold_series_tail(id, 3_000).expect("a fold") > 0 {}
    }
    assert_eq!(at, all.len(), "every sample pushed");
    let n = all.len() as u64;
    let fresh = store.read_run(w.id()).expect("a fresh reader");
    let stored = fresh.chain_of(id).series_summaries(id, 0, 0..n).expect("summaries");
    let stored_to = stored.nodes.last().map_or(0, |node| node.first_item + node.items);
    let folded = held.chain_of(id).series_summaries(id, 0, 0..n).expect("summaries");
    let mut flagged = 0;
    for node in &folded.nodes {
        let of = node.first_item..node.first_item + node.items;
        let want = all[of.start as usize..of.end as usize].iter().fold(0, |a, b| a | b);
        assert_eq!(node.node.channels[0].flags, want, "the samples {of:?}");
        flagged += usize::from(want != 0 && of.start >= stored_to);
    }
    assert!(flagged > 0, "flagged nodes past the stored ones, which end at {stored_to}");
    drop((held, fresh));
    w.close(CloseAs::Closed).expect("close");
}
}

/// The grid of the grid tests and its track.
fn grid() -> (TrackDefOwned, TrackId) {
    let def = crate::grid_tracks::grid(1, crate::grid_tracks::frequency());
    let id = eventfull_store::describe::track_def_id(&def);
    (def, id)
}

/// Push a time step for each of `words`, flagged so.
fn push_steps(g: &mut GridWriter<f32>, words: &[u32]) {
    for run in words.chunk_by(|a, b| a == b) {
        let values = vec![run[0] as f32; run.len() * g.step_len()];
        g.push_flagged(&values, run[0]).expect("steps");
    }
}

/// Grid `id` of `r` holds the flags `words` of its steps, whole and in ranges that cut runs.
fn assert_steps<P: PieceSources>(r: &ChainReader<P>, id: TrackId, words: &[u32]) {
    let n = words.len() as u64;
    for range in [0..u64::MAX, 0..n, 5..15, 20..35, 62..66, 125..131, n..n + 10, 7..7] {
        let (got, ended) = read(r, id, range.clone());
        ended.unwrap_or_else(|e| panic!("flags of steps {range:?}: {e:?}"));
        assert_eq!(got, runs_of(words, range.clone()), "{range:?} of {n} steps");
    }
}

/// A closed run under `root` with the grid, its steps flagged `words`, in chunks of a few hundred steps.
fn write_grid(root: &Path, words: &[u32]) -> RunId {
    let options = RunOptions { chunk_bytes: 12 << 10, ..RunOptions::deterministic() };
    let mut w = common::InProject::create(root, &common::run_record(5), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut g = w.add_grid_track::<f32>(&grid().0, Tick(0), None).expect("grid");
    push_steps(&mut g, words);
    drop(g);
    w.close(CloseAs::Closed).expect("close").id
}

#[test]
fn a_grids_flags_come_back_by_time_step() {
    let words = words(3_000);
    let (_, id) = grid();
    let root = tempfile::tempdir().expect("scratch");
    let run = write_grid(root.path(), &words);
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        assert_steps(open(root.path(), run, mode).chain_of(id), id, &words);
    }
}

/// A grid being written gives the flags of its sealed and its open time steps as one, over a gap in time too.
#[test]
fn a_live_grid_gives_the_flags_of_its_open_steps() {
    let all = words(400);
    let (def, id) = grid();
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = store.begin_run(&common::run_record(5), RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let mut at = 0;
    for (step, then) in [(5, ""), (20, ""), (40, "seal"), (1, ""), (69, "gap"), (3, ""), (262, "seal")] {
        push_steps(&mut g, &all[at..at + step]);
        at += step;
        assert_steps(store.read_run(w.id()).expect("read").chain_of(id), id, &all[..at]);
        match then {
            "seal" => g.seal().expect("sealed"),
            "gap" => g.gap(Tick(1_000_000)).expect("a gap"),
            _ => {}
        }
        assert_steps(store.read_run(w.id()).expect("read").chain_of(id), id, &all[..at]);
    }
    assert_eq!(at, all.len(), "every step pushed");
    let run = w.id();
    drop(g);
    w.close(CloseAs::Closed).expect("close");
    assert_steps(store.read_run(run).expect("read").chain_of(id), id, &all);
}

/// Flags that change at each step end a grid's chunks early.
#[test]
fn a_grid_of_more_runs_than_a_chunk_holds_reads() {
    let words: Vec<u32> = (0..2 * FLAG_RUNS_MAX as u32 + 100).map(|i| 1 + i % 2).collect();
    let (_, id) = grid();
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(5), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut g = w.add_grid_track::<f32>(&grid().0, Tick(0), None).expect("grid");
    push_steps(&mut g, &words);
    drop(g);
    let run = w.close(CloseAs::Closed).expect("close").id;
    assert_steps(open(root.path(), run, ReadMode::Prefix).chain_of(id), id, &words);
}

/// A rotten chunk of the tile the flags are read from is named, one of another tile costs no flag.
#[test]
fn a_rotten_chunk_of_a_grid_gives_no_flags() {
    let words: Vec<u32> = (0..3_000).map(|i| 1 + i / 7 % 2).collect();
    let (_, id) = grid();
    // the second chunk of the first tile, then of the last one
    for first_tile in [true, false] {
        let root = tempfile::tempdir().expect("scratch");
        let run = write_grid(root.path(), &words);
        let bad = {
            let r = open(root.path(), run, ReadMode::Prefix);
            let index = r.chain_of(id).grid_index(id).expect("a grid");
            let chunks: Vec<_> = index.cell_chunks().map(|(tile, c)| (tile, *c)).collect();
            let tile = if first_tile { chunks.first() } else { chunks.last() }.expect("chunks").0;
            chunks.iter().filter(|(t, _)| *t == tile).nth(1).expect("several chunks a tile").1
        };
        let path = common::project_path(root.path());
        let mut bytes = std::fs::read(&path).expect("the project file");
        // in the payload's last bytes, before the block's CRC
        bytes[(bad.offset + u64::from(bad.len)) as usize - 8] ^= 0x20;
        std::fs::write(&path, bytes).expect("write");
        if !first_tile {
            assert_steps(open(root.path(), run, ReadMode::Prefix).chain_of(id), id, &words);
            continue;
        }
        let r = open(root.path(), run, ReadMode::Prefix);
        let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
        assert_eq!(got, runs_of(&words, 0..bad.first_item), "the flags before it");
        assert!(matches!(ended, Err(StoreError::Damaged(_))), "{ended:?}");
        let mut left = words.clone();
        left[bad.first_item as usize..(bad.first_item + bad.count) as usize].fill(0);
        let r = open(root.path(), run, ReadMode::Salvage);
        let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
        ended.expect("a salvaging read");
        assert_eq!(got, runs_of(&left, 0..u64::MAX), "those of the other chunks");
    }
}

crate::common::on_both_layouts! {
/// A compact that removes the run before it moves the run's chunks: their flags go with them, in this store and in the
/// next open.
fn a_compact_keeps_the_flags_of_the_runs_left() {
    let words = words(600);
    let id = crate::series::id(&def(1));
    for chain in chains() {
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
}

crate::common::on_both_layouts! {
fn a_copy_of_a_run_holds_its_flags() {
    let words = words(600);
    let id = crate::series::id(&def(1));
    for chain in chains() {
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

crate::common::on_both_layouts! {
/// A chunk without a flagged sample is the samples alone, as a build before this wrote it, and reads as no flags: only
/// the chunks that hold a flag have the column.
fn a_chunk_without_a_flag_has_no_flags_column() {
    let root = tempfile::tempdir().expect("scratch");
    let mut words = vec![0; 4 * CHUNK as usize];
    let run = write(root.path(), crate::common::own_series(), 1, &words, small());
    assert_eq!(columns(root.path(), run), vec![vec![ColumnKind::Samples]; 4]);
    assert_reads(open(root.path(), run, ReadMode::Prefix).chain_of(crate::series::id(&def(1))), 1, &words);

    let root = tempfile::tempdir().expect("scratch");
    words[2 * CHUNK as usize + 3] = 7;
    let run = write(root.path(), crate::common::own_series(), 1, &words, small());
    let mut want = vec![vec![ColumnKind::Samples]; 4];
    want[2].push(ColumnKind::Flags);
    assert_eq!(columns(root.path(), run), want, "the flags of one chunk are in no other");
}
}

crate::common::on_both_layouts! {
/// More runs than a chunk's column holds seal the chunk early, and every flag reads back: runs apart by samples of no
/// flag, and runs that touch, which fill the column to its last run.
fn more_runs_than_a_chunk_holds_seal_it_early() {
    let n = 2 * FLAG_RUNS_MAX as u64 + 100;
    for words in [
        (0..n).map(|i| (i % 2) as u32).collect::<Vec<_>>(),
        (0..n).map(|i| 1 + (i % 2) as u32).collect(),
    ] {
        let root = tempfile::tempdir().expect("scratch");
        let run = write(root.path(), crate::common::own_series(), 1, &words, RunOptions::deterministic());
        assert_eq!(columns(root.path(), run), vec![vec![ColumnKind::Samples, ColumnKind::Flags]; 3]);
        assert_reads(open(root.path(), run, ReadMode::Prefix).chain_of(crate::series::id(&def(1))), 1, &words);
    }
}
}

/// Chunk `k` of run `run`'s series written again with the bytes `column` as its flag runs, whatever they say, its CRCs
/// good: a file that someone made. The chunk keeps its length: a longer column takes the room of its last samples,
/// which no read of flags decodes. The chunk's samples.
fn forge(root: &Path, run: RunId, k: usize, column: &[u8]) -> Range<u64> {
    forge_in(root, run, k, (Codec::FLAG_RUNS, column))
}

/// [forge] of a flags column in codec `codec`.
fn forge_in(root: &Path, run: RunId, k: usize, (codec, column): (Codec, &[u8])) -> Range<u64> {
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
            codec,
            param: 0,
            len: column.len(),
        },
    ];
    let padding = old.len() - ww_tape::chunk::chunk_len(&head, &specs, 0);
    let mut new = vec![0; old.len()];
    let at = ww_tape::BlockId::new(block.session, block.seq);
    ww_tape::chunk::write_chunk(&mut new, at, &head, &[(specs[0], samples_bytes), (specs[1], column)], padding).expect("written");
    // the writer refuses such flags, so they are written under another kind, renamed here with the head's CRC
    let entry = [UNKNOWN, codec.0, 0, 0];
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
    let samples = r.chain_of(id).samples::<i32>(id, None).expect("samples");
    for run in samples.runs.iter().filter(|run| !run.suspect) {
        let items = run.first_index..run.first_index + run.values.len() as u64;
        assert!(
            items.end <= bad.start || bad.end <= items.start,
            "{what}: samples {items:?} without their flags pass for good"
        );
    }
}

crate::common::on_both_layouts! {
/// Flags in a codec this build doesn't know: the samples read, a prefix read says at which chunk the flags don't, and a
/// salvaging one goes on past them.
fn flags_in_an_unknown_codec_leave_the_samples() {
    let words = words(4 * CHUNK);
    let id = crate::series::id(&def(1));
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), crate::common::own_series(), 1, &words, small());
    let at = forge_in(root.path(), run, 1, (Codec(200), &column(&[(0, 6, 1)])));
    let r = open(root.path(), run, ReadMode::Prefix);
    let want: Vec<i32> = (0..).take(words.len()).collect();
    assert_eq!(samples(r.chain_of(id), id, 1), want, "every sample reads");
    let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
    assert_eq!(got, runs_of(&words, 0..at.start), "the flags before it");
    assert!(matches!(ended, Err(StoreError::Damaged(_))), "{ended:?}");
    let mut left = words.clone();
    left[at.start as usize..at.end as usize].fill(0);
    let r = open(root.path(), run, ReadMode::Salvage);
    let (got, ended) = read(r.chain_of(id), id, 0..u64::MAX);
    ended.expect("a salvaging read");
    assert_eq!(got, runs_of(&left, 0..u64::MAX), "those of the other chunks");
}
}

crate::common::on_both_layouts! {
/// A flags column that no writer writes, in a block whose CRCs are good, makes its chunk a damaged one: named by the
/// read, never a panic, and the other chunks read. A good column forged the same way reads.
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
        let run = write(root.path(), crate::common::own_series(), 1, &words, small());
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
}

crate::common::on_both_layouts! {
/// A column of one run more than a chunk may hold is refused by its length, its runs not taken.
fn a_flags_column_of_too_many_runs_is_a_damaged_chunk() {
    let words: Vec<u32> = (0..FLAG_RUNS_MAX as u32 + 100).map(|i| 1 + i % 2).collect();
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), crate::common::own_series(), 1, &words, RunOptions::deterministic());
    let runs: Vec<(u32, u32, u32)> = (0..=FLAG_RUNS_MAX as u32).map(|i| (i, 1, 1 + i % 2)).collect();
    let at = forge(root.path(), run, 0, &column(&runs));
    assert_eq!(at, 0..FLAG_RUNS_MAX as u64);
    assert_damaged(root.path(), run, &words, &at, "too many runs");
}
}

crate::common::on_both_layouts! {
/// A chunk whose bytes rotted gives no flags, which its bad bytes may have changed.
fn a_rotten_chunk_gives_no_flags() {
    let words = words(4 * CHUNK);
    let id = crate::series::id(&def(1));
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), crate::common::own_series(), 1, &words, small());
    let c = open(root.path(), run, ReadMode::Prefix).chain_of(id).chunks(id).expect("chunks")[1];
    let path = common::stream_path(root.path(), run, id);
    let mut bytes = std::fs::read(&path).expect("the stream file");
    // in the payload's last bytes, before the block's CRC
    bytes[(c.offset + u64::from(c.len)) as usize - 8] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    assert_damaged(root.path(), run, &words, &(CHUNK..2 * CHUNK), "a rotten chunk");
}
}

#[test]
fn a_track_the_run_does_not_hold_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let run = write(root.path(), SeriesChain::Shared, 1, &words(100), small());
    let r = open(root.path(), run, ReadMode::Prefix);
    let (got, ended) = read(&r.events, TrackId(1), 0..100);
    assert!(got.is_empty() && matches!(ended, Err(StoreError::Refused(_))), "{ended:?}");
}
