//! What a decoder marks as an error keeps the data around it (CORE-277): the margins of the rule, stretches joined and cut,
//! each named before the mark passes it, and where the next reader goes on.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eventfull_core::{
    AroundWhat, Ends, EventsDef, ItemRef, JUDGES_MAX, KEPT_STRETCHES_MAX, KeepAround, KeepRule, NamedByOwned, NotKeptWhy, RunId, TrackId,
};
use eventfull_look::{FLAG_ERROR, FLAG_WARNING};
use eventfull_store::{
    AroundFlags, AroundItem, AroundItems, AroundJudge, AroundNow, CloseAs, EventsChain, EventsOptions, JOINED_MAX, NoJudge, Refused,
    RunEnd, RunOptions, Store, StoreError, StoreWriter,
};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Ratio64, Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use shrink_wrap::ArrayVec;

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, memory, push, rx_id, set, window};

/// Ticks kept before an error and after it: a tick of the clocks here is 1 ns.
const BEFORE: i64 = 100;
const AFTER: i64 = 200;

fn margins(what: AroundWhat, before: u64, after: u64) -> KeepAround {
    KeepAround { what, before: Nanos::new(before), after: Nanos::new(after) }
}

/// A window of 1 MiB, 16 MiB that may wait for a judge, and data kept as `around` asks.
fn rule(around: &[KeepAround]) -> KeepRule {
    let mut list = ArrayVec::new();
    for a in around {
        list.push(*a).expect("as many as a rule takes");
    }
    KeepRule {
        around: list,
        wait_max: Bytes::new(16 * MIB),
        ..window(None, Some(MIB))
    }
}

fn errors() -> KeepRule {
    rule(&[margins(AroundWhat::Errors, 100, 200)])
}

/// A store of a run with its data under `rule`.
fn ruled(rule: Option<KeepRule>) -> (Arc<Store>, W<StoreWriter>) {
    let store = Arc::new(memory());
    let w = begin(&store);
    if rule.is_some() {
        set(&store, w.id(), rx_id(), rule);
    }
    (store, w)
}

fn decoded() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "decoded", "a", EventsDef { ends: Ends::Spans, flags: true })
}

fn decoded_id() -> TrackId {
    eventfull_store::describe::track_def_id(&decoded())
}

/// The run of a decoder, its items on clock `clock`, final as soon as they are pushed.
fn decoder(store: &Store, seed: u64, clock: ClockKey) -> W<StoreWriter> {
    let mut w = W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(clock, "decoder")).expect("clock");
    let options = EventsOptions { window: Some(0), chain: EventsChain::Pieces };
    let h = w.add_events_track_with(&decoded(), options).expect("track");
    w.events.insert(1, h);
    w
}

fn item(ordinal: u64, start: i64, end: i64, flags: u32) -> AroundItem {
    let run = RunId { record: [7; 16], nonce: 7 };
    AroundItem {
        item: ItemRef { run, track: TrackId(1), ordinal },
        span: TickSpan::new(Tick(start), Tick(end)).expect("a span"),
        flags,
    }
}

/// The ticks kept of the data of `run`, each stretch by itself, in order.
fn kept(store: &Store, run: RunId) -> Vec<(i64, i64)> {
    let state = store.run_state(run).expect("a run");
    let spans = state.keep.kept.values().filter(|k| k.held).flat_map(|k| k.spans.iter());
    let mut spans: Vec<_> = spans.map(|s| (s.span.start().0, s.span.end().0)).collect();
    spans.sort_unstable();
    spans
}

fn counts(store: &Store, run: RunId) -> AroundNow {
    store.keep_now((run, rx_id())).expect("a track in pieces of its own").around
}

/// A reader of the decoder's track that is polled by hand.
struct Reader(Pin<Box<dyn Future<Output = Result<RunEnd, StoreError>>>>);

impl Reader {
    fn new(store: &Arc<Store>, data: RunId, decoder: RunId) -> Self {
        let judge = store.around_judge((data, rx_id()), "decoder").expect("a judge");
        let items = AroundItems::new(store, (decoder, decoded_id()), judge).expect("a reader");
        Self(Box::pin(items.run()))
    }

    fn poll(&mut self) -> Option<RunEnd> {
        match self.0.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(end) => Some(end.expect("it reads")),
            Poll::Pending => None,
        }
    }
}

/// An error keeps its margins, a long one as long after it as it is itself, and nothing else is kept.
#[test]
fn an_error_keeps_the_data_around_it() {
    let (store, w) = ruled(Some(errors()));
    let mut judge = store.around_judge((w.id(), rx_id()), "decoder").expect("a judge");
    for i in [
        item(0, 1000, 1010, 0),
        item(1, 2000, 2010, FLAG_ERROR),
        item(2, 3000, 3000, FLAG_WARNING),
        item(3, 5000, 6000, FLAG_ERROR),
    ] {
        judge.item(i).expect("taken");
    }
    assert_eq!(kept(&store, w.id()), [], "one may join them yet");
    judge.passed(Tick(20_000)).expect("a mark");
    assert_eq!(kept(&store, w.id()), [(2000 - BEFORE, 2010 + AFTER), (5000 - BEFORE, 7000)]);
    assert_eq!(judge.mark(), Some(Tick(20_000 - BEFORE)), "the margin before an error that comes next");
    let state = store.run_state(w.id()).expect("a run");
    let first = state.keep.kept.values().next().expect("one");
    assert_eq!(first.by, NamedByOwned::Judge("decoder".into()));
    assert_eq!(first.item.map(|i| i.ordinal), Some(1), "it says for what");
    assert_eq!(counts(&store, w.id()), AroundNow { named: 2, ..AroundNow::default() });
}

/// Each entry of the rule asks for its own margins; a stretch is the union. Without one nothing is kept, and a rule changed
/// while the judge is at work holds from the next item on.
#[test]
fn the_rule_says_what_is_kept_around() {
    let (store, w) = ruled(Some(rule(&[])));
    let mut judge = store.around_judge((w.id(), rx_id()), "decoder").expect("a judge");
    judge.item(item(0, 1000, 1000, FLAG_ERROR)).expect("taken");
    judge.passed(Tick(2000)).expect("a mark");
    assert_eq!((kept(&store, w.id()), judge.mark()), (vec![], Some(Tick(2000))), "no margin, nothing kept");
    let both = rule(&[margins(AroundWhat::Errors, 10, 500), margins(AroundWhat::Warnings, 50, 20)]);
    set(&store, w.id(), rx_id(), Some(both));
    judge.item(item(1, 3000, 3000, FLAG_WARNING)).expect("taken");
    judge.item(item(2, 4000, 4000, FLAG_ERROR)).expect("taken");
    judge.passed(Tick(9000)).expect("a mark");
    assert_eq!(kept(&store, w.id()), [(2950, 3020), (3950, 4500)]);
    assert_eq!(judge.mark(), Some(Tick(8950)), "the longest margin before");
}

/// The mark does not pass an error until its stretch is an entry: whatever the decoder's own mark says, the data is there.
#[test]
fn a_stretch_is_named_before_the_mark_moves_past_it() {
    let (store, mut w) = ruled(Some(errors()));
    let run = w.id();
    let mut judge = store.around_judge((run, rx_id()), "decoder").expect("a judge");
    push(&mut w, 0, 4000);
    judge.item(item(0, 5000, 5005, FLAG_ERROR)).expect("taken");
    judge.passed(Tick(5100)).expect("a mark");
    assert_eq!((kept(&store, run), judge.mark()), (vec![], Some(Tick(5000 - BEFORE))), "the next may join it");
    judge.passed(Tick(39_000)).expect("a mark");
    assert_eq!(kept(&store, run), [(4900, 5205)]);
    push(&mut w, 4000, 8000);
    let holes = store.dropped_by_rules(run, rx_id());
    assert!(!holes.is_empty(), "the window moved on");
    let kept = TickSpan::new(Tick(4900), Tick(5205)).expect("a span");
    assert!(holes.iter().all(|h| !h.span.overlaps(kept)), "{holes:?}");
}

/// Everything is an error: the stretches follow each other without a gap, and the mark is never further behind than one join
/// may be long.
#[test]
fn a_storm_of_errors_holds_no_data_back() {
    let (store, w) = ruled(Some(errors()));
    let run = w.id();
    let mut judge = store.around_judge((run, rx_id()), "decoder").expect("a judge");
    let one = BEFORE + AFTER + 5;
    for n in 0..5000u64 {
        let at = 10 * i64::try_from(n).expect("small");
        judge.item(item(n, at, at + 5, FLAG_ERROR)).expect("taken");
        judge.passed(Tick(at)).expect("a mark");
        let behind = at - judge.mark().expect("a mark").0;
        assert!(behind <= BEFORE + JOINED_MAX * one, "{behind} at {at}");
    }
    judge.finished().expect("named");
    let kept = kept(&store, run);
    assert!(kept.windows(2).all(|w| w[0].1 == w[1].0), "no gap and nothing twice: {kept:?}");
    assert_eq!((kept[0].0, kept[kept.len() - 1].1), (-BEFORE, 49_990 + 5 + AFTER));
    let counts = counts(&store, run);
    assert_eq!(counts.named, kept.len() as u64);
    assert_eq!(counts.cuts, counts.named - 1);
}

/// A run with as many stretches as it may have: the next are counted, here and in the run, and the reader goes on.
#[test]
fn stretches_past_the_most_a_run_takes_are_counted() {
    let (store, mut w) = ruled(Some(rule(&[margins(AroundWhat::Errors, 1, 1)])));
    let run = w.id();
    let mut judge = store.around_judge((run, rx_id()), "decoder").expect("a judge");
    let many = KEPT_STRETCHES_MAX as u64 + 3;
    push(&mut w, 0, many);
    for n in 0..many {
        let at = 10 * i64::try_from(n).expect("small");
        judge.item(item(n, at, at, FLAG_ERROR)).expect("taken");
    }
    judge.finished().expect("the rest is counted");
    let counts = counts(&store, run);
    assert_eq!((counts.named, counts.too_many), (KEPT_STRETCHES_MAX as u64, 3));
    assert_eq!(kept(&store, run).len(), KEPT_STRETCHES_MAX);
}

/// An error found after its data went is told as gone.
#[test]
fn a_late_error_says_what_is_gone() {
    let (store, mut w) = ruled(Some(errors()));
    let run = w.id();
    let mut judge = store.around_judge((run, rx_id()), "decoder").expect("a judge");
    judge.passed(Tick(40_000)).expect("a mark");
    push(&mut w, 0, 4000);
    assert_ne!(store.dropped_by_rules(run, rx_id()), []);
    judge.item(item(0, 1000, 1005, FLAG_ERROR)).expect("taken");
    judge.finished().expect("named");
    assert_eq!(kept(&store, run), [], "nothing is left of it");
    let state = store.run_state(run).expect("a run");
    let not_kept = state.keep.not_kept.get(&rx_id()).expect("counted");
    assert!(not_kept.iter().any(|n| n.why == NotKeptWhy::Gone && n.count == 1), "{not_kept:?}");
}

/// A decoder on a clock of its own: its stretches and its mark are brought to the data's clock, widened by the error of the map.
#[test]
fn a_decoder_on_another_clock_is_brought_to_the_clock_of_the_data() {
    let (store, w) = ruled(Some(errors()));
    let run = w.id();
    let mut d = decoder(&store, 8, common::DEV);
    let mut reader = Reader::new(&store, run, d.id());
    d.push(1, Tick(1000), Tick(1010), FLAG_ERROR, &[]).expect("push");
    d.push(1, Tick(9000), Tick(9000), 0, &[]).expect("push");
    assert_eq!(reader.poll(), None);
    assert_eq!(kept(&store, run), [], "no map joins the clocks");
    assert_eq!(counts(&store, run).not_read, 1, "and that is said");
    d.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let segment = MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment");
    d.add_map(&ClockMap::new(common::DEV, common::HOST, vec![segment]).expect("map")).expect("map");
    d.push(1, Tick(10_000), Tick(10_010), FLAG_ERROR, &[]).expect("push");
    d.push(1, Tick(20_000), Tick(20_000), 0, &[]).expect("push");
    assert_eq!(reader.poll(), None);
    // the item is 10 ticks and twice the error long, the margin after is longer
    assert_eq!(kept(&store, run), [(10_500 - 3 - BEFORE, 10_510 + 3 + AFTER)]);
    let mark = store.keep_now((run, rx_id())).expect("a track").judges[0].mark;
    assert_eq!(mark, Some(Tick(20_500 - 3 - BEFORE)));
}

/// A reader over a decoder's run: it reads open items and sealed chunks, and a closed run ends the judge.
#[test]
fn a_reader_follows_a_decoder_to_its_end() {
    let (store, w) = ruled(Some(errors()));
    let run = w.id();
    let mut d = decoder(&store, 8, common::HOST);
    let mut reader = Reader::new(&store, run, d.id());
    assert_eq!(reader.poll(), None);
    for n in 0..100i64 {
        let flags = if n % 40 == 3 { FLAG_ERROR } else { 0 };
        d.push(1, Tick(1000 * n), Tick(1000 * n + 5), flags, &[1]).expect("push");
        if n == 20 {
            d.seal_all().expect("sealed");
        }
        if n == 50 {
            assert_eq!(reader.poll(), None);
            assert_eq!(kept(&store, run), [(2900, 3205), (42_900, 43_205)]);
        }
    }
    d.close(CloseAs::Closed).expect("closed");
    assert_eq!(reader.poll(), Some(RunEnd::Closed));
    assert_eq!(kept(&store, run), [(2900, 3205), (42_900, 43_205), (82_900, 83_205)]);
    assert!(store.keep_now((run, rx_id())).expect("a track").judges.is_empty(), "it holds nothing any more");
}

/// `count` items of decoder `d`, one each 1,000 ticks, every third an error.
fn every_third_fails(d: &mut W<StoreWriter>, count: i64) {
    for n in 0..count {
        let flags = if n % 3 == 0 { FLAG_ERROR } else { 0 };
        d.push(1, Tick(1000 * n), Tick(1000 * n), flags, &[]).expect("push");
    }
}

/// A decoder that fails or whose writer goes: its last errors are named, its judge counts as hung, and the next reader of the
/// name goes on at the mark, naming nothing twice.
#[test]
fn the_next_reader_goes_on_where_a_failed_decoder_stopped() {
    for aborts in [true, false] {
        let (store, w) = ruled(Some(errors()));
        let run = w.id();
        let mut d = decoder(&store, 8, common::HOST);
        let mut reader = Reader::new(&store, run, d.id());
        every_third_fails(&mut d, 10);
        assert_eq!(reader.poll(), None);
        if aborts {
            d.close(CloseAs::Aborted { why: "no device" }).expect("closed");
        } else {
            drop(d);
        }
        assert_ne!(reader.poll().expect("the run ended"), RunEnd::Closed);
        let first = [(-100, 200), (2900, 3200), (5900, 6200), (8900, 9200)];
        assert_eq!(kept(&store, run), first, "the last one too");
        let judges = store.keep_now((run, rx_id())).expect("a track").judges;
        let [judge] = judges.as_slice() else {
            panic!("one judge: {judges:?}")
        };
        assert!(judge.is_lost, "{judge:?}");
        let mark = judge.mark.expect("a mark");
        // decoded again from its start, as a decoder that is started anew does
        let mut again = decoder(&store, 9, common::HOST);
        let mut reader = Reader::new(&store, run, again.id());
        every_third_fails(&mut again, 14);
        assert_eq!(reader.poll(), None);
        let now = store.keep_now((run, rx_id())).expect("a track").judges;
        let [judge] = now.as_slice() else { panic!("one judge: {now:?}") };
        assert!(!judge.is_lost, "{judge:?}");
        assert!(judge.mark > Some(mark), "{judge:?} after {mark:?}");
        again.close(CloseAs::Closed).expect("closed");
        assert_eq!(reader.poll(), Some(RunEnd::Closed));
        let mut all = kept(&store, run);
        all.dedup();
        assert_eq!(all, [&first[..], &[(11_900, 12_200)]].concat(), "nothing is missed");
        let named = counts(&store, run).named;
        assert!(named <= 6, "at most the last one is named again: {named}");
    }
}

/// Late items of a decoder go to another run, where nobody looks at them: how many is said.
#[test]
fn late_items_of_a_decoder_are_counted() {
    let (store, w) = ruled(Some(errors()));
    let run = w.id();
    let mut d = decoder(&store, 8, common::HOST);
    let mut reader = Reader::new(&store, run, d.id());
    d.push(1, Tick(9000), Tick(9000), 0, &[]).expect("push");
    d.push(1, Tick(1000), Tick(1000), FLAG_ERROR, &[]).expect("late");
    d.push(1, Tick(10_000), Tick(10_000), 0, &[]).expect("push");
    assert_eq!(reader.poll(), None);
    assert_eq!(kept(&store, run), []);
    assert_eq!(counts(&store, run).late, 1);
}

/// A name in use gets a number. With no place left a reader of a track under a rule is refused; on one without a rule it goes
/// on as no judge, and a rule set later says so.
#[test]
fn a_reader_without_a_place_is_told() {
    let (store, w) = ruled(None);
    let at = (w.id(), rx_id());
    let judges: Vec<AroundJudge> = (0..JUDGES_MAX).map(|_| store.around_judge(at, "decoder").expect("a judge")).collect();
    assert_eq!((judges[0].name(), judges[1].name()), ("decoder", "decoder 2"));
    assert!(judges.iter().all(AroundJudge::is_judge));
    let mut more = store.around_judge(at, "other").expect("no rule holds data for it");
    assert!(!more.is_judge());
    set(&store, at.0, at.1, Some(errors()));
    let says = |store: &Store| counts(store, at.0).without_judge.into_iter().collect::<Vec<_>>();
    assert_eq!(says(&store), ["other"]);
    let refused = store.around_judge(at, "third");
    let too_many = NoJudge::TooMany { max: JUDGES_MAX };
    assert!(
        matches!(&refused, Err(StoreError::Refused(Refused::NoJudge { why, .. })) if *why == too_many),
        "{refused:?}"
    );
    more.item(item(0, 5000, 5000, FLAG_ERROR)).expect("taken");
    more.finished().expect("named");
    assert_eq!(kept(&store, at.0), [(4900, 5200)], "it names what it can all the same");
    assert_eq!(says(&store), Vec::<String>::new(), "it is at work no more");
    drop(judges);
}

/// A decoder whose flags mean something else.
#[test]
fn a_host_may_say_which_flags_are_errors() {
    let (store, w) = ruled(Some(errors()));
    let judge = store.around_judge((w.id(), rx_id()), "decoder").expect("a judge");
    let mut judge = judge.with_flags(AroundFlags { errors: 0x80, warnings: 0 });
    judge.item(item(0, 1000, 1000, FLAG_ERROR)).expect("taken");
    judge.item(item(1, 5000, 5000, 0x80)).expect("taken");
    judge.finished().expect("named");
    assert_eq!(kept(&store, w.id()), [(4900, 5200)]);
}
