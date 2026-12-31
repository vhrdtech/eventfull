//! The results of a lane's filter (TL-387): judged in pieces in any order, asked over ranges, for lanes of several runs.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::filter::{
    BLOCKS_MAX, FilterRefused, FilterState, ItemMatches, ItemMatchesBuilder, ItemPart, JudgeError, LaneFilter, LaneFilterError, LaneParts,
    MatchCount, Matches, Numbering, PIECE_ITEMS_MAX, SPANS_MAX, SpanMatches, SpanMatchesBuilder, Tally, TimePart, Verdict,
};
use exact_units::Ratio64;

use crate::events::axis;

/// The next number of a fixed sequence: the same on every PC.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    *state >> 24
}

fn run(n: u64) -> RunId {
    RunId { record: [7; 16], nonce: n }
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("in order")
}

/// What is known of one item, or one tick, kept the plain way.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    Open,
    No,
    Yes,
    Unread,
}

fn naive(known: &[Known]) -> Verdict {
    if known.contains(&Known::Yes) {
        Verdict::Match
    } else if known.contains(&Known::Open) {
        Verdict::NotJudged
    } else {
        Verdict::NoMatch
    }
}

/// Every question about random pieces, judged in any order and over each other, answers as a plain list does.
#[test]
fn items_judged_in_any_order_answer_as_a_plain_list() {
    const ITEMS: usize = 20_000;
    let mut seed = 1;
    let mut at = |n: usize| usize::try_from(next(&mut seed)).expect("64 bits") % n;
    let mut known = vec![Known::Open; ITEMS];
    let mut b = ItemMatchesBuilder::new();
    for round in 0..60 {
        let a = at(ITEMS);
        let end = (a + 1 + at(5000)).min(ITEMS);
        // none, a rare match, half, or every item: each form a block keeps
        let (every, unread) = ([usize::MAX, 900, 2, 1][round % 4], 97);
        let of = |i: usize| {
            if i % unread == 3 {
                Known::Unread
            } else if every != usize::MAX && i.is_multiple_of(every) {
                Known::Yes
            } else {
                Known::No
            }
        };
        (a..end).for_each(|i| known[i] = of(i));
        let named = |k: Known| (a..end).filter(move |i| of(*i) == k).map(|i| i as u64);
        // in no order: a builder sorts what it is given
        let matches: Vec<u64> = named(Known::Yes).collect::<Vec<_>>().into_iter().rev().collect();
        b.judge_unread(a as u64..end as u64, matches, named(Known::Unread)).expect("a piece");
        let m = b.snapshot();
        for _ in 0..60 {
            let (a, len) = (at(ITEMS), at([2, 60, 5000, ITEMS][round % 4]));
            let r = a..(a + 1 + len).min(ITEMS);
            let (asked, own) = (r.start as u64..r.end as u64, &known[r.clone()]);
            let count = |k: Known| own.iter().filter(|x| **x == k).count() as u64;
            assert_eq!(m.verdict(&asked), naive(own), "{asked:?} in round {round}");
            let tally = Tally {
                matches: count(Known::Yes),
                judged: own.len() as u64 - count(Known::Open),
                unread: count(Known::Unread),
            };
            assert_eq!(m.count(&asked), tally, "{asked:?} in round {round}");
            let is = |i: &usize| known[*i] == Known::Yes;
            assert_eq!(m.match_from(a as u64), (a..ITEMS).find(is).map(|i| i as u64), "from {a} in round {round}");
            assert_eq!(m.match_before(a as u64), (0..a).rev().find(is).map(|i| i as u64), "before {a} in round {round}");
            assert_eq!(m.rank(a as u64), (0..a).filter(is).count() as u64);
        }
    }
}

/// A range past what was ever judged is not judged; a match in it still wins; no items do not match.
#[test]
fn a_match_wins_then_what_is_not_judged() {
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..100, [40]).expect("a piece");
    let m = b.snapshot();
    let verdicts = [0..40, 0..41, 41..100, 41..101, 0..1_000_000_000, 100..u64::MAX, 5..5].map(|r| m.verdict(&r));
    use Verdict::{Match, NoMatch, NotJudged};
    assert_eq!(verdicts, [NoMatch, Match, NoMatch, NotJudged, Match, NotJudged, NoMatch]);
    assert_eq!(ItemMatches::default().verdict(&(0..1)), NotJudged);
}

/// Items at the far end of the numbering are kept and found.
#[test]
fn the_highest_ordinals_hold() {
    let mut b = ItemMatchesBuilder::new();
    let top = u64::MAX - 10;
    b.judge(3..5, [4]).expect("a piece");
    b.judge(top..u64::MAX - 1, [top + 2]).expect("a piece");
    let m = b.snapshot();
    assert_eq!((m.match_from(5), m.match_before(top)), (Some(top + 2), Some(4)));
    assert_eq!(m.count(&(0..u64::MAX)), Tally { matches: 2, judged: 11, unread: 0 });
    assert_eq!(m.verdict(&(top..top + 2)), Verdict::NoMatch);
}

/// One match among 10 million items is found from the whole range; the bytes an item takes, rare and half matching.
#[test]
fn one_match_in_ten_million_and_the_bytes_it_takes() {
    const ITEMS: u64 = 10_000_000;
    let judged = |every: u64| {
        let mut b = ItemMatchesBuilder::new();
        for from in (0..ITEMS).step_by(1 << 16) {
            let piece = from..(from + (1 << 16)).min(ITEMS);
            b.judge(piece.clone(), piece.filter(|o| o % every == every / 2)).expect("a piece");
        }
        b.snapshot()
    };
    let one = judged(ITEMS);
    assert_eq!(one.verdict(&(0..ITEMS)), Verdict::Match);
    assert_eq!(one.verdict(&(0..ITEMS / 2)), Verdict::NoMatch);
    assert_eq!(one.match_from(0), Some(ITEMS / 2));
    let per_item = |m: &ItemMatches| m.heap_bytes() as f64 / ITEMS as f64;
    let (rare, half) = (per_item(&one), per_item(&judged(2)));
    assert!(rare < 0.03, "{rare} bytes an item where one matches");
    assert!(half < 0.17, "{half} bytes an item where half match");
}

/// A refused piece leaves the result as it was.
#[test]
fn a_piece_out_of_its_limits_is_refused_whole() {
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..10, [1]).expect("a piece");
    let before = b.snapshot();
    assert_eq!(b.judge(0..10, [2, 10]), Err(JudgeError::Outside));
    assert_eq!(b.judge_unread(0..10, [], [11]), Err(JudgeError::Outside));
    let items = PIECE_ITEMS_MAX + 1;
    assert_eq!(b.judge(0..items, []), Err(JudgeError::PieceTooLong { items }));
    assert_eq!(b.snapshot(), before, "nothing was judged: the same snapshot");
    const { assert!(BLOCKS_MAX as u64 * 4096 > 10_000_000_000) };

    let mut s = SpanMatchesBuilder::new();
    assert_eq!(s.judge(span(0, 10), [span(5, 11)]), Err(JudgeError::Outside));
    let many = (0..=SPANS_MAX as i64).map(|i| span(3 * i, 3 * i + 1));
    assert_eq!(s.judge(span(0, i64::MAX), many), Err(JudgeError::TooManySpans));
    assert_eq!(s.snapshot().verdict(span(0, 1)), Verdict::NotJudged);
}

/// A snapshot keeps what it said while the builder goes on.
#[test]
fn a_snapshot_does_not_change() {
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..10_000, [5000]).expect("a piece");
    let old = b.snapshot();
    b.judge(4000..6000, []).expect("a piece");
    assert_eq!((old.match_from(0), b.snapshot().match_from(0)), (Some(5000), None));
    assert_ne!(old, b.snapshot());
}

/// Stretches judged in any order and over each other answer as a plain list of ticks does.
#[test]
fn spans_judged_in_any_order_answer_as_a_plain_list() {
    const TICKS: usize = 6000;
    let mut seed = 9;
    let mut at = |n: usize| usize::try_from(next(&mut seed)).expect("64 bits") % n;
    let mut known = vec![Known::Open; TICKS];
    let mut b = SpanMatchesBuilder::new();
    let t = |i: usize| i64::try_from(i).expect("few");
    for round in 0..200 {
        let a = at(TICKS);
        let end = (a + 1 + at(700)).min(TICKS);
        known[a..end].fill(Known::No);
        let mut found = Vec::new();
        for _ in 0..at(80) {
            let x = a + at(end - a);
            let y = (x + 1 + at(4)).min(end);
            known[x..y].fill(Known::Yes);
            found.push(span(t(x), t(y)));
        }
        b.judge(span(t(a), t(end)), found).expect("a piece");
        let m = b.snapshot();
        for _ in 0..30 {
            let a = at(TICKS);
            let end = (a + 1 + at(300)).min(TICKS);
            let own = &known[a..end];
            assert_eq!(m.verdict(span(t(a), t(end))), naive(own), "{a}..{end} in round {round}");
            let judged = own.iter().filter(|k| **k != Known::Open).count() as u64;
            let starts = (0..own.len()).filter(|&i| own[i] == Known::Yes && (i == 0 || own[i - 1] != Known::Yes)).count() as u64;
            assert_eq!(m.count(span(t(a), t(end))), (starts, judged), "{a}..{end} in round {round}");
            let from = (a..TICKS).find(|i| known[*i] == Known::Yes);
            assert_eq!(m.match_from(Tick(t(a))).map(|s| s.start().0.max(t(a))), from.map(t));
            let before = (0..a).rev().find(|i| known[*i] == Known::Yes);
            assert_eq!(m.match_before(Tick(t(a))).map(|s| s.end().0.min(t(a)) - 1), before.map(t));
            let open = (a..end).find(|i| known[*i] == Known::Open);
            assert_eq!(m.not_judged_from(Tick(t(a)), span(t(a), t(end))).map(|s| s.start().0), open.map(t));
        }
    }
}

/// A lane of items of runs `run(1)` and `run(2)`: 100 items of the first, a newer layer covering its last 20, then 50.
fn two_runs(is_live: bool) -> LaneParts {
    let part = |n, own: Range<u64>, lane, is_live| ItemPart { run: run(n), own, lane, numbering: Numbering::Kept, is_live };
    LaneParts::Items(vec![part(1, 10..80, 10, false), part(2, 1000..1050, 80, is_live)])
}

fn items(judged: Range<u64>, matches: impl IntoIterator<Item = u64>) -> Matches {
    let mut b = ItemMatchesBuilder::new();
    b.judge(judged, matches).expect("a piece");
    b.snapshot().into()
}

/// A lane counts and stops at what it shows alone: not at a match a newer layer covers.
#[test]
fn covered_items_are_not_counted_and_never_a_stop() {
    let parts = two_runs(false);
    let f = LaneFilter::new([(run(1), items(0..100, [5, 20, 90])), (run(2), items(1000..1100, [1003, 1070]))]).expect("two runs");
    let tally = Tally { matches: 2, judged: 120, unread: 0 };
    assert_eq!(
        parts.state(&f),
        FilterState::Shown(MatchCount::Items { tally, shown: 120, is_renumbered: false, is_final: true })
    );
    assert_eq!([0, 20, 21, 84].map(|o| parts.match_from(&f, o)), [Some(20), Some(20), Some(83), None]);
    assert_eq!([200, 83, 20].map(|o| parts.match_before(&f, o)), [Some(83), Some(20), None]);
    assert_eq!(parts.verdict(&f, &(21..83)), Verdict::NoMatch);
    assert_eq!(parts.verdict(&f, &(70..90)), Verdict::Match);
}

/// A run without a result is not judged; a run still written keeps the count from being final, all judged or not.
#[test]
fn a_count_is_final_only_when_all_is_judged_and_closed() {
    let first = LaneFilter::of(run(1), items(0..100, [20]).clone());
    let is_final = |parts: &LaneParts, f: &LaneFilter| match parts.state(f) {
        FilterState::Shown(c) => c.is_final(),
        FilterState::Refused(why) => panic!("{why}"),
    };
    assert!(!is_final(&two_runs(false), &first));
    assert_eq!(two_runs(false).verdict(&first, &(21..81)), Verdict::NotJudged);
    let both = LaneFilter::new([(run(1), items(0..100, [20])), (run(2), items(1000..1050, []))]).expect("two runs");
    assert!(is_final(&two_runs(false), &both));
    assert!(!is_final(&two_runs(true), &both), "a live track is never final");
}

/// A result of the other form, or on a lane that takes none, is refused by name.
#[test]
fn a_wrong_form_is_refused() {
    let spans = LaneFilter::of(run(1), SpanMatches::default());
    let named = LaneFilter::of(run(1), ItemMatches::default());
    assert_eq!(two_runs(false).state(&spans), FilterState::Refused(FilterRefused::NeedsItems));
    assert_eq!(LaneParts::Time(Vec::new()).state(&named), FilterState::Refused(FilterRefused::NeedsSpans));
    assert_eq!(LaneParts::None.state(&named), FilterState::Refused(FilterRefused::NotFilterable));
    let twice = LaneFilter::new([(run(1), items(0..1, [])), (run(1), items(0..1, []))]);
    assert_eq!(twice, Err(LaneFilterError::Twice(run(1))));
}

fn time_part(shown: TickSpan) -> TimePart {
    TimePart {
        run: run(1),
        shown,
        place: None,
        rate: Some(Ratio64::new(1000, 1).expect("a rate")),
        is_live: false,
    }
}

/// A stretch judged in two adjoining pieces counts once and is one stop; the time judged counts in full.
#[test]
fn adjoining_pieces_make_one_stretch() {
    let mut b = SpanMatchesBuilder::new();
    b.judge(span(500, 1000), [span(500, 600), span(800, 810)]).expect("a piece");
    b.judge(span(0, 500), [span(400, 500)]).expect("a piece");
    let f = LaneFilter::of(run(1), b.snapshot());
    let parts = LaneParts::Time(vec![time_part(span(0, 1000))]);
    let judged = std::time::Duration::from_secs(1);
    assert_eq!(parts.state(&f), FilterState::Shown(MatchCount::Stretches { matches: 2, judged, is_final: true }));
    let after = [0, 399, 400, 550, 800].map(|t| parts.stretch_after(&f, Tick(t)).map(|t| t.0));
    assert_eq!(after, [Some(400), Some(400), Some(800), Some(800), None]);
    let before = [1000, 800, 450, 400].map(|t| parts.stretch_before(&f, Tick(t)).map(|t| t.0));
    assert_eq!(before, [Some(800), Some(400), Some(400), None]);
}

/// Along the axis: a match keeps its points, one of a single tick at least three; the rest is dimmed, or not judged.
#[test]
fn shades_leave_the_matches_as_they_are() {
    let clock = crate::events_through::ns(eventfull_time::ClockKey(1), "t");
    let ticks = clock.ticks_per_second().expect("a clock of time").parts();
    let per_s = i64::try_from(ticks.0 / ticks.1).expect("whole");
    let ax = axis(&clock, 0.0, 1.0, 1000.0);
    let at = |ms: i64| ms * (per_s / 1000);
    let mut b = SpanMatchesBuilder::new();
    b.judge(span(at(0), at(600)), [span(at(100), at(200)), span(at(400), at(400) + 1)])
        .expect("a piece");
    let f = LaneFilter::of(run(1), b.snapshot());
    let parts = LaneParts::Time(vec![time_part(span(at(0), at(800)))]);
    let shades = parts.shades(&f, &ax, (&clock, None));
    let seen: Vec<_> = shades.iter().map(|s| (s.along0.round(), s.along1.round(), s.verdict)).collect();
    use Verdict::{NoMatch, NotJudged};
    assert_eq!(
        seen,
        [
            (0.0, 100.0, NoMatch),
            (200.0, 399.0, NoMatch),
            (402.0, 600.0, NoMatch),
            (600.0, 800.0, NotJudged)
        ]
    );
}

/// States numbered by tick: a put at an earlier tick or a trim is told, by the builder and by the snapshot; a put after
/// the newest moves nothing.
#[test]
fn states_numbered_anew_are_told() {
    let start = |ticks: &[i64], o: u64| ticks.get(usize::try_from(o).expect("few")).copied().map(Tick);
    let was = [10, 20, 30, 40, 50];
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(2..4, ([3], []), |o| start(&was, o)).expect("a piece");
    b.judge_states(0..2, ([], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();
    let is_kept = |ticks: &[i64]| m.is_numbered_as(|o| start(ticks, o)).expect("starts");
    assert!(is_kept(&was));
    assert!(is_kept(&[10, 20, 30, 40, 50, 60]), "a put after the newest");
    assert!(!is_kept(&[10, 20, 25, 30, 40, 50]), "a put in between");
    assert!(!is_kept(&[20, 30, 40, 50]), "a trim");
    assert!(!is_kept(&[20, 25, 30, 40, 50]), "a trim and a put that cancel out in number");
    let late = [10, 15, 20, 30, 40, 50];
    assert_eq!(b.judge_states(4..6, ([], []), |o| start(&late, o)), Err(JudgeError::Renumbered));
}

/// Two states at the newest tick: a put between the older ones moves the second into the place of the first and leaves
/// the last judged at the same start, and is told all the same.
#[test]
fn a_put_before_two_states_of_one_tick_is_told() {
    let start = |ticks: &[i64], o: u64| ticks.get(usize::try_from(o).expect("few")).copied().map(Tick);
    let was = [10, 30, 30];
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(0..3, ([1], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();
    assert_eq!(m.is_numbered_as(|o| start(&was, o)), Some(true));
    assert_eq!(m.is_numbered_as(|o| start(&[10, 20, 30, 30], o)), Some(false));
    assert_eq!(m.is_numbered_as(|o| start(&[10, 30, 30, 30], o)), Some(true), "a third there comes after them");
}

/// The store itself: a put at the tick of an item judged keeps that item and comes after it, so its number and its
/// value hold; the items after that tick move, which the result tells.
#[test]
fn a_put_at_the_tick_of_a_judged_state_replaces_nothing() {
    let s = SampleStore::short(1).expect("a store");
    let (mut w, d) = s.begin_states("mode", 0).expect("a run");
    let run = w.id();
    let mut e = w.add_events_track(&d).expect("a track");
    for (t, p) in [(10, b"a"), (20, b"b"), (30, b"c")] {
        e.push(Tick(t), Tick(t), 0, p).expect("a state");
    }
    let now = || {
        let snap = s.store.snapshot().expect("a snapshot");
        let live = &snap.runs[&run].tracks[&eventfull_store::describe::track_def_id(&d)];
        let reads = live.reads(Arc::clone(s.store.cache())).expect("reads");
        (0..reads.end_ordinal())
            .map(|o| {
                let value = reads.with_payload(o, <[u8]>::to_vec).expect("read").expect("a payload");
                (reads.start(o).expect("read").expect("a start"), value)
            })
            .collect::<Vec<_>>()
    };
    let start = |items: &[(i64, Vec<u8>)], o: u64| items.get(usize::try_from(o).expect("few")).map(|(t, _)| Tick(*t));
    let was = now();
    let mut b = ItemMatchesBuilder::new();
    b.judge_states(0..3, ([2], []), |o| start(&was, o)).expect("a piece");
    let m = b.snapshot();

    e.push(Tick(30), Tick(30), 0, b"d").expect("a put at the newest tick");
    let newest = now();
    assert_eq!(newest[..3], was, "the items judged are as they were");
    assert_eq!(newest[3], (30, b"d".to_vec()));
    assert_eq!(m.is_numbered_as(|o| start(&newest, o)), Some(true));
    assert_eq!(m.verdict(&(3..4)), Verdict::NotJudged, "the put is an item of its own");

    e.push(Tick(20), Tick(20), 0, b"e").expect("a put at an earlier tick");
    let earlier = now();
    assert_eq!(earlier[2], (20, b"e".to_vec()));
    assert_eq!(m.is_numbered_as(|o| start(&earlier, o)), Some(false), "the later items moved");
}

/// A run of states numbered anew counts as not judged and the count says so; a result without starts is refused.
#[test]
fn a_lane_of_moved_states_is_not_judged() {
    let lane = |numbering| LaneParts::Items(vec![ItemPart { run: run(1), own: 0..10, lane: 0, numbering, is_live: false }]);
    let f = LaneFilter::of(run(1), items(0..10, [4]));
    let tally = Tally::default();
    let count = MatchCount::Items { tally, shown: 10, is_renumbered: true, is_final: false };
    assert_eq!(lane(Numbering::Moved).state(&f), FilterState::Shown(count));
    assert_eq!(lane(Numbering::Moved).verdict(&f, &(4..5)), Verdict::NotJudged);
    assert_eq!(lane(Numbering::Moved).match_from(&f, 0), None);
    assert_eq!(lane(Numbering::Unknown).state(&f), FilterState::Refused(FilterRefused::NeedsStarts));
}
