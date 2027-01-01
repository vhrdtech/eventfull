//! What only a bank has: many signals, chunks, instants that settle, restarts, damage.

use std::sync::Arc;

use eventfull_core::{KeepRule, KeepWindow};
use eventfull_signal::{Alphabet, Column, ColumnsBuf, GapCause, Level, LevelSet, Repeats, SignalRead, column_bounds};
use eventfull_signal_store::{BankSignal, OpenError, RunSignals};
use eventfull_signal_testkit::{Event, Random, steps_of};
use eventfull_store::{
    BankOptions, BankRefused, CloseAs, MEMORY_BYTES_MIN, MemoryBound, Refused, RunOptions, Store, StoreError, StoreOptions,
};
use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
use exact_units::{Bytes, Index, Nanos};
use ww_tape::TrackKindOwned;
use ww_tape::levels::{GapCause as TapeCause, Planes};

use crate::in_banks::{BANK, Banked, bank_def};
use crate::written::Place;

const WIRE: (u32, Alphabet) = (1, Alphabet::Two);

fn changes(signal: &BankSignal, repeats: Repeats) -> Vec<(i64, bool)> {
    let steps = steps_of(signal, 0, signal.known_to().0, repeats);
    let of = |e: &Event| match e {
        Event::Change { tick, level } => Some((*tick, level[0] == Level::One)),
        _ => None,
    };
    steps.iter().filter_map(of).collect()
}

fn gaps(signal: &BankSignal, from: i64) -> Vec<(i64, i64, GapCause)> {
    let of = |e: &Event| match e {
        Event::Gap { start, end, cause, .. } if start < end => Some((*start, *end, *cause)),
        _ => None,
    };
    steps_of(signal, from, signal.known_to().0, Repeats::Last).iter().filter_map(of).collect()
}

/// A bank of `signals` wires in `chunks` chunks of 1,000 ticks. In each, signal `i` changes at every tick that
/// `3 + i` divides.
fn chunked(place: Place, signals: u32, chunks: i64) -> Banked {
    let mut w = Banked::begin(place, &vec![WIRE; signals as usize], 0, BankOptions::default());
    for chunk in 0..chunks {
        for signal in 0..signals {
            let every = 3 + i64::from(signal);
            let ticks: Vec<i64> = (chunk * 1_000..(chunk + 1) * 1_000).filter(|t| t % every == 0).collect();
            let values: Vec<u64> = ticks.iter().map(|t| (t / every) as u64 & 1).collect();
            w.bank().push(signal, &ticks, Planes::of_value(&values)).expect("in order");
        }
        w.bank().advance(Tick((chunk + 1) * 1_000)).expect("in order");
        w.bank().seal().expect("a chunk");
    }
    w
}

fn memory() -> Place {
    Place::Memory(MemoryBound::dropping(1 << 30))
}

#[test]
fn a_bank_says_where_it_begins() {
    let def = |clock| {
        let mut def = bank_def(clock, &[WIRE]);
        if let TrackKindOwned::Levels(levels) = &mut def.kind {
            levels.early = 3;
        }
        def
    };
    let place = (memory(), RunOptions::deterministic());
    let mut w = Banked::begin_as(place, ClockKey(1), def, 100, BankOptions::default());
    let bank = |w: &Banked| {
        let run = RunSignals::open(&w.store, w.run).expect("the run");
        run.bank(&w.store, w.track).expect("a bank")
    };
    assert_eq!((bank(&w).early(), bank(&w).first_tick()), (Ticks(3), None), "nothing said");
    w.bank().push_word(0, Tick(150), 1).expect("in order");
    assert_eq!(bank(&w).first_tick(), None, "no tick passed");
    w.bank().advance(Tick(200)).expect("in order");
    assert_eq!(bank(&w).first_tick(), Some(Tick(100)), "open changes");
    w.bank().seal().expect("a chunk");
    assert_eq!(bank(&w).first_tick(), Some(Tick(100)), "a chunk, still written");
    w.close();
    assert_eq!((bank(&w).early(), bank(&w).first_tick()), (Ticks(3), Some(Tick(100))), "closed");
}

#[test]
fn a_whole_run_in_view_unpacks_no_changes() {
    let mut w = chunked(memory(), 50, 100);
    for is_closed in [false, true] {
        if is_closed {
            w.close();
        }
        let signal = w.signal(7);
        let mut columns = ColumnsBuf::default();
        let whole = TickSpan::new(Tick(0), Tick(100_000)).expect("in order");
        signal.columns(&column_bounds(whole, 10), &mut columns).expect("it reads");
        let seen = LevelSet::EMPTY.with(Level::Zero).with(Level::One);
        assert_eq!(columns.columns()[1..], [Column { changed: true, gap: false, seen }; 9]);
        let reads = signal.reads();
        assert_eq!((reads.chunks, reads.stretches), (100, 0), "closed: {is_closed}");

        // a border within a chunk needs the level there: a stretch or two for each
        signal.columns(&column_bounds(whole, 7), &mut columns).expect("it reads");
        assert_eq!(columns.columns()[1..], [Column { changed: true, gap: false, seen }; 6]);
        let reads = signal.reads();
        assert_eq!(reads.chunks, 100, "kept from the look before");
        assert!(reads.stretches <= 14, "{reads:?}");
    }
}

#[test]
fn a_signal_reads_without_the_others() {
    let mut w = chunked(memory(), 50, 4);
    w.close();
    for of in [0, 7, 49] {
        let every = 3 + i64::from(of);
        let want: Vec<(i64, bool)> = (1..4_000).filter(|t| t % every == 0).map(|t| (t, t / every % 2 == 1)).collect();
        let signal = w.signal(of);
        assert_eq!(changes(&signal, Repeats::Last), want, "signal {of}");
        assert!(signal.reads().stretches <= 5 * 4, "of its own only: {:?}", signal.reads());
    }
}

#[test]
fn an_instant_settles_and_a_pulse_within_it_stays_seen() {
    let mut w = Banked::memory(&[WIRE], BankOptions::default());
    for (tick, value) in [(0, 0), (5, 1), (5, 0), (5, 1), (9, 0), (9, 1)] {
        w.bank().push_word(0, Tick(tick), value).expect("in order");
    }
    w.bank().advance(Tick(20)).expect("in order");
    for is_closed in [false, true] {
        if is_closed {
            w.close();
        }
        let signal = w.signal(0);
        assert_eq!(changes(&signal, Repeats::Last), [(5, true)]);
        assert_eq!(changes(&signal, Repeats::All), [(5, true), (9, false), (9, true)]);
    }
}

#[test]
fn what_no_advance_passed_is_not_told() {
    let mut w = Banked::memory(&[WIRE, WIRE], BankOptions::default());
    w.bank().push_word(0, Tick(0), 0).expect("in order");
    w.bank().push_word(0, Tick(5), 1).expect("in order");
    let run = RunSignals::open(&w.store, w.run).expect("the run");
    let nothing = run.bank(&w.store, w.track).expect("a bank").signal(Index::new(0)).expect("a signal");
    assert_eq!(nothing.known_to(), Tick(i64::MIN), "the other signal may change before tick 5 still");
    w.bank().advance(Tick(5)).expect("in order");
    assert_eq!((w.signal(0).known_to(), changes(&w.signal(0), Repeats::Last)), (Tick(5), vec![]));
    w.bank().advance(Tick(6)).expect("in order");
    assert_eq!(changes(&w.signal(0), Repeats::Last), [(5, true)]);
    assert_eq!(nothing.known_to(), Tick(i64::MIN), "a signal stays as it was opened");
}

#[test]
fn a_run_followed_gives_every_change_once() {
    let mut random = Random::new(8);
    let mut w = Banked::memory(&[WIRE, WIRE], BankOptions::default());
    let mut run = RunSignals::open(&w.store, w.run).expect("the run");
    let (mut told, mut want, mut from, mut tick, mut value) = (Vec::new(), Vec::new(), 1, 0, 0);
    w.bank().push_word(1, Tick(0), 0).expect("in order");
    for _ in 0..200 {
        for _ in 0..random.below(20) {
            tick += 1 + random.below(5) as i64;
            value ^= 1;
            w.bank().push_word(1, Tick(tick), value).expect("in order");
            want.push((tick, value == 1));
        }
        w.bank().advance(Tick(tick + 1)).expect("in order");
        if random.one_in(3) {
            w.bank().seal().expect("a chunk");
        }
        run.refresh(&w.store).expect("it reads on");
        let signal = run.bank(&w.store, w.track).expect("a bank").signal(Index::new(1)).expect("a signal");
        let to = signal.known_to().0;
        for step in steps_of(&signal, from, to, Repeats::Last) {
            if let Event::Change { tick, level } = step {
                told.push((tick, level[0] == Level::One));
            }
        }
        from = to.max(from);
    }
    assert_eq!(told, want);
}

#[test]
fn a_restart_says_the_levels_anew_and_no_edge() {
    let mut w = Banked::memory(&[WIRE, WIRE], BankOptions::default());
    for signal in 0..2 {
        w.bank().push_word(signal, Tick(0), 1).expect("in order");
    }
    w.bank().advance(Tick(10)).expect("in order");
    w.bank().restart(Tick(30), TapeCause::LOST).expect("later");
    // signal 0 is known to be what it was; of signal 1 nobody says a thing
    w.bank().push_word(0, Tick(30), 1).expect("in order");
    w.bank().advance(Tick(40)).expect("in order");
    let refused = w.bank().restart(Tick(35), TapeCause::LOST).expect_err("known there");
    let why = BankRefused::RestartBefore { at: 35, from: 40 };
    assert!(
        matches!(refused, StoreError::Refused(Refused::Bank { track: BANK, why: is }) if is == why),
        "{refused}"
    );
    for is_closed in [false, true] {
        if is_closed {
            w.close();
        }
        assert_eq!(changes(&w.signal(0), Repeats::All), []);
        assert_eq!(gaps(&w.signal(0), 1), [(10, 30, GapCause::Lost)]);
        assert_eq!(gaps(&w.signal(1), 1), [(10, 40, GapCause::Lost)]);
    }
}

/// A run taken again: its bank wants to know where it goes on, and every chunk of before reads as it did.
#[test]
fn a_bank_taken_again_goes_on_behind_its_chunks() {
    let mut w = chunked(Place::file(), 3, 4);
    // open changes of a writer that went are in the close
    w.bank().push_word(0, Tick(4_005), 0).expect("in order");
    w.close();
    let before = changes(&w.signal(1), Repeats::Last);
    let mut again = w.store.reopen(w.run, RunOptions::deterministic()).expect("taken again");
    let number = again.track_number(w.track).expect("its bank");
    let mut bank = again.bank(number).expect("its handle");
    let refused = bank.push_word(0, Tick(5_000), 1).expect_err("not said where it goes on");
    assert!(
        matches!(refused, StoreError::Refused(Refused::Bank { why: BankRefused::NeedsStart, .. })),
        "{refused}"
    );
    bank.restart(Tick(5_000), TapeCause::NOT_RECORDED).expect("behind the chunks");
    for signal in 0..3 {
        bank.push_word(signal, Tick(5_000), 1).expect("in order");
    }
    bank.push_word(1, Tick(5_007), 0).expect("in order");
    bank.advance(Tick(6_000)).expect("in order");
    let want: Vec<(i64, bool)> = before.iter().copied().chain([(5_007, false)]).collect();
    assert_eq!(changes(&w.signal(1), Repeats::Last), want, "while it is written");
    drop(bank);
    again.close(CloseAs::Closed).expect("closed");
    let signal = w.signal(1);
    assert_eq!(changes(&signal, Repeats::Last), want, "closed again");
    assert_eq!(gaps(&signal, 1), [(4_006, 5_000, GapCause::NotRecorded)]);
}

/// A second run of the same bank beside the first: each reads whole, and the timeline shows both.
#[test]
fn a_second_run_of_a_bank_leaves_the_first_whole() {
    let mut w = chunked(Place::file(), 2, 3);
    w.close();
    let mut second = w.store.begin_run(&crate::written::record(), RunOptions::live()).expect("a run");
    let clock = second.add_clock(&crate::in_banks::clock(ClockKey(1))).expect("a clock");
    let mut bank = second
        .add_bank_track(&crate::in_banks::bank_def(clock, &[WIRE; 2]), Tick(3_000), BankOptions::default())
        .expect("a bank");
    bank.push(0, &[3_000, 3_100], Planes::of_value(&[0, 1])).expect("in order");
    bank.advance(Tick(4_000)).expect("in order");
    let id = second.id();
    let check = |what: &str| {
        let timeline = w.store.timeline().expect("a timeline");
        for (run, span) in [(w.run, (0, 3_000)), (id, (3_000, 4_000))] {
            let extent = timeline.run_extent(run, w.track).expect("it reads").expect("an extent").span;
            assert_eq!((extent.start().0, extent.end().0), span, "{what}");
        }
        assert_eq!(changes(&w.signal(0), Repeats::Last).len(), 999, "{what}: the first run");
        let run = RunSignals::open(&w.store, id).expect("the run");
        let signal = run.bank(&w.store, w.track).expect("a bank").signal(Index::new(0)).expect("a signal");
        assert_eq!(changes(&signal, Repeats::Last), [(3_100, true)], "{what}: the second run");
    };
    check("written");
    drop(bank);
    second.close(CloseAs::Closed).expect("closed");
    check("closed");
}

/// Whatever byte of a chunk is damaged: what is told is true, and what is not told is a gap within the chunk.
#[test]
fn a_damaged_byte_loses_no_more_than_its_chunk_and_says_so() {
    let mut w = chunked(Place::file(), 2, 5);
    w.close();
    // an index lists the chunks behind the damaged one
    w.store.cut().expect("a cut");
    let truth: Vec<i64> = (1..5_000).filter(|t| t % 4 == 0).collect();
    let whole = TickSpan::new(Tick(1), Tick(5_000)).expect("in order");
    let mut lost_all = 0;
    let len = w.chunk_len(2);
    for from_end in (1..=len).step_by(usize::try_from(len / 60).expect("small").max(1)) {
        w.damage(&[2], from_end);
        let store = w.reopened();
        let run = RunSignals::open(&store, w.run).expect("the run");
        let signal = run.bank(&store, w.track).expect("a bank").signal(Index::new(1)).expect("a signal");
        let gaps = gaps(&signal, 1);
        let is_lost = |t: i64| gaps.iter().any(|(from, to, _)| (*from..=*to).contains(&t));
        for (from, to, cause) in &gaps {
            assert!(*from >= 2_000 && *to <= 3_004, "{from_end} bytes from the end: {gaps:?}");
            assert!(matches!(cause, GapCause::Damaged | GapCause::Lost), "{from_end}: {gaps:?}");
        }
        let told: Vec<i64> = changes(&signal, Repeats::Last).iter().map(|(t, _)| *t).collect();
        let want: Vec<i64> = truth.iter().copied().filter(|t| !is_lost(*t)).collect();
        let first = told.iter().zip(&want).position(|(a, b)| a != b);
        assert_eq!((told.len(), first), (want.len(), None), "{from_end} bytes from the end, {gaps:?}");
        let mut columns = ColumnsBuf::default();
        signal.columns(&column_bounds(whole, 1), &mut columns).expect("it reads");
        assert_eq!(columns.columns()[0].gap, !gaps.is_empty(), "{from_end} bytes from the end: in columns too");
        lost_all += usize::from(!gaps.is_empty());
        w.damage(&[2], from_end);
    }
    assert!(lost_all > 20, "{lost_all} of the bytes tried hold what the signal did");
}

#[test]
fn chunks_a_memory_bound_dropped_are_a_gap_that_says_so() {
    let mut w = Banked::begin(
        Place::Memory(MemoryBound::dropping(MEMORY_BYTES_MIN)),
        &[(64, Alphabet::Two)],
        0,
        BankOptions::default(),
    );
    let mut random = Random::new(2);
    let mut tick = 0;
    while w.store.evicted(w.run, w.track).is_empty() {
        assert!(tick < 1 << 28, "nothing was dropped");
        let ticks: Vec<i64> = (tick..tick + (1 << 16)).collect();
        let values: Vec<u64> = ticks.iter().map(|_| random.below(1 << 30) as u64 * random.below(1 << 30) as u64).collect();
        w.bank().push(0, &ticks, Planes::of_value(&values)).expect("in order");
        tick += 1 << 16;
        w.bank().advance(Tick(tick)).expect("in order");
    }
    let dropped = w.store.evicted(w.run, w.track)[0].span;
    assert_eq!(dropped.start(), Tick(0));
    let first = dropped.end().0;
    let signal = w.signal(0);
    assert_eq!(gaps(&signal, 1), [(1, first, GapCause::Dropped)]);
}

#[test]
fn a_bank_of_a_stream_file_reads_after_an_open() {
    let options = BankOptions { chain: eventfull_store::BankChain::Own, ..BankOptions::default() };
    let mut w = Banked::begin(Place::file(), &[WIRE; 3], 0, options);
    assert!(w.bank().has_own_chain());
    for chunk in 0..40 {
        let ticks: Vec<i64> = (chunk * 100..(chunk + 1) * 100).collect();
        let values: Vec<u64> = ticks.iter().map(|t| *t as u64 & 1).collect();
        w.bank().push(2, &ticks, Planes::of_value(&values)).expect("in order");
        w.bank().advance(Tick((chunk + 1) * 100)).expect("in order");
        w.bank().seal().expect("a chunk");
    }
    w.close();
    let store = w.reopened();
    let run = RunSignals::open(&store, w.run).expect("the run");
    let bank = run.bank(&store, w.track).expect("a bank");
    assert_eq!(changes(&bank.signal(Index::new(2)).expect("a signal"), Repeats::Last).len(), 3_999);
    assert!(matches!(bank.signal(Index::new(3)), Err(OpenError::NoSignal { .. })));
    let shared: Arc<dyn SignalRead> = Arc::new(bank.signal(Index::new(0)).expect("a signal"));
    assert_eq!(shared.known_to(), Tick(4_000), "a signal that never spoke is known not to be known");
}

impl Banked {
    /// The project opened again.
    fn reopened(&self) -> Store {
        let Place::File(dir) = &self.place else {
            panic!("a bank in a file")
        };
        Store::open_read(&dir.path().join("p.wwt"), StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("it opens")
    }
}

/// What a keep rule let go of reads as dropped, never as lost: where signals changed and where none did.
#[test]
fn chunks_a_keep_rule_let_go_of_are_a_gap_that_says_so() {
    for changes in [true, false] {
        let options = BankOptions {
            chain: eventfull_store::BankChain::Pieces,
            ..BankOptions::default()
        };
        let mut w = Banked::begin(Place::Memory(MemoryBound::keeping(1 << 30, 1 << 29)), &[WIRE; 2], 0, options);
        // a tick is a nanosecond
        let window = KeepWindow { age: Some(Nanos::new(500)), bytes: None };
        let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(1 << 20));
        w.store.set_keep_rule(None, (w.run, w.track), rule).expect("a rule");
        for chunk in 0..1_000 {
            if changes || chunk == 0 {
                w.bank().push(0, &[chunk * 10 + 1], Planes::of_value(&[chunk as u64 & 1])).expect("in order");
            }
            w.bank().advance(Tick(chunk * 10 + 10)).expect("in order");
            w.bank().seal().expect("a chunk");
        }
        let holes = w.store.dropped_by_rules(w.run, w.track);
        assert_eq!(holes.len(), 1, "{holes:?}");
        let first = holes[0].span.end().0;
        assert!(first > 1_000, "{holes:?}");
        assert_eq!(gaps(&w.signal(0), 1), [(1, first, GapCause::Dropped)], "changes: {changes}");
    }
}

#[test]
fn a_bank_says_its_definition_and_how_early_a_change_may_lie() {
    let def = |clock| {
        let mut def = bank_def(clock, &[WIRE; 2]);
        if let TrackKindOwned::Levels(levels) = &mut def.kind {
            levels.early = 10;
        }
        def
    };
    let mut w = Banked::begin_as((memory(), RunOptions::deterministic()), ClockKey(1), def, 0, BankOptions::default());
    w.close();
    assert_eq!(w.signal(1).info().early, Ticks(10));
    let run = RunSignals::open(&w.store, w.run).expect("a run");
    let bank = run.bank(&w.store, w.track).expect("a bank");
    let levels = bank.def().expect("the run describes it");
    assert_eq!((levels.early, levels.signals.len()), (10, 2));
}
