//! Judges of a track with a keep rule (CORE-277): data past the window waits for each of them, a judge that hangs holds no more
//! than the rule says, and a stretch named before the mark moved stays.

use std::collections::BTreeSet;

use eventfull_core::{DropWhyOwned, KeepRule, NamedByOwned, NotKeptWhy, OnHungJudge, RunId};
use eventfull_store::{
    CloseAs, HoleWhy, Judge, JudgeNoticeWhat, KeepAsk, KeepHoleWhy, KeepNow, KeptBy, NoJudge, Refused, RunOptions, RunRefused, Store,
    StoreError, StoreWriter,
};
use eventfull_time::{ClockMap, MapSegment, Ratio64, Tick, TickSpan};
use exact_units::Bytes;

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, memory, push, read, rx_id, set, window};

/// A window of 2 MiB and `wait` MiB that may wait for a judge, `hung` past it.
fn rule(wait: u64, hung: OnHungJudge) -> KeepRule {
    KeepRule {
        wait_max: Bytes::new(wait * MIB),
        hung,
        ..window(None, Some(2 * MIB))
    }
}

/// A store of one run with its events track under `rule`, and a judge of it.
fn judged(rule: KeepRule) -> (Store, W<StoreWriter>, RunId, Judge) {
    let store = memory();
    let w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(rule));
    let judge = store.add_judge((run, rx_id()), "errors").expect("a judge");
    (store, w, run, judge)
}

/// The tick item `n` starts at.
fn tick(n: u64) -> Tick {
    Tick(i64::try_from(10 * n).expect("small"))
}

fn ticks(from: u64, to: u64) -> TickSpan {
    TickSpan::new(tick(from), tick(to)).expect("a span")
}

fn now(store: &Store, run: RunId) -> KeepNow {
    store.keep_now((run, rx_id())).expect("a track in pieces of its own")
}

/// The items that went, each with why; what is read is all the others of `0..to`.
fn gone(store: &Store, to: u64) -> Vec<((u64, u64), KeepHoleWhy)> {
    let (items, holes) = read(store);
    let holes: Vec<_> = holes
        .into_iter()
        .map(|h| match h {
            HoleWhy::Dropped(h) => (h.items, h.why),
            why => panic!("nothing else is missing: {why:?}"),
        })
        .collect();
    let went: BTreeSet<u64> = holes.iter().flat_map(|((a, b), _)| *a..*b).collect();
    assert_eq!(
        items,
        (0..to).filter(|n| !went.contains(n)).collect::<Vec<_>>(),
        "every item outside the holes, once"
    );
    holes
}

fn said(store: &Store) -> Vec<JudgeNoticeWhat> {
    store.take_judge_notices().into_iter().map(|n| n.what).collect()
}

fn ask(span: TickSpan) -> KeepAsk {
    KeepAsk { span, by: NamedByOwned::Hand, item: None, why: None }
}

/// Data past the window waits until the judge passed all of its piece, and goes then as if there had been no judge.
#[test]
fn what_a_judge_has_not_passed_waits_for_it() {
    let (store, mut w, run, mut judge) = judged(rule(16, OnHungJudge::DropAndTell));
    push(&mut w, 0, 6000);
    assert_eq!(gone(&store, 6000), [], "the judge said nothing yet");
    let waits = now(&store, run);
    assert!(waits.waiting.get() > 3 * MIB && waits.window.get() >= 2 * MIB, "{waits:?}");
    assert_eq!((waits.judges.len(), waits.judges[0].mark), (1, None));
    let held = store.held_past_rule();
    assert!(held.iter().any(|h| h.by == KeptBy::Judge && h.bytes == waits.waiting.get()), "{held:?}");
    judge.passed(tick(6000)).expect("a mark");
    push(&mut w, 6000, 7000);
    let [((0, first), KeepHoleWhy::PastWindow(_))] = gone(&store, 7000)[..] else {
        panic!("one hole: {:?}", gone(&store, 7000))
    };
    assert!(first > 2000, "{first}");
    assert!(now(&store, run).waiting.get() <= MIB, "{:?}", now(&store, run));
    // the mark on the first tick of the next piece lets that piece go, one tick before it does not
    let w0 = store.dropped_by_rules(run, rx_id())[0].span.end();
    assert_eq!(w0, tick(first), "a hole reaches to the next item held");
}

/// A piece goes with the mark at its end, and not with the mark one tick before.
#[test]
fn a_mark_covers_a_piece_to_its_last_tick() {
    let end = {
        let (store, mut w, run, judge) = judged(rule(16, OnHungJudge::DropAndTell));
        judge.finished();
        push(&mut w, 0, 4000);
        store.dropped_by_rules(run, rx_id())[0].span.end()
    };
    for (mark, goes) in [(Tick(end.0 - 1), false), (end, true)] {
        let (store, mut w, run, mut judge) = judged(rule(16, OnHungJudge::DropAndTell));
        judge.passed(mark).expect("a mark");
        push(&mut w, 0, 4000);
        let holes = store.dropped_by_rules(run, rx_id());
        let to = holes.last().map_or(Tick(0), |h| h.span.end());
        assert_eq!(to == end, goes, "the mark at {mark:?} of a hole to {end:?}: {holes:?}");
        assert!(to <= mark, "{holes:?}");
    }
}

/// A judge that never moves: what is held stays under the window and what may wait, its holes name it, and a person is told
/// once that it is behind and once that data goes unseen.
#[test]
fn a_hung_judge_holds_what_the_rule_says_and_no_more() {
    let (store, mut w, run, judge) = judged(rule(4, OnHungJudge::DropAndTell));
    push(&mut w, 0, 3500);
    assert_eq!(said(&store), [], "under half");
    push(&mut w, 3500, 6000);
    let [notice] = &store.take_judge_notices()[..] else {
        panic!("told at half")
    };
    assert_eq!((notice.what, &notice.judges[..]), (JudgeNoticeWhat::HalfWaits, &["errors".to_owned()][..]));
    assert!(notice.waiting.get() > 2 * MIB && notice.waiting.get() <= 4 * MIB, "{notice:?}");
    assert_eq!(gone(&store, 6000), []);
    let mut told = Vec::new();
    for from in (6000..40_000).step_by(500) {
        push(&mut w, from, from + 500);
        let n = now(&store, run);
        let held = n.window.get() + n.waiting.get();
        assert!(held <= (2 + 4) * MIB + 3 * (MIB + MIB / 4), "{held} bytes held at {from}");
        told.extend(said(&store));
    }
    assert_eq!(told, [JudgeNoticeWhat::Unjudged], "once, not for each piece");
    let holes = gone(&store, 40_000);
    let [((0, end), KeepHoleWhy::Unjudged(max))] = holes[..] else {
        panic!("one hole: {holes:?}")
    };
    assert!(end > 30_000 && max.get() == 4 * MIB, "{holes:?}");
    let keep = store.run_state(run).expect("run").keep;
    let why = &keep.holes.get(&rx_id()).expect("a hole").iter().next().expect("a hole").why;
    assert!(matches!(why, DropWhyOwned::Unjudged(u) if u.judges == ["errors"]), "{why:?}");
    assert_eq!(now(&store, run).unjudged.get(), store.dropped_by_rules(run, rx_id())[0].bytes.get());
    drop(judge);
}

/// Once the judge caught up it is told again the next time it is behind.
#[test]
fn a_judge_that_caught_up_is_told_of_again() {
    let (store, mut w, _, mut judge) = judged(rule(6, OnHungJudge::DropAndTell));
    push(&mut w, 0, 6500);
    assert_eq!(said(&store), [JudgeNoticeWhat::HalfWaits]);
    judge.passed(tick(6500)).expect("a mark");
    push(&mut w, 6500, 7000);
    assert_eq!(said(&store), [], "it caught up");
    push(&mut w, 7000, 13_000);
    assert_eq!(said(&store), [JudgeNoticeWhat::HalfWaits]);
}

/// A handle dropped without a word holds all that it held, one of its name takes its place and its mark, and only one that
/// finished lets go.
#[test]
fn a_judge_that_went_without_a_word_still_holds() {
    let (store, mut w, run, mut judge) = judged(rule(16, OnHungJudge::DropAndTell));
    judge.passed(tick(1000)).expect("a mark");
    let twice = store.add_judge((run, rx_id()), "errors");
    let taken = |r: &Result<Judge, StoreError>| matches!(r, Err(StoreError::Refused(Refused::NoJudge { why: NoJudge::NameTaken, .. })));
    assert!(taken(&twice), "{twice:?}");
    drop(judge);
    push(&mut w, 0, 9000);
    let n = now(&store, run);
    assert!(n.judges[0].is_lost && n.waiting.get() > 5 * MIB, "{n:?}");
    let to = gone(&store, 9000).last().map_or(0, |((_, end), _)| *end);
    assert!(to <= 1000, "nothing past its mark: {to}");
    let again = store.add_judge((run, rx_id()), "errors").expect("its place");
    assert_eq!(again.mark(), Some(tick(1000)), "it goes on from there");
    assert!(!now(&store, run).judges[0].is_lost);
    push(&mut w, 9000, 10_000);
    assert!(gone(&store, 10_000).last().is_none_or(|((_, end), _)| *end <= 1000));
    again.finished();
    assert_eq!(now(&store, run).judges, []);
    push(&mut w, 10_000, 11_000);
    assert!(gone(&store, 11_000)[0].0.1 > 6000, "nothing holds it: {:?}", gone(&store, 11_000));
}

/// The slowest of several judges decides, and a hole names only those that were behind.
#[test]
fn the_slowest_judge_decides() {
    let (store, mut w, run, mut quick) = judged(rule(3, OnHungJudge::DropAndTell));
    let mut slow = store.add_judge((run, rx_id()), "slow").expect("another");
    push(&mut w, 0, 4500);
    quick.passed(tick(100_000)).expect("a mark");
    slow.passed(tick(900)).expect("a mark");
    push(&mut w, 4500, 12_000);
    let n = now(&store, run);
    assert_eq!(n.judges.iter().map(|j| j.name.as_str()).collect::<Vec<_>>(), ["slow", "errors"]);
    let keep = store.run_state(run).expect("run").keep;
    let holes = keep.holes.get(&rx_id()).expect("holes");
    let unjudged = holes.iter().find_map(|h| {
        if let DropWhyOwned::Unjudged(u) = &h.why {
            Some(u.judges.clone())
        } else {
            None
        }
    });
    assert_eq!(unjudged.as_deref(), Some(&["slow".to_owned()][..]));
}

/// A rule that stops the run: the next push is refused, all that was taken is there, the run's abort says why, and taken up again
/// it goes on once the judge is done.
#[test]
fn a_hung_judge_stops_the_run_where_the_rule_says_so() {
    let (store, mut w, run, judge) = judged(rule(3, OnHungJudge::StopRecording));
    let payload = |n: u64| {
        let mut p = [7u8; 1024];
        p[..8].copy_from_slice(&n.to_le_bytes());
        p
    };
    let (taken, error) = (0..20_000)
        .find_map(|n| Some((n, w.push(1, tick(n), tick(n), 0, &payload(n)).err()?)))
        .expect("it stops");
    assert!(
        matches!(error, StoreError::Refused(Refused::StoppedForJudge { track, .. }) if track == rx_id()),
        "{error:?}"
    );
    assert!((5000..9000).contains(&taken), "{taken}");
    assert_eq!(said(&store), [JudgeNoticeWhat::HalfWaits, JudgeNoticeWhat::Stopped]);
    assert!(now(&store, run).is_stopped);
    assert_eq!(gone(&store, taken), [], "nothing went, and all that was taken is there");
    assert!(w.push(1, tick(taken), tick(taken), 0, &payload(taken)).is_err(), "nor does it take more later");
    assert_eq!(w.close(CloseAs::Closed).expect("close").close, ww_tape::CloseReason::Aborted);
    let state = store.run_state(run).expect("run");
    assert!(
        state.ended_aborted() && state.abort.as_deref().is_some_and(|why| why.contains("errors")),
        "{:?}",
        state.abort
    );
    assert_eq!(gone(&store, taken), [], "closed, it reads the same");
    judge.finished();
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
    let rx = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
    w.events.insert(1, rx);
    push(&mut w, taken, taken + 4000);
    assert!(!gone(&store, taken + 4000).is_empty(), "nothing holds it now");
    assert_eq!(w.close(CloseAs::Closed).expect("close").close, ww_tape::CloseReason::Closed);
}

/// Every order of a stretch named, the mark moved past it and its piece due: named before the mark moved it stays whole, and
/// named after its data went the answer says so.
#[test]
fn a_stretch_named_before_the_mark_stays_in_every_order() {
    let stretch = ticks(1500, 1520);
    for order in [
        ["keep", "pass", "due"],
        ["keep", "due", "pass"],
        ["due", "keep", "pass"],
        ["due", "pass", "keep"],
        ["pass", "keep", "due"],
    ] {
        let (store, mut w, run, mut judge) = judged(rule(32, OnHungJudge::DropAndTell));
        push(&mut w, 0, 2000);
        let mut to = 2000;
        for step in order {
            match step {
                "keep" => {
                    let kept = judge.keep(stretch, None, Some("an error")).expect("kept");
                    assert!(kept.entry.is_some() && kept.gone.is_empty(), "{order:?}: {kept:?}");
                }
                "pass" => judge.passed(tick(6000)).expect("a mark"),
                _ => {
                    push(&mut w, to, to + 5000);
                    to += 5000;
                }
            }
        }
        push(&mut w, to, to + 5000);
        let holes = gone(&store, to + 5000);
        assert!(holes.iter().all(|((a, b), _)| *b <= 1500 || *a >= 1520), "{order:?}: {holes:?}");
        assert!(holes.len() == 2, "it goes before and behind the stretch: {order:?}: {holes:?}");
        drop(w);
        let keep = store.run_state(run).expect("run").keep;
        assert!(keep.kept.values().all(|k| k.by == NamedByOwned::Judge("errors".into())));
    }
    // the mark moved and the piece went before the stretch was named
    let (store, mut w, run, mut judge) = judged(rule(32, OnHungJudge::DropAndTell));
    judge.passed(tick(2000)).expect("a mark");
    push(&mut w, 0, 8000);
    let [((0, end), _)] = gone(&store, 8000)[..] else {
        panic!("one hole")
    };
    let kept = judge.keep(ticks(10, 20), None, None).expect("an answer");
    assert!(kept.entry.is_none() && kept.gone.len() == 1, "all of it is gone: {kept:?}");
    let kept = judge.keep(ticks(end - 10, end + 10), None, None).expect("an answer");
    assert!(kept.entry.is_some() && kept.gone.len() == 1, "a part of it is gone: {kept:?}");
    let counts = store.run_state(run).expect("run").keep.not_kept.get(&rx_id()).cloned().expect("counted");
    assert_eq!(
        counts.iter().map(|c| (c.why, c.count, c.span)).collect::<Vec<_>>(),
        [(NotKeptWhy::Gone, 2, ticks(10, end))]
    );
}

/// A stretch kept by hand needs no judge and may reach past what is recorded; undone within a window nothing of it went.
#[test]
fn a_stretch_kept_by_hand_is_undone_and_redone() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 3000);
    let kept = store.keep(None, (run, rx_id()), ask(ticks(2900, 3100))).expect("kept");
    assert!(kept.entry.is_some() && kept.gone.is_empty());
    push(&mut w, 3000, 8000);
    store.undo().expect("undone");
    push(&mut w, 8000, 9000);
    store.redo().expect("redone");
    push(&mut w, 9000, 16_000);
    let holes = gone(&store, 16_000);
    assert!(holes.len() == 2 && holes[0].0.1 <= 2900 && holes[1].0.0 >= 3100, "{holes:?}");
}

/// A judge on another clock: its mark is brought to the track's clock and rounded down by the map's error. Without a map it is
/// refused, as is one of a track that is not there.
#[test]
fn a_judge_on_another_clock_needs_a_map() {
    let (store, mut w, run, _judge) = judged(rule(16, OnHungJudge::DropAndTell));
    let at = (run, rx_id());
    w.add_clock(&common::clock(common::DEV, "dev")).expect("clock");
    let refused = store.add_judge_on(at, "far", common::DEV);
    assert!(matches!(refused, Err(StoreError::NoRoute(_))), "{refused:?}");
    let segment = MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment");
    w.add_map(&ClockMap::new(common::DEV, common::HOST, vec![segment]).expect("map")).expect("map");
    let mut far = store.add_judge_on(at, "far", common::DEV).expect("a route");
    far.passed(Tick(1000)).expect("a mark");
    assert_eq!(far.mark(), Some(Tick(1497)));
    far.passed(Tick(10)).expect("a mark");
    assert_eq!(far.mark(), Some(Tick(1497)), "a mark never goes back");
    let none = store.add_judge((run, eventfull_core::TrackId(7)), "errors");
    assert!(matches!(none, Err(StoreError::Runs(RunRefused::NoTrack { .. }))), "{none:?}");
}

/// A judge of a track passes its late items too.
#[test]
fn late_items_wait_for_the_judge_of_their_track() {
    let (store, mut w, run, mut judge) = judged(rule(32, OnHungJudge::DropAndTell));
    let late = |w: &mut W<StoreWriter>, from: u64, to: u64| {
        for n in from..to {
            w.push(1, Tick(tick(n).0 + 3), Tick(tick(n).0 + 4), 0, &[9u8; 1024]).expect("late");
        }
    };
    push(&mut w, 0, 9000);
    late(&mut w, 0, 6000);
    let has = |r: &RunId| *r != run && store.run_state(*r).is_some_and(|s| s.tracks.contains(&rx_id()));
    let late_run = store.project().state().runs.keys().copied().find(has).expect("a run of late items");
    assert_eq!(store.dropped_by_rules(late_run, rx_id()), []);
    assert!(now(&store, late_run).waiting.get() > MIB, "{:?}", now(&store, late_run));
    judge.passed(tick(9000)).expect("a mark");
    late(&mut w, 6000, 8000);
    assert!(!store.dropped_by_rules(late_run, rx_id()).is_empty(), "the mark holds for them too");
}

/// In a project file no rule lets anything go, so a judge holds nothing there, and one of a track that moved to a file goes on.
#[test]
fn a_judge_outlives_a_move_to_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, mut w, run, mut judge) = judged(rule(16, OnHungJudge::DropAndTell));
    push(&mut w, 0, 4000);
    store.spill(&root.path().join("p.wwt")).expect("moved");
    judge.passed(tick(4000)).expect("taken");
    assert_eq!(judge.mark(), Some(tick(4000)));
    push(&mut w, 4000, 12_000);
    assert_eq!(gone(&store, 12_000), []);
    assert_eq!(store.keep_now((run, rx_id())), None);
    let other = store.add_judge((run, rx_id()), "errors").expect("no name is taken there");
    other.finished();
}
