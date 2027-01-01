//! The view cache of bins (TL-91) against a naive model: every bin's count, flags and extent are those of its items,
//! whichever source built it; a pan reuses the tiles it keeps, unused tiles time out, new items drop the tiles they
//! change, and a lane read from bins shows what one read from the store does, allocating nothing warm.

use std::time::Duration;

use eventfull_datagen::Rng;
use eventfull_samples::{EventsRun, Item, LiveEvents};
use eventfull_store::JoinedReads;
use eventfull_time::{ClockKey, Tick};
use eventfull_view::Texts;
use eventfull_view::events::{self, Bin, BinCache, CountScale, EventLane, EventLaneInput, GroupGlyph, level_shift};
use eventfull_view::{Orientation, TimeAxis};
use exact_units::Magnitude;

use crate::events::{LANE_PX, LINE_PX, axis, plain, run_of, width};

/// (start, end, flags) of each item, sorted by start.
type Items = Vec<(i64, i64, u32)>;

/// Bursts of items a tick apart, idle stretches between, some spans and some flags: dense where a tile is searched,
/// sparse where it is walked.
fn mixed(seed: u64, n: usize) -> Items {
    let mut r = Rng::new(seed);
    let mut below = |n: u64| i64::try_from(r.next_u64() % n).expect("under n");
    let mut t = 0i64;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let burst = usize::try_from(1 + below(20_000)).expect("a small count");
        for _ in 0..burst.min(n - out.len()) {
            t += below(3);
            let end = if below(50) == 0 { t + below(5000) } else { t };
            let flags = if below(1000) == 0 { 1 << below(4) } else { 0 };
            out.push((t, end, flags));
        }
        t += below(2_000_000);
    }
    out
}

/// The bins of `items` at level `shift` meeting ticks `[lo, hi)`, counted one by one.
fn naive(items: &[(i64, i64, u32)], shift: u32, lo: i64, hi: i64) -> Vec<Bin> {
    let (k0, k1) = (lo >> shift, (hi - 1) >> shift);
    let mut out: Vec<Bin> = Vec::new();
    for (o, &(start, end, flags)) in items.iter().enumerate() {
        let (o, index) = (o as u64, start >> shift);
        if index < k0 || index > k1 {
            continue;
        }
        match out.last_mut() {
            Some(b) if b.index == index => {
                b.past = o + 1;
                b.count += 1;
                b.last_start = start;
                b.latest_end = b.latest_end.max(end.max(start));
                b.flags |= flags;
            }
            _ => out.push(Bin {
                index,
                first: o,
                past: o + 1,
                count: 1,
                first_start: start,
                last_start: start,
                latest_end: end.max(start),
                flags,
                unread: 0,
            }),
        }
    }
    out
}

/// What a bin says of its items: all but which chunks were checked.
fn said(bins: &[Bin]) -> Vec<Bin> {
    bins.iter().map(|b| Bin { unread: 0, ..*b }).collect()
}

fn run(items: &Items) -> EventsRun {
    run_of(Magnitude::pow10(9), items)
}

/// The bins `cache` gives of `reads` at `shift` over `[lo, hi)`.
fn cached(cache: &mut BinCache, reads: &JoinedReads<'_>, shift: u32, lo: i64, hi: i64) -> Vec<Bin> {
    let mut out = Vec::new();
    cache.bins(reads, ClockKey(7), shift, lo..hi, &mut out).expect("bins");
    said(&out)
}

#[test]
fn every_bin_is_its_items_whatever_built_it() {
    let items = mixed(3, 400_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end = items.last().expect("items").0 + 1;
    let mut cache = BinCache::default().with_walk_below(32);
    for shift in [0, 3, 8, 12, 16, 20] {
        for (lo, hi) in [
            (0, end),
            (end / 3, end / 3 + (end / 7)),
            (-5000, 70_000),
            (end - 1, end + 1_000_000),
        ] {
            if (hi - lo) >> shift > 1 << 20 {
                continue;
            }
            let fresh = cached(&mut BinCache::default().with_walk_below(32), &reads, shift, lo, hi);
            assert_eq!(fresh, naive(&items, shift, lo, hi), "shift {shift} [{lo}, {hi}) from the store");
            let kept = cached(&mut cache, &reads, shift, lo, hi);
            assert_eq!(kept, fresh, "shift {shift} [{lo}, {hi}) from a cache holding other levels");
        }
    }
    let s = cache.stats();
    assert!(s.walked > 0 && s.searched > 0 && s.compacted > 0 && s.reused > 0, "every source used: {s:?}");
}

/// A coarser level over a wider range than the finer one kept: the kept part joined, its edges from the store.
#[test]
fn zooming_out_joins_the_finer_level_and_fills_its_edges() {
    let items = mixed(11, 200_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end = items.last().expect("items").0 + 1;
    let mut cache = BinCache::default();
    let (lo, hi) = (end / 4, end / 2);
    cached(&mut cache, &reads, 6, lo, hi);
    let before = cache.stats();
    for shift in [7, 9, 14] {
        let wide = cached(&mut cache, &reads, shift, lo - end / 8, hi + end / 8);
        assert_eq!(wide, naive(&items, shift, lo - end / 8, hi + end / 8), "shift {shift}");
    }
    assert!(cache.stats().compacted > before.compacted, "{:?}", cache.stats());
}

/// The level of a point's ticks has 2 to 4 bins a point, a factor of two between levels.
#[test]
fn a_point_has_two_to_four_bins() {
    for tpp in [2.0, 3.0, 100.0, 1e6, 3.3e9] {
        let w = f64::from(1u32 << level_shift(tpp).min(31));
        assert!((2.0..4.0).contains(&(tpp / w)), "{tpp}: bins of {w}");
    }
}

#[test]
fn a_pan_reuses_the_tiles_it_keeps() {
    let items = mixed(5, 300_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end = items.last().expect("items").0 + 1;
    let mut cache = BinCache::default();
    let shift = 10;
    let span = end / 4;
    cached(&mut cache, &reads, shift, 0, span);
    let (tiles, built) = (cache.tiles(), cache.stats());
    let panned = cached(&mut cache, &reads, shift, span / 10, span + span / 10);
    assert_eq!(panned, naive(&items, shift, span / 10, span + span / 10));
    let s = cache.stats();
    let new = cache.tiles() - tiles;
    assert_eq!(s.walked + s.searched - built.walked - built.searched, new as u64, "only the new tiles built: {s:?}");
    let (lo, hi) = (span / 10, span + span / 10);
    let needed = (((hi - 1) >> (shift + 8)) - (lo >> (shift + 8)) + 1) as u64;
    assert!(new > 0 && new < 10, "a few new tiles: {new}");
    assert_eq!(s.reused - built.reused, needed - new as u64, "the rest reused: {s:?}");
}

#[test]
fn tiles_unused_past_the_timeout_go() {
    let items = mixed(9, 50_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end = items.last().expect("items").0 + 1;
    let mut cache = BinCache::new(Duration::from_secs(5));
    cache.set_now(Duration::from_secs(100));
    cached(&mut cache, &reads, 12, 0, end);
    cached(&mut cache, &reads, 8, 0, end / 10);
    cache.set_now(Duration::from_secs(103));
    cached(&mut cache, &reads, 8, 0, end / 10);
    let fine = cache.tiles();
    cache.set_now(Duration::from_secs(105));
    assert_eq!(cache.tiles(), fine, "nothing past the timeout yet");
    cache.set_now(Duration::from_secs(106));
    assert!(cache.tiles() < fine, "level 12, unused since 100 s, gone at 106 s");
    assert_eq!(cache.levels().collect::<Vec<_>>(), vec![8]);
    cache.set_now(Duration::from_secs(109));
    assert_eq!(cache.tiles(), 0, "all gone");
    assert_eq!(cached(&mut cache, &reads, 8, 0, end / 10), naive(&items, 8, 0, end / 10), "built again");
}

#[test]
fn new_items_drop_only_the_tiles_they_change() {
    let c = eventfull_samples::clock(ClockKey(7), Magnitude::pow10(9), "c").expect("a clock");
    let items = mixed(13, 120_000);
    let mut live = LiveEvents::new(c.clone(), "t").expect("a live run");
    let push = |live: &mut LiveEvents, it: &[(i64, i64, u32)]| {
        for &(a, b, f) in it {
            live.push(&Item { start: Tick(a), end: Tick(b), flags: f, payload: vec![] }).expect("a push");
        }
    };
    push(&mut live, items.get(..100_000).expect("items"));
    let end = items.last().expect("items").0 + 1;
    let mut cache = BinCache::default();
    let shift = 14;
    let before = cached(&mut cache, &live.reads().expect("reads"), shift, 0, end);
    assert_eq!(before, naive(items.get(..100_000).expect("items"), shift, 0, end));
    let built = cache.stats();
    push(&mut live, items.get(100_000..).expect("items"));
    let after = cached(&mut cache, &live.reads().expect("reads"), shift, 0, end);
    assert_eq!(after, naive(&items, shift, 0, end), "every new item counted");
    let s = cache.stats();
    assert!(s.dropped > built.dropped && s.reused > built.reused, "the tiles before the new items kept: {s:?}");
}

#[test]
fn another_track_or_clock_empties_the_cache() {
    let a = mixed(1, 20_000);
    let b: Items = a.iter().map(|&(s, e, f)| (s * 2, e * 2, f)).collect();
    let (ra, rb) = (run(&a), run(&b));
    let end = b.last().expect("items").0 + 1;
    let mut cache = BinCache::default();
    cached(&mut cache, &ra.reads().expect("reads"), 9, 0, end);
    let mut out = Vec::new();
    cache.bins(&ra.reads().expect("reads"), ClockKey(8), 9, 0..end, &mut out).expect("bins");
    assert_eq!(said(&out), naive(&a, 9, 0, end), "another clock");
    cache.clear();
    assert_eq!(cache.tiles(), 0);
    // same track id and clock: the host gives each lane its own cache, or clears it
    assert_eq!(cached(&mut cache, &rb.reads().expect("reads"), 9, 0, end), naive(&b, 9, 0, end));
}

fn input<'a>(
    a: &'a TimeAxis,
    r: &'a EventsRun,
    flags: &'a events::FlagTable,
    look: &'a dyn Fn(u64, u32, &mut Texts),
) -> EventLaneInput<'a> {
    EventLaneInput {
        axis: a,
        clock: r.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look,
        shown_at: None,
        explain: false,
        rows: None,
    }
}

/// Items the normal glyphs count, and the errors' flags, of the marks wholly in the lane.
fn counted(l: &EventLane) -> (u64, u32) {
    let inside = |m: &&events::Mark| m.reach.0 >= 0.0 && m.reach.1 <= 1000.0;
    let normal = l.marks.get(..l.errors_from).unwrap_or_default().iter().filter(inside).map(|m| m.count).sum();
    let errors = l.marks.get(l.errors_from..).unwrap_or_default().iter().filter(inside).fold(0, |f, m| f | m.flags);
    (normal, errors)
}

/// Zoomed out, a lane from bins counts the items and shows the errors a lane from the store does, at each zoom and
/// pan; laid out again over kept bins, it is the same lane and allocates nothing.
#[test]
fn a_lane_from_bins_shows_what_the_store_does() {
    let items = mixed(21, 500_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end_s = items.last().expect("items").0 as f64 / 1e9;
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let mut cache = BinCache::default();
    let mut lane = EventLane::default();
    for (start, span) in [(0.0, end_s), (end_s / 3.0, end_s / 5.0), (end_s / 3.0 + end_s / 50.0, end_s / 5.0)] {
        let a = axis(r.clock(), start, span, 1000.0);
        let inp = input(&a, &r, &flags, &look);
        let store = events::layout(&reads, &inp).expect("a lane");
        events::layout_into(&reads, &inp, Some(&mut cache), &mut lane).expect("a lane");
        assert!(cache.tiles() > 0, "[{start}, +{span}]: read from bins");
        assert!(lane.segments_read <= 4 * 1000 + 100, "about a segment a point: {}", lane.segments_read);
        let (n, e) = counted(&lane);
        let (sn, se) = counted(&store);
        assert_eq!(e, se, "[{start}, +{span}]: the same errors");
        let diff = n.abs_diff(sn) as f64 / sn.max(1) as f64;
        assert!(diff < 0.01, "[{start}, +{span}]: {n} items against {sn}");
        let first = lane.clone();
        let before = crate::alloc::count();
        events::layout_into(&reads, &inp, Some(&mut cache), &mut lane).expect("a lane");
        assert_eq!(crate::alloc::count() - before, 0, "a warm lane over kept bins allocates nothing");
        assert_eq!(lane, first);
    }
}

/// The items each normal mark holds: its ordinals and their count.
fn groups(l: &EventLane) -> Vec<(std::ops::Range<u64>, u64)> {
    l.marks
        .get(..l.errors_from)
        .unwrap_or_default()
        .iter()
        .map(|m| (m.ordinals.clone(), m.count))
        .collect()
}

/// Items `every` ticks apart and as long, `n` of them, the one in every `long` a tick longer than its neighbour leaves.
fn steady(n: i64, every: i64, long: i64) -> Items {
    (0..n).map(|i| (i * every, (i + 1) * every + i64::from(i % long == long - 1), 0)).collect()
}

/// Whether a lane reads bins or the store's segments never moves a group's edge: at every zoom and pan its groups hold
/// the same items, though a bin of ticks may reach over a cell line of ordinals (TL-218).
#[test]
fn a_group_holds_the_same_items_from_bins_and_from_the_store() {
    let items = steady(200_000, 1_000_003, 2_500);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end_s = items.last().expect("items").0 as f64 / 1e9;
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let mut cache = BinCache::default();
    let mut lane = EventLane::default();
    for step in 0..12 {
        let span = end_s / (1.0 + f64::from(step) * 0.17);
        let a = axis(r.clock(), end_s / 31.0 * f64::from(step % 3), span, 1000.0);
        let inp = input(&a, &r, &flags, &look);
        let store = events::layout(&reads, &inp).expect("a lane");
        events::layout_into(&reads, &inp, Some(&mut cache), &mut lane).expect("a lane");
        assert!(cache.tiles() > 0, "step {step}: read from bins");
        assert_eq!(groups(&lane), groups(&store), "step {step}, {span} s");
    }
}

/// A layer held to an edge before its last item, as a run being written is to the frame's run end, reads bins as a
/// whole one does: its groups before the edge are those of the whole layer, bar for bar, and it shows nothing past
/// the edge (TL-218).
#[test]
fn a_layer_held_to_an_edge_draws_its_bins() {
    let items = steady(200_000, 1_000_003, 2_500);
    let r = run(&items);
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let a = axis(r.clock(), 0.0, items.last().expect("items").0 as f64 / 1e9, 1000.0);
    let inp = input(&a, &r, &flags, &look);
    let lane = |to: Option<i64>| {
        let layer = events::EventLayer::new(r.reads().expect("reads"), i64::MIN, to).expect("a layer");
        let mut lane = EventLane::default();
        events::layout_layers_into(&[layer], &inp, &mut [BinCache::default()], &mut lane).expect("a lane");
        lane
    };
    let whole = lane(None);
    let edge = 199_900;
    let held = lane(Some(edge * 1_000_003));
    let (last, before) = held.marks.split_last().expect("marks");
    assert!(before.len() > 2, "groups before the edge: {}", before.len());
    assert_eq!(before, whole.marks.get(..before.len()).expect("as many"), "the groups before the edge");
    assert_eq!(last.ordinals.end, edge as u64, "nothing past the edge");
    let bars = |l: &EventLane, m: &events::Mark| match &m.glyph {
        events::Glyph::Group(g) => l.bins(g).to_vec(),
        _ => Vec::new(),
    };
    for (h, w) in before.iter().zip(&whole.marks) {
        assert_eq!(bars(&held, h), bars(&whole, w), "the bars of {:?}", h.ordinals);
    }
}

/// Under a build budget a lane's first layouts draw the store's segments, saying its bins are pending; each layout
/// builds on, and once built the lane is the one an unbounded cache lays out (TL-94).
#[test]
fn a_budget_spreads_the_first_build_over_layouts() {
    let items = mixed(23, 500_000);
    let r = run(&items);
    let reads = r.reads().expect("reads");
    let end_s = items.last().expect("items").0 as f64 / 1e9;
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let a = axis(r.clock(), 0.0, end_s, 1000.0);
    let inp = input(&a, &r, &flags, &look);
    let mut whole = EventLane::default();
    events::layout_into(&reads, &inp, Some(&mut BinCache::default()), &mut whole).expect("a lane");
    assert!(!whole.bins_pending, "no budget, nothing pending");
    let store = events::layout(&reads, &inp).expect("a lane");
    let budget = 20_000;
    let mut cache = BinCache::default();
    let mut lane = EventLane::default();
    let mut layouts = 0;
    loop {
        cache.set_budget(Some(budget));
        events::layout_into(&reads, &inp, Some(&mut cache), &mut lane).expect("a lane");
        layouts += 1;
        assert!(cache.spent() > 0 || !lane.bins_pending, "a pending layout builds something");
        if !lane.bins_pending {
            break;
        }
        assert_eq!(lane.marks, store.marks, "pending: the store's segments drawn");
        assert!(layouts < 1000, "the build ends");
    }
    assert!(layouts > 2, "the build spread over {layouts} layouts");
    assert_eq!(lane.marks, whole.marks, "built: the lane of an unbounded cache");
}

/// A lane's bins built ahead on another thread ([events::build_bins]) leave its layout nothing to build: with no
/// budget left it draws from them, the lane an unbounded cache lays out (TL-181).
#[test]
fn bins_built_ahead_on_a_thread_leave_the_layout_nothing_to_build() {
    let items = mixed(23, 500_000);
    let r = run(&items);
    let end_s = items.last().expect("items").0 as f64 / 1e9;
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let a = axis(r.clock(), 0.0, end_s, 1000.0);
    let inp = input(&a, &r, &flags, &look);
    let layers = [events::EventLayer::new(r.reads().expect("reads"), i64::MIN, None).expect("a layer")];
    let mut whole = EventLane::default();
    events::layout_layers_into(&layers, &inp, &mut [BinCache::default()], &mut whole).expect("a lane");
    let mut caches = [BinCache::default()];
    let pending = std::thread::scope(|s| {
        let (layers, caches, a, clock) = (&layers[..], &mut caches[..], &a, r.clock());
        let built = s.spawn(move || {
            let (flags, look) = (plain(), |_: u64, _: u32, _: &mut Texts| {});
            let width = |_: &str| 0.0;
            let inp = events::EventLaneInput {
                axis: a,
                clock,
                map: None,
                orientation: eventfull_view::Orientation::Horizontal,
                across_px: 24.0,
                flags: &flags,
                glyph: events::GroupGlyph::default(),
                scale: events::CountScale::default(),
                labels: false,
                width: &width,
                line_px: 0.0,
                look: &look,
                shown_at: None,
                explain: false,
                rows: None,
            };
            events::build_bins(layers, &inp, caches)
        });
        built.join().expect("no panic").expect("bins")
    });
    assert!(!pending, "no budget, every bin built");
    caches[0].set_budget(Some(0));
    let mut lane = EventLane::default();
    events::layout_layers_into(&layers, &inp, &mut caches, &mut lane).expect("a lane");
    assert!(!lane.bins_pending, "nothing left to build");
    assert_eq!(lane.marks, whole.marks, "the lane of bins built in its layout");
}
