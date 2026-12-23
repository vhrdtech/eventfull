//! What a chain's bytes are used for (CORE-217): every byte in one span, a chunk's columns from its head alone, a
//! chain still being written, damage, a grid's levels, and the count of a whole chain.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eventfull_store::{
    BytePlace, ChainReader, CloseAs, LAYOUT_SPANS_MAX, LayoutFold, LayoutPart, LayoutSpan, PieceSources, ReadMode, RunOptions, SpanKind,
    SpanOwner, TrackOwner, default_codec,
};
use eventfull_time::Tick;
use ww_tape::index::IndexEntry;
use ww_tape::{Block, Element, ElementDesc};

use crate::common::{self, W};
use crate::series_verdicts::Counted;

/// Chunks of 50 items, a piece every 6 chunks: a run of a few hundred items has several pieces.
fn options() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 50;
    o.cut.chunks = exact_units::Count::new(6);
    o.summary_block_bytes = 512;
    o
}

/// A closed run of three events tracks and a series in the project file under `root`; the file and the run.
fn closed(root: &Path) -> (PathBuf, eventfull_core::RunId) {
    let mut w = common::start(root, 3, options());
    w.chain = eventfull_store::SeriesChain::Shared;
    common::push_events(&mut w, 400, 3);
    w.add_series_track(&crate::series::voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    w.push_samples(10, &crate::series::wave_i32(5000, 1)).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    (common::project_path(root), done.id)
}

/// The first events track of [common::push_events].
fn frames() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::workloads(1, 3)[0].0)
}

/// Every span of `chain`, listed `step` at a time.
fn spans_by<P: PieceSources>(chain: &ChainReader<P>, step: usize) -> Vec<LayoutSpan> {
    let mut out = Vec::new();
    let mut from = Some(BytePlace::default());
    while let Some(at) = from {
        let list = chain.layout_spans(at, step).expect("listed");
        assert!((1..=step).contains(&list.spans.len()), "a step goes on, within its bound");
        out.extend(list.spans);
        from = list.next;
    }
    out
}

fn spans<P: PieceSources>(chain: &ChainReader<P>) -> Vec<LayoutSpan> {
    spans_by(chain, LAYOUT_SPANS_MAX)
}

/// The whole of `chain` counted, `step` spans at a time.
fn fold<P: PieceSources>(chain: &ChainReader<P>, buckets_max: usize, step: usize) -> LayoutFold {
    let mut fold = LayoutFold::new(buckets_max);
    while !chain.fold_layout(&mut fold, step).expect("counted") {}
    fold
}

/// The spans touch and cover a file of `len` bytes, each once.
fn assert_covers(spans: &[LayoutSpan], len: usize) {
    let mut at = 0;
    for s in spans {
        assert_eq!((s.at.source, s.at.offset), (0, at), "each starts where the one before ends: {s:?}");
        at = s.end();
    }
    assert_eq!(at, len as u64, "the file's size");
}

fn bytes_of(s: &LayoutSpan) -> Range<usize> {
    s.at.offset as usize..s.end() as usize
}

/// `s` says of the chunk `block` what the whole block says, and has no columns for another block.
fn assert_chunk(s: &LayoutSpan, block: &Block<'_>) {
    let Some(chunk) = block.chunk() else {
        assert_eq!((s.head_bytes, s.columns.len()), (0, 0));
        return;
    };
    let e = IndexEntry::of_block(0, block).expect("listed");
    assert_eq!(s.owner, SpanOwner::Track { id: eventfull_core::TrackId(e.track_id.get()), number: e.number });
    let t = s.ticks.expect("a chunk has ticks");
    assert_eq!((s.first_item, s.items), (e.first_item.get(), e.count));
    assert_eq!((t.first, t.last, t.latest_end), (e.first_tick, e.last_tick, e.latest_end));
    assert_eq!(s.head_bytes, chunk.payload_offset() as u64);
    let columns: Vec<_> = chunk.columns().map(|c| (c.kind, c.codec, c.param, c.bytes.len() as u64)).collect();
    assert_ne!(columns.len(), 0);
    assert_eq!(s.columns.iter().map(|c| (c.kind, c.codec, c.param, c.bytes)).collect::<Vec<_>>(), columns);
}

/// Every span of a good file is a block as ww_tape reads it whole: its length, track, items, ticks and columns.
#[test]
fn the_spans_of_a_file_are_its_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = closed(root.path());
    let file = std::fs::read(&path).expect("the file");
    let chain = common::read_run(root.path(), run);
    let all = spans(&chain);
    assert_covers(&all, file.len());
    assert_eq!(all, spans_by(&chain, 7), "listed a few at a time");
    let mut chunks = 0;
    for s in &all {
        assert!(s.kind.is_block() && !s.damaged, "{s:?}");
        let block = Block::read(&file[bytes_of(s)]).expect("a good block");
        assert_eq!(block.len() as u64, s.len);
        chunks += usize::from(block.chunk().is_some());
        assert_chunk(s, &block);
    }
    assert!(chunks > 20, "{chunks} chunks");
    for kind in [
        SpanKind::Records,
        SpanKind::Index,
        SpanKind::PieceHead,
        SpanKind::PieceEnd,
        SpanKind::Summary(0),
    ] {
        assert!(all.iter().any(|s| s.kind == kind), "the file has a {kind:?}");
    }
    assert!(all.iter().any(|s| s.owner == SpanOwner::Definitions));
}

/// A span names the piece it lies in, a piece starts with its head, and a track's spans are what the reader counts
/// for the track.
#[test]
fn spans_name_their_piece_and_add_up_per_track() {
    let root = tempfile::tempdir().expect("scratch");
    let (_, run) = closed(root.path());
    let chain = common::read_run(root.path(), run);
    let all = spans(&chain);
    let pieces = chain.pieces().len();
    assert!(pieces > 3, "{pieces} pieces");
    for (i, _) in chain.pieces().numbered() {
        let info = chain.piece_info(i).expect("a piece");
        let mine: Vec<&LayoutSpan> = all.iter().filter(|s| s.piece == Some(i)).collect();
        assert_eq!(mine.first().map(|s| s.at.offset), Some(info.start), "piece {i}");
        assert_eq!(mine.first().map(|s| s.kind), Some(SpanKind::PieceHead), "piece {i}");
        assert_eq!(mine.last().map(|s| s.end()), Some(info.end), "piece {i}");
    }
    assert!(all.iter().all(|s| s.piece.is_some()));
    let tracks: Vec<_> = chain.tracks().map(|(id, _)| id).collect();
    assert_eq!(tracks.len(), 4);
    for id in tracks {
        let of = |s: &&LayoutSpan| matches!(s.owner, SpanOwner::Track { id: t, .. } if t == id);
        let bytes: u64 = all.iter().filter(of).map(|s| s.len).sum();
        assert_eq!(chain.track_bytes(id).expect("counted").disk, Some(bytes), "track {id:?}");
    }
}

/// Two runs of one project with the same track: the file is covered whole, each run's blocks under a number of its own.
#[test]
fn two_runs_of_a_track_are_two_owners() {
    let root = tempfile::tempdir().expect("scratch");
    let runs: Vec<_> = (1..=2)
        .map(|seed| {
            let mut w = common::start(root.path(), seed, options());
            common::push_events(&mut w, 200, 3);
            w.close(CloseAs::Closed).expect("close").id
        })
        .collect();
    let chain = common::read_run(root.path(), runs[0]);
    let all = spans(&chain);
    assert_covers(&all, std::fs::metadata(common::project_path(root.path())).expect("the file").len() as usize);
    let count = fold(&chain, 8, 100);
    let mine: Vec<u64> = count
        .parts()
        .filter(|(o, k, _)| *k == SpanKind::Chunk && matches!(o, SpanOwner::Track { id, .. } if *id == frames()))
        .map(|(_, _, p)| p.items)
        .collect();
    assert_eq!(mine, [200, 200]);
}

/// Listing and counting read chunk heads, never a payload.
#[test]
fn no_payload_is_read() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = closed(root.path());
    let payloads: Vec<(usize, Range<u64>)> = spans(&common::read_run(root.path(), run))
        .iter()
        .filter(|s| !s.columns.is_empty())
        .map(|s| (0, s.at.offset + s.head_bytes..s.end()))
        .collect();
    assert!(payloads.len() > 20, "{} chunks", payloads.len());
    let watched = Arc::new(Mutex::new(Vec::new()));
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = Counted {
        pieces: vec![Arc::from(std::fs::read(path).expect("the file"))],
        chunks: Arc::clone(&watched),
        reads: Arc::clone(&reads),
    };
    let chain = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(run.to_tape())).expect("open");
    *watched.lock().expect("no panic holds it") = payloads;
    fold(&chain, 16, 100);
    spans(&chain);
    assert_eq!(reads.load(Ordering::Relaxed), 0, "reads that touch a payload");
    chain.items(frames(), None).expect("items");
    assert!(reads.load(Ordering::Relaxed) > 0, "a read of a payload is counted");
}

/// A count of the whole chain is its spans added up, however many at a time, in as many buckets as asked at most; a
/// bucket's place lists its spans.
#[test]
fn a_fold_adds_up_the_spans_in_bounded_buckets() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = closed(root.path());
    let len = std::fs::metadata(path).expect("the file").len();
    let chain = common::read_run(root.path(), run);
    let all = spans(&chain);
    let whole = fold(&chain, 10, LAYOUT_SPANS_MAX);
    let parts = |f: &LayoutFold| f.parts().map(|(o, k, p)| (o, k, p.clone())).collect::<Vec<(SpanOwner, SpanKind, LayoutPart)>>();
    for step in [1, 13] {
        let f = fold(&chain, 10, step);
        assert_eq!((parts(&f), f.buckets()), (parts(&whole), whole.buckets()), "{step} at a time");
    }
    assert_eq!(whole.bytes(), len);
    assert!(whole.tail().is_empty(), "a closed file ends in a block");
    assert_eq!(whole.parts().map(|(_, _, p)| p.bytes).sum::<u64>(), len);
    for (owner, kind, part) in whole.parts() {
        assert_part(owner, kind, part, &all);
    }
    assert_buckets(&chain, &whole, &all);
}

/// `part` is the sum of the spans of `owner` and `kind` in `all`.
fn assert_part(owner: SpanOwner, kind: SpanKind, part: &LayoutPart, all: &[LayoutSpan]) {
    let mine: Vec<&LayoutSpan> = all.iter().filter(|s| (s.owner, s.kind) == (owner, kind)).collect();
    assert_eq!((part.blocks, part.damaged), (mine.len() as u64, 0));
    assert_eq!(part.items, mine.iter().map(|s| s.items).sum::<u64>());
    assert_eq!(part.head_bytes, mine.iter().map(|s| s.head_bytes).sum::<u64>());
    for c in &part.columns {
        let of = mine.iter().flat_map(|s| &s.columns).filter(|x| (x.kind, x.codec) == (c.kind, c.codec));
        assert_eq!(c.bytes, of.map(|x| x.bytes).sum::<u64>(), "{owner:?} {c:?}");
    }
    assert_eq!(part.columns.is_empty(), kind != SpanKind::Chunk, "{kind:?}");
}

/// The buckets of `whole` hold the spans `all` of `chain` in order, each listed from its bucket's place.
fn assert_buckets<P: PieceSources>(chain: &ChainReader<P>, whole: &LayoutFold, all: &[LayoutSpan]) {
    assert!((5..=10).contains(&whole.buckets().len()), "{} buckets", whole.buckets().len());
    let mut rest = all;
    for b in whole.buckets() {
        let list = chain.layout_spans(b.at, b.spans as usize).expect("listed").spans;
        assert_eq!(list.iter().map(|s| s.len).sum::<u64>(), b.bytes);
        let (mine, after) = rest.split_at(list.len());
        assert_eq!(list, mine);
        rest = after;
    }
    assert_eq!(rest, []);
}

/// A run being written: its file is covered as far as the reader's last refresh saw it, and a count goes on with what a
/// later refresh finds.
#[test]
fn a_live_run_is_counted_on_after_a_refresh() {
    let root = tempfile::tempdir().expect("scratch");
    // no reorder window: every 50 items are a chunk at once
    let mut w = common::start(root.path(), 5, RunOptions { window: 0, ..options() });
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    let push = |w: &mut W, items: Range<i64>| {
        for i in items {
            w.push(1, Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("push");
        }
        w.w.project.flush().expect("flush");
    };
    let len = || std::fs::metadata(common::project_path(root.path())).expect("the file").len();
    push(&mut w, 0..230);
    let mut chain = common::read_run(root.path(), w.id());
    let mut count = LayoutFold::new(64);
    let mut each = Vec::new();
    while !chain.fold_layout_with(&mut count, 5, |s| each.push((s.at, s.len))).expect("counted") {}
    let items = |f: &LayoutFold| f.parts().filter(|(_, k, _)| *k == SpanKind::Chunk).map(|(_, _, p)| p.items).sum::<u64>();
    let first = len();
    assert_eq!((count.bytes(), items(&count)), (first, 200), "the sealed chunks; the open items are in no file");

    push(&mut w, 230..1000);
    assert_eq!(fold(&chain, 64, 100).bytes(), first, "as the reader last saw the file");
    chain.refresh().expect("refresh");
    while !chain.fold_layout_with(&mut count, 5, |s| each.push((s.at, s.len))).expect("counted") {}
    assert!(len() > first);
    let whole: Vec<_> = spans(&chain).iter().map(|s| (s.at, s.len)).collect();
    let (blocks, tail) = whole.split_at(each.len());
    assert_eq!(tail.len(), count.tail().len(), "all but the bytes that are no block yet");
    assert_eq!(each, blocks, "each span given once, those before the refresh not again");
    assert_eq!((count.bytes(), items(&count)), (len(), 1000));
    let anew = fold(&chain, 64, 100);
    assert_eq!(count.buckets(), anew.buckets(), "as if counted at once");
    assert!(chain.pieces().len() > 1, "a piece was cut in between");
    w.close(CloseAs::Closed).expect("close");
}

/// The file of [closed] with `edit` made to it, read as `mode` says; the edited bytes' length and the spans.
fn edited(mode: ReadMode, edit: impl FnOnce(&mut Vec<u8>, &[LayoutSpan])) -> (usize, Vec<LayoutSpan>, Vec<LayoutSpan>) {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = closed(root.path());
    let good = spans(&common::read_run(root.path(), run));
    let mut bytes = std::fs::read(&path).expect("the file");
    edit(&mut bytes, &good);
    std::fs::write(&path, &bytes).expect("written");
    let chain = common::read_run_as(root.path(), run, mode);
    (bytes.len(), good, spans(&chain))
}

/// The place in `spans` of the `n`-th of `kind`.
fn nth(spans: &[LayoutSpan], kind: SpanKind, n: usize) -> usize {
    (0..spans.len()).filter(|i| spans[*i].kind == kind).nth(n).expect("the file has it")
}

/// A block whose bytes went bad is one damaged span of its own length, the blocks around it as they were.
#[test]
fn a_damaged_block_is_a_span_of_its_length() {
    for (kind, byte) in [
        (SpanKind::Chunk, 60),
        (SpanKind::Summary(0), 50),
        (SpanKind::Records, 40),
        (SpanKind::Chunk, 0),
    ] {
        for mode in [ReadMode::Prefix, ReadMode::Salvage] {
            let mut hit = 0;
            let (len, good, found) = edited(mode, |bytes, good| {
                hit = nth(good, kind, 4);
                bytes[good[hit].at.offset as usize + byte] ^= 0x21;
            });
            let what = format!("byte {byte} of a {kind:?}, {mode:?}");
            assert_covers(&found, len);
            assert_eq!(found.len(), good.len(), "{what}");
            for (i, (f, g)) in found.iter().zip(&good).enumerate() {
                if i == hit {
                    assert_eq!((f.at, f.len, f.piece), (g.at, g.len, g.piece), "{what}");
                    assert_eq!((f.kind, f.owner, f.damaged), (SpanKind::Damaged, SpanOwner::Unknown, true), "{what}");
                } else {
                    assert_eq!(f, g, "{what}: span {i}");
                }
            }
        }
    }
}

/// A chunk whose payload went bad keeps its head's facts; it is marked where the reader had found the damage.
#[test]
fn a_bad_payload_is_marked_once_the_reader_found_it() {
    for (mode, known) in [(ReadMode::Prefix, false), (ReadMode::Salvage, true)] {
        let mut hit = 0;
        let (len, good, found) = edited(mode, |bytes, good| {
            hit = nth(good, SpanKind::Chunk, 4);
            bytes[(good[hit].at.offset + good[hit].head_bytes) as usize] ^= 0x21;
        });
        assert_covers(&found, len);
        for (i, (f, g)) in found.iter().zip(&good).enumerate() {
            assert_eq!(f, &LayoutSpan { damaged: i == hit && known, ..g.clone() }, "{mode:?}");
        }
    }
}

/// A file cut inside its last blocks ends in an unfinished span; blank bytes after a cut are a span of their own.
#[test]
fn a_torn_end_is_unfinished() {
    for (kind, keep) in [
        (SpanKind::Chunk, 5),
        (SpanKind::Chunk, 40),
        (SpanKind::Chunk, 200),
        (SpanKind::Records, 45),
    ] {
        let mut hit = 0;
        let (len, good, found) = edited(ReadMode::Prefix, |bytes, good| {
            hit = nth(good, kind, 5);
            assert!(good[hit].len > keep, "{:?}", good[hit]);
            bytes.truncate((good[hit].at.offset + keep) as usize);
        });
        assert_covers(&found, len);
        assert_eq!(found[..hit], good[..hit], "{kind:?} cut at {keep}");
        let last: Vec<_> = found[hit..].iter().map(|s| (s.kind, s.len)).collect();
        assert_eq!(last, [(SpanKind::Unfinished, keep)], "{kind:?} cut at {keep}");
    }
    let (len, good, found) = edited(ReadMode::Prefix, |bytes, _| bytes.resize(bytes.len() + 100_000, 0));
    assert_covers(&found, len);
    assert_eq!(found[..good.len()], good);
    assert_eq!(
        found[good.len()..].iter().map(|s| (s.kind, s.len)).collect::<Vec<_>>(),
        [(SpanKind::Blank, 100_000)]
    );
}

/// A chain of several piece files is walked over all of them; a grid's space overviews and summaries name their level,
/// and add up to what the reader counts for the grid.
#[test]
fn a_grid_s_blocks_name_their_level() {
    let (pieces, grid, _) = crate::grid::run(8);
    let lens: Vec<u64> = pieces.iter().map(|p| p.len() as u64).collect();
    assert!(lens.len() > 1, "several files");
    let chain = ChainReader::from_bytes(pieces, ReadMode::Prefix).expect("open");
    let all = spans(&chain);
    for (source, len) in lens.iter().enumerate() {
        assert_eq!(all.iter().filter(|s| s.at.source == source).map(|s| s.len).sum::<u64>(), *len, "file {source}");
    }
    let mine: Vec<&LayoutSpan> = all.iter().filter(|s| matches!(s.owner, SpanOwner::Track { id, .. } if id == grid)).collect();
    // ten bins halve to five, three, two and one
    for level in 1..=2 {
        let over: Vec<_> = mine.iter().filter(|s| s.kind == SpanKind::Overview(level)).collect();
        assert!(!over.is_empty(), "overview {level}");
        assert!(over.iter().all(|s| s.columns.len() == 3), "the smallest, largest and mean of each cell");
    }
    assert!(mine.iter().any(|s| s.kind == SpanKind::Summary(0)));
    let bytes = |chunks: bool| mine.iter().filter(|s| (s.kind == SpanKind::Chunk) == chunks).map(|s| s.len).sum::<u64>();
    let summaries = chain.summary_block_bytes(grid).expect("counted");
    assert_eq!(bytes(false), summaries);
    let total = chain.track_bytes(grid).expect("counted");
    assert_eq!(bytes(true) + bytes(false), total.data_ram + total.summaries_ram, "pieces in memory");
}
