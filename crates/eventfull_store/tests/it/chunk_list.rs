//! A series or events track's chunks paged (TL-98): an open reads the index pages' rows, not their entries; reads by
//! ranges of items read only the pages that hold them, through a bounded cache, and list what the whole list lists.
//! Each test is one rule.

use std::ops::Range;
use std::path::Path;

use eventfull_store::{
    ChainReader, ChunkRef, CloseAs, EventsChain, EventsOptions, ProjectPieces, ReadMode, RunClosed, RunOptions, RunReader, StoreError,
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
    w.chain = eventfull_store::SeriesChain::Own;
    w.add_series_track(&volts(), Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    for part in wave_i32(SAMPLES, 1).chunks(7000) {
        w.push_samples(10, part).expect("samples");
    }
    w.close(CloseAs::Closed).expect("close")
}

fn open(root: &Path, done: &RunClosed, mode: ReadMode) -> RunReader {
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

/// A paged open lists the chunks a salvage, which walks every block, lists. Fails with a page's entries lost or taken
/// twice.
#[test]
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

/// Before the whole list is read, the first and last chunks and the chunks of a range are those the whole list gives,
/// read from the pages that hold them. Fails with a page's row taken for its chunks' range, as summary entries and
/// entries of other numbers widen it.
#[test]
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

/// The page cache keeps at most the bytes it is given, whatever is read through it, and reads give the same chunks
/// at any size. Fails with pages kept past the budget.
#[test]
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

/// Flip a byte of the index entry of chunk `c` in its piece's index, the first of its offset: the entry found by its
/// length at byte 8, first item at 32 and count at 40. Gives where the byte is in the stream file.
fn rot_entry(root: &Path, done: &RunClosed, c: &ChunkRef) -> usize {
    rot_entry_in(&common::stream_path(root, done.id, id(&volts())), c)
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

/// A fresh reader's zoomed-out summaries take the directory's counts from the page rows: a page of bad entries away
/// from the read's ends is not read. A read that reaches it finds it, and the next reads' directory lists the track
/// without its chunks, as the whole list does. Fails with a directory that reads every page to count its chunks, or
/// that keeps counting a bad page's chunks after it was found.
#[test]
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
    assert!(listed < all.len(), "the whole list lacks the bad page's chunks");
    let again = c.series_reads(id(&volts())).expect("a series");
    assert_eq!(again.verify(0..SAMPLES as u64).expect("verify").checked, listed, "the directory as the whole list");
}

/// A page whose entries are bad is damage of that page, found when a read reaches it, and its chunks are not listed;
/// the other pages read. Fails with a page read without its check, or its failure lost.
#[test]
fn a_bad_page_is_damage_where_a_read_reaches_it() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path());
    let whole = open(root.path(), &done, ReadMode::Prefix);
    let all = chain(&whole).chunks(id(&volts())).expect("chunks").to_vec();
    let hit = all[all.len() / 2];
    let at = rot_entry(root.path(), &done, &hit);

    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = chain(&r);
    assert!(c.damage().is_empty(), "an open reads no page's entries: {:?}", c.damage());
    let far = c.chunks_in(id(&volts()), 0..1).expect("range");
    assert_eq!(blocks(&far), blocks(&all[..1]), "a page away from the damage reads");
    assert!(c.damage().is_empty(), "{:?}", c.damage());
    let near = c.chunks_in(id(&volts()), hit.first_item..end(&hit)).expect("range");
    assert!(near.is_empty(), "the bad page's chunks are not listed: {near:?}");
    let damage = c.damage();
    assert_eq!(damage.len(), 1, "{damage:?}");
    let d = &damage[0];
    assert!(d.offset <= at as u64 && (at as u64) < d.offset + d.len, "the page's bytes: {d:?} at {at}");
    let listed = c.chunks(id(&volts())).expect("chunks");
    assert!(
        listed.len() < all.len() && !listed.iter().any(|k| k.first_item == hit.first_item),
        "the whole list lacks the page"
    );
    assert_eq!(c.damage().len(), 1, "found once: {:?}", c.damage());
}

/// Verify, summaries, residency and explain of a paged series read by its directory over the pages give what they
/// give to a reader that read the whole list first, a chunk rotted in the middle in each: verify checks the chunks of
/// its range and finds that one, the summaries stop at it from then on. Fails with a group of pages counted, joined or
/// opened other than the whole list lists its chunks.
#[test]
fn a_paged_directory_reads_as_the_whole_list() {
    // a root each: readers of one root share its verdicts
    let roots = [tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch")];
    let mut readers = Vec::new();
    let mut all = Vec::new();
    for root in &roots {
        let done = write(root.path());
        all = chain(&open(root.path(), &done, ReadMode::Prefix)).chunks(id(&volts())).expect("chunks").to_vec();
        let rot = all[45];
        let path = common::stream_path(root.path(), done.id, id(&volts()));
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

/// Samples of a range read the pages that hold its chunks, not the whole list, and are those a read of the whole track
/// gives there. Fails with a samples read that lists every chunk first.
#[test]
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

/// A reader refreshed while the writer goes on keeps its series list paged: each piece a walk read to its tail and
/// each closed piece found is paged as a fresh open pages it, and its reads of a range read only their pages. Its
/// samples, verify and summaries are those of a fresh open. Fails with a refresh that holds the lists whole.
#[test]
fn a_refreshed_reader_keeps_its_list_paged() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.sync = ww_tape::SyncPolicy::None;
    o.chunk_bytes = 2048;
    o.summary_block_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(8);
    let mut w = common::start(root.path(), 3, o);
    w.chain = eventfull_store::SeriesChain::Own;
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

/// Items of the events track of [write_events].
const EVENTS: u64 = 20_000;

fn ticks() -> ww_tape::TrackDefOwned {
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
        EventsChain::Own => &r.streams[&id(&ticks())],
        EventsChain::Shared => &r.events,
    }
}

/// An open of an events track's chain, in the project file or a stream file of its own, reads no page of chunk
/// entries; its first and last chunks and the chunks of a range read only their pages and are those the whole list
/// gives, and the whole list and the items are those a salvage, which walks every block, reads. Fails with an open
/// that lists the events track's entries.
#[test]
fn an_events_open_reads_no_chunk_entries() {
    for chain in [EventsChain::Shared, EventsChain::Own] {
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

/// A page of an events track's entries that doesn't read is damage of a read that reaches its chunks, found then; the
/// other pages' chunks read on, and a salvage, which walks the blocks, reads the items. Fails with an events page read
/// without its check, or an open or a read that reads every page.
#[test]
fn an_events_bad_page_is_damage_where_a_read_reaches_it() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write_events(root.path(), EventsChain::Own);
    let all = events_chain(&open(root.path(), &done, ReadMode::Prefix), EventsChain::Own)
        .chunks(id(&ticks()))
        .expect("chunks")
        .to_vec();
    let hit = all[all.len() / 2];
    rot_entry_in(&common::stream_path(root.path(), done.id, id(&ticks())), &hit);

    let r = open(root.path(), &done, ReadMode::Prefix);
    let c = events_chain(&r, EventsChain::Own);
    let reads = c.event_reads(id(&ticks())).expect("the last page reads");
    assert!(c.damage().is_empty(), "an open reads no page's entries: {:?}", c.damage());
    assert!(reads.get(0).expect("a page away from the damage").is_some(), "the first item");
    assert!(matches!(reads.get(hit.first_item), Err(StoreError::Damaged(_))), "the bad page's chunk");
    assert_eq!(c.damage().len(), 1, "found: {:?}", c.damage());
    assert!(reads.get(EVENTS - 1).expect("the last page").is_some(), "the last item");
    let walked = open(root.path(), &done, ReadMode::Salvage);
    let salvage = events_chain(&walked, EventsChain::Own).event_reads(id(&ticks())).expect("reads");
    assert!(salvage.get(hit.first_item).expect("salvaged").is_some(), "a salvage reads the items");
}

/// Reads of an events track kept across frames allocate nothing once warm: lookups by item and by tick, counts and
/// summaries, over the paged directory and its leaf nodes; an item's payload is the caller's, so no `get`. Fails with a lookup that lists a group of pages anew.
#[test]
fn warm_events_reads_allocate_nothing() {
    for chain in [EventsChain::Shared, EventsChain::Own] {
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
