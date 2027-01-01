use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use super::*;
use crate::CloseAs;
use crate::project::unit_projects::Alone;
use crate::read::ChunkRef;
use crate::read::directory::{Directory, Verdict};
use crate::{ChainReader, PieceBytes, PieceFiles, ReadMode, RunOptions, TrackOwner};

/// The project file under `root`.
pub(super) fn project_file(root: &std::path::Path) -> std::path::PathBuf {
    root.join("p.wwt")
}

/// The owner of the tracks of the run of `rec` in its project file.
fn owner_of(rec: &RunRecordOwned) -> TrackOwner {
    TrackOwner::Of(crate::run_id(rec, 0).expect("an id").to_tape())
}

/// The tracks of the run of [record] in `sources`, the pieces of its project file.
pub(super) fn from_bytes(sources: Vec<Vec<u8>>, mode: ReadMode) -> Result<ChainReader<PieceBytes>, crate::StoreError> {
    ChainReader::open_as(PieceBytes::from(sources), mode, owner_of(&record()))
}

/// The tracks of the run of [record] in the project file under `root`.
pub(super) fn open_run(root: &std::path::Path, mode: ReadMode) -> ChainReader<PieceFiles> {
    let files = PieceFiles::new(vec![project_file(root)], crate::sources::default_open_files());
    ChainReader::open_as(files, mode, owner_of(&record())).expect("open")
}

/// The record of the tests' runs.
pub(super) fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "t".into(),
            version: FullVersionOwned::new("x".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

pub(super) fn def() -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(1)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "rx".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Instants, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The flags of item `i` of [run_with]'s track.
fn flag_of(i: i64) -> u32 {
    if i % 97 == 0 { 1 << (i % 5) } else { 0 }
}

/// The ordinals of the leaf blocks (2048 items, aligned) holding the ends of `range`, and those between.
fn leaf_blocks(range: &Range<u64>) -> Range<u64> {
    range.start / LEAF_ITEMS * LEAF_ITEMS..range.end.div_ceil(LEAF_ITEMS) * LEAF_ITEMS
}

/// Whether `fine` cuts the items of `coarse` finer: the same items, each segment of `fine` inside one of `coarse`,
/// and each segment of `coarse` the counts and flags of those of `fine` inside it.
fn refines(fine: &[crate::Segment], coarse: &[crate::Segment]) -> bool {
    let items = |s: &[crate::Segment]| s.iter().map(crate::Segment::count).sum::<u64>();
    items(fine) == items(coarse)
        && coarse.iter().all(|c| {
            let o = c.ordinals();
            let inside: Vec<_> = fine.iter().filter(|f| o.start <= f.ordinals().start && f.ordinals().end <= o.end).collect();
            inside.iter().map(|f| f.count()).sum::<u64>() == c.count()
                && inside.iter().try_fold(0, |a, f| f.flags().map(|x| a | x)) == c.flags()
                && inside.first().map(|f| f.start()) == Some(c.start())
                && inside.iter().map(|f| f.end()).max() == Some(c.end())
        })
}

/// The summary of items `range` of [run_with]'s track, item by item.
fn naive_node(range: Range<u64>) -> EventSummary {
    let item = |i: u64| EventNode::item(i.cast_signed() * 10, i.cast_signed() * 10, flag_of(i.cast_signed()));
    let mut n = item(range.start);
    for i in range.start + 1..range.end {
        n.merge(&item(i));
    }
    n.into()
}

/// A closed run of one track: 2 chunks of 100 items, starts 0, 10, ...
fn run(root: &std::path::Path) -> ChainReader<PieceFiles> {
    run_with(root, 100, 200)
}

/// A closed run of one track: `items` items in chunks of `chunk_items`, starts 0, 10, ...
pub(super) fn run_with(root: &std::path::Path, chunk_items: u32, items: i64) -> ChainReader<PieceFiles> {
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk_items;
    o.window = 0;
    let mut w = Alone::begin(root, &record(), o);
    let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(&def()).expect("track");
    for i in 0..items {
        ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
    }
    drop(ev);
    w.close(CloseAs::Closed);
    open_run(root, ReadMode::Prefix)
}

/// Verdicts of `track` in a table of their own: a directory changed by a test says nothing to the reader's.
fn own_verdicts(track: TrackId) -> Arc<crate::verdicts::TrackVerdicts> {
    crate::verdicts::VerdictTable::new().track(eventfull_core::RunId { record: [0; 16], nonce: 0 }, track)
}

/// A chain's reads taken apart: its chunks as a whole directory lists them, their leaf nodes, each chunk fetched by
/// its index in the list.
struct Parts<'a> {
    track: TrackId,
    entries: Vec<Entry>,
    nodes: Vec<LeafNode>,
    fetch: Fetch<'a, usize>,
    open: OpenItems,
    salvage: bool,
}

impl<'a> Parts<'a> {
    /// The reads of track `track` of `r` taken apart.
    fn of<P: crate::sources::PieceSources + Sync>(r: &'a ChainReader<P>, track: TrackId) -> Self {
        let reads = r.event_reads(track).expect("reads");
        let (refs, entries): (Vec<ChunkRef>, Vec<Entry>) = reads.dir.listed().into_iter().unzip();
        let nodes = reads.dir.nodes().to_vec();
        let EventReads { track, dir, open, open_first, open_suspect, salvage, .. } = reads;
        let EventDir::Paged(p) = dir else {
            panic!("a chain's reads are paged")
        };
        let own = p.access.fetch;
        let fetch: Fetch<'a, usize> = Box::new(move |i, copy, keep| own(*refs.get(i).expect("a chunk listed"), copy, keep));
        let open = OpenItems {
            chunk: Arc::new(open.chunk().clone()),
            first: open_first,
            suspect: open_suspect,
        };
        Self { track, entries, nodes, fetch, open, salvage }
    }

    /// The reads of the test's track of `r` taken apart.
    fn of_def<P: crate::sources::PieceSources + Sync>(r: &'a ChainReader<P>) -> Self {
        Self::of(r, crate::describe::track_def_id(&def()))
    }
}

/// The reads over `dir`, its chunks fetched by `fetch`, in mode `salvage`.
fn whole(track: TrackId, dir: Directory, fetch: Fetch<'_, usize>, open: OpenItems, salvage: bool) -> Result<EventReads<'_>, StoreError> {
    dir.checked(track)?;
    EventReads::new(track, EventDir::Whole { dir: Arc::new(dir), access: Access::new(fetch) }, open, salvage)
}

/// The reads of `r`'s track with its directory changed by `change`, without leaf nodes.
fn changed(r: &ChainReader<PieceFiles>, change: impl FnOnce(&mut Vec<Entry>)) -> Result<EventReads<'_>, StoreError> {
    let Parts { track, mut entries, fetch, open, salvage, .. } = Parts::of_def(r);
    change(&mut entries);
    // no nodes: every query reads the chunks, whose damage these tests look at
    whole(track, Directory::build(own_verdicts(track), entries), fetch, open, salvage)
}

/// Every query that reaches chunk 0 gives its damage; none hangs, ends early or says None.
fn assert_chunk_0_damaged(reads: &EventReads<'_>) {
    let at = reads.dir.at(0).damage();
    let damaged = |e: StoreError| matches!(e, StoreError::Damaged(d) if d == at);
    assert!(damaged(reads.get(20).expect_err("get")));
    assert!(damaged(reads.times(20).expect_err("times")));
    assert!(damaged(reads.start(20).expect_err("start")));
    assert!(damaged(reads.node(10..40).expect_err("node")));
    assert!(damaged(reads.node(0..reads.end_ordinal()).expect_err("node of all")));
    let walk: Vec<_> = reads.iter_times(0..reads.end_ordinal()).collect();
    assert!(matches!(walk.as_slice(), [Err(StoreError::Damaged(d))] if *d == at), "{walk:?}");
}

#[test]
fn an_entry_counting_more_items_than_its_chunk_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let reads = changed(&r, |dir| {
        dir[0].count = 150;
        dir[1].first_item = 150;
    })
    .expect("reads");
    assert_chunk_0_damaged(&reads);
    // the next chunk's entry, renumbered, no longer matches its head either
    let at = reads.dir.at(1).damage();
    assert!(matches!(reads.times(150), Err(StoreError::Damaged(d)) if d == at));
}

#[test]
fn an_entry_counting_fewer_items_than_its_chunk_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let reads = changed(&r, |dir| {
        dir[0].count = 50;
        dir[0].last_tick = 490;
        dir[1].first_item = 50;
    })
    .expect("reads");
    assert_chunk_0_damaged(&reads);
    assert!(matches!(reads.lower_bound(300), Err(StoreError::Damaged(_))));
}

#[test]
fn an_entry_with_other_ticks_or_another_first_item_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].last_tick = 980).expect("reads"));
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].first_tick = -10).expect("reads"));
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].latest_end = 2000).expect("reads"));
}

#[test]
fn an_entry_past_u64_or_with_ticks_backwards_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let at = r.chunks(crate::describe::track_def_id(&def())).unwrap()[1];
    let e = changed(&r, |dir| dir[1].first_item = u64::MAX - 5).expect_err("past u64");
    assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
    let e = changed(&r, |dir| dir[1].last_tick = dir[1].first_tick - 1).expect_err("backwards");
    assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
}

/// The segments of `range` at `window`.
fn cut(reads: &EventReads<'_>, range: TickSpan, window: u64) -> Result<Vec<crate::Segment>, StoreError> {
    reads.segments(range, window)?.collect()
}

/// Chunks not checked by any read.
fn unchecked(reads: &EventReads<'_>) -> Vec<usize> {
    (0..reads.dir.len()).filter(|ci| reads.dir.verdict(*ci) == Verdict::Unverified).collect()
}

/// Without leaf nodes, as when the item tree does not read, an overview zoomed out gives each chunk from its directory
/// entry, flags unknown and unread, reading nothing; zoomed in it reads the range's chunks alone and cuts their items
/// as a strict read would, the end cut finer where the strict read takes a chunk outside the range.
#[test]
fn without_leaf_nodes_an_overview_gives_chunk_entries() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 6000);
    let overview = changed(&r, |_| {}).expect("reads");
    let all = cut(&overview, TickSpan::new(Tick(0), Tick(60_000)).expect("a span"), 1_000_000).expect("segments");
    assert_eq!(overview.parses(), 0, "zoomed out: nothing read");
    let entries: Vec<_> = all
        .iter()
        .map(|s| match *s {
            crate::Segment::Entries { first, past, count, start, end, unread, .. } => (first..past, count, start, end, unread),
            other => panic!("{other:?}: a chunk's entry"),
        })
        .collect();
    let want: Vec<_> = (0..6u64)
        .map(|c| (c * 1000..(c + 1) * 1000, 1000, c.cast_signed() * 10_000, c.cast_signed() * 10_000 + 9990, 1))
        .collect();
    assert_eq!(entries, want);
    assert!(all.iter().all(|s| s.flags().is_none()), "flags unknown");
    let part = cut(&overview, TickSpan::new(Tick(41_000), Tick(42_000)).expect("a span"), 1_000_000).expect("segments");
    assert_eq!(
        part.iter().map(|s| s.ordinals()).collect::<Vec<_>>(),
        vec![4000..5000],
        "the chunk holding the range"
    );
    assert_eq!(overview.parses(), 0, "zoomed out: nothing read");
    // zoomed in: chunk 4 alone is read
    let span = TickSpan::new(Tick(41_000), Tick(42_000)).expect("a span");
    let fine = cut(&overview, span, 2000).expect("segments");
    assert_eq!(unchecked(&overview), vec![0, 1, 2, 3, 5], "chunk 4 alone read");
    assert_eq!(fine.iter().map(crate::Segment::count).sum::<u64>(), 100, "{fine:?}");
    let strict = changed(&r, |_| {}).expect("reads").with_checks(ChunkChecks::Strict);
    assert!(refines(&fine, &cut(&strict, span, 2000).expect("segments")), "{fine:?}");
}

/// Without leaf nodes, a chunk entry a read found damaged fails an overview only when the chunk holds items of the
/// range: damage before or after the range gives its neighbours' entries, zoomed out and zoomed in.
#[test]
fn without_leaf_nodes_only_damage_in_the_range_fails_an_overview() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 6000);
    let Parts { track, entries, fetch: own, open, salvage, .. } = Parts::of_def(&r);
    let fetch: Fetch<'_, usize> = Box::new(move |i, copy, keep| match i {
        3 | 5 => hurt(own(i, copy, keep)),
        _ => own(i, copy, keep),
    });
    let reads = whole(track, Directory::build(own_verdicts(track), entries), fetch, open, salvage).expect("reads");
    for ci in [3u64, 5] {
        assert!(matches!(reads.get(ci * 1000 + 7), Err(StoreError::Damaged(_))), "chunk {ci} found damaged");
    }
    // items 4100 to 4199, in chunk 4 alone
    let span = TickSpan::new(Tick(41_000), Tick(42_000)).expect("a span");
    let out = cut(&reads, span, 1_000_000).expect("zoomed out: damage outside the range");
    assert_eq!(out.iter().map(crate::Segment::ordinals).collect::<Vec<_>>(), vec![4000..5000]);
    let fine = cut(&reads, span, 2000).expect("zoomed in: damage outside the range");
    assert_eq!(fine.iter().map(crate::Segment::count).sum::<u64>(), 100, "{fine:?}");
    let over = TickSpan::new(Tick(39_000), Tick(42_000)).expect("a span");
    assert!(
        matches!(cut(&reads, over, 1_000_000), Err(StoreError::Damaged(_))),
        "chunk 3 holds items of the range"
    );
}

/// Zoomed in, an overview reads the chunks holding the range's items and no other: named by the fetch.
#[test]
fn zoomed_in_an_overview_reads_only_the_ranges_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 300, 6000);
    let fetched = crate::sync::Mutex::new(crate::marks::Marks::On.lock("test"), std::collections::BTreeSet::new());
    let reads = fetched_by(&r, |i, copy, own| {
        fetched.held("no panic holds it").insert(i);
        own(i, copy)
    });
    // items 2500 to 2599: chunk 8 holds them (2400 to 2699)
    let span = TickSpan::new(Tick(25_000), Tick(26_000)).expect("a span");
    let got = cut(&reads, span, 50).expect("segments");
    assert_eq!(got.iter().map(crate::Segment::count).sum::<u64>(), 100);
    assert_eq!(fetched.held("no panic holds it").iter().copied().collect::<Vec<_>>(), vec![8]);
    // the strict read takes the leaf block's other chunks; inside the range's leaf blocks both agree
    let strict = r
        .event_reads(crate::describe::track_def_id(&def()))
        .expect("reads")
        .with_checks(ChunkChecks::Strict);
    assert!(refines(&got, &cut(&strict, span, 50).expect("segments")), "{got:?}");
}

/// A chunk found damaged outside the range, under an overview's whole end block, cuts that block finer and fails
/// nothing: the range's count and segments answer at any zoom (probe D1 of the review).
#[test]
fn a_damaged_chunk_past_the_range_fails_no_overview() {
    let root = tempfile::tempdir().expect("scratch");
    let clean = run_with(root.path(), 256, 20_000);
    let id = crate::describe::track_def_id(&def());
    let c = clean.chunks(id).unwrap()[21];
    let mut bytes = std::fs::read(project_file(root.path())).expect("the project file");
    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
    let r = from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads");
    assert!(matches!(reads.get(c.first_item + 3), Err(StoreError::Damaged(_))), "chunk 21 found damaged");
    // items 1000 to 4999; the end block from 4096 reaches past chunk 21 (5376 to 5631)
    let span = TickSpan::new(Tick(10_000), Tick(50_000)).expect("a span");
    assert_eq!(reads.count(span).expect("count").items, 4000);
    for window in [100, 100_000] {
        let got = cut(&reads, span, window).expect("no damage in the range");
        let past = got.iter().map(|s| s.ordinals().end).max().expect("segments");
        assert!(past <= c.first_item, "window {window}: {got:?} reaches the damaged chunk");
        assert!((1000..5000).all(|o| got.iter().any(|s| s.ordinals().contains(&o))), "window {window}: every item");
    }
}

/// A block of a leaf block or more holding one item is a segment before any chunk is judged. Zoomed out, an overview
/// gives a block over a chunk a salvage took from its summary, but one over a chunk known damaged, here one the
/// salvage takes nothing from, through [EventReads::node]: the track's last item alone in its leaf block, which a
/// leaf node covers alone, fails the overview of its range.
#[test]
fn a_lone_item_of_a_chunk_known_damaged_fails_the_overview() {
    let root = tempfile::tempdir().expect("scratch");
    drop(run_with(root.path(), 700, 4097));
    let r = open_run(root.path(), ReadMode::Salvage);
    let Parts { track, mut entries, nodes, fetch, open, salvage } = Parts::of_def(&r);
    // the last chunk, items 3500 to 4096: its entry says another latest end than its head
    entries.last_mut().expect("chunks").latest_end += 1;
    let dir = Directory::build(own_verdicts(track), entries).with_nodes(|| nodes);
    let reads = whole(track, dir, fetch, open, salvage).expect("reads").with_checks(ChunkChecks::Overview);
    assert!(reads.taken(4096..4097).expect("summary").is_some(), "a leaf node covers item 4096 alone");
    assert!(matches!(reads.get(4000), Err(StoreError::Damaged(_))), "the last chunk found damaged");
    let lone = TickSpan::new(Tick(40_960), Tick(40_970)).expect("a span");
    assert!(
        matches!(cut(&reads, lone, 1 << 20), Err(StoreError::Damaged(_))),
        "{:?}",
        cut(&reads, lone, 1 << 20)
    );
    // the items before the chunk still answer
    let before = TickSpan::new(Tick(0), Tick(34_000)).expect("a span");
    let count: u64 = cut(&reads, before, 1 << 20).expect("no damage in the range").iter().map(|s| s.count()).sum();
    assert!(count >= 3400, "{count} items");
}

/// The reads of `r`'s track, each chunk fetched by `fetch` (chunk, copy asked for, the reader's own fetch), its
/// verdicts in a table of their own.
fn fetched_by<'r>(
    r: &'r ChainReader<PieceFiles>,
    fetch: impl Fn(usize, Copy, &dyn Fn(usize, Copy) -> Result<Fetched, StoreError>) -> Result<Fetched, StoreError> + Send + Sync + 'r,
) -> EventReads<'r> {
    fetched_with(r, true, fetch)
}

/// [fetched_by], the directory without the track's leaf nodes unless `nodes`.
pub(super) fn fetched_with<'r>(
    r: &'r ChainReader<PieceFiles>,
    nodes: bool,
    fetch: impl Fn(usize, Copy, &dyn Fn(usize, Copy) -> Result<Fetched, StoreError>) -> Result<Fetched, StoreError> + Send + Sync + 'r,
) -> EventReads<'r> {
    let Parts { track, entries, nodes: leaves, fetch: own, open, salvage } = Parts::of_def(r);
    let fetch: Fetch<'_, usize> = Box::new(move |i, copy, keep| fetch(i, copy, &|i, c| own(i, c, keep)));
    let dir = Directory::build(own_verdicts(track), entries);
    let dir = if nodes { dir.with_nodes(|| leaves) } else { dir };
    whole(track, dir, fetch, open, salvage).expect("reads")
}

/// Chunk `i`'s bytes with one bit of its payload flipped.
#[expect(clippy::unnecessary_wraps, reason = "stands in for a fetch, which returns a Result")]
fn hurt(f: Result<Fetched, StoreError>) -> Result<Fetched, StoreError> {
    let b = match f {
        Ok(Fetched::Bytes(b)) => b,
        // a chunk the file holds once has no second place
        Ok(Fetched::Bad) => return Ok(Fetched::Bad),
        _ => panic!("a chain read gives bytes"),
    };
    let mut b = b.to_vec();
    let at = b.len() - 8;
    b[at] ^= 0x20;
    Ok(Fetched::Bytes(Arc::from(b)))
}

/// A copy that fails its check is let go and the chunk read once more: a failure the second read doesn't find is
/// no damage, and neither is a read that could not be made (CORE-79).
#[test]
fn a_transient_failure_is_never_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    // bytes hurt in flight, once
    let calls = AtomicUsize::new(0);
    let reads = fetched_by(&r, |i, copy, own| {
        if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            hurt(own(i, copy))
        } else {
            own(i, copy)
        }
    });
    assert_eq!(reads.start(5).expect("start"), Some(50));
    assert_eq!(reads.dir.verdict(0), Verdict::Intact);
    // a cached copy that is another chunk's: dropped, and the chunk's own bytes read
    let other = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    let wrong = other.chunk(1).expect("chunk 1").0.clone();
    let reads = fetched_by(&r, move |i, copy, own| match copy {
        Copy::Any => Ok(Fetched::Parsed(Arc::clone(&wrong))),
        Copy::Fresh | Copy::Backing => own(i, copy),
        Copy::Other | Copy::OtherToo => Ok(Fetched::Bad),
    });
    assert_eq!(reads.start(5).expect("start"), Some(50));
    assert_eq!(reads.dir.verdict(0), Verdict::Intact);
    // a read that could not be made
    let calls = AtomicUsize::new(0);
    let reads = fetched_by(&r, |i, copy, own| {
        if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            Err(StoreError::Read(Box::new(std::io::Error::other("unplugged"))))
        } else {
            own(i, copy)
        }
    });
    assert!(matches!(reads.start(5), Err(StoreError::Read(_))));
    assert_eq!(reads.dir.verdict(0), Verdict::Unverified, "no verdict from a read not made");
    assert_eq!(reads.start(5).expect("start"), Some(50));
    assert_eq!(reads.dir.verdict(0), Verdict::Intact);
}

/// A chunk found bad stays bad when its bytes later read: its damage comes without a fetch, also to a
/// query whose chunk the reads kept parsed before another read found it damaged (CORE-79).
#[test]
fn a_damaged_chunk_stays_damaged() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let healed = std::sync::atomic::AtomicBool::new(false);
    let fetches = AtomicUsize::new(0);
    let reads = fetched_by(&r, |i, copy, own| {
        // a chunk the file holds once is not read for its second place
        fetches.fetch_add(usize::from(!matches!(copy, Copy::Other | Copy::OtherToo)), Ordering::Relaxed);
        if i == 0 && !healed.load(Ordering::Relaxed) {
            hurt(own(i, copy))
        } else {
            own(i, copy)
        }
    });
    assert!(matches!(reads.start(5), Err(StoreError::Damaged(_))));
    assert_eq!(fetches.load(Ordering::Relaxed), 2, "read once more before it is found bad");
    assert_eq!(reads.dir.verdict(0), Verdict::Failed, "a read that doesn't salvage finds it failed");
    healed.store(true, Ordering::Relaxed);
    assert!(matches!(reads.start(5), Err(StoreError::Damaged(_))));
    assert!(matches!(reads.verify(0..200), Ok(Verified { checked: 1, ref damaged }) if damaged.len() == 1));
    assert_eq!(fetches.load(Ordering::Relaxed), 3, "chunk 1 checked by verify, chunk 0 not fetched again");
    // chunk 1 kept, then found damaged by another reader of the same verdicts
    assert_eq!(reads.start(150).expect("start"), Some(1500));
    reads.dir.record(1, Verdict::Damaged);
    assert!(matches!(reads.start(150), Err(StoreError::Damaged(_))), "damage wins over a chunk kept");
}

/// Probe P1 of the review: a chunk whose block fails its check reads alike in either order of a Prefix and a
/// salvaging read on one table: damage to the Prefix read, the salvage's items to the salvaging one, whose node
/// reads the chunk, and the table's verdict salvaged (CORE-79).
#[test]
fn prefix_and_salvage_reads_agree_in_either_order() {
    let id = crate::describe::track_def_id(&def());
    let mut bytes = damage_rule::PIECE.clone();
    let c = from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id).unwrap()[3];
    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
    let hit = c.first_item;
    let run = eventfull_core::RunId { record: [9; 16], nonce: 0 };
    for prefix_first in [true, false] {
        let table = crate::verdicts::VerdictTable::new();
        let open = |mode| from_bytes(vec![bytes.clone()], mode).expect("open").with_verdicts(Arc::clone(&table), run, 0);
        let (p, s) = (open(ReadMode::Prefix), open(ReadMode::Salvage));
        let (pr, sr) = (p.event_reads(id).expect("reads"), s.event_reads(id).expect("reads"));
        let prefix = |pr: &EventReads<'_>| {
            assert!(matches!(pr.get(hit + 5), Err(StoreError::Damaged(_))), "prefix first: {prefix_first}");
            assert!(matches!(pr.node(0..4096), Err(StoreError::Damaged(_))), "prefix first: {prefix_first}");
        };
        if prefix_first {
            prefix(&pr);
        }
        sr.get(hit + 5).expect("salvaged").expect("an item");
        assert!(sr.node(0..4096).expect("the salvaging read reads it").is_some());
        assert!(sr.iter_items(hit..hit + 3).all(|i| i.is_ok()));
        prefix(&pr);
        let v = table.run(run);
        assert!(v.iter().any(|v| v.first_item == hit && v.verdict == Verdict::Salvaged), "{v:?}");
    }
}

/// A summary over a chunk a read found bad takes its items as the salvage gives them, not the writer's leaf nodes or
/// the blocks merged from them: nodes here that say other flags than the items are left out once the chunk is found
/// bad, at the leaf level and in the whole blocks above it.
#[test]
fn a_whole_block_over_a_salvaged_chunk_takes_its_items() {
    let id = crate::describe::track_def_id(&def());
    let mut bytes = damage_rule::PIECE.clone();
    let c = from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id).unwrap()[3];
    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
    let r = from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let Parts { track, entries, nodes, fetch, open, salvage } = Parts::of(&r, id);
    // the nodes over chunk 3 lie: every flag set
    let bad = c.first_item..c.first_item + c.count;
    let nodes: Vec<LeafNode> = nodes
        .into_iter()
        .map(|n| {
            if n.first_item < bad.end && bad.start < n.first_item + n.items {
                LeafNode { summary: EventSummary { flags: u32::MAX, ..n.summary }, ..n }
            } else {
                n
            }
        })
        .collect();
    assert!(
        nodes.iter().all(|n| bad.contains(&n.first_item) == bad.contains(&(n.first_item + n.items - 1))),
        "nodes split at chunk edges"
    );
    let reads = whole(track, Directory::build(own_verdicts(track), entries).with_nodes(|| nodes), fetch, open, salvage).expect("reads");
    assert_eq!(reads.node(0..4096).expect("node").map(|n| n.flags), Some(u32::MAX), "unread: the nodes answer");
    reads.get(c.first_item + 5).expect("salvaged").expect("an item");
    for range in [0..4096, 0..6144, 2048..4096, bad.clone()] {
        let want = reads.iter_times(range.clone()).map(|t| t.expect("times")).fold(0, |f, t| f | t.flags);
        let got = reads.node(range.clone()).expect("node").expect("items");
        assert_eq!(got.flags, want, "{range:?}: the salvaged items, not the nodes over them");
    }
}

/// The reads of one reader share the chunks its cache keeps: a chunk one parsed, another takes as it is, parsing
/// nothing; reads with no cache parse it again.
#[test]
fn reads_of_a_reader_share_the_chunks_it_keeps() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let id = crate::describe::track_def_id(&def());
    let (a, b) = (r.event_reads(id).expect("reads"), r.event_reads(id).expect("reads"));
    let first = a.chunk(0).expect("chunk 0");
    assert_eq!(a.parses(), 1, "parsed once");
    let again = b.chunk(0).expect("chunk 0");
    assert!(Arc::ptr_eq(&first.0, &again.0), "one copy kept");
    assert_eq!(b.parses(), 0, "taken from the cache");
    let none = r.event_reads(id).expect("reads").without_cache();
    none.chunk(0).expect("chunk 0");
    assert_eq!(none.parses(), 1, "no cache: parsed again");
}

/// A copy of a chunk in the directory (damage left two) is passed over; the chunks after it fetch their own bytes.
#[test]
fn a_copy_of_a_chunk_is_passed_over_and_the_next_chunk_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let Parts { track, entries: mut dir, nodes, fetch: own, .. } = Parts::of_def(&r);
    let copy = *dir.first().expect("chunk 0");
    dir.insert(1, copy);
    let dir = Directory::build(own_verdicts(track), dir).with_nodes(|| nodes);
    let fetch: Fetch<'_, usize> = Box::new(move |i, copy, keep| own(i.saturating_sub(1), copy, keep));
    let open = OpenItems {
        chunk: Arc::new(OpenChunk::default()),
        first: 0,
        suspect: Vec::new(),
    };
    let reads = whole(track, dir, fetch, open, false).expect("reads");
    assert_eq!(reads.len(), 200);
    assert_eq!(reads.start(150).expect("start"), Some(1500));
    let starts: Vec<i64> = reads.iter_times(0..200).map(|t| t.expect("times").start).collect();
    assert_eq!(starts, (0..200).map(|i| i * 10).collect::<Vec<i64>>());
}

/// An empty open part numbered anywhere, as the live log can give, beside a lost chunk: the reads hold the
/// chunks' items alone.
#[test]
fn an_empty_open_part_starts_where_the_chunks_end() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    for first in [0, 50, 300] {
        let Parts { track, entries: mut dir, nodes, fetch: own, .. } = Parts::of_def(&r);
        // chunk 0 lost: ordinals 0 to 99 are a gap
        dir.remove(0);
        let dir = Directory::build(own_verdicts(track), dir).with_nodes(|| nodes);
        let fetch: Fetch<'_, usize> = Box::new(move |i, copy, keep| own(i + 1, copy, keep));
        let open = OpenItems {
            chunk: Arc::new(OpenChunk::default()),
            first,
            suspect: Vec::new(),
        };
        let reads = whole(track, dir, fetch, open, false).expect("reads");
        assert_eq!(reads.end_ordinal(), 200, "open part at {first}");
        assert_eq!(reads.first_ordinal(), Some(100), "open part at {first}");
        assert_eq!(reads.last_at_or_before(5).expect("at or before"), None, "open part at {first}");
        assert_eq!(reads.last_at_or_before(i64::MAX).expect("at or before"), Some(199), "open part at {first}");
        assert_eq!(reads.iter_times(0..1000).count(), 100, "open part at {first}");
        assert_eq!(reads.iter_times(0..1000).rev().count(), 100, "open part at {first}");
        let mut n = 0;
        reads
            .scan(0..1000, false, |b| {
                n += b.starts.len();
                core::ops::ControlFlow::Continue(())
            })
            .expect("scan");
        assert_eq!(n, 100, "open part at {first}");
        assert!(reads.dir.nodes().len() == 0, "the tree's node over 0..200 holds a lost chunk's items");
        assert_eq!(reads.node(0..200).expect("node"), Some(naive_node(100..200)), "open part at {first}");
    }
}

/// Taking a few items decodes a few: batches start at ITEMS_BATCH_FIRST and double up to ITEMS_BATCH (CORE-79).
#[test]
fn a_short_walk_decodes_a_short_batch() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 4096, 4096);
    let reads = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    let mut it = reads.items_iter(0..4096);
    let first: Vec<u64> = it.by_ref().take(5).map(|i| i.expect("an item").ordinal).collect();
    assert_eq!(first, vec![0, 1, 2, 3, 4]);
    assert_eq!(it.front, ITEMS_BATCH_FIRST, "one batch of {ITEMS_BATCH_FIRST} decoded");
    let back = it.next_back().expect("an item").expect("an item");
    assert_eq!((back.ordinal, it.back), (4095, 4096 - ITEMS_BATCH_FIRST));
    let rest = it.by_ref().count() as u64;
    assert_eq!(rest, 4096 - 5 - 1);
}

/// With no cache, a walk takes each chunk once, not once per item or per group (CORE-79).
#[test]
fn a_walk_past_the_budget_parses_each_chunk_once() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 3000);
    let id = crate::describe::track_def_id(&def());
    let reads = || r.event_reads(id).expect("reads").without_cache();
    let want: Vec<(i64, u8)> = (0..3000).map(|i| (i * 10, i as u8)).collect();
    let walk = reads();
    let got: Vec<(i64, u8)> = walk.iter_items(0..3000).map(|i| i.expect("an item")).map(|i| (i.start, i.payload[0])).collect();
    assert_eq!(got, want);
    assert_eq!(walk.parses(), 3, "items forward");
    let walk = reads();
    let mut got: Vec<(i64, u8)> = walk
        .iter_items(0..3000)
        .rev()
        .map(|i| i.expect("an item"))
        .map(|i| (i.start, i.payload[0]))
        .collect();
    got.reverse();
    assert_eq!(got, want);
    assert_eq!(walk.parses(), 3, "items back");
    let walk = reads();
    assert_eq!(walk.iter_times(0..3000).count(), 3000);
    assert_eq!(walk.parses(), 3, "times forward");
    let walk = reads();
    assert_eq!(walk.iter_times(0..3000).rev().count(), 3000);
    assert_eq!(walk.parses(), 3, "times back");
    let walk = reads();
    let mut n = 0;
    walk.scan(0..3000, false, |b| {
        n += b.starts.len();
        core::ops::ControlFlow::Continue(())
    })
    .expect("scan");
    assert_eq!((n, walk.parses()), (3000, 3), "scan");
    // both ends at once meet in the middle, each item once
    let walk = reads();
    let mut it = walk.iter_items(500..2600);
    let (mut front, mut back) = (Vec::new(), Vec::new());
    loop {
        match (it.next(), it.next_back()) {
            (None, None) => break,
            (f, b) => {
                front.extend(f.map(|i| i.expect("an item").ordinal));
                back.extend(b.map(|i| i.expect("an item").ordinal));
            }
        }
    }
    back.reverse();
    front.extend(back);
    assert_eq!(front, (500..2600).collect::<Vec<u64>>());
}

/// Reads over the same chunks share one directory: a snapshot's reads until a chunk is sealed, a reader's reads
/// always (CORE-79).
#[test]
fn reads_over_the_same_chunks_share_one_directory() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let id = crate::describe::track_def_id(&def());
    let (a, b) = (r.event_reads(id).expect("reads"), r.event_reads(id).expect("reads"));
    assert!(a.directory().same(b.directory()), "a reader's reads");

    let live_root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 100;
    o.window = 0;
    let rec = r.described().run.clone().expect("a run record");
    let mut w = Alone::begin(live_root.path(), &rec, o);
    let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(&def()).expect("track");
    let live = w.live();
    let cache = crate::ChunkCache::new(1 << 20, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
    for i in 0..250i64 {
        ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let snap = |live: &crate::LiveRun| live.snapshot().tracks.get(&id).expect("the track").clone();
    let (s1, s2) = (snap(&live), snap(&live));
    let (a, b) = (s1.reads(Arc::clone(&cache)).expect("reads"), s2.reads(Arc::clone(&cache)).expect("reads"));
    assert!(a.directory().same(b.directory()), "snapshots with the same sealed chunks");
    assert_eq!(a.start(150).expect("start"), Some(1500));
    for i in 250..300i64 {
        ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let c = snap(&live).reads(Arc::clone(&cache)).expect("reads");
    assert!(!a.directory().same(c.directory()), "a chunk sealed since");
    assert_eq!(c.directory().len(), 3);
    drop(ev);
    w.close(CloseAs::Closed);
}

/// A node takes the stretches the directory's level-0 nodes cover whole from them, reading a chunk only for items
/// outside such nodes: from a chain, the item tree's nodes straddle chunks of 3000 items, unread chunks are
/// counted, or checked first with strict checks (CORE-79).
#[test]
fn a_node_reads_chunks_only_outside_whole_leaf_nodes() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 3000, 4 * 2048);
    let id = crate::describe::track_def_id(&def());
    let reads = r.event_reads(id).expect("reads");
    assert_eq!(reads.dir.nodes().len(), 4, "a level-0 node per 2048 items");
    let n = reads.node(2048..6144).expect("node").expect("items");
    assert_eq!(n, EventSummary { unread: 3, ..naive_node(2048..6144) }, "3 chunks not read, none checked");
    assert_eq!(reads.parses(), 0, "whole nodes only, across a chunk's edge");
    let strict = r.event_reads(id).expect("reads").with_checks(ChunkChecks::Strict);
    assert_eq!(strict.node(2048..6144).expect("node"), Some(naive_node(2048..6144)), "checked first");
    assert_eq!(strict.parses(), 3, "the first strict look checks the chunks it covers, once per reader");
    assert_eq!(reads.node(2048..6144).expect("node"), Some(naive_node(2048..6144)), "checked for every reads");
    assert_eq!(reads.node(100..8000).expect("node"), Some(naive_node(100..8000)));
    assert_eq!(reads.parses(), 2, "the chunks holding 100..2048 and 6144..8000, not the one between");
    assert_eq!([0, 1000, 1025, 3000, 8191, 9000].map(|o| reads.leaf_edge(o)), [0, 0, 2048, 2048, 8192, 9000]);
    for range in [0..1, 2047..2049, 0..8192, 3000..6000, 1..8191, 4095..4097] {
        assert_eq!(r.event_reads(id).expect("reads").node(range.clone()).expect("node"), Some(naive_node(range)));
    }
}

/// From a snapshot, a node takes the writer's nodes, split at each chunk's edges, whole; its chunks are unread
/// until checked like any other (CORE-79).
#[test]
fn a_snapshot_node_reads_chunks_only_outside_whole_leaf_nodes() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 3000, 4 * 2048);
    let id = crate::describe::track_def_id(&def());
    let live_root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 3000;
    o.window = 0;
    let rec = r.described().run.clone().expect("a run record");
    let mut w = Alone::begin(live_root.path(), &rec, o);
    let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(&def()).expect("track");
    for i in 0..9010 {
        ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[]).expect("push");
    }
    let cache = crate::ChunkCache::new(1 << 20, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
    let snap = w.live().snapshot();
    let reads = snap.tracks.get(&id).expect("the track").reads(Arc::clone(&cache)).expect("reads");
    assert_eq!(reads.dir.len(), 3, "chunks of 3000 sealed, 10 items open");
    let unread = |n: u32, r: Range<u64>| Some(EventSummary { unread: n, ..naive_node(r) });
    assert_eq!(reads.node(2048..6144).expect("node"), unread(3, 2048..6144), "a writer's chunks unread too");
    assert_eq!(cache.checks(), 0, "nodes split at the chunks' edges cover it whole");
    assert_eq!(reads.node(100..9005).expect("node"), unread(2, 100..9005), "into the open items, chunk 0 read");
    assert_eq!(cache.checks(), 1, "the first chunk alone: the open items are in memory");
    // chunk 1 is read by 2999..3001, chunk 2 only by 6143..6145: before it, chunk 2 is taken from its nodes
    for (range, n) in [(0..1, 0), (2999..3001, 0), (0..9010, 1), (1..9009, 1), (6143..6145, 0)] {
        assert_eq!(reads.node(range.clone()).expect("node"), unread(n, range));
    }
    drop((reads, snap));
    drop(ev);
    w.close(CloseAs::Closed);
}

/// Count and node read at most the two chunks at the range's ends, never one between, and equal the item-by-item
/// answer: in an overview, and in a strict read once the range is checked. Over a range from one chunk's first
/// item to another's, count reads no chunk (CORE-86).
#[test]
fn count_and_node_read_only_the_end_chunks() {
    const ITEMS: u64 = 20_000;
    for chunk in [256u32, 3000] {
        let root = tempfile::tempdir().expect("scratch");
        let r = run_with(root.path(), chunk, ITEMS.cast_signed());
        let fetched = crate::sync::Mutex::new(crate::marks::Marks::On.lock("test"), std::collections::BTreeSet::new());
        let took = || std::mem::take(&mut *fetched.held("no panic holds it"));
        let reads = |checks| {
            fetched_by(&r, |i, copy, own| {
                fetched.held("no panic holds it").insert(i);
                own(i, copy)
            })
            .with_checks(checks)
        };
        let of = |o: u64| o / u64::from(chunk);
        let mut seed = 0x9e37_79b9_u64;
        let mut ranges: Vec<Range<u64>> = (0..300)
            .map(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let a = (seed >> 33) % ITEMS;
                let b = a + 1 + (seed >> 17) % (ITEMS - a);
                a..b
            })
            .collect();
        ranges.extend([0..ITEMS, 0..1, ITEMS - 1..ITEMS]);
        for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
            for rg in &ranges {
                let ends = [of(rg.start), of(rg.end.min(ITEMS - 1))];
                let span = TickSpan::new(Tick(rg.start.cast_signed() * 10), Tick(rg.end.cast_signed() * 10)).expect("a span");
                let q = reads(checks);
                if checks == ChunkChecks::Strict {
                    q.verify(0..ITEMS).expect("verify");
                    took();
                }
                assert_eq!(q.count(span).expect("count").items, rg.end - rg.start, "{checks:?} count {rg:?}");
                let read = took();
                assert!(
                    read.iter().all(|ci| ends.contains(&(*ci as u64))),
                    "chunk {chunk}, {checks:?} count {rg:?} read {read:?}"
                );
                let q = reads(checks);
                if checks == ChunkChecks::Strict {
                    q.verify(0..ITEMS).expect("verify");
                    took();
                }
                let got = q.node(rg.clone()).expect("node").map(|n| EventSummary { unread: 0, ..n });
                assert_eq!(got, Some(naive_node(rg.clone())), "{checks:?} node {rg:?}");
                let read = took();
                // the stored item tree's leaf nodes span chunks: the parts of the end leaf blocks inside the range
                let lo = rg.start..(rg.start / LEAF_ITEMS + 1) * LEAF_ITEMS;
                let hi = (rg.end - 1) / LEAF_ITEMS * LEAF_ITEMS..rg.end;
                let near = |o: u64| lo.contains(&o) || hi.contains(&o);
                let held = |ci: usize| (ci as u64 * u64::from(chunk)..((ci as u64 + 1) * u64::from(chunk)).min(rg.end)).any(near);
                assert!(read.iter().all(|ci| held(*ci)), "chunk {chunk}, {checks:?} node {rg:?} read {read:?}");
            }
        }
        // from a chunk's first item to another's, or to the last item's end
        let chunks = ITEMS.div_ceil(u64::from(chunk));
        for (a, b) in [(0, 1), (1, chunks), (2, 5), (0, chunks)] {
            let to = (b * u64::from(chunk)).min(ITEMS);
            let from = a * u64::from(chunk);
            let span = TickSpan::new(Tick(from.cast_signed() * 10), Tick(to.cast_signed() * 10)).expect("a span");
            assert_eq!(reads(ChunkChecks::Overview).count(span).expect("count").items, to - from);
            assert_eq!(took(), std::collections::BTreeSet::new(), "chunk {chunk}: count {from}..{to} reads no chunk");
        }
    }
}

/// A chunk at a range's end that does not read fails the count and the node with its damage, typed, its items'
/// ordinals in it, never a smaller count: the chunk's block fails its check, or its head says other than its entry to a salvaging read. One
/// between the ends is counted from its entry in an overview, unread, and checked first in a strict read.
#[test]
fn a_damaged_end_chunk_fails_count_and_node() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 6000);
    // items 1500 to 4499: chunks 1 to 4
    let span = TickSpan::new(Tick(15_000), Tick(45_000)).expect("a span");
    let damaged = |got: Result<_, StoreError>, reads: &EventReads<'_>, ci: usize| {
        let items = crate::Ordinals { first: ci as u64 * 1000, past: ci as u64 * 1000 + 1000 };
        let entry = reads.dir.at(ci).damage();
        matches!(got, Err(StoreError::Damaged(d)) if d == entry && d.ordinals == Some(items))
    };
    for ci in [1, 4] {
        let reads = fetched_by(&r, |i, copy, own| if i == ci { hurt(own(i, copy)) } else { own(i, copy) });
        assert!(damaged(reads.count(span).map(|_| ()), &reads, ci), "count, chunk {ci}");
        let reads = fetched_by(&r, |i, copy, own| if i == ci { hurt(own(i, copy)) } else { own(i, copy) });
        assert!(damaged(reads.node(1500..4500).map(|_| ()), &reads, ci), "node, chunk {ci}");
    }
    let reads = fetched_by(&r, |i, copy, own| if i == 2 { hurt(own(i, copy)) } else { own(i, copy) });
    assert_eq!(reads.count(span).expect("count"), EventCount { items: 3000, unread: 2, ..EventCount::default() });
    let strict = fetched_by(&r, |i, copy, own| if i == 2 { hurt(own(i, copy)) } else { own(i, copy) }).with_checks(ChunkChecks::Strict);
    assert!(damaged(strict.count(span).map(|_| ()), &strict, 2), "strict count");
    // a salvaging read: the last chunk's head says another latest end than its entry, and the salvage takes nothing
    let s = open_run(root.path(), ReadMode::Salvage);
    let Parts { track, mut entries, nodes, fetch, open, salvage } = Parts::of_def(&s);
    entries[4].latest_end += 1;
    let reads = whole(track, Directory::build(own_verdicts(track), entries).with_nodes(|| nodes), fetch, open, salvage).expect("reads");
    assert!(damaged(reads.count(span).map(|_| ()), &reads, 4), "salvage count");
}

/// The reads of `r`'s track with chunks `lost` lost: no entry, the directory's later chunks moved down.
fn with_lost<'r>(r: &'r ChainReader<PieceFiles>, lost: &'static [usize]) -> EventReads<'r> {
    let Parts { track, entries, fetch: own, open, salvage, .. } = Parts::of_def(r);
    let entries = entries.into_iter().enumerate().filter(|(i, _)| !lost.contains(i)).map(|(_, e)| e).collect();
    let given = move |mut i: usize| {
        for l in lost {
            i += usize::from(i >= *l);
        }
        i
    };
    let fetch: Fetch<'_, usize> = Box::new(move |i, copy, keep| own(given(i), copy, keep));
    whole(track, Directory::build(own_verdicts(track), entries), fetch, open, salvage).expect("reads")
}

/// A lost chunk leaves ordinals no chunk holds. Count never gives a smaller number without saying so: the lost
/// ordinals between two held items of the range as a count with their spans, and a lost stretch at an end, whose
/// items may start in the range or outside it, as its span. The items held are what a walk over the range gives.
#[test]
#[expect(clippy::single_range_in_vec_init, reason = "one lost range")]
fn a_lost_chunk_is_never_a_smaller_count() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 6000);
    // chunks 0 and 4 lost: items 0 to 999 and 4000 to 4999
    let reads = with_lost(&r, &[0, 4]);
    let ticks = |a: i64, b: i64| TickSpan::new(Tick(a), Tick(b)).expect("a span");
    let count = |items, lost, spans: &[Range<u64>], ends: &[Range<u64>]| EventCount {
        items,
        unread: 0,
        lost,
        lost_stretches: spans.len() as u64,
        lost_spans: spans.to_vec(),
        lost_at_ends: ends.to_vec(),
        tail_damage: Vec::new(),
        tail_damage_places: 0,
        dropped: None,
        dropped_between: Vec::new(),
    };
    for (span, want) in [
        (ticks(15_000, 45_000), count(2500, 0, &[], &[4000..5000])),
        (ticks(15_000, 55_000), count(3000, 1000, &[4000..5000], &[])),
        (ticks(42_000, 60_000), count(1000, 0, &[], &[4000..5000])),
        (ticks(41_000, 42_000), count(0, 0, &[], &[4000..5000])),
        (ticks(42_000, 42_000), count(0, 0, &[], &[4000..5000])),
        (ticks(0, 15_000), count(500, 0, &[], &[0..1000])),
        (ticks(5_000, 45_000), count(3000, 0, &[], &[0..1000, 4000..5000])),
        (ticks(25_000, 35_000), count(1000, 0, &[], &[])),
    ] {
        assert_eq!(EventCount { unread: 0, ..reads.count(span).expect("count") }, want, "{span:?}");
    }
    // any range: the items held are the walk's, and the true count lies between what is held and lost for certain
    // and that with the ends' stretches
    let mut seed = 0x2545_f491_u64;
    for _ in 0..500 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let a = (seed >> 33) % 6000;
        let b = a + 1 + (seed >> 17) % (6000 - a);
        let span = ticks(a.cast_signed() * 10, b.cast_signed() * 10);
        let c = reads.count(span).expect("count");
        let walk = reads.iter_times(reads.span_ordinals(span).expect("ordinals")).count() as u64;
        assert_eq!(c.items, walk, "{a}..{b}");
        let ends: u64 = c.lost_at_ends.iter().map(|e| e.end - e.start).sum();
        assert!(c.items + c.lost <= b - a && b - a <= c.items + c.lost + ends, "{a}..{b}: {c:?}");
        assert_eq!(c.lost, c.lost_spans.iter().map(|s| s.end - s.start).sum::<u64>());
    }
}

/// More lost stretches than [LOST_SPANS_MAX] in a range: all counted, the first listed.
#[test]
fn lost_spans_are_bounded_and_counted() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 10, 3000);
    // every other chunk lost, from chunk 1: 150 stretches of 10
    static LOST: std::sync::LazyLock<Vec<usize>> = std::sync::LazyLock::new(|| (1..300).step_by(2).collect());
    let reads = with_lost(&r, &LOST);
    let c = reads.count(TickSpan::new(Tick(0), Tick(30_000)).expect("a span")).expect("count");
    assert_eq!((c.items, c.lost, c.lost_stretches), (1500, 1490, 149), "{c:?}");
    assert_eq!(c.lost_spans.len(), LOST_SPANS_MAX);
    assert!(
        c.lost_spans.iter().enumerate().all(|(k, s)| *s == (20 * k as u64 + 10..20 * k as u64 + 20)),
        "{:?}",
        c.lost_spans
    );
    // chunk 299 is lost past the last chunk the directory holds: no reader said so to these reads
    assert!(c.lost_at_ends.is_empty(), "{:?}", c.lost_at_ends);
}

/// The blocks of a clean piece, back to back: offset, kind and length.
fn blocks_of(piece: &[u8]) -> Vec<(u64, ww_tape::BlockKind, u64)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < piece.len() {
        let Ok(b) = ww_tape::Block::read(&piece[at..]) else { break };
        out.push((at as u64, b.kind, b.bytes().len() as u64));
        at += b.bytes().len();
    }
    out
}

/// Damage no block owns after a place: the first [LOST_SPANS_MAX] places listed, all of them counted.
#[test]
fn tail_damage_lists_the_first_places_and_counts_all() {
    let damage: Vec<Damage> = (0..100).map(|k| Damage::new(0, 1000 + k * 10, 5)).collect();
    let attributed = std::collections::BTreeSet::from([(0, 1200)]);
    let (first, places) = crate::read::unowned_after(&damage, &attributed, Some((0, 1100)));
    // after 1100: 1110 to 1990, 89 places, one of them a block's
    assert_eq!(places, 88);
    assert_eq!(first.len(), LOST_SPANS_MAX);
    assert_eq!((first[0].offset, first[8].offset, first[9].offset), (1110, 1190, 1210));
}

/// A track's last chunk lost to a salvaging read leaves no gap the directory sees: the reader names the lost items
/// from what still says where the track ends (its item tree, the piece's index), never from damage it can't tie to
/// a block. Bytes no block owns after the last chunk are said apart: the track may go on there. A healthy track
/// whose other blocks are damaged has lost nothing.
#[test]
#[expect(clippy::single_range_in_vec_init, reason = "one lost range")]
fn a_lost_last_chunk_is_never_a_smaller_count() {
    let root = tempfile::tempdir().expect("scratch");
    drop(run_with(root.path(), 50, 1000));
    let clean = std::fs::read(project_file(root.path())).expect("the project file");
    let id = crate::describe::track_def_id(&def());
    let r = from_bytes(vec![clean.clone()], ReadMode::Salvage).expect("open");
    let last = *r.chunks(id).unwrap().last().expect("chunks");
    let blocks = blocks_of(&clean);
    let of = |kind: ww_tape::BlockKind| blocks.iter().filter(move |(_, k, _)| *k == kind).map(|(o, _, _)| *o);
    assert!(
        of(ww_tape::BlockKind::Summary).count() > 0 && of(ww_tape::BlockKind::Index).count() > 0,
        "a tree and an index"
    );
    let head = |bytes: &mut Vec<u8>, offset: u64| bytes[(offset + 12) as usize] ^= 0x5a;
    // items held, lost at the ends, and how many places of damage no block owns, over items 900 to 979 and 100 to 199
    let tail = |bytes: &[u8]| {
        let r = from_bytes(vec![bytes.to_vec()], ReadMode::Salvage).expect("open");
        let reads = r.event_reads(id).expect("reads");
        let span = |a: i64, b: i64| TickSpan::new(Tick(a), Tick(b)).expect("a span");
        let quiet = reads.count(span(1_000, 2_000)).expect("count");
        assert!(quiet.lost_at_ends.is_empty() && quiet.lost == 0 && quiet.tail_damage.is_empty(), "{quiet:?}");
        let c = reads.count(span(9_000, 9_800)).expect("count");
        (c.items, c.lost_at_ends, c.tail_damage.len())
    };
    assert_eq!(tail(&clean), (80, vec![], 0), "a clean run");
    // the block of the last chunk, items 950 to 999, no longer reads
    let mut hurt = clean.clone();
    head(&mut hurt, last.offset);
    assert_eq!(tail(&hurt), (50, vec![950..1000], 0), "the tree and the index name the lost items");
    for o in of(ww_tape::BlockKind::Summary) {
        head(&mut hurt, o);
    }
    assert_eq!(tail(&hurt), (50, vec![950..1000], 0), "the index alone names them");
    for o in of(ww_tape::BlockKind::Index) {
        head(&mut hurt, o);
    }
    let (items, ends, places) = tail(&hurt);
    assert_eq!((items, ends), (50, vec![]), "nothing names them: not lost items");
    assert!(places > 0, "the damage after the last chunk is said");
    // a healthy track: its tree blocks lost, or a byte of the piece's last block flipped
    let mut tree = clean.clone();
    for o in of(ww_tape::BlockKind::Summary) {
        head(&mut tree, o);
    }
    assert_eq!(tail(&tree), (80, vec![], 0), "its tree blocks, which the index lists");
    let mut end = clean.clone();
    let at = end.len() - 20;
    end[at] ^= 0x10;
    assert_eq!(tail(&end), (80, vec![], 0), "a byte of the last block");
    // the index block after the track's tree fails its check: a walk passes over its bytes, whose head ww_tape gives
    // no read of, so nothing ties them to a block. A range past the track's last item hears of them, as damage that
    // may hide more of the track; never as lost items
    let (ix_at, _, ix_len) = *blocks.iter().rev().find(|(_, k, _)| *k == ww_tape::BlockKind::Index).expect("an index block");
    let mut index = clean.clone();
    index[(ix_at + ix_len / 2) as usize] ^= 0x10;
    let r = from_bytes(vec![index], ReadMode::Salvage).expect("open");
    let c = r
        .event_reads(id)
        .expect("reads")
        .count(TickSpan::new(Tick(9_000), Tick(20_000)).expect("a span"))
        .expect("count");
    assert_eq!((c.items, c.lost, c.lost_at_ends.len(), c.tail_damage_places), (100, 0, 0, 1), "{c:?}");
    assert_eq!(c.tail_damage.first().map(|d| d.offset), Some(ix_at), "{c:?}");
}

/// A window whose chunks exceed what the reads may keep parsed: a cut of blocks between 128 and 2048 items parses
/// the chunks the first frame, which keeps their sums of 128 items apart; every later frame parses none, and cuts
/// the same segments (CORE-91).
#[test]
fn a_cut_of_128_item_blocks_parses_no_chunk_after_the_first_frame() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 200_000);
    // a cache of 64 KiB: about 4 of the window's 200 chunks
    let small = crate::ChunkCache::new(64 << 10, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
    let run_id = r.run;
    let r = r.with_cache(&small, (run_id, 0));
    let id = crate::describe::track_def_id(&def());
    let all = TickSpan::new(Tick(0), Tick(2_000_000)).expect("a span");
    let frame = |window: u64| {
        let reads = r.event_reads(id).expect("reads");
        let got = cut(&reads, all, window).expect("segments");
        (got, reads.parses())
    };
    for window in [1_300, 3_000, 10_000] {
        let (first, parsed) = frame(window);
        assert!(
            first
                .iter()
                .any(|s| matches!(s, crate::Segment::Group { count, .. } if (128..2048).contains(count))),
            "window {window}"
        );
        // each chunk once, and those at the range's ends again for its bounds
        assert!(parsed <= 202, "window {window}: the first frame parses each chunk once: {parsed}");
        for _ in 0..3 {
            let (again, parsed) = frame(window);
            assert_eq!(parsed, 0, "window {window}: a later frame parses no chunk");
            assert_eq!(again, first, "window {window}");
        }
    }
    // a frame whose ends fall inside chunks reads those two for its bounds, no other
    let reads = r.event_reads(id).expect("reads");
    let mid = TickSpan::new(Tick(500_005), Tick(1_500_005)).expect("a span");
    cut(&reads, mid, 3_000).expect("segments");
    assert!(reads.parses() <= 2, "{}", reads.parses());
    let stats = r.verdicts.group_sums();
    assert_eq!(stats.chunks, 200, "{stats:?}");
    // 1000 items a chunk reach 9 blocks of 128: 32 bytes each, and the chunk's overhead
    assert!(stats.bytes <= 200 * (9 * 32 + 96), "{stats:?}");
}

/// The owner's rule on damage: what a query says of a chunk depends only on what reads found out about that chunk,
/// never on how the range lines up, its width, or the queries before it.
mod damage_rule {
    use std::sync::LazyLock;

    use proptest::prelude::*;

    use super::*;
    use crate::{PieceBytes, Segment};

    /// Items of the fixture: chunks of 700, level-0 nodes of 2048 straddling them.
    pub(super) const ITEMS: u64 = 6144;
    pub(super) const CHUNK: u32 = 700;
    pub(super) const CHUNKS: usize = 9;

    /// The fixture run's single piece, written once.
    pub(super) static PIECE: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let root = tempfile::tempdir().expect("scratch");
        let r = run_with(root.path(), CHUNK, ITEMS.cast_signed());
        assert_eq!(r.chunks(crate::describe::track_def_id(&def())).unwrap().len(), CHUNKS);
        let pieces = vec![project_file(root.path())];
        let [piece] = pieces.as_slice() else {
            panic!("one piece: {pieces:?}")
        };
        std::fs::read(piece).expect("the piece")
    });

    #[derive(Debug, Clone, Copy)]
    enum Hurt {
        /// A byte of the block flipped: its check fails.
        Crc,
        /// Its index entry says another latest end than its head.
        Head,
    }

    /// Reads of the fixture with `hurt` chunks, in `mode`, with `checks`; the reader is the caller's to keep.
    fn reader(hurt: &[(usize, Hurt)], mode: ReadMode) -> ChainReader<PieceBytes> {
        let id = crate::describe::track_def_id(&def());
        let mut bytes = PIECE.clone();
        let clean = from_bytes(vec![bytes.clone()], mode).expect("open");
        for (ci, h) in hurt {
            if let Hurt::Crc = h {
                let c = clean.chunks(id).unwrap()[*ci];
                bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
            }
        }
        from_bytes(vec![bytes], mode).expect("open")
    }

    fn reads_of<'r>(r: &'r ChainReader<PieceBytes>, hurt: &[(usize, Hurt)], checks: ChunkChecks) -> EventReads<'r> {
        let super::Parts { track, mut entries, nodes, fetch, open, salvage } = super::Parts::of_def(r);
        for (ci, h) in hurt {
            if let Hurt::Head = h {
                entries[*ci].latest_end += 1;
            }
        }
        let dir = Directory::build(super::own_verdicts(track), entries).with_nodes(|| nodes);
        super::whole(track, dir, fetch, open, salvage).expect("reads").with_checks(checks)
    }

    /// Whether chunk `ci` doesn't read in `mode`: a salvage takes a block that fails its check.
    fn bad(hurt: &[(usize, Hurt)], ci: usize, mode: ReadMode) -> bool {
        hurt.iter().any(|(c, h)| *c == ci && (matches!(h, Hurt::Head) || mode == ReadMode::Prefix))
    }

    /// The chunks holding items `range`.
    fn chunks_of(reads: &EventReads<'_>, range: &Range<u64>) -> Range<usize> {
        if range.is_empty() {
            return 0..0;
        }
        let after = |o: u64| reads.dir.ending_after(o).expect("a whole directory's lookups don't fail");
        after(range.start)..(after(range.end - 1) + 1).min(reads.dir.len())
    }

    /// What `node(range)` must answer now that it answered: the first chunk of the range known damaged gives its
    /// damage, else the items' summary, with the chunks of the range no read checked counted unread.
    fn expect_known(reads: &EventReads<'_>, range: &Range<u64>) -> Result<Option<EventSummary>, Damage> {
        let cs = chunks_of(reads, range);
        if let Some(ci) = cs.clone().find(|ci| reads.dir.answer(*ci, reads.salvage) == Answer::Damage) {
            return Err(reads.dir.at(ci).damage());
        }
        let unread = reads.dir.unverified(cs).expect("a whole directory's lookups don't fail") as u32;
        Ok((!range.is_empty()).then(|| EventSummary { unread, ..naive_node(range.clone()) }))
    }

    fn answer(r: Result<Option<EventSummary>, StoreError>) -> Result<Option<EventSummary>, Damage> {
        r.map_err(|e| match e {
            StoreError::Damaged(d) => d,
            other => panic!("{other:?}"),
        })
    }

    /// The ticks of items `range`.
    fn ticks(range: &Range<u64>) -> TickSpan {
        TickSpan::new(Tick(range.start.cast_signed() * 10), Tick(range.end.cast_signed() * 10)).expect("a span")
    }

    /// Segments over ordinals `range` at `window`, unread counts left out once held to the chunks under each group;
    /// or the damage met.
    fn segments(reads: &EventReads<'_>, range: &Range<u64>, window: u64) -> Result<Vec<Segment>, Damage> {
        let span = ticks(range);
        let unread = |s: Segment| match s {
            Segment::Group { first, past, count, start, end, flags, unread } => {
                let under = reads.chunks_in(&(first..past)).expect("lookup").len() as u32;
                assert!(unread <= under, "group {first}..{past}: {unread} unread of {under} chunks");
                assert!(reads.checks == ChunkChecks::Overview || unread == 0, "group {first}..{past}: unread, strict");
                Segment::Group { first, past, count, start, end, flags, unread: 0 }
            }
            single => single,
        };
        reads
            .segments(span, window)
            .and_then(|s| s.map(|s| s.map(unread)).collect::<Result<Vec<_>, _>>())
            .map_err(|e| match e {
                StoreError::Damaged(d) => d,
                other => panic!("{other:?}"),
            })
    }

    /// One query of a test: a node over a range, or the segments of a range at a window.
    #[derive(Debug, Clone)]
    enum Query {
        Node(Range<u64>),
        Segments(Range<u64>, u64),
    }

    fn query() -> impl Strategy<Value = Query> {
        let range = (0..ITEMS, 1..ITEMS).prop_map(|(a, n)| a..(a + n).min(ITEMS));
        prop_oneof![
            range.clone().prop_map(Query::Node),
            (range, 4u32..17).prop_map(|(r, w)| Query::Segments(r, 1u64 << w)),
        ]
    }

    fn hurt() -> impl Strategy<Value = Vec<(usize, Hurt)>> {
        // one hurt per chunk: a byte flipped twice is whole again
        proptest::collection::btree_map(0..CHUNKS, prop_oneof![Just(Hurt::Crc), Just(Hurt::Head)], 0..4)
            .prop_map(|m| m.into_iter().collect())
    }

    /// Ask `q` of `reads` and check the answer against what is known after it ([ChunkChecks::Overview]): damage
    /// is said of a chunk exactly when a read found it, by every range that covers it, and only of a bad chunk.
    fn ask_known(reads: &EventReads<'_>, clean: &EventReads<'_>, q: &Query, hurt: &[(usize, Hurt)], mode: ReadMode) {
        for ci in 0..reads.dir.len() {
            if reads.dir.answer(ci, reads.salvage) == Answer::Damage {
                assert!(bad(hurt, ci, mode), "chunk {ci} said damaged, good in {mode:?}");
            }
        }
        match q {
            Query::Node(r) => assert_eq!(answer(reads.node(r.clone())), expect_known(reads, r), "node {r:?}"),
            Query::Segments(r, w) if reads.checks == ChunkChecks::Overview => ask_overview_segments(reads, clean, r, *w),
            Query::Segments(r, w) => ask_segments(reads, clean, (r, *w), hurt, mode),
        }
    }

    /// The segments of `r` at window `w` in an overview: it reads only the range's chunks, zoomed in; it says damage
    /// exactly when a chunk of the range is known damaged, and cuts finer a block over a chunk a read found bad.
    fn ask_overview_segments(reads: &EventReads<'_>, clean: &EventReads<'_>, r: &Range<u64>, w: u64) {
        let want = segments(clean, r, w).expect("clean");
        let under: Vec<usize> = want.iter().flat_map(|s| reads.chunks_in(&s.ordinals()).expect("lookup")).collect();
        let range_chunks = chunks_of(reads, r);
        // no chunk outside the range is read: those unchecked stay unchecked
        let unchecked: Vec<usize> = (0..reads.dir.len())
            .filter(|ci| !range_chunks.contains(ci) && reads.dir.verdict(*ci) == Verdict::Unverified)
            .collect();
        let got = segments(reads, r, w);
        let read: Vec<&usize> = unchecked.iter().filter(|ci| reads.dir.verdict(**ci) != Verdict::Unverified).collect();
        assert!(read.is_empty(), "segments {r:?} at {w}: chunks {read:?} read outside {range_chunks:?}");
        let known = range_chunks.clone().find(|ci| reads.dir.answer(*ci, reads.salvage) == Answer::Damage);
        // a block over a chunk a read found bad is cut finer
        let found_bad = |ci: &usize| reads.dir.verdict(*ci).is_bad();
        match (got, known) {
            (Ok(got), None) if under.iter().any(found_bad) => {
                for g in &got {
                    let o = g.ordinals();
                    assert!(
                        want.iter().any(|s| s.ordinals().start <= o.start && o.end <= s.ordinals().end),
                        "{g:?} inside {want:?}"
                    );
                }
                for o in r.clone() {
                    assert_eq!(got.iter().filter(|s| s.ordinals().contains(&o)).count(), 1, "item {o} once in {got:?}");
                }
            }
            (Ok(got), None) => assert_eq!(got, want, "segments {r:?} at {w}"),
            (Err(d), Some(_)) => assert!(
                (0..reads.dir.len()).any(|ci| reads.dir.at(ci).damage() == d && reads.dir.answer(ci, reads.salvage) == Answer::Damage),
                "segments {r:?} at {w}: {d:?} not known damaged"
            ),
            (got, known) => panic!("segments {r:?} at {w}: {got:?} with chunk {known:?} known damaged"),
        }
        // after a count, which reads the chunks at the range's ends, both say damage or neither
        let count = reads.count(ticks(r)).is_err();
        assert_eq!(segments(reads, r, w).is_err(), count, "segments {r:?} at {w} and the count");
    }

    /// The segments of `r` at window `w` with strict checks or none: damaged exactly when the count of their range is.
    fn ask_segments(reads: &EventReads<'_>, clean: &EventReads<'_>, (r, w): (&Range<u64>, u64), hurt: &[(usize, Hurt)], mode: ReadMode) {
        let got = segments(reads, r, w);
        // segments are damaged exactly when the count of their range is, read after them
        assert_eq!(got.is_err(), reads.count(ticks(r)).is_err(), "segments {r:?} at {w}: {got:?}");
        let known = chunks_of(reads, r).find(|ci| reads.dir.answer(*ci, reads.salvage) == Answer::Damage);
        match (got, known) {
            // an overview reads no chunk outside the range: a bad one there cuts nothing finer; strict
            // checks read the end leaf blocks, and a bad chunk there only cuts that end finer
            (Ok(got), None) => {
                let want = segments(clean, r, w).expect("clean");
                let near = chunks_of(reads, &super::leaf_blocks(r)).any(|ci| bad(hurt, ci, mode));
                if reads.checks == ChunkChecks::Strict && near {
                    assert!(refines(&got, &want), "segments {r:?} at {w}: {got:?} refine {want:?}");
                } else {
                    assert_eq!(got, want, "segments {r:?} at {w}");
                }
            }
            // a lower bound past the range may meet a bad chunk first: any chunk known damaged
            (Err(d), Some(_)) => assert!(
                (0..reads.dir.len()).any(|ci| reads.dir.at(ci).damage() == d && reads.dir.answer(ci, reads.salvage) == Answer::Damage),
                "segments {r:?} at {w}: {d:?} not known damaged"
            ),
            (got, known) => panic!("segments {r:?} at {w}: {got:?} with chunk {known:?} known damaged"),
        }
    }

    /// A chunk before the range that does not read, in the leaf block of the range's start, cuts that end finer than
    /// on clean bytes, never coarser: its ordinals are unknown to a strict cut, not empty.
    #[test]
    fn a_bad_chunk_before_the_range_cuts_its_end_finer() {
        let hurt = [(5, Hurt::Crc)];
        let r = reader(&hurt, ReadMode::Prefix);
        let reads = reads_of(&r, &hurt, ChunkChecks::Strict);
        let c = reader(&[], ReadMode::Prefix);
        let clean = reads_of(&c, &[], ChunkChecks::Strict);
        // chunk 5 holds items 3500 to 4199; the leaf block from 4096 holds the range's start
        let range = 4200..4400;
        let (got, want) = (
            segments(&reads, &range, 2048).expect("no damage in the range"),
            segments(&clean, &range, 2048).expect("clean"),
        );
        assert!(refines(&got, &want), "{got:?} refine {want:?}");
        assert_ne!(got, want, "the end is cut finer");
    }

    /// Zoomed out, a leaf block over a chunk a salvage took is given from its summary after a count found it so,
    /// reading no chunk: a damaged chunk of the range that no read reached does not fail the segments while the
    /// count answers (F3 of the review). A damaged chunk past the range is still cut around.
    #[test]
    fn zoomed_out_a_salvaged_chunk_reads_no_other() {
        type Case<'c> = (&'c [(usize, Hurt)], ReadMode, &'c [Query]);
        let cases: [Case<'_>; 3] = [
            (&[(2, Hurt::Head), (4, Hurt::Crc)], ReadMode::Salvage, &[Query::Segments(478..2801, 32768)]),
            (&[(2, Hurt::Crc), (3, Hurt::Head)], ReadMode::Salvage, &[Query::Segments(1401..2800, 32768)]),
            (
                &[(3, Hurt::Head), (4, Hurt::Crc)],
                ReadMode::Prefix,
                &[Query::Node(2800..2801), Query::Segments(1401..2800, 32768)],
            ),
        ];
        for (hurt, mode, queries) in cases {
            let r = reader(hurt, mode);
            let reads = reads_of(&r, hurt, ChunkChecks::Overview);
            let c = reader(&[], mode);
            let clean = reads_of(&c, &[], ChunkChecks::Overview);
            for n in 0..queries.len() {
                for earlier in queries.get(..=n).unwrap_or_default() {
                    ask_known(&reads, &clean, earlier, hurt, mode);
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

        /// Overview checks, chains in Prefix and salvage: after each query every earlier query asked again agrees
        /// with what reads found so far.
        #[test]
        fn overview_answers_agree_with_what_was_read(
            hurt in hurt(),
            queries in proptest::collection::vec(query(), 1..10),
            salvage in any::<bool>(),
        ) {
            let mode = if salvage { ReadMode::Salvage } else { ReadMode::Prefix };
            let r = reader(&hurt, mode);
            let reads = reads_of(&r, &hurt, ChunkChecks::Overview);
            let c = reader(&[], mode);
            let clean = reads_of(&c, &[], ChunkChecks::Overview);
            for n in 0..queries.len() {
                for earlier in queries.get(..=n).unwrap_or_default() {
                    ask_known(&reads, &clean, earlier, &hurt, mode);
                }
            }
        }

        /// Overview or strict checks on a snapshot, whose chunks start checked as their writer wrote them: a
        /// chunk is said damaged from the first read that finds it so, by every query after, and never before.
        #[test]
        fn snapshot_answers_agree_with_what_was_read(
            hurt in proptest::collection::btree_set(0..CHUNKS - 1, 0..4),
            queries in proptest::collection::vec(query(), 1..10),
            strict in any::<bool>(),
        ) {
            let root = tempfile::tempdir().expect("scratch");
            let rec = from_bytes(vec![PIECE.clone()], ReadMode::Prefix).expect("open").described().run.clone();
            let mut o = RunOptions::deterministic();
            o.chunk_items = CHUNK;
            o.window = 0;
            let mut w = Alone::begin(root.path(), &rec.expect("a run record"), o);
            let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into())
                .expect("clock");
            w.add_clock(&c).expect("clock");
            let mut ev = w.add_events_track(&def()).expect("track");
            for i in 0..ITEMS.cast_signed() {
                ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
            }
            let snap = w.live().snapshot();
            let t = snap.tracks.get(&crate::describe::track_def_id(&def())).expect("the track");
            for ci in &hurt {
                let c = t.sealed.get(*ci).expect("a sealed chunk");
                let done = c.piece.path().expect("a file");
                let path = done;
                let mut bytes = std::fs::read(&path).expect("the piece");
                bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
                std::fs::write(&path, bytes).expect("the piece");
            }
            let cache = crate::ChunkCache::new(1 << 24, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
            let checks = if strict { ChunkChecks::Strict } else { ChunkChecks::Overview };
            let reads = t.reads(cache).expect("reads").with_checks(checks);
            let c = reader(&[], ReadMode::Prefix);
            let clean = reads_of(&c, &[], checks);
            let hurt: Vec<(usize, Hurt)> = hurt.into_iter().map(|ci| (ci, Hurt::Crc)).collect();
            for n in 0..queries.len() {
                for earlier in queries.get(..=n).unwrap_or_default() {
                    ask_known(&reads, &clean, earlier, &hurt, ReadMode::Prefix);
                }
            }
            drop((reads, snap, ev));
        }

        /// Strict checks, chains in Prefix and salvage: from the first query, answers are those of a model that
        /// knows every bad chunk.
        #[test]
        fn strict_answers_know_every_bad_chunk(
            hurt in hurt(),
            queries in proptest::collection::vec(query(), 1..10),
            salvage in any::<bool>(),
        ) {
            let mode = if salvage { ReadMode::Salvage } else { ReadMode::Prefix };
            let r = reader(&hurt, mode);
            let reads = reads_of(&r, &hurt, ChunkChecks::Strict);
            let c = reader(&[], mode);
            let clean = reads_of(&c, &[], ChunkChecks::Strict);
            for q in &queries {
                let range = match q {
                    Query::Node(r) | Query::Segments(r, _) => r.clone(),
                };
                let first_bad = chunks_of(&reads, &range).find(|ci| bad(&hurt, *ci, mode));
                let damage = first_bad.map(|ci| reads.dir.at(ci).damage());
                match q {
                    Query::Node(r) => {
                        let want = match damage {
                            Some(d) => Err(d),
                            None => Ok(Some(naive_node(r.clone()))),
                        };
                        prop_assert_eq!(answer(reads.node(r.clone())), want, "node {:?}", r);
                    }
                    Query::Segments(r, w) => {
                        let got = segments(&reads, r, *w);
                        prop_assert_eq!(got.is_err(), reads.count(ticks(r)).is_err(), "segments {:?} at {}: {:?}", r, w, got);
                        if damage.is_some() { prop_assert!(got.is_err(), "segments {:?} at {} over a bad chunk: {:?}", r, w, got) } else {
                            let (got, want) = (got.expect("no bad chunk in the range"), segments(&clean, r, *w).expect("clean"));
                            // a bad chunk in a leaf block at an end, outside the range, only cuts that end finer
                            let near = chunks_of(&reads, &super::leaf_blocks(r)).any(|ci| bad(&hurt, ci, mode));
                            if near {
                                prop_assert!(refines(&got, &want), "segments {:?} at {}: {:?} refine {:?}", r, w, got, want);
                            } else {
                                prop_assert_eq!(got, want, "segments {:?} at {}", r, w);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Every query shape against every other (CORE-79), with a model that knows which chunks are bad and nothing of
/// the verdict table: on chain readers of one table, each reading in Prefix or salvaging, two from the start and
/// one opened later, chunks hurt in their bytes or given entries their heads don't match in the piece's own
/// index; and on a store's run, read while written through a snapshot, then from its files after the hand-over
/// by two readers, one of them opened again. Overview or Strict checks. The model holds that:
///
/// - damage is said only of a chunk bad in the reading mode, and only by a query reaching it;
/// - once a query said a chunk damaged, no query in its mode answers over it, and none in Prefix after a
///   salvaging read said so;
/// - only an Overview summary (node, count, segments) answers over a bad chunk no read found yet;
/// - verify names every bad chunk of its range;
/// - every other answer over chunks no one hurt is the clean run's.
///
/// Each of these faults, put in by hand, made it fail: a writer's chunk recorded intact at push (F-A); a read
/// that doesn't salvage recording damaged (F-B); count answering from the directory alone (F-C); a held chunk
/// handed out without its verdict asked (F-G); the chain reader's items checked against a cell of their own.
mod every_shape {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::damage_rule::{CHUNK, CHUNKS, ITEMS, PIECE};
    use super::*;
    use crate::verdicts::VerdictTable;
    use crate::{PieceBytes, PieceSources, Segment, Store, StoreOptions};

    #[derive(Debug, Clone)]
    enum Shape {
        Get(u64),
        Times(u64),
        Start(u64),
        Items(Range<u64>),
        ItemsBack(Range<u64>),
        Iter(Range<u64>),
        Node(Range<u64>),
        Segments(Range<u64>, u64),
        Verify(Range<u64>),
        ChainItems(Range<u64>),
        Columns(usize),
        LowerBound(i64),
        Count(Range<u64>),
    }

    fn shape() -> impl Strategy<Value = Shape> {
        let range = (0..ITEMS, 1..ITEMS).prop_map(|(a, n)| a..(a + n).min(ITEMS));
        let ordinal = 0..ITEMS;
        prop_oneof![
            ordinal.clone().prop_map(Shape::Get),
            ordinal.clone().prop_map(Shape::Times),
            ordinal.prop_map(Shape::Start),
            range.clone().prop_map(Shape::Items),
            range.clone().prop_map(Shape::ItemsBack),
            range.clone().prop_map(Shape::Iter),
            range.clone().prop_map(Shape::Node),
            (range.clone(), 4u32..17).prop_map(|(r, w)| Shape::Segments(r, 1u64 << w)),
            range.clone().prop_map(Shape::Verify),
            range.clone().prop_map(Shape::ChainItems),
            (0..CHUNKS).prop_map(Shape::Columns),
            (0..ITEMS.cast_signed() * 10).prop_map(Shape::LowerBound),
            range.prop_map(Shape::Count),
        ]
    }

    /// The shapes a snapshot's reads answer: all but the chain reader's own.
    fn snapshot_shape() -> impl Strategy<Value = Shape> {
        shape().prop_filter("a chain reader's own", |s| !matches!(s, Shape::ChainItems(_) | Shape::Columns(_)))
    }

    /// What a query answered: a value as text, or the damage it met.
    #[derive(Debug, PartialEq)]
    enum Out {
        Value(String),
        Damaged(Damage),
    }

    fn out<T: core::fmt::Debug>(r: Result<T, StoreError>) -> Out {
        match r {
            Ok(v) => Out::Value(format!("{v:?}")),
            Err(StoreError::Damaged(d)) => Out::Damaged(d),
            Err(other) => panic!("{other:?}"),
        }
    }

    fn span(r: &Range<u64>) -> TickSpan {
        TickSpan::new(Tick(r.start.cast_signed() * 10), Tick(r.end.cast_signed() * 10)).expect("a span")
    }

    /// The fixture's bad chunks, all of them good to a salvaging read: bytes flipped fail a read that doesn't
    /// salvage, and a salvage takes what is left; an index entry its head doesn't match fails a read by the index,
    /// and a salvaging read walks the blocks instead.
    #[derive(Debug)]
    struct Hurt {
        crc: BTreeSet<usize>,
        heads: BTreeSet<usize>,
    }

    impl Hurt {
        fn bad(&self, ci: usize, salvage: bool) -> bool {
            !salvage && self.touched(ci)
        }

        fn touched(&self, ci: usize) -> bool {
            self.heads.contains(&ci) || self.crc.contains(&ci)
        }
    }

    /// The chunks queries said damaged, by first item: in Prefix, and in a salvaging read; and those a verify read.
    #[derive(Debug, Default)]
    struct Said {
        prefix: BTreeSet<u64>,
        salvage: BTreeSet<u64>,
        checked: BTreeSet<u64>,
    }

    /// What a query asked: its answer, the chunks it may read when it names them, and the chunks a summary counted
    /// unread.
    type Asked = (Out, Option<Range<usize>>, Option<u32>);

    /// The groups of `segments`, their unread counts set to 0 after each is held to them: no more than the chunks
    /// under the group, and none with strict checks.
    fn groups_unread(reads: &EventReads<'_>, segments: Vec<Segment>) -> Vec<Segment> {
        let strict = reads.checks == ChunkChecks::Strict;
        let held = |first: u64, past: u64| reads.chunks_in(&(first..past)).expect("lookup").len() as u32;
        segments
            .into_iter()
            .map(|s| match s {
                Segment::Group { first, past, count, start, end, flags, unread } => {
                    assert!(unread <= held(first, past), "group {first}..{past}: {unread} unread");
                    assert!(!strict || unread == 0, "group {first}..{past}: {unread} unread with strict checks");
                    Segment::Group { first, past, count, start, end, flags, unread: 0 }
                }
                single => single,
            })
            .collect()
    }

    /// `piece` with the entries of the block at `offset` in the piece's own index blocks saying a latest end one
    /// past the block's head: an index that reads, naming a chunk whose head says otherwise.
    fn wrong_entry(piece: &mut [u8], offset: u64) {
        let mut at = 0;
        let mut changed = 0;
        while at < piece.len() {
            let (len, new) = {
                let b = ww_tape::Block::read(&piece[at..]).expect("a clean piece is blocks back to back");
                let len = b.bytes().len();
                let new = match ww_tape::IndexBlock::read(&b) {
                    Ok(ix) if b.kind == ww_tape::BlockKind::Index && ix.entries().any(|e| e.offset == offset) => {
                        let entries: Vec<_> = ix
                            .entries()
                            .map(|mut e| {
                                if e.offset == offset {
                                    e.latest_end += 1;
                                }
                                e
                            })
                            .collect();
                        let head = ww_tape::IndexHead {
                            kind: ix.kind(),
                            self_offset: ix.self_offset(),
                            prev: ix.prev(),
                            page_entries: u32::try_from(ix.entries_per_page()).expect("a page size the block states"),
                        };
                        let rows: Vec<(ww_tape::TrackId, Vec<ww_tape::StretchRow>)> = ix
                            .lists()
                            .filter(|list| list.key == ww_tape::index::ListKey::SERIES)
                            .filter_map(|list| {
                                let rows = ix.stretches(&list).expect("stretches of a block that reads")?;
                                Some((list.track_id, rows.collect()))
                            })
                            .collect();
                        let stretches: Vec<_> = rows
                            .iter()
                            .map(|(track_id, rows)| ww_tape::index::TrackStretches { track_id: *track_id, rows })
                            .collect();
                        let mut buf = vec![0u8; len];
                        let id = ww_tape::BlockId::new(b.session, b.seq);
                        let n = ww_tape::index::write_index(&mut buf, id, &head, &entries, &stretches, &[]).expect("an index");
                        assert_eq!(n, len, "the same entries, the same length");
                        Some(buf)
                    }
                    _ => None,
                };
                (len, new)
            };
            if let Some(new) = new {
                piece[at..at + len].copy_from_slice(&new);
                changed += 1;
            }
            at += len;
        }
        assert!(changed > 0, "an index lists the chunk");
    }

    /// The fixture's piece with chunks `hurt` hurt.
    fn hurt_piece(hurt: &Hurt) -> Vec<u8> {
        let id = crate::describe::track_def_id(&def());
        let mut bytes = PIECE.clone();
        let chunks = from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id).unwrap().to_vec();
        for ci in &hurt.heads {
            wrong_entry(&mut bytes, chunks[*ci].offset);
        }
        for ci in &hurt.crc {
            let c = chunks[*ci];
            bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
        }
        bytes
    }

    /// A reader of `bytes` in mode `salvage`, keeping its verdicts in `table`.
    fn open(bytes: &[u8], salvage: bool, table: &Arc<VerdictTable>) -> ChainReader<PieceBytes> {
        let run = eventfull_core::RunId { record: [3; 16], nonce: 0 };
        let mode = if salvage { ReadMode::Salvage } else { ReadMode::Prefix };
        from_bytes(vec![bytes.to_vec()], mode).expect("open").with_verdicts(Arc::clone(table), run, 0)
    }

    /// Ask `q` of `reads`, and of `r` for the chain reader's own shapes.
    fn ask<P: PieceSources + Sync>(r: Option<&ChainReader<P>>, reads: &EventReads<'_>, q: &Shape) -> Asked {
        let id = crate::describe::track_def_id(&def());
        let of = |o: u64| reads.entry_of(o).expect("lookup").map(|(c, _)| c..c + 1);
        let of_range = |rg: &Range<u64>| Some(reads.chunks_in(rg).expect("lookup"));
        let one = |(o, reach): (Out, Option<Range<usize>>)| (o, reach, None);
        match q {
            Shape::Get(o) => one((out(reads.get(*o)), of(*o))),
            Shape::Times(o) => one((out(reads.times(*o)), of(*o))),
            Shape::Start(o) => one((out(reads.start(*o)), of(*o))),
            Shape::Items(rg) => one((out(reads.iter_items(rg.clone()).collect::<Result<Vec<_>, _>>()), of_range(rg))),
            Shape::ItemsBack(rg) => one((out(reads.iter_items(rg.clone()).rev().collect::<Result<Vec<_>, _>>()), of_range(rg))),
            Shape::Iter(rg) => one((out(reads.iter_times(rg.clone()).collect::<Result<Vec<_>, _>>()), of_range(rg))),
            Shape::Node(rg) => {
                let got = reads.node(rg.clone());
                let unread = got.as_ref().ok().map(|n| n.map_or(0, |n| n.unread));
                (out(got.map(|n| n.map(|n| EventSummary { unread: 0, ..n }))), of_range(rg), unread)
            }
            Shape::Segments(rg, w) => {
                let got = reads.segments(span(rg), *w).and_then(|s| s.collect::<Result<Vec<_>, _>>());
                one((out(got.map(|s| groups_unread(reads, s))), of_range(rg)))
            }
            Shape::Verify(rg) => {
                let v = reads.verify(rg.clone()).expect("verify");
                one((Out::Value(format!("{:?}", v.damaged)), of_range(rg)))
            }
            Shape::LowerBound(t) => {
                let ci = reads.dir.reaching_start(*t).expect("lookup");
                let read = reads.dir.entry(ci).expect("lookup").is_some_and(|e| *t > e.first_tick);
                one((out(reads.lower_bound(*t)), Some(if read { ci..ci + 1 } else { 0..0 })))
            }
            Shape::Count(rg) => {
                let got = reads.count(span(rg));
                let unread = got.as_ref().ok().map(|c| c.unread);
                (out(got.map(|c| c.items)), of_range(rg), unread)
            }
            Shape::ChainItems(rg) => {
                let r = r.expect("a chain reader's shape");
                let got = r.items(id, Some(span(rg))).expect("items");
                let o = got.stopped.map_or_else(|| Out::Value(format!("{:?}", got.items)), Out::Damaged);
                // a salvaging read goes on past a chunk that doesn't read: it says nothing of it
                one((o, (!reads.salvage).then(|| reads.chunks_in(rg).expect("lookup"))))
            }
            Shape::Columns(ci) => {
                let r = r.expect("a chain reader's shape");
                let c = r.chunks(id).unwrap()[*ci];
                let got = r.chunk_columns(id, &c, 0, None, &|_| true).expect("columns");
                let o = match got {
                    Ok(cols) => Out::Value(format!("{:?}", (0..cols.len()).map(|i| cols.key(i)).collect::<Vec<_>>())),
                    Err(d) => Out::Damaged(d),
                };
                one((o, (!reads.salvage).then_some(*ci..ci + 1)))
            }
        }
    }

    /// Check answer `got` of `q` by `reads`, which may read chunks `reach`, against the model, and note the
    /// damage it said; `clean` gives the clean run's answer.
    fn judge(
        reads: &EventReads<'_>,
        q: &Shape,
        (got, reach, unread): &Asked,
        hurt: &Hurt,
        said: &mut Said,
        clean: impl FnOnce() -> Out,
    ) -> Result<(), TestCaseError> {
        let salvage = reads.salvage;
        let dir = &reads.dir;
        let first = |ci: usize| dir.at(ci).first_item;
        if let (Some(unread), Some(reach)) = (unread, reach) {
            // a summary counts unread exactly the chunks still unverified after it: none it read, none a verify read
            prop_assert_eq!(*unread as usize, dir.unverified(reach.clone()).expect("lookup"), "{:?}: unread", q);
            let verified = reach.clone().filter(|ci| said.checked.contains(&first(*ci))).count();
            prop_assert!(*unread as usize <= reach.len() - verified, "{:?}: {} unread, {} verified", q, unread, verified);
            prop_assert!(reads.checks == ChunkChecks::Overview || *unread == 0, "{:?}: {} unread, strict", q, unread);
        }
        if let Shape::Verify(rg) = q {
            let chunks = reads.chunks_in(rg).expect("lookup");
            said.checked.extend(chunks.clone().map(first));
            let want: Vec<Damage> = chunks.clone().filter(|ci| hurt.bad(*ci, salvage)).map(|ci| dir.at(ci).damage()).collect();
            prop_assert_eq!(got, &Out::Value(format!("{want:?}")), "{:?} names every bad chunk", q);
            for ci in chunks.filter(|ci| hurt.bad(*ci, salvage)) {
                said.prefix.insert(first(ci));
                if salvage {
                    said.salvage.insert(first(ci));
                }
            }
            return Ok(());
        }
        match got {
            Out::Damaged(d) => {
                let ci = (0..dir.len()).find(|ci| dir.at(*ci).damage() == *d);
                prop_assert!(
                    ci.is_some_and(|ci| hurt.bad(ci, salvage)),
                    "{:?}: damage {:?} of a chunk good when salvage is {}",
                    q,
                    d,
                    salvage
                );
                let ci = ci.expect("checked above");
                if let Some(reach) = reach {
                    prop_assert!(reach.contains(&ci), "{:?}: damage of chunk {} outside {:?}", q, ci, reach);
                }
                said.prefix.insert(first(ci));
                if salvage {
                    said.salvage.insert(first(ci));
                }
            }
            Out::Value(_) => {
                let Some(reach) = reach else { return Ok(()) };
                let known = if salvage { &said.salvage } else { &said.prefix };
                let k = reach.clone().find(|ci| known.contains(&first(*ci)));
                prop_assert!(k.is_none(), "{:?}: answered over chunk {:?} said damaged before", q, k);
                let summary = matches!(q, Shape::Node(_) | Shape::Count(_) | Shape::Segments(..));
                if !summary || reads.checks == ChunkChecks::Strict {
                    let b = reach.clone().find(|ci| hurt.bad(*ci, salvage));
                    prop_assert!(b.is_none(), "{:?}: answered over bad chunk {:?} with {:?}", q, b, reads.checks);
                }
                // a strict cut reads the leaf blocks at a range's ends: a bad chunk there outside the range cuts finer;
                // an overview's whole blocks reach past the range, and one over a chunk found bad is cut finer
                let near = match q {
                    Shape::Segments(rg, _) if reads.checks == ChunkChecks::Strict => {
                        reads.chunks_in(&super::leaf_blocks(rg)).expect("lookup")
                    }
                    Shape::Segments(..) => 0..dir.len(),
                    _ => reach.clone(),
                };
                if near.clone().all(|ci| !hurt.touched(ci)) {
                    prop_assert_eq!(got, &clean(), "{:?}: the clean run's answer", q);
                }
            }
        }
        Ok(())
    }

    /// The fixture run begun in `store`, every item pushed, nothing finished: its writer and its track's handle.
    fn write_fixture(store: &Store) -> (crate::StoreWriter, crate::EventsWriter) {
        let rec = clean_reader().described().run.clone().expect("a run record");
        let mut o = RunOptions::deterministic();
        o.chunk_items = CHUNK;
        o.window = 0;
        let mut w = store.begin_run(&rec, o).expect("begin");
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let mut ev = w.add_events_track(&def()).expect("track");
        for i in 0..ITEMS.cast_signed() {
            ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
        }
        (w, ev)
    }

    /// A walk that holds a chunk across batches.
    #[derive(Debug, Clone, Copy)]
    enum Walk {
        Items,
        ItemsBack,
        Cursor,
    }

    /// The ordinals a walk hands out of a closed run's track, a step at a time: None for damage it gives.
    fn walker<'w>(walk: Walk, reads: &'w EventReads<'w>, cursor: &'w mut crate::Cursor) -> Box<dyn Iterator<Item = Option<u64>> + 'w> {
        let ordinal = |r: Result<EventItem, StoreError>| match r {
            Ok(i) => Some(i.start as u64 / 10),
            Err(StoreError::Damaged(_)) => None,
            Err(e) => panic!("{e:?}"),
        };
        match walk {
            Walk::Items => Box::new(reads.iter_items(0..ITEMS).map(ordinal)),
            Walk::ItemsBack => Box::new(reads.iter_items(0..ITEMS).rev().map(ordinal)),
            Walk::Cursor => Box::new(std::iter::from_fn(move || {
                let b = cursor.next_batch(core::num::NonZeroUsize::MIN).expect("a batch")?;
                Some(match (b.items.first(), b.holes.first()) {
                    (Some(i), _) => Some(i.start as u64 / 10),
                    (None, Some(_)) => None,
                    (None, None) => unreachable!("a batch holds an item or a hole"),
                })
            })),
        }
    }
    /// The clean run, read strictly.
    fn clean_reader() -> ChainReader<PieceBytes> {
        from_bytes(vec![PIECE.clone()], ReadMode::Prefix).expect("open")
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

        /// Chain readers of one table, each in its own mode, asked in any order.
        #[test]
        fn every_shape_agrees_with_every_other(
            crc in proptest::collection::btree_set(0..CHUNKS, 0..3),
            heads in proptest::collection::btree_set(0..CHUNKS, 0..3),
            modes in any::<[bool; 3]>(),
            steps in proptest::collection::vec((0..3usize, shape()), 1..16),
            strict in any::<bool>(),
        ) {
            let id = crate::describe::track_def_id(&def());
            let checks = if strict { ChunkChecks::Strict } else { ChunkChecks::Overview };
            // readers of one table read one index: a salvaging reader takes its entries from the blocks, so it
            // shares a table only where the index and the blocks agree, as a store's readers all read by the index
            let modes = if heads.is_empty() { modes } else { [false; 3] };
            let hurt = Hurt { crc, heads };
            let bytes = hurt_piece(&hurt);
            let table = VerdictTable::new();
            let readers = [open(&bytes, modes[0], &table), open(&bytes, modes[1], &table)];
            let reads: Vec<_> = readers.iter().map(|r| r.event_reads(id).expect("reads").with_checks(checks)).collect();
            let later = std::cell::OnceCell::new();
            let later_reads = std::cell::OnceCell::new();
            let clean_r = clean_reader();
            let clean = clean_r.event_reads(id).expect("reads").with_checks(checks);
            let mut said = Said::default();
            for (who, q) in &steps {
                let (r, rd) = match who {
                    0 | 1 => (&readers[*who], &reads[*who]),
                    _ => {
                        let r = later.get_or_init(|| open(&bytes, modes[2], &table));
                        (r, later_reads.get_or_init(|| r.event_reads(id).expect("reads").with_checks(checks)))
                    }
                };
                let got = ask(Some(r), rd, q);
                judge(rd, q, &got, &hurt, &mut said, || ask(Some(&clean_r), &clean, q).0)?;
            }
        }

        /// A store's run, read through a snapshot while written, then from its files after the hand-over by two
        /// readers, the second opened again at each of its turns; the snapshot is held throughout.
        #[test]
        fn shapes_agree_through_the_hand_over(
            crc in proptest::collection::btree_set(0..CHUNKS - 1, 0..3),
            before in proptest::collection::vec(snapshot_shape(), 0..8),
            after in proptest::collection::vec((0..2usize, shape()), 1..10),
            strict in any::<bool>(),
        ) {
            let id = crate::describe::track_def_id(&def());
            let checks = if strict { ChunkChecks::Strict } else { ChunkChecks::Overview };
            let hurt = Hurt { crc, heads: BTreeSet::new() };
            let root = tempfile::tempdir().expect("scratch");
            let store = Store::open(&project_file(root.path()), StoreOptions::deterministic()).expect("store");
            let (mut w, ev) = write_fixture(&store);
            let snap = store.snapshot().expect("snapshot");
            let (run, live) = snap.runs.iter().next().expect("the run");
            let run = *run;
            let t = live.tracks.get(&id).expect("the track");
            for ci in &hurt.crc {
                let c = t.sealed.get(*ci).expect("a sealed chunk");
                let done = c.piece.path().expect("a file");
                let path = done;
                let mut bytes = std::fs::read(&path).expect("the piece");
                bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
                std::fs::write(&path, bytes).expect("the piece");
            }
            let clean_r = clean_reader();
            let clean = clean_r.event_reads(id).expect("reads").with_checks(checks);
            let mut said = Said::default();
            let snap_reads = t.reads(Arc::clone(store.cache())).expect("reads").with_checks(checks);
            for q in &before {
                let got = ask::<PieceBytes>(None, &snap_reads, q);
                judge(&snap_reads, q, &got, &hurt, &mut said, || ask(Some(&clean_r), &clean, q).0)?;
            }
            drop(ev);
            w.close(CloseAs::Closed).expect("close");
            // the run's piece ended: read with its index and trees, as a closed file reads
            store.cut().expect("cut");
            let first = store.read_run(run).expect("read");
            let first_reads = first.events.event_reads(id).expect("reads").with_checks(checks);
            for (who, q) in &after {
                let again;
                let again_reads;
                let (r, rd) = if who == &0 { (&first.events, &first_reads) } else {
                    again = store.read_run(run).expect("read");
                    again_reads = again.events.event_reads(id).expect("reads").with_checks(checks);
                    (&again.events, &again_reads)
                };
                let got = ask(Some(r), rd, q);
                judge(rd, q, &got, &hurt, &mut said, || ask(Some(&clean_r), &clean, q).0)?;
            }
            drop(snap_reads);
            drop(snap);
        }

        /// A walk holding a chunk (an iterator either way, the timeline's cursor) while another reader finds the
        /// chunk's bytes bad gives the damage at its next look: an iterator gives none of the chunk's items after,
        /// queued or not; the cursor at most a decode group, 128 items. Fails with the held chunk's verdict not asked
        /// again (`readable` always reading), with queued items not asked, and with the cursor's look back at 1024.
        #[test]
        fn a_held_walk_gives_the_damage_found_while_held(
            walk in prop_oneof![Just(Walk::Items), Just(Walk::ItemsBack), Just(Walk::Cursor)],
            taken in 1usize..400,
        ) {
            let id = crate::describe::track_def_id(&def());
            let root = tempfile::tempdir().expect("scratch");
            let store = Store::open(&project_file(root.path()), StoreOptions::deterministic()).expect("store");
            let (mut w, ev) = write_fixture(&store);
            drop(ev);
            let run = w.close(CloseAs::Closed).expect("close").id;
            drop(w);
            // the run's piece ended: read with its index and trees, as a closed file reads
            store.cut().expect("cut");
            store.set_current(run).expect("current");
            let walking = store.read_run(run).expect("read");
            let reads = walking.events.event_reads(id).expect("reads");
            let mut cursor = store.timeline().expect("timeline").track(id).expect("track").cursor(None).expect("cursor");
            let mut steps = walker(walk, &reads, &mut cursor);
            let mut last = 0;
            for _ in 0..taken {
                last = steps.next().expect("a step").expect("good before the damage");
            }
            // the chunk in hand, its bytes on disk flipped and found bad by another reader of the store
            let chunks = walking.events.chunks(id).unwrap();
            let c = *chunks.iter().find(|c| c.first_item <= last && last < c.end_item()).expect("the held chunk");
            let piece = project_file(root.path());
            let mut bytes = std::fs::read(&piece).expect("the piece");
            bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
            // bit rot: the bytes change, the file's change time doesn't (else it is a file written again)
            let was = std::fs::metadata(&piece).expect("the piece").modified().expect("mtime");
            std::fs::write(&piece, bytes).expect("the piece");
            std::fs::File::options().write(true).open(&piece).expect("the piece").set_modified(was).expect("mtime");
            let other = store.read_run(run).expect("read");
            let found = other.events.event_reads(id).expect("reads").verify(c.first_item..c.end_item()).expect("verify");
            prop_assert_eq!(found.damaged.len(), 1, "found bad: {:?}", found);
            // in hand: nothing for an iterator, which asks before each item; a decode group for the cursor
            let in_hand = match walk {
                Walk::Cursor => 128,
                _ => 0,
            };
            let mut after = 0;
            let mut damage = false;
            for step in steps.by_ref() {
                match step {
                    Some(o) if c.first_item <= o && o < c.end_item() => after += 1,
                    Some(_) => {}
                    None => {
                        damage = true;
                        break;
                    }
                }
            }
            let rest = match walk {
                Walk::ItemsBack => (last - c.first_item) as usize,
                _ => (c.end_item() - last - 1) as usize,
            };
            prop_assert!(after <= in_hand, "{:?}: {} of the chunk's items after it was found bad, {} in hand", walk, after, in_hand);
            prop_assert!(damage || rest <= in_hand, "{:?}: no damage, {} of the chunk left past the batch in hand", walk, rest);
        }
    }
}
