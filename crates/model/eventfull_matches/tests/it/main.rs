//! Results judged in pieces in any order answer over any range as a plain list does (TL-387).

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use eventfull_matches::{
    BLOCKS_MAX, ItemMatches, ItemMatchesBuilder, JudgeError, PIECE_ITEMS_MAX, SPANS_MAX, SpanMatchesBuilder, Tally, Verdict,
};
use eventfull_time::{Tick, TickSpan};

/// The next number of a fixed sequence: the same on every PC.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    *state >> 24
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
    let many = (0..=i64::try_from(SPANS_MAX).expect("a small limit")).map(|i| span(3 * i, 3 * i + 1));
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

/// Open items are judged apart: the next piece leaves them out, and where they were numbered anew the rest stands.
#[test]
fn open_items_are_told_apart_from_the_final_ones() {
    let ticks = [10, 20, 30, 40, 50i64];
    let start = |o: u64| usize::try_from(o).ok().and_then(|o| ticks.get(o)).map(|t| Tick(*t));
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..3, [1]).expect("final items");
    b.judge_open(3..5, ([4], []), start).expect("open items");
    let m = b.snapshot();
    assert_eq!(m.tally(), Tally { matches: 2, judged: 5, unread: 0 });
    assert_eq!(m.settled().expect("the final ones").tally(), Tally { matches: 1, judged: 3, unread: 0 });
    assert_eq!(m.is_numbered_as(start), Some(true));
    // one comes late, between the open ones
    let late = |o: u64| [10, 20, 30, 40, 45, 50i64].get(o as usize).map(|t| Tick(*t));
    assert_eq!(m.is_numbered_as(late), Some(false));
    b.judge_open(3..6, ([5], []), late).expect("open items again");
    assert_eq!((b.snapshot().tally().judged, b.snapshot().match_from(2)), (6, Some(5)));
    // refused: what is final stays
    assert!(b.judge_open(3..5, ([9], []), late).is_err());
    assert_eq!(b.snapshot().tally(), Tally { matches: 1, judged: 3, unread: 0 });
    b.judge(3..6, [5]).expect("final now");
    let m = b.snapshot();
    assert!(m.settled().is_none());
    assert_eq!(m.tally(), Tally { matches: 2, judged: 6, unread: 0 });
    assert_eq!(m.is_numbered_as(late), None);
}
