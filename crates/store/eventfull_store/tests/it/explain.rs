//! Explains (CORE-94): the chunks of a range, their state and codec, the unread and damaged stretches, from
//! what reads found, reading nothing and counting nothing.

use eventfull_store::{
    Answered, ChunkFacts, ChunksExplain, CloseAs, EXPLAIN_STRETCHES_MAX, ReadMode, Residency, RunReader, Rung, StretchKind,
};
use eventfull_time::{Tick, TickSpan};

use crate::common;
use crate::live::{options, track_id, writer};

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

/// The chunks of groups holding one chunk each, in order: every group when the columns are fine enough.
fn ones(e: &ChunksExplain) -> Vec<ChunkFacts> {
    assert!(e.groups.iter().all(|g| g.chunks == 1), "one chunk a group: {:?}", e.groups);
    e.groups.iter().filter_map(|g| g.one).collect()
}

/// Columns fine enough that each chunk of these tests' runs is a group of its own.
const FINE: usize = 4096;

/// The explain of the ten chunks before any read: every one unread, one stretch of them.
fn unread_alike(e: &ChunksExplain) {
    let chunks = ones(e);
    assert_eq!((e.total, e.items, chunks.len(), e.lost), (10, 1000, 10, 0));
    assert!(chunks.iter().all(|c| c.state == Residency::Unread && c.codec.is_none() && c.items() == 100));
    assert_eq!(e.unread, 10);
    assert_eq!(e.stretches.len(), 1, "one run of unread chunks: {:?}", e.stretches);
    assert_eq!((e.stretches[0].kind, e.stretches[0].ordinals.clone()), (StretchKind::Unread, 0..1000));
    assert!(e.bytes == chunks.iter().map(|c| c.bytes).sum::<u64>() && chunks[0].ratio() > 0.0);
}

/// The explain once chunk 2 read and chunk 7 was found bad.
fn chunk_2_held_7_damaged(e: &ChunksExplain) {
    let chunks = ones(e);
    assert_eq!(chunks[2].state, Residency::Ram);
    assert!(chunks[2].codec.is_some_and(|c| c.held_bytes >= chunks[2].bytes));
    assert_eq!(chunks[7].state, Residency::Damaged);
    assert_eq!((e.unread, e.damaged), (8, 1));
    let kinds: Vec<_> = e.stretches.iter().map(|s| (s.kind, s.ordinals.clone())).collect();
    assert_eq!(
        kinds,
        vec![
            (StretchKind::Unread, 0..200),
            (StretchKind::Unread, 300..700),
            (StretchKind::Damaged, 700..800),
            (StretchKind::Unread, 800..1000),
        ]
    );
    assert!(e.stretches[2].place.is_some(), "a damaged chunk names its place");
}

/// Ten chunks of 100 items 10 ticks apart, chunk 7 rotten: the explain lists them unread until a read checks them,
/// held with their codec once read, damaged once found bad; it moves no counter, and the counters count each fetch
/// checked, a failed one too.
#[test]
fn an_explain_reads_nothing_and_says_what_reads_found() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 1, options(100, 0));
    for i in 0..1000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[i as u8; 16]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    crate::residency::rot(root.path(), &done, 7);
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = span(0, 10_000);
    let before = reads.counters();
    let e = reads.explain(all, FINE);
    assert_eq!(reads.counters(), before, "an explain reads nothing");
    unread_alike(&e);
    let chunks = ones(&e);

    reads.get(250).expect("chunk 2 reads");
    assert!(reads.get(750).is_err(), "chunk 7 is bad");
    let read = reads.counters().since(&before);
    // the bad chunk is fetched twice: any copy, then a fresh one
    assert_eq!(read.parses, 3, "{read:?}");
    assert_eq!(read.bytes_read, chunks[2].bytes + 2 * chunks[7].bytes);
    assert!(!read.warm());
    chunk_2_held_7_damaged(&reads.explain(all, FINE));
    // a second read of a held chunk is warm
    let at = reads.counters();
    reads.get(260).expect("held");
    assert!(reads.counters().since(&at).warm());
    // a narrow range lists its chunks only
    assert_eq!(reads.explain(span(2000, 2999), FINE).total, 1);
}

/// A segment says the level that answered it, from its block's size.
#[test]
fn segments_say_which_level_answered() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 2, options(4096, 0));
    for i in 0..20_000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let levels = |window: u64| -> Vec<Answered> {
        let mut v: Vec<Answered> = reads
            .segments(span(0, 20_000), window)
            .expect("segments")
            .map(|s| Answered::of_segment(&s.expect("segment")))
            .collect();
        v.dedup();
        v
    };
    assert!(levels(100_000).iter().all(|a| *a == Answered::Tree), "{:?}", levels(100_000));
    assert!(levels(200).contains(&Answered::Sums128), "{:?}", levels(200));
    assert!(levels(20).contains(&Answered::Sums16), "{:?}", levels(20));
    assert_eq!(levels(0), vec![Answered::Items]);
}

/// 10 000 items in chunks of 256, chunk 5's block zeroed (lost to a salvaging read) and chunk 12 rotted: every
/// chunk's facts equal the reader's own chunk list and the starts written; the lost and damaged stretches lie where
/// they are, the damaged one with its place.
#[test]
fn an_explain_is_true_to_the_chunk_list_with_lost_and_damaged_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 7, options(256, 0));
    let mut t = 0i64;
    let mut starts = Vec::new();
    for i in 0..10_000u64 {
        t += 3 + (i.cast_signed() * 7919) % 41;
        starts.push(t);
        w.push(1, Tick(t), Tick(t), u32::from(i % 97 == 0), &[(i % 251) as u8; 24]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    crate::residency::rot(root.path(), &done, 12);
    let r0 = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let c5 = r0.events.chunks(track_id()).unwrap()[5];
    let path = common::project_path(root.path());
    let at = c5.offset as usize;
    let mut bytes = std::fs::read(&path).expect("piece");
    bytes[at..at + c5.len as usize].fill(0);
    std::fs::write(&path, &bytes).expect("zero chunk 5");
    drop(r0);
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Salvage).expect("open salvage");
    let refs: Vec<_> = r.events.chunks(track_id()).unwrap().to_vec();
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = span(0, t + 1);
    let e = reads.explain(all, FINE);
    assert_eq!((e.total, e.items, e.lost, e.lost_stretches), (refs.len(), 9744, 256, 1));
    let chunks = ones(&e);
    assert_eq!(chunks.len(), refs.len());
    for (f, c) in chunks.iter().zip(&refs) {
        assert_eq!(f.ordinals, (c.first_item, c.first_item + c.count));
        assert_eq!((f.ticks, f.latest_end), ((c.first_tick, c.last_tick), c.latest_end));
        assert_eq!((f.source, f.offset, f.bytes), (r.events.pieces()[c.piece].source, c.offset, u64::from(c.len)));
        assert_eq!(f.ticks, (starts[f.ordinals.0 as usize], starts[f.ordinals.1 as usize - 1]));
    }
    let kinds: Vec<_> = e.stretches.iter().map(|s| (s.kind, s.ordinals.clone(), s.stretches)).collect();
    assert_eq!(
        kinds,
        vec![
            (StretchKind::Unread, 0..1280, 1),
            (StretchKind::Lost, 1280..1536, 1),
            (StretchKind::Unread, 1536..10_000, 1)
        ]
    );
    // a salvaging read takes the rotted chunk's salvage: the chunk is found bad either way
    drop(reads.get(12 * 256 + 3));
    let e = reads.explain(all, FINE);
    let bad: Vec<_> = e.stretches.iter().filter(|s| s.kind == StretchKind::Damaged).collect();
    assert_eq!(bad.len(), 1);
    assert_eq!(bad[0].ordinals, 3072..3328);
    assert!(bad[0].place.is_some());
    assert_eq!(e.unread_stretches, 3, "the damaged chunk cuts the run: {:?}", e.stretches);
}

/// 20 000 chunks of 16 items, every other one of the first 400 read: 200 unread stretches. The explain counts them
/// all, lists the first [EXPLAIN_STRETCHES_MAX] and joins the rest into one that reaches the last unread chunk and
/// says how many it stands for: no unread item lies outside a listed stretch.
#[test]
fn a_cut_stretch_list_counts_and_covers_the_rest() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 8, options(16, 0));
    for i in 0..320_000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    for k in 0..200u64 {
        reads.get(k * 32 + 1).expect("an item");
    }
    let e = reads.explain(span(0, i64::MAX / 4), 1);
    assert_eq!((e.total, e.unread), (20_000, 19_800));
    assert_eq!(e.unread_stretches, 200);
    let unread: Vec<_> = e.stretches.iter().filter(|s| s.kind == StretchKind::Unread).collect();
    assert_eq!(unread.len(), EXPLAIN_STRETCHES_MAX + 1);
    assert_eq!(unread.iter().map(|s| s.stretches).sum::<usize>(), 200);
    let rest = unread.last().expect("the rest");
    assert_eq!((rest.stretches, rest.ordinals.end), (200 - EXPLAIN_STRETCHES_MAX, 320_000));
    let covered: u64 = unread.iter().map(|s| s.ordinals.end - s.ordinals.start).sum();
    assert!(covered >= 19_800 * 16, "every unread item under a listed stretch: {covered}");
}

/// 20 000 items in chunks of 4096 (CORE-96): before any read an explain gives the sums levels with nothing made, the
/// item tree's blocks all in memory, and no chunk holding memory; a read of sums of 16 parses chunks, and the explain
/// then gives each parsed chunk's bytes held and its sums. Explains read nothing and make no sums. The memory total
/// equals what the reads' own counters say they keep plus the item tree, each byte once.
#[test]
fn an_explain_gives_the_summary_levels_and_the_bytes_held() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 3, options(4096, 0));
    for i in 0..20_000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = span(0, 20_000);
    let tree_bytes = levels_before_reads(&reads.explain(all, FINE));

    let before = reads.counters();
    let n = reads.segments(span(0, 9000), 20).expect("segments").count();
    assert!(n > 0);
    let parsed = reads.counters().since(&before).parses;
    assert_eq!(parsed, 3, "chunks 0, 1 and 2 hold ticks 0..9000");
    let at = reads.counters();
    let e = reads.explain(all, FINE);
    assert_eq!(reads.counters(), at, "an explain reads nothing");
    assert_eq!(reads.explain(all, FINE), e, "nor makes sums");
    sums_of_three_chunks(&e);
    // the memory total, each byte once: the chunks the reader's cache keeps, the sums kept apart, the item tree
    let c = reads.counters();
    assert_eq!(c.sums_bytes, 3 * (32 * 32 + 96));
    assert_eq!(e.held_bytes, (c.kept_bytes + c.sums_bytes) as u64 + tree_bytes);
    assert_eq!(e.memory.iter().sum::<u64>(), e.held_bytes);
    assert_eq!(e.track_held_bytes, e.held_bytes, "the whole run in view");
    let part = reads.explain(span(0, 4096), FINE);
    assert!(
        part.held_bytes < e.held_bytes && part.track_held_bytes == e.track_held_bytes,
        "the scale does not move"
    );
}

/// The explain of 20 000 items in chunks of 4096 before any read: sums levels with none made, the item tree's
/// blocks all in memory, no chunk holding memory. Gives the tree's bytes.
fn levels_before_reads(e: &ChunksExplain) -> u64 {
    assert_eq!(e.total, 5);
    assert!(ones(e).iter().all(|c| c.held_bytes == 0 && c.sums_bytes == 0), "{:?}", e.groups);
    let rungs: Vec<Rung> = e.levels.iter().map(|l| l.rung).collect();
    assert_eq!(rungs[..3], [Rung::Sums16, Rung::Sums128, Rung::Tree(0)], "{rungs:?}");
    assert!(
        e.levels[..2].iter().all(|l| (l.total, l.held, l.held_bytes) == (5, 0, 0)),
        "none made: {:?}",
        &e.levels[..2]
    );
    let l0 = &e.levels[2];
    // ordinals 0..20 000 in blocks of 2048: 10 blocks, the last one partial
    assert_eq!((l0.total, l0.held, l0.blocks.len()), (10, 10, 10));
    assert_eq!(l0.blocks[1].ordinals, (2048, 4096));
    assert_eq!(l0.blocks[1].ticks, Some((2048, 4095)));
    let top = e.levels.last().expect("the tree's top");
    assert_eq!((top.rung, top.total), (Rung::Tree(4), 1), "{rungs:?}");
    // blocks of 2048 << j over 20 000 items: 10, 5, 3, 2, 1, each 48 bytes in memory
    let tree_bytes = (10 + 5 + 3 + 2 + 1) * 48;
    assert_eq!(e.held_bytes, tree_bytes);
    tree_bytes
}

/// The explain once chunks 0, 1 and 2 of 4096 items were parsed by a read of sums of 16: each parsed chunk's bytes
/// held and its sums, of 16 in the chunk, of 128 in the chunk and kept apart.
fn sums_of_three_chunks(e: &ChunksExplain) {
    let chunks = ones(e);
    let held: Vec<u64> = chunks.iter().map(|c| c.held_bytes).collect();
    assert!(held[..3].iter().all(|b| *b > 0) && held[3..].iter().all(|b| *b == 0), "{held:?}");
    assert!(chunks[..3].iter().all(|c| c.codec.is_some_and(|k| k.held_bytes == c.held_bytes)));
    let s16 = e.levels.iter().find(|l| l.rung == Rung::Sums16).expect("sums of 16");
    assert_eq!((s16.total, s16.held), (5, 3));
    assert_eq!(
        s16.blocks.iter().map(|b| (b.ordinals, b.held)).collect::<Vec<_>>()[..4],
        [((0, 4096), 1), ((4096, 8192), 1), ((8192, 12_288), 1), ((12_288, 16_384), 0)]
    );
    // 4096 items: 256 sums of 16 items, 32 sums of 128, each 32 bytes
    assert_eq!(s16.held_bytes, 3 * 256 * 32, "{s16:?}");
    let s128 = e.levels.iter().find(|l| l.rung == Rung::Sums128).expect("sums of 128");
    assert_eq!((s128.total, s128.held), (5, 3));
    // two copies in memory: in the parsed chunk, and kept apart from its body with 96 bytes of overhead
    assert_eq!(s128.held_bytes, 3 * (2 * 32 * 32 + 96), "{s128:?}");
    assert!(chunks[..3].iter().all(|c| c.sums_bytes == 32 * 32 + 96), "{chunks:?}");
}

/// 100 000 chunks of 16 items, 2 000 of them read, spread out: an explain at 500 columns covers the whole range in
/// groups whose counts, items, bytes and states add up to the range's; no group or block is cut. Its sums levels
/// claim no chunk held where none was read, and the item tree's joined blocks add up to the blocks over the range.
#[test]
fn an_explain_covers_a_long_run_at_the_columns_resolution() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 9, options(16, 0));
    for i in 0..1_600_000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    for k in 0..2000u64 {
        reads.get(k * 50 * 16 + 3).expect("an item");
    }
    let e = reads.explain(span(0, 1_600_000), 500);
    groups_add_up(&e);
    let c = reads.counters();
    let s16 = e.levels.iter().find(|l| l.rung == Rung::Sums16).expect("sums of 16");
    assert_eq!((s16.total, s16.held, s16.blocks.len()), (100_000, 0, 500), "reads of items make no sums");
    let tree_bytes = tree_blocks_add_up(&e);
    assert_eq!(e.held_bytes, c.kept_bytes as u64 + tree_bytes);
    assert_eq!(
        (e.span, e.columns, e.column_start(250), e.column_start(500)),
        ((0, 1_600_000), 500, 800_000, 1_600_000)
    );
}

/// The groups of the explain of 100 000 chunks of 16 items at 500 columns, 2 000 chunks read: their counts, items,
/// bytes and states add up to the range's.
fn groups_add_up(e: &ChunksExplain) {
    assert_eq!((e.total, e.items), (100_000, 1_600_000));
    assert_eq!(e.groups.len(), 500, "every column holds chunks");
    assert_eq!(e.groups.iter().map(|g| g.chunks).sum::<usize>(), 100_000);
    assert_eq!(e.groups.iter().map(|g| g.items).sum::<u64>(), 1_600_000);
    assert_eq!(e.groups.iter().map(|g| g.bytes).sum::<u64>(), e.bytes);
    assert_eq!(e.groups.iter().map(|g| g.states.chunks() as usize).sum::<usize>(), 100_000);
    assert_eq!((e.states.ram, e.states.unread), (2000, 98_000));
    // 200 chunks a column, 4 of them read
    assert!(e.groups.iter().all(|g| g.chunks == 200 && g.states.ram == 4), "{:?}", e.groups.first());
}

/// The item tree's levels of the same explain: joined blocks add up to the blocks over the range, at most one entry
/// a column. Gives the tree's bytes.
fn tree_blocks_add_up(e: &ChunksExplain) -> u64 {
    let tree: Vec<_> = e.levels.iter().filter(|l| matches!(l.rung, Rung::Tree(_))).collect();
    // level j: 1 600 000 items in blocks of 2048 << j
    for (j, l) in tree.iter().enumerate() {
        let blocks = 1_600_000usize.div_ceil(2048 << j);
        assert_eq!(l.total, blocks, "level {j}");
        assert_eq!(l.blocks.iter().map(|b| b.joined).sum::<usize>(), blocks, "level {j}");
        assert!(l.blocks.len() <= 500, "level {j}");
    }
    tree.iter().map(|l| l.total as u64 * 48).sum()
}

/// 4 chunks of 4096 items with sums read in chunks 0 and 3 only: at 2 columns each sums entry stands for the 2
/// chunks starting in its column and says 1 held, not a block over the chunks between.
#[test]
fn sums_entries_say_how_many_of_their_chunks_hold_sums() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 4, options(4096, 0));
    for i in 0..16_384i64 {
        w.push(1, Tick(i), Tick(i), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    reads.segments(span(0, 100), 20).expect("segments").for_each(drop);
    reads.segments(span(12_300, 12_400), 20).expect("segments").for_each(drop);
    let e = reads.explain(span(0, 16_384), 2);
    let s16 = e.levels.iter().find(|l| l.rung == Rung::Sums16).expect("sums of 16");
    let entries: Vec<_> = s16.blocks.iter().map(|b| (b.column, b.ordinals, b.joined, b.held)).collect();
    assert_eq!(entries, [(0, (0, 8192), 2, 1), (1, (8192, 16_384), 2, 1)]);
}

/// The explain of a run being written, once its reads keep a chunk in the cache: it counts the chunk held, the cache
/// looked in while it lists what it holds.
#[test]
fn an_explain_of_a_live_run_counts_a_chunk_the_cache_keeps() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 1, options(100, 0));
    for i in 0..1000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[i as u8; 16]).expect("push");
    }
    let cache = std::sync::Arc::new(eventfull_store::ChunkCache::new(
        1 << 20,
        eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX),
    ));
    let snap = w.live().snapshot();
    let reads = snap.tracks[&track_id()].reads(std::sync::Arc::clone(&cache)).expect("reads");
    let cold = reads.explain(span(0, 10_000), FINE);
    reads.get(250).expect("chunk 2 reads");
    let warm = reads.explain(span(0, 10_000), FINE);
    assert!(
        warm.held_bytes > cold.held_bytes,
        "the chunk kept counts: {} then {}",
        cold.held_bytes,
        warm.held_bytes
    );
    w.close(CloseAs::Closed).expect("close");
}
