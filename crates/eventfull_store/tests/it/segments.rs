//! Segments for drawing (P2555#17nov-2314b) against a naive model, live and finished, with a test per defect of
//! `eventfull_legacy`'s segmentation (S1 to S12 of tpm prj/P2555-eventfull/design/ram-store.md, section 4).

use eventfull_core::{Ends, EventsDef};
use eventfull_store::describe::track_def_id;
use eventfull_store::{ChunkChecks, EventReads, RunOptions, Segment};
use eventfull_time::{Tick, TickSpan};
use proptest::prelude::*;

use crate::common::{self, HOST};
use crate::live::cache;

fn def() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends: Ends::Spans, flags: true })
}

/// Items as (start, end, flags).
type Items = [(i64, i64, u32)];

/// What [EventReads::segments] is meant to give, item by item: items in order of start, numbered from 0.
fn naive(items: &Items, range: TickSpan, window: u64) -> Vec<Segment> {
    let (a, b) = (range.start().0, range.end().0);
    let inside = |s: i64| if a == b { s == a } else { a <= s && s < b };
    let (lo, hi) = (
        items.iter().position(|i| inside(i.0)).unwrap_or(items.len()),
        items.iter().rposition(|i| inside(i.0)).map_or(0, |p| p + 1),
    );
    // items starting before the range that reach into it, each alone
    let mut out: Vec<Segment> = (0..lo)
        .filter(|&i| items[i].0 < a && items[i].1 > a)
        .map(|i| Segment::Single {
            ordinal: i as u64,
            start: items[i].0,
            end: items[i].1,
            flags: items[i].2,
        })
        .collect();
    let mut i = lo;
    while i < hi {
        let (s, e, f) = items[i];
        let narrow = |t: i64| i128::from(t) - i128::from(s) < i128::from(window);
        let (mut k, mut end, mut flags) = (i + 1, e, f);
        if narrow(e) {
            while k < hi && narrow(items[k].0) && narrow(end.max(items[k].1)) {
                end = end.max(items[k].1);
                flags |= items[k].2;
                k += 1;
            }
        }
        out.push(match k - i {
            1 => Segment::Single { ordinal: i as u64, start: s, end: e, flags: f },
            n => Segment::Group {
                first: i as u64,
                past: k as u64,
                count: n as u64,
                start: s,
                end,
                flags,
                unread: 0,
            },
        });
        i = k;
    }
    out
}

/// A run of [def] holding `items` (pushed in the order given), cut into chunks of `chunk`: its segments over
/// `range` from a live snapshot before the finish and from the finished run.
fn segments(items: &Items, chunk: u32, reorder: u32, range: TickSpan, window: u64) -> (Vec<Segment>, Vec<Segment>) {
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
    let live = match snap.tracks.get(&id) {
        Some(t) => t
            .reads(cache())
            .expect("snapshot reads")
            .with_checks(ChunkChecks::Strict)
            .segments(range, window)
            .expect("live segments")
            .collect::<Result<_, _>>()
            .expect("live segments"),
        None => Vec::new(),
    };
    let done = w.finish().expect("finish");
    let r = common::read_dir(&done.dir.events());
    // strict checks, live and finished: no group takes a chunk unread
    let finished = r
        .event_reads(id)
        .expect("reads")
        .with_checks(ChunkChecks::Strict)
        .segments(range, window)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    (live, finished)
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

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Equal starts, spans, overlaps, flags; any window and range; chunks of 2 to 128: the naive model's segments,
    /// live and finished, every item in the range once, flags ORed.
    #[test]
    fn segments_match_a_naive_model(
        steps in prop::collection::vec((0i64..20, prop_oneof![Just(0i64), 0i64..60], 0u32..8), 0..300),
        window in prop_oneof![Just(0u64), 0u64..150],
        from in 0u64..1000,
        len in prop_oneof![Just(0i64), 0i64..3000],
        chunk in prop_oneof![Just(2u32), Just(7), Just(128)],
    ) {
        let mut t = -100;
        let items: Vec<(i64, i64, u32)> = steps.iter().map(|(gap, len, f)| { t += gap; (t, t + len, *f) }).collect();
        let a = -110 + (from as i64 % (t + 120).max(1));
        let range = span(a, a + len);
        let (live, finished) = segments(&items, chunk, 0, range, window);
        let want = naive(&items, range, window);
        prop_assert_eq!(&finished, &want);
        prop_assert_eq!(&live, &want);
        let covered: Vec<u64> = finished.iter().flat_map(|s| s.ordinals()).collect();
        let (a, b) = (range.start().0, range.end().0);
        let shown = |i: &(i64, i64, u32)| (i.0 < a && i.1 > a) || range.overlaps(span(i.0, i.0)) && (a != b || i.0 == a);
        let inside: Vec<u64> = (0..items.len() as u64).filter(|&o| shown(&items[o as usize])).collect();
        prop_assert_eq!(covered, inside);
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
    let want = vec![single(0, 5, 5, 2), group(1, 3, 10, 12, 5)];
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
    let reads: EventReads<'_> = t.reads(c.clone()).expect("reads");
    let got: Vec<Segment> = reads
        .segments(span(100_000_000, 100_010_000), 5000)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    assert_eq!(got.iter().map(Segment::count).sum::<u64>(), 10);
    let chunk_bytes = t.sealed.iter().map(|c| u64::from(c.len)).max().expect("sealed chunks");
    assert!((c.bytes() as u64) <= 2 * chunk_bytes, "read {} bytes, a chunk is about {chunk_bytes}", c.bytes());
    w.finish().expect("finish");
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
    let want = vec![single(0, 0, 1000, 1), group(3, 53, 600, 649, 8)];
    assert_eq!(finished, want, "the span reaching in comes first; one ending at the edge doesn't");
    assert_eq!(live, want);
    let (_, at) = segments(&items, 4, 0, span(700, 700), 100);
    assert_eq!(at, vec![single(0, 0, 1000, 1)], "an instant range inside the span");
    let w0 = segments(&items, 4, 0, span(i64::MIN, i64::MAX), 0).1;
    assert_eq!(w0.len(), items.len(), "window 0: every item alone");
}
