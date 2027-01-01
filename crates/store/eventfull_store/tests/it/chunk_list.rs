//! A series or events track's chunks paged (TL-98): an open reads the index pages' rows, not their entries; reads by
//! ranges of items read only the pages that hold them, through a bounded cache, and list what the whole list lists.
//! Each test is one rule.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eventfull_store::{
    ChainReader, ChunkRef, CloseAs, EventsChain, EventsOptions, ProjectPieces, ReadMode, RunClosed, RunOptions, RunReader, TrackOwner,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Count, Magnitude, Ratio64};
use ww_tape::{Element, SampleShape};

use crate::common::{self, Closes};
use crate::series::{id, series_track, wave_i32};

/// Samples written.
const SAMPLES: usize = 40_000;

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

/// A run of one i32 series of [SAMPLES] samples in its own chain: chunks of about 500 samples, a piece cut every 30
/// chunks, each piece's index in pages of 4 entries.
fn write(root: &Path) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o.summary_block_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(30);
    let mut w = common::start(root, 3, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    for part in wave_i32(SAMPLES, 1).chunks(7000) {
        w.push_samples(10, part).expect("samples");
    }
    w.close(CloseAs::Closed).expect("close")
}

pub(crate) fn open(root: &Path, done: &RunClosed, mode: ReadMode) -> RunReader {
    RunReader::open(&common::project_path(root), done.id, mode).expect("open")
}

fn chain(r: &RunReader) -> &ChainReader<ProjectPieces> {
    &r.streams[&id(&volts())]
}

/// What identifies a chunk's block, whichever piece number a reader gave it.
fn blocks<'a>(chunks: impl IntoIterator<Item = &'a ChunkRef>) -> Vec<(u64, u64, u64, u32)> {
    chunks.into_iter().map(|c| (c.first_item, c.count, c.offset, c.len)).collect()
}

/// One past chunk `c`'s last item.
fn end(c: &ChunkRef) -> u64 {
    c.first_item + c.count
}

/// The chunks of `all` holding an item of `range`.
fn within(all: &[ChunkRef], range: &Range<u64>) -> Vec<ChunkRef> {
    all.iter().filter(|k| k.first_item < range.end && end(k) > range.start).copied().collect()
}

/// The ranges the tests ask: an empty one, single items at the ends and inside, spans over chunk and piece ends.
fn ranges(total: u64) -> Vec<Range<u64>> {
    vec![
        0..0,
        0..1,
        total - 1..total,
        0..total,
        1..2,
        499..1501,
        6999..7001,
        13_000..27_500,
        39_000..80_000,
        total..total + 9,
    ]
}

crate::common::on_both_layouts! {
/// A paged open lists the chunks a salvage, which walks every block, lists. Fails with a page's entries lost or taken
/// twice.
fn a_paged_open_lists_what_a_walk_lists() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let paged = open(root.path(), &done, ReadMode::Prefix);
    let walked = open(root.path(), &done, ReadMode::Salvage);
    assert!(chain(&paged).pieces().len() >= 3, "several pieces: {}", chain(&paged).pieces().len());
    let listed = chain(&paged).chunks(id(&volts())).expect("chunks");
    assert!(listed.len() > 60, "many pages of chunks: {}", listed.len());
    assert_eq!(blocks(listed), blocks(chain(&walked).chunks(id(&volts())).expect("chunks")));
    assert!(chain(&paged).damage().is_empty(), "a clean run: {:?}", chain(&paged).damage());
}
}

crate::common::on_both_layouts! {
/// Before the whole list is read, the first and last chunks and the chunks of a range are those the whole list gives,
/// read from the pages that hold them. Fails with a page's row taken for its chunks' range, as summary entries and
/// entries of other numbers widen it.
fn reads_by_range_agree_with_the_whole_list() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).chunks(id(&volts())).expect("chunks").to_vec();
    let total = end(all.last().expect("chunks"));
    assert_eq!(total, SAMPLES as u64);
    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = chain(&r);
    assert_eq!(c.index_pages_bytes(), 0, "an open reads no page's entries");
    assert_eq!(c.first_chunk(id(&volts())).expect("first"), all.first().copied());
    assert_eq!(c.last_chunk(id(&volts())).expect("last"), all.last().copied());
    for range in ranges(total) {
        let want = within(&all, &range);
        assert_eq!(blocks(&c.chunks_in(id(&volts()), range.clone()).expect("range")), blocks(&want), "{range:?}");
    }
    assert!(c.index_pages_bytes() > 0, "the ranges read pages");
    assert_eq!(
        blocks(c.chunks(id(&volts())).expect("chunks")),
        blocks(&all),
        "the whole list read after the ranges"
    );
    for range in ranges(total) {
        let want = within(&all, &range);
        assert_eq!(blocks(&c.chunks_in(id(&volts()), range.clone()).expect("range")), blocks(&want), "whole: {range:?}");
    }
}
}

crate::common::on_both_layouts! {
/// The page cache keeps at most the bytes it is given, whatever is read through it, and reads give the same chunks
/// at any size. Fails with pages kept past the budget.
fn the_page_cache_stays_within_its_budget() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).chunks(id(&volts())).expect("chunks").to_vec();
    let budget = 3 * 4 * std::mem::size_of::<ww_tape::index::IndexEntry>();
    let mut r = open(root.path(), &done, ReadMode::Prefix);
    r.set_index_pages_bytes_max(budget);
    let c = chain(&r);
    for start in (0..SAMPLES as u64).step_by(733) {
        let range = start..start + 1200;
        let want = within(&all, &range);
        assert_eq!(blocks(&c.chunks_in(id(&volts()), range.clone()).expect("range")), blocks(&want), "{range:?}");
        assert!(c.index_pages_bytes() <= budget, "{} of {budget} bytes", c.index_pages_bytes());
    }
    assert!(c.index_pages_bytes() > 0, "pages kept");
}
}

/// Flip a byte of the index entry of chunk `c` in its piece's index, the first of its offset: the entry found by its
/// length at byte 8, first item at 32 and count at 40. Gives where the byte is in the stream file.
fn rot_entry(root: &Path, done: &RunClosed, c: &ChunkRef) -> usize {
    rot_entry_in(&common::stream_path_of(root, done.id, id(&volts()), c.piece), c)
}

/// The index entry of chunk `c` in the file at `path` rotted: its page's check fails. Where the rotted byte is.
fn rot_entry_in(path: &Path, c: &ChunkRef) -> usize {
    let mut bytes = std::fs::read(path).expect("the stream file");
    let is_entry = |i: usize| {
        bytes[i + 8..i + 12] == c.len.to_le_bytes()
            && bytes[i + 32..i + 40] == c.first_item.to_le_bytes()
            && bytes[i + 40..i + 48] == c.count.to_le_bytes()
    };
    let at = (0..bytes.len() - 48).find(|&i| is_entry(i)).expect("the chunk's entry in its piece's index");
    bytes[at] ^= 0x40;
    std::fs::write(path, bytes).expect("rot");
    at
}

crate::common::on_both_layouts! {
/// A fresh reader's zoomed-out summaries take the directory's counts from the page rows: a page of bad entries away
/// from the read's ends is not read. A read that reaches it finds it, and its chunks without it: the directory lists the
/// track whole, as the whole list does. Fails with a directory that reads every page to count its chunks.
fn a_summaries_read_reads_no_chunk_page_between_its_ends() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).chunks(id(&volts())).expect("chunks").to_vec();
    let hit = all[all.len() / 2];
    rot_entry(root.path(), &done, &hit);

    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = chain(&r);
    let reads = c.series_reads(id(&volts())).expect("a series");
    let summaries = reads.summaries(0, 0..SAMPLES as u64).expect("summaries");
    assert!(!summaries.nodes.is_empty() && summaries.stopped.is_none(), "{summaries:?}");
    assert_eq!(summaries.unread as usize, all.len(), "every chunk counted unread, by the rows");
    assert!(c.damage().is_empty(), "no page between the ends read: {:?}", c.damage());
    reads.verify(hit.first_item..end(&hit)).expect("verify");
    assert_eq!(c.damage().len(), 1, "the bad page found where a read reached it: {:?}", c.damage());
    let listed = c.chunks(id(&volts())).expect("chunks").len();
    assert_eq!(listed, all.len(), "the bad page's chunks found without it");
    let again = c.series_reads(id(&volts())).expect("a series");
    assert_eq!(again.verify(0..SAMPLES as u64).expect("verify").checked, listed, "the directory as the whole list");
}
}

/// Zeros over the heads of chunk `c` in the stream file of `done`: a scan passes it over.
fn lose_head(root: &Path, done: &RunClosed, c: &ChunkRef) {
    let path = common::stream_path_of(root, done.id, id(&volts()), c.piece);
    let mut bytes = std::fs::read(&path).expect("the stream file");
    let at = usize::try_from(c.offset).expect("in memory");
    bytes[at..at + 64].fill(0);
    std::fs::write(&path, bytes).expect("written");
}

crate::common::on_both_layouts! {
/// A page whose entries are bad is damage of that page, found when a read reaches it. Its chunks are found without it;
/// where a block of the piece is lost beside it they are not listed. The other pages read. Fails with a page read without
/// its check, or its failure lost.
fn a_bad_page_is_damage_where_a_read_reaches_it() {
    [false, true].into_iter().for_each(a_bad_page);
}
}

/// [a_bad_page_is_damage_where_a_read_reaches_it], with another block of the piece lost or not.
fn a_bad_page(beside_a_lost_block: bool) {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).chunks(id(&volts())).expect("chunks").to_vec();
    let hit = all[all.len() / 2];
    let at = rot_entry(root.path(), &done, &hit);
    if beside_a_lost_block {
        lose_head(root.path(), &done, &all[all.len() / 2 - 1]);
    }

    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = chain(&r);
    assert!(c.damage().is_empty(), "an open reads no page's entries: {:?}", c.damage());
    let far = c.chunks_in(id(&volts()), 0..1).expect("range");
    assert_eq!(blocks(&far), blocks(&all[..1]), "a page away from the damage reads");
    assert!(c.damage().is_empty(), "{:?}", c.damage());
    let near = c.chunks_in(id(&volts()), hit.first_item..end(&hit)).expect("range");
    if beside_a_lost_block {
        assert!(near.is_empty(), "the bad page's chunks are not listed: {near:?}");
    } else {
        assert_eq!(blocks(&near), blocks(&[hit]), "found without the page");
    }
    let damage = c.damage();
    assert_eq!(damage.len(), 1, "{damage:?}");
    let d = &damage[0];
    assert!(d.offset <= at as u64 && (at as u64) < d.offset + d.len, "the page's bytes: {d:?} at {at}");
    let listed = c.chunks(id(&volts())).expect("chunks");
    let has_hit = listed.iter().any(|k| k.first_item == hit.first_item);
    assert_eq!(
        (listed.len() < all.len(), has_hit),
        (beside_a_lost_block, !beside_a_lost_block),
        "the whole list lacks the page where its chunks are not found"
    );
    assert_eq!(c.damage().len(), 1, "found once: {:?}", c.damage());
}

crate::common::on_both_layouts! {
/// Verify, summaries, residency and explain of a paged series read by its directory over the pages give what they
/// give to a reader that read the whole list first, a chunk rotted in the middle in each: verify checks the chunks of
/// its range and finds that one, the summaries stop at it from then on. Fails with a group of pages counted, joined or
/// opened other than the whole list lists its chunks.
fn a_paged_directory_reads_as_the_whole_list() {
    // a root each: readers of one root share its verdicts
    let roots = [tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch")];
    let mut readers = Vec::new();
    let mut all = Vec::new();
    for root in &roots {
        let done = write(root.path());
        all = chain(&open(root.path(), &done, ReadMode::Prefix)).chunks(id(&volts())).expect("chunks").to_vec();
        let rot = all[45];
        let path = common::stream_path_of(root.path(), done.id, id(&volts()), rot.piece);
        let mut bytes = std::fs::read(&path).expect("piece");
        bytes[(rot.offset + u64::from(rot.len) - 8) as usize] ^= 0x20;
        std::fs::write(&path, bytes).expect("write");
        readers.push(open(root.path(), &done, ReadMode::Prefix));
    }
    chain(&readers[0]).chunks(id(&volts())).expect("chunks");
    let bad = all[45];
    let around = bad.first_item - 3000..end(&bad) + 2000;
    let mut found = Vec::new();
    for (k, r) in readers.iter().enumerate() {
        let reads = chain(r).series_reads(id(&volts())).expect("a series");
        let verified = reads.verify(around.clone()).expect("verify");
        assert_eq!(verified.checked, within(&all, &around).len(), "reader {k}: each chunk of the range read");
        let ordinals: Vec<_> = verified.damaged.iter().map(|d| d.ordinals.map(|o| (o.first, o.past))).collect();
        assert_eq!(ordinals, vec![Some((bad.first_item, end(&bad)))], "the rotted chunk found");
        let summaries = reads.summaries(0, 0..SAMPLES as u64).expect("summaries");
        let stop = summaries.stopped.and_then(|d| d.ordinals).map(|o| (o.first, o.past));
        assert_eq!(stop, Some((bad.first_item, end(&bad))), "the summaries stop at it");
        let residency = reads.residency(0..SAMPLES as u64, 16);
        let counted: u32 = residency.columns.iter().map(|c| c.damaged).sum();
        assert!(counted >= 1, "the damage counted: {residency:?}");
        // nodes by their samples: a node's stats may be NaN, unequal to themselves
        let nodes: Vec<(u64, u64)> = summaries.nodes.iter().map(|n| (n.first_item, n.items)).collect();
        let explained = reads.explain(0..SAMPLES as u64, 16);
        found.push((verified, nodes, summaries.uncovered, summaries.unread, residency, explained));
    }
    let [whole, paged] = &found[..] else { unreachable!("two readers") };
    assert_eq!(whole.0, paged.0, "verify");
    assert_eq!(whole.1, paged.1, "summary nodes");
    assert_eq!((&whole.2, whole.3), (&paged.2, paged.3), "uncovered, unread");
    assert_eq!(whole.4, paged.4, "residency");
    assert_eq!(whole.5, paged.5, "explain");
}
}

crate::common::on_both_layouts! {
/// Samples of a range read the pages that hold its chunks, not the whole list, and are those a read of the whole track
/// gives there. Fails with a samples read that lists every chunk first.
fn samples_of_a_range_read_their_pages_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).samples::<i32>(id(&volts()), None).expect("samples");
    let values: Vec<i32> = all.runs.iter().flat_map(|r| r.values.iter().copied()).collect();
    assert_eq!(values.len(), SAMPLES, "every sample");
    let every_page = chain(&whole).index_pages_bytes();
    let r = open(root.path(), &done, ReadMode::Prefix);
    let range = 21_000..21_700;
    let read = chain(&r).samples::<i32>(id(&volts()), Some(range.clone())).expect("samples");
    let got: Vec<i32> = read.runs.iter().flat_map(|r| r.values.iter().copied()).collect();
    assert_eq!(got, values[range.start as usize..range.end as usize], "the range's samples");
    let read_bytes = chain(&r).index_pages_bytes();
    assert!(read_bytes > 0 && read_bytes * 8 < every_page, "{read_bytes} of {every_page} bytes of pages");
}
}

crate::common::on_both_layouts! {
/// A reader refreshed after each chunk the writer seals takes the new chunks and summary blocks into the whole lists
/// it listed, and finds the last chunk without putting every page in order again: what a refresh lists follows what
/// it added, not the pieces paged before. A refresh that pages a closed piece lists them again on the next ask. The
/// lists stay those of a fresh open.
fn a_refreshed_reader_lists_only_what_its_lists_grew_by() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.sync = ww_tape::SyncPolicy::None;
    o.chunk_bytes = 2048;
    o.summary_block_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(16);
    let mut w = common::start(root.path(), 3, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let wave = wave_i32(SAMPLES, 1);
    let mut parts = wave.chunks(500);
    w.push_samples(10, parts.next().expect("a part")).expect("samples");
    w.seal_all().expect("seal");
    let run = w.id();
    let reopen = || RunReader::open(&common::project_path(root.path()), run, ReadMode::Prefix).expect("open");
    let mut r = reopen();
    // a reader that only looks for the last chunk, as one given open frames does: its whole list never listed
    let mut l = reopen();
    let track = id(&volts());
    let mut pushed = 500;
    let (mut grown, mut paged) = (0, 0);
    for (round, part) in parts.enumerate() {
        w.push_samples(10, part).expect("samples");
        w.seal_all().expect("seal");
        pushed += part.len() as u64;
        // the whole lists listed before the refresh
        chain(&r).chunks(track).expect("chunks");
        chain(&r).series_reads(track).expect("a series").summaries(0, 0..pushed).expect("summaries");
        chain(&r).last_chunk(track).expect("last");
        chain(&l).last_chunk(track).expect("last");
        let (before, before_l) = (chain(&r).work(), chain(&l).work());
        let got = r.streams.get_mut(&track).expect("the chain").refresh().expect("refresh");
        l.streams.get_mut(&track).expect("the chain").refresh().expect("refresh");
        let last_l = chain(&l).last_chunk(track).expect("last");
        let listed_l = chain(&l).work().since(&before_l).listed;
        let last = chain(&r).last_chunk(track).expect("last");
        let chunks = blocks(chain(&r).chunks(track).expect("chunks"));
        let nodes = |c: &ChainReader<ProjectPieces>| {
            let s = c.series_reads(track).expect("a series").summaries(0, 0..pushed).expect("summaries");
            s.nodes.iter().map(|n| (n.first_item, n.items)).collect::<Vec<_>>()
        };
        let mine = nodes(chain(&r));
        let listed = chain(&r).work().since(&before).listed;
        let fresh = reopen();
        assert_eq!(chunks, blocks(chain(&fresh).chunks(track).expect("chunks")), "round {round}: every chunk");
        assert_eq!(last, chain(&fresh).last_chunk(track).expect("last"), "round {round}: the last chunk");
        assert_eq!(last_l, last, "round {round}: the last chunk, no list listed");
        assert_eq!(mine, nodes(chain(&fresh)), "round {round}: summary nodes");
        if got.grown.contains_key(&track) {
            grown += 1;
            assert!(listed <= 8, "round {round}: {listed} blocks listed for a list that grew by a chunk");
            assert_eq!(listed_l, 0, "round {round}: the pages put in order once, at the last piece paged");
        } else {
            paged += 1;
        }
    }
    assert!(chain(&r).pieces().len() > 4, "{} pieces: the writer cut pieces", chain(&r).pieces().len());
    assert!(grown > 4 * paged, "{grown} refreshes grew the lists, {paged} paged a piece");
    w.close(CloseAs::Closed).expect("close");
}
}

crate::common::on_both_layouts! {
/// A reader refreshed while the writer goes on keeps its series list paged: each piece a walk read to its tail and
/// each closed piece found is paged as a fresh open pages it, and its reads of a range read only their pages. Its
/// samples, verify and summaries are those of a fresh open. Fails with a refresh that holds the lists whole.
fn a_refreshed_reader_keeps_its_list_paged() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.sync = ww_tape::SyncPolicy::None;
    o.chunk_bytes = 2048;
    o.summary_block_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(8);
    let mut w = common::start(root.path(), 3, o);
    w.chain = crate::common::own_series();
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let wave = wave_i32(SAMPLES, 1);
    let mut parts = wave.chunks(4000);
    w.push_samples(10, parts.next().expect("a part")).expect("samples");
    w.seal_all().expect("seal");
    let run = w.id();
    let reopen = || RunReader::open(&common::project_path(root.path()), run, ReadMode::Prefix).expect("open");
    let mut r = reopen();
    let track = id(&volts());
    let mut pushed = 4000;
    for (round, part) in parts.enumerate() {
        w.push_samples(10, part).expect("samples");
        w.seal_all().expect("seal");
        pushed += part.len() as u64;
        // the timeline and the directory built before the refresh, built on after it
        chain(&r).series_timeline(track).expect("timeline");
        chain(&r).series_reads(track).expect("a series").summaries(0, 0..pushed).expect("summaries");
        let got = r.streams.get_mut(&track).expect("the chain").refresh().expect("refresh");
        assert!(!got.reopened, "round {round}: read on in place");
        let fresh = reopen();
        let range = pushed - 8000..pushed - 7500;
        let before = chain(&r).index_pages_bytes();
        let read = chain(&r).samples::<i32>(track, Some(range.clone())).expect("samples");
        assert!(chain(&r).index_pages_bytes() > before, "round {round}: the range's pages read, not a list held");
        assert_eq!(read, chain(&fresh).samples::<i32>(track, Some(range.clone())).expect("samples"), "round {round}");
        let (reads, fresh_reads) = (chain(&r).series_reads(track).expect("reads"), chain(&fresh).series_reads(track).expect("reads"));
        assert_eq!(
            reads.verify(0..pushed).expect("verify"),
            fresh_reads.verify(0..pushed).expect("verify"),
            "round {round}"
        );
        let nodes = |s: eventfull_store::SummaryRead| s.nodes.iter().map(|n| (n.first_item, n.items)).collect::<Vec<_>>();
        assert_eq!(
            nodes(reads.summaries(0, 0..pushed).expect("summaries")),
            nodes(fresh_reads.summaries(0, 0..pushed).expect("summaries")),
            "round {round}: summary nodes"
        );
    }
    assert!(chain(&r).pieces().len() > 5, "{} pieces: the writer cut pieces", chain(&r).pieces().len());
    w.close(CloseAs::Closed).expect("close");
    r.streams.get_mut(&track).expect("the chain").refresh().expect("refresh");
    let fresh = reopen();
    assert_eq!(
        chain(&r).chunks(track).expect("chunks"),
        chain(&fresh).chunks(track).expect("chunks"),
        "every chunk"
    );
    assert_eq!(
        chain(&r).samples::<i32>(track, None).expect("samples"),
        chain(&fresh).samples::<i32>(track, None).expect("samples"),
        "every sample"
    );
}
}

/// Items of the events track of [write_events].
const EVENTS: u64 = 20_000;

pub(crate) fn ticks() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "ev", "a", eventfull_core::EventsDef::INSTANTS)
}

/// A run of one events track of [EVENTS] items in the chain `chain`: small chunks, a piece cut every 30 chunks, each
/// piece's index in pages of 4 entries.
fn write_events(root: &Path, chain: EventsChain) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(30);
    let mut w = common::start(root, 5, o);
    let h = w.w.get_mut().add_events_track_with(&ticks(), EventsOptions { window: None, chain }).expect("track");
    w.events.insert(1, h);
    for k in 0..EVENTS {
        let t = Tick(i64::try_from(k).expect("small") * 10);
        w.push(1, t, t, 0, &k.to_le_bytes()).expect("push");
    }
    w.close(CloseAs::Closed).expect("close")
}

/// The chain of `r` holding the events track of [write_events] in `chain`.
fn events_chain(r: &RunReader, chain: EventsChain) -> &ChainReader<ProjectPieces> {
    match chain {
        EventsChain::Own | EventsChain::Pieces => &r.streams[&id(&ticks())],
        EventsChain::Shared => &r.events,
    }
}

crate::common::on_both_layouts! {
/// An open of an events track's chain, in the project file or a stream file of its own, reads no page of chunk
/// entries; its first and last chunks and the chunks of a range read only their pages and are those the whole list
/// gives, and the whole list and the items are those a salvage, which walks every block, reads. Fails with an open
/// that lists the events track's entries.
fn an_events_open_reads_no_chunk_entries() {
    for chain in [EventsChain::Shared, crate::common::own_events()] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write_events(root.path(), chain);
        let walked = open(root.path(), &done, ReadMode::Salvage);
        let all = events_chain(&walked, chain).chunks(id(&ticks())).expect("chunks").to_vec();
        assert!(all.len() > 60, "{chain:?}: many pages of chunks: {}", all.len());
        assert_eq!(all.last().map(end), Some(EVENTS), "{chain:?}");
        let r = open(root.path(), &done, ReadMode::Prefix);
        let c = events_chain(&r, chain);
        assert!(c.pieces().len() >= 3, "{chain:?}: several pieces: {}", c.pieces().len());
        assert_eq!(c.index_pages_bytes(), 0, "{chain:?}: an open reads no page's entries");
        assert_eq!(c.first_chunk(id(&ticks())).expect("first"), all.first().copied(), "{chain:?}");
        assert_eq!(c.last_chunk(id(&ticks())).expect("last"), all.last().copied(), "{chain:?}");
        for range in ranges(EVENTS) {
            let want = within(&all, &range);
            let got = c.chunks_in(id(&ticks()), range.clone()).expect("range");
            assert_eq!(blocks(&got), blocks(&want), "{chain:?}: {range:?}");
        }
        assert!(c.index_pages_bytes() > 0, "{chain:?}: the ranges read pages");
        assert_eq!(blocks(c.chunks(id(&ticks())).expect("chunks")), blocks(&all), "{chain:?}");
        let items = |c: &ChainReader<ProjectPieces>| c.items(id(&ticks()), None).expect("items").items;
        assert_eq!(items(c), items(events_chain(&walked, chain)), "{chain:?}");
        assert!(c.damage().is_empty(), "{chain:?}: a clean run: {:?}", c.damage());
    }
}
}

crate::common::on_both_layouts! {
/// A page of an events track's entries that doesn't read is damage of a read that reaches its chunks, found then, and
/// its chunks are found without it; the other pages' chunks read on, and a salvage, which walks the blocks, reads the items. Fails with an events page read
/// without its check, or an open or a read that reads every page.
fn an_events_bad_page_is_damage_where_a_read_reaches_it() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_events(root.path(), crate::common::own_events());
    let all = events_chain(&open(root.path(), &done, ReadMode::Prefix), crate::common::own_events())
        .chunks(id(&ticks()))
        .expect("chunks")
        .to_vec();
    let hit = all[all.len() / 2];
    rot_entry_in(&common::stream_path_of(root.path(), done.id, id(&ticks()), hit.piece), &hit);

    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = events_chain(&r, crate::common::own_events());
    let reads = c.event_reads(id(&ticks())).expect("the last page reads");
    assert!(c.damage().is_empty(), "an open reads no page's entries: {:?}", c.damage());
    assert!(reads.get(0).expect("a page away from the damage").is_some(), "the first item");
    assert!(reads.get(hit.first_item).expect("found without the page").is_some(), "the bad page's chunk");
    assert_eq!(c.damage().len(), 1, "found: {:?}", c.damage());
    assert!(reads.get(EVENTS - 1).expect("the last page").is_some(), "the last item");
    let walked = open(root.path(), &done, ReadMode::Salvage);
    let salvage = events_chain(&walked, crate::common::own_events()).event_reads(id(&ticks())).expect("reads");
    assert!(salvage.get(hit.first_item).expect("salvaged").is_some(), "a salvage reads the items");
}
}

crate::common::on_both_layouts! {
/// Reads of an events track kept across frames allocate nothing once warm: lookups by item and by tick, counts and
/// summaries, over the paged directory and its leaf nodes; an item's payload is the caller's, so no `get`. Fails with a lookup that lists a group of pages anew.
fn warm_events_reads_allocate_nothing() {
    for chain in [EventsChain::Shared, crate::common::own_events()] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write_events(root.path(), chain);
        let r = open(root.path(), &done, ReadMode::Prefix);
        let reads = events_chain(&r, chain).event_reads(id(&ticks())).expect("reads");
        let probe = || {
            for k in [0, EVENTS / 3, EVENTS - 600] {
                let t = i64::try_from(k).expect("small") * 10;
                reads.start(k).expect("start").expect("an item");
                reads.lower_bound(t).expect("lower bound");
                reads.count(TickSpan::new(Tick(t), Tick(t + 5000)).expect("span")).expect("count");
                reads.node(k..k + 600).expect("node");
            }
        };
        probe();
        let before = crate::alloc::counts().0;
        probe();
        assert_eq!(crate::alloc::counts().0 - before, 0, "{chain:?}: warm reads allocate nothing");
    }
}
}

/// Children of each parent of [write_related].
const CHILDREN: u64 = 10;

/// A run of [EVENTS] items of the related track (`parent` never decreasing, the range relation; `key` any value) in
/// chain `chain`: [CHILDREN] items per parent, small chunks, a piece cut every 30 chunks, pages of 4 entries.
fn write_related(root: &Path, chain: EventsChain) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(30);
    let mut w = common::start(root, 7, o);
    let def = crate::relations::related_def();
    let mut h = w.w.get_mut().add_events_track_with(&def, EventsOptions { window: None, chain }).expect("track");
    for k in 0..EVENTS {
        let t = Tick(i64::try_from(k).expect("small") * 10);
        h.push_related(t, t, 0, &k.to_le_bytes(), &[k / CHILDREN, k % 7]).expect("push");
    }
    drop(h);
    w.close(CloseAs::Closed).expect("close")
}

crate::common::on_both_layouts! {
/// A fresh reader's relation lookups (the children of a parent, an item's value) read only the pages that may hold
/// their answer, by the page rows' ranges of the range relation and by items, and answer as the lookups of a salvage
/// that walked every block; making the lookups reads only the pages of the last chunk, where the sealed items end. A scan of another relation reads the whole list and
/// agrees too. Fails with lookups that list the track's chunks whole.
fn a_relation_lookup_reads_only_the_pages_that_can_hold_its_answer() {
    use crate::relations::{KEY, PARENT};
    use eventfull_store::{Placed, Relations};
    let track = eventfull_store::describe::track_def_id(&crate::relations::related_def());
    for chain in [EventsChain::Shared, crate::common::own_events()] {
        let root = tempfile::tempdir().expect("scratch");
        let done = write_related(root.path(), chain);
        fn pick(r: &RunReader, chain: EventsChain, track: eventfull_core::TrackId) -> &ChainReader<ProjectPieces> {
            match chain {
                EventsChain::Own | EventsChain::Pieces => &r.streams[&track],
                EventsChain::Shared => &r.events,
            }
        }
        let walked = open(root.path(), &done, ReadMode::Salvage);
        let want = Relations::of_chain(pick(&walked, chain, track), None, track).expect("relations");
        let whole = open(root.path(), &done, ReadMode::Prefix);
        assert!(
            pick(&whole, chain, track).chunks_in(track, 0..EVENTS).expect("chunks").len() > 60,
            "{chain:?}: many pages"
        );
        let every_page = pick(&whole, chain, track).index_pages_bytes();
        let last = open(root.path(), &done, ReadMode::Prefix);
        pick(&last, chain, track).last_chunk(track).expect("last");
        let r = open(root.path(), &done, ReadMode::Prefix);
        let c = pick(&r, chain, track);
        let rel = Relations::of_chain(c, None, track).expect("relations");
        let made = c.index_pages_bytes();
        assert_eq!(
            made,
            pick(&last, chain, track).index_pages_bytes(),
            "{chain:?}: making the lookups reads the last pages alone"
        );
        for parent in [0, 777, EVENTS / CHILDREN - 1] {
            let got = rel.children(parent).expect("children");
            assert_eq!(got.items.len() as u64, CHILDREN, "{chain:?}: children of {parent}");
            assert_eq!(got, want.children(parent).expect("children"), "{chain:?}: children of {parent}");
        }
        for o in [0, 12_345, EVENTS - 1] {
            let name = rel.name(Placed::Run(o)).expect("held");
            assert_eq!(rel.value(&name, PARENT).expect("value"), Some(o / CHILDREN), "{chain:?}: item {o}");
            assert_eq!(rel.value(&name, KEY).expect("value"), Some(o % 7), "{chain:?}: item {o}");
        }
        // six asks and the last chunk: about 7 of some 40 pages
        let read = c.index_pages_bytes();
        assert!(read > 0 && read * 4 < every_page, "{chain:?}: {read} of {every_page} bytes of pages");
        // a value asked again reads its kept page and chunk: nothing allocated
        let name = rel.name(Placed::Run(12_345)).expect("held");
        let before = crate::alloc::counts().0;
        let again = rel.value(&name, PARENT).expect("value");
        assert_eq!(crate::alloc::counts().0 - before, 0, "{chain:?}: a warm value allocates nothing");
        assert_eq!(again, Some(12_345 / CHILDREN), "{chain:?}: the value asked again");
        assert_eq!(rel.find(KEY, 3, 3).expect("scan"), want.find(KEY, 3, 3).expect("scan"), "{chain:?}: a scan of key");
        assert!(c.damage().is_empty(), "{chain:?}: a clean run: {:?}", c.damage());
    }
}
}

/// Puts of the state track of [write_states].
const PUTS: i64 = 3_000;

/// A run of the events track of [write_events] in the project file and a state track's [PUTS] puts among its items,
/// two at some ticks: small chunks, a piece cut every 30 chunks, pages of 4 entries.
fn write_states(root: &Path) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(30);
    let mut w = common::start(root, 9, o);
    let h =
        w.w.get_mut()
            .add_events_track_with(&ticks(), EventsOptions { window: None, chain: EventsChain::Shared })
            .expect("track");
    w.events.insert(1, h);
    w.add_events_track(&common::state_track()).expect("state track");
    for k in 0..PUTS {
        for e in 0..6 {
            let t = Tick(k * 60 + e * 10);
            w.push(1, t, t, 0, &k.to_le_bytes()).expect("push");
        }
        w.push(2, Tick(k * 60), Tick(k * 60), 0, &(k % 5).to_le_bytes()).expect("put");
        if k % 7 == 0 {
            w.push(2, Tick(k * 60), Tick(k * 60), 0, &(k % 3 + 10).to_le_bytes()).expect("put at the same tick");
        }
    }
    w.close(CloseAs::Closed).expect("close")
}

/// A fresh reader's `state_at` reads no page of a chunk list: the item in force is found by the pages of the track's
/// puts. Each answer is that of the items listed, the newest start at or before the tick and the last written of one
/// start, as a salvage that walked every block answers too.
#[test]
fn a_state_at_reads_no_chunk_list_page() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let walked = open(root.path(), &done, ReadMode::Salvage);
    let r = open(root.path(), &done, ReadMode::Prefix);
    assert!(r.events.pieces().len() >= 3, "several pieces: {}", r.events.pieces().len());
    let id = common::state_id();
    let mut asks: Vec<i64> = vec![-1, 0, 5, 60, 61, 119, PUTS * 60, i64::MAX, i64::MIN];
    asks.extend((0..PUTS).step_by(97).map(|k| k * 60 + 30));
    let answers: Vec<_> = asks
        .iter()
        .map(|t| r.events.state_at(id, Tick(*t)).expect("the state reads").expect("a state track"))
        .collect();
    assert_eq!(r.events.index_pages_bytes(), 0, "state reads read no index page");
    let items = r.events.items(id, None).expect("items").items;
    assert_eq!(items, walked.events.items(id, None).expect("items").items, "the items a walk lists");
    for (t, got) in asks.iter().zip(&answers) {
        let want = items.iter().filter(|i| i.start <= *t).max_by_key(|i| (i.start, i.ordinal));
        let got_item = common::whole(got.clone()).map(|v| (v.start, v.payload));
        assert_eq!(got_item, want.map(|i| (i.start, i.payload.clone())), "at {t}");
        assert_eq!(
            *got,
            walked.events.state_at(id, Tick(*t)).expect("the state reads").expect("a state track"),
            "at {t}: as a walk reads"
        );
    }
}

/// The pieces of the project file under `root` as sources counting the reads of their blocks of puts alone (every
/// record of the block a put of a state track), and the number of such blocks.
fn counted_puts(root: &Path, watch: impl Fn(i64) -> bool) -> (crate::series_verdicts::Counted, usize) {
    let pieces: Vec<Arc<[u8]>> = common::project_pieces(root).into_iter().map(Arc::from).collect();
    let mut watched = Vec::new();
    for (source, bytes) in pieces.iter().enumerate() {
        let t = ww_tape::TapeReader::open(&bytes[..]).expect("a piece");
        let start = t.pieces()[0].start;
        let mut blocks: BTreeMap<u64, (u32, bool)> = BTreeMap::new();
        for (e, state) in t.state_entries(0).expect("state entries") {
            // the project's slots (CORE-165) are a keyed state track of its own, not the run's
            let put = matches!(state.slot, ww_tape::Slot::State { .. });
            let b = blocks.entry(e.offset).or_insert((e.len, true));
            b.1 &= put && watch(state.ticks);
        }
        let puts = blocks.into_iter().filter(|(_, (_, put))| *put);
        watched.extend(puts.map(|(offset, (len, _))| (source, start + offset..start + offset + u64::from(len))));
    }
    let blocks = watched.len();
    let counted = crate::series_verdicts::Counted {
        pieces,
        chunks: Arc::new(Mutex::new(watched)),
        reads: Arc::new(AtomicUsize::new(0)),
    };
    (counted, blocks)
}

/// The pieces of the project file under `root` as sources counting the reads of their blocks of state records whose
/// definitions an earlier piece holds all of, and the number of such blocks.
fn counted_known_definitions(root: &Path) -> (crate::series_verdicts::Counted, usize) {
    let pieces: Vec<Arc<[u8]>> = common::project_pieces(root).into_iter().map(Arc::from).collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut watched = Vec::new();
    for (source, bytes) in pieces.iter().enumerate() {
        let t = ww_tape::TapeReader::open(&bytes[..]).expect("a piece");
        let start = t.pieces()[0].start;
        let mut blocks: BTreeMap<u64, (u32, bool)> = BTreeMap::new();
        let mut hashes = Vec::new();
        for (e, state) in t.state_entries(0).expect("state entries") {
            if state.slot.is_definition() {
                let b = blocks.entry(e.offset).or_insert((e.len, true));
                b.1 &= seen.contains(&state.hash);
                hashes.push(state.hash);
            }
        }
        seen.extend(hashes);
        let known = blocks.into_iter().filter(|(_, (_, known))| *known);
        watched.extend(known.map(|(offset, (len, _))| (source, start + offset..start + offset + u64::from(len))));
    }
    let blocks = watched.len();
    let counted = crate::series_verdicts::Counted {
        pieces,
        chunks: Arc::new(Mutex::new(watched)),
        reads: Arc::new(AtomicUsize::new(0)),
    };
    (counted, blocks)
}

/// An open reads each definition once per chain: a piece whose index names only definitions an earlier piece gave
/// reads none of the blocks that carry them. Fails with an open that looks up each piece's definitions (TL-98).
#[test]
fn an_open_reads_each_definition_once() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let (counted, blocks) = counted_known_definitions(root.path());
    assert!(blocks >= 4, "{blocks} blocks of definitions read before");
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    assert!(r.pieces().len() >= 3, "several pieces: {}", r.pieces().len());
    assert_eq!(reads.load(Ordering::Relaxed), 0, "blocks of known definitions read by an open");
    let items = r.items(common::state_id(), None).expect("items").items;
    let walked = open(root.path(), &done, ReadMode::Salvage);
    assert_eq!(items, walked.events.items(common::state_id(), None).expect("items").items, "the items a walk lists");
    assert!(r.damage().is_empty(), "a clean run: {:?}", r.damage());
}

/// An open reads no block of puts: each put is listed by its index entry. Fails with an open that reads the state
/// records (TL-194).
#[test]
fn an_open_reads_no_block_of_puts() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let (counted, blocks) = counted_puts(root.path(), |_| true);
    assert!(blocks >= 10, "{blocks} blocks of puts");
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    assert!(r.pieces().len() >= 3, "several pieces: {}", r.pieces().len());
    assert_eq!(reads.load(Ordering::Relaxed), 0, "blocks of puts read by an open");
    let items = r.items(common::state_id(), None).expect("items").items;
    let walked = open(root.path(), &done, ReadMode::Salvage);
    assert_eq!(items, walked.events.items(common::state_id(), None).expect("items").items, "the items a walk lists");
    let n = reads.load(Ordering::Relaxed);
    assert!(
        (1..=blocks).contains(&n),
        "the whole list reads each block of puts once at most: {n} reads of {blocks}"
    );
}

/// The pieces of the project file under `root` as sources counting the reads of their pages of puts' index entries,
/// and the number of such pages.
pub(crate) fn counted_put_pages(root: &Path) -> (crate::series_verdicts::Counted, usize) {
    let pieces: Vec<Arc<[u8]>> = common::project_pieces(root).into_iter().map(Arc::from).collect();
    let mut watched = Vec::new();
    for (source, bytes) in pieces.iter().enumerate() {
        let t = ww_tape::TapeReader::open(&bytes[..]).expect("a piece");
        let start = t.pieces()[0].start;
        let pages = t.piece_pages(0).expect("pages");
        // the project's slots (CORE-165) are a keyed state track of its own, not the run's
        let keyed: std::collections::BTreeSet<_> = t
            .state_entries(0)
            .expect("state entries")
            .into_iter()
            .filter(|(_, s)| matches!(s.slot, ww_tape::Slot::Keyed { .. }))
            .map(|(e, _)| ww_tape::index::ListKey::of(&e).state_track)
            .collect();
        let puts = pages
            .iter()
            .filter(|p| p.track_id == ww_tape::index::STATE_TRACK_ID && p.key.state_track != 0 && !keyed.contains(&p.key.state_track));
        let spans = puts.map(|p| p.span().expect("a closed piece's page"));
        watched.extend(spans.map(|(at, len)| (source, start + at..start + at + len)));
    }
    let pages = watched.len();
    let counted = crate::series_verdicts::Counted {
        pieces,
        chunks: Arc::new(Mutex::new(watched)),
        reads: Arc::new(AtomicUsize::new(0)),
    };
    (counted, pages)
}

/// An open reads no page of puts' index entries; a `state_at` reads the few pages whose rows reach its tick and keeps
/// them, and answers as a walk does. Fails with an open that lists every put (TL-194).
#[test]
fn a_state_at_reads_only_the_pages_reaching_its_tick() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let (counted, pages) = counted_put_pages(root.path());
    assert!(pages >= 100, "{pages} pages of puts");
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    assert_eq!(reads.load(Ordering::Relaxed), 0, "pages of puts read by an open");
    let walked = open(root.path(), &done, ReadMode::Salvage);
    let id = common::state_id();
    for t in [PUTS / 2 * 60 + 30, PUTS / 3 * 60, 59, PUTS * 60] {
        let before = reads.load(Ordering::Relaxed);
        let got = r.state_at(id, Tick(t)).expect("the state reads").expect("a state track");
        let n = reads.load(Ordering::Relaxed) - before;
        assert!((1..=4).contains(&n), "at {t}: {n} pages read of {pages}");
        assert_eq!(got, walked.events.state_at(id, Tick(t)).expect("the state reads").expect("a state track"), "at {t}");
        let again = reads.load(Ordering::Relaxed);
        r.state_at(id, Tick(t)).expect("the state reads");
        assert_eq!(reads.load(Ordering::Relaxed), again, "at {t}: the pages kept");
    }
    let before = reads.load(Ordering::Relaxed);
    let none = r.state_at(id, Tick(-1)).expect("the state reads").expect("a state track");
    assert_eq!((none.item, none.whole), (None, true));
    assert_eq!(reads.load(Ordering::Relaxed), before, "no page reaches a tick before every put");
}

/// A page of puts that doesn't read when a read needs it is damage. Its puts are found without it, all of them: every item
/// is given, and the states of the chain stay whole.
#[test]
fn a_page_of_puts_that_does_not_read_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let (counted, pages) = counted_put_pages(root.path());
    let (source, bad) = counted.chunks.lock().expect("no panic holds it")[pages / 2].clone();
    let mut pieces: Vec<Vec<u8>> = counted.pieces.iter().map(|p| p.to_vec()).collect();
    let at = usize::try_from(bad.start).expect("an offset in memory");
    pieces[source][at] ^= 0xff;
    let counted = crate::series_verdicts::Counted { pieces: pieces.into_iter().map(Arc::from).collect(), ..counted };
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let id = common::state_id();
    assert!(
        r.state_at(id, Tick(59)).expect("the state reads").expect("a state track").whole,
        "the bad page not read yet"
    );
    let items = r.items(id, None).expect("items").items;
    let walked = open(root.path(), &done, ReadMode::Salvage);
    let all = walked.events.items(id, None).expect("items").items;
    assert_eq!(items, all, "each item found without the page");
    let len = bad.end - bad.start;
    assert!(
        r.damage().iter().any(|d| d.source == source && d.offset == bad.start && d.len == len),
        "the page is damage: {:?}",
        r.damage()
    );
    assert!(
        r.state_at(id, Tick(59)).expect("the state reads").expect("a state track").whole,
        "no put is missing"
    );
}

/// A `state_at` reads the block of the put in force and no other, and keeps it: an ask before every put reads none,
/// a second ask in the same block reads none again. Fails with a `state_at` reading every block (TL-194).
#[test]
fn a_state_at_reads_only_the_block_of_the_put_in_force() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let (counted, _) = counted_puts(root.path(), |_| true);
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let id = common::state_id();
    let at = |t: i64| r.state_at(id, Tick(t)).expect("the state reads").expect("a state track");
    let none = at(-1);
    assert_eq!((none.item, none.whole), (None, true));
    assert_eq!(reads.load(Ordering::Relaxed), 0, "no put before the ask: no block read");
    let mid = at(PUTS / 2 * 60 + 30);
    assert_eq!(mid.item.map(|i| i.start), Some(PUTS / 2 * 60));
    assert!(mid.whole, "nothing lost");
    assert_eq!(reads.load(Ordering::Relaxed), 1, "one block read: the put in force's");
    let again = at(PUTS / 2 * 60 + 31);
    assert_eq!(again.item.map(|i| i.start), Some(PUTS / 2 * 60));
    assert_eq!(reads.load(Ordering::Relaxed), 1, "the block kept");
}

/// A lane's reads of a state track read no block of puts until an item is asked for, then the block of that item
/// alone; the items of a range read no block of puts outside it. Each answer is the one a walk that read every block
/// gives. Fails with a lane or a range read that reads every put (TL-194).
#[test]
fn a_lane_reads_the_blocks_of_the_items_it_shows() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_states(root.path());
    let id = common::state_id();
    let walked = open(root.path(), &done, ReadMode::Salvage).events.items(id, None).expect("items").items;
    let (counted, _) = counted_puts(root.path(), |_| true);
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let lane = r.event_reads(id).expect("reads");
    assert_eq!(lane.len(), walked.len() as u64, "every item, by the entries");
    assert_eq!(reads.load(Ordering::Relaxed), 0, "no block of puts read for the lane's reads");
    let mid = walked.len() as u64 / 2;
    let item = lane.get(mid).expect("reads").expect("an item");
    assert_eq!(Some(&item), walked.get(mid as usize));
    assert_eq!(reads.load(Ordering::Relaxed), 1, "the block of the item asked for");
    assert_eq!(lane.get(mid).expect("reads"), Some(item), "kept");
    assert_eq!(reads.load(Ordering::Relaxed), 1, "the block kept");

    // blocks of puts outside the range alone watched
    let range = (PUTS / 2 * 60, PUTS / 2 * 60 + 20 * 60);
    let outside = move |t: i64| t < range.0 || t >= range.1;
    let (counted, blocks) = counted_puts(root.path(), outside);
    assert!(blocks >= 10, "{blocks} blocks of puts outside the range");
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let span = TickSpan::new(Tick(range.0), Tick(range.1)).expect("span");
    let items = r.items(id, Some(span)).expect("items").items;
    let expected: Vec<_> = walked.iter().filter(|i| i.start >= range.0 && i.start < range.1).cloned().collect();
    assert_eq!(items.len(), 20 + 20usize.div_ceil(7));
    assert_eq!(items, expected, "the items a walk lists in the range");
    assert_eq!(reads.load(Ordering::Relaxed), 0, "no block of puts outside the range read");
}
