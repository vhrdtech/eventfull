//! A sector lost anywhere in the files of a project closed twice (CORE-19): it opens, tells what is damaged, reads the
//! rest, and takes no item under the number of a lost one.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use eventfull_core::{EntryOwned, RunId, TrackId};
use eventfull_store::check::{Check, Verdict, check};
use eventfull_store::{
    BankChain, BankOptions, CloseAs, EntriesLost, Follow, ProjectLayout, ProjectOptions, Refused, RunOptions, RunReader, RunRefused,
    SeriesChain, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;
use exact_units::Magnitude;
use shrink_wrap::DeserializeShrinkWrapOwned;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::GapCause;
use ww_tape::{BlockKind, ElementDesc, FileBlocks, RecordTrack, Recovery, SampleShape, TapeReader, TrackDefOwned, TrackKindOwned};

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

/// Banks of one wire, in the project file and in a stream file: their numbers.
fn banks() -> [(u32, BankChain); 2] {
    [(12, BankChain::Shared), (13, common::own_bank())]
}
/// Changes of each bank, a chunk for every [CHUNK_CHANGES] of them
const CHANGES: u64 = 400;
const CHUNK_CHANGES: u64 = 50;

fn bank(number: u32) -> TrackDefOwned {
    let wire = SignalDefOwned {
        width: UNib32(1),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let levels = LevelsDefOwned {
        signals: vec![wire],
        scopes: Vec::new(),
        names: Vec::new(),
        value_names: Vec::new(),
        early: 0,
    };
    TrackDefOwned {
        items: ww_tape::ItemsOwned::RawBytes,
        kind: TrackKindOwned::Levels(levels),
        relations: Vec::new(),
        ..common::track(
            number,
            1,
            &format!("bank.{number}"),
            "bank",
            ww_tape::EventsDef { ends: eventfull_core::Ends::Spans, flags: true },
        )
    }
}

fn bank_options(chain: BankChain) -> BankOptions {
    BankOptions { chain, ..BankOptions::default() }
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
    w.chain = crate::common::own_series();
    w.add_series_track(&streamed(), Tick(0), codec()).expect("streamed");
    for i in 0..ITEMS {
        let at = Tick(i.cast_signed() * 1_000);
        w.push(2, at, at, 0, &payload(seed, i)).expect("push");
    }
    w.push_samples(10, &samples(seed)).expect("samples");
    w.push_samples(11, &samples(seed)).expect("samples");
    for (number, chain) in banks() {
        let mut b = w.add_bank_track(&bank(number), Tick(0), bank_options(chain)).expect("a bank");
        b.push_word(0, Tick(0), 0).expect("its first level");
        for n in 1..=CHANGES {
            b.push_word(0, Tick(n.cast_signed()), n & 1).expect("a change");
            if n % CHUNK_CHANGES == 0 {
                b.advance(Tick(n.cast_signed() + 1)).expect("in order");
                b.seal().expect("a chunk");
            }
        }
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// A project of four runs closed twice: its path, its file, the bytes of that and its runs with their seeds.
struct Twice {
    root: tempfile::TempDir,
    path: PathBuf,
    /// The project's file, [Self::path] itself but in a folder of pieces
    file: PathBuf,
    bytes: Vec<u8>,
    runs: Vec<(RunId, u64)>,
}

impl Twice {
    fn new() -> Self {
        Self::padded(0)
    }

    /// With `pad` bytes more in each run's record, so that the blocks behind lie elsewhere.
    fn padded(pad: usize) -> Self {
        Self::laid_out(ProjectLayout::default(), pad)
    }

    /// [Self::padded], the project's file laid out as `layout`.
    fn laid_out(layout: ProjectLayout, pad: usize) -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let mut runs = Vec::new();
        for round in 0..2 {
            let store = Store::open(&path, laid_out(layout)).expect("open");
            runs.extend((1..3).map(|n| round * 10 + n).map(|seed| (begin(&store, seed, pad), seed)));
            store.close().expect("close");
        }
        let file = newest_file(&path);
        let bytes = std::fs::read(&file).expect("read");
        Self { root, path, file, bytes, runs }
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

/// Options of a store that lays a new project out as `layout`.
fn laid_out(layout: ProjectLayout) -> StoreOptions {
    StoreOptions::new(ProjectOptions { layout, ..ProjectOptions::deterministic() })
}

/// The file the project at `path` goes on in: itself, or the newest piece of its folder.
fn newest_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        let pieces = ww_tape_fs::chain::piece_files(path).expect("listed");
        return pieces.into_iter().next_back().expect("a piece").path;
    }
    path.to_path_buf()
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
    banks: [u64; 2],
    /// Items, samples and changes past those first written
    new: [u64; 5],
}

/// Count into `out` the samples of the series of run `r` made with `seed`, each the one written under its number.
fn read_series((run, r): (RunId, &RunReader), seed: u64, out: &mut Reads) {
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
}

/// Count into `out` the changes of the banks of run `r`, each number once and those first written before those written on.
fn read_banks((run, r): (RunId, &RunReader), out: &mut Reads) {
    for (k, (number, _)) in banks().iter().enumerate() {
        let Ok(bank) = r.bank(id(&bank(*number))) else { continue };
        let mut taken = BTreeSet::new();
        for c in bank.chunks() {
            let is_new = c.first_tick > CHANGES.cast_signed() + 1;
            for n in c.first_item..c.end_item() {
                assert!(taken.insert(n), "{run:?} bank {number}: two changes number {n}");
                assert_eq!(n >= CHANGES, is_new, "{run:?} bank {number}: change {n} at {}", c.first_tick);
            }
            *(if is_new { &mut out.new[k + 3] } else { &mut out.banks[k] }) += c.count;
        }
    }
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
    read_series((run, &r), seed, &mut out);
    read_banks((run, &r), &mut out);
    Some(out)
}

const WHOLE: Reads = Reads {
    items: ITEMS,
    series: [SAMPLES; 2],
    banks: [CHANGES; 2],
    new: [0; 5],
};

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
    for (number, chain) in banks() {
        let Some(mut b) = w.track_number(id(&bank(number))).and_then(|n| w.bank(n)) else {
            continue;
        };
        b.set_options(bank_options(chain));
        let from = (b.known_to().0 + 1).max(1_000_000);
        b.restart(Tick(from), GapCause::NOT_RECORDED).expect("the bank again");
        for n in 0..4_u64 {
            b.push_word(0, Tick(from + n.cast_signed()), n & 1).expect("a change");
        }
        b.advance(Tick(from + 10)).expect("in order");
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

crate::common::on_both_layouts! {
/// The last page of an older index alone lost, which lists puts of a state: the open leaves it unread and says nothing of it, a check
/// tells of it, and a compact writes it again.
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
}

crate::common::on_both_layouts! {
/// A chunk whose head reads and whose data doesn't is data lost: a check counts it, with no read of its track.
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
}

/// Whether `sector` holds bytes of a close and of its tail, in a piece written on behind them.
fn is_older_end(kinds: &[(Range<usize>, BlockKind)], sector: &Range<usize>) -> bool {
    let meets = |k: &(Range<usize>, BlockKind)| k.0.start < sector.end && sector.start < k.0.end;
    let end = |w: &[(Range<usize>, BlockKind)]| matches!(w, [close, tail, _] if close.1 == BlockKind::Close && tail.1 == BlockKind::Tail && meets(close) && meets(tail));
    kinds.windows(3).any(end)
}

/// The entries in the blocks of `bytes` that read, as written.
fn entries(bytes: &[u8]) -> Vec<EntryOwned> {
    let (mut found, mut buf) = (Vec::new(), Vec::new());
    let mut blocks = FileBlocks::with_recovery(bytes, Recovery::Resync);
    while let Some(block) = blocks.next_block() {
        let Ok(block) = block else { continue };
        if !block.kind.holds_records() {
            continue;
        }
        let Ok(block) = block.decode(&mut buf) else { continue };
        for r in block.records() {
            let r = r.expect("a record");
            if let (RecordTrack::Data(_), Ok(e)) = (r.track, EntryOwned::from_ww_bytes_owned(r.item)) {
                found.push(e);
            }
        }
    }
    found
}

/// No entry in `after`, the project file `before` hurt and written on, takes the place of one of `before`: the lost ones too.
/// How many were written on.
fn takes_no_place_twice(before: &[u8], after: &[u8], what: &str) -> usize {
    let first: BTreeMap<u64, EntryOwned> = entries(before).into_iter().filter_map(|e| Some((e.place?, e))).collect();
    let mut taken = BTreeSet::new();
    for e in entries(after) {
        let Some(place) = e.place else { continue };
        if let Some(old) = first.get(&place) {
            assert_eq!(*old, e, "{what}: another entry has place {place}");
        } else {
            assert!(taken.insert(place), "{what}: two entries at place {place}");
        }
    }
    taken.len()
}

crate::common::on_both_layouts! {
/// The close and the tail of an earlier writer lost in one sector, wherever blocks lie, of a project closed twice: it opens
/// to write, each run is written on or refused, and nothing gets the number or the place of another.
fn a_project_whose_older_end_is_lost_opens_to_write() {
    lose_older_ends(ProjectLayout::File, false);
    lose_older_ends_under(ProjectLayout::File, false, LastTail::Torn);
    lose_older_ends(ProjectLayout::Pieces, false);
}
}

crate::common::on_both_layouts! {
/// As [a_project_whose_older_end_is_lost_opens_to_write], the runs written on by the second writer after the loss: what the
/// first could not prove of a track's end stays unproven.
fn a_second_open_after_a_lost_older_end_gives_no_number_twice() {
    lose_older_ends(ProjectLayout::File, true);
    lose_older_ends_under(ProjectLayout::File, true, LastTail::Torn);
    lose_older_ends(ProjectLayout::Pieces, true);
}
}

/// Lose the older end of projects laid out as `layout`, write on once it was opened and closed `again`, and read it all.
fn lose_older_ends(layout: ProjectLayout, again: bool) {
    lose_older_ends_under(layout, again, LastTail::Whole);
}

/// How a kill left the last tail of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastTail {
    Whole,
    /// By a kill in the last close: no index leads past a lost older end
    Torn,
}

/// As [lose_older_ends], the last tail left as `last` says.
fn lose_older_ends_under(layout: ProjectLayout, again: bool, last: LastTail) {
    let (mut opened, mut taken, mut refused) = (0, 0, 0);
    for twice in (0..PADS).map(|n| Twice::laid_out(layout, n * PAD_STEP)) {
        let kinds = blocks(&twice.bytes);
        for (sector, mut hurt) in sectors(&twice.bytes).filter(|(s, _)| is_older_end(&kinds, s)) {
            hurt.truncate(hurt.len() - usize::from(last == LastTail::Torn));
            let what = format!("{layout:?} {} {sector:?}, last tail {last:?}", twice.bytes.len());
            let (_root, path) = twice.with(&twice.file, &hurt);
            let open = || Store::open(&path, laid_out(layout)).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let mut store = open();
            opened += 1;
            let before: Vec<_> = twice.runs.iter().map(|r| reads(&store, *r)).collect();
            if again {
                store.close().expect("close");
                store = open();
            }
            let on: Vec<bool> = twice.runs.iter().map(|(run, _)| write_on(&store, *run)).collect();
            begin(&store, 90, 0);
            store.close().expect("close");
            // the piece with the loss, and the one a folder goes on in
            let files = BTreeSet::from([path.join(twice.file.file_name().expect("a name")), newest_file(&path)]);
            let written: Vec<u8> = (files.iter().filter(|f| f.is_file())).flat_map(|f| std::fs::read(f).expect("read")).collect();
            assert!(takes_no_place_twice(&twice.bytes, &written, &what) > 0, "{what}: entries were written on");
            let store = open();
            for ((run, before), on) in twice.runs.iter().zip(before).zip(on) {
                let after = reads(&store, *run);
                if on {
                    taken += 1;
                    let new = after.as_ref().map(|a| a.new);
                    assert!(
                        new.is_some_and(|n| n.iter().all(|n| *n > 0)),
                        "{what} {run:?}: what was written on reads: {after:?}"
                    );
                } else {
                    refused += 1;
                    assert_eq!(after, before, "{what} {run:?}: refused, and it still reads");
                }
            }
        }
    }
    assert!(opened >= PADS, "{opened} opened");
    // the rows of every track's next item went with the last close: fewer are proven
    let enough = if last == LastTail::Torn { taken > 0 } else { taken > refused };
    assert!(enough, "{taken} written on, {refused} refused");
}

/// Where the last end of the file of blocks `kinds` starts: its last index, close and tail.
fn last_end(kinds: &[(Range<usize>, BlockKind)]) -> usize {
    let is_end =
        |k: &&(Range<usize>, BlockKind)| matches!(k.1, BlockKind::Index | BlockKind::Close | BlockKind::Tail | BlockKind::CloseSummary);
    kinds.iter().rev().take_while(is_end).last().expect("an end").0.start
}

crate::common::on_both_layouts! {
/// Pages lost from any block of the older writer up to its end's: with all the newer one wrote whole, with its entries lost too,
/// and with it killed after any of its first blocks. The project opens to write and gives no place of a lost entry again, or
/// refuses; an open to read still reads it.
fn entries_lost_with_an_older_end_keep_their_places() {
    let twice = Twice::new();
    let kinds = blocks(&twice.bytes);
    let end = kinds
        .windows(2)
        .position(|w| w[0].1 == BlockKind::Close && w[1].1 == BlockKind::Tail)
        .expect("an end")
        + 1;
    let hole_end = kinds[end].0.end;
    let mut behind: Vec<(String, Vec<u8>)> = vec![("whole".into(), twice.bytes.clone())];
    for (what, kind) in [("entries", BlockKind::Records), ("slots", BlockKind::KeyedPuts)] {
        let mut hurt = behind.last().expect("one").1.clone();
        for (at, _) in kinds[end + 1..].iter().filter(|k| k.1 == kind) {
            hurt[at.start.midpoint(at.end)] ^= 0x55;
        }
        behind.push((format!("without {what}"), hurt));
    }
    let killed = kinds[end + 1..].iter().take(8).map(|k| k.0.end);
    behind.extend(killed.map(|len| (format!("killed at {len}"), twice.bytes[..len].to_vec())));
    let mut opened = BTreeMap::<&str, usize>::new();
    for (from, _) in &kinds[end.saturating_sub(24)..end] {
        for (state, bytes) in &behind {
            let what = format!("{}..{hole_end}, {state}", from.start);
            let mut hurt = bytes.clone();
            hurt[from.start..hole_end].fill(0);
            let (_root, path) = twice.with(&twice.path, &hurt);
            let store = match Store::open(&path, StoreOptions::deterministic()) {
                Ok(store) => store,
                Err(e) => {
                    assert!(e.is_damaged_end(), "{what}: {e:?}");
                    let kept = std::fs::read(&path).expect("read");
                    assert!(hurt == kept, "{what}: a refused open writes nothing");
                    let read = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh);
                    read.unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    continue;
                }
            };
            *opened.entry(state).or_default() += 1;
            begin(&store, 90, 0);
            store.close().expect("close");
            let written = std::fs::read(&path).expect("read");
            // what a killed writer had not written yet was not lost
            assert!(
                takes_no_place_twice(&twice.bytes[..bytes.len()], &written, &what) > 0,
                "{what}: entries were written on"
            );
            Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        }
    }
    assert_eq!(opened.get("whole"), Some(&24), "{opened:?}");
    // nothing states a place behind what was lost but where the newer writer got to an entry
    assert!(opened.values().any(|n| *n < 24), "none refused: {opened:?}");
    assert!(opened.iter().filter(|(state, _)| state.starts_with("killed")).any(|(_, n)| *n == 24), "{opened:?}");
}
}

crate::common::on_both_layouts! {
/// Each sector of the older end of a stream file lost, its track written on after: the run goes on or is refused, with nothing
/// written then, and no sample lies where another was.
fn a_stream_whose_older_end_is_lost_is_written_on() {
    let twice = Twice::new();
    let (run, seed) = twice.runs[0];
    let store = Store::open(&twice.path, StoreOptions::deterministic()).expect("open");
    assert!(write_on(&store, run), "whole, and written on");
    store.close().expect("close");
    let whole = {
        let store = Store::open(&twice.path, StoreOptions::deterministic()).expect("open");
        reads(&store, (run, seed)).expect("reads")
    };
    assert_eq!(whole.new[2], 5, "samples written on");
    let own = files(twice.root.path()).into_iter().filter(|f| *f != twice.path);
    let is_twice = |f: &PathBuf| {
        let kinds = blocks(&std::fs::read(f).expect("read"));
        kinds.iter().filter(|k| k.1 == BlockKind::Close).count() == 2
    };
    let file = own.into_iter().find(is_twice).expect("a stream file closed twice");
    let bytes = std::fs::read(&file).expect("read");
    let kinds = blocks(&bytes);
    let close = kinds.iter().find(|k| k.1 == BlockKind::Close).expect("a close").0.clone();
    let tail = kinds.iter().find(|k| k.1 == BlockKind::Tail).expect("a tail").0.clone();
    let (mut taken, mut refused) = (0, 0);
    for step in 0..SECTOR / 512 {
        // a sector at every multiple of 512 that takes the whole end
        let Some(at) = (tail.end + step * 512).checked_sub(SECTOR) else {
            continue;
        };
        if at > close.start || at < kinds[1].0.start {
            continue;
        }
        for len in [bytes.len(), last_end(&kinds)] {
            let what = format!("{at} of {len}");
            let mut hurt = bytes[..len].to_vec();
            let to = (at + SECTOR).min(len);
            hurt[at..to].fill(0);
            let (_root, path) = twice.with(&file, &hurt);
            let there = path
                .parent()
                .expect("a folder")
                .join(file.strip_prefix(twice.path.parent().expect("a folder")).expect("within"));
            let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let before = reads(&store, (run, seed));
            let project = std::fs::read(&path).expect("read");
            let on = write_on(&store, run);
            if on {
                taken += 1;
            } else {
                refused += 1;
                store.project().flush().expect("flushed");
                assert_eq!(std::fs::read(&path).expect("read"), project, "{what}: a refused reopen writes nothing");
                assert_eq!(std::fs::read(&there).expect("read"), hurt, "{what}: nor into the stream file");
            }
            store.close().expect("close");
            let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let after = reads(&store, (run, seed));
            if !on {
                assert_eq!(after, before, "{what}: refused, and it still reads");
            }
        }
    }
    assert!(taken + refused > 0, "no sector takes the end");
    assert!(taken > 0, "{refused} refused, none written on");
}
}

/// Bytes the blocks of the layouts tried lie apart by, and how many layouts: an index, a close and what follows it lie in
/// sectors in every way.
const PAD_STEP: usize = 251;
const PADS: usize = 16;

crate::common::on_both_layouts! {
/// A sector lost at any place but the first of the project file, which names the project: it opens. With only an index or a
/// close there, all reads, the open tells of it, and a check calls the project damaged and repairable.
fn a_lost_sector_closes_no_project() {
    lose_each_sector(&Twice::new(), |_| true);
}
}

crate::common::on_both_layouts! {
/// As [a_lost_sector_closes_no_project] of the sectors that hold part of an index or of a piece's end, wherever these lie.
fn a_sector_of_an_index_is_told_alike_in_every_layout() {
    for pad in (1..PADS).map(|n| n * PAD_STEP) {
        lose_each_sector(&Twice::padded(pad), |hit| hit.iter().any(|k| is_structure(*k)));
    }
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
        whole += lose(twice, &sector, &hurt, &hit);
    }
    assert!(indexes > 0, "no sector holds an index alone");
    assert!(whole > 0, "no run reads whole");
}

/// The project of `twice` with `sector` of its file lost, as `hurt`: it opens and tells what the blocks `hit` held. How many
/// runs read whole.
fn lose(twice: &Twice, sector: &Range<usize>, hurt: &[u8], hit: &[BlockKind]) -> usize {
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

crate::common::on_both_layouts! {
/// Definitions, items and slots are puts, which no block counts: one that doesn't read is no damaged index, and a compact
/// that has an index to repair refuses rather than leave it out.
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
}

crate::common::on_both_layouts! {
/// A run written on after a sector was lost, in the project file or in a stream file: no item gets the number of
/// another, no sample lies earlier than it was taken, or the reopen is refused. What read before reads after.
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
            if file == twice.path {
                let written = std::fs::read(&path).expect("read");
                takes_no_place_twice(&twice.bytes, &written, &format!("{sector:?}"));
            }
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
}
