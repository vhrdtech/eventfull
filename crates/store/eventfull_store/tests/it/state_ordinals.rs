//! A state track's items numbered from the put counts of its index page rows (TL-194): a lane's reads count, place
//! and find its items reading no page of puts, read the pages of the items asked for alone, and give the items a
//! walk that read every block gives, copies of puts dropped across pages and pieces, puts out of order kept.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_store::{
    ChainReader, CloseAs, EventItem, EventsChain, EventsOptions, ReadMode, RunClosed, RunOptions, RunReader, StateValue, TrackOwner,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Count;

use crate::chunk_list::{counted_put_pages, open, ticks};
use crate::common::{self, Closes};

/// A run of an events track and the state track's puts `puts(k)` at each step `k` of `steps`, the events track's
/// items at `k * 60` on: small chunks, a piece cut every 30 chunks, pages of 4 entries.
fn write(root: &Path, steps: i64, puts: impl Fn(i64) -> Vec<(i64, i64)>) -> RunClosed {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o.index.page_entries = Count::new(4);
    o.cut.chunks = Count::new(30);
    let mut w = common::start(root, 9, o);
    let options = EventsOptions { window: None, chain: EventsChain::Shared };
    let h = w.w.get_mut().add_events_track_with(&ticks(), options).expect("track");
    w.events.insert(1, h);
    w.add_events_track(&common::state_track()).expect("state track");
    for k in 0..steps {
        for e in 0..6 {
            let t = Tick(k * 60 + e * 10);
            w.push(1, t, t, 0, &k.to_le_bytes()).expect("push");
        }
        for (t, v) in puts(k) {
            w.push(2, Tick(t), Tick(t), 0, &v.to_le_bytes()).expect("put");
        }
    }
    w.close(CloseAs::Closed).expect("close")
}

/// Every item of the state track's lane of `r`, read one by one.
fn lane_items<P: eventfull_store::PieceSources + Sync>(r: &ChainReader<P>) -> Vec<EventItem> {
    let lane = r.event_reads(common::state_id()).expect("reads");
    lane.iter_items(0..lane.len()).map(|i| i.expect("an item reads")).collect()
}

/// The lane and the items of state track of the run under `root` give the items a walk gives, whole and by ranges,
/// and a lane's first look reads no page of puts.
fn agrees_with_a_walk(root: &Path, done: &RunClosed) -> Vec<EventItem> {
    let id = common::state_id();
    let walked = open(root, done, ReadMode::Salvage).events.items(id, None).expect("items").items;
    let (counted, pages) = counted_put_pages(root);
    assert!(pages >= 20, "{pages} pages of puts");
    let reads = Arc::clone(&counted.reads);
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let lane = r.event_reads(id).expect("reads");
    assert_eq!(lane.len(), walked.len() as u64, "every item, counted by the rows");
    let first = walked.first().map(|i| i.start);
    assert_eq!(lane.extent(), first.zip(walked.iter().map(|i| i.start).max()), "the extent");
    assert_eq!(reads.load(Ordering::Relaxed), 0, "pages of puts read for a lane's first look");
    drop(lane);
    assert_eq!(lane_items(&r), walked, "the lane's items");
    assert!(reads.load(Ordering::Relaxed) <= pages, "each page read once at most");
    assert_eq!(r.items(id, None).expect("items").items, walked, "the items");
    let last = walked.last().map_or(0, |i| i.start);
    for (a, b) in [
        (0, last / 3),
        (last / 3 + 1, last / 2),
        (last / 2, last + 1),
        (last / 7, last / 7 + 130),
    ] {
        let span = TickSpan::new(Tick(a), Tick(b)).expect("span");
        let want: Vec<_> = walked.iter().filter(|i| i.start >= a && i.start < b).cloned().collect();
        assert_eq!(r.items(id, Some(span)).expect("items").items, want, "the items of {a}..{b}");
    }
    assert!(r.damage().is_empty(), "a clean run: {:?}", r.damage());
    walked
}

/// Puts equal to the put before them, in one page, across pages and across pieces, are one item; a put equal to one
/// but the put before isn't. Fails with a row's count taken as the page's items.
#[test]
fn copies_of_puts_are_dropped_across_pages_and_pieces() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 1_500, |k| {
        let t = k * 60;
        let mut puts = vec![(t, k % 4); 1 + (k % 4) as usize];
        if k % 9 == 0 {
            puts.extend([(t, 100), (t, k % 4)]);
        }
        puts
    });
    let items = agrees_with_a_walk(root.path(), &done);
    assert!(items.len() < 1_500 * 2, "copies dropped: {} items", items.len());
    assert!(items.len() > 1_500, "puts between equal ones kept: {} items", items.len());
}

/// Puts out of order of tick, a late one before the newest, are items in order of start, ordinals as a walk gives
/// them. Fails with pages taken in file order as the order of start.
#[test]
fn puts_out_of_order_read_in_order_of_start() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 1_500, |k| {
        let t = k * 60;
        if k % 11 == 5 {
            vec![(t, 1), (t - 200, 2), (t + 5, 3)]
        } else {
            vec![(t, k % 3)]
        }
    });
    let items = agrees_with_a_walk(root.path(), &done);
    assert!(items.windows(2).all(|w| w[0].start <= w[1].start), "in order of start");
}

/// A page of puts that doesn't read is damage once a lane's read reaches its items, which are found without it. Fails with a
/// bad page read as no items, or read as a sound one.
#[test]
fn a_bad_page_is_damage_for_the_lane_reads_reaching_it() {
    let root = tempfile::tempdir().expect("scratch");
    let done = write(root.path(), 1_500, |k| vec![(k * 60, k % 5)]);
    let walked = open(root.path(), &done, ReadMode::Salvage)
        .events
        .items(common::state_id(), None)
        .expect("items")
        .items;
    let (counted, pages) = counted_put_pages(root.path());
    let (source, bad) = counted.chunks.lock().expect("no panic holds it")[pages / 2].clone();
    let mut pieces: Vec<Vec<u8>> = counted.pieces.iter().map(|p| p.to_vec()).collect();
    pieces[source][usize::try_from(bad.start).expect("an offset in memory")] ^= 0xff;
    let counted = crate::series_verdicts::Counted { pieces: pieces.into_iter().map(Arc::from).collect(), ..counted };
    let r = ChainReader::open_as(counted, ReadMode::Prefix, TrackOwner::Of(done.id.to_tape())).expect("open");
    let lane = r.event_reads(common::state_id()).expect("reads");
    assert_eq!(lane.len(), walked.len() as u64, "counted by the rows");
    assert_eq!(lane.get(0).expect("the first page reads").as_ref(), walked.first());
    assert!(r.damage().is_empty(), "no read reached the page: {:?}", r.damage());
    let items: Vec<_> = (0..lane.len()).filter_map(|o| lane.get(o).expect("found without the page")).collect();
    assert_eq!(items, walked, "each item");
    assert!(
        r.damage().iter().any(|d| d.source == source && d.offset == bad.start),
        "the page is damage: {:?}",
        r.damage()
    );
}

/// Steps `steps` of an events track and the state track's puts, three a step, in order of tick; with `back`, every
/// fourth step's first put 100 ticks before the step, among the puts of the step before.
fn step<R: Closes>(w: &mut common::W<R>, steps: std::ops::Range<i64>, back: bool) {
    for k in steps {
        for e in 0..6 {
            let t = Tick(k * 60 + e * 10);
            w.push(1, t, t, 0, &[k.to_le_bytes(); 16].concat()).expect("push");
        }
        for p in 0..3 {
            let t = Tick(k * 60 + p * 20 - if back && p == 0 && k % 4 == 0 { 100 } else { 0 });
            w.push(2, t, t, 0, &(k * 3 + p).to_le_bytes()).expect("put");
        }
    }
    w.seal_all().expect("seal");
}

/// What a lane, a read of a range and a state read of the state track give.
fn looks<P: eventfull_store::PieceSources + Sync>(r: &ChainReader<P>, k: i64) -> (Vec<EventItem>, Vec<EventItem>, Option<StateValue>) {
    let id = common::state_id();
    let range = TickSpan::new(Tick(k * 30), Tick(k * 30 + 200)).expect("a span");
    let items = r.items(id, Some(range)).expect("items").items;
    let at = r.state_at(id, Tick(k * 45)).expect("state").and_then(common::whole);
    (lane_items(r), items, at)
}

/// A reader refreshed while the writer puts on takes only the puts a refresh added into its state track's orders and
/// clusters, pieces cut and not, puts in order of tick and some back in time. Its lane, items and states are those of
/// a fresh open. Fails with a refresh that makes them again from every put.
#[test]
fn a_refreshed_state_track_orders_only_the_puts_a_refresh_added() {
    for (cut, back) in [(Some(8), false), (None, false), (Some(8), true), (None, true)] {
        let root = tempfile::tempdir().expect("scratch");
        let mut o = RunOptions::deterministic();
        o.sync = ww_tape::SyncPolicy::None;
        o.chunk_bytes = 2048;
        o.index.page_entries = Count::new(4);
        if let Some(c) = cut {
            o.cut.chunks = Count::new(c);
        }
        let mut w = common::start(root.path(), 9, o);
        let options = EventsOptions { window: None, chain: EventsChain::Shared };
        let h = w.w.get_mut().add_events_track_with(&ticks(), options).expect("track");
        w.events.insert(1, h);
        w.add_events_track(&common::state_track()).expect("state track");
        step(&mut w, 0..60, back);
        let run = w.id();
        let reopen = || RunReader::open(&common::project_path(root.path()), run, ReadMode::Prefix).expect("open");
        let mut r = reopen();
        let mut k = 60;
        for round in 0..30 {
            looks(&r.events, k);
            step(&mut w, k..k + 3, back);
            k += 3;
            let before = r.events.work();
            r.events.refresh().expect("refresh");
            let got = looks(&r.events, k);
            let ordered = r.events.work().since(&before).state_ordered;
            // nine puts, taken into the clusters and the order: what the refresh added, whatever the track holds
            assert!(
                ordered <= 27,
                "cut {cut:?} back {back} round {round}: {ordered} puts and pages ordered for 9 puts added"
            );
            assert_eq!(got, looks(&reopen().events, k), "cut {cut:?} back {back} round {round}: as a fresh open");
        }
        if cut.is_some() {
            assert!(r.events.pieces().len() > 4, "{} pieces: the writer cut pieces", r.events.pieces().len());
        }
        w.close(CloseAs::Closed).expect("close");
    }
}
