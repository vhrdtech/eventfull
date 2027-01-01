//! What a lane asks of a track's keep rule (TL-395): its kept stretches in order, who was behind where data went unseen, and
//! stretches kept and let go by hand.

use eventfull_core::{EntryRef, FactRef, KeepRule, KeptSpan, NamedByOwned, OnHungJudge, RunId};
use eventfull_store::{KeepHoleWhy, KeptSpanOf, Store};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use crate::keep_window::{MIB, begin, memory, push, rx_id, set, window};

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

/// The stretch kept by hand over `ticks` of the events track of `run`.
fn by_hand(store: &Store, run: RunId, ticks: TickSpan) -> Option<FactRef> {
    let spans = [KeptSpan { track: rx_id(), span: ticks }];
    match store.keep_by_hand(None, run, &spans).expect("kept or gone") {
        Some(EntryRef::Fact(of)) => Some(of),
        Some(other) => panic!("a fact of the run: {other:?}"),
        None => None,
    }
}

#[test]
fn kept_stretches_come_by_their_start_and_go_when_let_go() {
    let store = memory();
    let mut w = begin(&store);
    let (run, at) = (w.id(), (w.id(), rx_id()));
    assert_eq!((store.keep_rule(at), store.rule_gone_to(at)), (None, None));
    let rule = window(None, Some(4 * MIB));
    set(&store, run, rx_id(), Some(rule.clone()));
    assert_eq!(store.keep_rule(at), Some(rule));
    push(&mut w, 0, 2000);
    let late = by_hand(&store, run, span(15_000, 16_000)).expect("held");
    let early = by_hand(&store, run, span(1000, 2000)).expect("held");
    let both = [
        KeptSpanOf { of: early, span: span(1000, 2000) },
        KeptSpanOf { of: late, span: span(15_000, 16_000) },
    ];
    assert_eq!(store.kept_spans(at), both);
    assert_eq!(store.kept_stretch(early).map(|k| (k.by, k.held)), Some((NamedByOwned::Hand, true)));

    let let_go = store.hold_kept(None, early, false).expect("let go");
    assert_eq!(store.kept_spans(at), both[1..]);
    store.undo_entry(let_go).expect("undone");
    assert_eq!(store.kept_spans(at), both, "held again");
}

/// What went before the stretch was asked for is not kept, and the edge of the window is where it ended.
#[test]
fn nothing_is_kept_of_what_is_gone() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 20_000);
    let hole = *store.dropped_by_rules(run, rx_id()).last().expect("something went");
    assert_eq!(store.rule_gone_to((run, rx_id())), Some(hole.span.end()));
    assert_eq!(by_hand(&store, run, span(0, 1000)), None, "all of it is gone");
    assert_eq!(store.kept_spans((run, rx_id())), []);
}

#[test]
fn a_hole_names_the_judges_that_were_behind() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    let rule = KeepRule {
        wait_max: Bytes::new(2 * MIB),
        hung: OnHungJudge::DropAndTell,
        ..window(None, Some(2 * MIB))
    };
    set(&store, run, rx_id(), Some(rule));
    let _judge = store.add_judge((run, rx_id()), "I2C decode").expect("a judge");
    push(&mut w, 0, 20_000);
    let hole = *store.dropped_by_rules(run, rx_id()).first().expect("something went");
    assert!(matches!(hole.why, KeepHoleWhy::Unjudged(_)), "{hole:?}");
    assert_eq!(store.hole_judges((run, rx_id()), hole.items.0), ["I2C decode"]);
    assert_eq!(store.hole_judges((run, rx_id()), 19_999), [""; 0], "an item that is there");
}

/// Kept stretches past what they may hold are told full under the rule that bounds them, and not under one with more room.
#[test]
fn kept_data_is_full_once_some_was_not_kept() {
    let store = memory();
    let mut w = begin(&store);
    let (run, at) = (w.id(), (w.id(), rx_id()));
    assert!(!store.is_kept_full(at), "no rule");
    let rule = KeepRule { kept_max: Bytes::new(2 * MIB), ..window(None, Some(2 * MIB)) };
    set(&store, run, rx_id(), Some(rule.clone()));
    push(&mut w, 0, 1000);
    by_hand(&store, run, span(0, 100_000)).expect("held");
    assert!(!store.is_kept_full(at), "nothing went yet");
    push(&mut w, 1000, 20_000);
    assert!(store.is_kept_full(at), "{:?}", store.keep_now(at));
    set(&store, run, rx_id(), Some(KeepRule { kept_max: Bytes::new(64 * MIB), ..rule }));
    assert!(!store.is_kept_full(at), "there is room again");
}

/// The newest item is told while one still to come may be put before it, which the newest final one leaves out.
#[test]
fn the_newest_item_counts_before_it_is_final() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    let newest = |store: &Store| store.newest_start(run, rx_id()).expect("reads");
    assert_eq!(newest(&store), None);
    push(&mut w, 0, 10);
    assert_eq!(newest(&store), Some(Tick(90)));
    push(&mut w, 10, 2000);
    assert_eq!(newest(&store), Some(Tick(19_990)), "after a seal");
    let newest_final = store.newest_final(run, rx_id()).expect("reads");
    assert!(newest_final < newest(&store), "{newest_final:?}");
}
