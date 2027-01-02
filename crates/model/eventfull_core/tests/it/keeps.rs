//! Keep rules (CORE-277): what a rule covers, stretches kept, data gone and why, and what of it an older build reads.

#![expect(clippy::indexing_slicing, reason = "runs, tracks and entries the test made itself")]

use eventfull_core::*;
use eventfull_time::TickSpan;
use exact_units::{Bytes, Nanos};
use proptest::prelude::*;
use shrink_wrap::ArrayVec;
use shrink_wrap::prelude::*;

use crate::entries::ACTOR;
use crate::model::{assert_same, begun, call_of};
use crate::round_trip::{run, span};

const T: TrackId = TrackId(5);
const U: TrackId = TrackId(6);
/// The run of [begun] still written.
const R: u8 = 3;
const KEPT_MAX: u64 = 1000;

/// A window of `seconds`.
pub(crate) fn rule(seconds: u64) -> KeepRule {
    let window = KeepWindow { age: Some(Nanos::new(seconds * 1_000_000_000)), bytes: None };
    KeepRule::new(window, Bytes::new(500), Bytes::new(KEPT_MAX))
}

fn newest(seconds: u64) -> KeepRule {
    KeepRule { full: OnKeptFull::KeepNewest, ..rule(seconds) }
}

/// [rule] that keeps around items as each of `around` asks.
fn around(seconds: u64, around: &[KeepAround]) -> KeepRule {
    let mut list = ArrayVec::new();
    for a in around {
        list.push(*a).expect("as many as a rule takes");
    }
    KeepRule { around: list, ..rule(seconds) }
}

fn try_apply(m: &mut ProjectModel, wall: i64, call: &CallOwned) -> Result<FactRef, Refusal> {
    m.apply(Tick(wall), ACTOR, call).map(|(at, _)| match at {
        EntryRef::Fact(at) => at,
        EntryRef::Project(_) => panic!("{call:?} goes on its run's facts track"),
    })
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> FactRef {
    try_apply(m, 0, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}"))
}

fn refusal(m: &ProjectModel, call: &CallOwned) -> KeepRefusal {
    match try_apply(&mut m.clone(), 0, call) {
        Err(Refusal::User(UserRefusal::Keep(why))) => why,
        other => panic!("{call:?}: {other:?}"),
    }
}

pub(crate) fn set_on(track: TrackId, rule: Option<KeepRule>) -> CallOwned {
    CallOwned::SetKeepRule(SetKeepRule { run: run(R), track, rule })
}

fn set(rule: KeepRule) -> CallOwned {
    set_on(T, Some(rule))
}

fn from(next: u64) -> CallOwned {
    CallOwned::KeepRuleFrom(KeepRuleFrom { run: run(R), track: T, next })
}

fn undo(of: FactRef) -> CallOwned {
    CallOwned::Undo(Undo { of: EntryRef::Fact(of) })
}

fn redo(of: FactRef) -> CallOwned {
    CallOwned::Redo(Redo { of: EntryRef::Fact(of) })
}

/// Items `first` up to `end`, one per tick, a byte each.
fn gone(first: u64, end: u64) -> DroppedSpan {
    let at = |n| i64::try_from(n).expect("small");
    DroppedSpan {
        span: span(at(first), at(end)),
        first,
        end,
        bytes: Bytes::new(end - first),
    }
}

fn dropped(rule: FactRef, spans: Vec<DroppedSpan>, why: DropWhyOwned) -> CallOwned {
    CallOwned::Dropped(DroppedOwned { run: run(R), track: T, rule, spans, why, overview: None })
}

fn past(rule: &KeepRule) -> DropWhyOwned {
    DropWhyOwned::PastWindow(rule.window)
}

fn unjudged(judges: &[&str]) -> DropWhyOwned {
    DropWhyOwned::Unjudged(UnjudgedOwned {
        wait_max: Bytes::new(500),
        judges: judges.iter().map(|j| (*j).to_owned()).collect(),
    })
}

pub(crate) fn keep_by(by: NamedByOwned, spans: &[(TrackId, i64, i64)]) -> CallOwned {
    CallOwned::KeptStretch(KeptStretchOwned {
        run: run(R),
        spans: spans.iter().map(|(track, a, b)| KeptSpan { track: *track, span: span(*a, *b) }).collect(),
        by,
        item: Some(ItemRef { run: run(R), track: U, ordinal: 7 }),
        why: Some("a missed reply".into()),
        instead_of: None,
    })
}

fn keep(a: i64, b: i64) -> CallOwned {
    keep_by(NamedByOwned::Judge("uds".into()), &[(T, a, b)])
}

pub(crate) fn hold(of: FactRef, held: bool) -> CallOwned {
    CallOwned::HoldKept(HoldKept { of, held })
}

fn state(m: &ProjectModel) -> &KeepState {
    &m.state.runs[&run(R)].keep
}

fn holes(m: &ProjectModel) -> Vec<HoleOwned> {
    state(m).holes.get(&T).map(|h| h.iter().cloned().collect()).unwrap_or_default()
}

/// Items `first` up to `end` that started in ticks `a` to `b`, a byte each: of a track in no order of tick.
fn late((first, end): (u64, u64), (a, b): (i64, i64)) -> DroppedSpan {
    DroppedSpan { span: span(a, b), ..gone(first, end) }
}

/// The ticks of [T] in a hole.
fn ticks_gone(m: &ProjectModel) -> Vec<TickSpan> {
    state(m).holes.get(&T).map(|h| h.ticks_in(span(i64::MIN, i64::MAX))).unwrap_or_default()
}

fn at_tick(m: &ProjectModel, tick: i64) -> Option<u64> {
    state(m).holes.get(&T)?.at_tick(Tick(tick)).map(|h| h.gone.first)
}

fn next_of(m: &ProjectModel) -> Vec<Option<u64>> {
    state(m).rules.get(&T).map(|r| r.iter().map(|r| r.next).collect()).unwrap_or_default()
}

/// [begun] with `rule` on track [T] of run [R] from item `next` on; the rule's entry.
fn ruled(rule: KeepRule, next: u64) -> (ProjectModel, FactRef) {
    let mut m = begun();
    let by = apply(&mut m, &set(rule));
    apply(&mut m, &from(next));
    (m, by)
}

/// The model a reader makes of the slots alone, through their bytes, is of the same state.
fn assert_carried(m: &ProjectModel) {
    let read = |(k, s): (SlotKey, SlotOwned)| {
        let bytes = s.to_ww_bytes_owned().expect("encodes");
        (k, SlotOwned::from_ww_bytes_owned(&bytes).expect("reads"))
    };
    let carried = ProjectModel::from_slots(m.project, m.slots().into_iter().map(read)).expect("own slots read");
    assert_eq!(carried.state, m.state);
    assert_eq!(carried.slots(), m.slots());
}

#[test]
fn a_rule_without_a_bound_is_refused_by_name() {
    let m = begun();
    let of = |age: Option<u64>, bytes: Option<u64>| KeepWindow { age: age.map(Nanos::new), bytes: bytes.map(Bytes::new) };
    let zero = |s| KeepRefusal::Zero(s);
    let too_long = Nanos::new(KEEP_MARGIN_MAX.get() + 1);
    let cases = [
        (KeepRule { window: of(None, None), ..rule(1) }, KeepRefusal::NoWindow),
        (KeepRule { window: of(Some(0), Some(5)), ..rule(1) }, zero(KeepSetting::WindowAge)),
        (KeepRule { window: of(Some(5), Some(0)), ..rule(1) }, zero(KeepSetting::WindowBytes)),
        (KeepRule { wait_max: Bytes::new(0), ..rule(1) }, zero(KeepSetting::WaitMax)),
        (KeepRule { hung: OnHungJudge::Unknown(9), ..rule(1) }, KeepRefusal::UnknownKind),
        (KeepRule { full: OnKeptFull::Unknown(9), ..rule(1) }, KeepRefusal::UnknownKind),
        (KeepRule { disk: KeepOnDisk::Unknown(9), ..rule(1) }, KeepRefusal::UnknownKind),
        (
            around(1, &[KeepAround { what: AroundWhat::Unknown(9), ..KeepAround::default() }]),
            KeepRefusal::UnknownKind,
        ),
        (
            around(1, &[KeepAround::default(), KeepAround { before: too_long, ..KeepAround::default() }]),
            KeepRefusal::LongMargin { max: KEEP_MARGIN_MAX },
        ),
        (
            around(1, &[KeepAround { after: too_long, ..KeepAround::default() }]),
            KeepRefusal::LongMargin { max: KEEP_MARGIN_MAX },
        ),
    ];
    for (rule, why) in cases {
        assert_eq!(refusal(&m, &set(rule.clone())), why, "{rule:?}");
    }
    let nothing_kept = KeepRule { kept_max: Bytes::new(0), window: of(None, Some(5)), ..rule(1) };
    apply(&mut m.clone(), &set(nothing_kept));
    let longest = KeepAround {
        before: KEEP_MARGIN_MAX,
        after: KEEP_MARGIN_MAX,
        ..KeepAround::default()
    };
    apply(&mut m.clone(), &set(around(1, &[longest; KEEP_AROUND_MAX])));
}

/// The four settings start as decided: tell and drop, keep the first, an overview, kept stretches on disk while recording.
#[test]
fn the_settings_have_their_defaults() {
    let r = rule(1);
    assert_eq!((r.hung, r.full), (OnHungJudge::DropAndTell, OnKeptFull::KeepFirst));
    assert_eq!((r.overview, r.disk), (true, KeepOnDisk::KeptWhileRecording));
    assert!(r.around.is_empty(), "nothing is kept around errors unless the rule says so");
    let ten_ms = Nanos::new(10_000_000);
    assert_eq!(KeepAround::default(), KeepAround { what: AroundWhat::Errors, before: ten_ms, after: ten_ms });
}

/// What a rule keeps around items is set, changed and undone with it, and its project states the wire that reads it.
#[test]
fn a_rule_keeps_around_items_as_long_as_it_says_so() {
    let warnings = KeepAround {
        what: AroundWhat::Warnings,
        before: Nanos::new(5),
        after: Nanos::new(7),
    };
    let both = around(1, &[KeepAround::default(), warnings]);
    assert_eq!(both.before_max(), KeepAround::default().before, "the widest margin");
    assert_eq!(rule(1).before_max(), Nanos::new(0));
    let (mut m, _) = ruled(rule(1), 0);
    assert_eq!(m.wire(), WIRE_OF_KEEP_RULES);
    let at = apply(&mut m, &set(both.clone()));
    assert_eq!(state(&m).rule(T).map(|r| &r.rule), Some(&both), "another rule, though only this differs");
    assert_eq!((set(both.clone()).wire(), m.wire()), (WIRE_OF_KEEP_AROUND, WIRE_OF_KEEP_AROUND));
    assert!(!reads_wire(WireVersion::new(4, 27), Some(WIRE_OF_KEEP_AROUND)));
    assert_carried(&m);
    apply(&mut m, &CallOwned::Undo(Undo { of: EntryRef::Fact(at) }));
    assert_eq!(state(&m).rule(T).map(|r| r.rule.clone()), Some(rule(1)));
}

/// A rule of a build before this one reads as one that keeps around nothing, and one with too many entries does not read.
#[test]
fn a_rule_without_the_list_reads_as_one_that_keeps_nothing() {
    /// [KeepRule] as wire 4.24 has it.
    #[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
    struct RuleBefore {
        window: KeepWindow,
        wait_max: Bytes<u64>,
        kept_max: Bytes<u64>,
        hung: OnHungJudge,
        full: OnKeptFull,
        overview: bool,
        disk: KeepOnDisk,
    }
    let r = rule(1);
    let before = RuleBefore {
        window: r.window,
        wait_max: r.wait_max,
        kept_max: r.kept_max,
        hung: r.hung,
        full: r.full,
        overview: r.overview,
        disk: r.disk,
    };
    let bytes = before.to_ww_bytes_owned().expect("encodes");
    assert_eq!(KeepRule::from_ww_bytes_owned(&bytes), Ok(r));
    let mut list: ArrayVec<KeepAround, KEEP_AROUND_MAX> = ArrayVec::new();
    for _ in 0..KEEP_AROUND_MAX {
        list.push(KeepAround::default()).expect("as many as a rule takes");
    }
    assert!(list.push(KeepAround::default()).is_err(), "one more is refused");
}

#[test]
fn data_written_before_a_rule_never_falls_under_it() {
    let mut m = begun();
    let by = apply(&mut m, &set(rule(1)));
    let not_covered = |first| KeepRefusal::NotCovered { first };
    assert_eq!(refusal(&m, &dropped(by, vec![gone(0, 5)], past(&rule(1)))), not_covered(0), "no start yet");
    assert_eq!(state(&m).rules_over(T, u64::MAX), []);
    apply(&mut m, &from(100));
    assert_eq!(refusal(&m, &dropped(by, vec![gone(99, 101)], past(&rule(1)))), not_covered(99));
    assert_eq!(state(&m).rules_over(T, 99), []);
    apply(&mut m, &dropped(by, vec![gone(100, 110)], past(&rule(1))));
    // off and on again: what was recorded meanwhile, and before, is not covered
    let off = apply(&mut m, &set_on(T, None));
    assert_eq!(refusal(&m, &dropped(by, vec![gone(110, 111)], past(&rule(1)))), not_covered(110));
    let on = apply(&mut m, &undo(off));
    assert_eq!(next_of(&m), [None]);
    assert_eq!(refusal(&m, &dropped(on, vec![gone(110, 111)], past(&rule(1)))), not_covered(110));
    assert_eq!(refusal(&m, &from(109)), KeepRefusal::NoStart { track: T }, "inside a hole");
    apply(&mut m, &from(200));
    assert_eq!(refusal(&m, &from(300)), KeepRefusal::NoStart { track: T }, "said once");
    assert_eq!(refusal(&m, &dropped(on, vec![gone(110, 111)], past(&rule(1)))), not_covered(110));
    apply(&mut m, &dropped(on, vec![gone(200, 210)], past(&rule(1))));
    assert_eq!(holes(&m).len(), 2, "the hole made before stays");
    assert_carried(&m);
}

#[test]
fn a_rule_changed_while_a_run_is_written_covers_what_comes_after() {
    let (mut m, first) = ruled(rule(10), 0);
    let second = apply(&mut m, &set(rule(1)));
    apply(&mut m, &from(50));
    assert_eq!(next_of(&m), [Some(0), Some(50)]);
    let over = |m: &ProjectModel, n| state(m).rules_over(T, n).iter().map(|r| r.by).collect::<Vec<_>>();
    assert_eq!(over(&m, 49), [first, second], "both must let it go");
    assert_eq!(over(&m, 50), [second]);
    assert_eq!(state(&m).rule(T).map(|r| r.rule.clone()), Some(rule(1)));
    apply(&mut m, &dropped(first, vec![gone(0, 50)], past(&rule(10))));
    let why = dropped(first, vec![gone(50, 60)], past(&rule(10)));
    assert_eq!(refusal(&m, &why), KeepRefusal::NotCovered { first: 50 });
    let why = dropped(second, vec![gone(50, 60)], past(&rule(10)));
    assert_eq!(refusal(&m, &why), KeepRefusal::NotByRule { rule: second }, "the window of the other");
    apply(&mut m, &dropped(second, vec![gone(50, 60)], past(&rule(1))));
    let rules: Vec<_> = holes(&m).iter().map(|h| (h.rule, h.gone)).collect();
    assert_eq!(rules, [(first, gone(0, 50)), (second, gone(50, 60))], "each names its rule");
    assert_carried(&m);
}

#[test]
fn a_rule_is_undone_and_redone() {
    let mut m = begun();
    let first = apply(&mut m, &set(rule(1)));
    let at = |m: &ProjectModel| state(m).rule(T).map(|r| r.rule.clone());
    let again = apply(&mut m, &set(rule(1)));
    assert_eq!(next_of(&m).len(), 1, "the same rule is no change");
    assert!(m.apply(Tick(0), ACTOR, &undo(again)).is_err(), "nothing to undo");
    let second = apply(&mut m, &set(newest(2)));
    let undone = apply(&mut m, &undo(second));
    assert_eq!(at(&m), Some(rule(1)));
    apply(&mut m, &redo(undone));
    assert_eq!(at(&m), Some(newest(2)));
    assert!(m.apply(Tick(0), ACTOR, &undo(first)).is_err(), "changed since");
    let mut m = begun();
    let first = apply(&mut m, &set(rule(1)));
    apply(&mut m, &undo(first));
    assert_eq!((at(&m), state(&m).is_empty()), (None, true), "as if never set");
}

#[test]
fn a_kept_stretch_holds_its_data_until_let_go() {
    let (mut m, by) = ruled(rule(1), 0);
    let kept = apply(&mut m, &keep(10, 20));
    apply(&mut m, &dropped(by, vec![gone(0, 10), gone(20, 30)], past(&rule(1))));
    let middle = dropped(by, vec![gone(10, 20)], past(&rule(1)));
    assert_eq!(refusal(&m, &middle), KeepRefusal::Held { by: kept });
    assert_eq!(refusal(&m, &dropped(by, vec![gone(10, 20)], unjudged(&["uds"]))), KeepRefusal::Held { by: kept });
    let let_go = apply(&mut m, &undo(kept));
    assert_eq!(state(&m).held(T), []);
    apply(&mut m, &redo(let_go));
    assert_eq!(state(&m).held(T), [span(10, 20)], "held again, under the same name");
    assert_eq!(refusal(&m, &middle), KeepRefusal::Held { by: kept });
    apply(&mut m, &hold(kept, false));
    apply(&mut m, &middle);
    let one = holes(&m);
    assert_eq!(one.iter().map(|h| h.gone).collect::<Vec<_>>(), [gone(0, 30)], "one hole of three");
    let k = &state(&m).kept[&kept];
    assert_eq!((k.actor, k.held, &k.by), (ACTOR.id, false, &NamedByOwned::Judge("uds".into())), "who and why stay");
    assert_eq!((k.why.as_deref(), k.item.map(|i| i.ordinal)), (Some("a missed reply"), Some(7)));
    assert_carried(&m);
}

/// Stretches that touch or overlap read as one; each keeps its own entry, so letting one go leaves what the others hold.
#[test]
fn kept_stretches_join_when_read() {
    let mut m = begun();
    let hand = |spans: &[_]| keep_by(NamedByOwned::Hand, spans);
    let a = apply(&mut m, &hand(&[(T, 0, 10), (U, 5, 6)]));
    let b = apply(&mut m, &hand(&[(T, 8, 15)]));
    apply(&mut m, &hand(&[(T, 15, 20), (T, 30, 40)]));
    assert_eq!(state(&m).held(T), [span(0, 20), span(30, 40)]);
    assert_eq!(state(&m).held(U), [span(5, 6)]);
    apply(&mut m, &hold(b, false));
    assert_eq!(state(&m).held(T), [span(0, 10), span(15, 20), span(30, 40)]);
    apply(&mut m, &hold(a, false));
    assert_eq!(state(&m).held(T), [span(15, 20), span(30, 40)]);
    assert_eq!(state(&m).held(U), []);
    // an instant at the end of another is a tick more; one at a start or inside is none
    apply(&mut m, &hand(&[(U, 10, 20), (U, 20, 20), (U, 10, 10), (U, 15, 15)]));
    assert_eq!(state(&m).held(U), [span(10, 20), span(20, 20)]);
    apply(&mut m, &hand(&[(U, 20, 25)]));
    assert_eq!(state(&m).held(U), [span(10, 25)]);
    assert_carried(&m);
}

#[test]
fn a_reason_is_one_its_rule_gives() {
    let (m, first) = ruled(rule(1), 0);
    let (n, new) = ruled(newest(1), 0);
    let max = Bytes::new(KEPT_MAX);
    let ok = |m: &ProjectModel, by, why| _ = apply(&mut m.clone(), &dropped(by, vec![gone(0, 5)], why));
    let no = |m: &ProjectModel, by, why| {
        assert_eq!(refusal(m, &dropped(by, vec![gone(0, 5)], why)), KeepRefusal::NotByRule { rule: by });
    };
    ok(&m, first, DropWhyOwned::KeptFull(max));
    no(&m, first, DropWhyOwned::LetGo(max));
    no(&m, first, DropWhyOwned::KeptFull(Bytes::new(1)));
    ok(&n, new, DropWhyOwned::LetGo(max));
    no(&n, new, DropWhyOwned::KeptFull(max));
    ok(&m, first, unjudged(&["uds", "nrc"]));
    let (stops, by) = ruled(KeepRule { hung: OnHungJudge::StopRecording, ..rule(1) }, 0);
    no(&stops, by, unjudged(&["uds"]));
    // a full budget lets go of what a stretch names, nothing else does
    let mut held = m.clone();
    apply(&mut held, &keep(0, 5));
    ok(&held, first, DropWhyOwned::KeptFull(max));
}

#[test]
fn what_breaks_a_limit_is_refused() {
    let (mut m, by) = ruled(rule(1), 0);
    let long = "x".repeat(KEEP_NAME_BYTES_MAX + 1);
    let many: Vec<String> = (0..=JUDGES_MAX).map(|i| format!("judge {i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for judges in [&[][..], &[""], &[&long], &["a", "a"], &many] {
        assert_eq!(refusal(&m, &dropped(by, vec![gone(0, 5)], unjudged(judges))), KeepRefusal::BadText);
    }
    for name in [String::new(), long] {
        assert_eq!(refusal(&m, &keep_by(NamedByOwned::Trigger(name), &[(T, 0, 1)])), KeepRefusal::BadText);
    }
    let spans = |n: usize| (0..n as u64).map(|i| gone(i * 2, i * 2 + 1)).collect::<Vec<_>>();
    let bad = [
        vec![],
        vec![gone(5, 5)],
        vec![gone(5, 9), gone(8, 12)],
        vec![gone(8, 9), gone(1, 2)],
        spans(DROPPED_SPANS_MAX + 1),
    ];
    for spans in bad {
        assert_eq!(refusal(&m, &dropped(by, spans, past(&rule(1)))), KeepRefusal::BadSpans);
    }
    assert_eq!(refusal(&m, &keep_by(NamedByOwned::Hand, &[])), KeepRefusal::BadSpans);
    assert_eq!(
        refusal(&m, &keep_by(NamedByOwned::Hand, &vec![(T, 0, 1); KEPT_SPANS_MAX + 1])),
        KeepRefusal::BadSpans
    );
    apply(&mut m, &dropped(by, vec![gone(10, 20)], past(&rule(1))));
    for (a, b) in [(10, 20), (15, 16), (5, 11), (0, 30)] {
        assert_eq!(refusal(&m, &dropped(by, vec![gone(a, b)], past(&rule(1)))), KeepRefusal::AlreadyGone { first: a });
    }
}

#[test]
fn a_closed_run_drops_nothing_and_still_takes_edits() {
    let (mut m, by) = ruled(rule(1), 0);
    apply(&mut m, &CallOwned::Closed(RunOnly { run: run(R) }));
    let closed = KeepRefusal::Closed { run: run(R) };
    assert_eq!(refusal(&m, &dropped(by, vec![gone(0, 5)], past(&rule(1)))), closed);
    assert_eq!(refusal(&m, &from(9)), closed);
    let kept = apply(&mut m, &keep(0, 5));
    apply(&mut m, &undo(kept));
    apply(&mut m, &set_on(T, None));
}

/// Holes of one rule and one reason join on both sides, and tell when; another reason or a gap between keeps them apart.
#[test]
fn holes_join_by_rule_and_reason() {
    let (mut m, by) = ruled(rule(1), 0);
    let mut at = |wall, a, b, why| _ = try_apply(&mut m, wall, &dropped(by, vec![gone(a, b)], why)).expect("dropped");
    at(1, 0, 10, past(&rule(1)));
    at(2, 20, 30, past(&rule(1)));
    at(3, 10, 20, past(&rule(1)));
    at(4, 30, 40, unjudged(&["uds"]));
    at(5, 40, 50, unjudged(&["nrc", "uds"]));
    at(6, 60, 70, past(&rule(1)));
    let got = holes(&m);
    let seen: Vec<_> = got.iter().map(|h| (h.gone, h.from, h.to)).collect();
    let want = [
        (gone(0, 30), Tick(1), Tick(3)),
        (gone(30, 50), Tick(4), Tick(5)),
        (gone(60, 70), Tick(6), Tick(6)),
    ];
    assert_eq!(seen, want);
    assert_eq!(got[1].why, unjudged(&["uds", "nrc"]), "every judge that was behind");
    let track = &state(&m).holes[&T];
    assert_eq!(track.at_item(49).map(|h| h.gone.first), Some(30));
    assert_eq!(track.at_item(50), None);
    assert_eq!(ticks_gone(&m), [span(0, 50), span(60, 70)]);
    assert_carried(&m);
}

/// Past [HOLES_MAX] a hole joins the one it touches whatever the reason, and says which others are in it.
#[test]
fn too_many_holes_join_and_say_so() {
    let (mut m, by) = ruled(rule(1), 0);
    let n = HOLES_MAX as u64;
    for i in 0..n + 10 {
        let why = if i % 2 == 0 { past(&rule(1)) } else { unjudged(&["uds"]) };
        apply(&mut m, &dropped(by, vec![gone(i, i + 1)], why));
    }
    let got = holes(&m);
    assert_eq!(got.len(), HOLES_MAX);
    let last = got.last().expect("holes");
    assert_eq!((last.gone, last.also.len()), (gone(n - 1, n + 10), 1), "{last:?}");
    assert!(got.iter().rev().skip(1).all(|h| h.also.is_empty()));
    assert_carried(&m);
}

/// A run that drops for weeks: neither the state nor the model grows with the drops, and each entry changes one slot.
#[test]
fn a_million_drops_are_one_hole() {
    let (mut m, by) = ruled(rule(1), 0);
    let size = |m: &ProjectModel| format!("{m:?}").len();
    let mut early = 0;
    for i in 0..1_000_000_u64 {
        let at = apply(&mut m, &dropped(by, vec![gone(i, i + 1)], past(&rule(1))));
        if i % 100_000 == 1000 {
            assert_eq!(m.changed_slots(EntryRef::Fact(at)).len(), 3, "the head, the next entry and the hole");
        }
        if i == 1000 {
            early = size(&m);
        }
    }
    assert_eq!(holes(&m).iter().map(|h| h.gone).collect::<Vec<_>>(), [gone(0, 1_000_000)]);
    assert!(size(&m) < early + 200, "{} bytes after {early}", size(&m));
}

/// What a broken bus asks for past the limits is counted in records that grow, a bounded number of them.
#[test]
fn what_is_not_kept_is_counted() {
    let mut m = begun();
    let not_kept =
        |by: NamedByOwned, why, count, a, b| CallOwned::NotKept(NotKeptOwned { run: run(R), track: T, by, why, count, span: span(a, b) });
    let judge = |n: usize| NamedByOwned::Judge(format!("judge {n}"));
    for i in 0..1000 {
        try_apply(&mut m, i, &not_kept(judge(0), NotKeptWhy::BudgetFull, 3, i, i + 1)).expect("counted");
    }
    let counts = |m: &ProjectModel| state(m).not_kept[&T].clone();
    let got = counts(&m);
    let [one] = got.as_slice() else { panic!("one record: {got:?}") };
    assert_eq!((one.count, one.span, one.from, one.to), (3000, span(0, 1000), Tick(0), Tick(999)));
    for i in 0..1000 {
        for why in [NotKeptWhy::BudgetFull, NotKeptWhy::TooMany, NotKeptWhy::Gone] {
            apply(&mut m, &not_kept(judge(i), why, 1, 0, 1));
        }
    }
    let got = counts(&m);
    assert!(got.len() <= NOT_KEPT_COUNTS_MAX, "{}", got.len());
    assert_eq!(got.iter().map(|c| c.count).sum::<u64>(), 6000, "none is lost");
    assert!(got.iter().any(|c| c.by == NamedByOwned::Others));
    assert_carried(&m);
}

/// At the limit a new stretch takes the place of the oldest whose data is gone; with none it is refused.
#[test]
fn kept_stretches_have_a_limit() {
    let (mut m, by) = ruled(newest(1), 0);
    let n = i64::try_from(KEPT_STRETCHES_MAX).expect("small");
    let first = apply(&mut m, &keep(0, 10));
    let second = apply(&mut m, &keep(20, 30));
    for i in 2..n {
        apply(&mut m, &keep(i * 20, i * 20 + 10));
    }
    let more = keep(n * 20, n * 20 + 10);
    assert_eq!(refusal(&m, &more), KeepRefusal::TooManyKept);
    let let_go = DropWhyOwned::LetGo(Bytes::new(KEPT_MAX));
    // the second's data goes by two reasons, the first keeps an item
    apply(&mut m, &dropped(by, vec![gone(0, 9), gone(20, 25)], let_go));
    apply(&mut m, &hold(second, false));
    apply(&mut m, &dropped(by, vec![gone(25, 40)], past(&newest(1))));
    let instead = |of| {
        let mut named = more.clone();
        let CallOwned::KeptStretch(k) = &mut named else {
            unreachable!("a stretch")
        };
        k.instead_of = Some(of);
        named
    };
    assert_eq!(refusal(&m, &instead(first)), KeepRefusal::TooManyKept, "one that still holds data never gives way");
    let mut other = m.clone();
    let at = apply(&mut other, &instead(second));
    assert!(state(&other).kept.contains_key(&at) && !state(&other).kept.contains_key(&second));
    let at = apply(&mut m, &more);
    let kept = &state(&m).kept;
    assert_eq!(kept.len(), KEPT_STRETCHES_MAX);
    assert!(kept.contains_key(&first) && kept.contains_key(&at) && !kept.contains_key(&second));
    assert!(m.changed_slots(EntryRef::Fact(at)).contains(&SlotKey::KeptStretch(second)), "its slot goes");
    assert_eq!(refusal(&m, &keep(1, 2)), KeepRefusal::TooManyKept);
}

/// Late items go under their own ticks, before those of a hole made earlier and over them, and are found by both.
#[test]
fn late_items_go_in_any_order_of_tick() {
    let (mut m, by) = ruled(rule(1), 0);
    apply(&mut m, &dropped(by, vec![late((0, 5), (100, 200))], past(&rule(1))));
    apply(
        &mut m,
        &dropped(
            by,
            vec![late((5, 7), (50, 60)), late((7, 9), (150, 300)), late((9, 10), (150, 160))],
            unjudged(&["uds"]),
        ),
    );
    let firsts: Vec<_> = holes(&m).iter().map(|h| (h.gone.first, h.gone.end)).collect();
    assert_eq!(firsts, [(0, 5), (5, 7), (7, 10)], "in order of number; the last two overlap and join");
    assert_eq!(ticks_gone(&m), [span(50, 60), span(100, 300)]);
    let track = &state(&m).holes[&T];
    assert_eq!((track.at_item(6).map(|h| h.gone.first), track.at_item(10)), (Some(5), None));
    assert_eq!([49, 50, 59, 60, 99].map(|t| at_tick(&m, t)), [None, Some(5), Some(5), None, None]);
    let over: Vec<_> = track.over(span(55, 160)).map(|h| h.gone.first).collect();
    assert_eq!(over, [5, 0, 7], "in order of tick");
    for spans in [
        vec![late((9, 11), (400, 500))],
        vec![late((10, 11), (0, 1)), late((4, 5), (500, 501))],
    ] {
        let of = dropped(by, spans, past(&rule(1)));
        assert!(
            matches!(refusal(&m, &of), KeepRefusal::AlreadyGone { .. } | KeepRefusal::BadSpans),
            "numbers stay apart: {of:?}"
        );
    }
    assert_carried(&m);
}

/// Of several holes over a tick the one that starts last answers, of those that start together the one of higher numbers.
#[test]
fn a_tick_in_several_holes_has_one_answer() {
    let (m, by) = ruled(rule(1), 0);
    let spans = [((0, 1), (0, 100)), ((2, 3), (20, 40)), ((4, 5), (20, 30)), ((6, 7), (10, 90))];
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
        let mut m = m.clone();
        for i in order {
            let (numbers, ticks) = spans[i];
            apply(&mut m, &dropped(by, vec![late(numbers, ticks)], past(&rule(1))));
        }
        let got = [5, 10, 25, 35, 40, 95, 100].map(|t| at_tick(&m, t));
        assert_eq!(got, [Some(0), Some(6), Some(4), Some(2), Some(6), Some(0), None], "{order:?}");
        assert_carried(&m);
    }
}

/// What a kept stretch holds and what no rule covers stays, whatever the order of ticks and of the entries.
#[test]
fn late_items_kept_or_not_covered_are_refused() {
    let (mut m, by) = ruled(rule(1), 10);
    let of = |spans: &[DroppedSpan]| dropped(by, spans.to_vec(), past(&rule(1)));
    let far = late((10, 12), (500, 600));
    let on_it = [
        late((12, 13), (0, 55)),
        late((12, 13), (59, 90)),
        late((12, 13), (0, 90)),
        late((12, 13), (55, 55)),
    ];
    let beside = [late((12, 13), (0, 50)), late((12, 13), (60, 90)), late((12, 13), (60, 60))];
    // the stretch before any drop
    let mut first = m.clone();
    let kept = apply(&mut first, &keep(50, 60));
    // and after one over its ticks
    apply(&mut m, &of(&[far, late((20, 21), (40, 70))]));
    let mut second = m;
    let again = apply(&mut second, &keep(50, 60));
    for s in on_it {
        assert_eq!(refusal(&first, &of(&[far, s])), KeepRefusal::Held { by: kept }, "{s:?}");
        assert_eq!(
            refusal(&first, &of(&[s, DroppedSpan { first: 13, end: 14, ..far }])),
            KeepRefusal::Held { by: kept },
            "{s:?}"
        );
        assert_eq!(refusal(&second, &of(&[s])), KeepRefusal::Held { by: again }, "{s:?}");
    }
    for s in beside {
        apply(&mut first.clone(), &of(&[far, s]));
        apply(&mut second.clone(), &of(&[s]));
    }
    let before = late((9, 10), (1000, 1001));
    assert_eq!(
        refusal(&first, &of(&[before, far])),
        KeepRefusal::NotCovered { first: 9 },
        "newer ticks, older number"
    );
    assert_eq!(refusal(&first, &of(&[far, before])), KeepRefusal::BadSpans);
}

/// Holes with ticks between them stay apart, though no item number is: a stretch kept there is not taken for gone.
#[test]
fn a_hole_never_tells_of_ticks_between_what_went() {
    let (mut m, by) = ruled(rule(1), 0);
    let n = HOLES_MAX as u64 + 10;
    for i in 0..n {
        let at = i.cast_signed() * 10;
        apply(&mut m, &dropped(by, vec![late((i, i + 1), (at, at + 5))], past(&rule(1))));
    }
    assert_eq!(holes(&m).len() as u64, n, "also past the limit");
    assert_eq!((at_tick(&m, 7), at_tick(&m, 10)), (None, Some(1)));
    assert_carried(&m);
}

/// The search by tick against every hole looked at, for any holes put in in any order.
fn assert_found(holes: &Holes) {
    let all: Vec<_> = holes.iter().map(|h| h.gone).collect();
    assert!(all.windows(2).all(|w| w[0].end <= w[1].first), "{all:?}");
    for t in -1..50 {
        let over = all.iter().filter(|g| g.span.contains(Tick(t)));
        let want = over.max_by_key(|g| (g.span.start(), g.first)).map(|g| g.first);
        assert_eq!(holes.at_tick(Tick(t)).map(|h| h.gone.first), want, "tick {t} of {all:?}");
        let range = span(t, t + 4);
        let mut want: Vec<_> = all.iter().filter(|g| g.span.overlaps(range)).collect();
        want.sort_by_key(|g| (g.span.start(), g.first));
        assert!(holes.over(range).map(|h| &h.gone).eq(want), "{range:?} of {all:?}");
        let ticks = |spans: &[TickSpan]| (t..t + 4).filter(|t| spans.iter().any(|s| s.contains(Tick(*t)))).collect::<Vec<_>>();
        let spans: Vec<_> = all.iter().map(|g| g.span).collect();
        assert_eq!(ticks(&holes.ticks_in(range)), ticks(&spans), "{range:?} of {all:?}");
    }
}

/// The newest marks of a track's judges stand for all before them, closed runs too, and go with the last judge.
#[test]
fn judges_marks_are_carried_in_place_of_those_before() {
    let marks = |judges: &[(&str, Option<i64>)]| {
        let judges = judges.iter().map(|(name, at)| MarkOfJudgeOwned { name: (*name).into(), mark: at.map(Tick) });
        CallOwned::JudgeMarks(JudgeMarksOwned { run: run(R), track: T, judges: judges.collect() })
    };
    let (mut m, _) = ruled(rule(1), 0);
    assert_eq!(m.wire(), WIRE_OF_KEEP_RULES);
    apply(&mut m, &marks(&[("uds", Some(5)), ("nrc", None)]));
    assert_eq!((m.wire(), marks(&[]).wire()), (WIRE_OF_KEEP_FOLDERS, WIRE_OF_KEEP_FOLDERS));
    assert!(!reads_wire(WIRE_OF_BANKS, Some(m.wire())), "a build before it would lose them");
    apply(&mut m, &marks(&[("uds", Some(9))]));
    assert_eq!(state(&m).judges[&T], [MarkOfJudgeOwned { name: "uds".into(), mark: Some(Tick(9)) }]);
    assert_carried(&m);
    assert_eq!(refusal(&m, &marks(&[("uds", None), ("uds", None)])), KeepRefusal::BadText);
    assert_eq!(refusal(&m, &marks(&[("", None)])), KeepRefusal::BadText);
    apply(&mut m, &marks(&[]));
    assert!(state(&m).judges.is_empty(), "the last one finished");
    assert_carried(&m);
}

/// What was in memory only goes by the rule that held it, kept or not, and no further than its writer said; the newest entry
/// stands for those before it, and a project without one states the wire it did.
#[test]
fn what_was_in_memory_only_is_lost_by_its_rule() {
    let held = |held: Option<(FactRef, u64)>| {
        let held = held.map(|(rule, before)| InMemory { rule, before, from: Tick(3), tick: Tick(7) });
        CallOwned::HeldInMemory(HeldInMemory { run: run(R), track: T, held })
    };
    let lost = |rule, spans: &[DroppedSpan]| dropped(rule, spans.to_vec(), DropWhyOwned::NotOnDisk(NotOnDisk::WriterStopped));
    let (mut m, by) = ruled(rule(1), 2);
    apply(&mut m, &keep(5, 6));
    let none = KeepRefusal::NotInMemory { first: 3 };
    assert_eq!(refusal(&m, &lost(by, &[gone(3, 9)])), none, "nothing said so");
    assert_eq!(
        refusal(&m, &held(Some((FactRef { run: run(R), ordinal: 0 }, 9)))),
        KeepRefusal::NotCovered { first: 9 }
    );
    apply(&mut m, &held(Some((by, 4))));
    apply(&mut m, &held(Some((by, 20))));
    assert_eq!((m.wire(), held(None).wire()), (WIRE_OF_HELD_IN_MEMORY, WIRE_OF_HELD_IN_MEMORY));
    assert!(!reads_wire(WIRE_OF_KEEP_AROUND, Some(m.wire())), "a build before it would call it damage");
    assert_carried(&m);

    assert_eq!(refusal(&m, &lost(by, &[gone(3, 21)])), none, "no number from there on was given out");
    // the rule goes, what it held stays told
    let mut off = m.clone();
    apply(&mut off, &set_on(T, None));
    apply(&mut off, &held(Some((by, 24))));
    for m in [&mut m, &mut off] {
        apply(m, &lost(by, &[gone(3, 9), gone(12, 20)]));
        apply(m, &held(None));
        assert_eq!(state(m).in_memory.len(), 0);
        assert_eq!(told(m), [(3, 9, 3, 9), (12, 20, 12, 20)]);
        assert_eq!(m.wire(), WIRE_OF_HELD_IN_MEMORY, "the hole says what an older build can't read");
        assert_carried(m);
    }
    assert_eq!(
        refusal(&off, &held(Some((by, 30)))),
        KeepRefusal::NotCovered { first: 30 },
        "nothing is held by it any more"
    );
}

/// A damaged slot of keep rules is left out: a value under another's key, holes over each other, a hole of nothing.
#[test]
fn a_bad_slot_of_keep_rules_is_left_out() {
    let (mut m, by) = ruled(rule(1), 0);
    apply(&mut m, &dropped(by, vec![gone(0, 5), gone(10, 20)], past(&rule(1))));
    let [first, second] = holes(&m).try_into().expect("two holes");
    let key = |track, first| SlotKey::Hole(HoleKey { run: run(R), track, first, from: None });
    let rules = SlotKey::KeepRules(RunTrackKey { run: run(R), track: T });
    let nothing = HoleOwned { gone: gone(30, 30), ..first.clone() };
    let bad = [
        (key(T, 3), SlotOwned::Hole(first.clone())),
        (key(T, 30), SlotOwned::Hole(nothing)),
        (key(T, 15), SlotOwned::Hole(HoleOwned { gone: gone(15, 25), ..second })),
        (rules, SlotOwned::Hole(first)),
        (rules, SlotOwned::KeepRules(KeepRulesSlotOwned { rules: vec![] })),
    ];
    for (k, v) in bad {
        let slots = m.slots().into_iter().filter(|(have, _)| *have != k).chain([(k, v)]);
        let read = ProjectModel::from_held_slots(m.project, slots);
        assert!(read.is_slot_left_out(k), "{k:?}");
        assert_eq!(holes(&read), holes(&m), "{k:?}");
    }
}

/// A project without a rule states the wire it did; one with a rule or what one left is refused by an older build, which
/// would record on without the rule and take what is gone for lost.
#[test]
fn an_older_reader_refuses_a_project_with_a_keep_rule() {
    let older = WireVersion::new(4, 23);
    assert!(!reads_wire(older, Some(WIRE_OF_KEEP_RULES)));
    assert!(reads_wire(VERSION, Some(WIRE_OF_KEEP_RULES)));
    let mut m = begun();
    assert_eq!(m.wire(), WIRE_WITHOUT_BLOBS, "none had a rule");
    let by = apply(&mut m, &set(rule(1)));
    assert_eq!((set(rule(1)).wire(), m.wire()), (WIRE_OF_KEEP_RULES, WIRE_OF_KEEP_RULES));
    apply(&mut m, &from(0));
    apply(&mut m, &dropped(by, vec![gone(0, 5)], past(&rule(1))));
    apply(&mut m, &set_on(T, None));
    assert_eq!(m.compacted().wire(), WIRE_OF_KEEP_RULES, "the hole is still told");
    for call in [from(0), keep(0, 1), hold(by, false), dropped(by, vec![gone(0, 1)], past(&rule(1)))] {
        assert_eq!(call.wire(), WIRE_OF_KEEP_RULES, "{call:?}");
    }
}

/// A call of keep rules, or one that meets them, over a small universe. Names of entries come from `m`, so most are of one
/// that exists.
pub(crate) fn keep_call_of(m: &ProjectModel, (kind, a, b, c, x, y): (u8, u8, u8, u8, i8, i8)) -> CallOwned {
    // mostly the run still written
    let r = if a % 4 == 0 { run(a / 4 % 3 + 1) } else { run(R) };
    let track = TrackId(u64::from(b % 3) + 5);
    let empty = KeepState::default();
    let keep = m.state.runs.get(&r).map_or(&empty, |r| &r.keep);
    let rules = [
        rule(1),
        rule(2),
        newest(1),
        KeepRule { hung: OnHungJudge::StopRecording, ..newest(2) },
    ];
    let one = rules[usize::from(c % 4)].clone();
    let end = keep.holes.get(&track).and_then(Holes::last).map_or(0, |h| h.gone.end);
    // mostly behind what is gone, else in it or in what an earlier drop left
    let first = if a % 3 == 1 {
        u64::from(a) % (end + 1)
    } else {
        end + u64::from(x.unsigned_abs() % 3)
    };
    let name = if c % 2 == 0 { "uds" } else { "nrc" };
    let by = match y % 3 {
        0 => NamedByOwned::Hand,
        1 => NamedByOwned::Judge(name.into()),
        _ => NamedByOwned::Trigger(name.into()),
    };
    // on track 7 in any order of tick, over each other, some without a tick
    let place = |n: u64| match track.0 {
        7 => (i64::from(y.unsigned_abs() % 40), i64::from(y.unsigned_abs() % 40) + i64::from(x.unsigned_abs() % 7)),
        _ => (n.cast_signed(), n.cast_signed() + 1),
    };
    let numbers = first..first + 1 + u64::from(c % 3);
    let spans = numbers.map(|n| late((n, n + 1), place(n * u64::from(1 + b % 2)))).collect();
    match kind % 10 {
        0 => CallOwned::SetKeepRule(SetKeepRule { run: r, track, rule: (y % 4 != 0).then_some(one) }),
        1 | 2 => CallOwned::KeepRuleFrom(KeepRuleFrom { run: r, track, next: first }),
        3 => {
            let start = i64::from(x.unsigned_abs() % 40);
            let spans = vec![KeptSpan { track, span: span(start, start + i64::from(c % 5)) }];
            CallOwned::KeptStretch(KeptStretchOwned { run: r, spans, by, item: None, why: None, instead_of: None })
        }
        4 => {
            let of = keep.kept.keys().nth(usize::from(c) % keep.kept.len().max(1));
            hold(of.copied().unwrap_or(FactRef { run: r, ordinal: 1 }), y % 2 == 0)
        }
        5 => {
            let why = if x % 2 == 0 { NotKeptWhy::BudgetFull } else { NotKeptWhy::TooMany };
            CallOwned::NotKept(NotKeptOwned { run: r, track, by, why, count: c.into(), span: span(0, 5) })
        }
        8 => {
            let marks = [("uds", x), ("nrc", y)].into_iter().take(usize::from(c % 3));
            let judges = marks.map(|(name, at)| MarkOfJudgeOwned { name: name.into(), mark: (at >= 0).then_some(Tick(at.into())) });
            CallOwned::JudgeMarks(JudgeMarksOwned { run: r, track, judges: judges.collect() })
        }
        9 => {
            let rule = keep.rule(track).map_or(FactRef { run: r, ordinal: 1 }, |r| r.by);
            let held = (y % 3 != 0).then_some(InMemory {
                rule,
                before: first + u64::from(c),
                from: Tick(3),
                tick: Tick(x.into()),
            });
            CallOwned::HeldInMemory(HeldInMemory { run: r, track, held })
        }
        _ if y % 5 == 4 => {
            let rule = keep.in_memory.get(&track).map_or(FactRef { run: r, ordinal: 1 }, |h| h.rule);
            let why = DropWhyOwned::NotOnDisk(NotOnDisk::DiskRefused);
            CallOwned::Dropped(DroppedOwned { run: r, track, rule, spans, why, overview: None })
        }
        _ => {
            let over = keep.rules_over(track, first).first();
            let (rule, window) = over.map_or((FactRef { run: r, ordinal: 1 }, one.window), |r| (r.by, r.rule.window));
            let why = match y % 4 {
                0 => unjudged(&[name]),
                1 => DropWhyOwned::LetGo(Bytes::new(KEPT_MAX)),
                _ => DropWhyOwned::PastWindow(window),
            };
            CallOwned::Dropped(DroppedOwned { run: r, track, rule, spans, why, overview: None })
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// More holes than one block of the search has, in any order of number and tick.
    #[test]
    fn holes_are_found_by_tick(
        order in Just((0..700_u64).collect::<Vec<_>>()).prop_shuffle(),
        ticks in prop::collection::vec((0..48_i64, 0..9_i64), 700),
    ) {
        let (mut m, by) = ruled(rule(1), 0);
        for (i, n) in order.into_iter().enumerate() {
            let (at, len) = ticks[i];
            // every third number stays
            let first = n + n / 2;
            apply(&mut m, &dropped(by, vec![late((first, first + 1), (at, at + len))], past(&rule(1))));
        }
        assert_found(&state(&m).holes[&T]);
        assert_carried(&m);
    }

    /// After any calls: each edit is undone and redone, no hole lies in another or in a held stretch gone for its age, and
    /// the slots carry all of it.
    #[test]
    fn keep_rules_hold_after_any_calls(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..80),
    ) {
        let mut m = begun();
        for raw in calls {
            let call = if raw.0 < 200 { keep_call_of(&m, raw) } else { call_of(raw) };
            let before = m.clone();
            let Ok((at, inverse)) = m.apply(Tick(0), ACTOR, &call) else {
                prop_assert_eq!(format!("{m:?}"), format!("{before:?}"), "{:?} refused", call);
                continue;
            };
            for r in m.state.runs.values() {
                r.keep.holes.values().for_each(assert_found);
            }
            if let CallOwned::Dropped(d) = &call && matches!(d.why, DropWhyOwned::PastWindow(_) | DropWhyOwned::Unjudged(_)) {
                let held = before.state.runs[&d.run].keep.held(d.track);
                let meets = |s: &DroppedSpan| held.iter().any(|h| h.overlaps(s.span));
                prop_assert!(!d.spans.iter().any(meets), "{:?} of {:?}", d, held);
            }
            if inverse.is_empty() {
                continue;
            }
            let mut undone = m.clone();
            let (undo_at, _) = undone.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: at })).expect("undone");
            assert_same(&before.state, &undone.state, &format!("{call:?} undone"));
            undone.apply(Tick(0), ACTOR, &CallOwned::Redo(Redo { of: undo_at })).expect("redone");
            assert_same(&m.state, &undone.state, &format!("{call:?} redone"));
        }
        assert_carried(&m);
    }
}

/// Ticks `a` to `b` without an item, before item `next`.
fn quiet(next: u64, (a, b): (i64, i64)) -> DroppedSpan {
    DroppedSpan { bytes: Bytes::new(1), ..late((next, next), (a, b)) }
}

/// Each hole of [T]: its item numbers and its ticks.
fn told(m: &ProjectModel) -> Vec<(u64, u64, i64, i64)> {
    let of = |h: HoleOwned| (h.gone.first, h.gone.end, h.gone.span.start().0, h.gone.span.end().0);
    holes(m).into_iter().map(of).collect()
}

/// Stretches without an item that follow each other are one hole, with the items before and after them too.
#[test]
fn stretches_without_an_item_grow_one_hole() {
    let (mut m, by) = ruled(rule(1), 0);
    let of = |spans: &[DroppedSpan]| dropped(by, spans.to_vec(), past(&rule(1)));
    for i in 0..1000 {
        apply(&mut m, &of(&[quiet(0, (i * 10, i * 10 + 10))]));
    }
    assert_eq!(told(&m), [(0, 0, 0, 10_000)]);
    let spans = [
        late((0, 3), (10_000, 10_010)),
        quiet(3, (10_010, 10_020)),
        quiet(3, (10_020, 10_030)),
        late((3, 4), (10_030, 10_040)),
    ];
    apply(&mut m, &of(&spans));
    assert_eq!(told(&m), [(0, 4, 0, 10_040)]);
    assert_eq!(state(&m).holes[&T].at_item(3).map(|h| h.gone.end), Some(4));
    assert_carried(&m);
}

/// Several stretches without an item at one number stay apart where something lies between them, whatever order they go in, and
/// one that fills the gap joins all.
#[test]
fn stretches_without_an_item_lie_apart_at_one_number() {
    let first = [
        quiet(4, (40, 50)),
        quiet(4, (60, 70)),
        quiet(4, (80, 90)),
        late((4, 6), (100, 120)),
        late((2, 4), (20, 30)),
    ];
    for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [3, 1, 4, 0, 2]] {
        let (mut m, by) = ruled(rule(1), 0);
        let of = |s: DroppedSpan| dropped(by, vec![s], past(&rule(1)));
        for i in order {
            apply(&mut m, &of(first[i]));
        }
        let apart = [(2, 4, 20, 30), (4, 4, 40, 50), (4, 4, 60, 70), (4, 4, 80, 90), (4, 6, 100, 120)];
        assert_eq!(told(&m), apart, "{order:?}");
        let ticks = [45, 55, 65, 110].map(|t| state(&m).holes[&T].at_tick(Tick(t)).map(|h| h.gone.span.start().0));
        assert_eq!(ticks, [Some(40), None, Some(60), Some(100)]);
        assert_eq!([3, 4, 6].map(|n| state(&m).holes[&T].at_item(n).map(|h| h.gone.first)), [Some(2), Some(4), None]);
        assert_carried(&m);
        // the stretch kept between two holds
        let mut kept = m.clone();
        let by_stretch = apply(&mut kept, &keep(72, 75));
        assert_eq!(refusal(&kept, &of(quiet(4, (70, 80)))), KeepRefusal::Held { by: by_stretch });
        for s in [quiet(4, (30, 40)), quiet(4, (70, 80)), quiet(4, (50, 60)), quiet(4, (90, 100))] {
            apply(&mut m, &of(s));
        }
        assert_eq!(told(&m), [(2, 6, 20, 120)], "{order:?}");
        assert_carried(&m);
    }
}

/// A stretch without an item has ticks of its own, which went once, and a number in no hole.
#[test]
fn a_stretch_without_an_item_is_checked() {
    let (mut m, by) = ruled(rule(1), 4);
    let of = |spans: &[DroppedSpan]| dropped(by, spans.to_vec(), past(&rule(1)));
    apply(&mut m, &of(&[late((4, 8), (40, 80)), quiet(8, (80, 90))]));
    let bad = [
        vec![quiet(9, (95, 95))],
        vec![quiet(9, (95, 97)), quiet(9, (96, 99))],
        vec![quiet(9, (98, 99)), quiet(9, (95, 97))],
        vec![quiet(9, (95, 99)), late((9, 10), (98, 100))],
        vec![late((9, 11), (95, 99)), quiet(10, (99, 100))],
        vec![DroppedSpan { end: 8, ..quiet(9, (95, 99)) }],
    ];
    for spans in bad {
        assert_eq!(refusal(&m, &of(&spans)), KeepRefusal::BadSpans, "{spans:?}");
    }
    assert_eq!(refusal(&m, &of(&[quiet(3, (30, 31))])), KeepRefusal::NotCovered { first: 3 });
    for s in [
        quiet(6, (100, 110)),
        quiet(8, (85, 95)),
        quiet(8, (70, 75)),
        quiet(4, (45, 50)),
        late((8, 9), (85, 95)),
    ] {
        let first = s.first;
        let taken = try_apply(&mut m.clone(), 0, &of(&[s]));
        if s.first == s.end {
            assert_eq!(refusal(&m, &of(&[s])), KeepRefusal::AlreadyGone { first }, "{s:?}");
        } else {
            assert!(taken.is_ok(), "an item has a number of its own: {taken:?}");
        }
    }
    apply(&mut m, &of(&[quiet(8, (90, 100)), late((8, 9), (100, 101))]));
    assert_eq!(told(&m), [(4, 9, 40, 101)]);
}

/// Past the limit of holes one without an item joins the one it touches, whatever the reason of either.
#[test]
fn a_stretch_without_an_item_counts_as_a_hole() {
    let (mut m, by) = ruled(rule(1), 0);
    let max = i64::try_from(HOLES_MAX).expect("few");
    for i in 0..max {
        apply(&mut m, &dropped(by, vec![quiet(0, (i * 10, i * 10 + 5))], past(&rule(1))));
    }
    assert_eq!(holes(&m).len(), HOLES_MAX);
    let last = max * 10 - 5;
    apply(&mut m, &dropped(by, vec![quiet(0, (last, last + 5))], unjudged(&["uds"])));
    assert_eq!(holes(&m).len(), HOLES_MAX);
    assert_eq!(holes(&m).last().map(|h| h.also.len()), Some(1));
    assert_carried(&m);
}

/// A part over the items of `gone`, a node of one number for each of `starts`.
fn part(gone: DroppedSpan, starts: &[i64]) -> OverviewPartOwned {
    OverviewPartOwned {
        first: gone.first,
        end: gone.end,
        span: gone.span,
        held: OverviewHeldOwned::Here(OverviewNodesOwned {
            numbers: 1,
            starts: starts.to_vec(),
            counts: vec![1; starts.len()],
            mins: vec![(-1.0_f64).to_bits(); starts.len()],
            maxs: vec![1.0_f64.to_bits(); starts.len()],
            means: vec![0; starts.len()],
        }),
    }
}

fn with_overview(rule: FactRef, why: DropWhyOwned, gone: DroppedSpan, parts: Vec<OverviewPartOwned>, replaced: Vec<u64>) -> CallOwned {
    CallOwned::Dropped(DroppedOwned {
        run: run(R),
        track: T,
        rule,
        spans: vec![gone],
        why,
        overview: Some(OverviewChangeOwned { parts, replaced }),
    })
}

/// The overview of what goes is kept with the hole, a joined part in the place of the small ones, and its project states the
/// wire that reads it.
#[test]
fn an_overview_stays_of_what_is_gone() {
    let r = rule(1);
    let (mut m, at) = ruled(r.clone(), 0);
    let wire = m.wire();
    apply(&mut m, &dropped(at, vec![gone(0, 10)], past(&r)));
    assert_eq!(m.wire(), wire, "a hole alone is read by the build before");
    let call = with_overview(at, past(&r), gone(10, 20), vec![part(gone(10, 20), &[10, 15])], vec![]);
    assert_eq!(call.wire(), WIRE_OF_KEEP_OVERVIEWS);
    apply(&mut m, &call);
    assert_eq!(m.wire(), WIRE_OF_KEEP_OVERVIEWS);
    assert_carried(&m);
    apply(
        &mut m,
        &with_overview(at, past(&r), gone(20, 30), vec![part(gone(10, 30), &[10, 15, 20])], vec![10]),
    );
    apply(&mut m, &with_overview(at, past(&r), gone(30, 40), vec![part(gone(30, 40), &[30])], vec![]));
    let parts: Vec<_> = state(&m).overviews[&T].values().map(|p| (p.first, p.end)).collect();
    assert_eq!(parts, [(10, 30), (30, 40)]);
    assert_carried(&m);
}

/// An overview that would not read back is refused with the data still there.
#[test]
fn an_overview_that_is_none_is_refused() {
    let r = rule(1);
    let (mut m, at) = ruled(r.clone(), 0);
    apply(&mut m, &with_overview(at, past(&r), gone(0, 10), vec![part(gone(0, 10), &[0])], vec![]));
    let g = gone(10, 20);
    let good = part(g, &[10]);
    let held = |edit: fn(&mut OverviewNodesOwned)| {
        let mut p = good.clone();
        let OverviewHeldOwned::Here(nodes) = &mut p.held else {
            unreachable!("made here")
        };
        edit(nodes);
        p
    };
    let empty = OverviewPartOwned { end: good.first, ..good.clone() };
    let cases = [
        (vec![], vec![]),
        (vec![good.clone()], vec![5]),
        (vec![good.clone(), good.clone()], vec![]),
        (vec![OverviewPartOwned { first: 0, ..good.clone() }], vec![]),
        (vec![empty], vec![]),
        (vec![part(g, &[])], vec![]),
        (vec![part(g, &[21])], vec![]),
        (vec![part(g, &[15, 12])], vec![]),
        (vec![part(g, &[10; 200])], vec![]),
        (vec![held(|n| n.counts.clear())], vec![]),
        (vec![held(|n| n.numbers = 2)], vec![]),
    ];
    for (parts, replaced) in cases {
        let call = with_overview(at, past(&r), g, parts, replaced);
        assert_eq!(refusal(&m, &call), KeepRefusal::BadOverview, "{call:?}");
    }
    apply(&mut m, &with_overview(at, past(&r), g, vec![good], vec![]));
}

/// A drop of a build before reads as one without an overview; a node of one number takes the 32 bytes it is computed with.
#[test]
fn an_older_drop_has_no_overview_and_a_node_is_small() {
    /// [Dropped] as wire 4.24 has it.
    #[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
    struct DroppedBefore<'i> {
        run: RunId,
        track: TrackId,
        rule: FactRef,
        spans: RefVec<'i, DroppedSpan>,
        why: DropWhy<'i>,
    }
    let at = FactRef { run: run(R), ordinal: 1 };
    let before = DroppedBeforeOwned {
        run: run(R),
        track: T,
        rule: at,
        spans: vec![gone(0, 9)],
        why: past(&rule(1)),
    };
    let bytes = before.to_ww_bytes_owned().expect("encodes");
    let read = DroppedOwned::from_ww_bytes_owned(&bytes).expect("reads");
    assert_eq!((read.spans, read.overview), (before.spans, None));

    let OverviewHeldOwned::Here(nodes) = part(gone(0, 100), &[7; 100]).held else {
        unreachable!("made here")
    };
    let bytes = nodes.to_ww_bytes_owned().expect("encodes").len();
    assert_eq!(nodes.bytes(), 3200);
    assert!((3200..3200 + 16).contains(&bytes), "{bytes}");

    let mut nodes = OverviewNodesOwned { numbers: 2, ..OverviewNodesOwned::default() };
    let constant = OverviewRange { min: 0.1, max: 0.1, mean: 0.1 };
    nodes.push(Tick(1), 5, &[Some(constant), None]);
    nodes.push(Tick(4), 0, &[None, None]);
    assert!(nodes.is_whole());
    assert_eq!(nodes.range(0, 0), Some(constant), "a mean rounded stays within its bounds");
    for (node, number) in [(0, 1), (1, 0), (0, 2), (2, 0)] {
        assert_eq!(nodes.range(node, number), None, "{node} {number}");
    }
}
