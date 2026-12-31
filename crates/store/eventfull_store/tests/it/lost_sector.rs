//! A sector lost anywhere in the files of a project closed twice (CORE-19): it opens, tells what is damaged, reads the
//! rest, and takes no item under the number of a lost one.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use eventfull_core::{RunId, TrackId};
use eventfull_store::check::{Check, Verdict, check};
use eventfull_store::{CloseAs, EntriesLost, Follow, Refused, RunOptions, RunRefused, SeriesChain, Store, StoreError, StoreOptions};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::{BlockKind, ElementDesc, FileBlocks, SampleShape, TapeReader, TrackDefOwned};

use crate::common::{self, project_path};
use crate::prune::notes;
use crate::series::{period_48k, series_track, voltage, wave_i32};

const SECTOR: usize = 4 << 10;
/// Items and samples of each track, the seed of the run told by their values
const ITEMS: u64 = 400;
const SAMPLES: u64 = 3_000;
/// The payload of the item a reopened run takes
const NEW: &[u8] = b"written on";

fn id(def: &TrackDefOwned) -> TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// A series in a stream file of its own.
fn streamed() -> TrackDefOwned {
    let shape = SampleShape::scalar(ElementDesc::of(ww_tape::Element::I32));
    series_track(11, 1, "adc.streamed", shape, period_48k(), Magnitude::pow10(-3))
}

fn options() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 64;
    o
}

/// The payload of item `n` of the run made with `seed`.
fn payload(seed: u64, n: u64) -> Vec<u8> {
    let mut x = (seed << 32) | n | 1 << 63;
    let bytes = [0; 64].map(|_: u8| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    });
    bytes.to_vec()
}

fn samples(seed: u64) -> Vec<i32> {
    wave_i32(SAMPLES as usize, seed as i32)
}

fn begin(store: &Store, seed: u64, pad: usize) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::padded_record(seed, pad), options()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&notes()).expect("notes");
    let codec = || eventfull_store::default_codec(ElementDesc::of(ww_tape::Element::I32));
    w.chain = SeriesChain::Shared;
    w.add_series_track(&voltage(), Tick(0), codec()).expect("voltage");
    w.chain = SeriesChain::Own;
    w.add_series_track(&streamed(), Tick(0), codec()).expect("streamed");
    for i in 0..ITEMS {
        let at = Tick(i.cast_signed() * 1_000);
        w.push(2, at, at, 0, &payload(seed, i)).expect("push");
    }
    w.push_samples(10, &samples(seed)).expect("samples");
    w.push_samples(11, &samples(seed)).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// A project of four runs closed twice: its file, its bytes and its runs with their seeds.
struct Twice {
    root: tempfile::TempDir,
    path: PathBuf,
    bytes: Vec<u8>,
    runs: Vec<(RunId, u64)>,
}

impl Twice {
    fn new() -> Self {
        Self::padded(0)
    }

    /// With `pad` bytes more in each run's record, so that the blocks behind lie elsewhere.
    fn padded(pad: usize) -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let mut runs = Vec::new();
        for round in 0..2 {
            let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
            runs.extend((1..3).map(|n| round * 10 + n).map(|seed| (begin(&store, seed, pad), seed)));
            store.close().expect("close");
        }
        let bytes = std::fs::read(&path).expect("read");
        Self { root, path, bytes, runs }
    }

    /// The project with `bytes` in place of those of `file`, one of its files, in a folder of its own.
    fn with(&self, file: &Path, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let to = tempfile::tempdir().expect("scratch");
        for from in files(self.root.path()) {
            let at = to.path().join(from.strip_prefix(self.root.path()).expect("within"));
            std::fs::create_dir_all(at.parent().expect("a folder")).expect("folder");
            std::fs::copy(&from, &at).expect("copy");
        }
        let hurt = to.path().join(file.strip_prefix(self.root.path()).expect("within"));
        std::fs::write(hurt, bytes).expect("write");
        let path = to.path().join(self.path.strip_prefix(self.root.path()).expect("within"));
        (to, path)
    }
}

/// Every file under `folder`, but locks.
fn files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(folder).expect("list") {
        let path = e.expect("entry").path();
        if path.is_dir() {
            out.extend(files(&path));
        } else if path.extension().is_some_and(|e| e == "wwt") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// `bytes` with each sector lost in turn, its bytes zeros, and where it lies.
fn sectors(bytes: &[u8]) -> impl Iterator<Item = (Range<usize>, Vec<u8>)> {
    (0..bytes.len()).step_by(SECTOR).map(|at| {
        let sector = at..(at + SECTOR).min(bytes.len());
        let mut hurt = bytes.to_vec();
        hurt[sector.clone()].fill(0);
        (sector, hurt)
    })
}

/// The blocks of `bytes` with their kinds.
fn blocks(bytes: &[u8]) -> Vec<(Range<usize>, BlockKind)> {
    let mut out: Vec<(Range<usize>, BlockKind)> = Vec::new();
    let mut blocks = FileBlocks::new(bytes);
    while let Some(b) = blocks.next_block() {
        let kind = b.expect("good").kind;
        let at = usize::try_from(blocks.offset()).expect("fits");
        if let Some(l) = out.last_mut() {
            l.0.end = at;
        }
        out.push((at..bytes.len(), kind));
    }
    out
}

/// What reads of a run made with `seed`: its items and samples, each the one written under its number or, past them, one
/// written on. None when the run is not found or lacks its tracks.
#[derive(Debug, Default, PartialEq, Eq)]
struct Reads {
    items: u64,
    series: [u64; 2],
    /// Items and samples past those first written
    new: [u64; 3],
}

fn reads(store: &Store, (run, seed): (RunId, u64)) -> Option<Reads> {
    let r = store.read_run(run).ok()?;
    let mut out = Reads::default();
    let mut seen = BTreeSet::new();
    if let Ok(read) = r.chain_of(id(&notes())).items(id(&notes()), None) {
        for i in read.items {
            assert!(seen.insert(i.ordinal), "{run:?}: two items number {}", i.ordinal);
            if i.payload == NEW {
                assert!(i.ordinal >= ITEMS, "{run:?}: an item written on has the number {} of another", i.ordinal);
                out.new[0] += 1;
            } else {
                assert_eq!(
                    (i.payload, i.start),
                    (payload(seed, i.ordinal), i.ordinal.cast_signed() * 1_000),
                    "{run:?} item {}",
                    i.ordinal
                );
                out.items += 1;
            }
        }
    }
    for (k, def) in [voltage(), streamed()].iter().enumerate() {
        let chain = r.chain_of(id(def));
        let Ok(read) = chain.samples::<i32>(id(def), None) else {
            continue;
        };
        let truth = samples(seed);
        for (n, v) in read.runs.iter().flat_map(|r| (r.first_index..).zip(&r.values)) {
            match truth.get(n as usize) {
                Some(t) => assert_eq!(v, t, "{run:?} series {k} sample {n}"),
                None => out.new[k + 1] += 1,
            }
            out.series[k] += 1;
        }
        let (timeline, _) = chain.series_timeline(id(def)).expect("timeline");
        for s in timeline.stretches() {
            assert_eq!(
                (s.grid.grid_index, s.grid.grid_tick),
                (0, 0),
                "{run:?} series {k}: samples lie where they were taken"
            );
        }
    }
    Some(out)
}

const WHOLE: Reads = Reads { items: ITEMS, series: [SAMPLES; 2], new: [0; 3] };

/// Reopen `run` and write an item and samples on: false where the store refuses, for want of the end of a track.
fn write_on(store: &Store, run: RunId) -> bool {
    let w = match store.reopen(run, options()) {
        Ok(w) => w,
        Err(StoreError::Runs(RunRefused::EndLost { .. } | RunRefused::NotFound { .. } | RunRefused::Unreadable { .. })) => return false,
        Err(e) => panic!("{run:?}: {e:?}"),
    };
    let w = common::W::new(w);
    if let Some(n) = w.track_number(id(&notes())) {
        let mut h = w.events(n).expect("the notes again");
        h.push(Tick(1_000_000), Tick(1_000_000), 0, NEW).expect("push");
    }
    for def in [voltage(), streamed()] {
        let Some(n) = w.track_number(id(&def)) else { continue };
        let mut s = w.series(n).expect("the series again");
        s.continue_grid().expect("a grid");
        s.push_samples(&[7_i32; 5]).expect("samples");
    }
    w.close(CloseAs::Closed).expect("close");
    true
}

/// A compact of the project at `path`, open as `store`, only its indexes damaged, writes them again and says so.
fn repaired(twice: &Twice, path: &Path, store: &Store) {
    let done = store.compact().expect("compacted");
    assert!(!done.repaired.is_empty() && done.runs.is_empty() && done.unsure.is_empty(), "{done:?}");
    let again = store.compact().expect("nothing left to do");
    assert!(again.repaired.is_empty() && again.bytes_freed() == 0, "{again:?}");
    assert!(twice.runs.iter().all(|r| reads(store, *r) == Some(WHOLE)));
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!((checked.verdict(), checked.damaged_indexes), (Verdict::Whole, 0), "{checked:?}");
}

/// Whether a block of kind `k` holds no data: an index, or part of a piece's end.
fn is_structure(k: BlockKind) -> bool {
    matches!(
        k,
        BlockKind::Index | BlockKind::Close | BlockKind::Tail | BlockKind::AppendHead | BlockKind::CloseSummary
    )
}

/// Whether the bytes `at` of the file of `twice` hold only pages of indexes that an open leaves unread: those that list chunks,
/// summaries and puts of states. The heads of indexes and the pages of records are read.
fn is_left_unread(twice: &Twice, at: &Range<usize>) -> bool {
    let t = TapeReader::open(&twice.bytes[..]).expect("a tape");
    let meets = |r: &Range<usize>| r.start < at.end && at.start < r.end;
    let span = |p: &ww_tape::reader::IndexPage| {
        let (from, len) = p.span().expect("in a final index");
        let from = usize::try_from(from).expect("fits");
        from..from + usize::try_from(len).expect("fits")
    };
    let pages: Vec<_> = t.piece_pages(0).expect("pages").iter().map(|p| (span(p), p.key.kind)).collect();
    blocks(&twice.bytes)
        .iter()
        .filter(|(index, kind)| *kind == BlockKind::Index && meets(index))
        .all(|(index, _)| {
            let of_index = || pages.iter().filter(|(p, _)| index.start <= p.start && p.end <= index.end);
            let first = of_index().map(|(p, _)| p.start).min().unwrap_or(index.end);
            at.start >= first && of_index().filter(|(p, _)| meets(p)).all(|(_, kind)| *kind != BlockKind::Records)
        })
}

/// An index lost with the bytes `at` is told by the check, and by the open (`lost`) but where only pages it leaves unread are lost;
/// nothing else is told.
fn told(twice: &Twice, at: &Range<usize>, lost: &EntriesLost, checked: &Check) {
    assert!(lost.is_empty(), "{at:?}: {lost:?}");
    assert!(
        !lost.indexes.is_empty() || is_left_unread(twice, at),
        "{at:?}: the open read the index and says nothing"
    );
    assert_eq!(checked.verdict(), Verdict::Damaged { calls: 0, repairable: true }, "{at:?}: {checked:?}");
    assert!(checked.damaged_indexes > 0, "{at:?}: {checked:?}");
}

/// The last page of an older index alone lost, which lists puts of a state: the open leaves it unread and says nothing of it, a check
/// tells of it, and a compact writes it again.
#[test]
fn a_page_an_open_leaves_unread_is_told_by_a_check() {
    let twice = Twice::new();
    let index = blocks(&twice.bytes).into_iter().find(|(_, k)| *k == BlockKind::Index).expect("an index").0;
    let page = index.end - 26..index.end;
    assert!(is_left_unread(&twice, &page) && !is_left_unread(&twice, &index), "{index:?}");
    let mut hurt = twice.bytes.clone();
    hurt[page.clone()].fill(0);
    let (_root, path) = twice.with(&twice.path, &hurt);
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opened");
    assert!(twice.runs.iter().all(|r| reads(&store, *r) == Some(WHOLE)));
    told(&twice, &page, &store.project().lost(), &checked);
    repaired(&twice, &path, &store);
}

/// A chunk whose head reads and whose data doesn't is data lost: a check counts it, with no read of its track.
#[test]
fn a_check_counts_a_chunk_with_damaged_data() {
    let twice = Twice::new();
    let events = blocks(&twice.bytes).into_iter().filter(|(_, kind)| *kind == BlockKind::Events);
    let chunks: Vec<usize> = events.map(|(at, _)| at.start.midpoint(at.end)).collect();
    assert!(chunks.len() > 8, "{} chunks", chunks.len());
    for at in [chunks[0], chunks[chunks.len() / 2]] {
        let mut hurt = twice.bytes.clone();
        hurt[at] ^= 0x55;
        let (_root, path) = twice.with(&twice.path, &hurt);
        let checked = check(&path, &StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{at}: {e:?}"));
        assert_eq!((checked.damaged_data, checked.damaged_indexes), (1, 0), "{at}: {checked:?}");
    }
}

/// Whether `sector` holds bytes of a close and of its tail, in a piece written on behind them.
fn is_older_end(kinds: &[(Range<usize>, BlockKind)], sector: &Range<usize>) -> bool {
    let meets = |k: &(Range<usize>, BlockKind)| k.0.start < sector.end && sector.start < k.0.end;
    let end = |w: &[(Range<usize>, BlockKind)]| matches!(w, [close, tail, _] if close.1 == BlockKind::Close && tail.1 == BlockKind::Tail && meets(close) && meets(tail));
    kinds.windows(3).any(end)
}

/// The close and the tail of an earlier writer lost in one sector: the project opens to write all the same.
#[test]
#[ignore = "CORE-273: a resume goes on behind a lost close only where its tail reads"]
fn a_project_whose_older_end_is_lost_opens_to_write() {
    for twice in (0..PADS).map(|n| Twice::padded(n * PAD_STEP)) {
        let kinds = blocks(&twice.bytes);
        for (sector, hurt) in sectors(&twice.bytes).filter(|(s, _)| is_older_end(&kinds, s)) {
            let (_root, path) = twice.with(&twice.path, &hurt);
            Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{sector:?}: {e:?}"));
        }
    }
}

/// Bytes the blocks of the layouts tried lie apart by, and how many layouts: an index, a close and what follows it lie in
/// sectors in every way.
const PAD_STEP: usize = 251;
const PADS: usize = 16;

/// A sector lost at any place but the first of the project file, which names the project: it opens. With only an index or a
/// close there, all reads, the open tells of it, and a check calls the project damaged and repairable. Not to write where CORE-273 says.
#[test]
fn a_lost_sector_closes_no_project() {
    lose_each_sector(&Twice::new(), |_| true);
}

/// As [a_lost_sector_closes_no_project] of the sectors that hold part of an index or of a piece's end, wherever these lie.
#[test]
fn a_sector_of_an_index_is_told_alike_in_every_layout() {
    for pad in (1..PADS).map(|n| n * PAD_STEP) {
        lose_each_sector(&Twice::padded(pad), |hit| hit.iter().any(|k| is_structure(*k)));
    }
}

/// Lose each sector of the file of `twice` that holds blocks of kinds that `which` takes.
fn lose_each_sector(twice: &Twice, which: impl Fn(&[BlockKind]) -> bool) {
    let kinds = blocks(&twice.bytes);
    let (mut indexes, mut whole) = (0, 0);
    for (sector, hurt) in sectors(&twice.bytes) {
        let meets = |r: &Range<usize>| r.start < sector.end && sector.start < r.end;
        let hit: Vec<BlockKind> = kinds.iter().filter(|(r, _)| meets(r)).map(|k| k.1).collect();
        // zeros already: nothing is lost
        if hurt == twice.bytes || !which(&hit) {
            continue;
        }
        indexes += usize::from(hit.iter().all(|k| is_structure(*k)));
        whole += lose(twice, &sector, &hurt, &hit, is_older_end(&kinds, &sector));
    }
    assert!(indexes > 0, "no sector holds an index alone");
    assert!(whole > 0, "no run reads whole");
}

/// The project of `twice` with `sector` of its file lost, as `hurt`: it opens and tells what the blocks `hit` held. With
/// `older_end` lost it opens to read alone (CORE-273). How many runs read whole.
fn lose(twice: &Twice, sector: &Range<usize>, hurt: &[u8], hit: &[BlockKind], older_end: bool) -> usize {
    let (_root, path) = twice.with(&twice.path, hurt);
    let checked = check(&path, &StoreOptions::deterministic());
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh);
    if sector.start == 0 {
        assert!(matches!(store, Err(StoreError::Refused(Refused::NotAProject))), "{sector:?}: {store:?}");
        return 0;
    }
    let store = store.unwrap_or_else(|e| panic!("{sector:?}: {e:?}"));
    let checked = checked.unwrap_or_else(|e| panic!("{sector:?}: {e:?}"));
    let got: Vec<_> = twice.runs.iter().map(|r| reads(&store, *r)).collect();
    let whole = got.iter().filter(|g| g.as_ref() == Some(&WHOLE)).count();
    let writes = Store::open(&path, StoreOptions::deterministic());
    if older_end && let Err(e) = &writes {
        assert!(format!("{e:?}").contains("GoodBlockAfterCut"), "{sector:?}: {e:?}");
        assert_eq!(whole, got.len(), "{sector:?}: {got:?}");
        return whole;
    }
    // what lies behind the damage is found by an open to read as by one to write
    let writes = writes.unwrap_or_else(|e| panic!("{sector:?}: {e:?}"));
    assert_eq!(writes.project().state().runs.len(), store.project().state().runs.len(), "{sector:?}");
    assert_eq!(got, twice.runs.iter().map(|r| reads(&writes, *r)).collect::<Vec<_>>(), "{sector:?}");
    let lost = store.project().lost();
    drop(store);
    // the file's end lost is what a crash leaves: no damage, and the next writer ends the piece
    let (at_end, has_index) = (sector.end >= twice.bytes.len(), hit.contains(&BlockKind::Index));
    if hit.iter().all(|k| is_structure(*k)) {
        assert_eq!(whole, got.len(), "{sector:?}: {got:?}");
        if has_index && !at_end {
            told(twice, sector, &lost, &checked);
            repaired(twice, &path, &writes);
        }
    } else if !at_end {
        // a put or a block of data lost beside an index is never passed over as part of it
        let is_told = checked.damaged_data > 0 || !checked.undecided.is_empty();
        assert!(is_told, "{sector:?}: {hit:?} {checked:?}");
        assert!(!has_index || writes.compact().is_err(), "{sector:?}: a compact leaves nothing out unsaid");
    }
    whole
}

/// Definitions, items and slots are puts, which no block counts: one that doesn't read is no damaged index, and a compact
/// that has an index to repair refuses rather than leave it out.
#[test]
fn a_compact_passes_over_no_lost_put() {
    let twice = Twice::new();
    let mut puts = Vec::new();
    let mut walk = FileBlocks::new(&twice.bytes[..]);
    while let Some(b) = walk.next_block() {
        let b = b.expect("good");
        if b.is_repeat() {
            let middle = b.bytes().len() / 2;
            puts.push(usize::try_from(walk.offset()).expect("fits") + middle);
        }
    }
    assert!(puts.len() > 8, "{} blocks of puts", puts.len());
    let index = blocks(&twice.bytes).into_iter().find(|(_, k)| *k == BlockKind::Index).expect("an index").0;
    for at in puts {
        let mut hurt = twice.bytes.clone();
        hurt[at] ^= 0x55;
        hurt[index.end - 8] ^= 0x55;
        let (_root, path) = twice.with(&twice.path, &hurt);
        let checked = check(&path, &StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{at}: {e:?}"));
        assert_eq!(checked.damaged_indexes, 1, "{at}: {checked:?}");
        let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{at}: {e:?}"));
        let done = store.compact();
        assert!(done.is_err(), "{at}: {done:?}");
        assert_eq!(std::fs::read(&path).expect("read").get(..at), hurt.get(..at), "{at}: the file stays");
    }
}

/// A run written on after a sector was lost, in the project file or in a stream file: no item gets the number of
/// another, no sample lies earlier than it was taken, or the reopen is refused. What read before reads after.
#[test]
fn a_run_written_on_gives_no_number_twice() {
    let twice = Twice::new();
    let (mut taken, mut refused) = (0, 0);
    for file in files(twice.root.path()) {
        let bytes = std::fs::read(&file).expect("read");
        for (sector, hurt) in sectors(&bytes) {
            let (_root, path) = twice.with(&file, &hurt);
            let Ok(store) = Store::open(&path, StoreOptions::deterministic()) else {
                assert_eq!(sector.start, 0, "{file:?} {sector:?}");
                continue;
            };
            let before: Vec<_> = twice.runs.iter().map(|r| reads(&store, *r)).collect();
            let on: Vec<bool> = twice.runs.iter().map(|(run, _)| write_on(&store, *run)).collect();
            store.close().expect("close");
            let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{file:?} {sector:?}: {e:?}"));
            for ((run, before), on) in twice.runs.iter().zip(before).zip(on) {
                let after = reads(&store, *run);
                if on {
                    taken += 1;
                } else {
                    refused += 1;
                    assert_eq!(after, before, "{file:?} {sector:?} {run:?}: refused, and it still reads");
                }
            }
        }
    }
    assert!(taken > refused, "{taken} written on, {refused} refused");
    assert!(refused > 0, "no reopen was refused for want of an end");
}
