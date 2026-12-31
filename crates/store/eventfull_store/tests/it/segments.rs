//! Segments for drawing (CORE-4) against a naive model, live and finished, with a test per defect of the removed
//! legacy engine's segmentation, and the invariants of the cut on aligned blocks (CORE-81): nesting across windows, pan
//! invariance, every group narrower than its window, and a cost bounded by the columns.

use eventfull_core::{Ends, EventsDef};
use eventfull_store::describe::track_def_id;
use eventfull_store::files::MovedFiles;
use eventfull_store::{ChunkChecks, CloseAs, EventReads, Follow, RunOptions, Segment, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use proptest::prelude::*;

use crate::common::{self, HOST};
use crate::live::cache;

fn def() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends: Ends::Spans, flags: true })
}

/// Items as (start, end, flags).
type Items = [(i64, i64, u32)];

/// A block's items: first start, last start, latest end, flags, count.
#[derive(Clone, Copy, Default)]
struct Sum {
    first: i64,
    last: i64,
    latest: i64,
    flags: u32,
    count: u64,
}

fn join(a: Sum, b: Sum) -> Sum {
    match (a.count, b.count) {
        (0, _) => b,
        (_, 0) => a,
        _ => Sum {
            first: a.first,
            last: b.last,
            latest: a.latest.max(b.latest),
            flags: a.flags | b.flags,
            count: a.count + b.count,
        },
    }
}

/// What [EventReads::segments] is meant to give, item by item: items in order of start, numbered from 0. Each item
/// belongs to its coarsest block (ordinals `k << s .. (k + 1) << s`) that holds one item or items spanning less than
/// `window`; the items of the range sharing a block make a segment.
fn naive(items: &Items, range: TickSpan, window: u64) -> Vec<Segment> {
    let (a, b) = (range.start().0, range.end().0);
    let inside = |s: i64| if a == b { s == a } else { a <= s && s < b };
    // items starting before the range that reach into it, each alone
    let mut out: Vec<Segment> = (0..items.len())
        .filter(|&i| items[i].0 < a && items[i].1 > a)
        .map(|i| Segment::Single {
            ordinal: i as u64,
            start: items[i].0,
            end: items[i].1,
            flags: items[i].2,
        })
        .collect();
    // the blocks of each size, bottom up, until one holds every item
    let mut levels: Vec<Vec<Sum>> = vec![
        items
            .iter()
            .map(|&(s, e, f)| Sum { first: s, last: s, latest: e.max(s), flags: f, count: 1 })
            .collect(),
    ];
    while levels.last().expect("the items' level").len() > 1 {
        let below = levels.last().expect("the items' level");
        levels.push(below.chunks(2).map(|p| p.iter().copied().fold(Sum::default(), join)).collect());
    }
    let segment = |n: &Sum| n.count == 1 || i128::from(n.latest) - i128::from(n.first) < i128::from(window);
    // each item's coarsest segment block
    let key = |i: usize| {
        (0..levels.len())
            .rev()
            .find(|&s| segment(&levels[s][i >> s]))
            .map(|s| (s, i >> s))
            .expect("the top block holds every item")
    };
    let mut i = 0;
    while i < items.len() {
        if !inside(items[i].0) {
            i += 1;
            continue;
        }
        let k = key(i);
        let mut n = Sum::default();
        let first = i;
        while i < items.len() && inside(items[i].0) && key(i) == k {
            let (s, e, f) = items[i];
            n = join(n, Sum { first: s, last: s, latest: e.max(s), flags: f, count: 1 });
            i += 1;
        }
        out.push(match n.count {
            1 => Segment::Single {
                ordinal: first as u64,
                start: items[first].0,
                end: items[first].1,
                flags: items[first].2,
            },
            c => Segment::Group {
                first: first as u64,
                past: i as u64,
                count: c,
                start: n.first,
                end: n.latest,
                flags: n.flags,
                unread: 0,
            },
        });
    }
    out
}

/// Items of a leaf block: an overview cuts no finer.
const LEAF: usize = 2048;

/// What [EventReads::segments] with [ChunkChecks::Overview] is meant to give: each item belongs to its coarsest
/// segment block of [LEAF] items or more, else to its leaf block; a segment is all the items of such a block. Given:
/// the segments holding items of the leaf blocks from that of the first item starting at or after the range's start
/// to that of the last item starting before its end, after those before them whose items reach past the range's
/// start; when no item starts in the range, the block holding the first item after it too when it starts before that
/// item's leaf block and reaches in.
fn naive_overview(items: &Items, range: TickSpan, window: u64) -> Option<Vec<Segment>> {
    let (a, b) = (range.start().0, range.end().0);
    let past = if a == b { a.checked_add(1) } else { Some(b) };
    let mut levels: Vec<Vec<Sum>> = vec![
        items
            .iter()
            .map(|&(s, e, f)| Sum { first: s, last: s, latest: e.max(s), flags: f, count: 1 })
            .collect(),
    ];
    while levels.last().expect("the items' level").len() > 1 {
        let below = levels.last().expect("the items' level");
        levels.push(below.chunks(2).map(|p| p.iter().copied().fold(Sum::default(), join)).collect());
    }
    let leaf = LEAF.trailing_zeros() as usize;
    let segment = |n: &Sum| n.count == 1 || i128::from(n.latest) - i128::from(n.first) < i128::from(window);
    // each item's block: its first ordinal and the next block's
    let key = |i: usize| {
        let s = (leaf..levels.len()).rev().find(|&s| segment(&levels[s][i >> s])).unwrap_or(leaf);
        (i >> s << s, ((i >> s) + 1) << s)
    };
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for i in 0..items.len() {
        if blocks.last() != Some(&key(i)) {
            blocks.push(key(i));
        }
    }
    let make = |(f, p): (usize, usize)| {
        let p = p.min(items.len());
        let n = items[f..p].iter().fold(Sum::default(), |n, &(s, e, fl)| {
            join(n, Sum { first: s, last: s, latest: e.max(s), flags: fl, count: 1 })
        });
        match n.count {
            1 => Segment::Single { ordinal: f as u64, start: n.first, end: n.latest, flags: n.flags },
            c => Segment::Group {
                first: f as u64,
                past: p as u64,
                count: c,
                start: n.first,
                end: n.latest,
                flags: n.flags,
                unread: 0,
            },
        }
    };
    let first = items.iter().position(|i| i.0 >= a);
    let last = items.iter().rposition(|i| past.is_none_or(|p| i.0 < p));
    let (lo, hi) = match (first, last) {
        (Some(f), Some(l)) if f / LEAF <= l / LEAF => (f / LEAF * LEAF, (l / LEAF + 1) * LEAF),
        (Some(f), _) => (f / LEAF * LEAF, f / LEAF * LEAF),
        (None, _) => (items.len(), items.len()),
    };
    // the block of the range's first segment, or of the first item after it, starts where reaching blocks end
    let limit = first.map_or(items.len(), |f| key(f / LEAF * LEAF).0);
    let reaches = |bl: &(usize, usize)| make(*bl).end() > a;
    // a wide leaf block of the range is cut finer from the range's items: not a zoomed-out read
    let wide = |bl: &(usize, usize)| {
        let n = items[bl.0..bl.1.min(items.len())].iter().fold(Sum::default(), |n, &(s, e, f)| {
            join(n, Sum { first: s, last: s, latest: e.max(s), flags: f, count: 1 })
        });
        bl.1 - bl.0 == LEAF && !segment(&n)
    };
    let selected: Vec<&(usize, usize)> = if lo < hi {
        blocks.iter().filter(|bl| bl.0 < hi && bl.1 > lo).collect()
    } else {
        blocks.iter().filter(|bl| first.is_some() && **bl == key(lo)).collect()
    };
    // an item reaching in is an item of the range: a wide leaf block holding one is cut finer too
    let reaching = blocks.iter().filter(|bl| bl.1.min(items.len()) <= limit && reaches(bl));
    if selected.iter().copied().chain(reaching).any(wide) {
        return None;
    }
    let mut out: Vec<Segment> = blocks
        .iter()
        .filter(|bl| bl.1.min(items.len()) <= limit && reaches(bl))
        .map(|bl| make(*bl))
        .collect();
    if lo < hi {
        out.extend(blocks.iter().filter(|bl| bl.0 < hi && bl.1 > lo).map(|bl| make(*bl)));
    } else if first.is_some() && key(lo).0 < lo && reaches(&key(lo)) {
        out.push(make(key(lo)));
    }
    Some(out)
}

/// The segments of one query from a live snapshot and from the finished run.
type LiveAndFinished = (Vec<Segment>, Vec<Segment>);

/// A run of [def] holding `items` (pushed in the order given), cut into chunks of `chunk`: the segments of each of
/// `queries` (range, window) from a live snapshot before the finish and from the finished run, with `checks`, and
/// the chunks the finished run's reads parsed for each.
fn segments_of(
    items: &Items,
    chunk: u32,
    reorder: u32,
    queries: &[(TickSpan, u64)],
    checks: ChunkChecks,
) -> (Vec<LiveAndFinished>, Vec<usize>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk;
    o.window = reorder;
    let mut w = common::W::create(root.path(), &common::run_record(7), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    for (s, e, f) in items {
        w.push(1, Tick(*s), Tick(*e), *f, b"").expect("push");
    }
    let id = track_def_id(&def());
    let snap = w.live().snapshot();
    let live: Vec<Vec<Segment>> = queries
        .iter()
        .map(|&(range, window)| match snap.tracks.get(&id) {
            Some(t) => t
                .reads(cache())
                .expect("snapshot reads")
                .with_checks(checks)
                .segments(range, window)
                .expect("live segments")
                .collect::<Result<_, _>>()
                .expect("live segments"),
            None => Vec::new(),
        })
        .collect();
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    let mut parses = Vec::new();
    let finished: Vec<Vec<Segment>> = queries
        .iter()
        .map(|&(range, window)| {
            let reads = r.event_reads(id).expect("reads").with_checks(checks);
            let got = reads.segments(range, window).expect("segments").collect::<Result<Vec<_>, _>>().expect("segments");
            parses.push(reads.parses());
            got
        })
        .collect();
    (live.into_iter().zip(finished).collect(), parses)
}

/// [segments_of] one query with strict checks, live and finished: no group takes a chunk unread.
fn segments(items: &Items, chunk: u32, reorder: u32, range: TickSpan, window: u64) -> (Vec<Segment>, Vec<Segment>) {
    segments_of(items, chunk, reorder, &[(range, window)], ChunkChecks::Strict).0.remove(0)
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("start at or before end")
}

/// Segments over every tick, the same live and finished.
fn all(items: &Items, chunk: u32, window: u64) -> Vec<Segment> {
    let (live, finished) = segments(items, chunk, 0, span(i64::MIN, i64::MAX), window);
    assert_eq!(live, finished, "live and finished");
    finished
}

fn single(ordinal: u64, start: i64, end: i64, flags: u32) -> Segment {
    Segment::Single { ordinal, start, end, flags }
}

fn group(first: u64, past: u64, start: i64, end: i64, flags: u32) -> Segment {
    Segment::Group { first, past, count: past - first, start, end, flags, unread: 0 }
}

/// The segments of the range, without the items reaching in from before it.
fn in_range(segs: &[Segment], range: TickSpan) -> Vec<Segment> {
    segs.iter().copied().filter(|s| s.start() >= range.start().0).collect()
}

/// `segs` as if every chunk was read: unread counts zeroed.
fn read_all(segs: &[Segment]) -> Vec<Segment> {
    segs.iter()
        .map(|s| match *s {
            Segment::Group { first, past, count, start, end, flags, .. } => {
                Segment::Group { first, past, count, start, end, flags, unread: 0 }
            }
            single => single,
        })
        .collect()
}

/// Every segment of `fine` lies inside one segment of `coarse`.
fn nested(fine: &[Segment], coarse: &[Segment]) -> bool {
    fine.iter().all(|f| {
        let o = f.ordinals();
        coarse.iter().any(|c| c.ordinals().start <= o.start && o.end <= c.ordinals().end)
    })
}

/// Where a new segment starts, strictly inside the ordinals `inside`.
fn cuts(segs: &[Segment], inside: core::ops::Range<u64>) -> Vec<u64> {
    segs.iter().map(|s| s.ordinals().start).filter(|o| inside.start < *o && *o < inside.end).collect()
}

/// The ordinals of the items of `segs`, first to last.
fn spread(segs: &[Segment]) -> core::ops::Range<u64> {
    segs.first().map_or(0, |s| s.ordinals().start)..segs.last().map_or(0, |s| s.ordinals().end)
}

/// Items with gaps: `steps` of (gap, length, flags) from tick -100, then the ticks of the run's ends.
fn walk(steps: &[(i64, i64, u32)]) -> (Vec<(i64, i64, u32)>, i64) {
    let mut t = -100;
    let items = steps
        .iter()
        .map(|(gap, len, f)| {
            t += gap;
            (t, t + len, *f)
        })
        .collect();
    (items, t)
}

/// Checks 1 to 4 of the module docs of `eventfull_store::read::segments` on `items`: two windows and two ranges, each
/// answer the naive model's, live and finished.
fn invariants(items: &Items, chunk: u32, ranges: [TickSpan; 2], windows: [u64; 2]) -> Result<(), TestCaseError> {
    let queries: Vec<(TickSpan, u64)> = ranges.iter().flat_map(|r| windows.iter().map(move |w| (*r, *w))).collect();
    let (got, _) = segments_of(items, chunk, 0, &queries, ChunkChecks::Strict);
    for ((range, window), (live, finished)) in queries.iter().zip(&got) {
        let want = naive(items, *range, *window);
        prop_assert_eq!(finished, &want, "finished, window {}, range {:?}", window, range);
        prop_assert_eq!(live, &want, "live, window {}, range {:?}", window, range);
        // 3: a group spans less than its window
        for s in in_range(finished, *range) {
            if s.count() > 1 {
                prop_assert!(i128::from(s.end()) - i128::from(s.start()) < i128::from(*window), "{:?} at window {}", s, window);
            }
        }
    }
    // an overview zoomed out reads no chunk and gives the naive overview's segments, each a union of whole segments of
    // the strict cut over the whole track; zoomed in it reads only the chunks holding the range's items, those reaching in included, and gives the
    // strict segments between the range's outer leaf blocks; live and finished alike
    let (overview, parses) = segments_of(items, chunk, 0, &queries, ChunkChecks::Overview);
    let everything = span(i64::MIN, i64::MAX);
    let mut zoomed_out = Vec::new();
    for (q, ((range, window), (live, finished))) in queries.iter().zip(&overview).enumerate() {
        prop_assert_eq!(
            &read_all(live),
            &read_all(finished),
            "overview live and finished, window {}, range {:?}",
            window,
            range
        );
        let want = naive_overview(items, *range, *window);
        zoomed_out.push(want.is_some());
        let Some(want) = want else {
            let exact = exact_ordinals(items, *range);
            // the chunks holding items of the range, those reaching in included, and those at its ends
            let mut held: Vec<u64> = (0..exact.start)
                .filter(|&o| items[o as usize].1 > range.start().0)
                .chain(exact.clone())
                .map(|o| o / u64::from(chunk))
                .collect();
            held.dedup();
            let chunks = held.len() + if exact.is_empty() { 2 } else { 0 };
            prop_assert!(
                parses[q] <= chunks,
                "window {}, range {:?}: {} chunks read for {:?}",
                window,
                range,
                parses[q],
                exact
            );
            let l = LEAF as u64;
            let inner = exact.start.div_ceil(l) * l..exact.end / l * l;
            let within = |segs: &[Segment]| -> Vec<Segment> {
                read_all(segs)
                    .into_iter()
                    .filter(|s| inner.start <= s.ordinals().start && s.ordinals().end <= inner.end)
                    .collect()
            };
            prop_assert_eq!(
                within(finished),
                within(&got[q].1),
                "overview as strict inside, window {}, range {:?}",
                window,
                range
            );
            for o in exact.clone() {
                let holding = finished.iter().filter(|s| s.ordinals().contains(&o)).count();
                prop_assert_eq!(holding, 1, "item {} in one segment, window {}, range {:?}", o, window, range);
            }
            continue;
        };
        prop_assert_eq!(parses[q], 0, "an overview zoomed out parsed chunks, window {}, range {:?}", window, range);
        prop_assert_eq!(&read_all(finished), &want, "overview finished, window {}, range {:?}", window, range);
        let strict = naive(items, everything, *window);
        for o in &want {
            let inside: Vec<&Segment> = strict
                .iter()
                .filter(|s| o.ordinals().start <= s.ordinals().start && s.ordinals().end <= o.ordinals().end)
                .collect();
            prop_assert_eq!(inside.iter().map(|s| s.count()).sum::<u64>(), o.count(), "{:?} of whole strict segments", o);
        }
    }
    for (j, w) in windows.iter().enumerate() {
        if !(zoomed_out[j] && zoomed_out[2 + j]) {
            continue;
        }
        let (a, b) = (&overview[j].1, &overview[2 + j].1);
        let (sa, sb) = (spread(a), spread(b));
        let both = sa.start.max(sb.start)..sa.end.min(sb.end);
        prop_assert_eq!(cuts(a, both.clone()), cuts(b, both), "overview cuts, window {}", w);
    }
    let (lo, hi) = (windows[0].min(windows[1]), windows[0].max(windows[1]));
    for (k, range) in ranges.iter().enumerate() {
        // 1: the finer window's segments lie inside the coarser window's
        let at = |w: u64| in_range(&got[2 * k + usize::from(w != windows[0])].1, *range);
        prop_assert!(nested(&at(lo), &at(hi)), "window {} inside {}, range {:?}", lo, hi, range);
    }
    for (j, w) in windows.iter().enumerate() {
        // 2: the cuts inside both ranges' items are the same
        let (a, b) = (in_range(&got[j].1, ranges[0]), in_range(&got[2 + j].1, ranges[1]));
        let (sa, sb) = (spread(&a), spread(&b));
        let both = sa.start.max(sb.start)..sa.end.min(sb.end);
        prop_assert_eq!(cuts(&a, both.clone()), cuts(&b, both), "window {}", w);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Equal starts, spans, overlaps, flags; any windows and ranges; chunks of 2 to 128: the naive model's segments,
    /// live and finished, every item in the range once, flags ORed; nesting and pan invariance across the pairs.
    #[test]
    fn segments_match_a_naive_model(
        steps in prop::collection::vec((0i64..20, prop_oneof![Just(0i64), 0i64..60], 0u32..8), 0..300),
        windows in (prop_oneof![Just(0u64), 0u64..150], 0u64..400).prop_map(|(a, b)| [a, b]),
        from in [0u64..1000, 0u64..1000],
        len in (prop_oneof![Just(0i64), 0i64..3000], 0i64..3000).prop_map(|(a, b)| [a, b]),
        chunk in prop_oneof![Just(2u32), Just(7), Just(128)],
    ) {
        let (items, t) = walk(&steps);
        let ranges = [0, 1].map(|k| {
            let a = -110 + ((from[k]).cast_signed() % (t + 120).max(1));
            span(a, a + len[k])
        });
        invariants(&items, chunk, ranges, windows)?;
        let range = ranges[0];
        let (_, finished) = segments(&items, chunk, 0, range, windows[0]);
        let covered: Vec<u64> = finished.iter().flat_map(|s| s.ordinals()).collect();
        let (a, b) = (range.start().0, range.end().0);
        let shown = |i: &(i64, i64, u32)| (i.0 < a && i.1 > a) || range.overlaps(span(i.0, i.0)) && (a != b || i.0 == a);
        let inside: Vec<u64> = (0..items.len() as u64).filter(|&o| shown(&items[o as usize])).collect();
        prop_assert_eq!(covered, inside);
    }

    /// Tracks of thousands of items with idle stretches, past a leaf block of 2048 so the leaf nodes and the block
    /// summaries answer: the naive model's segments, nesting and pan invariance, at windows from an item to the run.
    #[test]
    fn segments_of_long_tracks_with_idle_stretches(
        bursts in prop::collection::vec((1usize..400, prop_oneof![4 => 0i64..5, 1 => 0i64..60_000], 1i64..20_000), 1..30),
        windows in [0u64..50_000, 0u64..2_000_000],
        from in [0.0f64..1.0, 0.0f64..1.0],
        len in [0.0f64..1.0, 0.0f64..1.0],
        chunk in prop_oneof![Just(7u32), Just(300), Just(4096)],
    ) {
        let steps: Vec<(i64, i64, u32)> = bursts
            .iter()
            .enumerate()
            .flat_map(|(k, &(n, len, idle))| (0..n).map(move |i| (if i == 0 { idle } else { 3 }, len, u32::from(i % 97 == 0) << (k % 3))))
            .collect();
        let (items, t) = walk(&steps);
        let whole = (t + 100) as f64;
        let ranges = [0, 1].map(|k| {
            let a = -100 + (from[k] * whole) as i64;
            span(a, a + (len[k] * whole) as i64)
        });
        invariants(&items, chunk, ranges, windows)?;
    }
}

#[test]
fn s1_flags_stay_with_their_items() {
    let items = [(0, 0, 1), (1, 1, 2), (100, 100, 4)];
    assert_eq!(all(&items, 128, 10), vec![group(0, 2, 0, 1, 3), single(2, 100, 100, 4)]);
}

#[test]
fn s2_items_with_equal_starts_count_once() {
    let items = [(5, 5, 0), (5, 5, 0), (5, 5, 0)];
    assert_eq!(all(&items, 128, 10), vec![group(0, 3, 5, 5, 0)]);
    assert_eq!(all(&items, 2, 0), vec![single(0, 5, 5, 0), single(1, 5, 5, 0), single(2, 5, 5, 0)]);
}

#[test]
fn s3_overlapping_items_appear_once() {
    let items = [(0, 50, 0), (10, 20, 0), (15, 60, 0)];
    assert_eq!(all(&items, 128, 5), vec![single(0, 0, 50, 0), single(1, 10, 20, 0), single(2, 15, 60, 0)]);
}

#[test]
fn s4_a_groups_end_is_its_latest_end() {
    assert_eq!(all(&[(0, 8, 0), (1, 2, 0)], 128, 10), vec![group(0, 2, 0, 8, 0)]);
}

#[test]
fn s5_items_out_of_order_are_counted_where_they_go() {
    let (live, finished) = segments(&[(10, 10, 1), (5, 5, 2), (12, 12, 4)], 128, 4, span(i64::MIN, i64::MAX), 3);
    // ordinals 1 and 2 are 2 ticks apart but in different blocks: 0..2 and 2..4 span 3 ticks or more
    let want = vec![single(0, 5, 5, 2), single(1, 10, 10, 1), single(2, 12, 12, 4)];
    assert_eq!(
        segments(&[(10, 10, 1), (5, 5, 2), (12, 12, 4)], 128, 4, span(i64::MIN, i64::MAX), 8).1,
        vec![group(0, 3, 5, 12, 7)],
        "a wider window takes the block of all three"
    );
    assert_eq!(live, want);
    assert_eq!(finished, want);
}

#[test]
fn s6_s11_any_window_on_items_written_before_it() {
    let items: Vec<_> = (0..1000).map(|i| (i * 3, i * 3, (i % 3) as u32)).collect();
    for w in [0, 1, 3, 4, 100, 2998, 2999, 3000, u64::MAX] {
        assert_eq!(all(&items, 64, w), naive(&items, span(i64::MIN, i64::MAX), w), "window {w}");
    }
    assert_eq!(all(&items, 64, 2998), vec![group(0, 1000, 0, 2997, 3)], "a window wider than the track: one group");
}

#[test]
fn s8_an_item_a_window_away_starts_a_new_segment() {
    let items = [(0, 0, 0), (10, 10, 0)];
    assert_eq!(all(&items, 128, 10), vec![single(0, 0, 0, 0), single(1, 10, 10, 0)]);
    assert_eq!(all(&items, 128, 11), vec![group(0, 2, 0, 10, 0)]);
    assert_eq!(all(&[(0, 10, 0)], 128, 10), vec![single(0, 0, 10, 0)], "an item a window wide stands alone");
}

#[test]
fn s9_groups_cross_chunks() {
    let items: Vec<_> = (0..500).map(|i| (i, i + (i % 5), 1 << (i % 4))).collect();
    for w in [0, 3, 50, 1000] {
        let whole = all(&items, 4096, w);
        assert_eq!(all(&items, 2, w), whole, "window {w}");
        assert_eq!(all(&items, 7, w), whole, "window {w}");
    }
}

#[test]
fn s10_ticks_near_the_limits_and_the_widest_window() {
    let items = [
        (i64::MIN, i64::MIN, 1),
        (i64::MIN + 1, 0, 2),
        (i64::MAX - 1, i64::MAX, 4),
        (i64::MAX, i64::MAX, 8),
    ];
    // from i64::MIN to i64::MAX is u64::MAX ticks: not narrower than the widest window
    let every = span(i64::MIN, i64::MAX);
    assert_eq!(segments(&items, 128, 0, every, u64::MAX).1[..1], [group(0, 2, i64::MIN, 0, 3)]);
    // [i64::MIN, i64::MAX) leaves out the item at i64::MAX; an instant range at it holds it
    assert_eq!(segments(&items, 128, 0, every, u64::MAX).1[1..], [single(2, i64::MAX - 1, i64::MAX, 4)]);
    assert_eq!(segments(&items, 128, 0, span(i64::MAX, i64::MAX), u64::MAX).1, [single(3, i64::MAX, i64::MAX, 8)]);
    let near: Vec<_> = items[..3].to_vec();
    assert_eq!(all(&near, 128, 2), naive(&near, every, 2));
    assert_eq!(
        all(&near, 128, 2),
        vec![
            single(0, i64::MIN, i64::MIN, 1),
            single(1, i64::MIN + 1, 0, 2),
            single(2, i64::MAX - 1, i64::MAX, 4)
        ]
    );
    assert_eq!(all(&items, 128, 0).len(), 3);
}

#[test]
fn s12_a_narrow_range_reads_only_its_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 1024;
    let mut w = common::W::create(root.path(), &common::run_record(8), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    for i in 0..200_000i64 {
        w.push(1, Tick(i * 1000), Tick(i * 1000 + 10), 0, b"").expect("push");
    }
    let id = track_def_id(&def());
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&id).expect("the track");
    let c = cache();
    // zoomed in, an overview reads the range's chunk alone and cuts its items as strict does
    let overview: EventReads<'_> = t.reads(c.clone()).expect("reads");
    let got: Vec<Segment> = overview
        .segments(span(100_000_000, 100_010_000), 5000)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    assert_eq!(got.iter().map(Segment::count).sum::<u64>(), 10);
    assert_eq!(c.checks(), 1, "an overview reads the range's chunk alone");
    let reads: EventReads<'_> = t.reads(c.clone()).expect("reads").with_checks(ChunkChecks::Strict);
    let got: Vec<Segment> = reads
        .segments(span(100_000_000, 100_010_000), 5000)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    assert_eq!(got.iter().map(Segment::count).sum::<u64>(), 10);
    assert!(c.checks() <= 2, "{} chunks read", c.checks());
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn edges() {
    assert_eq!(all(&[], 128, 10), vec![]);
    assert_eq!(all(&[(3, 9, 1)], 128, 10), vec![single(0, 3, 9, 1)]);
    let at_one_tick: Vec<_> = (0..300).map(|_| (7, 7, 0)).collect();
    assert_eq!(all(&at_one_tick, 64, 1), vec![group(0, 300, 7, 7, 0)]);
    assert_eq!(all(&at_one_tick, 64, 0).len(), 300);
    let (live, finished) = segments(&at_one_tick, 64, 0, span(7, 7), 1);
    assert_eq!((live.len(), finished), (1, vec![group(0, 300, 7, 7, 0)]), "an instant range: the items at its tick");
}

#[test]
fn a_long_span_crossing_the_left_edge_is_drawn() {
    // a span from 0 to 1000, then dense instants; the view starts at 500
    let mut items = vec![(0, 1000, 1), (10, 20, 2), (400, 500, 4)];
    items.extend((0..50).map(|i| (600 + i, 600 + i, 8)));
    let (live, finished) = segments(&items, 4, 0, span(500, 2000), 100);
    // the blocks holding ordinal 3 hold the span reaching in or the one ending at the edge: it stands alone
    let want = vec![
        single(0, 0, 1000, 1),
        single(3, 600, 600, 8),
        group(4, 8, 601, 604, 8),
        group(8, 16, 605, 612, 8),
        group(16, 32, 613, 628, 8),
        group(32, 53, 629, 649, 8),
    ];
    assert_eq!(finished, want, "the span reaching in comes first; one ending at the edge doesn't");
    assert_eq!(live, want);
    let (_, at) = segments(&items, 4, 0, span(700, 700), 100);
    assert_eq!(at, vec![single(0, 0, 1000, 1)], "an instant range inside the span");
    let w0 = segments(&items, 4, 0, span(i64::MIN, i64::MAX), 0).1;
    assert_eq!(w0.len(), items.len(), "window 0: every item alone");
}

/// A finished run of [def] holding `n` items in bursts of 37 three ticks apart, 10 000 ticks between bursts, cut
/// into chunks of `chunk`, read with `checks`; its folder kept by the guard.
fn bursts(n: i64, chunk: u32) -> (tempfile::TempDir, eventfull_store::ChainReader<eventfull_store::PieceFiles>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk;
    let mut w = common::W::create(root.path(), &common::run_record(9), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    for i in 0..n {
        let t = i / 37 * 10_000 + i % 37 * 3;
        w.push(1, Tick(t), Tick(t + 2), u32::from(i % 1000 == 0), b"").expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    (root, r)
}

/// The shift of the block holding `n` ordinals.
fn top(n: u64) -> u64 {
    u64::from((n - 1).bit_width())
}

/// Zoomed out over a finished run, an overview reads no chunk, and the blocks looked at are at most twice the
/// segments given, plus a path down from the top: within the module docs' bound of `2 (C + 2 + L)` per size.
#[test]
fn zoomed_out_segments_read_no_chunk_and_look_at_few_blocks() {
    let n = 300_000;
    let (_root, r) = bursts(n, 4096);
    let reads = r.event_reads(track_def_id(&def())).expect("reads");
    let (first, last) = reads.extent().expect("items");
    // zoomed out: a column holds more items than a leaf block, as 10 M items in 1600 columns do
    let columns = 40u64;
    let window = (last - first) as u64 / columns;
    let mut segs = reads.segments(span(first, last + 1), window).expect("segments");
    let given: Vec<Segment> = segs.by_ref().collect::<Result<_, _>>().expect("segments");
    let visits = segs.visits() as u64;
    let (count, levels) = (given.len() as u64, top(n as u64) + 1);
    assert_eq!(given.iter().map(Segment::count).sum::<u64>(), n as u64);
    assert_eq!(reads.parses(), 0, "an overview zoomed out reads no chunk");
    assert!(visits <= 2 * (count + levels), "{visits} blocks looked at for {count} segments");
    assert!(visits <= 2 * (columns + 2) * levels, "{visits} blocks for {columns} columns");
}

/// Below a leaf block the cut takes blocks of 16 items or more from the sums the parsed chunks keep, also where the
/// chunks start off the blocks' alignment: no item is decoded while every column is wider than 32 items, and under 16
/// items only the blocks of 16 it cuts. Zoomed out over thousands of chunks, the walk for items reaching in looks at
/// the chunks without leaf nodes, not at every chunk.
#[test]
fn below_a_leaf_block_the_cut_decodes_no_item_down_to_16() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 200;
    let mut w = common::W::create(root.path(), &common::run_record(9), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    let n = 200_000i64;
    for i in 0..n {
        w.push(1, Tick(i * 10), Tick(i * 10 + 1), u32::from(i % 97 == 0), b"").expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    let id = track_def_id(&def());
    // items 30 000 to 33 999
    let range = span(300_000, 340_000);
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        let reads = r.event_reads(id).expect("reads").with_checks(checks);
        // 50 items a column: blocks of 32
        let mut segs = reads.segments(range, 500).expect("segments");
        let given: Vec<Segment> = segs.by_ref().collect::<Result<_, _>>().expect("segments");
        assert_eq!(given.iter().map(Segment::count).sum::<u64>(), 4000, "{checks:?}");
        assert_eq!(segs.items_decoded(), 0, "{checks:?}: {} items decoded", segs.items_decoded());
        // 5 items a column: blocks of 4, the items of each block of 16 decoded once
        let mut segs = reads.segments(range, 50).expect("segments");
        let given: Vec<Segment> = segs.by_ref().collect::<Result<_, _>>().expect("segments");
        assert_eq!(given.iter().map(Segment::count).sum::<u64>(), 4000, "{checks:?}");
        assert!(segs.items_decoded() <= 4000 + 2 * 16, "{checks:?}: {} items decoded", segs.items_decoded());
    }
    // 1000 chunks, 40 columns zoomed out
    let reads = r.event_reads(id).expect("reads");
    let columns = 40u64;
    let mut segs = reads.segments(span(0, n * 10), (n * 10) as u64 / columns).expect("segments");
    let given: Vec<Segment> = segs.by_ref().collect::<Result<_, _>>().expect("segments");
    assert_eq!(given.iter().map(Segment::count).sum::<u64>(), n as u64);
    let levels = top(n as u64) + 1;
    assert!(
        segs.visits() as u64 <= 2 * (columns + 2) * levels,
        "{} blocks and entries for {columns} columns",
        segs.visits()
    );
    let mid = span(n * 5, n * 5 + 20_000);
    let mut segs = reads.segments(mid, 20_000 / columns).expect("segments");
    let given = segs.by_ref().collect::<Result<Vec<Segment>, _>>().expect("segments").len() as u64;
    // the segments and two paths down from the top: none past the 500 chunks before the range
    assert!(
        segs.visits() as u64 <= 2 * (given + 2 * levels),
        "{} blocks and entries for {given} segments",
        segs.visits()
    );
}

/// A piece lost leaves ordinals out: a block under a leaf block over the gap counts the items held, not its ordinals.
#[test]
fn a_block_over_lost_ordinals_counts_the_items_held() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 200;
    o.cut.chunks = exact_units::Count::new(2);
    let mut w = common::W::create(root.path(), &common::run_record(9), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    for i in 0..4000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10 + 1), 0, b"").expect("push");
    }
    let at = common::RunAt::new(root.path(), w.close(CloseAs::Closed).expect("close").id);
    let spans = common::piece_spans(&at.project());
    let middle = spans.get(spans.len() / 2).expect("pieces").clone();
    let mut bytes = std::fs::read(at.project()).expect("the project file");
    bytes[middle].fill(0);
    std::fs::write(at.project(), bytes).expect("trashed");
    let r = at.open(eventfull_store::ReadMode::Salvage).expect("open").events;
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        let reads = r.event_reads(track_def_id(&def())).expect("reads").with_checks(checks);
        let range = span(0, 40_000);
        let held = reads.count(range).expect("count").items;
        assert!(held < 4000, "{checks:?}: a piece lost, {held} items held");
        // blocks of 256 items: one holds the items before the gap and its first ordinals
        let given: Vec<Segment> = reads.segments(range, 4000).expect("segments").collect::<Result<_, _>>().expect("segments");
        assert_eq!(given.iter().map(Segment::count).sum::<u64>(), held, "{checks:?}: {given:?}");
        assert!(given.iter().all(|s| s.count() <= s.ordinals().end - s.ordinals().start), "{checks:?}: {given:?}");
    }
}

/// Zoomed in, an overview looks at the blocks strict does, plus paths down from the top at the range's start: not
/// at each item of the range's leaf blocks before its first item and after its last.
#[test]
fn zoomed_in_an_overview_looks_at_the_blocks_strict_does() {
    let n = 300_000;
    let (_root, r) = bursts(n, 4096);
    let id = track_def_id(&def());
    let t = |i: i64| i / 37 * 10_000 + i % 37 * 3;
    // 50 items in the middle of a leaf block, each a segment of its own
    let (a, b) = (3 * 2048 + 1000, 3 * 2048 + 1050);
    let visits = |checks: ChunkChecks| {
        let reads = r.event_reads(id).expect("reads").with_checks(checks);
        let mut segs = reads.segments(span(t(a), t(b)), 1).expect("segments");
        let given: Vec<Segment> = segs.by_ref().collect::<Result<_, _>>().expect("segments");
        assert_eq!(given.len() as u64, (b - a) as u64, "{checks:?}");
        segs.visits() as u64
    };
    let (overview, strict) = (visits(ChunkChecks::Overview), visits(ChunkChecks::Strict));
    assert!(overview <= strict + 3 * top(n as u64), "overview {overview}, strict {strict} blocks looked at");
}

/// An item reaching into the range is an item of the range: zoomed in, an overview reads its chunk and gives it alone,
/// as strict does, not its whole leaf block; wherever the range slides, every overview segment lies inside a strict
/// segment of the whole track, and no group spans a window.
#[test]
fn zoomed_in_an_overview_gives_an_item_reaching_in_alone() {
    let mut items: Vec<(i64, i64, u32)> = (0..5000).map(|i| (i * 10, i * 10 + 2, 0)).collect();
    items[2500].1 = 10_000_000;
    let window = 10_236;
    let starts: Vec<i64> = (2501..4400).step_by(7).map(|i| i * 10 + 3).collect();
    let queries: Vec<(TickSpan, u64)> = starts.iter().map(|&a| (span(a, a + 600), window)).collect();
    let (got, _) = segments_of(&items, 300, 0, &queries, ChunkChecks::Overview);
    let strict = naive(&items, span(i64::MIN, i64::MAX), window);
    for ((range, _), (live, finished)) in queries.iter().zip(&got) {
        assert_eq!(read_all(live), read_all(finished), "live, range {range:?}");
        assert_eq!(finished.first(), Some(&single(2500, 25_000, 10_000_000, 0)), "range {range:?}");
        assert!(nested(finished, &strict), "range {range:?}: {finished:?}");
        for s in finished.iter().filter(|s| s.count() > 1) {
            assert!(s.end() - s.start() < window.cast_signed(), "range {range:?}: {s:?}");
        }
    }
}

/// A summary over a finished run takes a block of each size at most twice, plus the items and leaf nodes at its
/// ends: not the leaf nodes one by one.
#[test]
fn a_node_takes_a_block_per_size() {
    let n = 300_000u64;
    let (_root, r) = bursts(n.cast_signed(), 4096);
    let reads = r.event_reads(track_def_id(&def())).expect("reads");
    let levels = top(n) - 10;
    for range in [0..n, 37..n - 5, 2048..4096 * 9] {
        let before = reads.pieces_taken() as u64;
        let node = reads.node(range.clone()).expect("node").expect("items");
        let taken = reads.pieces_taken() as u64 - before;
        assert!(taken <= 2 * levels + 4, "{range:?}: {taken} pieces");
        let want = reads.iter_times(range.clone()).map(|t| t.expect("times")).fold(None::<(i64, i64, u32)>, |a, t| {
            Some(a.map_or((t.start, t.end, t.flags), |(s, e, f)| (s, e.max(t.end), f | t.flags)))
        });
        assert_eq!(Some((node.first_start, node.latest_end, node.flags)), want, "{range:?}");
    }
}

/// Zoomed out, an overview reads no chunk wherever the range's ends fall: its segments are whole blocks of the
/// strict cut over the whole run, no finer than a leaf block, the same when the range moves inside the same leaf
/// blocks, and they hold every item of the range.
#[test]
fn an_overview_reads_no_chunk_at_any_ends() {
    let (_root, r) = bursts(200_000, 4096);
    let id = track_def_id(&def());
    let t = |i: i64| i / 37 * 10_000 + i % 37 * 3;
    let cut = |reads: &EventReads<'_>, range: TickSpan, window: u64| -> Vec<Segment> {
        reads.segments(range, window).expect("segments").collect::<Result<_, _>>().expect("segments")
    };
    for (from, to, window) in [
        (123_457, 187_654, 10_000_000),
        (2500, 2600, 1_000_000),
        (4100, 4101, 10_000_000),
        (37, 199_990, 1_000_000),
    ] {
        let range = span(t(from) + 1, t(to) + 1);
        let overview = r.event_reads(id).expect("reads");
        let got = cut(&overview, range, window);
        assert_eq!(overview.parses(), 0, "{from}..{to} at {window}: an overview reads no chunk");
        let moved = cut(&r.event_reads(id).expect("reads"), span(t(from) + 2, t(to)), window);
        assert_eq!(
            read_all(&got),
            read_all(&moved),
            "{from}..{to} at {window}: the same leaf blocks, the same segments"
        );
        let strict = r.event_reads(id).expect("reads").with_checks(ChunkChecks::Strict);
        let whole = cut(&strict, span(i64::MIN, i64::MAX), window);
        for o in &got {
            assert_eq!(o.ordinals().start % 2048, 0, "{o:?} starts a leaf block");
            let inside: u64 = whole
                .iter()
                .filter(|s| o.ordinals().start <= s.ordinals().start && s.ordinals().end <= o.ordinals().end)
                .map(Segment::count)
                .sum();
            assert_eq!(inside, o.count(), "{o:?}: whole strict segments");
        }
        let held = |o: u64| got.iter().any(|s| s.ordinals().contains(&o));
        assert!((from as u64 + 1..to as u64).all(held), "{from}..{to} at {window}: every item of the range");
    }
}

/// Items before the range that reach into it are found lazily: the first segment comes after looking at a few
/// blocks per size, whether a few or every item before the range reaches in, reading the chunks of a leaf block:
/// zoomed in, an overview reads the chunk of an item reaching in, as strict does.
#[test]
fn items_reaching_in_are_found_lazily() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    let mut w = common::W::create(root.path(), &common::run_record(9), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&def()).expect("track");
    let n = 60_000i64;
    for i in 0..n {
        w.push(1, Tick(i * 10), Tick(i * 10 + 1_000_000_000), 0, b"").expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    let id = track_def_id(&def());
    let range = span(55_000 * 10 + 5, 55_010 * 10);
    let levels = top(n as u64) as usize + 1;
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        let reads = r.event_reads(id).expect("reads").with_checks(checks);
        let mut segs = reads.segments(range, 1000).expect("segments");
        let first = segs.next().expect("a segment").expect("no damage");
        assert_eq!(first.ordinals().start, 0, "{checks:?}: the first item reaching in first");
        assert!(segs.visits() <= 4 * levels, "{checks:?}: {} blocks for the first segment", segs.visits());
        let parsed = reads.parses();
        assert!(parsed <= 3, "{checks:?}: {parsed} chunks for the first segment");
        let all: Vec<Segment> = segs.collect::<Result<_, _>>().expect("segments");
        let items: u64 = first.count() + all.iter().map(Segment::count).sum::<u64>();
        assert!(items >= 55_000, "{checks:?}: every item reaching in, {items}");
    }
}

/// The ordinals of `items` starting in `range` (an instant range: at its tick).
fn exact_ordinals(items: &Items, range: TickSpan) -> core::ops::Range<u64> {
    let (a, b) = (range.start().0, range.end().0);
    let past = if a == b { a.checked_add(1) } else { Some(b) };
    let from = items.iter().position(|i| i.0 >= a).unwrap_or(items.len());
    let to = items.iter().position(|i| past.is_some_and(|p| i.0 >= p)).unwrap_or(items.len());
    from as u64..to.max(from) as u64
}

/// TL-80: entries of a track whose definition has no flags give flags 0, known without a read: example_drive's
/// `can0`, written by ww_tape without an item tree.
#[test]
fn entries_of_a_track_without_flags_have_them_known() {
    let recording = example_drive::Drive::scaled(10).expect("a scaled drive").record().expect("recorded");
    let recording_can0 = recording.numbers.can0;
    let r = common::from_bytes(recording.pieces, eventfull_store::ReadMode::Prefix).expect("open");
    let def = r.described().tracks.get(&recording_can0.get()).expect("can0");
    assert!(
        matches!(&def.kind, ww_tape::TrackKindOwned::Events(e) if !e.flags),
        "can0 has no flags: {:?}",
        def.kind
    );
    let reads = r.event_reads(track_def_id(def)).expect("reads");
    let got: Vec<Segment> = reads
        .segments(span(i64::MIN, i64::MAX), 1 << 40)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    assert!(got.iter().any(|s| matches!(s, Segment::Entries { .. })), "read from entries: {got:?}");
    assert!(got.iter().all(|s| s.flags() == Some(0)), "{got:?}");
}

/// Leaf blocks narrower than the leaf window are given whole while their times are on another PC, no chunk read; once the
/// times are here, and over files of this PC, the segments are those without it. Counts, times and flags stay exact.
#[test]
fn a_leaf_window_spares_the_chunks_of_the_leaf_blocks_under_it() {
    let n = 300_000;
    let (root, near) = bursts(n, 4096);
    let near = near.event_reads(track_def_id(&def())).expect("reads");
    let (first, last) = near.extent().expect("items");
    let range = span(first, last + 1);
    let leaf = (last - first) as u64 * LEAF as u64 / n as u64;
    let window = leaf / 4;
    let cut = |reads: &EventReads<'_>, leaf_window| -> Vec<Segment> {
        let segments = reads.segments_by_leaf(range, window, leaf_window).and_then(Iterator::collect);
        segments.expect("segments")
    };
    let fine: Vec<Segment> = near.segments(range, window).and_then(Iterator::collect).expect("segments");
    assert_eq!(cut(&near, 2 * leaf), fine, "files of this PC");

    let shown = std::path::Path::new("/moved");
    let files = MovedFiles::new(shown, root.path(), 1);
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let path = shown.join(common::project_path(root.path()).file_name().expect("a name"));
    let store = Store::open_read(&path, options, Follow::OnRefresh).expect("a store");
    let run = *store.project().state().runs.keys().next().expect("the run");
    let opened = store.opened_run(run).expect("the run opens");
    let track = track_def_id(&def());
    let far = opened.chain_of(track).event_reads(track).expect("reads");
    files.set_far(true);
    let whole = cut(&far, 2 * leaf);
    assert_eq!(far.parses(), 0, "no chunk is read");
    assert_eq!(whole.iter().map(Segment::count).sum::<u64>(), n as u64);
    assert!(whole.iter().all(|s| s.ordinals().start % LEAF as u64 == 0), "each is a leaf block");
    assert!(fine.len() > whole.len());
    let lacking = far.lacking_times(0..n as u64).expect("the chunks");
    assert_eq!(
        lacking.iter().map(|c| c.items.end - c.items.start).sum::<u64>(),
        n as u64,
        "every chunk lacks its times"
    );
    assert!(lacking.iter().all(|c| c.bytes > 0), "{lacking:?}");
    are_sums_of(&whole, &fine);
    assert_eq!(cut(&far, window), fine, "no leaf window");

    files.set_far(false);
    assert_eq!(far.lacking_times(0..n as u64).expect("the chunks"), []);
    assert_eq!(cut(&far, 2 * leaf), fine, "the times are here");
}

/// Each of `whole` has the count, the times and the flags of those of `fine` inside it.
fn are_sums_of(whole: &[Segment], fine: &[Segment]) {
    for s in whole {
        let inside: Vec<&Segment> = fine.iter().filter(|f| s.ordinals().contains(&f.ordinals().start)).collect();
        assert_eq!(inside.iter().map(|f| f.count()).sum::<u64>(), s.count());
        assert_eq!(inside.first().map(|f| f.start()), Some(s.start()));
        assert_eq!(inside.iter().map(|f| f.end()).max(), Some(s.end()));
        assert_eq!(inside.iter().filter_map(|f| f.flags()).fold(0, |a, f| a | f), s.flags().expect("known"));
    }
}

/// The bounds of a tick from the item tree hold its lower bound between them; under a leaf window they read no chunk, else they
/// are the lower bound itself.
#[test]
fn bounds_hold_the_lower_bound() {
    let n = 50_000;
    let (_root, r) = bursts(n, 1000);
    let reads = r.event_reads(track_def_id(&def())).expect("reads");
    let (first, last) = reads.extent().expect("items");
    let ticks: Vec<i64> = (0..200)
        .map(|k| first - 5 + (last - first + 10) / 199 * k)
        .chain([i64::MIN, i64::MAX, last, last + 1])
        .collect();
    let near: Vec<_> = ticks.iter().map(|t| reads.bounds(*t, u64::MAX).expect("bounds")).collect();
    assert_eq!(reads.parses(), 0, "the item tree alone answers");
    for (t, near) in ticks.iter().zip(near) {
        let exact = reads.lower_bound(*t).expect("a lower bound");
        assert!(near.start <= exact && exact <= near.end, "{exact} of {t} in {near:?}");
        assert!(near.end - near.start <= LEAF as u64, "{near:?}");
        assert_eq!(reads.bounds(*t, 0).expect("bounds"), exact..exact);
    }
}
